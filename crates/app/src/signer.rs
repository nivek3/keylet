mod create;
mod import;
use crate::model::record::Policy;
use crate::{
    catalog::SignerCatalog,
    emit,
    macos::{self, AuthContext, AuthenticationSession, Vault},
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
    os::fd::FromRawFd,
    time::{Duration, Instant},
};
use wallet_crypto::{MAX_SIGNER_PAYLOAD_BYTES, SECP256K1_DIGEST_BYTES, decode_hex, encode_hex};

/// A session frame `{"payload":"0x…"}` holding the largest payload.
const MAX_FRAME_BYTES: usize = 2 * MAX_SIGNER_PAYLOAD_BYTES + 64;

/// Parse `--key value` pairs, rejecting unknown and repeated keys.
fn parse_options<'a>(args: &'a [String], allowed: &[&str]) -> Result<Vec<(&'a str, &'a str)>> {
    if !args.len().is_multiple_of(2) {
        return Err(WalletError::Input);
    }
    let mut options: Vec<(&str, &str)> = Vec::new();
    for pair in args.chunks(2) {
        let key = pair[0].strip_prefix("--").ok_or(WalletError::Input)?;
        if !allowed.contains(&key) || options.iter().any(|(seen, _)| *seen == key) {
            return Err(WalletError::Input);
        }
        options.push((key, &pair[1]));
    }
    Ok(options)
}

fn option<'a>(options: &[(&str, &'a str)], key: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| *value)
}

fn parse_seconds(text: &str) -> Result<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(WalletError::Input);
    }
    text.parse().map_err(|_| WalletError::Input)
}

fn read_payload(input: impl Read) -> Result<Vec<u8>> {
    let mut payload = Vec::new();
    input
        .take((MAX_SIGNER_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut payload)
        .map_err(|_| WalletError::Transport)?;
    if payload.is_empty() || payload.len() > MAX_SIGNER_PAYLOAD_BYTES {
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
    // Serde also accepts positional arrays for structs. Require a JSON object,
    // retaining the derived deserializer's duplicate and unknown field checks.
    if !frame.trim_ascii_start().starts_with(b"{") {
        return Err(WalletError::Input);
    }
    let request: SessionRequest = serde_json::from_slice(frame).map_err(|_| WalletError::Input)?;
    let payload = decode_hex(&request.payload).ok_or(WalletError::Input)?;
    if payload.is_empty() || payload.len() > MAX_SIGNER_PAYLOAD_BYTES {
        return Err(WalletError::Input);
    }
    Ok(payload)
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
    let allowed: &[&str] = match operation {
        "create" | "import" => &["curve", "exportable"],
        "derive" => &["curve", "exportable", "wallet", "path"],
        _ => return Err(WalletError::Input),
    };
    let opts = parse_options(args, allowed)?;
    let need = |key: &str| option(&opts, key).ok_or(WalletError::Input);
    let policy = match option(&opts, "exportable") {
        Some("yes") => Policy::Exportable,
        None | Some("no") => Policy::SignOnly,
        _ => return Err(WalletError::Input),
    };
    let curve = match option(&opts, "curve") {
        None if operation == "create" => Curve::Ed25519,
        Some(s) => s.parse().map_err(|_| WalletError::Input)?,
        None => return Err(WalletError::Input),
    };
    let origin = if operation == "derive" {
        SignerOrigin::Derived {
            wallet: need("wallet")?.into(),
            path: need("path")?.into(),
        }
    } else if operation == "import" {
        SignerOrigin::Imported
    } else {
        SignerOrigin::Random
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
            if payload.is_empty() || payload.len() > MAX_SIGNER_PAYLOAD_BYTES {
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
    let mut auth = AuthenticationSession::default();
    let mut pinned = Selection::default();
    // Read unbuffered so polling the descriptor sees every byte not yet consumed.
    // SAFETY: fd 0 is this process's stdin and nothing else here reads it; ManuallyDrop keeps the File from closing it.
    let mut input = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    while let Some(frame) = crate::read_frame(&mut *input, &mut auth, Some(0), MAX_FRAME_BYTES)? {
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
    match operation {
        "create" | "derive" | "import" => {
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
        "public-key" => {
            parse_options(args, &[])?;
            macos::initialize_accessory()?;
            let context =
                AuthContext::new(&format!("read the public key of signer \"{name}\""), false);
            emit(&public_info(
                name,
                &Selection::default().read(vault, name, &context)?,
            )?)
        }
        "sign" => {
            parse_options(args, &[])?;
            let payload = read_payload(std::io::stdin().lock())?;
            macos::initialize_accessory()?;
            let context = AuthContext::new(&sign_reason(name, &payload), false);
            let key = Selection::default().read(vault, name, &context)?;
            emit(&signature_response(name, &key, &payload)?)
        }
        "session" => {
            let options = parse_options(args, &["ttl"])?;
            // Without --ttl, follow the app setting.
            let ttl = option(&options, "ttl").map_or(Ok(u64::MAX), parse_seconds)?;
            session(vault, name, ttl)
        }
        "delete" => {
            parse_options(args, &[])?;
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
        decode_hex(value.as_str().unwrap()).unwrap()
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

    #[test]
    fn strict_creation_options_reject_bad_export_choices_before_any_prompt() {
        for (op, base) in [
            ("create", vec![]),
            ("import", vec!["--curve", "ed25519"]),
            (
                "derive",
                vec!["--wallet", "test", "--curve", "ed25519", "--path", "m/0'"],
            ),
        ] {
            for bad in [
                vec!["--exportable"],
                vec!["--exportable", ""],
                vec!["--exportable", "YES"],
                vec!["--exportable", "true"],
                vec!["--exportable", "yes "],
                vec!["--exportable", "--curve"],
                vec!["--exportable", "yes", "--exportable", "no"],
                vec!["--exportable", "no", "--exportable", "no"],
                vec!["--exportable=yes"],
                vec!["--policy", "yes"],
            ] {
                let args = base
                    .iter()
                    .copied()
                    .chain(bad)
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                assert_eq!(parse_create(op, "agent", &args), Err(WalletError::Input));
            }
        }
        assert_eq!(
            parse_create("create", "bot", &[]).unwrap().policy,
            Policy::SignOnly
        );
        assert_eq!(parse_create("derive", "bot", &[]), Err(WalletError::Input));
        assert_eq!(parse_create("export", "bot", &[]), Err(WalletError::Input));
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
    fn options_reject_unknown_repeated_and_dangling_keys() {
        let args = |list: &[&str]| {
            list.iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        let given = args(&["--curve", "secp256k1"]);
        let options = parse_options(&given, &["curve"]).unwrap();
        assert_eq!(option(&options, "curve"), Some("secp256k1"));
        assert_eq!(option(&options, "path"), None);
        for invalid in [
            args(&["--curve"]),
            args(&["curve", "ed25519"]),
            args(&["--path", "m/0"]),
            args(&["--curve", "ed25519", "--curve", "secp256k1"]),
        ] {
            assert!(parse_options(&invalid, &["curve"]).is_err());
        }
        assert_eq!(parse_seconds("300"), Ok(300));
        for invalid in ["", "-1", "1.5", "+3", "99999999999999999999"] {
            assert!(parse_seconds(invalid).is_err());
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
