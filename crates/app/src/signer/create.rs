//! Both entry points validate and confirm the same immutable creation request.
use super::{
    AuthContext, Curve, Result, SignerCatalog, SignerKey, SignerOrigin, SignerSummary, Vault,
    WalletError, macos, model,
};
use model::record::{Identity, Policy, Record, State};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Create {
    pub name: String,
    pub curve: Curve,
    pub origin: SignerOrigin,
    pub policy: Policy,
}

pub(crate) struct Created {
    pub summary: SignerSummary,
    pub cached: bool,
}

pub(crate) trait CreationVault {
    fn confirm_risk(&self, warning: &str) -> Result<()>;
    fn make_key(&self, request: &Create) -> Result<SignerKey>;
    fn instance(&self) -> Result<[u8; 16]>;
    fn add(&self, name: &str, record: &Record) -> Result<()>;
    fn cache(&self, entry: &SignerSummary) -> Result<()>;
}

impl CreationVault for Vault {
    fn confirm_risk(&self, warning: &str) -> Result<()> {
        if !crate::lab::ENABLED {
            return Err(WalletError::Configuration);
        }
        macos::confirm(
            "Allow future private key export? / 允许今后导出私钥？",
            warning,
            "Allow export / 允许导出",
        )
    }

    fn make_key(&self, request: &Create) -> Result<SignerKey> {
        let curve = request.curve;
        match &request.origin {
            SignerOrigin::Random => Ok(SignerKey {
                curve,
                secret: macos::random_secret()?,
            }),
            SignerOrigin::Derived { wallet, path } => {
                let reason = format!(
                    "copy a key from wallet \"{wallet}\" into local signer \"{}\"\nCurve: {curve}\nPath: {path}",
                    request.name
                );
                let context = AuthContext::new(&reason, false);
                let stored = self.read(wallet, &context)?;
                drop(context);
                model::derive_signer(&stored, curve, path)
            }
        }
    }

    fn instance(&self) -> Result<[u8; 16]> {
        Ok(*macos::random_secret()?)
    }

    fn add(&self, name: &str, record: &Record) -> Result<()> {
        self.insert_signer(name, record)
    }

    fn cache(&self, entry: &SignerSummary) -> Result<()> {
        SignerCatalog::for_group(&self.group)?.upsert(entry.clone())
    }
}

impl Create {
    pub fn validate(&self) -> Result<()> {
        model::validate_name(&self.name)?;
        if let SignerOrigin::Derived { wallet, path } = &self.origin {
            model::validate_name(wallet)?;
            if !self.curve.valid_signer_path(path) {
                return Err(WalletError::Input);
            }
        }
        Ok(())
    }

    fn warning(&self) -> String {
        let source = match &self.origin {
            SignerOrigin::Random => "Random / 随机生成".to_owned(),
            SignerOrigin::Derived { wallet, path } => format!("Wallet {wallet} · {path}"),
        };
        let mut text = format!(
            "{} · {} · {source}\n\nAnyone with the private key can sign. This choice is permanent for this entry. The same seed, curve and equivalent path can produce the same key. Wallet bridge access is independent.\n持有私钥即可签名。本条目的选择无法更改。同种子、曲线及等价路径可产生同一密钥。Wallet bridge 的派生权限独立。",
            self.name, self.curve
        );
        if self.curve == Curve::Secp256k1 {
            text.push_str("\n\nA non-hardened child private key with its parent extended public key can compromise the entire subtree.\n非硬化子私钥与对应父扩展公钥组合可能危及整棵子树。");
        }
        text
    }

    pub fn execute(&self, vault: &impl CreationVault) -> Result<Created> {
        self.validate()?;
        if self.policy == Policy::Exportable {
            vault.confirm_risk(&self.warning())?;
        }
        let identity = Identity {
            instance: vault.instance()?,
            policy: self.policy,
            source: (&self.origin).into(),
        };
        let key = vault.make_key(self)?;
        if key.curve != self.curve {
            return Err(WalletError::Corrupt);
        }
        let mut summary = SignerSummary::from_key(&self.name, &key, Some(self.origin.clone()))?;
        let record = Record { identity, key };
        vault.add(&self.name, &record)?;
        drop(record);
        summary.state = State::Verified(identity);
        // A successful add is final. A display-cache failure must never retry creation.
        let cached = vault.cache(&summary).is_ok();
        Ok(Created { summary, cached })
    }
}
