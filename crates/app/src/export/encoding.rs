//! Secret material has no Display, Debug, Serialize or Clone implementation.
use super::{Error, Result};
use crate::model::{Curve, SignerKey};
use zeroize::Zeroizing;

pub(super) struct Encoded(Zeroizing<Vec<u8>>);

impl Encoded {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn new(key: &SignerKey, public: &[u8]) -> Result<Self> {
        let mut bytes = Zeroizing::new(vec![0; 88]);
        let len = match key.curve {
            Curve::Ed25519 => {
                if public.len() != 32 {
                    return Err(Error::Denied);
                }
                let mut raw = Zeroizing::new([0; 64]);
                raw[..32].copy_from_slice(&*key.secret);
                raw[32..].copy_from_slice(public);
                bs58::encode(raw.as_slice())
                    .onto(bytes.as_mut_slice())
                    .map_err(|_| Error::Denied)?
            }
            Curve::Secp256k1 => {
                bytes[..2].copy_from_slice(b"0x");
                base16ct::lower::encode(&*key.secret, &mut bytes[2..66])
                    .map_err(|_| Error::Denied)?;
                66
            }
        };
        bytes.truncate(len);
        let encoded = Self(bytes);
        encoded.check(key, public)?;
        Ok(encoded)
    }

    fn check(&self, key: &SignerKey, public: &[u8]) -> Result<()> {
        let mut decoded = Zeroizing::new([0; 64]);
        match key.curve {
            Curve::Ed25519 => {
                let n = bs58::decode(self.bytes())
                    .onto(decoded.as_mut_slice())
                    .map_err(|_| Error::Denied)?;
                if n != 64 || &decoded[32..] != public {
                    return Err(Error::Denied);
                }
            }
            Curve::Secp256k1 => {
                let hex = self
                    .bytes()
                    .strip_prefix(b"0x")
                    .filter(|s| s.len() == 64)
                    .ok_or(Error::Denied)?;
                base16ct::lower::decode(hex, &mut decoded[..32]).map_err(|_| Error::Denied)?;
            }
        }
        if decoded[..32] != key.secret[..]
            || key.public_bytes().map_err(|_| Error::Denied)? != public
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ed25519_checks_seed_and_all_public_bytes() {
        let key = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([17; 32]),
        };
        let mut public = key.public_bytes().unwrap();
        let text = Encoded::new(&key, &public).unwrap();
        let mut raw = Zeroizing::new([0; 64]);
        assert_eq!(
            bs58::decode(text.bytes()).onto(raw.as_mut_slice()).unwrap(),
            64
        );
        assert!(raw[..32] == key.secret[..] && raw[32..] == public);
        public[31] ^= 1;
        assert!(text.check(&key, &public).is_err());
        assert!(Encoded::new(&key, &public).is_err());
    }

    #[test]
    fn secp_preserves_leading_zeros_rejects_invalid_scalars_and_wrong_compressed_key() {
        let mut key = SignerKey {
            curve: Curve::Secp256k1,
            secret: Zeroizing::new([0; 32]),
        };
        key.secret[31] = 0xab;
        let mut public = key.public_bytes().unwrap();
        let mut text = Encoded::new(&key, &public).unwrap();
        assert!(
            text.bytes() == b"0x00000000000000000000000000000000000000000000000000000000000000ab"
        );
        text.0[65] = b'B';
        assert!(text.check(&key, &public).is_err());
        public[0] ^= 1;
        assert!(Encoded::new(&key, &public).is_err());
        for scalar in [
            "0000000000000000000000000000000000000000000000000000000000000000",
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141",
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        ] {
            base16ct::lower::decode(scalar, &mut *key.secret).unwrap();
            assert!(Encoded::new(&key, &public).is_err());
        }
    }
}
