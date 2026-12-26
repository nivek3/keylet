//! Only decoded signer keys leave this module. Text is never part of a creation
//! request, a public summary, an error, or a command-line option.
use super::{Curve, Result, SignerKey, WalletError};
use crate::model::MAX_SECRET_BYTES;
use std::{
    fs::File,
    io::{IsTerminal, Read},
    os::fd::AsFd,
};
use zeroize::Zeroizing;

pub(super) fn stdin_key(curve: Curve) -> Result<SignerKey> {
    if std::io::stdin().is_terminal() {
        // Never prompt for an echoed private key.
        return Err(WalletError::Input);
    }
    // Bypass the process-wide stdin buffer, which would retain secret bytes.
    let fd = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|_| WalletError::Transport)?;
    read_key(curve, File::from(fd))
}

fn read_key(curve: Curve, input: impl Read) -> Result<SignerKey> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_SECRET_BYTES + 1));
    input
        .take((MAX_SECRET_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| WalletError::Transport)?;
    parse_key(
        curve,
        std::str::from_utf8(&bytes).map_err(|_| WalletError::Input)?,
    )
}

pub(crate) fn parse_key(curve: Curve, text: &str) -> Result<SignerKey> {
    if text.len() > MAX_SECRET_BYTES {
        return Err(WalletError::Input);
    }
    let text = text.trim_ascii();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    let mut secret = Zeroizing::new([0; 32]);
    if hex.len() == 64 {
        base16ct::mixed::decode(hex, &mut *secret).map_err(|_| WalletError::Input)?;
        if curve == Curve::Secp256k1 && wallet_crypto::secp256k1_public_key(&secret).is_none() {
            return Err(WalletError::Input);
        }
        return Ok(SignerKey { curve, secret });
    }
    if curve != Curve::Ed25519 {
        return Err(WalletError::Input);
    }

    // Solana exports contain seed || public key. Never silently discard a
    // mismatched public half or treat a Base58 address as a seed.
    let mut pair = Zeroizing::new([0; 64]);
    if let Some(array) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut values = array.split(',');
        for byte in pair.iter_mut() {
            *byte = serde_json::from_str(values.next().ok_or(WalletError::Input)?)
                .map_err(|_| WalletError::Input)?;
        }
        if values.next().is_some() {
            return Err(WalletError::Input);
        }
    } else if text.len() > 88 || bs58::decode(text).onto(pair.as_mut_slice()) != Ok(64) {
        return Err(WalletError::Input);
    }
    secret.copy_from_slice(&pair[..32]);
    let key = SignerKey { curve, secret };
    if key.public_bytes()? != pair[32..] {
        return Err(WalletError::Input);
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{
            SignerOrigin,
            record::{Identity, Policy, Record, Source},
        },
        signer::{parse_create, signature_response},
    };

    // RFC 8032 section 7.1, test 2.
    const SEED: &str = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
    const PUBLIC: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

    fn round_trip(curve: Curve, input: &str) -> SignerKey {
        let record = Record {
            identity: Identity {
                instance: [42; 16],
                policy: Policy::SignOnly,
                source: Source::Imported,
            },
            key: read_key(curve, input.as_bytes()).unwrap(),
        };
        let bytes = record.encode("group", "service", "bot").unwrap();
        let saved = Record::decode("group", "service", "bot", &bytes).unwrap();
        assert_eq!(saved.identity, record.identity);
        let summary = saved.summary("bot", None).unwrap();
        assert_eq!(summary.origin, Some(SignerOrigin::Imported));
        summary.validate().unwrap();
        saved.key
    }

    #[test]
    fn imported_ed25519_keypair_and_seed_sign_the_rfc_message_after_reload() {
        let raw = base16ct::lower::decode_vec(format!("{SEED}{PUBLIC}")).unwrap();
        for input in [
            SEED.to_string(),
            format!("0x{SEED}\r\n"),
            bs58::encode(&raw).into_string(),
            serde_json::to_string_pretty(&raw).unwrap(),
        ] {
            let key = round_trip(Curve::Ed25519, &input);
            let response = signature_response("bot", &key, &[0x72]).unwrap();
            assert_eq!(response["publicKey"], format!("0x{PUBLIC}"));
            assert_eq!(
                response["signature"],
                concat!(
                    "0x92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da",
                    "085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
                )
            );
            assert!(!response.to_string().contains(SEED));
        }
    }

    #[test]
    fn imported_secp256k1_scalar_matches_ethers_v6_after_reload() {
        // ethers SigningKey(1).sign(0x0707...07), recovered with recoverPublicKey.
        let input = format!("0x{:064x}\n", 1);
        let key = round_trip(Curve::Secp256k1, &input);
        let response = signature_response("bot", &key, &[7; 32]).unwrap();
        assert_eq!(
            response["publicKey"],
            "0x0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
        );
        assert_eq!(response["recoveryId"], 0);
        assert_eq!(
            response["signature"],
            concat!(
                "0x73a5c857e5738b8ea9bab7e4fb0de0bdd0d73030aca7e7e3f62ae97b6b4629e3",
                "729bad61cbeba1b0b9a0b9526dc6f359c9a5052616843e391a4a388f23607d15"
            )
        );
        assert!(signature_response("bot", &key, &[7; 31]).is_err());
    }

    #[test]
    fn import_fails_closed_on_bad_input_or_ambiguous_cli_arguments() {
        let mut raw = base16ct::lower::decode_vec(format!("{SEED}{PUBLIC}")).unwrap();
        raw[63] ^= 1;
        for input in [
            String::new(),
            "ff".repeat(31),
            "gg".repeat(32),
            "0x".into(),
            format!("{SEED}\n{SEED}"),
            format!("{SEED}{}", " ".repeat(MAX_SECRET_BYTES)),
            bs58::encode(&raw).into_string(),
            bs58::encode(&raw[32..]).into_string(),
            serde_json::to_string(&raw).unwrap(),
            "[256]".into(),
            "[1,2]".into(),
        ] {
            for curve in [Curve::Ed25519, Curve::Secp256k1] {
                assert!(matches!(
                    read_key(curve, input.as_bytes()),
                    Err(WalletError::Input)
                ));
            }
        }
        assert!(read_key(Curve::Ed25519, &[0xff; 64][..]).is_err());
        for scalar in [
            "00".repeat(32),
            "ff".repeat(32),
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141".into(),
        ] {
            assert!(parse_key(Curve::Secp256k1, &scalar).is_err());
        }
        for args in [
            vec![],
            vec!["--curve", "bad"],
            vec!["--curve", "ed25519", "--key", "secret"],
            vec!["--curve", "ed25519", "--path", "m/0'"],
            vec!["--curve", "ed25519", "--curve", "secp256k1"],
        ] {
            let args = args.into_iter().map(String::from).collect::<Vec<_>>();
            assert_eq!(
                parse_create("import", "bot", &args),
                Err(WalletError::Input)
            );
        }
    }
}
