use zeroize::Zeroizing;
pub(super) fn matches_public(bytes: &[u8], public: &[u8]) -> bool {
    let mut raw = Zeroizing::new([0u8; 64]);
    match public.len() {
        32 => {
            if bs58::decode(bytes).onto(raw.as_mut_slice()) != Ok(64) || &raw[32..] != public {
                return false;
            }
            let Ok(seed) = <&[u8; 32]>::try_from(&raw[..32]) else {
                return false;
            };
            let key: [u8; 32] = solana_ed25519::ed_sigs::SigningKey::from_bytes(seed)
                .verification_key()
                .into();
            key == public
        }
        33 => {
            let Some(digits) = bytes.strip_prefix(b"0x").filter(|s| s.len() == 64) else {
                return false;
            };
            let mut scalar = Zeroizing::new([0; 32]);
            base16ct::lower::decode(digits, &mut *scalar).is_ok()
                && wallet_crypto::secp256k1_public_key(&scalar).is_some_and(|key| key == public)
        }
        _ => false,
    }
}

#[test]
fn independent_lab_recipient_rejects_wrong_key_suffix_and_trailing_bytes() {
    let mut raw = Zeroizing::new([0; 64]);
    let seed = [13; 32];
    raw[..32].copy_from_slice(&seed);
    let ed: [u8; 32] = solana_ed25519::ed_sigs::SigningKey::from_bytes(&seed)
        .verification_key()
        .into();
    raw[32..].copy_from_slice(&ed);
    let mut text = Zeroizing::new(bs58::encode(&*raw).into_vec());
    assert!(matches_public(&text, &ed));
    text.push(10);
    assert!(!matches_public(&text, &ed));
    raw[63] ^= 1;
    assert!(!matches_public(&bs58::encode(&*raw).into_vec(), &ed));
    let secp = wallet_crypto::secp256k1_public_key(&seed).unwrap();
    let mut text = Zeroizing::new(wallet_crypto::encode_hex(&seed).into_bytes());
    assert!(matches_public(&text, &secp));
    text[65] = b'f';
    assert!(!matches_public(&text, &secp));
}
