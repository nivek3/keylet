mod create;
mod import;
use crate::model::record::Policy;
use crate::{
    catalog::SignerCatalog,
    emit,
    macos::{self, AuthContext, Vault},
    model::{self, Curve, Result, SignerKey, SignerOrigin, SignerSummary, WalletError},
};
pub(crate) use create::Create;
#[cfg(test)]
pub(crate) use create::CreationVault;
pub(crate) use import::parse_key;
use sha3::{Digest, Sha3_256};
use solana_ed25519::ed_sigs::SigningKey;
use std::{
    io::Read,
    time::{Duration, Instant},
};
use wallet_crypto::{
    MAX_SIGNER_PAYLOAD_BYTES, SECP256K1_DIGEST_BYTES, decode_signer_payload, encode_hex,
    valid_signer_payload_len,
};

/// A session frame `{"payload":"0x…"}` holding the largest payload.
const MAX_FRAME_BYTES: usize = 2 * MAX_SIGNER_PAYLOAD_BYTES + 64;

fn parse_session_ttl(args: &[String]) -> Result<u64> {
    match args {
        [] => Ok(u64::MAX), // Follow the app setting.
        [flag, value] if flag == "--ttl" && value.bytes().all(|b| b.is_ascii_digit()) => {
            value.parse().map_err(|_| WalletError::Input)
        }
        _ => Err(WalletError::Input),
    }
}

fn read_payload(input: impl Read) -> Result<Vec<u8>> {
    let mut payload = Vec::new();
    input
        .take((MAX_SIGNER_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut payload)
        .map_err(|_| WalletError::Transport)?;
    if !valid_signer_payload_len(payload.len()) {
        return Err(WalletError::Input);
    }
    Ok(payload)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRequest {
    payload: String,
}

fn parse_frame(frame: &[u8]) -> Result<Vec<u8>> {
    let request: SessionRequest = crate::decode_request(frame)?;
    decode_signer_payload(&request.payload).ok_or(WalletError::Input)
}

fn public_response(summary: &SignerSummary) -> serde_json::Value {
    let mut value = serde_json::json!({"name": summary.name, "curve": summary.curve, "publicKey": summary.public_key});
    if let Some(address) = &summary.address {
        value["address"] = address.as_str().into();
    }
    value
}

fn public_info(name: &str, key: &SignerKey) -> Result<serde_json::Value> {
    Ok(public_response(&SignerSummary::from_key(name, key, None)?))
}

pub(crate) fn parse_create(operation: &str, name: &str, args: &[String]) -> Result<Create> {
    let (pairs, []) = args.as_chunks::<2>() else {
        return Err(WalletError::Input);
    };
    let (mut curve, mut exportable, mut wallet, mut path) = (None, None, None, None);
    for [flag, value] in pairs {
        let slot = match flag.as_str() {
            "--curve" => &mut curve,
            "--exportable" => &mut exportable,
            "--wallet" => &mut wallet,
            "--path" => &mut path,
            _ => return Err(WalletError::Input),
        };
        if slot.replace(value.as_str()).is_some() {
            return Err(WalletError::Input);
        }
    }
    let policy = match exportable {
        Some("yes") => Policy::Exportable,
        None | Some("no") => Policy::SignOnly,
        _ => return Err(WalletError::Input),
    };
    let curve = match curve {
        None if operation == "create" => Curve::Ed25519,
        Some(s) => s.parse().map_err(|_| WalletError::Input)?,
        None => return Err(WalletError::Input),
    };
    let origin = match (operation, wallet, path) {
        ("create", None, None) => SignerOrigin::Random,
        ("import", None, None) => SignerOrigin::Imported,
        ("derive", Some(wallet), Some(path)) => SignerOrigin::Derived {
            wallet: wallet.into(),
            path: path.into(),
        },
        _ => return Err(WalletError::Input),
    };
    let request = Create {
        name: name.into(),
        curve,
        origin,
        policy,
    };
    request.validate()?;
    Ok(request)
}

fn check_selection(expected: Option<&SignerSummary>, actual: &SignerSummary) -> Result<()> {
    if expected.is_some_and(|old| old.conflicts_with(actual)) {
        return Err(WalletError::PublicKey);
    }
    Ok(())
}

#[derive(Default)]
struct Selection(Option<(SignerSummary, core_foundation::data::CFData)>);

impl Selection {
    fn accept(
        &mut self,
        name: &str,
        checked: macos::CheckedSigner,
        cached: Option<&SignerSummary>,
    ) -> Result<SignerKey> {
        let summary = checked.record.summary(name, None)?;
        check_selection(cached, &summary)?;
        if let Some((previous, reference)) = &self.0 {
            if *reference != checked.reference {
                return Err(WalletError::PublicKey);
            }
            check_selection(Some(previous), &summary)?;
        }
        self.0 = Some((summary, checked.reference));
        Ok(checked.record.key)
    }

    fn read(&mut self, vault: &Vault, name: &str, context: &AuthContext) -> Result<SignerKey> {
        let cached = SignerCatalog::for_group(&vault.group)?.selection(name)?;
        let checked = vault.read_signer(name, context)?;
        self.accept(name, checked, cached.as_ref())
    }
}

fn signature_response(name: &str, key: &SignerKey, payload: &[u8]) -> Result<serde_json::Value> {
    let mut response = public_info(name, key)?;
    match key.curve {
        Curve::Ed25519 => {
            if !valid_signer_payload_len(payload.len()) {
                return Err(WalletError::Input);
            }
            let signature = SigningKey::from_bytes(&key.secret).sign(payload);
            response["signature"] = encode_hex(&signature.to_bytes()).into();
        }
        Curve::Secp256k1 => {
            let digest: &[u8; SECP256K1_DIGEST_BYTES] =
                payload.try_into().map_err(|_| WalletError::Input)?;
            let (signature, recovery) = wallet_crypto::secp256k1_sign_prehash(&key.secret, digest)
                .ok_or(WalletError::Corrupt)?;
            response["signature"] = encode_hex(&signature).into();
            response["recoveryId"] = recovery.into();
        }
    }
    Ok(response)
}

/// Short payloads, such as a 32-byte digest, are shown in full; longer ones by digest.
fn describe(payload: &[u8]) -> String {
    if payload.len() <= SECP256K1_DIGEST_BYTES {
        format!("Payload: {}", encode_hex(payload))
    } else {
        format!("SHA3-256: {}", encode_hex(&Sha3_256::digest(payload)))
    }
}

fn sign_reason(name: &str, payload: &[u8]) -> String {
    format!(
        "sign {} unverified bytes with signer \"{name}\"\n{}",
        payload.len(),
        describe(payload)
    )
}

fn duration(seconds: u64) -> String {
    match seconds {
        60 => "1 minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        1 => "1 second".into(),
        s => format!("{s} seconds"),
    }
}

fn session_reason(name: &str, payload: &[u8], ttl: u64) -> String {
    format!(
        "start a signing session with signer \"{name}\". For {}, this process can sign any payload without asking again.\nFirst request: {} bytes, {}",
        duration(ttl),
        payload.len(),
        describe(payload)
    )
}

fn session(vault: &Vault, name: &str, requested_ttl: u64) -> Result<()> {
    macos::initialize_accessory()?;
    let mut input = crate::session_input(&std::io::stdin())?;
    let mut pinned = Selection::default();
    while let Some(frame) = crate::read_frame(&mut input, MAX_FRAME_BYTES)? {
        let auth = &mut input.get_mut().auth;
        let payload = parse_frame(&frame)?;
        objc2::rc::autoreleasepool(|_| -> Result<()> {
            // The saved setting is an upper bound and also applies to running sessions.
            let ttl = requested_ttl.min(vault.signer_authentication_ttl()?);
            let reason = if ttl == 0 {
                sign_reason(name, &payload)
            } else {
                session_reason(name, &payload, ttl)
            };
            let context = auth.context(&reason, Duration::from_secs(ttl), Instant::now());
            let key = pinned.read(vault, name, context);
            auth.complete(key.is_ok(), Instant::now());
            emit(&signature_response(name, &key?, &payload)?)
        })?;
    }
    Ok(())
}

pub fn run(vault: &Vault, operation: &str, name: &str, args: &[String]) -> Result<()> {
    model::validate_name(name)?;
    match (operation, args) {
        ("create" | "derive" | "import", args) => {
            let request = parse_create(operation, name, args)?;
            if request.policy == Policy::Exportable || operation == "derive" {
                macos::require_graphics()?;
                macos::initialize_accessory()?;
            }
            let imported = (request.origin == SignerOrigin::Imported)
                .then(|| import::stdin_key(request.curve))
                .transpose()?;
            let created = request.execute(vault, imported)?;
            let mut response = public_response(&created.summary);
            if let SignerOrigin::Derived { wallet, path } = request.origin {
                response["wallet"] = wallet.into();
                response["path"] = path.into();
            }
            if !created.cached {
                response["cacheUpdated"] = false.into();
            }
            emit(&response)
        }
        ("public-key", []) => {
            macos::initialize_accessory()?;
            let context =
                AuthContext::new(&format!("read the public key of signer \"{name}\""), false);
            emit(&public_info(
                name,
                &Selection::default().read(vault, name, &context)?,
            )?)
        }
        ("sign", []) => {
            let payload = read_payload(std::io::stdin().lock())?;
            macos::initialize_accessory()?;
            let context = AuthContext::new(&sign_reason(name, &payload), false);
            let key = Selection::default().read(vault, name, &context)?;
            emit(&signature_response(name, &key, &payload)?)
        }
        ("session", args) => session(vault, name, parse_session_ttl(args)?),
        ("delete", []) => {
            macos::require_graphics()?;
            macos::initialize_accessory()?;
            let updated = SignerCatalog::for_group(&vault.group)?
                .remove_after(name, |cached| vault.delete_signer(name, None, cached))?;
            let mut response = serde_json::json!({"name":name,"deleted":true});
            if !updated {
                response["cacheUpdated"] = false.into();
            }
            emit(&response)
        }
        _ => Err(WalletError::Input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    fn bytes_from_hex(value: &serde_json::Value) -> Vec<u8> {
        wallet_crypto::decode_hex(value.as_str().unwrap()).unwrap()
    }

    #[test]
    fn signer_session_pins_key_reference_instance_and_policy_without_trusting_cache() {
        use core_foundation::data::CFData;
        use model::record::{Identity, Record, Source};
        let checked = |id, reference, byte, policy| macos::CheckedSigner {
            record: Record {
                key: SignerKey {
                    curve: Curve::Ed25519,
                    secret: Zeroizing::new([byte; 32]),
                },
                identity: Identity {
                    instance: [id; 16],
                    policy,
                    source: Source::Random,
                },
            },
            reference: CFData::from_buffer(&[reference]),
        };
        let mut session = Selection::default();
        let original = || checked(1, 2, 17, Policy::SignOnly);
        let first = session.accept("bot", original(), None).unwrap();
        let expected = signature_response("bot", &first, b"test").unwrap();
        let cached = SignerSummary::from_key("bot", &first, Some(SignerOrigin::Random)).unwrap();
        let again = session.accept("bot", original(), Some(&cached)).unwrap();
        assert_eq!(
            signature_response("bot", &again, b"test").unwrap(),
            expected
        );
        for replacement in [
            checked(3, 2, 17, Policy::SignOnly),
            checked(1, 4, 17, Policy::SignOnly),
            checked(1, 2, 18, Policy::SignOnly),
            checked(1, 2, 17, Policy::Exportable),
        ] {
            assert!(matches!(
                session.accept("bot", replacement, None),
                Err(WalletError::PublicKey)
            ));
        }
        let mut forged = cached;
        forged.public_key = Some(format!("0x{}", "ab".repeat(32)));
        assert!(matches!(
            Selection::default().accept("bot", original(), Some(&forged)),
            Err(WalletError::PublicKey)
        ));
        assert!(session.accept("other", original(), None).is_err());
    }

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn creation_defaults_and_export_choices_ignore_option_order() {
        let default = parse_create("create", "bot", &[]).unwrap();
        assert_eq!(default.curve, Curve::Ed25519);
        assert_eq!(default.policy, Policy::SignOnly);
        for (op, base) in [
            ("create", "--curve secp256k1"),
            ("import", "--curve secp256k1"),
            ("derive", "--path m/0 --curve secp256k1 --wallet test"),
        ] {
            let export = |choice: &str| {
                let mut options = vec!["--exportable".into(), choice.into()];
                options.extend(args(base));
                parse_create(op, "bot", &options)
            };
            let request = export("yes").unwrap();
            assert_eq!(request.curve, Curve::Secp256k1);
            assert_eq!(request.policy, Policy::Exportable);
            assert_eq!(export("no").unwrap().policy, Policy::SignOnly);
            for bad in ["", "YES", "true", "yes ", "--curve"] {
                assert_eq!(export(bad), Err(WalletError::Input), "{op} {bad:?}");
            }
        }
    }

    #[test]
    fn creation_rejects_invalid_options_and_requests() {
        for (op, line) in [
            ("export", ""),
            ("create", "curve ed25519"),
            ("create", "--curve"),
            ("create", "--curve bad"),
            ("create", "--policy yes"),
            ("create", "--exportable=yes"),
            ("create", "--exportable yes --exportable no"),
            ("create", "--exportable no --exportable no"),
            ("create", "--wallet test"),
            ("create", "--path m/0'"),
            ("import", ""),
            ("import", "--curve bad"),
            ("import", "--curve ed25519 --key secret"),
            ("import", "--curve ed25519 --wallet test"),
            ("import", "--curve ed25519 --path m/0'"),
            ("import", "--curve ed25519 --curve secp256k1"),
            ("derive", "--path m/0' --wallet test"),
            ("derive", "--path m/0' --curve ed25519"),
            ("derive", "--wallet test --curve ed25519"),
            ("derive", "--wallet test --curve ed25519 --path m/0"),
            ("derive", "--wallet --test --curve ed25519 --path m/0'"),
        ] {
            let result = parse_create(op, "bot", &args(line));
            assert_eq!(result, Err(WalletError::Input), "{op} {line:?}");
        }
    }

    #[test]
    fn signing_input_is_bounded_and_preserves_exact_bytes() {
        assert_eq!(read_payload(&[][..]), Err(WalletError::Input));
        assert_eq!(
            read_payload(&[0; MAX_SIGNER_PAYLOAD_BYTES + 1][..]),
            Err(WalletError::Input)
        );
        let mut payload = [0; MAX_SIGNER_PAYLOAD_BYTES];
        payload[1] = b'\n';
        payload[2] = 255;
        assert_eq!(read_payload(&payload[..]).unwrap(), payload);
    }

    #[test]
    fn signature_response_verifies_against_the_reported_address() {
        let key = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([17; 32]),
        };
        let payload = read_payload(&b"test\x00\n"[..]).unwrap();
        let response = signature_response("agent", &key, &payload).unwrap();
        assert_eq!(response["name"], "agent");
        assert_eq!(response["curve"], "ed25519");

        let address = response["address"].as_str().unwrap();
        let public_key: [u8; 32] = bs58::decode(address)
            .into_vec()
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(bytes_from_hex(&response["publicKey"]), public_key);
        let public_key = solana_ed25519::ed_sigs::VerificationKey::try_from(public_key).unwrap();

        let signature: [u8; 64] = bytes_from_hex(&response["signature"]).try_into().unwrap();
        let signature = solana_ed25519::ed_sigs::Signature::from(signature);

        assert!(public_key.verify(&signature, b"test\x00\n").is_ok());
        assert!(public_key.verify(&signature, b"test").is_err());
    }

    #[test]
    fn secp256k1_signs_exactly_one_digest_and_reports_recovery() {
        let key = SignerKey {
            curve: Curve::Secp256k1,
            secret: Zeroizing::new([17; 32]),
        };
        let digest = [7; 32];
        let response = signature_response("evm", &key, &digest).unwrap();
        assert_eq!(response["curve"], "secp256k1");
        assert!(response.get("address").is_none());
        let public_key = bytes_from_hex(&response["publicKey"]);
        assert_eq!(public_key.len(), 33);
        let (expected, recovery) =
            wallet_crypto::secp256k1_sign_prehash(&key.secret, &digest).unwrap();
        assert_eq!(bytes_from_hex(&response["signature"]), expected);
        assert_eq!(response["recoveryId"], recovery);
        for payload in [&[7; 31][..], &[7; 33][..]] {
            assert_eq!(
                signature_response("evm", &key, payload),
                Err(WalletError::Input)
            );
        }
    }

    #[test]
    fn session_frames_carry_one_hex_payload() {
        assert_eq!(parse_frame(br#"{"payload":"0xfF"}"#).unwrap(), [255]);
        assert_eq!(parse_frame(br#"{"payload":"0x00ff"}"#).unwrap(), [0, 255]);
        let largest = format!(
            r#"{{"payload":"0x{}"}}"#,
            "ab".repeat(MAX_SIGNER_PAYLOAD_BYTES)
        );
        assert!(largest.len() <= MAX_FRAME_BYTES);
        assert_eq!(
            parse_frame(largest.as_bytes()).unwrap().len(),
            MAX_SIGNER_PAYLOAD_BYTES
        );
        for invalid in [
            &br#"{"payload":"0x"}"#[..],
            br#"["0x01"]"#,
            br#"  ["0x01"]"#,
            br#"{"payload":"0x01","payload":"0x02"}"#,
            br#"{"payload":"00ff"}"#,
            br#"{"payload":"0Xff"}"#,
            br#"{"payload":"0x0ff"}"#,
            br#"{"payload":"0xzz"}"#,
            br#"{"payload":"0x00","extra":1}"#,
            br"{}",
        ] {
            assert_eq!(parse_frame(invalid), Err(WalletError::Input));
        }
        let too_large = format!(
            r#"{{"payload":"0x{}"}}"#,
            "ab".repeat(MAX_SIGNER_PAYLOAD_BYTES + 1)
        );
        assert_eq!(parse_frame(too_large.as_bytes()), Err(WalletError::Input));
    }

    #[test]
    fn commands_without_options_reject_extra_arguments() {
        let vault = Vault {
            group: String::new(),
        };
        for op in ["public-key", "sign", "delete"] {
            for line in ["extra", "--ttl 1"] {
                let result = run(&vault, op, "bot", &args(line));
                assert_eq!(result, Err(WalletError::Input), "{op} {line}");
            }
        }
    }

    #[test]
    fn session_ttl_defaults_to_app_limit_or_accepts_one_decimal_u64() {
        assert_eq!(parse_session_ttl(&[]), Ok(u64::MAX));
        let ttl = |s: &str| parse_session_ttl(&["--ttl".into(), s.into()]);
        assert_eq!(ttl("0"), Ok(0));
        assert_eq!(ttl("00300"), Ok(300));
        assert_eq!(ttl("18446744073709551615"), Ok(u64::MAX));
        for bad in ["", "-1", "1.5", "+3", " 1", "１", "18446744073709551616"] {
            assert_eq!(ttl(bad), Err(WalletError::Input), "{bad:?}");
        }
        for line in ["--ttl", "--other 1", "--ttl 1 extra", "--ttl 1 --ttl 2"] {
            let result = parse_session_ttl(&args(line));
            assert_eq!(result, Err(WalletError::Input), "{line}");
        }
    }

    #[test]
    fn prompts_show_short_payloads_and_the_session_window() {
        let digest = [0xab; 32];
        assert!(sign_reason("evm", &digest).contains(&encode_hex(&digest)));
        assert!(sign_reason("sol", &[0; 33]).contains("SHA3-256: 0x"));
        let reason = session_reason("evm", &digest, 300);
        assert!(reason.contains("For 5 minutes"));
        assert!(reason.contains(&encode_hex(&digest)));
        assert_eq!(duration(60), "1 minute");
        assert_eq!(duration(90), "90 seconds");
    }
}
