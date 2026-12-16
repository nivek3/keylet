use super::{Action, Error, Result, encoding::Encoded};
use crate::{
    macos::CheckedSigner,
    model::{
        Curve, SignerSummary,
        record::{Identity, Policy},
    },
};
use core_foundation::data::CFData;
use std::time::Duration;
use wallet_crypto::encode_hex;

#[derive(PartialEq)]
pub(super) struct Target {
    pub name: String,
    pub identity: Identity,
    pub reference: CFData,
    pub curve: Curve,
    pub public: Vec<u8>,
}

impl Target {
    pub fn verify(
        name: &str,
        checked: CheckedSigner,
        cached: Option<&SignerSummary>,
    ) -> Result<Self> {
        if checked.record.identity.policy != Policy::Exportable {
            return Err(Error::Denied);
        }
        let summary = checked.record.summary(name, None)?;
        if cached.is_some_and(|s| s.conflicts_with(&summary)) {
            return Err(Error::Denied);
        }
        Ok(Self {
            name: name.into(),
            identity: checked.record.identity,
            reference: checked.reference,
            curve: checked.record.key.curve,
            public: checked.record.key.public_bytes()?,
        })
    }

    pub fn reason(&self, action: Action) -> String {
        use sha3::{Digest, Sha3_256};
        let fingerprint = encode_hex(&Sha3_256::digest(&self.public)[..8]);
        format!(
            "{} · {} · {} · SHA3-256 {fingerprint}",
            action.label(),
            self.name,
            self.curve
        )
    }
}

pub(super) enum Phase<C> {
    Confirm,
    Authenticating(Action, C),
    Approved(Action, C),
    Ready(Action, C),
    Consumed,
}

pub(super) struct Flow<C> {
    pub id: u64,
    pub target: Target,
    pub deadline: Duration,
    pub phase: Phase<C>,
}

impl<C> Flow<C> {
    pub fn new(id: u64, target: Target, now: Duration) -> Self {
        Self {
            id,
            target,
            deadline: now + Duration::from_secs(60),
            phase: Phase::Confirm,
        }
    }

    fn check(&mut self, now: Duration) -> Result<()> {
        if now >= self.deadline {
            self.phase = Phase::Consumed;
            return Err(Error::Timeout);
        }
        Ok(())
    }

    pub fn start(&mut self, action: Action, now: Duration, context: C) -> Result<()> {
        self.check(now)?;
        if !matches!(self.phase, Phase::Confirm) {
            return Err(Error::Denied);
        }
        self.phase = Phase::Authenticating(action, context);
        self.deadline = now + Duration::from_secs(60);
        Ok(())
    }

    pub fn reply(
        &mut self,
        id: u64,
        action: Action,
        outcome: Result<()>,
        now: Duration,
    ) -> Result<()> {
        if self.id != id || !matches!(self.phase,Phase::Authenticating(a,_) if a==action) {
            return Ok(());
        }
        self.check(now)?;
        let Phase::Authenticating(_, context) = std::mem::replace(&mut self.phase, Phase::Consumed)
        else {
            return Err(Error::Denied);
        };
        outcome?;
        self.phase = Phase::Approved(action, context);
        self.deadline = now + Duration::from_secs(10);
        Ok(())
    }

    // Run in a later UI pass, after an independent native focus and input check.
    pub fn arm(&mut self, now: Duration, safe: bool) -> Result<()> {
        self.check(now)?;
        let Phase::Approved(action, context) = std::mem::replace(&mut self.phase, Phase::Consumed)
        else {
            return Err(Error::Denied);
        };
        if !safe {
            return Err(Error::Interrupted);
        }
        self.phase = Phase::Ready(action, context);
        Ok(())
    }

    pub fn take(
        &mut self,
        action: Action,
        now: Duration,
        safe: bool,
        read: impl FnOnce(&Target, &C) -> Result<CheckedSigner>,
    ) -> Result<Encoded> {
        self.check(now)?;
        let Phase::Ready(expected, context) = std::mem::replace(&mut self.phase, Phase::Consumed)
        else {
            return Err(Error::Denied);
        };
        if !safe || action != expected {
            return Err(Error::Interrupted);
        }
        let checked = read(&self.target, &context);
        drop(context);
        let checked = checked?;
        if checked.reference != self.target.reference
            || checked.record.identity != self.target.identity
            || checked.record.identity.policy != Policy::Exportable
            || checked.record.key.curve != self.target.curve
        {
            return Err(Error::Denied);
        }
        Encoded::new(&checked.record.key, &self.target.public)
    }
}
