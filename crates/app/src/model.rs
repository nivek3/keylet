use serde::{Deserialize, Serialize};
pub use wallet_crypto::Curve;
use wallet_crypto::{DeriveError, PublicKey, Seed, canonical_derivation_path, encode_hex};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub use crate::error::{Result, WalletError};

pub const ETH_DERIVATION_PATH: &str = "m/44'/60'/0'/0/0";
pub const SOL_DERIVATION_PATH: &str = "m/44'/501'/0'/0'";
/// Account indices whose public addresses are cached for display without a key read.
pub const CACHED_ACCOUNTS: u32 = 10;
/// Other derived addresses remembered after an authenticated read, newest last.
pub const MAX_SAVED_ACCOUNTS: usize = 32;

#[derive(Serialize, Deserialize)]
pub struct KeyRequest {
    pub name: String,
    pub path: String,
    pub curve: Curve,
}

impl KeyRequest {
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        if self.curve.valid_wallet_path(&self.path) {
            Ok(())
        } else {
            Err(WalletError::Input)
        }
    }

    pub fn validate_identifier(&self, expected: &str) -> Result<()> {
        self.validate()?;
        let len = if self.curve == Curve::Secp256k1 {
            40
        } else {
            64
        };
        if expected.len() != len + 2
            || !expected.starts_with("0x")
            || !expected[2..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(WalletError::Input);
        }
        Ok(())
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    if wallet_crypto::valid_wallet_name(name) {
        Ok(())
    } else {
        Err(WalletError::Input)
    }
}

pub struct DeletePlan {
    pub remaining: Vec<String>,
    pub deleted: usize,
    pub confirmed: bool,
}

impl DeletePlan {
    pub fn new(mut names: Vec<String>) -> Result<Self> {
        if names.is_empty() {
            return Err(WalletError::Input);
        }
        for name in &names {
            validate_name(name)?;
        }
        names.sort();
        names.dedup();
        Ok(Self {
            remaining: names,
            deleted: 0,
            confirmed: false,
        })
    }

    pub fn execute(&mut self, mut delete: impl FnMut(&str) -> Result<()>) -> Result<()> {
        if !self.confirmed || self.remaining.is_empty() {
            return Err(WalletError::Input);
        }
        self.confirmed = false;
        // Keep the confirmed snapshot; a failure stops before touching any later names.
        while let Some(name) = self.remaining.first() {
            delete(name)?;
            self.remaining.remove(0);
            self.deleted += 1;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct StoredWallet {
    #[zeroize(skip)]
    pub version: u32,
    pub mnemonic: String,
    pub passphrase: String,
}

/// A public address derived for a path outside the cached account indices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedAccount {
    pub curve: Curve,
    pub path: String,
    pub address: String,
}

/// The standard account path for an index: the last Ethereum component, or the
/// Solana account component (every Solana component is hardened).
pub fn account_path(curve: Curve, index: u32) -> String {
    match curve {
        Curve::Secp256k1 => format!("m/44'/60'/0'/0/{index}"),
        Curve::Ed25519 => format!("m/44'/501'/{index}'/0'"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WalletSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ethereum_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solana_address: Option<String>,
    /// Public addresses for account indices `0..CACHED_ACCOUNTS`, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ethereum_accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solana_accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_accounts: Vec<SavedAccount>,
}

impl WalletSummary {
    /// Covers the wallet name, curves, paths and public addresses in their serialized order.
    pub fn fingerprint(&self) -> Result<[u8; 32]> {
        use sha3::{Digest, Sha3_256};
        let bytes = serde_json::to_vec(self).map_err(|_| WalletError::Catalog)?;
        Ok(Sha3_256::digest(bytes).into())
    }

    pub fn verified_address(&self, request: &KeyRequest, fingerprint: &[u8]) -> Option<&str> {
        if request.name != self.name || self.fingerprint().ok()? != fingerprint {
            return None;
        }
        self.cached_account(request.curve, &request.path)
    }

    #[cfg(test)]
    pub fn named(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }

    /// Rebuilds the display cache from a Keychain read. `remembered` paths are
    /// re-derived from the wallet, never copied, so a stale or tampered catalog entry
    /// cannot survive a read; paths that no longer validate are dropped.
    pub fn from_wallet(
        name: &str,
        wallet: &StoredWallet,
        remembered: &[SavedAccount],
    ) -> Result<Self> {
        Self::from_seed(name, &WalletSeed::new(wallet)?, remembered)
    }

    /// As `from_wallet`, reusing a seed already computed for this wallet.
    pub fn from_seed(name: &str, seed: &WalletSeed, remembered: &[SavedAccount]) -> Result<Self> {
        let derive = |curve, path: String| {
            seed.derive(
                &KeyRequest {
                    name: name.into(),
                    curve,
                    path,
                },
                None,
            )
        };
        let accounts = |curve| {
            (0..CACHED_ACCOUNTS)
                .map(|index| derive(curve, account_path(curve, index)).map(|pair| pair.address))
                .collect::<Result<Vec<_>>>()
        };
        let ethereum_accounts = accounts(Curve::Secp256k1)?;
        let solana_accounts = accounts(Curve::Ed25519)?;
        let mut summary = Self {
            name: name.into(),
            ethereum_address: ethereum_accounts.first().cloned(),
            solana_address: solana_accounts.first().cloned(),
            ethereum_accounts,
            solana_accounts,
            saved_accounts: Vec::new(),
        };
        for saved in remembered {
            if let Ok(pair) = derive(saved.curve, saved.path.clone()) {
                summary.remember(saved.curve, &saved.path, &pair.address);
            }
        }
        Ok(summary)
    }

    /// Remembers an authenticated derivation so its address shows without a key read
    /// next time. The oldest entry is dropped beyond `MAX_SAVED_ACCOUNTS`.
    pub fn remember(&mut self, curve: Curve, path: &str, address: &str) {
        let Some(path) = canonical_derivation_path(path) else {
            return;
        };
        if self.cached_canonical_account(curve, &path).is_some() {
            return;
        }
        self.saved_accounts.push(SavedAccount {
            curve,
            path,
            address: address.into(),
        });
        if self.saved_accounts.len() > MAX_SAVED_ACCOUNTS {
            self.saved_accounts.remove(0);
        }
    }

    /// Look up a cached address by its child indices, including remembered paths.
    pub fn cached_account(&self, curve: Curve, path: &str) -> Option<&str> {
        self.cached_canonical_account(curve, &canonical_derivation_path(path)?)
    }

    fn cached_canonical_account(&self, curve: Curve, path: &str) -> Option<&str> {
        let accounts = match curve {
            Curve::Secp256k1 => &self.ethereum_accounts,
            Curve::Ed25519 => &self.solana_accounts,
        };
        (0..accounts.len() as u32)
            .position(|index| account_path(curve, index) == path)
            .map(|index| accounts[index].as_str())
            // The default addresses predate the index cache and cover index 0.
            .or_else(|| match curve {
                Curve::Secp256k1 if path == ETH_DERIVATION_PATH => self.ethereum_address.as_deref(),
                Curve::Ed25519 if path == SOL_DERIVATION_PATH => self.solana_address.as_deref(),
                _ => None,
            })
            .or_else(|| {
                self.saved_accounts
                    .iter()
                    .find(|saved| {
                        saved.curve == curve
                            && (saved.path == path
                                || canonical_derivation_path(&saved.path).as_deref() == Some(path))
                    })
                    .map(|saved| saved.address.as_str())
            })
    }

    pub fn validate_and_deduplicate(&mut self) -> Result<()> {
        validate_name(&self.name).map_err(|_| WalletError::Catalog)?;
        let ethereum = |eth: &String| {
            eth.len() == 42
                && eth.starts_with("0x")
                && eth[2..].bytes().all(|b| b.is_ascii_hexdigit())
        };
        let solana = |sol: &String| {
            sol.len() <= 44
                && bs58::decode(sol)
                    .into_vec()
                    .is_ok_and(|bytes| bytes.len() == 32)
        };
        let limit = CACHED_ACCOUNTS as usize;
        let saved = |saved: &SavedAccount| {
            saved.curve.valid_wallet_path(&saved.path)
                && match saved.curve {
                    Curve::Secp256k1 => ethereum(&saved.address),
                    Curve::Ed25519 => solana(&saved.address),
                }
        };
        let has_defaults = self.ethereum_address.is_some();
        let index_zero_matches = |accounts: &[String], default: &Option<String>| {
            accounts
                .first()
                .is_none_or(|first| Some(first) == default.as_ref())
        };
        // Index 0 must agree with the default address, and derived caches require defaults.
        if !index_zero_matches(&self.ethereum_accounts, &self.ethereum_address)
            || !index_zero_matches(&self.solana_accounts, &self.solana_address)
            || (!has_defaults
                && (!self.ethereum_accounts.is_empty()
                    || !self.solana_accounts.is_empty()
                    || !self.saved_accounts.is_empty()))
        {
            return Err(WalletError::Catalog);
        }
        if self.ethereum_accounts.len() > limit
            || self.solana_accounts.len() > limit
            || self.saved_accounts.len() > MAX_SAVED_ACCOUNTS
            || !self.ethereum_accounts.iter().all(ethereum)
            || !self.solana_accounts.iter().all(solana)
            || !self.saved_accounts.iter().all(saved)
        {
            return Err(WalletError::Catalog);
        }
        match (&self.ethereum_address, &self.solana_address) {
            (None, None) => Ok(()),
            (Some(eth), Some(sol)) if ethereum(eth) && solana(sol) => Ok(()),
            _ => Err(WalletError::Catalog),
        }?;

        // Older catalogs can contain different spellings of the same path. Keep the
        // first spelling and its position when the addresses agree.
        let mut spellings = std::collections::HashSet::new();
        let mut addresses = std::collections::HashMap::new();
        let mut redundant = Vec::new();
        for (index, saved) in self.saved_accounts.iter().enumerate() {
            if !spellings.insert((saved.curve, &saved.path)) {
                return Err(WalletError::Catalog);
            }
            let path = canonical_derivation_path(&saved.path).ok_or(WalletError::Catalog)?;
            if let Some(previous) = addresses.insert((saved.curve, path), &saved.address) {
                let same_address = match saved.curve {
                    Curve::Secp256k1 => previous.eq_ignore_ascii_case(&saved.address),
                    Curve::Ed25519 => previous == &saved.address,
                };
                if !same_address {
                    return Err(WalletError::Catalog);
                }
                redundant.push(index);
            }
        }
        for index in redundant.into_iter().rev() {
            self.saved_accounts.remove(index);
        }
        Ok(())
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        [
            self.name.as_str(),
            self.ethereum_address.as_deref().unwrap_or(""),
            self.solana_address.as_deref().unwrap_or(""),
        ]
        .iter()
        .any(|value| value.to_ascii_lowercase().contains(&query))
    }
}

pub struct Derived {
    pub key: Zeroizing<[u8; 32]>,
    pub public_key: String,
    pub identifier: String,
    pub address: String,
}

pub fn normalize(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// A stored wallet's BIP-39 seed, computed once for several derivations.
pub struct WalletSeed(Seed);
impl WalletSeed {
    pub fn new(wallet: &StoredWallet) -> Result<Self> {
        check_wallet(wallet)?;
        Seed::new(&wallet.mnemonic, &wallet.passphrase)
            .map(Self)
            .map_err(derive_failure)
    }

    pub fn derive(&self, request: &KeyRequest, expected: Option<&str>) -> Result<Derived> {
        request.validate()?;
        if let Some(expected) = expected {
            request.validate_identifier(expected)?;
        }
        let (key, public) = self
            .0
            .derive(request.curve, &request.path)
            .map_err(derive_failure)?;
        let (public_key, address) = match public {
            PublicKey::Secp256k1(public) => (
                encode_hex(&public.compressed_bytes()),
                encode_hex(&public.ethereum_address()),
            ),
            PublicKey::Ed25519(public) => (encode_hex(&public), bs58::encode(public).into_string()),
        };
        let identifier = if request.curve == Curve::Secp256k1 {
            address.clone()
        } else {
            public_key.clone()
        };
        if expected.is_some_and(|value| !identifier.eq_ignore_ascii_case(value)) {
            return Err(if request.curve == Curve::Secp256k1 {
                WalletError::Address
            } else {
                WalletError::PublicKey
            });
        }
        Ok(Derived {
            key,
            public_key,
            identifier,
            address,
        })
    }
}

fn check_wallet(wallet: &StoredWallet) -> Result<()> {
    if wallet.version != 1 {
        return Err(WalletError::Corrupt);
    }
    if wallet.mnemonic.is_empty() || wallet.mnemonic.len() > 4096 || wallet.passphrase.len() > 4096
    {
        return Err(WalletError::Input);
    }
    Ok(())
}

fn derive_failure(error: DeriveError) -> WalletError {
    match error {
        DeriveError::InvalidMnemonic => WalletError::Mnemonic,
        DeriveError::InvalidPath | DeriveError::DerivationFailed => WalletError::Derivation,
    }
}

/// A device-local signing key: a random key or a copy derived from a wallet.
pub struct SignerKey {
    pub curve: Curve,
    pub secret: Zeroizing<[u8; 32]>,
}

impl SignerKey {
    // Keychain encoding: one curve tag byte followed by the 32-byte secret.
    const ED25519_TAG: u8 = 0;
    const SECP256K1_TAG: u8 = 1;
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut data = Zeroizing::new(Vec::with_capacity(33));
        data.push(match self.curve {
            Curve::Ed25519 => Self::ED25519_TAG,
            Curve::Secp256k1 => Self::SECP256K1_TAG,
        });
        data.extend_from_slice(&*self.secret);
        data
    }

    pub fn decode(data: &[u8]) -> Result<Self> {
        let (&tag, secret) = data.split_first().ok_or(WalletError::Corrupt)?;
        let curve = match tag {
            Self::ED25519_TAG => Curve::Ed25519,
            Self::SECP256K1_TAG => Curve::Secp256k1,
            _ => return Err(WalletError::Corrupt),
        };
        let key = Self {
            curve,
            secret: Zeroizing::new(secret.try_into().map_err(|_| WalletError::Corrupt)?),
        };
        key.validate()?;
        Ok(key)
    }

    pub fn validate(&self) -> Result<()> {
        if self.curve == Curve::Secp256k1
            && wallet_crypto::secp256k1_public_key(&self.secret).is_none()
        {
            return Err(WalletError::Corrupt);
        }
        Ok(())
    }

    /// Computes the public key hex and optional Base58 address (Ed25519 only).
    pub fn public_key_and_address(&self) -> Result<(String, Option<String>)> {
        match self.curve {
            Curve::Ed25519 => {
                let public_key: [u8; 32] =
                    solana_ed25519::ed_sigs::SigningKey::from_bytes(&self.secret)
                        .verification_key()
                        .into();
                Ok((
                    encode_hex(&public_key),
                    Some(bs58::encode(public_key).into_string()),
                ))
            }
            Curve::Secp256k1 => {
                let public_key = wallet_crypto::secp256k1_public_key(&self.secret)
                    .ok_or(WalletError::Corrupt)?;
                Ok((encode_hex(&public_key), None))
            }
        }
    }
}

/// How a device-local signing key was created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SignerOrigin {
    Random,
    Derived { wallet: String, path: String },
}

/// Public display metadata cached for a device-local signer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignerSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<Curve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<SignerOrigin>,
}

impl SignerSummary {
    pub fn from_key(name: &str, key: &SignerKey, origin: Option<SignerOrigin>) -> Result<Self> {
        validate_name(name)?;
        let (public_key, address) = key.public_key_and_address()?;
        Ok(Self {
            name: name.into(),
            curve: Some(key.curve),
            public_key: Some(public_key),
            address,
            origin,
        })
    }

    /// SHA3-256 fingerprint covering the signer's name, curve, public key, address, and origin.
    pub fn fingerprint(&self) -> Result<[u8; 32]> {
        use sha3::{Digest, Sha3_256};
        let bytes = serde_json::to_vec(self).map_err(|_| WalletError::Catalog)?;
        Ok(Sha3_256::digest(bytes).into())
    }

    /// Preserves a remembered origin only when the curve and public key still match.
    pub fn carry_origin(
        previous: Option<&Self>,
        curve: Curve,
        public_key: &str,
    ) -> Option<SignerOrigin> {
        let old = previous?;
        if old.curve == Some(curve)
            && old
                .public_key
                .as_deref()
                .is_some_and(|pk| pk.eq_ignore_ascii_case(public_key))
        {
            old.origin.clone()
        } else {
            None
        }
    }

    pub fn matches_fingerprint(&self, fingerprint: &[u8]) -> bool {
        self.fingerprint()
            .is_ok_and(|expected| expected.as_slice() == fingerprint)
    }

    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name).map_err(|_| WalletError::Catalog)?;
        let hex_len = |text: &str, expected_bytes: usize| {
            text.len() == expected_bytes * 2 + 2
                && text.starts_with("0x")
                && text[2..].bytes().all(|b| b.is_ascii_hexdigit())
        };
        let valid_solana = |sol: &str| {
            sol.len() <= 44
                && bs58::decode(sol)
                    .into_vec()
                    .is_ok_and(|bytes| bytes.len() == 32)
        };
        match (
            self.curve,
            self.public_key.as_deref(),
            self.address.as_deref(),
        ) {
            (None, None, None) => {}
            (Some(Curve::Ed25519), Some(pk), Some(addr))
                if hex_len(pk, 32) && valid_solana(addr) => {}
            (Some(Curve::Secp256k1), Some(pk), None) if hex_len(pk, 33) => {}
            _ => return Err(WalletError::Catalog),
        }
        if let Some(SignerOrigin::Derived { wallet, path }) = &self.origin {
            validate_name(wallet).map_err(|_| WalletError::Catalog)?;
            if let Some(curve) = self.curve {
                if !curve.valid_signer_path(path) {
                    return Err(WalletError::Catalog);
                }
            } else if path.is_empty() || path.len() > 128 {
                return Err(WalletError::Catalog);
            }
        }
        Ok(())
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        let curve = self.curve.map_or("", |curve| match curve {
            Curve::Ed25519 => "ed25519 solana",
            Curve::Secp256k1 => "secp256k1 ethereum bitcoin",
        });
        let origin = match &self.origin {
            Some(SignerOrigin::Random) => "random",
            Some(SignerOrigin::Derived { wallet, .. }) => wallet.as_str(),
            None => "",
        };
        [
            self.name.as_str(),
            curve,
            self.public_key.as_deref().unwrap_or(""),
            self.address.as_deref().unwrap_or(""),
            origin,
        ]
        .iter()
        .any(|value| value.to_ascii_lowercase().contains(&query))
    }
}

/// Copy the key at a wallet path into a standalone signer key.
pub fn derive_signer(wallet: &StoredWallet, curve: Curve, path: &str) -> Result<SignerKey> {
    if !curve.valid_signer_path(path) {
        return Err(WalletError::Input);
    }
    check_wallet(wallet)?;
    let (secret, _) = wallet_crypto::derive(&wallet.mnemonic, &wallet.passphrase, curve, path)
        .map_err(derive_failure)?;
    Ok(SignerKey { curve, secret })
}

pub fn derive(
    wallet: &StoredWallet,
    request: &KeyRequest,
    expected: Option<&str>,
) -> Result<Derived> {
    // Cheap checks first, in the original order, before the PBKDF2 stretch.
    request.validate()?;
    check_wallet(wallet)?;
    if let Some(expected) = expected {
        request.validate_identifier(expected)?;
    }
    WalletSeed::new(wallet)?.derive(request, expected)
}

pub fn check_passphrase(passphrase: &str, confirmation: &str, empty: bool) -> Result<()> {
    if passphrase.len() > 4096 || confirmation.len() > 4096 {
        return Err(WalletError::Input);
    }
    if if empty {
        passphrase.is_empty() && confirmation.is_empty()
    } else {
        !passphrase.is_empty() && passphrase == confirmation
    } {
        Ok(())
    } else {
        Err(WalletError::Input)
    }
}

/// Creating a wallet waits for a backup confirmation. Importing one can be saved at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletSetup {
    Create,
    Import,
}

// Creation requires a matching backup or an explicit choice to skip it.
pub struct PendingWallet {
    wallet: StoredWallet,
    ready_to_save: bool,
}

impl PendingWallet {
    pub fn new(wallet: StoredWallet, setup: WalletSetup) -> Self {
        Self {
            wallet,
            ready_to_save: setup == WalletSetup::Import,
        }
    }

    pub fn phrase(&self) -> &str {
        &self.wallet.mnemonic
    }

    pub fn confirm(&mut self, phrase: &str) -> Result<()> {
        self.ready_to_save = *normalize(phrase) == self.wallet.mnemonic;
        if self.ready_to_save {
            Ok(())
        } else {
            Err(WalletError::Input)
        }
    }

    pub fn skip_backup(&mut self) {
        self.ready_to_save = true;
    }

    pub fn for_save(&self) -> Result<&StoredWallet> {
        if self.ready_to_save {
            Ok(&self.wallet)
        } else {
            Err(WalletError::Input)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORDS: &str = "test test test test test test test test test test test junk";
    fn wallet(passphrase: &str) -> StoredWallet {
        StoredWallet {
            version: 1,
            mnemonic: WORDS.into(),
            passphrase: passphrase.into(),
        }
    }

    #[test]
    fn address_copy_requires_a_matching_wallet_fingerprint_and_path() {
        let mut summary = WalletSummary::from_wallet("public-test", &wallet(""), &[]).unwrap();
        let digest = summary.fingerprint().unwrap();
        let mut selection = request(Curve::Secp256k1, ETH_DERIVATION_PATH);
        selection.name = summary.name.clone();
        assert_eq!(
            summary.verified_address(&selection, &digest),
            summary.ethereum_address.as_deref()
        );
        assert!(summary.verified_address(&selection, &[]).is_none());
        selection.name = "another-wallet".into();
        assert!(summary.verified_address(&selection, &digest).is_none());
        selection.name.clone_from(&summary.name);
        selection.path = account_path(Curve::Secp256k1, CACHED_ACCOUNTS);
        assert!(summary.verified_address(&selection, &digest).is_none());
        selection.path = ETH_DERIVATION_PATH.into();
        summary.ethereum_accounts.swap(0, 1);
        summary.ethereum_address = summary.ethereum_accounts.first().cloned();
        summary.validate_and_deduplicate().unwrap();
        assert!(summary.verified_address(&selection, &digest).is_none());
    }

    #[test]
    fn deletion_requires_confirmation_and_stops_at_first_failure() {
        assert!(DeletePlan::new(vec![]).is_err());
        assert!(DeletePlan::new(vec!["invalid name".into()]).is_err());
        let mut plan =
            DeletePlan::new(vec!["c".into(), "a".into(), "b".into(), "a".into()]).unwrap();
        let mut called = Vec::new();
        assert_eq!(
            plan.execute(|_| panic!("unconfirmed deletion")),
            Err(WalletError::Input)
        );
        plan.confirmed = true;
        assert_eq!(
            plan.execute(|name| {
                called.push(name.to_owned());
                if name == "b" {
                    Err(WalletError::Authentication)
                } else {
                    Ok(())
                }
            }),
            Err(WalletError::Authentication)
        );
        assert_eq!(called, ["a", "b"]);
        assert_eq!(plan.deleted, 1);
        assert_eq!(plan.remaining, ["b", "c"]);
        assert!(!plan.confirmed);
        assert_eq!(
            plan.execute(|_| panic!("retry requires new confirmation")),
            Err(WalletError::Input)
        );
        plan.confirmed = true;
        plan.execute(|name| {
            called.push(name.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(called, ["a", "b", "b", "c"]);
        assert_eq!(plan.deleted, 3);
        assert_eq!(plan.remaining, Vec::<String>::new());
        let mut cancelled = DeletePlan::new(vec!["kept".into()]).unwrap();
        cancelled.confirmed = true;
        assert_eq!(
            cancelled.execute(|_| Err(WalletError::Cancelled)),
            Err(WalletError::Cancelled)
        );
        assert_eq!(cancelled.remaining, ["kept"]);
        assert_eq!(cancelled.deleted, 0);
    }

    fn request(curve: Curve, path: &str) -> KeyRequest {
        KeyRequest {
            name: "public-test".into(),
            curve,
            path: path.into(),
        }
    }

    #[test]
    fn path_name_and_public_identifier_boundaries() {
        for name in ["", "x\n", "-x", "钱包", &"x".repeat(65)] {
            assert_eq!(validate_name(name), Err(WalletError::Input));
        }
        for path in ["m", "m/0'/1", "m/2147483648'", "m/0'\n", "m//0'"] {
            assert_eq!(
                request(Curve::Ed25519, path).validate(),
                Err(WalletError::Input)
            );
        }
        for path in [
            "m/44'/60'/0'/2/0",
            "m/44'/60'/2147483648'/0/0",
            "m/44'/60'/0'/0/0\n",
        ] {
            assert_eq!(
                request(Curve::Secp256k1, path).validate(),
                Err(WalletError::Input)
            );
        }
        assert!(serde_json::from_str::<KeyRequest>(r#"{"name":"x","path":"m/0'"}"#).is_err());
        assert!(
            serde_json::from_str::<KeyRequest>(r#"{"name":"x","path":"m/0'","curve":"p256"}"#)
                .is_err()
        );
        assert!(
            request(Curve::Ed25519, "m/0'")
                .validate_identifier(&format!("0x{}", "0".repeat(64)))
                .is_ok()
        );
        assert!(
            request(Curve::Ed25519, "m/0'")
                .validate_identifier(&format!("0x{}\n", "0".repeat(64)))
                .is_err()
        );
    }

    #[test]
    fn remembered_accounts_are_rederived_not_copied() {
        let stored: StoredWallet = serde_json::from_str(&format!(
            r#"{{"version":1,"mnemonic":"{WORDS}","passphrase":""}}"#
        ))
        .unwrap();
        let saved = |curve, path: &str, address: &str| SavedAccount {
            curve,
            path: path.into(),
            address: address.into(),
        };
        let address = |curve, path| {
            derive(&stored, &request(curve, path), None)
                .unwrap()
                .address
        };
        let eth_path = "m/44'/60'/0'/0/10";
        let sol_path = "m/44'/501'/12'/0'";
        let remembered = [
            // A stale or tampered address is replaced by the derived one.
            saved(Curve::Secp256k1, eth_path, &format!("0x{}", "0".repeat(40))),
            // A path that no longer validates is dropped.
            saved(
                Curve::Ed25519,
                "m/44'/501'/2'/0",
                "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96",
            ),
            // A path now covered by the index cache is not duplicated.
            saved(
                Curve::Secp256k1,
                "m/44'/60'/0'/0/2",
                "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc",
            ),
            saved(Curve::Ed25519, sol_path, &address(Curve::Ed25519, sol_path)),
        ];
        let mut summary = WalletSummary::from_wallet("public-test", &stored, &remembered).unwrap();
        assert_eq!(
            summary.saved_accounts,
            [
                saved(
                    Curve::Secp256k1,
                    eth_path,
                    &address(Curve::Secp256k1, eth_path)
                ),
                saved(Curve::Ed25519, sol_path, &address(Curve::Ed25519, sol_path)),
            ]
        );
        assert!(summary.validate_and_deduplicate().is_ok());
        assert_eq!(
            summary.cached_account(Curve::Secp256k1, "m/44h/60h/0h/0/0"),
            summary.ethereum_address.as_deref()
        );
        assert_eq!(
            summary.cached_account(Curve::Ed25519, "m/44h/501h/12h/0h"),
            Some(summary.saved_accounts[1].address.as_str())
        );
    }

    #[test]
    fn stored_wallet_and_independent_public_vectors() {
        let stored: StoredWallet = serde_json::from_str(&format!(
            r#"{{"version":1,"mnemonic":"{WORDS}","passphrase":""}}"#
        ))
        .unwrap();
        let pair = derive(
            &stored,
            &request(Curve::Secp256k1, "m/44'/60'/0'/0/0"),
            Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"),
        )
        .unwrap();
        assert_eq!(pair.key.len(), 32);
        assert_eq!(pair.public_key.len(), 68);
        assert!(pair.public_key.starts_with("0x02") || pair.public_key.starts_with("0x03"));
        let mut summary = WalletSummary::from_wallet("public-test", &stored, &[]).unwrap();
        assert_eq!(
            summary.ethereum_address.as_deref(),
            Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266")
        );
        assert_eq!(
            summary.solana_address.as_deref(),
            Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96")
        );
        assert_eq!(
            bs58::decode(summary.solana_address.as_ref().unwrap())
                .into_vec()
                .unwrap(),
            [
                0x0b, 0xf3, 0x2b, 0x9f, 0x0d, 0xb0, 0x96, 0x72, 0x03, 0x8f, 0xea, 0x36, 0x13, 0x9b,
                0x18, 0xf9, 0x8a, 0x5f, 0x01, 0x49, 0xef, 0x4c, 0xe0, 0x33, 0x2e, 0x44, 0xb9, 0xa7,
                0x7e, 0x83, 0xc2, 0x2d,
            ]
        );
        assert!(summary.validate_and_deduplicate().is_ok());
        assert_eq!(summary.ethereum_accounts.len(), CACHED_ACCOUNTS as usize);
        assert_eq!(summary.solana_accounts.len(), CACHED_ACCOUNTS as usize);
        assert_eq!(
            summary.cached_account(Curve::Secp256k1, "m/44'/60'/0'/0/2"),
            Some("0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc")
        );
        assert_eq!(
            summary.cached_account(Curve::Ed25519, "m/44'/501'/0'/0'"),
            Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96")
        );
        assert_eq!(
            summary.cached_account(Curve::Secp256k1, "m/44'/60'/0'/0/10"),
            None
        );
        assert_eq!(
            summary.cached_account(Curve::Ed25519, "m/44'/501'/2'/0"),
            None
        );
        let mut tampered = summary.clone();
        tampered.solana_accounts[3] = "not-an-address".into();
        assert!(tampered.validate_and_deduplicate().is_err());
        let mut remembered = summary.clone();
        remembered.remember(
            Curve::Secp256k1,
            "m/44'/60'/0'/0/2",
            "0xignored0000000000000000000000000000000000",
        );
        assert!(
            remembered.saved_accounts.is_empty(),
            "cached indices are not saved twice"
        );
        remembered.remember(
            Curve::Ed25519,
            "m/44'/501'/0'/1'",
            "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96",
        );
        assert_eq!(
            remembered.cached_account(Curve::Ed25519, "m/44'/501'/0'/1'"),
            Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96")
        );
        assert!(remembered.validate_and_deduplicate().is_ok());
        for index in 100..100 + MAX_SAVED_ACCOUNTS as u32 {
            remembered.remember(
                Curve::Secp256k1,
                &account_path(Curve::Secp256k1, index),
                "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266",
            );
        }
        assert_eq!(remembered.saved_accounts.len(), MAX_SAVED_ACCOUNTS);
        assert!(
            remembered
                .cached_account(Curve::Ed25519, "m/44'/501'/0'/1'")
                .is_none()
        );
        assert!(remembered.validate_and_deduplicate().is_ok());
        remembered.saved_accounts[0].path = "m/44'/501'/0'/1".into();
        assert!(remembered.validate_and_deduplicate().is_err());
        let mut mismatched = summary.clone();
        mismatched.ethereum_accounts[0] = mismatched.ethereum_accounts[1].clone();
        assert!(
            mismatched.validate_and_deduplicate().is_err(),
            "index 0 must match the default"
        );
        let mut duplicated = summary.clone();
        duplicated.remember(
            Curve::Ed25519,
            "m/44'/501'/0'/1'",
            "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96",
        );
        assert!(duplicated.validate_and_deduplicate().is_ok());
        duplicated
            .saved_accounts
            .push(duplicated.saved_accounts[0].clone());
        assert!(
            duplicated.validate_and_deduplicate().is_err(),
            "saved paths must be unique"
        );
        let mut orphaned = summary.clone();
        orphaned.ethereum_address = None;
        orphaned.solana_address = None;
        assert!(
            orphaned.validate_and_deduplicate().is_err(),
            "caches need default addresses"
        );
        let mut oversized = summary.clone();
        oversized
            .ethereum_accounts
            .push(oversized.ethereum_accounts[0].clone());
        assert!(oversized.validate_and_deduplicate().is_err());
        assert!(summary.matches(" PUBLIC-TEST "));
        assert!(summary.matches("f39fd6e5"));
        assert!(summary.matches("oeYf6KAJ"));
        assert!(summary.matches(""));
        assert!(!summary.matches("not-an-account"));
        for (passphrase, path, public) in [
            (
                "",
                "m/44'/501'/0'/0'",
                "0bf32b9f0db09672038fea36139b18f98a5f0149ef4ce0332e44b9a77e83c22d",
            ),
            (
                "",
                "m/44'/501'/1'/0'",
                "9245441f4a752ea6328c6d8d2d2afcb36d131db998a47ca04d6d5d8587d0b012",
            ),
            (
                "TREZOR",
                "m/44'/501'/0'/0'",
                "0bd89cf16f4f7a40a2839b8ca08832cebec6737bd30cae4af528e59e6c6b0f33",
            ),
            (
                "é",
                "m/44'/501'/0'/0'",
                "e0d2365114a62d771831bed83e660ef8d88c0b35bf9a166bc98e1f32b8255254",
            ),
            (
                "e\u{301}",
                "m/44'/501'/0'/0'",
                "e0d2365114a62d771831bed83e660ef8d88c0b35bf9a166bc98e1f32b8255254",
            ),
        ] {
            assert_eq!(
                derive(
                    &wallet(passphrase),
                    &request(Curve::Ed25519, path),
                    Some(&format!("0x{public}"))
                )
                .unwrap()
                .public_key,
                format!("0x{public}")
            );
        }
        assert!(matches!(
            derive(
                &stored,
                &request(Curve::Ed25519, "m/0'"),
                Some(&format!("0x{}", "0".repeat(64)))
            ),
            Err(WalletError::PublicKey)
        ));
        assert!(matches!(
            derive(
                &wallet(" "),
                &request(Curve::Secp256k1, "m/44'/60'/0'/0/0"),
                Some(&pair.identifier)
            ),
            Err(WalletError::Address)
        ));
    }

    #[test]
    fn backup_gate_and_explicit_passphrase() {
        assert!(check_passphrase("", "", false).is_err());
        assert!(check_passphrase(" ", " ", false).is_ok());
        assert!(check_passphrase(" ", " ", true).is_err());
        assert!(check_passphrase("", "", true).is_ok());
        assert!(check_passphrase("x", "y", false).is_err());
        let mut pending = PendingWallet::new(wallet(""), WalletSetup::Create);
        assert!(pending.for_save().is_err());
        assert!(pending.confirm("wrong backup").is_err());
        assert!(pending.for_save().is_err());
        assert!(pending.confirm(&format!("  {WORDS}\n")).is_ok());
        assert!(pending.for_save().is_ok());
        assert!(pending.confirm("wrong backup").is_err());
        assert!(pending.for_save().is_err());
    }

    #[test]
    fn explicit_backup_skip_preserves_wallet_and_does_not_authorize_other_drafts() {
        let mut pending = PendingWallet::new(wallet("test-passphrase"), WalletSetup::Create);
        assert!(pending.for_save().is_err());
        pending.skip_backup();
        let saved = pending.for_save().unwrap();
        assert_eq!(saved.mnemonic, WORDS);
        assert_eq!(saved.passphrase, "test-passphrase");
        assert!(
            PendingWallet::new(wallet(""), WalletSetup::Create)
                .for_save()
                .is_err()
        );
        assert!(pending.confirm("wrong backup").is_err());
        assert!(pending.for_save().is_err());
    }

    #[test]
    fn signer_summary_validates_curve_public_key_and_origin() {
        let ed_key = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([17; 32]),
        };
        let ed = SignerSummary::from_key("sol-bot", &ed_key, Some(SignerOrigin::Random)).unwrap();
        assert!(ed.validate().is_ok());
        assert!(ed.address.is_some());
        assert!(ed.matches("sol-bot"));
        assert!(ed.matches("random"));

        let secp_key = SignerKey {
            curve: Curve::Secp256k1,
            secret: Zeroizing::new([17; 32]),
        };
        let evm = SignerSummary::from_key(
            "evm-hot",
            &secp_key,
            Some(SignerOrigin::Derived {
                wallet: "trading".into(),
                path: "m/84'/0'/0'/0/0".into(),
            }),
        )
        .unwrap();
        assert!(evm.validate().is_ok());
        assert!(evm.address.is_none());
        assert!(evm.matches("trading"));

        let mut bad = evm;
        bad.address = Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into());
        assert!(bad.validate().is_err());

        let mut bad_ed = ed;
        bad_ed.address = None;
        assert!(bad_ed.validate().is_err());
    }

    #[test]
    fn signer_origin_and_fingerprint_bind_to_exact_public_key() {
        let key_a = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([17; 32]),
        };
        let key_b = SignerKey {
            curve: Curve::Ed25519,
            secret: Zeroizing::new([42; 32]),
        };
        let origin = SignerOrigin::Derived {
            wallet: "trading".into(),
            path: "m/44'/501'/0'/0'".into(),
        };
        let summary_a = SignerSummary::from_key("bot", &key_a, Some(origin.clone())).unwrap();
        let (pk_a, _) = key_a.public_key_and_address().unwrap();
        let (pk_b, _) = key_b.public_key_and_address().unwrap();
        assert_eq!(
            SignerSummary::carry_origin(Some(&summary_a), Curve::Ed25519, &pk_a),
            Some(origin)
        );
        assert_eq!(
            SignerSummary::carry_origin(Some(&summary_a), Curve::Ed25519, &pk_b),
            None
        );
        assert_eq!(
            SignerSummary::carry_origin(Some(&summary_a), Curve::Secp256k1, &pk_a),
            None
        );
        let fp = summary_a.fingerprint().unwrap();
        assert!(summary_a.matches_fingerprint(&fp));
        let summary_b = SignerSummary::from_key("bot", &key_b, None).unwrap();
        assert!(!summary_b.matches_fingerprint(&fp));
    }
}
