//! Signing with the app's local signers. Signer keys never leave the app.
//!
//! Each `(app, signer, authTTL)` keeps one `keylet signer session` process, so
//! the app's signer authentication window applies across calls in this
//! process. Every response is verified against the reported public key.

use super::{
    BridgeResult, ClientError,
    ClientError::{InvalidHelperResponse, InvalidSignerRequest},
    drain, helper_command, nonblocking, protocol, reported_error,
};
use k256::ecdsa::{
    RecoveryId, Signature as EcdsaSignature, VerifyingKey, signature::hazmat::PrehashVerifier,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::Entry},
    io::Write,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio},
    sync::{Condvar, Mutex, MutexGuard, OnceLock},
    thread,
    time::{Duration, Instant},
};
use wallet_crypto::error::WalletError;
use wallet_crypto::{
    Curve, MAX_SIGNER_PAYLOAD_BYTES, SECP256K1_DIGEST_BYTES, decode_hex, encode_hex,
    valid_wallet_name,
};

const TIMEOUT: Duration = Duration::from_secs(120);
// Bound buffered helper output before trusting any of it.
const MAX_STDOUT_BYTES: usize = 4_096;
const MAX_STDERR_BYTES: usize = 1_024;
// Check for output, exit, or cancellation between nonblocking reads.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Most signer sessions kept per process. The least recently used one closes first.
const MAX_SESSIONS: usize = 8;

/// A signature returned by a local signer and verified by this client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// The signer that produced the signature.
    pub name: String,
    /// The signer's curve.
    pub curve: Curve,
    /// Ed25519: 32-byte key. secp256k1: 33-byte compressed key. `0x` hex.
    pub public_key: String,
    /// Ed25519: 64-byte signature. secp256k1: 64-byte `r || s`, low-S. `0x` hex.
    pub signature: String,
    /// secp256k1 only: 0 or 1.
    pub recovery_id: Option<u8>,
    /// Ed25519 only: the Base58 public key (Solana address).
    pub address: Option<String>,
}

/// A local signer's public key, verified for its curve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignerPublicKey {
    /// The signer's name.
    pub name: String,
    /// The signer's curve.
    pub curve: Curve,
    /// Ed25519: 32-byte key. secp256k1: 33-byte compressed key. `0x` hex.
    pub public_key: String,
    /// Ed25519 only: the Base58 public key (Solana address).
    pub address: Option<String>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct SessionKey {
    helper: PathBuf,
    name: String,
    ttl: Option<u64>,
}

struct Session {
    process: HelperProcess,
    last_used: Instant,
}

impl Session {
    fn remaining(&self, key: &SessionKey, now: Instant) -> Option<Duration> {
        Some(Duration::from_secs(key.ttl?).saturating_sub(now.duration_since(self.last_used)))
    }
}

type Slots = HashMap<SessionKey, Option<Session>>;

// A present key with no session reserves a slot while a caller uses or closes its helper.
#[derive(Default)]
struct SessionPool {
    slots: Mutex<Slots>,
    timer_started: OnceLock<bool>,
    available: Condvar,
}

static SESSIONS: OnceLock<SessionPool> = OnceLock::new();

struct SessionLease<'a> {
    pool: &'a SessionPool,
    key: &'a SessionKey,
    session: Option<Session>,
}

impl Drop for SessionLease<'_> {
    fn drop(&mut self) {
        let mut slots = self
            .pool
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(session) = self.session.take() {
            slots.insert(self.key.clone(), Some(session));
        } else {
            slots.remove(self.key);
        }
        self.pool.available.notify_all();
    }
}

/// Prefer a dead or expired idle helper. Otherwise make room with the oldest idle helper.
fn idle_session_to_close(slots: &mut Slots, key: &SessionKey) -> Option<SessionKey> {
    let now = Instant::now();
    let needs_room = slots.len() >= MAX_SESSIONS && !slots.contains_key(key);
    let mut oldest = None;
    for (other, slot) in slots {
        let Some(session) = slot else { continue };
        // Check the requested key too, even if the timer has not run yet.
        if !matches!(session.process.child.try_wait(), Ok(None))
            || session.remaining(other, now) == Some(Duration::ZERO)
        {
            return Some(other.clone());
        }
        if needs_room && oldest.is_none_or(|(_, last)| session.last_used < last) {
            oldest = Some((other, session.last_used));
        }
    }
    oldest.map(|(other, _)| other.clone())
}

impl SessionPool {
    // A single timer serves all explicitly capped sessions. If it cannot
    // start, close the helper after signing instead of caching it indefinitely.
    fn can_retain(&'static self, ttl: Option<u64>) -> bool {
        match ttl {
            None => true,
            Some(0) => false,
            Some(_) => *self.timer_started.get_or_init(|| {
                thread::Builder::new()
                    .name("keylet-signer-expiry".into())
                    .spawn(move || self.expire_idle())
                    .is_ok()
            }),
        }
    }

    fn expire_idle(&self) {
        loop {
            let slots = self
                .slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = Instant::now();
            let next = slots
                .iter()
                .filter_map(|(key, slot)| Some((slot.as_ref()?.remaining(key, now)?, key)))
                .min_by_key(|(remaining, _)| *remaining);
            match next {
                Some((Duration::ZERO, key)) => {
                    let key = key.clone();
                    self.close(slots, &key);
                }
                Some((wait, _)) => {
                    // Large SDK TTLs can exceed the platform's timed wait range.
                    drop(
                        self.available
                            .wait_timeout(slots, wait.min(Duration::from_hours(24))),
                    );
                }
                None => drop(self.available.wait(slots)),
            }
        }
    }

    fn close(&self, mut slots: MutexGuard<'_, Slots>, key: &SessionKey) {
        let session = slots.get_mut(key).and_then(Option::take);
        drop(slots);
        // Keep the slot reserved until the child has been reaped outside the lock.
        let closing = SessionLease {
            pool: self,
            key,
            session: None,
        };
        drop(session);
        drop(closing);
    }

    fn checkout<'a>(
        &'a self,
        key: &'a SessionKey,
        cancelled: &impl Fn() -> bool,
    ) -> BridgeResult<SessionLease<'a>> {
        loop {
            if cancelled() {
                return Err(ClientError::Wallet(WalletError::Cancelled));
            }
            let mut slots = self.slots.lock().map_err(|_| WalletError::Keychain)?;
            if let Some(retire) = idle_session_to_close(&mut slots, key) {
                self.close(slots, &retire);
                continue;
            }
            let has_room = slots.len() < MAX_SESSIONS;
            let session = match slots.entry(key.clone()) {
                Entry::Occupied(mut entry) if entry.get().is_some() => entry.get_mut().take(),
                Entry::Vacant(entry) if has_room => {
                    entry.insert(None);
                    None
                }
                _ => {
                    // Cancellation is a polled callback and cannot signal this condition variable.
                    drop(
                        self.available
                            .wait_timeout(slots, Duration::from_millis(50))
                            .map_err(|_| WalletError::Keychain)?,
                    );
                    continue;
                }
            };
            return Ok(SessionLease {
                pool: self,
                key,
                session,
            });
        }
    }
}

/// Signs `payload` with a local signer in the registered app.
///
/// Input: `{"name": string, "payload": "0x…" hex (1–1232 bytes), "authTTL"?: seconds}`.
///
/// # Errors
///
/// Returns [`InvalidSignerRequest`] for invalid input, or a client error for discovery,
/// transport, app, or verification failures.
pub fn sign(input: &Value, cancelled: impl Fn() -> bool) -> BridgeResult<Signature> {
    sign_with(input, super::discovery::app_executable, cancelled)
}

/// Signs through a public test fixture in development builds.
///
/// # Errors
///
/// Returns the same errors as [`sign`].
#[cfg(debug_assertions)]
pub fn sign_for_test(
    input: &Value,
    executable: PathBuf,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<Signature> {
    sign_with(input, || Ok(executable), cancelled)
}

/// Reads a local signer's public key. The app asks for authentication.
///
/// Input: `{"name": string}`.
///
/// # Errors
///
/// Returns [`InvalidSignerRequest`] for invalid input, or a client error for discovery,
/// transport, or app failures.
pub fn public_key(input: &Value, cancelled: impl Fn() -> bool) -> BridgeResult<SignerPublicKey> {
    public_key_with(input, super::discovery::app_executable, cancelled)
}

/// Reads a public key through a public test fixture in development builds.
///
/// # Errors
///
/// Returns the same errors as [`public_key`].
#[cfg(debug_assertions)]
pub fn public_key_for_test(
    input: &Value,
    executable: PathBuf,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<SignerPublicKey> {
    public_key_with(input, || Ok(executable), cancelled)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicKeyInput {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignInput {
    name: String,
    payload: String,
    #[serde(default, rename = "authTTL", deserialize_with = "protocol::present")]
    auth_ttl: Option<f64>,
}

fn check_name(name: &str) -> BridgeResult<()> {
    if !valid_wallet_name(name) {
        return Err(InvalidSignerRequest);
    }
    Ok(())
}

fn validate_sign(input: &Value) -> BridgeResult<(String, Vec<u8>, Option<u64>)> {
    let SignInput {
        name,
        payload,
        auth_ttl,
    } = protocol::request(input, InvalidSignerRequest)?;
    check_name(&name)?;
    let payload = decode_hex(&payload)
        .filter(|payload| (1..=MAX_SIGNER_PAYLOAD_BYTES).contains(&payload.len()))
        .ok_or(InvalidSignerRequest)?;
    let ttl = auth_ttl
        .map(|value| protocol::auth_seconds(value).ok_or(InvalidSignerRequest))
        .transpose()?;
    Ok((name, payload, ttl))
}

fn sign_with(
    input: &Value,
    discover: impl FnOnce() -> BridgeResult<PathBuf>,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<Signature> {
    let (name, payload, ttl) = validate_sign(input)?;
    let key = SessionKey {
        helper: discover()?,
        name,
        ttl,
    };
    let pool = SESSIONS.get_or_init(SessionPool::default);
    let mut lease = pool.checkout(&key, &cancelled)?;
    let mut process = if let Some(session) = lease.session.take() {
        session.process
    } else {
        let mut args = vec!["signer".to_owned(), "session".to_owned(), key.name.clone()];
        if let Some(ttl) = key.ttl {
            args.extend(["--ttl".to_owned(), ttl.to_string()]);
        }
        HelperProcess::start(&key.helper, &args, Stdio::piped())?
    };
    let frame = json!({ "payload": encode_hex(&payload) });
    process.write_line(&frame.to_string())?;
    let (line, err) = process.read_line(TIMEOUT, &cancelled)?;
    let signature = parse_signature(&key.name, &payload, &line, &err)?;
    if pool.can_retain(ttl) {
        lease.session = Some(Session {
            process,
            last_used: Instant::now(),
        });
    }
    Ok(signature)
}

fn public_key_with(
    input: &Value,
    discover: impl FnOnce() -> BridgeResult<PathBuf>,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<SignerPublicKey> {
    let PublicKeyInput { name } = protocol::request(input, InvalidSignerRequest)?;
    check_name(&name)?;
    let helper = discover()?;
    let args = ["signer".to_owned(), "public-key".to_owned(), name.clone()];
    let mut process = HelperProcess::start(&helper, &args, Stdio::null())?;
    let (line, err) = process.read_line(TIMEOUT, &cancelled)?;
    let response: SignerReply = protocol::reply(&line, &err)?;
    if response.signature.is_some() || response.recovery_id.is_some() {
        return Err(InvalidHelperResponse);
    }
    let (public_key, address) = response.check_public_key(&name)?;
    Ok(SignerPublicKey {
        name,
        curve: response.curve,
        public_key: encode_hex(&public_key),
        address,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignerReply {
    name: String,
    #[serde(deserialize_with = "protocol::curve")]
    curve: Curve,
    public_key: String,
    #[serde(default, deserialize_with = "protocol::present")]
    address: Option<String>,
    #[serde(default, deserialize_with = "protocol::present")]
    signature: Option<String>,
    #[serde(default, deserialize_with = "protocol::present")]
    recovery_id: Option<u8>,
}

impl SignerReply {
    fn check_public_key(&self, name: &str) -> BridgeResult<(Vec<u8>, Option<String>)> {
        if self.name != name {
            return Err(InvalidHelperResponse);
        }
        let public_key = decode_hex(&self.public_key).ok_or(InvalidHelperResponse)?;
        let address = match self.curve {
            Curve::Ed25519 => {
                let key: [u8; 32] = public_key
                    .as_slice()
                    .try_into()
                    .map_err(|_| InvalidHelperResponse)?;
                solana_ed25519::ed_sigs::VerificationKey::try_from(key)
                    .map_err(|_| InvalidHelperResponse)?;
                let address = bs58::encode(key).into_string();
                if self.address.as_deref() != Some(address.as_str()) {
                    return Err(InvalidHelperResponse);
                }
                Some(address)
            }
            Curve::Secp256k1 => {
                if public_key.len() != 33 || self.address.is_some() {
                    return Err(InvalidHelperResponse);
                }
                VerifyingKey::from_sec1_bytes(&public_key).map_err(|_| InvalidHelperResponse)?;
                None
            }
        };
        Ok((public_key, address))
    }
}

fn parse_signature(name: &str, payload: &[u8], line: &[u8], err: &[u8]) -> BridgeResult<Signature> {
    let response: SignerReply = protocol::reply(line, err)?;
    let (public_key, address) = response.check_public_key(name)?;
    let curve = response.curve;
    let signature: [u8; 64] = response
        .signature
        .as_deref()
        .and_then(decode_hex)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(InvalidHelperResponse)?;
    let recovery_id = match curve {
        Curve::Ed25519 => {
            if response.recovery_id.is_some() {
                return Err(InvalidHelperResponse);
            }
            let key: [u8; 32] = public_key
                .as_slice()
                .try_into()
                .map_err(|_| InvalidHelperResponse)?;
            solana_ed25519::ed_sigs::VerificationKey::try_from(key)
                .and_then(|key| {
                    key.verify(
                        &solana_ed25519::ed_sigs::Signature::from(signature),
                        payload,
                    )
                })
                .map_err(|_| InvalidHelperResponse)?;
            None
        }
        Curve::Secp256k1 => {
            let recovery = response
                .recovery_id
                .filter(|id| *id <= 1)
                .ok_or(InvalidHelperResponse)?;
            let key =
                VerifyingKey::from_sec1_bytes(&public_key).map_err(|_| InvalidHelperResponse)?;
            let ecdsa =
                EcdsaSignature::from_slice(&signature).map_err(|_| InvalidHelperResponse)?;
            // Bitcoin and Ethereum both require low-S signatures: normalizing must be a no-op.
            if payload.len() != SECP256K1_DIGEST_BYTES || ecdsa.normalize_s() != ecdsa {
                return Err(InvalidHelperResponse);
            }
            key.verify_prehash(payload, &ecdsa)
                .map_err(|_| InvalidHelperResponse)?;
            let recovered = VerifyingKey::recover_from_prehash(
                payload,
                &ecdsa,
                RecoveryId::from_byte(recovery).ok_or(InvalidHelperResponse)?,
            )
            .map_err(|_| InvalidHelperResponse)?;
            if recovered != key {
                return Err(InvalidHelperResponse);
            }
            Some(recovery)
        }
    };
    Ok(Signature {
        name: name.to_owned(),
        curve,
        public_key: encode_hex(&public_key),
        signature: encode_hex(&signature),
        recovery_id,
        address,
    })
}

/// A helper process that answers one JSON line per request on stdout.
struct HelperProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl HelperProcess {
    fn start(helper: &Path, args: &[String], stdin: Stdio) -> BridgeResult<Self> {
        let mut command = helper_command(helper);
        command
            .args(args)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|_| ClientError::HelperStartFailed)?;
        let streams = (|| {
            let stdout = child.stdout.take().ok_or(WalletError::Transport)?;
            let stderr = child.stderr.take().ok_or(WalletError::Transport)?;
            for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
                nonblocking(fd)?;
            }
            Ok((child.stdin.take(), stdout, stderr))
        })();
        match streams {
            Ok((stdin, stdout, stderr)) => Ok(Self {
                child,
                stdin,
                stdout,
                stderr,
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn write_line(&mut self, line: &str) -> BridgeResult<()> {
        let stdin = self.stdin.as_mut().ok_or(WalletError::Transport)?;
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|_| WalletError::Transport.into())
    }

    /// Reads exactly one newline-terminated response and any stderr seen so far.
    fn read_line(
        &mut self,
        timeout: Duration,
        cancelled: &impl Fn() -> bool,
    ) -> BridgeResult<(Vec<u8>, Vec<u8>)> {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled() {
                return Err(ClientError::Wallet(WalletError::Cancelled));
            }
            let out_done = drain(&mut self.stdout, &mut out, MAX_STDOUT_BYTES)?;
            let err_done = drain(&mut self.stderr, &mut err, MAX_STDERR_BYTES)?;
            if let Some(end) = out.iter().position(|byte| *byte == b'\n') {
                // One request yields one line; anything after it is a protocol error.
                if end + 1 != out.len() {
                    return Err(InvalidHelperResponse);
                }
                out.truncate(end);
                return Ok((out, err));
            }
            if let Some(status) = self.child.try_wait().map_err(|_| WalletError::Transport)?
                && out_done
                && err_done
            {
                return Err(if status.success() {
                    InvalidHelperResponse
                } else {
                    reported_error(&err)
                });
            }
            if Instant::now() >= deadline {
                return Err(ClientError::AuthenticationTimeout);
            }
            thread::sleep(POLL_INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::ecdsa::SigningKey as EcdsaKey;
    use solana_ed25519::ed_sigs::SigningKey as EdKey;
    use std::{fs, os::unix::fs::PermissionsExt};

    const DIGEST: [u8; 32] = [7; 32];

    fn ed_response(name: &str, payload: &[u8]) -> Value {
        let key = EdKey::from_bytes(&[17; 32]);
        let public: [u8; 32] = key.verification_key().into();
        json!({
            "name": name,
            "curve": "ed25519",
            "publicKey": encode_hex(&public),
            "address": bs58::encode(public).into_string(),
            "signature": encode_hex(&key.sign(payload).to_bytes()),
        })
    }

    fn secp_response(name: &str, digest: &[u8]) -> Value {
        let key = EcdsaKey::from_slice(&[17; 32]).unwrap();
        // k256 signs low-S already; normalizing here keeps the fixture valid regardless.
        let (signature, recovery) = key.sign_prehash_recoverable(digest);
        let signature = signature.normalize_s();
        json!({
            "name": name,
            "curve": "secp256k1",
            "publicKey": encode_hex(key.verifying_key().to_sec1_point(true).as_bytes()),
            "signature": encode_hex(&signature.to_bytes()),
            "recoveryId": recovery.to_byte(),
        })
    }

    fn parse(name: &str, payload: &[u8], response: &Value) -> BridgeResult<Signature> {
        parse_signature(name, payload, response.to_string().as_bytes(), b"")
    }

    #[test]
    fn sign_requests_are_validated_before_discovery() {
        let valid = json!({"name": "agent", "payload": "0x00ff"});
        assert_eq!(
            validate_sign(&valid).unwrap(),
            ("agent".into(), vec![0, 255], None)
        );
        let mut with_ttl = valid;
        with_ttl["authTTL"] = json!(300);
        assert_eq!(validate_sign(&with_ttl).unwrap().2, Some(300));
        let largest = format!("0x{}", "ab".repeat(MAX_SIGNER_PAYLOAD_BYTES));
        assert!(validate_sign(&json!({"name": "agent", "payload": largest})).is_ok());
        for input in [
            json!(null),
            json!({"name": "agent"}),
            json!({"payload": "0x00"}),
            json!({"name": "bad\n", "payload": "0x00"}),
            json!({"name": "agent", "payload": "0x"}),
            json!({"name": "agent", "payload": "00"}),
            json!({"name": "agent", "payload": "0x0"}),
            json!({"name": "agent", "payload": "0xzz"}),
            json!({"name": "agent", "payload": [0]}),
            json!({"name": "agent", "payload": format!("0x{}", "ab".repeat(MAX_SIGNER_PAYLOAD_BYTES + 1))}),
            json!({"name": "agent", "payload": "0x00", "authTTL": -1}),
            json!({"name": "agent", "payload": "0x00", "authTTL": 0.5}),
            json!({"name": "agent", "payload": "0x00", "authTTL": "1"}),
            json!({"name": "agent", "payload": "0x00", "authTTL": null}),
            json!(["agent", "0x00"]),
            json!({"name": "agent", "payload": "0x00", "helperPath": "/tmp/x"}),
        ] {
            assert_eq!(
                validate_sign(&input).err(),
                Some(InvalidSignerRequest),
                "{input}"
            );
        }
        let discovered = std::cell::Cell::new(false);
        let result = sign_with(
            &json!({"name": "agent", "payload": "0x"}),
            || {
                discovered.set(true);
                Err(ClientError::HelperFailed)
            },
            || false,
        );
        assert_eq!(result.err(), Some(InvalidSignerRequest));
        assert!(!discovered.get());
    }

    #[test]
    fn valid_signatures_for_both_curves_are_accepted() {
        let ed = parse("sol", b"message", &ed_response("sol", b"message")).unwrap();
        assert_eq!(ed.curve, Curve::Ed25519);
        assert!(ed.address.is_some() && ed.recovery_id.is_none());
        let secp = parse("evm", &DIGEST, &secp_response("evm", &DIGEST)).unwrap();
        assert_eq!(secp.curve, Curve::Secp256k1);
        assert!(secp.address.is_none() && secp.recovery_id.is_some());
        assert_eq!(secp.public_key.len(), 2 + 66);
    }

    #[test]
    fn tampered_or_mismatched_responses_fail_closed() {
        let ed = ed_response("sol", b"message");
        let secp = secp_response("evm", &DIGEST);
        let mut cases: Vec<(&str, Vec<u8>, Value)> = vec![
            ("sol", b"other".to_vec(), ed.clone()),
            ("other", b"message".to_vec(), ed.clone()),
            ("evm", [8; 32].to_vec(), secp.clone()),
            ("evm", [7; 31].to_vec(), secp.clone()),
        ];
        let edited = |base: &Value, key: &str, value: Value| {
            let mut response = base.clone();
            if value.is_null() {
                response.as_object_mut().unwrap().remove(key);
            } else {
                response[key] = value;
            }
            response
        };
        for (key, value) in [
            ("address", json!("wrong")),
            ("address", Value::Null),
            ("recoveryId", json!(0)),
            ("curve", json!("secp256k1")),
            ("curve", json!({"ed25519":null})),
            ("signature", json!(encode_hex(&[0; 64]))),
            ("extra", json!(true)),
        ] {
            cases.push(("sol", b"message".to_vec(), edited(&ed, key, value)));
        }
        let mut ed_with_null_recovery_id = ed.clone();
        ed_with_null_recovery_id["recoveryId"] = Value::Null;
        cases.push(("sol", b"message".to_vec(), ed_with_null_recovery_id));
        let mut secp_with_null_address = secp.clone();
        secp_with_null_address["address"] = Value::Null;
        cases.push(("evm", DIGEST.to_vec(), secp_with_null_address));
        // Replace s with n - s: still a valid signature, but high-S.
        let low_s = decode_hex(secp["signature"].as_str().unwrap()).unwrap();
        let (r, s) = EcdsaSignature::from_slice(&low_s).unwrap().split_scalars();
        let high_s = EcdsaSignature::from_scalars(r, -*s).unwrap();
        let flipped = 1 - secp["recoveryId"].as_u64().unwrap();
        for (key, value) in [
            ("recoveryId", json!(2)),
            ("recoveryId", Value::Null),
            ("recoveryId", json!(flipped)),
            ("address", json!("0x00")),
            ("publicKey", json!(encode_hex(&[2; 33]))),
            ("signature", json!(encode_hex(&high_s.to_bytes()))),
        ] {
            cases.push(("evm", DIGEST.to_vec(), edited(&secp, key, value)));
        }
        for (name, payload, response) in cases {
            assert_eq!(
                parse(name, &payload, &response).err(),
                Some(InvalidHelperResponse),
                "{response}"
            );
        }
        assert_eq!(
            parse_signature("sol", b"message", ed.to_string().as_bytes(), b"warning").err(),
            Some(InvalidHelperResponse)
        );
    }

    fn fixture(script: &str) -> (PathBuf, PathBuf) {
        let root = crate::tests::folder();
        let helper = root.join("helper.sh");
        fs::write(&helper, format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        (root, helper)
    }

    // Session tests share the process-wide cache, and eviction is global.
    static SESSION_TESTS: Mutex<()> = Mutex::new(());

    fn helper_sessions(helper: &Path) -> Vec<Option<u64>> {
        let sessions = SESSIONS.get().unwrap().slots.lock().unwrap();
        let mut ttls: Vec<_> = sessions
            .keys()
            .filter(|key| key.helper == helper)
            .map(|key| key.ttl)
            .collect();
        ttls.sort();
        ttls
    }

    #[test]
    fn busy_sessions_keep_their_slots_and_waiters_can_cancel() {
        let pool = SessionPool::default();
        let keys: Vec<_> = (0..=MAX_SESSIONS)
            .map(|index| SessionKey {
                helper: PathBuf::from("helper"),
                name: index.to_string(),
                ttl: None,
            })
            .collect();
        let mut leases: Vec<_> = keys[..MAX_SESSIONS]
            .iter()
            .map(|key| pool.checkout(key, &|| false).unwrap())
            .collect();

        // Both the same key and a ninth key must wait. Neither may evict a busy signer.
        for key in [&keys[0], &keys[MAX_SESSIONS]] {
            let polled = std::cell::Cell::new(false);
            assert_eq!(
                pool.checkout(key, &|| polled.replace(true)).err(),
                Some(ClientError::Wallet(WalletError::Cancelled))
            );
        }
        drop(leases.pop());
        let extra = pool.checkout(&keys[MAX_SESSIONS], &|| false).unwrap();
        assert_eq!(pool.slots.lock().unwrap().len(), MAX_SESSIONS);
        drop(extra);
    }

    #[test]
    fn another_signer_can_finish_while_a_session_waits_for_authentication() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        };

        let _serial = SESSION_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let response = ed_response("ready", &[1]);
        let (root, helper) = fixture(&format!(
            r#"while read -r line; do
    if [ "$3" = waiting ]; then
        touch "$0.waiting"
        read -r release || exit 1
    fi
    echo '{response}'
done"#
        ));
        let sign = |name, cancelled: &dyn Fn() -> bool| {
            sign_with(
                &json!({"name": name, "payload": "0x01"}),
                || Ok(helper.clone()),
                cancelled,
            )
        };
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(10);
        let cancelled = || stop.load(Ordering::Relaxed) || Instant::now() >= deadline;
        thread::scope(|scope| {
            let waiting = scope.spawn(|| sign("waiting", &cancelled));
            while !helper.with_extension("sh.waiting").exists() {
                assert!(
                    Instant::now() < deadline,
                    "waiting helper did not receive its request"
                );
                thread::sleep(Duration::from_millis(5));
            }
            let (tx, rx) = mpsc::channel();
            let signing = scope.spawn(move || tx.send(sign("ready", &|| false)).unwrap());
            let ready = rx.recv_timeout(Duration::from_secs(3));
            stop.store(true, Ordering::Relaxed);
            assert_eq!(
                waiting.join().unwrap().err(),
                Some(ClientError::Wallet(WalletError::Cancelled))
            );
            signing.join().unwrap();
            assert_eq!(
                ready.expect("independent signer was blocked").unwrap().name,
                "ready"
            );
        });
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retained_sessions_are_bounded_and_idle_ones_close_after_their_ttl() {
        let _serial = SESSION_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let response = secp_response("bounded", &DIGEST);
        let (root, helper) = fixture(&format!(
            "echo \"$*\" >> \"$0.starts\"\nwhile read line; do echo '{response}'; done\n"
        ));
        let sign = |ttl: u64| {
            let input = json!({"name": "bounded", "payload": encode_hex(&DIGEST), "authTTL": ttl});
            sign_for_test(&input, helper.clone(), || false).map(drop)
        };
        let starts = || {
            fs::read_to_string(helper.with_extension("sh.starts"))
                .unwrap()
                .lines()
                .count()
        };
        for ttl in 1000..=(1000 + MAX_SESSIONS as u64) {
            sign(ttl).unwrap();
        }
        // The least recently used session (1000) closed to make room.
        let expected: Vec<_> = (1001..=(1000 + MAX_SESSIONS as u64)).map(Some).collect();
        assert_eq!(helper_sessions(&helper), expected);
        assert_eq!(starts(), MAX_SESSIONS + 1);
        sign(1000 + MAX_SESSIONS as u64).unwrap();
        assert_eq!(starts(), MAX_SESSIONS + 1, "an active session is reused");
        sign(1000).unwrap();
        assert_eq!(starts(), MAX_SESSIONS + 2);
        assert!(!helper_sessions(&helper).contains(&Some(1001)));

        // A session idle longer than its authTTL can no longer skip a prompt.
        sign(1).unwrap();
        // No other request should be necessary to close an idle helper.
        let deadline = Instant::now() + Duration::from_secs(4);
        while helper_sessions(&helper).contains(&Some(1)) {
            assert!(Instant::now() < deadline, "idle helper was never reaped");
            thread::sleep(Duration::from_millis(20));
        }
        let before = starts();
        sign(1).unwrap();
        assert_eq!(starts(), before + 1);
        sign(0).unwrap();
        assert!(!helper_sessions(&helper).contains(&Some(0)));
        assert!(helper_sessions(&helper).contains(&Some(1000)));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sessions_are_reused_per_signer_and_ttl_and_restart_after_errors() {
        let _serial = SESSION_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let response = secp_response("reuse", &DIGEST);
        let (root, helper) = fixture(&format!(
            "echo \"$*\" >> \"$0.starts\"\nwhile read line; do\n  case \"$line\" in *0x0000*) echo CANCELLED >&2; exit 1;; esac\n  echo '{response}'\ndone\n"
        ));
        let request = |ttl: Option<u64>, payload: &[u8]| {
            let mut input = json!({"name": "reuse", "payload": encode_hex(payload)});
            if let Some(ttl) = ttl {
                input["authTTL"] = json!(ttl);
            }
            sign_for_test(&input, helper.clone(), || false)
        };
        let starts = || fs::read_to_string(helper.with_extension("sh.starts")).unwrap();
        for _ in 0..3 {
            assert_eq!(
                request(Some(60), &DIGEST).unwrap().recovery_id,
                response["recoveryId"].as_u64().map(|id| id as u8)
            );
        }
        assert_eq!(starts(), "signer session reuse --ttl 60\n");
        request(None, &DIGEST).unwrap();
        assert_eq!(starts().lines().last(), Some("signer session reuse"));
        assert_eq!(
            request(Some(60), &[0; 32]).err(),
            Some(ClientError::Wallet(WalletError::Cancelled))
        );
        request(Some(60), &DIGEST).unwrap();
        assert_eq!(starts().lines().count(), 3);
        // A valid signature for another payload is rejected.
        assert_eq!(
            request(Some(60), &[9; 32]).err(),
            Some(InvalidHelperResponse)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn public_key_reads_one_response_and_reports_app_errors() {
        let response = ed_response("sol", b"x");
        let mut public = response.as_object().unwrap().clone();
        public.remove("signature");
        let (root, helper) = fixture(&format!(
            "[ \"$*\" = 'signer public-key sol' ] || {{ echo INVALID_INPUT >&2; exit 1; }}\necho '{}'\n",
            Value::Object(public.clone())
        ));
        let key = public_key_for_test(&json!({"name": "sol"}), helper.clone(), || false).unwrap();
        assert_eq!(
            (key.curve, key.public_key.as_str()),
            (Curve::Ed25519, public["publicKey"].as_str().unwrap())
        );
        assert_eq!(
            public_key_for_test(&json!({"name": "other"}), helper, || false).err(),
            Some(ClientError::Wallet(WalletError::Input))
        );
        assert_eq!(
            public_key_for_test(&json!({"name": "sol", "x": 1}), PathBuf::new(), || false).err(),
            Some(InvalidSignerRequest)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stalled_signer_times_out_and_cancellation_stops_waiting() {
        let (root, helper) = fixture("/bin/sleep 2\n");
        let args = ["signer".to_owned()];
        let start = Instant::now();
        let mut process = HelperProcess::start(&helper, &args, Stdio::piped()).unwrap();
        assert_eq!(
            process
                .read_line(Duration::from_millis(40), &|| false)
                .err(),
            Some(ClientError::AuthenticationTimeout)
        );
        assert_eq!(
            process.read_line(Duration::from_secs(5), &|| true).err(),
            Some(ClientError::Wallet(WalletError::Cancelled))
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        fs::remove_dir_all(root).unwrap();
    }
}
