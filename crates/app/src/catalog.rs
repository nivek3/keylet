use crate::{
    model::{Result, SavedAccount, SignerSummary, WalletError, WalletSummary, validate_name},
    theme::Appearance,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_STORE_BYTES: usize = 1_048_576;
const MAX_GROUP_COMPONENT_BYTES: usize = 255;
const MAX_ENTRIES: usize = 10_000;

// Count raw rows before deduplication or selecting a single signer.
fn check_entry_count(count: usize) -> Result<()> {
    if count > MAX_ENTRIES {
        return Err(WalletError::Catalog);
    }
    Ok(())
}

fn group_file(group: &str, filename: &str) -> Result<PathBuf> {
    if group.is_empty()
        || group.len() > MAX_GROUP_COMPONENT_BYTES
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

fn open_lock_file(path: &Path, flags: i32) -> io::Result<File> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | flags)
        .mode(0o600)
        .open(path)
}

fn acquire_export_lock(path: &Path) -> std::result::Result<File, crate::export::Error> {
    use crate::export::Error;
    let file = open_lock_file(path, libc::O_NONBLOCK).map_err(|_| Error::Denied)?;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1) {
        return Err(Error::Denied);
    }
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => Error::Busy,
        TryLockError::Error(_) => Error::Denied,
    })?;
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

enum StoreRead {
    Missing,
    Complete(Vec<u8>),
    Oversized,
}

impl<'a> JsonStore<'a> {
    fn oversized(bytes: &[u8]) -> bool {
        bytes.len() > MAX_STORE_BYTES
    }

    const fn new(path: &'a Path, stem: &'a str) -> Self {
        Self { path, stem }
    }

    // Read one extra byte to distinguish an oversized file from an I/O error.
    fn read_bounded(&self) -> Result<StoreRead> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StoreRead::Missing),
            Err(_) => return Err(WalletError::Catalog),
        };
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(WalletError::Catalog);
        }
        let mut bytes = Vec::new();
        file.take((MAX_STORE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| WalletError::Catalog)?;
        Ok(if Self::oversized(&bytes) {
            StoreRead::Oversized
        } else {
            StoreRead::Complete(bytes)
        })
    }

    fn read_bytes(&self) -> Result<Option<Vec<u8>>> {
        match self.read_bounded()? {
            StoreRead::Missing => Ok(None),
            StoreRead::Complete(bytes) => Ok(Some(bytes)),
            StoreRead::Oversized => Err(WalletError::Catalog),
        }
    }

    /// Only a missing file is empty. A corrupt file must never be overwritten as empty.
    fn read<T: DeserializeOwned + Default>(&self) -> Result<T> {
        let Some(bytes) = self.read_bytes()? else {
            return Ok(T::default());
        };
        serde_json::from_slice(&bytes).map_err(|_| WalletError::Catalog)
    }

    fn lock(&self) -> Result<File> {
        let path = self.path.with_file_name(format!("{}.lock", self.stem));
        let lock = open_lock_file(&path, 0).map_err(|_| WalletError::Catalog)?;
        lock.lock().map_err(|_| WalletError::Catalog)?;
        Ok(lock)
    }

    fn write(&self, value: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(value).map_err(|_| WalletError::Catalog)?;
        self.write_bytes(&bytes)
    }

    fn write_bytes(&self, bytes: &[u8]) -> Result<()> {
        if Self::oversized(bytes) {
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

#[derive(Debug)]
pub struct AddressRefresh {
    pub address: String,
    pub summary: WalletSummary,
    pub saved: bool,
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
        check_entry_count(names.len())?;
        for entry in &mut names {
            entry.validate_and_deduplicate()?;
        }
        names.sort_by(|a, b| a.name.cmp(&b.name));
        names.dedup_by(|a, b| a.name == b.name);
        Ok(names)
    }

    pub fn load(&self) -> Result<Vec<WalletSummary>> {
        Self::validate(self.store().read()?)
    }

    fn write(&self, names: Vec<WalletSummary>) -> Result<Vec<WalletSummary>> {
        let names = Self::validate(names)?;
        self.store().write(&names)?;
        Ok(names)
    }

    pub fn upsert(&self, entry: WalletSummary) -> Result<()> {
        let _lock = self.store().lock()?;
        self.write_entry(self.load()?, entry)
    }

    fn write_entry(&self, mut names: Vec<WalletSummary>, entry: WalletSummary) -> Result<()> {
        names.retain(|old| old.name != entry.name);
        names.push(entry);
        self.write(names).map(|_| ())
    }

    /// Authenticate once without a lock. A cache failure or concurrent write
    /// leaves the verified address and its fingerprinted summary usable in this window.
    pub fn refresh_address(
        catalog: Option<&Self>,
        window: &WalletSummary,
        authenticate: impl FnOnce(&[SavedAccount]) -> Result<(String, WalletSummary)>,
    ) -> Result<AddressRefresh> {
        let mut snapshot = catalog.and_then(|catalog| {
            let store = catalog.store();
            let _lock = store.lock().ok()?;
            Some((catalog, store.revision().ok()?, catalog.load().ok()?))
        });
        let hints = snapshot
            .as_mut()
            .and_then(|(_, _, entries)| {
                Self::add_window_hints(entries, std::slice::from_ref(window));
                entries.iter().find(|row| row.name == window.name)
            })
            .unwrap_or(window);
        let (address, summary) = authenticate(&hints.saved_accounts)?;
        let saved = snapshot.is_some_and(|(catalog, revision, entries)| {
            let store = catalog.store();
            let Ok(_lock) = store.lock() else {
                return false;
            };
            store.revision() == Ok(revision)
                && catalog.write_entry(entries, summary.clone()).is_ok()
        });
        Ok(AddressRefresh {
            address,
            summary,
            saved,
        })
    }

    /// The cache is optional. Delete once without a lock, returning false
    /// after success if cleanup was unsafe or failed and needs a sync.
    pub fn remove_after(
        catalog: Option<&Self>,
        name: &str,
        delete: impl FnOnce(&str) -> Result<()>,
    ) -> Result<bool> {
        validate_name(name)?;
        let snapshot = catalog.map(|c| (c, c.store().revision(), c.load()));
        delete(name)?;

        let Some((catalog, Ok(revision), Ok(mut entries))) = snapshot else {
            return Ok(false);
        };
        let store = catalog.store();
        let Ok(_lock) = store.lock() else {
            return Ok(false);
        };
        // Even an identical row can be a new wallet created during the prompt.
        if store.revision() != Ok(revision) || catalog.load().as_ref() != Ok(&entries) {
            return Ok(false);
        }
        // Advance the revision even for an uncached wallet so an older sync
        // cannot write the deleted wallet back into the list.
        entries.retain(|entry| entry.name != name);
        Ok(catalog.write(entries).is_ok())
    }

    // A failed cache write can leave additional paths in the window. Keep those
    // as older hints without displacing or reordering any paths saved on disk.
    fn add_window_hints(hints: &mut Vec<WalletSummary>, window: &[WalletSummary]) {
        let disk_len = hints.len();
        for old in window.iter().filter(|old| !old.saved_accounts.is_empty()) {
            let Ok(index) = hints[..disk_len].binary_search_by(|row| row.name.cmp(&old.name))
            else {
                hints.push(old.clone());
                continue;
            };
            let row = &mut hints[index];
            // Only re-derivation knows which legacy paths are now covered by
            // cached indices. Let WalletSummary::remember enforce the limit then.
            for saved in old.saved_accounts.iter().rev() {
                if row.cached_account(saved.curve, &saved.path).is_none() {
                    row.saved_accounts.insert(0, saved.clone());
                }
            }
        }
    }

    /// Only the authenticated callback determines wallet names and addresses.
    /// The combined cache just suggests paths to re-derive for matching names.
    pub fn sync(
        &self,
        window: &[WalletSummary],
        authenticated_entries: impl FnOnce(&[WalletSummary]) -> Result<Vec<WalletSummary>>,
    ) -> Result<Vec<WalletSummary>> {
        let store = self.store();
        let (revision, bytes) = {
            let _lock = store.lock()?;
            (store.revision()?, store.read_bounded()?)
        };
        // Explicit sync can repair missing, oversized or malformed data, but an
        // I/O failure above must never be mistaken for an empty catalog.
        let mut hints = match bytes {
            StoreRead::Complete(raw) => serde_json::from_slice(&raw)
                .ok()
                .and_then(|rows| Self::validate(rows).ok())
                .unwrap_or_default(),
            StoreRead::Missing | StoreRead::Oversized => Vec::new(),
        };
        Self::add_window_hints(&mut hints, window);
        let entries = authenticated_entries(&hints)?;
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
        check_entry_count(entries.len())?;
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
        self.load_with_bytes().map(|(entries, _)| entries)
    }

    fn load_with_bytes(&self) -> Result<(Vec<SignerSummary>, Option<Vec<u8>>)> {
        let Some(raw) = self.store().read_bytes()? else {
            return Ok((Vec::new(), None));
        };
        let entries = serde_json::from_slice(&raw).map_err(|_| WalletError::Catalog)?;
        Ok((Self::validate(entries)?, Some(raw)))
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
        let rows: Vec<Row> = self.store().read()?;
        check_entry_count(rows.len())?;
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
        self.store().write(&entries)?;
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
        let Ok((mut existing, raw)) = self.load_with_bytes() else {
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
        // The protected deletion is final even when cache maintenance fails.
        let Ok(_lock) = store.lock() else {
            return Ok(false);
        };
        if store.revision() != Ok(revision) || store.read_bytes().as_ref() != Ok(&raw) {
            return Ok(false);
        }
        // Even a cache miss must invalidate older syncs. Replace the file
        // atomically without re-encoding unrelated entries.
        if cached.is_none()
            && let Some(bytes) = raw
        {
            return Ok(store.write_bytes(&bytes).is_ok());
        }
        existing.retain(|entry| entry.name != name);
        Ok(self.write(existing).is_ok())
    }

    pub fn sync(
        &self,
        authenticated_entries: impl FnOnce(&[SignerSummary]) -> Result<Vec<SignerSummary>>,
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
            let entries = Self::validate(authenticated_entries(&[])?)?;
            return Ok(SignerSync {
                entries,
                saved: false,
            });
        };
        let entries = Self::validate(authenticated_entries(&existing)?)?;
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
        // Both inputs are validated, sorted and unique. Replacing a row only
        // with a stored row of the same name preserves those invariants.
        let mut merged = Vec::with_capacity(entries.len());
        for entry in &entries {
            match entry.state {
                State::Verified(_) => merged.push(entry),
                State::Unavailable => {
                    if let Ok(index) = existing.binary_search_by(|s| s.name.cmp(&entry.name)) {
                        merged.push(&existing[index]);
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
        let saved = store.write(&merged).is_ok();
        Ok(SignerSync { entries, saved })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredPreferences {
    appearance: Appearance,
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
        self.store()
            .read::<StoredPreferences>()
            .unwrap_or_default()
            .appearance
    }

    pub fn save_appearance(&self, appearance: Appearance) -> Result<()> {
        let store = self.store();
        let _lock = store.lock()?;
        store.write(&StoredPreferences { appearance })
    }
}

#[cfg(test)]
pub(crate) use tests::with_preferences_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{KeyRequest, StoredWallet, WalletSeed};
    use std::os::unix::fs::PermissionsExt;
    use tempfile::{TempDir, tempdir};

    fn public_wallet() -> StoredWallet {
        StoredWallet {
            version: 1,
            mnemonic: "test test test test test test test test test test test junk".into(),
            passphrase: String::new(),
        }
    }

    fn rederive_public_wallet(hints: &[WalletSummary]) -> Result<Vec<WalletSummary>> {
        let wallet = public_wallet();
        Ok(vec![WalletSummary::refresh("public-test", &wallet, hints)?])
    }

    fn ethereum_request(index: u32) -> KeyRequest {
        use crate::model::{Curve::Secp256k1, account_path};

        KeyRequest {
            name: "public-test".into(),
            curve: Secp256k1,
            path: account_path(Secp256k1, index),
        }
    }

    #[test]
    fn address_refresh_preserves_accounts_saved_by_another_window() {
        let (_dir, catalog) = fixture();
        let window = rederive_public_wallet(&[]).unwrap().remove(0);
        catalog.upsert(window.clone()).unwrap();
        let seed = WalletSeed::new(&public_wallet()).unwrap();
        let refresh = |request: &KeyRequest| {
            Catalog::refresh_address(Some(&catalog), &window, |hints| {
                seed.refresh_address(request, hints)
            })
            .unwrap()
        };
        let first = refresh(&ethereum_request(12));
        let second = refresh(&ethereum_request(13));
        assert!(first.saved && second.saved);

        let saved = catalog.load().unwrap().remove(0);
        assert_eq!(saved.saved_accounts.len(), 2);
        let fingerprint = second.summary.fingerprint().unwrap();
        for (index, address) in [(12, first.address), (13, second.address)] {
            assert_eq!(
                saved.verified_address(&ethereum_request(index), &fingerprint),
                Some(address.as_str())
            );
        }
    }

    #[test]
    fn address_refresh_keeps_the_verified_result_and_the_concurrent_write() {
        let (_dir, catalog) = fixture();
        let request = ethereum_request(13);
        let window = WalletSummary::named(request.name.clone());
        catalog.upsert(window.clone()).unwrap();
        let newer = rederive_public_wallet(&[]).unwrap().remove(0);
        let result = std::thread::scope(|scope| {
            Catalog::refresh_address(Some(&catalog), &window, |hints| {
                let (send, receive) = std::sync::mpsc::channel();
                let catalog = &catalog;
                let entry = newer.clone();
                scope.spawn(move || {
                    let _ = send.send(catalog.upsert(entry));
                });
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("authentication must not block catalog writers")?;
                WalletSeed::new(&public_wallet())?.refresh_address(&request, hints)
            })
        })
        .unwrap();
        assert_eq!(catalog.load().unwrap(), [newer]);
        assert!(!result.saved);
        assert_eq!(
            result.summary.cached_account(request.curve, &request.path),
            Some(result.address.as_str())
        );
    }

    #[test]
    fn sync_rederives_paths_saved_after_the_window_loaded() {
        use crate::model::Curve::Secp256k1;

        let (_dir, catalog) = fixture();
        let mut wallet = rederive_public_wallet(&[]).unwrap().remove(0);
        catalog.upsert(wallet.clone()).unwrap();
        let window = catalog.load().unwrap();
        let path = "m/44'/60'/0'/0/12";
        let stale = "0x0000000000000000000000000000000000000000";
        wallet.remember(Secp256k1, path, stale);
        catalog.upsert(wallet).unwrap();
        catalog.upsert(WalletSummary::named("gone".into())).unwrap();

        let synced = catalog.sync(&window, rederive_public_wallet).unwrap();
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].name, "public-test");
        let address = synced[0]
            .cached_account(Secp256k1, path)
            .expect("newly saved path");
        assert_ne!(address, stale);
        assert_eq!(catalog.load().unwrap(), synced);
    }

    #[test]
    fn sync_preserves_writes_made_during_authentication() {
        use crate::model::Curve::Ed25519;

        let (_dir, catalog) = fixture();
        let window = catalog.load().unwrap();
        let mut newer = rederive_public_wallet(&[]).unwrap().remove(0);
        let path = "m/44'/501'/12'/0'";
        newer.remember(Ed25519, path, "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96");
        let result = std::thread::scope(|scope| {
            catalog.sync(&window, |hints| {
                assert_eq!(hints, []);
                let (send, receive) = std::sync::mpsc::channel();
                let catalog = &catalog;
                let entry = newer.clone();
                scope.spawn(move || {
                    let _ = send.send(catalog.upsert(entry));
                });
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("a catalog writer must finish while sync waits for authentication")?;
                Ok(vec![WalletSummary::named("stale-snapshot".into())])
            })
        });
        assert_eq!(result, Err(WalletError::CatalogChanged));
        assert_eq!(catalog.load().unwrap(), [newer]);

        let retried = catalog.sync(&window, rederive_public_wallet).unwrap();
        assert!(retried[0].cached_account(Ed25519, path).is_some());
        assert_eq!(catalog.load().unwrap(), retried);
    }

    #[test]
    fn sync_recovers_window_paths_when_repairing_a_missing_or_invalid_catalog() {
        use crate::model::Curve::Secp256k1;

        let (_dir, catalog) = fixture_with_missing_parent();
        assert_eq!(catalog.load().unwrap(), []);
        let mut window = rederive_public_wallet(&[]).unwrap();
        let path = "m/44'/60'/0'/0/15";
        let stale = "0x0000000000000000000000000000000000000000";
        window[0].remember(Secp256k1, path, stale);
        let restored = catalog.sync(&window, rederive_public_wallet).unwrap();
        assert_ne!(restored[0].cached_account(Secp256k1, path).unwrap(), stale);
        assert_eq!(catalog.load().unwrap(), restored);

        let broken = b"invalid metadata";
        fs::write(&catalog.path, broken).unwrap();
        assert_eq!(
            catalog.sync(&window, |_| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        );
        assert_eq!(fs::read(&catalog.path).unwrap(), broken);
        let invalid = WalletSummary::named("bad name".into());
        assert_eq!(
            catalog.sync(&window, |_| Ok(vec![invalid])),
            Err(WalletError::Catalog)
        );
        assert_eq!(fs::read(&catalog.path).unwrap(), broken);
        assert_eq!(
            catalog.sync(&window, rederive_public_wallet).unwrap(),
            restored
        );
        assert_eq!(catalog.load().unwrap(), restored);
    }

    #[test]
    fn byte_limit_includes_json_quotes_and_preserves_the_last_good_file() {
        let (_dir, catalog) = fixture();
        let store = catalog.store();
        let mut value = "é".repeat(524_287);
        store.write(&value).unwrap();
        let original = fs::read(&catalog.path).unwrap();
        assert_eq!(original.len(), 1_048_576);
        assert_eq!(store.read::<String>().unwrap(), value);

        value.push('x');
        assert_eq!(store.write(&value), Err(WalletError::Catalog));
        assert_eq!(fs::read(&catalog.path).unwrap(), original);
        let oversized = serde_json::to_vec(&value).unwrap();
        assert_eq!(oversized.len(), 1_048_577);
        fs::write(&catalog.path, oversized).unwrap();
        assert_eq!(store.read::<String>(), Err(WalletError::Catalog));
    }

    #[test]
    fn sync_uses_hints_up_to_one_mib_and_repairs_larger_catalogs() {
        let (_dir, catalog) = fixture();
        let hint = [WalletSummary::named("hint".into())];
        let mut raw = br#"[{"name":"hint"}]"#.to_vec();
        for (size, expected_hints, repaired) in [
            (1_048_576, hint.as_slice(), vec![]),
            (1_048_577, &[], vec![]),
            (1_048_578, &[], rederive_public_wallet(&[]).unwrap()),
        ] {
            raw.resize(size, b' ');
            fs::write(&catalog.path, &raw).unwrap();
            if expected_hints.is_empty() {
                assert_eq!(catalog.load(), Err(WalletError::Catalog), "size={size}");
            }
            let restored = catalog
                .sync(&[], |hints| {
                    assert_eq!(hints, expected_hints, "size={size}");
                    Ok(repaired.clone())
                })
                .unwrap();
            assert_eq!(restored, repaired, "size={size}");
            assert_eq!(catalog.load().unwrap(), repaired, "size={size}");
            // A missing file also loads as empty. Sync must persist the empty list.
            if repaired.is_empty() {
                assert_eq!(fs::read(&catalog.path).unwrap(), b"[]", "size={size}");
            }
        }
    }

    #[test]
    fn load_and_sync_reject_a_symlink_to_a_readable_catalog() {
        let (_dir, catalog) = fixture();
        let target = Catalog {
            path: catalog.path.with_file_name("other.json"),
        };
        fs::write(&target.path, br#"[{"name":"other"}]"#).unwrap();
        assert_eq!(names(target.load().unwrap()), ["other"]);
        std::os::unix::fs::symlink(&target.path, &catalog.path).unwrap();
        assert_eq!(catalog.load(), Err(WalletError::Catalog));
        assert_eq!(catalog.sync(&[], |_| Ok(vec![])), Err(WalletError::Catalog));
        assert_eq!(fs::read_link(&catalog.path).unwrap(), target.path);
    }

    #[test]
    fn sync_rejects_a_fifo_without_waiting_for_a_writer() {
        let (_dir, catalog) = fixture();
        let path = std::ffi::CString::new(catalog.path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: path is a live, NUL-terminated path inside the test directory.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);

        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(catalog.sync(&[], |_| Ok(Vec::new())));
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(2));
        assert_eq!(
            result.expect("sync blocked on a FIFO"),
            Err(WalletError::Catalog)
        );
    }

    #[test]
    fn sync_fills_spare_capacity_with_distinct_window_paths_before_disk_paths() {
        use crate::model::{Curve::Secp256k1, MAX_SAVED_ACCOUNTS, account_path};

        let (_dir, catalog) = fixture();
        let mut window = rederive_public_wallet(&[]).unwrap();
        let mut disk = window[0].clone();
        let stale = "0x0000000000000000000000000000000000000000";
        // A legacy catalog can remember index 2 before the index cache exists.
        // Rebuilding the cache must free that slot for a custom path.
        disk.ethereum_accounts.clear();
        disk.remember(Secp256k1, &account_path(Secp256k1, 2), stale);
        for index in 100..100 + MAX_SAVED_ACCOUNTS as u32 - 1 {
            disk.remember(Secp256k1, &account_path(Secp256k1, index), stale);
        }
        assert_eq!(disk.saved_accounts.len(), MAX_SAVED_ACCOUNTS);
        disk.saved_accounts[2].path = "m/44h/60h/00h/0/101".into();
        catalog.upsert(disk).unwrap();
        // The alias must not consume the one free slot or displace a newer disk path.
        for index in [12, 13, 101] {
            window[0].remember(Secp256k1, &account_path(Secp256k1, index), stale);
        }
        let synced = catalog.sync(&window, rederive_public_wallet).unwrap();
        let saved = &synced[0].saved_accounts;
        assert_eq!(saved.len(), MAX_SAVED_ACCOUNTS);
        assert_eq!(saved[0].path, account_path(Secp256k1, 13));
        for (index, account) in saved[1..].iter().enumerate() {
            assert_eq!(account.path, account_path(Secp256k1, 100 + index as u32));
        }
        assert_eq!(catalog.load().unwrap(), synced);
    }

    fn names(entries: Vec<WalletSummary>) -> Vec<String> {
        entries.into_iter().map(|e| e.name).collect()
    }

    fn fixture() -> (TempDir, Catalog) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("wallets.json");
        (dir, Catalog { path })
    }

    fn fixture_with_missing_parent() -> (TempDir, Catalog) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("group/wallets.json");
        (dir, Catalog { path })
    }

    fn signer_fixture() -> (TempDir, SignerCatalog) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("signers.json");
        (dir, SignerCatalog { path })
    }

    #[test]
    fn raw_entry_limit_precedes_wallet_deduplication_and_signer_selection() {
        let (dir, wallets) = fixture();
        let signers = SignerCatalog {
            path: dir.path().join("signers.json"),
        };
        let wallet = WalletSummary::named("repeat".into());
        let rows = vec![wallet.clone(); 10_001];
        let entries: Vec<_> = (0..10_001)
            .map(|i| SignerSummary {
                name: format!("entry{i}"),
                ..SignerSummary::default()
            })
            .collect();

        let allowed_wallets = &rows[..10_000];
        wallets.store().write(&allowed_wallets).unwrap();
        assert_eq!(wallets.load().unwrap(), [wallet]);
        let allowed_signers = &entries[..10_000];
        signers.store().write(&allowed_signers).unwrap();
        assert_eq!(signers.load().unwrap().len(), 10_000);
        assert_eq!(
            signers.selection("entry0").unwrap().as_ref(),
            Some(&entries[0])
        );

        wallets.store().write(&rows).unwrap();
        signers.store().write(&entries).unwrap();
        assert_eq!(wallets.load(), Err(WalletError::Catalog));
        assert_eq!(signers.load(), Err(WalletError::Catalog));
        assert_eq!(signers.selection("entry0"), Err(WalletError::Catalog));
    }

    #[test]
    fn group_component_limit_preserves_each_catalog_path() {
        let group = "a".repeat(255);
        for (path, filename) in [
            (Catalog::for_group(&group).unwrap().path, "wallets.json"),
            (
                SignerCatalog::for_group(&group).unwrap().path,
                "signers.json",
            ),
            (
                PreferencesStore::for_group(&group).unwrap().path,
                "preferences.json",
            ),
        ] {
            assert!(path.ends_with(Path::new(&group).join(filename)));
        }

        let too_long = "a".repeat(256);
        assert!(matches!(
            Catalog::for_group(&too_long),
            Err(WalletError::Catalog)
        ));
        assert!(matches!(
            SignerCatalog::for_group(&too_long),
            Err(WalletError::Catalog)
        ));
        assert!(matches!(
            PreferencesStore::for_group(&too_long),
            Err(WalletError::Catalog)
        ));
    }

    #[test]
    fn curveless_origin_path_limit_counts_stored_bytes() {
        use crate::model::SignerOrigin;
        let (_dir, catalog) = signer_fixture();
        let load = |path: &str| {
            catalog
                .store()
                .write(&serde_json::json!([{
                    "name": "example",
                    "origin": {"kind": "derived", "wallet": "sample", "path": path}
                }]))
                .unwrap();
            catalog.load()
        };
        let max = "é".repeat(64);
        for path in [" ", max.as_str()] {
            let entries = load(path).unwrap();
            assert_eq!(
                entries[0].origin,
                Some(SignerOrigin::Derived {
                    wallet: "sample".into(),
                    path: path.into(),
                })
            );
        }
        assert_eq!(load(""), Err(WalletError::Catalog));
        assert_eq!(load(&format!("{max}a")), Err(WalletError::Catalog));
    }

    #[test]
    fn export_lock_is_exclusive_and_releases_on_drop() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("group/signer-export.lock");
        let first = acquire_export_lock(&path).unwrap();
        assert_eq!(
            acquire_export_lock(&path).unwrap_err(),
            crate::export::Error::Busy
        );
        drop(first);
        drop(acquire_export_lock(&path).unwrap());
    }

    #[test]
    fn wallet_deletion_preserves_concurrent_writes_even_an_identical_replacement() {
        let (_dir, catalog) = fixture();
        let wallet = WalletSummary::named("same".into());
        let replacement = WalletSummary {
            ethereum_address: Some("0x0000000000000000000000000000000000000000".into()),
            solana_address: Some("11111111111111111111111111111111".into()),
            ..wallet.clone()
        };
        let other = WalletSummary::named("other".into());
        for (write, expected) in [
            (wallet.clone(), vec![wallet.clone()]),
            (replacement.clone(), vec![replacement]),
            (other.clone(), vec![other, wallet.clone()]),
        ] {
            catalog.upsert(wallet.clone()).unwrap();
            let updated = std::thread::scope(|scope| {
                Catalog::remove_after(Some(&catalog), "same", |_| {
                    let (send, receive) = std::sync::mpsc::channel();
                    let catalog = &catalog;
                    scope.spawn(move || {
                        let _ = send.send(catalog.upsert(write));
                    });
                    receive
                        .recv_timeout(std::time::Duration::from_secs(2))
                        .expect("authentication must not block catalog writers")
                })
            });
            assert_eq!(updated, Ok(false));
            assert_eq!(catalog.load().unwrap(), expected);
        }
    }

    #[test]
    fn wallet_deletion_warns_when_an_uncached_wallet_appears_during_authentication() {
        let (_dir, catalog) = fixture();
        catalog.upsert(WalletSummary::named("b".into())).unwrap();
        let updated = Catalog::remove_after(Some(&catalog), "a", |name| {
            catalog.upsert(WalletSummary::named(name.into()))
        });
        assert_eq!(names(catalog.load().unwrap()), ["a", "b"]);
        assert_eq!(updated, Ok(false));
    }

    #[test]
    fn wallet_deletion_invalidates_an_older_sync_even_without_a_cached_entry() {
        let (_dir, catalog) = fixture();
        let mut deleted = Vec::new();
        let mut stale_sync = || {
            let result = catalog.sync(&[], |hints| {
                let mut stale = hints.to_vec();
                stale.push(WalletSummary::named("a".into()));
                let updated = Catalog::remove_after(Some(&catalog), "a", |name| {
                    deleted.push(name.to_owned());
                    Ok(())
                });
                assert_eq!(updated, Ok(true));
                Ok(stale)
            });
            assert_eq!(result, Err(WalletError::CatalogChanged));
        };
        stale_sync();
        assert_eq!(catalog.load().unwrap(), []);
        catalog.upsert(WalletSummary::named("b".into())).unwrap();
        stale_sync();
        assert_eq!(names(catalog.load().unwrap()), ["b"]);
        assert_eq!(deleted, ["a", "a"]);
    }

    #[test]
    fn wallet_deletion_warns_but_runs_once_even_when_the_cache_is_unavailable() {
        let (_dir, catalog) = fixture();
        let mut deleted = Vec::new();
        let mut delete = |name: &str| {
            deleted.push(name.to_owned());
            Ok(())
        };
        let unavailable = Catalog::for_group("../bad").ok();
        assert!(unavailable.is_none());
        assert_eq!(
            Catalog::remove_after(unavailable.as_ref(), "a", &mut delete),
            Ok(false)
        );

        fs::create_dir(&catalog.path).unwrap();
        assert_eq!(
            Catalog::remove_after(Some(&catalog), "b", &mut delete),
            Ok(false)
        );
        fs::remove_dir(&catalog.path).unwrap();

        fs::write(&catalog.path, b"broken").unwrap();
        assert_eq!(
            Catalog::remove_after(Some(&catalog), "c", delete),
            Ok(false)
        );
        assert_eq!(deleted, ["a", "b", "c"]);
        assert_eq!(fs::read(&catalog.path).unwrap(), b"broken");
        assert_eq!(
            Catalog::remove_after(Some(&catalog), "c", |_| Err(WalletError::Authentication)),
            Err(WalletError::Authentication)
        );
    }

    #[test]
    fn wallet_deletion_warns_when_the_cache_becomes_unwritable() {
        let (_dir, catalog) = fixture();
        catalog.upsert(WalletSummary::named("a".into())).unwrap();
        let updated = Catalog::remove_after(Some(&catalog), "a", |_| {
            let lock = catalog.path.with_extension("lock");
            fs::remove_file(&lock).unwrap();
            fs::create_dir(lock).unwrap();
            Ok(())
        });
        assert_eq!(updated, Ok(false));
        assert_eq!(names(catalog.load().unwrap()), ["a"]);
    }

    #[test]
    fn public_metadata_persistence_sync_and_failure_do_not_touch_keys() {
        let (_dir, c) = fixture();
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
            c.sync(&[], |_| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        );
        assert_eq!(names(c.load().unwrap()), ["first", "second"]);
        assert_eq!(
            Catalog::remove_after(Some(&c), "first", |_| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        );
        assert_eq!(names(c.load().unwrap()), ["first", "second"]);
        assert_eq!(
            Catalog::remove_after(Some(&c), "first", |_| Ok(())),
            Ok(true)
        );
        assert_eq!(names(c.load().unwrap()), ["second"]);
        fs::write(&c.path, b"invalid metadata").unwrap();
        assert_eq!(c.load(), Err(WalletError::Catalog));
        assert!(c.upsert(WalletSummary::named("third".into())).is_err());
        assert_eq!(
            names(
                c.sync(&[], |_| Ok(vec![WalletSummary::named("restored".into())]))
                    .unwrap()
            ),
            ["restored"]
        );
        assert!(
            c.upsert(WalletSummary::named("invalid name".into()))
                .is_err()
        );
        assert!(
            c.sync(&[], |_| Ok(vec![WalletSummary::named(
                "invalid name".into()
            )]))
            .is_err()
        );
        assert_eq!(names(c.load().unwrap()), ["restored"]);
    }

    #[test]
    fn concurrent_updates_and_untrusted_files() {
        let (_dir, c) = fixture_with_missing_parent();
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
        for rows in [r#"["other"]"#, r#"[{"name":"../bad"}]"#] {
            fs::write(&c.path, rows).unwrap();
            assert_eq!(c.load(), Err(WalletError::Catalog), "{rows}");
        }
    }

    #[test]
    fn legacy_path_aliases_merge_only_when_the_addresses_agree() {
        use crate::model::{Curve, SavedAccount};

        let (_dir, catalog) = fixture();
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
    }

    #[test]
    fn public_addresses_persist_without_secret_fields() {
        let (_dir, c) = fixture();
        let summary = rederive_public_wallet(&[]).unwrap().remove(0);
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
        let (_dir, catalog) = signer_fixture();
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
    }

    #[test]
    fn uncached_signer_deletion_invalidates_an_older_sync() {
        for initial in [None, Some("[]"), Some(r#"[ { "name": "other" } ]"#)] {
            let (_dir, catalog) = signer_fixture();
            if let Some(raw) = initial {
                fs::write(&catalog.path, raw).unwrap();
            }
            let stale = catalog.sync(|_| {
                let deleted = signer("a", 1);
                let updated = catalog.remove_after("a", |cached| {
                    assert_eq!(cached, None);
                    Ok(())
                });
                assert_eq!(updated, Ok(true));
                Ok(vec![deleted])
            });
            assert_eq!(stale, Err(WalletError::CatalogChanged));
            if let Some(raw) = initial {
                assert_eq!(fs::read_to_string(&catalog.path).unwrap(), raw);
            } else {
                assert_eq!(catalog.load().unwrap(), []);
            }
        }
    }

    #[test]
    fn signer_deletion_warns_and_preserves_concurrent_writes_even_with_identical_bytes() {
        for (name, prior) in [
            ("a", None),
            ("other", None),
            ("other", Some(2)), // Same bytes, new revision.
            ("a", Some(1)),
        ] {
            let (_dir, catalog) = signer_fixture();
            if let Some(byte) = prior {
                catalog.upsert(signer(name, byte)).unwrap();
            }
            let mut replacement = signer(name, 2);
            let updated = catalog.remove_after("a", |cached| {
                assert_eq!(cached.is_some(), name == "a" && prior.is_some());
                catalog.upsert(replacement.clone())
            });
            assert_eq!(updated, Ok(false));
            replacement.state = crate::model::record::State::Cached;
            assert_eq!(catalog.selection(name), Ok(Some(replacement.clone())));
            assert_eq!(catalog.load().unwrap(), [replacement]);
        }
    }

    #[test]
    fn failed_signer_deletion_leaves_the_cache_unchanged() {
        let (_dir, catalog) = signer_fixture();
        catalog.upsert(signer("a", 1)).unwrap();
        let before = fs::read(&catalog.path).unwrap();
        assert_eq!(
            catalog.remove_after("a", |_| Err(WalletError::Corrupt)),
            Err(WalletError::Corrupt)
        );
        assert_eq!(fs::read(&catalog.path).unwrap(), before);
    }

    #[test]
    fn signer_malformed_neighbor_cannot_disable_healthy_selection_or_be_rewritten() {
        let (_dir, catalog) = signer_fixture();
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
    }

    #[test]
    fn signer_cache_rejects_duplicate_names_and_preserves_unreadable_files() {
        let (_dir, catalog) = signer_fixture();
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
    }

    #[test]
    fn signer_catalog_persists_validates_and_removes_entries() {
        use crate::model::{Curve, SignerKey, SignerOrigin};
        use zeroize::Zeroizing;

        let dir = tempdir().unwrap();
        let catalog = SignerCatalog {
            path: dir.path().join("group/signers.json"),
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
    }

    #[test]
    fn signer_catalog_sync_snapshots_disk_origins_and_detects_concurrent_cli_writes() {
        use crate::model::{Curve, SignerKey, SignerOrigin};
        use zeroize::Zeroizing;

        let (_dir, catalog) = signer_fixture();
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
    }

    pub(crate) fn with_preferences_fixture(test: impl FnOnce(&PreferencesStore)) {
        let dir = tempdir().unwrap();
        test(&PreferencesStore {
            path: dir.path().join("group/preferences.json"),
        });
    }

    #[test]
    fn preferences_store_persists_appearance() {
        with_preferences_fixture(|prefs| {
            assert_eq!(prefs.load_appearance(), Appearance::System);
            for (mode, wire) in [
                (Appearance::Dark, "dark"),
                (Appearance::Light, "light"),
                (Appearance::System, "system"),
            ] {
                prefs.save_appearance(mode).unwrap();
                assert_eq!(
                    fs::read_to_string(&prefs.path).unwrap(),
                    format!(r#"{{"appearance":"{wire}"}}"#)
                );
                assert_eq!(prefs.load_appearance(), mode);
            }
            fs::write(&prefs.path, br#"{"appearance":"dark","extra":true}"#).unwrap();
            assert_eq!(prefs.load_appearance(), Appearance::System);
        });
    }
}
