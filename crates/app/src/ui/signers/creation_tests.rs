use super::*;
use crate::{
    model::{
        ETH_DERIVATION_PATH, Result, SignerKey, StoredWallet, derive_signer,
        record::{Identity, Record},
    },
    signer::{CreationVault, parse_create},
};
use std::cell::{Cell, RefCell};
use zeroize::Zeroizing;

#[derive(Default)]
struct FakeVault {
    events: RefCell<Vec<&'static str>>,
    warning: RefCell<String>,
    inserted: Cell<Option<Identity>>,
    stop: Option<WalletError>,
}

impl CreationVault for FakeVault {
    fn confirm_risk(&self, warning: &str) -> Result<()> {
        self.events.borrow_mut().push("confirm");
        warning.clone_into(&mut self.warning.borrow_mut());
        match self.stop {
            Some(e @ (WalletError::Cancelled | WalletError::Configuration)) => Err(e),
            _ => Ok(()),
        }
    }

    fn instance(&self) -> Result<[u8; 16]> {
        self.events.borrow_mut().push("instance");
        Ok([1; 16])
    }

    fn make_key(&self, request: &Create) -> Result<SignerKey> {
        match &request.origin {
            SignerOrigin::Imported => Err(WalletError::Input),
            SignerOrigin::Random => {
                self.events.borrow_mut().push("random");
                Ok(SignerKey {
                    curve: request.curve,
                    secret: Zeroizing::new([17; 32]),
                })
            }
            SignerOrigin::Derived { path, .. } => {
                self.events.borrow_mut().push("wallet auth");
                if self.stop == Some(WalletError::Authentication) {
                    return Err(WalletError::Authentication);
                }
                let public_fixture = StoredWallet {
                    version: 1,
                    mnemonic: "test test test test test test test test test test test junk".into(),
                    passphrase: String::new(),
                };
                derive_signer(&public_fixture, request.curve, path)
            }
        }
    }

    fn add(&self, name: &str, record: &Record) -> Result<()> {
        self.events.borrow_mut().push("add");
        if self.inserted.get().is_some() {
            return Err(WalletError::Duplicate);
        }
        let data = record.encode("test", "service", name)?;
        let checked = Record::decode("test", "service", name, &data)?;
        self.inserted.set(Some(checked.identity));
        Ok(())
    }

    fn cache(&self, summary: &SignerSummary) -> Result<()> {
        self.events.borrow_mut().push("cache");
        if self.inserted.get().map(State::Verified) != Some(summary.state) {
            return Err(WalletError::Internal);
        }
        if self.stop == Some(WalletError::Catalog) {
            Err(WalletError::Catalog)
        } else {
            Ok(())
        }
    }
}

#[test]
fn gui_and_cli_create_matrix() {
    let mut cases = 0;
    for (curve, path) in [
        (Curve::Ed25519, SOL_DERIVATION_PATH),
        (Curve::Secp256k1, ETH_DERIVATION_PATH),
    ] {
        for (mode, operation) in [
            (NewSignerMode::Random, "create"),
            (NewSignerMode::Derive, "derive"),
            (NewSignerMode::Import, "import"),
        ] {
            for choice in [None, Some("no"), Some("yes")] {
                let mut view = SignerView {
                    name: "bot".into(),
                    curve,
                    mode,
                    path: path.into(),
                    source_wallet: "test".into(),
                    ..SignerView::default()
                };
                let mut args = vec!["--curve".to_string(), curve.to_string()];
                if mode == NewSignerMode::Derive {
                    args.extend(["--wallet", "test", "--path", path].map(str::to_owned));
                }
                if let Some(value) = choice {
                    view.exportable = value == "yes";
                    args.extend(["--exportable", value].map(str::to_owned));
                }
                let gui = view.request().unwrap();
                let cli = parse_create(operation, "bot", &args).unwrap();
                assert_eq!(gui, cli);
                for request in [gui, cli] {
                    let fake = FakeVault::default();
                    let imported = (mode == NewSignerMode::Import)
                        .then(|| parse_key(curve, &"22".repeat(32)).unwrap());
                    let created = request.execute(&fake, imported).unwrap();
                    let identity = fake.inserted.get().unwrap();
                    assert_eq!(created.summary.curve, Some(curve));
                    assert!(created.cached);
                    let mut events = vec![];
                    if choice == Some("yes") {
                        events.push("confirm");
                        assert_eq!(identity.policy, Policy::Exportable);
                        let text = fake.warning.borrow();
                        assert!(
                            text.contains("same seed")
                                && text.contains("bridge")
                                && text.contains("bot")
                        );
                        assert_eq!(text.contains("non-hardened"), curve == Curve::Secp256k1);
                    } else {
                        assert_eq!(identity.policy, Policy::SignOnly);
                    }
                    events.push("instance");
                    if mode == NewSignerMode::Derive {
                        assert_eq!(identity.source, Source::Wallet);
                        events.push("wallet auth");
                    } else if mode == NewSignerMode::Import {
                        assert_eq!(identity.source, Source::Imported);
                        assert_eq!(created.summary.origin, Some(SignerOrigin::Imported));
                        assert!(created.summary.matches("imported"));
                        assert!(
                            !serde_json::to_string(&created.summary)
                                .unwrap()
                                .contains(&"22".repeat(32))
                        );
                    } else {
                        assert_eq!(identity.source, Source::Random);
                        events.push("random");
                    }
                    events.extend(["add", "cache"]);
                    assert_eq!(*fake.events.borrow(), events);
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 36);
}

#[test]
fn no_confirmation_or_wallet_auth_no_add_and_cache_failure_never_retries() {
    let request = Create {
        name: "agent".into(),
        curve: Curve::Secp256k1,
        origin: SignerOrigin::Derived {
            wallet: "test".into(),
            path: ETH_DERIVATION_PATH.into(),
        },
        policy: Policy::Exportable,
    };
    for stop in [
        WalletError::Configuration,
        WalletError::Cancelled,
        WalletError::Authentication,
    ] {
        let fake = FakeVault {
            stop: Some(stop),
            ..FakeVault::default()
        };
        assert_eq!(request.execute(&fake, None).err(), Some(stop));
        assert_eq!(fake.inserted.get(), None);
        if stop == WalletError::Authentication {
            assert_eq!(
                *fake.events.borrow(),
                ["confirm", "instance", "wallet auth"]
            );
        } else {
            assert_eq!(*fake.events.borrow(), ["confirm"]);
        }
    }
    let fake = FakeVault {
        stop: Some(WalletError::Catalog),
        ..FakeVault::default()
    };
    assert!(!request.execute(&fake, None).unwrap().cached);
    assert_eq!(
        *fake.events.borrow(),
        ["confirm", "instance", "wallet auth", "add", "cache"]
    );
    let first = fake.inserted.get();
    let second = Create {
        policy: Policy::SignOnly,
        ..request
    };
    assert_eq!(
        second.execute(&fake, None).err(),
        Some(WalletError::Duplicate)
    );
    assert_eq!(fake.inserted.get(), first);
    assert_eq!(fake.events.borrow().last(), Some(&"add"));
}

#[test]
fn import_requires_matching_source_and_curve_before_confirmation_or_write() {
    let fake = FakeVault::default();
    let mut request = Create {
        name: "bot".into(),
        curve: Curve::Ed25519,
        origin: SignerOrigin::Imported,
        policy: Policy::Exportable,
    };
    assert_eq!(request.execute(&fake, None).err(), Some(WalletError::Input));
    let key = |curve| Some(parse_key(curve, &"11".repeat(32)).unwrap());
    assert_eq!(
        request.execute(&fake, key(Curve::Secp256k1)).err(),
        Some(WalletError::Input)
    );
    request.origin = SignerOrigin::Random;
    assert_eq!(
        request.execute(&fake, key(Curve::Ed25519)).err(),
        Some(WalletError::Input)
    );
    assert!(fake.events.borrow().is_empty());
}
