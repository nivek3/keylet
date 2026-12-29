//! Deletion only. Legacy bytes never become a verified signer or leave this module.
use super::{AuthContext, CFData, Dict, Result, SignerSummary, Vault, WalletError, symbol};
use crate::model::{Curve, SignerKey, SignerOrigin};
use sha3::{Digest, Sha3_256};
use zeroize::Zeroizing;

/// Keep only public information and the exact item reference across the confirmation UI.
#[derive(PartialEq)]
pub(crate) struct LegacySigner {
    summary: SignerSummary,
    reference: CFData,
}

impl LegacySigner {
    pub(crate) fn summary(&self) -> &SignerSummary {
        &self.summary
    }

    fn remove_matching(
        &self,
        current: Result<Self>,
        delete: impl FnOnce(&CFData) -> Result<()>,
    ) -> Result<()> {
        if current? != *self {
            return Err(WalletError::PublicKey);
        }
        delete(&self.reference)
    }
}

impl Vault {
    pub(crate) fn review_legacy_signer(
        &self,
        name: &str,
        cached: &SignerSummary,
    ) -> Result<LegacySigner> {
        let context = AuthContext::new(
            &format!("review legacy signer \"{name}\" for deletion"),
            false,
        );
        let query = self.signer_query(name, &context)?;
        let item = super::dictionary(&Self::copy_item(&query)?)?;
        self.check_legacy_signer(name, cached, &item)
    }

    pub(super) fn check_legacy_signer(
        &self,
        name: &str,
        cached: &SignerSummary,
        item: &Dict,
    ) -> Result<LegacySigner> {
        let (data, reference) = self.signer_data(name, item)?;
        // Pre-KLSR records contained exactly one curve tag and a 32-byte key.
        let (tag, bytes) = data.bytes().split_first().ok_or(WalletError::Corrupt)?;
        let curve = match tag {
            0 => Curve::Ed25519,
            1 => Curve::Secp256k1,
            _ => return Err(WalletError::Corrupt),
        };
        if bytes.len() != 32 {
            return Err(WalletError::Corrupt);
        }
        let mut secret = Zeroizing::new([0; 32]);
        secret.copy_from_slice(bytes);
        let key = SignerKey { curve, secret };
        let summary = SignerSummary::from_key(name, &key, None)?;
        drop(key);
        // Legacy data has no embedded public key. Require independent agreement
        // with all cached public fields, including the Solana address when present.
        if cached.name != name
            || cached.curve != summary.curve
            || cached.public_key != summary.public_key
            || cached.address != summary.address
            || matches!(cached.origin, Some(SignerOrigin::Imported))
        {
            return Err(WalletError::PublicKey);
        }
        // Later legacy releases also bound the serialized summary to this item.
        // SAFETY: the Security constant lives for the process.
        if let Some(value) = item.find(unsafe { symbol(super::super::kSecAttrGeneric) }) {
            let fingerprint = value.downcast::<CFData>().ok_or(WalletError::Corrupt)?;
            let encoded = serde_json::to_vec(cached).map_err(|_| WalletError::Catalog)?;
            if fingerprint.bytes() != &Sha3_256::digest(encoded)[..] {
                return Err(WalletError::PublicKey);
            }
        }
        Ok(LegacySigner { summary, reference })
    }

    pub(crate) fn delete_legacy_signer(
        &self,
        reviewed: &LegacySigner,
        cached: &SignerSummary,
    ) -> Result<()> {
        let name = &reviewed.summary.name;
        let context = AuthContext::new(
            &format!("permanently delete legacy signer \"{name}\""),
            false,
        );
        let current = Self::signer_by_reference(&reviewed.reference, &context)
            .and_then(|item| self.check_legacy_signer(name, cached, &item));
        reviewed.remove_matching(current, |reference| {
            Self::delete_signer_reference(reference, &context)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::record::State;

    impl LegacySigner {
        pub(crate) fn fixture() -> Self {
            let key = SignerKey {
                curve: Curve::Ed25519,
                secret: Zeroizing::new([17; 32]),
            };
            Self {
                summary: SignerSummary::from_key("test-old", &key, None).unwrap(),
                reference: CFData::from_buffer(b"original"),
            }
        }
    }

    #[test]
    fn legacy_deletion_requires_same_item_and_key_after_authentication() {
        let reviewed = LegacySigner::fixture();
        assert_eq!(reviewed.summary().state, State::Cached);
        let mut replacement = LegacySigner::fixture();
        replacement.reference = CFData::from_buffer(b"replacement");
        let mut changed = LegacySigner::fixture();
        changed.summary.public_key = None;
        for current in [
            Err(WalletError::Cancelled),
            Err(WalletError::Authentication),
            Err(WalletError::Missing),
            Ok(replacement),
            Ok(changed),
        ] {
            assert!(
                reviewed
                    .remove_matching(current, |_| panic!("unexpected deletion"))
                    .is_err()
            );
        }
        let mut removed = false;
        reviewed
            .remove_matching(Ok(LegacySigner::fixture()), |reference| {
                assert_eq!(reference.bytes(), b"original");
                removed = true;
                Ok(())
            })
            .unwrap();
        assert!(removed);
    }
}
