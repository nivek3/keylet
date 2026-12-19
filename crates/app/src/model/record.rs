//! The one protected signer format. No fallback to unversioned keys.
use super::{Curve, Result, SignerKey, SignerOrigin, SignerSummary, WalletError, validate_name};
use sha3::{Digest, Sha3_256};
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"KLSR";
const VERSION: u8 = 1;
const DOMAIN: &[u8] = b"Keylet/LocalSigner/record/v1\0";
const SECRET: usize = 4 + 1 + 16 + 3;
const PUBLIC: usize = SECRET + 32;
const CHECK: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    #[default]
    SignOnly,
    Exportable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Random,
    Wallet,
    Imported,
}

impl From<&SignerOrigin> for Source {
    fn from(origin: &SignerOrigin) -> Self {
        match origin {
            SignerOrigin::Random => Self::Random,
            SignerOrigin::Imported => Self::Imported,
            SignerOrigin::Derived { .. } => Self::Wallet,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub instance: [u8; 16],
    pub policy: Policy,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Cached,
    Verified(Identity),
    Unavailable,
}

pub struct Record {
    pub identity: Identity,
    pub key: SignerKey,
}

// This detects corruption. It cannot authenticate a replacement record.
fn checksum(
    group: &str,
    service: &str,
    name: &str,
    fields: &[u8],
) -> Result<Zeroizing<[u8; CHECK]>> {
    validate_name(name).map_err(|_| WalletError::Corrupt)?;
    let mut hash = Sha3_256::new();
    hash.update(DOMAIN);
    for part in [group, service, name] {
        let len = u32::try_from(part.len()).map_err(|_| WalletError::Corrupt)?;
        if len == 0 {
            return Err(WalletError::Corrupt);
        }
        hash.update(len.to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(fields);
    let mut bytes = Zeroizing::new([0; CHECK]);
    hash.finalize_into((&mut *bytes).into());
    Ok(bytes)
}

impl Record {
    pub fn encode(&self, group: &str, service: &str, name: &str) -> Result<Zeroizing<Vec<u8>>> {
        let Identity {
            instance,
            policy,
            source,
        } = self.identity;
        if instance == [0; 16] {
            return Err(WalletError::Corrupt);
        }
        let public = self.key.public_bytes()?;
        // Reserve once before appending secret bytes. No abandoned allocations.
        let mut data = Zeroizing::new(Vec::with_capacity(PUBLIC + public.len() + CHECK));
        data.extend_from_slice(MAGIC);
        data.push(VERSION);
        data.extend_from_slice(&instance);
        data.push(match policy {
            Policy::SignOnly => 0,
            Policy::Exportable => 1,
        });
        data.push(match source {
            Source::Random => 0,
            Source::Wallet => 1,
            Source::Imported => 2,
        });
        data.push(match self.key.curve {
            Curve::Ed25519 => 0,
            Curve::Secp256k1 => 1,
        });
        data.extend_from_slice(&*self.key.secret);
        data.extend_from_slice(&public);
        let check = checksum(group, service, name, &data)?;
        data.extend_from_slice(&*check);
        Ok(data)
    }

    pub fn decode(group: &str, service: &str, name: &str, data: &[u8]) -> Result<Self> {
        if data.len() < PUBLIC + 32 + CHECK || &data[..4] != MAGIC || data[4] != VERSION {
            return Err(WalletError::Corrupt);
        }
        let instance = data[5..21].try_into().map_err(|_| WalletError::Corrupt)?;
        if instance == [0; 16] {
            return Err(WalletError::Corrupt);
        }
        let policy = match data[21] {
            0 => Policy::SignOnly,
            1 => Policy::Exportable,
            _ => return Err(WalletError::Corrupt),
        };
        let source = match data[22] {
            0 => Source::Random,
            1 => Source::Wallet,
            2 => Source::Imported,
            _ => return Err(WalletError::Corrupt),
        };
        let (curve, width) = match data[23] {
            0 => (Curve::Ed25519, 32),
            1 => (Curve::Secp256k1, 33),
            _ => return Err(WalletError::Corrupt),
        };
        if data.len() != PUBLIC + width + CHECK {
            return Err(WalletError::Corrupt);
        }
        let (fields, check) = data.split_at(PUBLIC + width);
        if checksum(group, service, name, fields)?.as_slice() != check {
            return Err(WalletError::Corrupt);
        }
        let mut secret = Zeroizing::new([0; 32]);
        secret.copy_from_slice(&fields[SECRET..PUBLIC]);
        let key = SignerKey { curve, secret };
        if key.public_bytes()? != fields[PUBLIC..] {
            return Err(WalletError::Corrupt);
        }
        Ok(Self {
            identity: Identity {
                instance,
                policy,
                source,
            },
            key,
        })
    }

    pub fn summary(&self, name: &str, previous: Option<&SignerSummary>) -> Result<SignerSummary> {
        let mut summary = SignerSummary::from_key(name, &self.key, None)?;
        summary.state = State::Verified(self.identity);
        summary.origin = match self.identity.source {
            Source::Random => Some(SignerOrigin::Random),
            Source::Imported => Some(SignerOrigin::Imported),
            Source::Wallet => SignerSummary::carry_origin(
                previous.filter(|s| {
                    s.name == name && matches!(s.origin, Some(SignerOrigin::Derived { .. }))
                }),
                self.key.curve,
                summary.public_key.as_deref().ok_or(WalletError::Corrupt)?,
            ),
        };
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(curve: Curve) -> Record {
        Record {
            identity: Identity {
                instance: [0x42; 16],
                policy: Policy::SignOnly,
                source: Source::Wallet,
            },
            key: SignerKey {
                curve,
                secret: Zeroizing::new([17; 32]),
            },
        }
    }

    fn decode(data: &[u8]) -> Result<Record> {
        Record::decode("group", "service", "bot", data)
    }

    fn reseal(data: &mut [u8]) {
        let (fields, check) = data.split_at_mut(data.len() - CHECK);
        check.copy_from_slice(&*checksum("group", "service", "bot", fields).unwrap());
    }

    #[test]
    fn rfc8032_first_vector_matches_independent_sha3_record_digest() {
        // The public RFC 8032 section 7.1 test seed. Expected digest computed
        // separately using hashlib.sha3_256 with the published public key.
        let mut record = fixture(Curve::Ed25519);
        base16ct::lower::decode(
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            &mut *record.key.secret,
        )
        .unwrap();
        let bytes = record.encode("group", "service", "bot").unwrap();
        let mut expected = Zeroizing::new([0; 32]);
        base16ct::lower::decode(
            "56c39585ab50097afa42dd395d7a95bdae288406a126de154c00ba91d7ebc0a1",
            &mut *expected,
        )
        .unwrap();
        assert!(bytes[PUBLIC + 32..] == expected[..]);
    }

    #[test]
    fn canonical_record_rejects_legacy_extra_truncated_and_single_byte_damage() {
        for (curve, tag, width) in [(Curve::Ed25519, 0, 32), (Curve::Secp256k1, 1, 33)] {
            let record = fixture(curve);
            let encoded = record.encode("group", "service", "bot").unwrap();
            assert_eq!(encoded.len(), PUBLIC + width + CHECK);
            assert_eq!(&encoded[..5], b"KLSR\x01");
            assert_eq!(&encoded[21..24], &[0, 1, tag]);
            assert_eq!(
                &encoded[PUBLIC..PUBLIC + width],
                record.key.public_bytes().unwrap()
            );
            let decoded = decode(&encoded).unwrap();
            assert_eq!(decoded.key.curve, curve);
            assert!(decoded.key.secret.as_slice() == record.key.secret.as_slice());
            assert_eq!(decoded.identity, record.identity);
            for i in 0..encoded.len() {
                assert!(decode(&encoded[..i]).is_err());
                let mut altered = encoded.clone();
                altered[i] ^= 1;
                assert!(decode(&altered).is_err(), "byte {i}");
            }
            let mut extra = encoded.clone();
            extra.push(0);
            assert!(decode(&extra).is_err());
            let mut legacy = [9; 33];
            legacy[0] = tag;
            assert!(decode(&legacy).is_err());
            for (g, s, n) in [
                ("other", "service", "bot"),
                ("group", "other", "bot"),
                ("group", "service", "bob"),
                ("groups", "ervice", "bot"),
            ] {
                assert!(Record::decode(g, s, n, &encoded).is_err());
            }
        }
    }

    #[test]
    fn checksum_alone_never_accepts_unknown_fields_or_wrong_public_key() {
        for curve in [Curve::Ed25519, Curve::Secp256k1] {
            let encoded = fixture(curve).encode("group", "service", "bot").unwrap();
            for index in [0, 4, 21, 22, 23, PUBLIC] {
                let mut bad = encoded.clone();
                bad[index] ^= 0x80;
                reseal(&mut bad);
                assert!(decode(&bad).is_err(), "invalid field {index}");
            }
            let mut zero_id = encoded.clone();
            zero_id[5..21].fill(0);
            reseal(&mut zero_id);
            assert!(decode(&zero_id).is_err());
            for fill in [0, 18, 255] {
                let mut replacement = encoded.clone();
                replacement[SECRET..PUBLIC].fill(fill);
                assert!(decode(&replacement).is_err());
                reseal(&mut replacement);
                assert!(decode(&replacement).is_err());
            }
        }
    }

    #[test]
    fn cache_is_display_only_and_cannot_recreate_policy() {
        let mut record = fixture(Curve::Ed25519);
        record.identity.policy = Policy::Exportable;
        let mut cached = record.summary("bot", None).unwrap();
        let bytes = serde_json::to_vec(&cached).unwrap();
        let json = std::str::from_utf8(&bytes).unwrap();
        for forbidden in [
            "state",
            "instance",
            "policy",
            "secret",
            "checksum",
            "Exportable",
        ] {
            assert!(!json.contains(forbidden));
        }
        let loaded: SignerSummary = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded.state, State::Cached);
        assert!(
            serde_json::from_str::<SignerSummary>(r#"{"name":"bot","policy":"Exportable"}"#)
                .is_err()
        );
        cached.origin = Some(SignerOrigin::Random);
        let current = record.summary("bot", Some(&cached)).unwrap();
        assert_eq!(current.origin, None);
        assert!(cached.conflicts_with(&current));
        record.identity.instance[0] ^= 1;
        assert!(current.conflicts_with(&record.summary("bot", None).unwrap()));
    }
}
