//! Data Protection Keychain boundary for Local Signers.
mod legacy;
pub(crate) use legacy::LegacySigner;

use super::{
    AuthContext, CFBoolean, CFData, CFString, CFType, Dict, NSApplication, Result, SIGNER_SERVICE,
    SignerSummary, TCFType, Vault, WalletError, dictionary, status, symbol,
};
use crate::model::{
    record::{Record, State},
    validate_name,
};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn};
use objc2_foundation::NSString;
use security_framework_sys::{
    access_control::kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    item::{
        kSecAttrAccessControl, kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService,
        kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword, kSecReturnAttributes,
        kSecReturnPersistentRef, kSecValueData,
    },
    keychain_item::SecItemDelete,
};
use std::{ptr, sync::Arc};

unsafe extern "C" {
    fn SessionGetInfo(session: u32, id: *mut u32, attributes: *mut u32) -> i32;
}

pub(crate) fn require_graphics() -> Result<MainThreadMarker> {
    let mtm = MainThreadMarker::new().ok_or(WalletError::Configuration)?;
    let mut flags = 0;
    // SAFETY: AuthSession.h defines callerSecuritySession = -1, sessionHasGraphicAccess = 0x10.
    // The optional session id is null and flags is a writable SessionAttributeBits.
    if unsafe { SessionGetInfo(u32::MAX, ptr::null_mut(), &raw mut flags) } != 0
        || flags & 0x10 == 0
    {
        return Err(WalletError::Configuration);
    }
    Ok(mtm)
}

pub(crate) fn confirm(title: &str, details: &str, accept: &str) -> Result<()> {
    let mtm = require_graphics()?;
    let _app = NSApplication::sharedApplication(mtm);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(details));
    // Return and Escape both cancel. Only an explicit second-button choice proceeds.
    let _ = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let _ = alert.addButtonWithTitle(&NSString::from_str(accept));
    if alert.runModal() == NSAlertSecondButtonReturn {
        Ok(())
    } else {
        Err(WalletError::Cancelled)
    }
}

pub(crate) struct CheckedSigner {
    pub record: Record,
    pub reference: CFData,
}

impl Vault {
    pub fn insert_signer(&self, name: &str, record: &Record) -> Result<()> {
        if record.identity.policy == crate::model::record::Policy::Exportable
            && !crate::lab::ENABLED
        {
            return Err(WalletError::Configuration);
        }
        validate_name(name)?;
        let bytes = record.encode(&self.group, SIGNER_SERVICE, name)?;
        // CFData retains the zeroizing allocation until the last reference is released.
        let data = CFData::from_arc(Arc::new(bytes));
        self.insert_protected(
            SIGNER_SERVICE,
            name,
            &format!("Keylet signer: {name}"),
            &data,
            None,
        )
    }

    fn signer_query(&self, name: &str, context: &AuthContext) -> Result<Vec<(CFString, CFType)>> {
        let mut q = self.protected_data_query(SIGNER_SERVICE, name, context)?;
        // SAFETY: the Security constants are process-lifetime CFStrings.
        unsafe {
            for attr in [kSecReturnAttributes, kSecReturnPersistentRef] {
                q.push((symbol(attr), CFBoolean::true_value().as_CFType()));
            }
        }
        Ok(q)
    }

    // The stored user-presence ACL can include the system's binding marker.
    // SecAccessControlSetBound is macOS SPI, not a public SDK contract.
    // Normalize only a fresh expected ACL. Never mutate the returned object,
    // an insertion ACL or the item itself. All constraints must still match.
    fn bound_presence_template() -> Result<CFType> {
        unsafe extern "C" {
            fn SecAccessControlSetBound(acl: core_foundation::base::CFTypeRef, bound: bool);
        }
        let template = Self::presence_acl()?;
        // SAFETY: presence_acl owns a newly created SecAccessControlRef.
        unsafe { SecAccessControlSetBound(template.as_CFTypeRef(), true) };
        Ok(template)
    }

    fn signer_data(&self, name: &str, item: &Dict) -> Result<(CFData, CFData)> {
        let acl = Self::presence_acl()?;
        // SAFETY: Security exports these keys for the process lifetime. The returned
        // objects remain owned by the dictionary through validation and decoding.
        unsafe {
            for (key, expected) in [
                (kSecAttrAccessGroup, CFString::new(&self.group).as_CFType()),
                (kSecAttrAccount, CFString::new(name).as_CFType()),
                (kSecAttrService, CFString::new(SIGNER_SERVICE).as_CFType()),
            ] {
                if *item.find(symbol(key)).ok_or(WalletError::Corrupt)? != expected {
                    return Err(WalletError::Corrupt);
                }
            }
            let sync = item
                .find(symbol(kSecAttrSynchronizable))
                .ok_or(WalletError::Corrupt)?;
            if *sync != CFBoolean::false_value().as_CFType()
                && sync
                    .downcast::<core_foundation::number::CFNumber>()
                    .is_none_or(|value| value != core_foundation::number::CFNumber::from(0i32))
            {
                return Err(WalletError::Corrupt);
            }
            let actual = item
                .find(symbol(kSecAttrAccessControl))
                .ok_or(WalletError::Corrupt)?;
            if *actual != acl && *actual != Self::bound_presence_template()? {
                return Err(WalletError::Corrupt);
            }
            // The query fixes the class and the ACL fixes the accessibility.
            for (key, expected) in [
                (kSecClass, kSecClassGenericPassword),
                (
                    super::kSecAttrAccessible,
                    kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                ),
            ] {
                if item
                    .find(symbol(key))
                    .is_some_and(|v| *v != symbol(expected).as_CFType())
                {
                    return Err(WalletError::Corrupt);
                }
            }
            let data = item
                .find(symbol(kSecValueData))
                .and_then(|v| v.downcast::<CFData>())
                .ok_or(WalletError::Corrupt)?;
            Ok((data, Self::persistent_reference(item)?))
        }
    }

    fn check_signer(&self, name: &str, item: &Dict) -> Result<CheckedSigner> {
        let (data, reference) = self.signer_data(name, item)?;
        let record = Record::decode(&self.group, SIGNER_SERVICE, name, data.bytes())?;
        Ok(CheckedSigner { record, reference })
    }

    pub fn read_signer(&self, name: &str, context: &AuthContext) -> Result<CheckedSigner> {
        let query = self.signer_query(name, context)?;
        // Missing/unclassifiable API output is a failed lookup, not evidence of a bad record.
        let output = Self::copy_item(&query).map_err(|e| {
            if e == WalletError::Corrupt {
                WalletError::Keychain
            } else {
                e
            }
        })?;
        self.check_signer(name, &dictionary(&output)?)
    }

    // An explicit owner check already succeeded for this action. Do not let
    // either Keychain lookup start another interactive authentication.
    pub fn verify_export(&self, name: &str, context: &AuthContext) -> Result<CheckedSigner> {
        // SAFETY: the LA reply has completed and this action owns its context.
        unsafe { context.0.setInteractionNotAllowed(true) };
        self.read_signer(name, context)
    }

    /// No account-based retry. Obtain attributes, reference and bytes together.
    pub fn read_export(
        &self,
        name: &str,
        reference: &CFData,
        context: &AuthContext,
    ) -> Result<CheckedSigner> {
        if !crate::lab::ENABLED {
            return Err(WalletError::Configuration);
        }
        // SAFETY: the caller owns this single-use LAContext.
        unsafe { context.0.setInteractionNotAllowed(true) };
        let item = Self::signer_by_reference(reference, context)?;
        self.check_signer(name, &item)
    }

    fn signer_by_reference(reference: &CFData, context: &AuthContext) -> Result<Dict> {
        if reference.is_empty() {
            return Err(WalletError::Corrupt);
        }
        // SAFETY: Security keys remain valid for the whole process. The query retains its values.
        let query = unsafe {
            let yes = CFBoolean::true_value().as_CFType();
            vec![
                (symbol(super::kSecValuePersistentRef), reference.as_CFType()),
                (symbol(super::kSecUseDataProtectionKeychain), yes.clone()),
                (symbol(super::kSecUseAuthenticationContext), context.as_cf()),
                (symbol(super::kSecReturnData), yes.clone()),
                (symbol(kSecReturnAttributes), yes.clone()),
                (symbol(kSecReturnPersistentRef), yes),
            ]
        };
        let item = dictionary(&Self::copy_item(&query)?)?;
        if Self::persistent_reference(&item)? != *reference {
            return Err(WalletError::Corrupt);
        }
        Ok(item)
    }

    pub fn refresh_signer(
        &self,
        name: &str,
        previous: Option<&SignerSummary>,
        context: &AuthContext,
    ) -> Result<SignerSummary> {
        self.read_signer(name, context)?
            .record
            .summary(name, previous)
    }

    pub fn signer_summaries(&self, previous: &[SignerSummary]) -> Result<Vec<SignerSummary>> {
        let context = AuthContext::new("refresh your signers and public keys", false);
        let names = self.names_with_context(SIGNER_SERVICE, &context)?;
        let entries = stage(&names, |name| {
            let old = previous.iter().find(|s| s.name == name);
            self.refresh_signer(name, old, &context)
        })?;
        if self.names_with_context(SIGNER_SERVICE, &context)? != names {
            return Err(WalletError::CatalogChanged);
        }
        Ok(entries)
    }

    pub fn delete_signer(
        &self,
        name: &str,
        selection: Option<&SignerSummary>,
        cached: Option<&SignerSummary>,
    ) -> Result<()> {
        let context = AuthContext::new(&format!("permanently delete signer \"{name}\""), false);
        let checked = self.read_signer(name, &context)?;
        if let Some(old) = cached
            && old.conflicts_with(&checked.record.summary(name, None)?)
        {
            return Err(WalletError::PublicKey);
        }
        let reference = deletion_target(checked, name, selection, |summary| {
            let public = summary.public_key.as_deref().ok_or(WalletError::Corrupt)?;
            confirm(
                "Permanently delete this signer?",
                &format!("{name}\n{public}\nThere may be no backup. This action cannot be undone."),
                "Delete",
            )
        })?;
        Self::delete_signer_reference(&reference, &context)
    }

    fn delete_signer_reference(reference: &CFData, context: &AuthContext) -> Result<()> {
        let query = Self::reference_query(reference, context);
        // SAFETY: query owns its attributes. There is no fallback to an account lookup.
        status(unsafe { SecItemDelete(query.as_concrete_TypeRef()) })
    }
}

fn deletion_target(
    checked: CheckedSigner,
    name: &str,
    selection: Option<&SignerSummary>,
    confirm_cli: impl FnOnce(&SignerSummary) -> Result<()>,
) -> Result<CFData> {
    let summary = checked.record.summary(name, None)?;
    drop(checked.record);
    if let Some(target) = selection {
        if !matches!(target.state, State::Verified(_))
            || target.public_key.is_none()
            || target.conflicts_with(&summary)
        {
            return Err(WalletError::PublicKey);
        }
    } else {
        confirm_cli(&summary)?;
    }
    Ok(checked.reference)
}

fn stage(
    names: &[String],
    mut read: impl FnMut(&str) -> Result<SignerSummary>,
) -> Result<Vec<SignerSummary>> {
    let mut entries = Vec::with_capacity(names.len());
    for name in names {
        if validate_name(name).is_err() {
            // Never render an arbitrary account string, use it in a prompt, or persist
            // this placeholder. Spaces cannot collide with a valid signer name.
            entries.push(SignerSummary {
                name: format!("Invalid account #{}", entries.len() + 1),
                state: State::Unavailable,
                ..SignerSummary::default()
            });
            continue;
        }
        match read(name) {
            Ok(entry) => entries.push(entry),
            Err(WalletError::Corrupt) => entries.push(SignerSummary {
                name: name.clone(),
                state: State::Unavailable,
                ..SignerSummary::default()
            }),
            Err(error) => return Err(error),
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Curve, SignerKey,
        record::{Identity, Policy, Source},
    };
    use security_framework_sys::item::kSecReturnData;
    use zeroize::Zeroizing;

    fn vault() -> Vault {
        Vault {
            group: "TEST.local.isolated".into(),
        }
    }

    fn fixture(id: u8) -> Record {
        Record {
            identity: Identity {
                instance: [id; 16],
                policy: Policy::SignOnly,
                source: Source::Random,
            },
            key: SignerKey {
                curve: Curve::Ed25519,
                secret: Zeroizing::new([17; 32]),
            },
        }
    }

    fn attributes(vault: &Vault) -> Vec<(CFString, CFType)> {
        let mut pairs = vault.item_query(SIGNER_SERVICE, Some("bot"));
        let bytes = fixture(1)
            .encode(&vault.group, SIGNER_SERVICE, "bot")
            .unwrap();
        // SAFETY: process-lifetime keys. Local CF objects only, no Keychain calls.
        unsafe {
            pairs.push((
                symbol(kSecAttrAccessControl),
                Vault::presence_acl().unwrap(),
            ));
            pairs.push((
                symbol(super::super::kSecValuePersistentRef),
                CFData::from_buffer(b"test-ref").as_CFType(),
            ));
            pairs.push((
                symbol(kSecValueData),
                CFData::from_arc(Arc::new(bytes)).as_CFType(),
            ));
        }
        pairs
    }

    #[test]
    fn legacy_review_matches_the_old_format_without_enabling_normal_reads() {
        use crate::model::SignerOrigin;
        use sha3::{Digest, Sha3_256};

        let vault = vault();
        // SAFETY: these are process-lifetime Security keys. All item data is synthetic.
        let (data, generic, acl) = unsafe {
            (
                symbol(kSecValueData),
                symbol(super::super::kSecAttrGeneric),
                symbol(kSecAttrAccessControl),
            )
        };
        for (curve, tag) in [(Curve::Ed25519, 0), (Curve::Secp256k1, 1)] {
            let key = SignerKey {
                curve,
                secret: Zeroizing::new([17; 32]),
            };
            let cached = SignerSummary::from_key("bot", &key, Some(SignerOrigin::Random)).unwrap();
            let check = |pairs: &[_]| {
                vault.check_legacy_signer("bot", &cached, &Dict::from_CFType_pairs(pairs))
            };
            let mut pairs = attributes(&vault);
            assert!(check(&pairs).is_err(), "current format must never qualify");
            pairs.retain(|(k, _)| k != &data);
            let mut bytes = [17; 33];
            bytes[0] = tag;
            for invalid in [&bytes[..32], &[2; 33][..], &[0; 33][..], &[1; 34][..]] {
                pairs.push((data.clone(), CFData::from_buffer(invalid).as_CFType()));
                assert!(check(&pairs).is_err());
                pairs.pop();
            }
            pairs.push((data.clone(), CFData::from_buffer(&bytes).as_CFType()));
            let item = Dict::from_CFType_pairs(&pairs);
            assert!(vault.check_signer("bot", &item).is_err());
            assert!(vault.check_legacy_signer("other", &cached, &item).is_err());
            let mut mismatch = cached.clone();
            mismatch.public_key = None;
            assert!(vault.check_legacy_signer("bot", &mismatch, &item).is_err());
            let reviewed = check(&pairs).unwrap();
            assert_eq!(reviewed.summary().public_key, cached.public_key);
            assert_eq!(reviewed.summary().state, State::Cached);
            let digest = Sha3_256::digest(serde_json::to_vec(&cached).unwrap());
            pairs.push((generic.clone(), CFData::from_buffer(&digest).as_CFType()));
            assert!(check(&pairs).is_ok());
            pairs.pop();
            pairs.push((generic.clone(), CFData::from_buffer(&[0; 32]).as_CFType()));
            assert!(check(&pairs).is_err());
            pairs.pop();
            pairs.retain(|(k, _)| k != &acl);
            assert!(check(&pairs).is_err());
        }
    }

    #[test]
    fn stored_signer_attributes_accept_bound_user_presence_and_numeric_false_only() {
        use core_foundation::number::CFNumber;
        let vault = vault();
        let mut pairs = attributes(&vault);
        // SAFETY: these are process-lifetime Security keys.
        let (sync, acl) = unsafe {
            (
                symbol(kSecAttrSynchronizable),
                symbol(kSecAttrAccessControl),
            )
        };
        pairs.retain(|(name, _)| name != &sync && name != &acl);
        pairs.push((acl, Vault::bound_presence_template().unwrap()));
        for (value, valid) in [
            (CFNumber::from(0i32).as_CFType(), true),
            (CFBoolean::false_value().as_CFType(), true),
            (CFBoolean::true_value().as_CFType(), false),
            (CFNumber::from(1i32).as_CFType(), false),
            (CFNumber::from(-1i32).as_CFType(), false),
            (CFNumber::from(0.5f64).as_CFType(), false),
            (CFString::new("0").as_CFType(), false),
        ] {
            pairs.push((sync.clone(), value));
            assert_eq!(
                vault
                    .check_signer("bot", &Dict::from_CFType_pairs(&pairs))
                    .is_ok(),
                valid
            );
            pairs.pop();
        }
    }

    #[test]
    fn same_lookup_requests_all_outputs_and_checks_scope_acl_and_reference() {
        let vault = vault();
        let context = AuthContext::new("query fixture", true);
        let query = Dict::from_CFType_pairs(&vault.signer_query("bot", &context).unwrap());
        let pairs = attributes(&vault);
        let valid = Dict::from_CFType_pairs(&pairs);
        let checked = vault.check_signer("bot", &valid).unwrap();
        assert_eq!(checked.reference.bytes(), b"test-ref");
        assert!(vault.check_signer("bob", &valid).is_err());
        // SAFETY: all keys are Security's process-lifetime CFStrings.
        unsafe {
            for k in [
                kSecReturnAttributes,
                kSecReturnData,
                kSecReturnPersistentRef,
                super::super::kSecUseDataProtectionKeychain,
            ] {
                assert_eq!(*query.get(symbol(k)), CFBoolean::true_value().as_CFType());
            }
            for k in [
                kSecAttrAccessGroup,
                kSecAttrAccount,
                kSecAttrService,
                kSecAttrSynchronizable,
                kSecAttrAccessControl,
                super::super::kSecValuePersistentRef,
                kSecValueData,
            ] {
                let mut broken = pairs.clone();
                broken.retain(|(key, _)| key != &symbol(k));
                assert!(
                    vault
                        .check_signer("bot", &Dict::from_CFType_pairs(&broken))
                        .is_err()
                );
                broken.push((symbol(k), CFData::from_buffer(&[]).as_CFType()));
                assert!(
                    vault
                        .check_signer("bot", &Dict::from_CFType_pairs(&broken))
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn deletion_requires_confirmed_identity_and_uses_only_its_reference() {
        let selected = fixture(1).summary("bot", None).unwrap();
        let checked = |id| CheckedSigner {
            record: fixture(id),
            reference: CFData::from_buffer(&[id]),
        };
        let attempt = |selected: &SignerSummary, id| {
            deletion_target(checked(id), "bot", Some(selected), |_| {
                panic!("unexpected prompt")
            })
        };
        assert_eq!(attempt(&selected, 1).unwrap().bytes(), &[1]);
        assert!(matches!(attempt(&selected, 2), Err(WalletError::PublicKey)));
        let mut forged = selected.clone();
        forged.public_key = Some(String::new());
        assert!(attempt(&forged, 1).is_err());
        forged = selected.clone();
        forged.state = State::Cached;
        assert!(attempt(&forged, 1).is_err());
        assert!(matches!(
            deletion_target(checked(1), "bot", None, |_| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        ));
        assert_eq!(
            deletion_target(checked(1), "bot", None, |verified| {
                assert_eq!(verified, &selected);
                Ok(())
            })
            .unwrap()
            .bytes(),
            &[1]
        );
    }

    #[test]
    fn unknown_account_is_isolated_without_prompting_or_displaying_its_raw_name() {
        let names = ["a", "invalid account\n", "z"].map(String::from);
        let entries = stage(&names, |name| fixture(1).summary(name, None)).unwrap();
        assert_eq!(entries[1].state, State::Unavailable);
        assert_ne!(entries[1].name, names[1]);
        assert!(matches!(entries[2].state, State::Verified(_)));
    }

    #[test]
    fn isolated_bad_record_does_not_hide_healthy_neighbors_but_global_errors_abort() {
        let names = ["a", "b", "c"].map(String::from);
        let entries = stage(&names, |name| {
            if name == "b" {
                Err(WalletError::Corrupt)
            } else {
                fixture(1).summary(name, None)
            }
        })
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert!(matches!(entries[0].state, State::Verified(_)));
        assert_eq!(entries[1].state, State::Unavailable);
        assert!(entries[1].public_key.is_none());
        assert!(matches!(entries[2].state, State::Verified(_)));
        for error in [
            WalletError::Cancelled,
            WalletError::Authentication,
            WalletError::Keychain,
            WalletError::Missing,
            WalletError::Configuration,
        ] {
            let mut seen = 0;
            assert_eq!(
                stage(&names, |name| {
                    seen += 1;
                    if name == "b" {
                        Err(error)
                    } else {
                        fixture(1).summary(name, None)
                    }
                }),
                Err(error)
            );
            assert_eq!(seen, 2);
        }
    }
}
