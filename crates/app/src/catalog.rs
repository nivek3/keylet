use crate::{
    model::{Result, SignerSummary, WalletError, WalletSummary, validate_name},
    theme::Appearance,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_STORE_BYTES: usize = 1_048_576;

fn group_file(group: &str, filename: &str) -> Result<PathBuf> {
    if group.is_empty()
        || group.len() > 255
        || !group
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(WalletError::Catalog);
    }
    let home = std::env::var_os("HOME").ok_or(WalletError::Catalog)?;
    Ok(PathBuf::from(home)
        .join(if crate::lab::ENABLED {
            "Library/Application Support/Keylet Signer Lab"
        } else {
            "Library/Application Support/Keylet"
        })
        .join(group)
        .join(filename))
}

pub(crate) fn export_lock(group: &str) -> std::result::Result<File, crate::export::Error> {
    acquire_export_lock(&group_file(group, "signer-export.lock")?)
}

fn acquire_export_lock(path: &Path) -> std::result::Result<File, crate::export::Error> {
    use crate::export::Error;
    let parent = path.parent().ok_or(Error::Denied)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|_| Error::Denied)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(path)
        .map_err(|_| Error::Denied)?;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1) {
        return Err(Error::Denied);
    }
    // SAFETY: the file stays open until the export's terminal disposition.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                Error::Busy
            } else {
                Error::Denied
            },
        );
    }
    Ok(file)
}

#[derive(PartialEq, Eq)]
struct CatalogRevision {
    device: u64,
    inode: u64,
    changed_at: i64,
    changed_nanos: i64,
}

/// Hardened atomic JSON file store shared by `Catalog`, `SignerCatalog`, and `PreferencesStore`.
struct JsonStore<'a> {
    path: &'a Path,
    stem: &'a str,
}

impl<'a> JsonStore<'a> {
    const fn new(path: &'a Path, stem: &'a str) -> Self {
        Self { path, stem }
    }

    fn read_bytes(&self) -> Result<Option<Vec<u8>>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(WalletError::Catalog),
        };
        let mut bytes = Vec::new();
        file.take((MAX_STORE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| WalletError::Catalog)?;
        if bytes.len() > MAX_STORE_BYTES {
            return Err(WalletError::Catalog);
        }
        Ok(Some(bytes))
    }

    fn lock(&self) -> Result<File> {
        let parent = self.path.parent().ok_or(WalletError::Catalog)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|_| WalletError::Catalog)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(parent.join(format!("{}.lock", self.stem)))
            .map_err(|_| WalletError::Catalog)?;
        // SAFETY: `lock` is an open file, so its descriptor is valid for this call.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(WalletError::Catalog);
        }
        Ok(lock)
    }

    fn write_bytes(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_STORE_BYTES {
            return Err(WalletError::Catalog);
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| WalletError::Catalog)?
            .as_nanos();
        let temp =
            self.path
                .with_file_name(format!(".{}-{}-{nonce}.tmp", self.stem, std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|_| WalletError::Catalog)?;
        let result = (|| {
            file.write_all(bytes).map_err(|_| WalletError::Catalog)?;
            file.sync_all().map_err(|_| WalletError::Catalog)?;
            fs::rename(&temp, self.path).map_err(|_| WalletError::Catalog)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn revision(&self) -> Result<Option<CatalogRevision>> {
        let metadata = match fs::symlink_metadata(self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(WalletError::Catalog),
        };
        Ok(Some(CatalogRevision {
            device: metadata.dev(),
            inode: metadata.ino(),
            changed_at: metadata.ctime(),
            changed_nanos: metadata.ctime_nsec(),
        }))
    }
}

// This is an untrusted display cache. Keychain remains authoritative for every key read and deletion.
pub struct Catalog {
    path: PathBuf,
}

impl Catalog {
    pub fn for_group(group: &str) -> Result<Self> {
        Ok(Self {
            path: group_file(group, "wallets.json")?,
        })
    }

    fn store(&self) -> JsonStore<'_> {
        JsonStore::new(&self.path, "wallets")
    }

    fn validate(mut names: Vec<WalletSummary>) -> Result<Vec<WalletSummary>> {
        if names.len() > 10000 {
            return Err(WalletError::Catalog);
        }
        for entry in &mut names {
            entry.validate_and_deduplicate()?;
        }
        names.sort_by(|a, b| a.name.cmp(&b.name));
        names.dedup_by(|a, b| a.name == b.name);
        Ok(names)
    }

    pub fn load(&self) -> Result<Vec<WalletSummary>> {
        let Some(bytes) = self.store().read_bytes()? else {
            return Ok(Vec::new());
        };
        let entries = serde_json::from_slice(&bytes).map_err(|_| WalletError::Catalog)?;
        Self::validate(entries)
    }

    fn write(&self, names: Vec<WalletSummary>) -> Result<Vec<WalletSummary>> {
        let names = Self::validate(names)?;
        let bytes = serde_json::to_vec(&names).map_err(|_| WalletError::Catalog)?;
        self.store().write_bytes(&bytes)?;
        Ok(names)
    }

    pub fn upsert(&self, entry: WalletSummary) -> Result<()> {
        let _lock = self.store().lock()?;
        let mut names = self.load()?;
        names.retain(|old| old.name != entry.name);
        names.push(entry);
        self.write(names).map(|_| ())
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        validate_name(name).map_err(|_| WalletError::Catalog)?;
        let _lock = self.store().lock()?;
        let mut names = self.load()?;
        names.retain(|n| n.name != name);
        self.write(names).map(|_| ())
    }

    pub fn sync(
        &self,
        authenticated_entries: impl FnOnce() -> Result<Vec<WalletSummary>>,
    ) -> Result<Vec<WalletSummary>> {
        let store = self.store();
        let revision = store.revision()?;
        let entries = authenticated_entries()?;
        let _lock = store.lock()?;
        if store.revision()? != revision {
            return Err(WalletError::CatalogChanged);
        }
        self.write(entries)
    }
}

/// Untrusted public display cache for device-local signers (`signers.json`).
/// Keychain remains authoritative for every signing operation and deletion.
pub struct SignerCatalog {
    path: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SignerSync {
    pub entries: Vec<SignerSummary>,
    pub saved: bool,
}

impl SignerCatalog {
    pub fn for_group(group: &str) -> Result<Self> {
        Ok(Self {
            path: group_file(group, "signers.json")?,
        })
    }

    fn store(&self) -> JsonStore<'_> {
        JsonStore::new(&self.path, "signers")
    }

    fn validate(mut entries: Vec<SignerSummary>) -> Result<Vec<SignerSummary>> {
        if entries.len() > 10000 {
            return Err(WalletError::Catalog);
        }
        for entry in &entries {
            if entry.state != crate::model::record::State::Unavailable {
                entry.validate()?;
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return Err(WalletError::Catalog);
        }
        Ok(entries)
    }

    pub fn load(&self) -> Result<Vec<SignerSummary>> {
        let Some(bytes) = self.store().read_bytes()? else {
            return Ok(Vec::new());
        };
        let entries = serde_json::from_slice(&bytes).map_err(|_| WalletError::Catalog)?;
        Self::validate(entries)
    }

    /// A malformed *other* row must not disable a healthy signer. Ambiguous
    /// names or an unreadable directory cannot establish a conflict-free selection.
    pub fn selection(&self, name: &str) -> Result<Option<SignerSummary>> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Row {
            Entry(SignerSummary),
            Invalid { name: String },
        }
        let Some(bytes) = self.store().read_bytes()? else {
            return Ok(None);
        };
        let rows: Vec<Row> = serde_json::from_slice(&bytes).map_err(|_| WalletError::Catalog)?;
        if rows.len() > 10000 {
            return Err(WalletError::Catalog);
        }
        let mut selected = None;
        for row in rows {
            match row {
                Row::Entry(entry) if entry.name == name => {
                    entry.validate()?;
                    if selected.replace(entry).is_some() {
                        return Err(WalletError::Catalog);
                    }
                }
                Row::Invalid { name: invalid } if invalid == name => {
                    return Err(WalletError::Catalog);
                }
                _ => {}
            }
        }
        Ok(selected)
    }

    fn write(&self, entries: Vec<SignerSummary>) -> Result<Vec<SignerSummary>> {
        if entries
            .iter()
            .any(|s| s.state == crate::model::record::State::Unavailable)
        {
            return Err(WalletError::Catalog);
        }
        let entries = Self::validate(entries)?;
        let bytes = serde_json::to_vec(&entries).map_err(|_| WalletError::Catalog)?;
        self.store().write_bytes(&bytes)?;
        Ok(entries)
    }

    pub fn upsert(&self, entry: SignerSummary) -> Result<()> {
        let _lock = self.store().lock()?;
        let mut entries = self.load()?;
        entries.retain(|old| old.name != entry.name);
        entries.push(entry);
        self.write(entries).map(|_| ())
    }

    /// Authenticate and delete without holding a file lock over the prompt.
    /// Never erase a concurrent writer's new selection after a successful delete.
    pub fn remove_after(
        &self,
        name: &str,
        delete: impl FnOnce(Option<&SignerSummary>) -> Result<()>,
    ) -> Result<bool> {
        validate_name(name)?;
        let store = self.store();
        let revision = store.revision()?;
        let Ok(mut existing) = self.load() else {
            // A healthy selection can still be confirmed. Never rewrite a broken file.
            let selected = self.selection(name)?;
            if store.revision()? != revision {
                return Err(WalletError::CatalogChanged);
            }
            delete(selected.as_ref())?;
            return Ok(false);
        };
        if revision != store.revision()? {
            return Err(WalletError::CatalogChanged);
        }
        let cached = existing.iter().find(|entry| entry.name == name);
        delete(cached)?;
        if cached.is_none() {
            return Ok(true);
        }
        // The protected deletion is final even when cache maintenance fails.
        let Ok(_lock) = store.lock() else {
            return Ok(false);
        };
        if store.revision() != Ok(revision) || self.load().as_ref() != Ok(&existing) {
            return Ok(false);
        }
        existing.retain(|entry| entry.name != name);
        Ok(self.write(existing).is_ok())
    }

    pub fn sync(
        &self,
        authenticated_entries: impl FnOnce(Vec<SignerSummary>) -> Result<Vec<SignerSummary>>,
    ) -> Result<SignerSync> {
        use crate::model::record::State;
        let store = self.store();
        // A broken cache may not be overwritten, but healthy Keychain items can
        // still be verified for this window without trusting any display fields.
        let snapshot = (|| -> Result<_> {
            let _lock = store.lock()?;
            let revision = store.revision()?;
            let existing = self.load()?;
            Ok((revision, existing))
        })();
        let Ok((revision, existing)) = snapshot else {
            let entries = Self::validate(authenticated_entries(Vec::new())?)?;
            return Ok(SignerSync {
                entries,
                saved: false,
            });
        };
        let entries = Self::validate(authenticated_entries(existing.clone())?)?;
        let _lock = store.lock()?;
        if store.revision()? != revision || self.load()? != existing {
            return Err(WalletError::CatalogChanged);
        }
        if entries
            .iter()
            .any(|s| s.state == State::Unavailable && validate_name(&s.name).is_err())
        {
            return Ok(SignerSync {
                entries,
                saved: false,
            });
        }
        let mut merged = Vec::with_capacity(entries.len());
        for entry in &entries {
            match entry.state {
                State::Verified(_) => merged.push(entry.clone()),
                State::Unavailable => {
                    if let Ok(index) = existing.binary_search_by(|s| s.name.cmp(&entry.name)) {
                        merged.push(existing[index].clone());
                    }
                }
                State::Cached => return Err(WalletError::Catalog),
            }
        }
        // Re-encoding noncanonical JSON could modify an unavailable item's bytes.
        if entries.iter().any(|s| s.state == State::Unavailable)
            && let Some(raw) = store.read_bytes()?
            && serde_json::to_vec(&existing).map_err(|_| WalletError::Catalog)? != raw
        {
            return Ok(SignerSync {
                entries,
                saved: false,
            });
        }
        let saved = self.write(merged).is_ok();
        Ok(SignerSync { entries, saved })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredPreferences {
    appearance: StoredAppearance,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum StoredAppearance {
    #[default]
    System,
    Light,
    Dark,
}

impl From<Appearance> for StoredAppearance {
    fn from(value: Appearance) -> Self {
        match value {
            Appearance::System => Self::System,
            Appearance::Light => Self::Light,
            Appearance::Dark => Self::Dark,
        }
    }
}

impl From<StoredAppearance> for Appearance {
    fn from(value: StoredAppearance) -> Self {
        match value {
            StoredAppearance::System => Self::System,
            StoredAppearance::Light => Self::Light,
            StoredAppearance::Dark => Self::Dark,
        }
    }
}

/// Non-sensitive UI preferences (such as Appearance) stored alongside the catalog.
pub struct PreferencesStore {
    path: PathBuf,
}

impl PreferencesStore {
    pub fn for_group(group: &str) -> Result<Self> {
        Ok(Self {
            path: group_file(group, "preferences.json")?,
        })
    }

    fn store(&self) -> JsonStore<'_> {
        JsonStore::new(&self.path, "preferences")
    }

    pub fn load_appearance(&self) -> Appearance {
        let Ok(Some(bytes)) = self.store().read_bytes() else {
            return Appearance::System;
        };
        serde_json::from_slice::<StoredPreferences>(&bytes)
            .map_or(Appearance::System, |prefs| prefs.appearance.into())
    }

    pub fn save_appearance(&self, appearance: Appearance) -> Result<()> {
        let _lock = self.store().lock()?;
        let prefs = StoredPreferences {
            appearance: appearance.into(),
        };
        let bytes = serde_json::to_vec(&prefs).map_err(|_| WalletError::Catalog)?;
        self.store().write_bytes(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    #[test]
    fn sync_preserves_writes_made_during_authentication() {
        let catalog = fixture();
        let result = std::thread::scope(|scope| {
            catalog.sync(|| {
                let (send, receive) = std::sync::mpsc::channel();
                let catalog = &catalog;
                scope.spawn(move || {
                    let _ = send.send(catalog.upsert(WalletSummary::named("new-wallet".into())));
                });
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("a catalog writer must finish while sync waits for authentication")?;
                Ok(vec![WalletSummary::named("stale-snapshot".into())])
            })
        });
        assert_eq!(result, Err(WalletError::CatalogChanged));
        assert_eq!(names(catalog.load().unwrap()), ["new-wallet"]);
        fs::remove_dir_all(catalog.path.parent().unwrap()).unwrap();
    }

    fn names(entries: Vec<WalletSummary>) -> Vec<String> {
        entries.into_iter().map(|e| e.name).collect()
    }

    fn fixture() -> Catalog {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Catalog {
            path: std::env::temp_dir()
                .join(format!(
                    "wallet-catalog-test-{}-{nonce}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ))
                .join("wallets.json"),
        }
    }

    #[test]
    fn export_lock_is_exclusive_and_releases_on_drop() {
        let path = fixture().path;
        let first = acquire_export_lock(&path).unwrap();
        assert_eq!(
            acquire_export_lock(&path).unwrap_err(),
            crate::export::Error::Busy
        );
        drop(first);
        drop(acquire_export_lock(&path).unwrap());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn public_metadata_persistence_sync_and_failure_do_not_touch_keys() {
        let c = fixture();
        assert_eq!(c.load().unwrap(), []);
        c.upsert(WalletSummary::named("second".into())).unwrap();
        c.upsert(WalletSummary::named("first".into())).unwrap();
        c.upsert(WalletSummary::named("first".into())).unwrap();
        assert_eq!(names(c.load().unwrap()), ["first", "second"]);
        assert_eq!(
            fs::read_to_string(&c.path).unwrap(),
            r#"[{"name":"first"},{"name":"second"}]"#
        );
        assert_eq!(
            fs::metadata(&c.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            c.sync(|| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        );
        assert_eq!(names(c.load().unwrap()), ["first", "second"]);
        c.remove("first").unwrap();
        assert_eq!(names(c.load().unwrap()), ["second"]);
        fs::write(&c.path, b"invalid metadata").unwrap();
        assert_eq!(c.load(), Err(WalletError::Catalog));
        assert!(c.upsert(WalletSummary::named("third".into())).is_err());
        assert_eq!(
            names(
                c.sync(|| Ok(vec![WalletSummary::named("restored".into())]))
                    .unwrap()
            ),
            ["restored"]
        );
        assert!(
            c.upsert(WalletSummary::named("invalid name".into()))
                .is_err()
        );
        assert!(
            c.sync(|| Ok(vec![WalletSummary::named("invalid name".into())]))
                .is_err()
        );
        assert_eq!(names(c.load().unwrap()), ["restored"]);
        fs::remove_dir_all(c.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn concurrent_updates_and_untrusted_files() {
        let c = fixture();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let c = &c;
                scope.spawn(move || {
                    c.upsert(WalletSummary::named(format!("wallet-{i}")))
                        .unwrap();
                });
            }
        });
        assert_eq!(c.load().unwrap().len(), 8);
        fs::write(&c.path, br#"["../bad"]"#).unwrap();
        assert_eq!(c.load(), Err(WalletError::Catalog));
        fs::write(&c.path, vec![b' '; 1_048_577]).unwrap();
        assert_eq!(c.load(), Err(WalletError::Catalog));
        let link = c.path.with_file_name("link.json");
        std::os::unix::fs::symlink(&c.path, &link).unwrap();
        assert_eq!(Catalog { path: link }.load(), Err(WalletError::Catalog));
        assert!(Catalog::for_group("../bad").is_err());
        fs::remove_dir_all(c.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn legacy_path_aliases_merge_only_when_the_addresses_agree() {
        use crate::model::{Curve, SavedAccount};

        let catalog = fixture();
        let mut summary = WalletSummary::named("legacy".into());
        let address = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266";
        summary.ethereum_address = Some(address.into());
        summary.solana_address = Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96".into());
        let first = SavedAccount {
            curve: Curve::Secp256k1,
            path: "m/44'/60'/00'/0/12".into(),
            address: address.into(),
        };
        summary.saved_accounts.push(first.clone());
        catalog.upsert(summary.clone()).unwrap();
        assert_eq!(catalog.load().unwrap(), [summary.clone()]);

        let alias = "m/44h/60h/0h/0/12";
        summary.saved_accounts.push(SavedAccount {
            curve: first.curve,
            path: alias.into(),
            address: format!("0x{}", address[2..].to_ascii_uppercase()),
        });
        let write_legacy = |entry: &WalletSummary| {
            fs::write(&catalog.path, serde_json::to_vec(&[entry]).unwrap()).unwrap();
        };
        write_legacy(&summary);
        let mut loaded = catalog.load().unwrap().remove(0);
        loaded.remember(first.curve, alias, address);
        assert_eq!(loaded.saved_accounts, std::slice::from_ref(&first));
        assert_eq!(loaded.cached_account(first.curve, alias), Some(address));

        summary.saved_accounts[1].address = "0x0000000000000000000000000000000000000000".into();
        write_legacy(&summary);
        assert_eq!(catalog.load(), Err(WalletError::Catalog));
        fs::remove_dir_all(catalog.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn public_addresses_persist_without_secret_fields() {
        let c = fixture();
        let wallet = crate::model::StoredWallet {
            version: 1,
            mnemonic: "test test test test test test test test test test test junk".into(),
            passphrase: String::new(),
        };
        let summary = WalletSummary::from_wallet("public-test", &wallet, &[]).unwrap();
        c.upsert(summary.clone()).unwrap();
        assert_eq!(c.load().unwrap(), [summary]);
        let stored: serde_json::Value =
            serde_json::from_slice(&fs::read(&c.path).unwrap()).unwrap();
        let keys: Vec<_> = stored[0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "ethereumAccounts",
                "ethereumAddress",
                "name",
                "solanaAccounts",
                "solanaAddress"
            ]
        );
        let mut malformed = c.load().unwrap().remove(0);
        malformed.solana_address = Some("not-a-solana-address".into());
        assert!(c.upsert(malformed).is_err());
        assert_eq!(c.load().unwrap().len(), 1);
        fs::remove_dir_all(c.path.parent().unwrap()).unwrap();
    }

    fn signer(name: &str, byte: u8) -> SignerSummary {
        use crate::model::{
            Curve, SignerKey,
            record::{Identity, Policy, Record, Source},
        };
        Record {
            identity: Identity {
                instance: [byte; 16],
                policy: Policy::SignOnly,
                source: Source::Random,
            },
            key: SignerKey {
                curve: Curve::Ed25519,
                secret: zeroize::Zeroizing::new([byte; 32]),
            },
        }
        .summary(name, None)
        .unwrap()
    }

    #[test]
    fn signer_sync_preserves_bad_entry_merges_healthy_entries_and_aborts_without_partial_writes() {
        use crate::model::record::State;
        let catalog = SignerCatalog {
            path: fixture().path.with_file_name("signers.json"),
        };
        for name in ["a", "bad", "z"] {
            catalog.upsert(signer(name, 1)).unwrap();
        }
        let original = catalog.load().unwrap();
        let before = fs::read(&catalog.path).unwrap();
        for e in [
            WalletError::Cancelled,
            WalletError::Authentication,
            WalletError::Keychain,
            WalletError::Missing,
        ] {
            assert_eq!(catalog.sync(|_| Err(e)), Err(e));
            assert_eq!(fs::read(&catalog.path).unwrap(), before);
        }
        let staged = || {
            vec![
                signer("a", 2),
                SignerSummary {
                    name: "bad".into(),
                    state: State::Unavailable,
                    ..SignerSummary::default()
                },
                signer("z", 3),
            ]
        };
        let result = catalog.sync(|_| Ok(staged())).unwrap();
        assert!(result.saved);
        assert_eq!(result.entries, staged());
        let disk = catalog.load().unwrap();
        assert_eq!(disk[1], original[1]);
        assert_eq!(disk[0].public_key, result.entries[0].public_key);
        assert_eq!(disk[2].public_key, result.entries[2].public_key);
        assert!(disk.iter().all(|s| s.state == State::Cached));
        let pretty = serde_json::to_vec_pretty(&original).unwrap();
        fs::write(&catalog.path, &pretty).unwrap();
        let read_only = catalog.sync(|_| Ok(staged())).unwrap();
        assert!(!read_only.saved);
        assert_eq!(read_only.entries, staged());
        assert_eq!(fs::read(&catalog.path).unwrap(), pretty);
        fs::remove_file(&catalog.path).unwrap();
        let no_cache = catalog.sync(|_| Ok(staged())).unwrap();
        assert_eq!(no_cache.entries[1].state, State::Unavailable);
        assert_eq!(catalog.load().unwrap().len(), 2);
        fs::remove_dir_all(catalog.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn signer_cache_removal_keeps_replacements_and_failed_deletions() {
        let catalog = SignerCatalog {
            path: fixture().path.with_file_name("signers.json"),
        };
        catalog.upsert(signer("a", 1)).unwrap();
        let before = fs::read(&catalog.path).unwrap();
        assert_eq!(
            catalog.remove_after("a", |_| Err(WalletError::Corrupt)),
            Err(WalletError::Corrupt)
        );
        assert_eq!(fs::read(&catalog.path).unwrap(), before);
        let saved = catalog
            .remove_after("a", |_| catalog.upsert(signer("a", 2)))
            .unwrap();
        assert!(!saved);
        assert_eq!(
            catalog.load().unwrap()[0].public_key,
            signer("a", 2).public_key
        );
        fs::remove_dir_all(catalog.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn signer_malformed_neighbor_cannot_disable_healthy_selection_or_be_rewritten() {
        let catalog = SignerCatalog {
            path: fixture().path.with_file_name("signers.json"),
        };
        catalog.upsert(signer("ok", 1)).unwrap();
        let good = catalog.load().unwrap().remove(0);
        let raw = serde_json::to_vec(&serde_json::json!([good,{"name":"bad","policy":"export"}]))
            .unwrap();
        fs::write(&catalog.path, &raw).unwrap();
        assert_eq!(catalog.selection("ok").unwrap(), Some(good));
        assert_eq!(catalog.selection("bad"), Err(WalletError::Catalog));
        assert_eq!(catalog.selection("missing").unwrap(), None);
        assert!(!catalog.remove_after("ok", |_| Ok(())).unwrap());
        assert_eq!(fs::read(&catalog.path).unwrap(), raw);
        let duplicate = br#"[{"name":"ok"},{"name":"ok"}]"#;
        fs::write(&catalog.path, duplicate).unwrap();
        assert_eq!(catalog.selection("ok"), Err(WalletError::Catalog));
        fs::remove_dir_all(catalog.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn signer_cache_rejects_duplicate_names_and_preserves_unreadable_files() {
        let dir = std::env::temp_dir().join(format!(
            "signer-invalid-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let catalog = SignerCatalog {
            path: dir.join("signers.json"),
        };
        for bad in [
            b"invalid json".as_slice(),
            br#"[{"name":"bot"},{"name":"bot"}]"#,
        ] {
            fs::write(&catalog.path, bad).unwrap();
            assert_eq!(catalog.load(), Err(WalletError::Catalog));
            let outcome = catalog.sync(|_| Ok(vec![signer("healthy", 1)])).unwrap();
            assert!(!outcome.saved);
            assert_eq!(outcome.entries[0].name, "healthy");
            assert_eq!(fs::read(&catalog.path).unwrap(), bad);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signer_catalog_persists_validates_and_removes_entries() {
        use crate::model::{Curve, SignerKey, SignerOrigin};
        use zeroize::Zeroizing;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "signer-catalog-test-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let catalog = SignerCatalog {
            path: dir.join("signers.json"),
        };
        assert_eq!(catalog.load().unwrap(), []);
        let key = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([7; 32]),
        };
        let summary = SignerSummary::from_key("sol-bot", &key, Some(SignerOrigin::Random)).unwrap();
        catalog.upsert(summary.clone()).unwrap();
        assert_eq!(catalog.load().unwrap(), [summary]);
        assert!(catalog.remove_after("sol-bot", |_| Ok(())).unwrap());
        assert_eq!(catalog.load().unwrap(), []);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signer_catalog_sync_snapshots_disk_origins_and_detects_concurrent_cli_writes() {
        use crate::model::{Curve, SignerKey, SignerOrigin};
        use zeroize::Zeroizing;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "signer-sync-test-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let catalog = SignerCatalog {
            path: dir.join("signers.json"),
        };
        let key = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([9; 32]),
        };
        let cli_origin = SignerOrigin::Derived {
            wallet: "trading".into(),
            path: "m/44'/501'/0'/0'".into(),
        };
        let cli_entry = SignerSummary::from_key("cli-bot", &key, Some(cli_origin.clone())).unwrap();

        // A concurrent CLI write during sync must fail with CatalogChanged instead of
        // overwriting the CLI-recorded origin with None.
        let concurrent = std::thread::scope(|scope| {
            catalog.sync(|existing| {
                assert_eq!(existing, []);
                let (send, receive) = std::sync::mpsc::channel();
                let catalog = &catalog;
                let entry = cli_entry.clone();
                scope.spawn(move || {
                    let _ = send.send(catalog.upsert(entry));
                });
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("concurrent CLI writer must finish while sync waits")?;
                let mut without_origin = cli_entry.clone();
                without_origin.origin = None;
                Ok(vec![without_origin])
            })
        });
        assert_eq!(concurrent, Err(WalletError::CatalogChanged));
        assert_eq!(catalog.load().unwrap(), std::slice::from_ref(&cli_entry));

        // A subsequent sync snapshots the disk catalog together with its revision and
        // preserves the CLI origin when Keychain confirms the matching key.
        let (pk, _) = key.public_key_and_address().unwrap();
        let synced = catalog
            .sync(|existing| {
                assert_eq!(existing, std::slice::from_ref(&cli_entry));
                let origin = SignerSummary::carry_origin(existing.first(), key.curve, &pk);
                let mut refreshed = SignerSummary::from_key("cli-bot", &key, origin).unwrap();
                refreshed.state =
                    crate::model::record::State::Verified(crate::model::record::Identity {
                        instance: [1; 16],
                        source: crate::model::record::Source::Wallet,
                        policy: crate::model::record::Policy::SignOnly,
                    });
                Ok(vec![refreshed])
            })
            .unwrap();
        assert!(synced.saved);
        assert_eq!(synced.entries[0].origin, Some(cli_origin));
        assert_eq!(catalog.load().unwrap(), [cli_entry]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preferences_store_persists_appearance() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "prefs-store-test-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let prefs = PreferencesStore {
            path: dir.join("preferences.json"),
        };
        assert_eq!(prefs.load_appearance(), Appearance::System);
        prefs.save_appearance(Appearance::Dark).unwrap();
        assert_eq!(prefs.load_appearance(), Appearance::Dark);
        prefs.save_appearance(Appearance::Light).unwrap();
        assert_eq!(prefs.load_appearance(), Appearance::Light);
        fs::remove_dir_all(dir).unwrap();
    }
}
