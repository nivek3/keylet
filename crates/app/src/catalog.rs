use crate::model::{Result, WalletError, WalletSummary, validate_name};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

// This is an untrusted display cache. Keychain remains authoritative for every key read and deletion.
pub struct Catalog {
    path: PathBuf,
}

#[derive(PartialEq, Eq)]
struct CatalogRevision {
    device: u64,
    inode: u64,
    changed_at: i64,
    changed_nanos: i64,
}

impl Catalog {
    pub fn for_group(group: &str) -> Result<Self> {
        if group.is_empty()
            || group.len() > 255
            || !group
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(WalletError::Catalog);
        }
        let home = std::env::var_os("HOME").ok_or(WalletError::Catalog)?;
        Ok(Self {
            path: PathBuf::from(home)
                .join("Library/Application Support/Keylet")
                .join(group)
                .join("wallets.json"),
        })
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
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(WalletError::Catalog),
        };
        let mut bytes = Vec::new();
        file.take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|_| WalletError::Catalog)?;
        if bytes.len() > 1_048_576 {
            return Err(WalletError::Catalog);
        }
        let entries = serde_json::from_slice(&bytes).map_err(|_| WalletError::Catalog)?;
        Self::validate(entries)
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
            .open(parent.join("wallets.lock"))
            .map_err(|_| WalletError::Catalog)?;
        // SAFETY: `lock` is an open file, so its descriptor is valid for this call.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(WalletError::Catalog);
        }
        Ok(lock)
    }

    fn write(&self, names: Vec<WalletSummary>) -> Result<Vec<WalletSummary>> {
        let names = Self::validate(names)?;
        let bytes = serde_json::to_vec(&names).map_err(|_| WalletError::Catalog)?;
        if bytes.len() > 1_048_576 {
            return Err(WalletError::Catalog);
        }
        self.write_bytes(&bytes)?;
        Ok(names)
    }

    fn write_bytes(&self, bytes: &[u8]) -> Result<()> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| WalletError::Catalog)?
            .as_nanos();
        let temp = self
            .path
            .with_file_name(format!(".wallets-{}-{nonce}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|_| WalletError::Catalog)?;
        let result = (|| {
            file.write_all(bytes).map_err(|_| WalletError::Catalog)?;
            file.sync_all().map_err(|_| WalletError::Catalog)?;
            fs::rename(&temp, &self.path).map_err(|_| WalletError::Catalog)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    pub fn upsert(&self, entry: WalletSummary) -> Result<()> {
        let _lock = self.lock()?;
        let mut names = self.load()?;
        names.retain(|old| old.name != entry.name);
        names.push(entry);
        self.write(names).map(|_| ())
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        validate_name(name).map_err(|_| WalletError::Catalog)?;
        let _lock = self.lock()?;
        let mut names = self.load()?;
        names.retain(|n| n.name != name);
        self.write(names).map(|_| ())
    }

    pub fn sync(
        &self,
        authenticated_entries: impl FnOnce() -> Result<Vec<WalletSummary>>,
    ) -> Result<Vec<WalletSummary>> {
        let revision = self.revision()?;
        let entries = authenticated_entries()?;
        let _lock = self.lock()?;
        if self.revision()? != revision {
            return Err(WalletError::CatalogChanged);
        }
        self.write(entries)
    }

    fn revision(&self) -> Result<Option<CatalogRevision>> {
        let metadata = match fs::symlink_metadata(&self.path) {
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
}
