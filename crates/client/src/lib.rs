//! Shared client for the signed macOS app's private key request protocol.

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    time::Duration,
};
use wallet_crypto::error::WalletError;
use wallet_crypto::{Curve, encode_hex};
use zeroize::Zeroizing;

mod discovery;
mod error;
mod helper;
mod protocol;
pub mod signer;
mod validation;

use ClientError::InvalidHelperResponse;
pub use error::ClientError;
use helper::{HelperProcess, Reply};
use validation::WalletSelection;

type BridgeResult<T> = Result<T, ClientError>;

/// A validated key pair returned by the app.
pub struct KeyPair {
    private: Zeroizing<[u8; 32]>,
    public: String,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the private key.
        formatter
            .debug_struct("KeyPair")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl KeyPair {
    /// Returns the public and private keys as lowercase `0x` hex strings.
    pub fn into_hex(self) -> (String, String) {
        (self.public, encode_hex(&*self.private))
    }
}

// One private pipe session per client process; no key or failure cache.
static SESSION: Mutex<SessionSlot> = Mutex::new(SessionSlot::Idle(None));
static AVAILABLE: Condvar = Condvar::new();

enum SessionSlot {
    Idle(Option<AppSession>),
    Busy,
}

struct SessionLease {
    reusable: Option<AppSession>,
}

impl SessionLease {
    fn acquire(cancelled: &impl Fn() -> bool) -> BridgeResult<Self> {
        loop {
            // Never run caller code under the lock. A cancellation predicate
            // cannot signal the condition variable, so bound each wait.
            helper::check_cancelled(cancelled)?;
            let mut slot = SESSION.lock().map_err(|_| WalletError::Keychain)?;
            if let SessionSlot::Idle(reusable) = std::mem::replace(&mut *slot, SessionSlot::Busy) {
                return Ok(Self { reusable });
            }
            drop(
                AVAILABLE
                    .wait_timeout(slot, Duration::from_millis(10))
                    .map_err(|_| WalletError::Keychain)?,
            );
        }
    }

    fn take_or_start(
        &mut self,
        helper: &Path,
        ttl: u64,
        cancelled: &impl Fn() -> bool,
    ) -> BridgeResult<AppSession> {
        if let Some(mut app) = self.reusable.take()
            && app.path == helper
            && app.ttl == ttl
            && app.process.running()?
        {
            return Ok(app);
        }
        AppSession::start(helper, ttl, cancelled)
    }
}

impl Drop for SessionLease {
    fn drop(&mut self) {
        *SESSION
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            SessionSlot::Idle(self.reusable.take());
        AVAILABLE.notify_one();
    }
}

/// Validates the selection and requests its key pair from the registered app.
///
/// Cancellation is checked while waiting for the session and during authentication.
///
/// # Errors
///
/// Returns a client error for invalid input, discovery, transport, or app failures.
pub fn key_pair(input: &Value, cancelled: impl Fn() -> bool) -> BridgeResult<KeyPair> {
    request(input, discovery::app_executable, cancelled)
}

/// Sends a request to a public test fixture in development builds.
///
/// # Errors
///
/// Returns the same errors as [`key_pair`] for invalid input or helper failures.
#[cfg(debug_assertions)]
pub fn key_pair_for_test(
    input: &Value,
    executable: PathBuf,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<KeyPair> {
    request(input, || Ok(executable), cancelled)
}

fn request(
    input: &Value,
    discover: impl FnOnce() -> BridgeResult<PathBuf>,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<KeyPair> {
    let selection = validation::wallet(input)?;
    let helper = helper::discover(discover, &cancelled)?;
    unlock(&helper, &selection, cancelled)
}

fn unlock(
    helper: &Path,
    selection: &WalletSelection,
    cancelled: impl Fn() -> bool,
) -> BridgeResult<KeyPair> {
    let mut lease = SessionLease::acquire(&cancelled)?;
    // The last poll may predate the handoff. Check before taking or replacing
    // the previous caller's healthy session so cancellation returns it intact.
    helper::check_cancelled(&cancelled)?;
    // Once taken, only put the session back on success. On error or unwind
    // the local process is reaped before the lease wakes the next caller.
    let mut session = lease.take_or_start(helper, selection.authentication_ttl, &cancelled)?;
    let key = session.read_key(selection, helper::TIMEOUT, cancelled)?;
    lease.reusable = Some(session);
    Ok(key)
}

struct AppSession {
    path: PathBuf,
    ttl: u64,
    process: HelperProcess,
    secret: UnixStream,
}

impl AppSession {
    fn start(helper: &Path, ttl: u64, cancelled: &impl Fn() -> bool) -> BridgeResult<Self> {
        let (secret, child_secret) = UnixStream::pair().map_err(|_| WalletError::Transport)?;
        secret
            .set_nonblocking(true)
            .map_err(|_| WalletError::Transport)?;
        let fd = child_secret.as_raw_fd();
        let mut command = helper::command(helper);
        command.arg("--bridge").arg(ttl.to_string());
        // SAFETY: the closure runs in the forked child before exec and only calls the
        // async-signal-safe dup2 and fcntl on descriptors that exist in the child.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let process = HelperProcess::spawn(&mut command, cancelled)?;
        drop(child_secret);
        Ok(Self {
            path: helper.to_path_buf(),
            ttl,
            process,
            secret,
        })
    }

    fn read_key(
        &mut self,
        selection: &WalletSelection,
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> BridgeResult<KeyPair> {
        let request =
            json!({"name": selection.name, "curve": selection.curve, "path": selection.path});
        self.process.write_line(&request, &cancelled)?;
        let mut key = Zeroizing::new(Vec::with_capacity(32));
        let (out, err) = self.process.read_line(
            Reply::Wallet {
                socket: &mut self.secret,
                key: &mut key,
            },
            timeout,
            cancelled,
        )?;
        parse_response(selection, &key, &out, &err)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyPairReply {
    name: String,
    #[serde(deserialize_with = "protocol::curve")]
    curve: Curve,
    path: String,
    public_key: String,
}

fn parse_response(
    selection: &WalletSelection,
    key: &[u8],
    out: &[u8],
    err: &[u8],
) -> BridgeResult<KeyPair> {
    let response: KeyPairReply = protocol::reply(out, err)?;
    if response.name != selection.name
        || response.curve != selection.curve
        || response.path != selection.path
    {
        return Err(InvalidHelperResponse);
    }
    let private: Zeroizing<[u8; 32]> =
        Zeroizing::new(key.try_into().map_err(|_| InvalidHelperResponse)?);
    let public = match selection.curve {
        Curve::Secp256k1 => {
            let public =
                wallet_crypto::secp256k1_public_key(&private).ok_or(InvalidHelperResponse)?;
            encode_hex(&public)
        }
        Curve::Ed25519 => encode_hex(
            solana_ed25519::ed_sigs::SigningKey::from_bytes(&private)
                .verification_key()
                .as_ref(),
        ),
    };
    if response.public_key != public {
        return Err(InvalidHelperResponse);
    }
    Ok(KeyPair { private, public })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientError::InvalidWalletSelection, error::reported_error};
    use std::{
        cell::Cell,
        fs,
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicUsize, Ordering},
        time::Instant,
    };

    static COUNT: AtomicUsize = AtomicUsize::new(0);
    pub(super) fn folder() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "keylet-bridge-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub(super) fn fixture(script: &str) -> (PathBuf, PathBuf) {
        let root = folder();
        let helper = root.join("helper.sh");
        fs::write(&helper, format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        (root, helper)
    }

    // Stop at discovery so even valid requests never start a helper.
    #[track_caller]
    pub(super) fn assert_discovery<T>(
        expected: ClientError,
        run: impl FnOnce(&dyn Fn() -> BridgeResult<PathBuf>) -> BridgeResult<T>,
    ) {
        let called = Cell::new(false);
        let result = run(&|| {
            called.set(true);
            Err(ClientError::AppNotFound)
        });
        assert_eq!(called.get(), expected == ClientError::AppNotFound);
        assert_eq!(result.err(), Some(expected));
    }

    fn ed_selection() -> WalletSelection {
        WalletSelection {
            name: "test".into(),
            curve: Curve::Ed25519,
            path: "m/0'".into(),
            authentication_ttl: 300,
        }
    }

    #[test]
    fn curves_defaults_and_index_boundaries() {
        for index in [0, 1, 2, 2_147_483_647] {
            let selection =
                validation::wallet(&json!({"name":"test", "curve":"secp256k1", "index": index}))
                    .unwrap();
            assert_eq!(selection.curve, Curve::Secp256k1);
            assert_eq!(selection.path, format!("m/44'/60'/0'/0/{index}"));
        }
        assert_eq!(
            validation::wallet(&json!({"name":"test", "curve":"secp256k1"}))
                .unwrap()
                .path,
            "m/44'/60'/0'/0/0"
        );
        assert!(
            validation::wallet(&json!({"name":"test", "curve":"ed25519", "path":"m/2147483647'"}))
                .is_ok()
        );
        assert!(
            validation::wallet(
                &json!({"name":"test", "curve":"secp256k1", "path":"m/44'/60'/1'/1/5"})
            )
            .is_ok()
        );
    }

    #[test]
    fn wallet_selection_is_validated_before_discovery() {
        let input = json!({"name":"test", "curve":"secp256k1"});
        assert_discovery(WalletError::Cancelled.into(), |discover| {
            request(&input, discover, || true)
        });
        let check = |input: &Value, expected| {
            assert_discovery(expected, |discover| request(input, discover, || false));
        };
        check(&input, ClientError::AppNotFound);
        for input in [
            json!({"name":"test"}),
            json!({"name":"test", "curve":"p256"}),
            json!({"name":"test", "curve":{"secp256k1":null}}),
            json!({"name":"test", "curve":"ed25519"}),
            json!({"name":"test", "curve":"ed25519", "path":"m/0'/1"}),
            json!({"name":"test", "curve":"ed25519", "path":"m/0'", "index":0}),
            json!({"name":"test", "curve":"ed25519", "path":"m/2147483648'"}),
            json!({"name":"test", "curve":"ed25519", "path":"m/0'\n"}),
            json!({"name":"bad\n", "curve":"secp256k1"}),
            json!({"name":"test", "curve":"secp256k1", "helperPath":"relative"}),
            json!({"name":"test", "curve":"secp256k1", "helperPath":"/tmp/helper"}),
            json!({"name":"test", "curve":"secp256k1", "unknown":true}),
            json!({"name":"test", "curve":"secp256k1", "path":null}),
            json!({"name":"test", "curve":"secp256k1", "path":"m/44'/60'/0'/0/1", "index":0}),
            json!(["test", "secp256k1"]),
        ] {
            check(&input, InvalidWalletSelection);
        }
        for index in [
            json!(-1),
            json!(0.5),
            json!(2_147_483_648_u64),
            json!("1"),
            Value::Null,
        ] {
            check(
                &json!({"name":"test", "curve":"secp256k1", "index":index}),
                InvalidWalletSelection,
            );
        }
    }

    #[test]
    fn authentication_duration_follows_app_unless_caller_supplies_a_safe_integer() {
        let mut input = json!({"name":"test", "curve":"secp256k1"});
        assert_eq!(
            validation::wallet(&input).unwrap().authentication_ttl,
            u64::MAX
        );
        for seconds in [0, 300, 5400, 86400, 9_007_199_254_740_991u64] {
            input["authTTL"] = json!(seconds);
            assert_eq!(
                validation::wallet(&input).unwrap().authentication_ttl,
                seconds
            );
        }
        for invalid in [
            json!(-1),
            json!(0.5),
            json!(9_007_199_254_740_992u64),
            json!("1"),
            Value::Null,
        ] {
            input["authTTL"] = invalid;
            assert_discovery(InvalidWalletSelection, |discover| {
                request(&input, discover, || false)
            });
        }
    }

    #[test]
    fn wallet_reply_validates_utf8_in_unknown_fields() {
        let mut line =
            br#"{"name":"test","curve":"ed25519","path":"m/0'","publicKey":"0x00","extra":"x"}"#
                .to_vec();
        let decode = |bytes: &[u8]| protocol::reply::<KeyPairReply>(bytes, b"");
        assert!(decode(&line).is_ok());
        let last = line.len() - 3;
        line[last] = 0xff;
        assert_eq!(decode(&line).err(), Some(InvalidHelperResponse));
    }

    #[test]
    fn keypair_response_rejects_metadata_and_key_mismatches() {
        // RFC 8032 public test vector, never use for funds.
        let key = wallet_crypto::decode_hex(
            "0x9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        )
        .unwrap();
        let selection = ed_selection();
        let mut response = json!({"name":"test", "curve":"ed25519", "path":"m/0'", "publicKey":"0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"});
        let pair = parse_response(&selection, &key, response.to_string().as_bytes(), b"").unwrap();
        assert_eq!(pair.private.as_slice(), key);
        assert_eq!(pair.public, response["publicKey"].as_str().unwrap());
        let array = json!(["test", "ed25519", "m/0'", pair.public]);
        let duplicate = response.to_string().replacen('{', r#"{"name":"other","#, 1);
        for line in [array.to_string(), duplicate] {
            assert!(parse_response(&selection, &key, line.as_bytes(), b"").is_err());
        }
        assert!(
            parse_response(&selection, &key[..31], response.to_string().as_bytes(), b"").is_err()
        );
        response["curve"] = json!("secp256k1");
        assert!(parse_response(&selection, &key, response.to_string().as_bytes(), b"").is_err());
        response["curve"] = json!("ed25519");
        response["publicKey"] = json!(encode_hex(&[0; 32]));
        assert!(parse_response(&selection, &key, response.to_string().as_bytes(), b"").is_err());
        assert_eq!(
            reported_error(b"INTERNAL_ERROR\n"),
            ClientError::Wallet(WalletError::Internal)
        );
        assert_eq!(
            reported_error(b"NAME_LIST_CHANGED\n").to_string(),
            WalletError::CatalogChanged.to_string()
        );
        assert_eq!(
            reported_error(b"untrusted exception and pretend secret"),
            ClientError::HelperFailed
        );
    }

    #[test]
    fn wallet_waits_for_exactly_32_private_bytes_and_bounds_stdout() {
        let public =
            solana_ed25519::ed_sigs::SigningKey::from_bytes(&[b'0'; 32]).verification_key();
        let reply = json!({"name":"test", "curve":"ed25519", "path":"m/0'", "publicKey":encode_hex(public.as_ref())});
        for (extra, width, valid) in [
            (16, 2047, true),
            (15, 2047, false),
            (17, 2047, false),
            (16, 2048, false),
        ] {
            // Send the public line before the remaining private bytes.
            let (root, helper) = fixture(&format!(
                "read request\nprintf '%016d' 0 >&3\nprintf '%{width}s\\n' \"{}\"\n/bin/sleep 0.03\nprintf '%0{extra}d' 0 >&3\n",
                reply.to_string().replace('"', "\\\"")
            ));
            let selection = ed_selection();
            let result = AppSession::start(&helper, selection.authentication_ttl, &|| false)
                .unwrap()
                .read_key(&selection, Duration::from_secs(2), || false);
            assert_eq!(
                result.err(),
                (!valid).then_some(InvalidHelperResponse),
                "extra={extra} width={width}"
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn stalled_helper_and_inherited_pipes_do_not_outlive_timeout() {
        let (root, helper) = fixture("/bin/sleep 2\n");
        let selection = ed_selection();
        let start = Instant::now();
        let result = AppSession::start(&helper, selection.authentication_ttl, &|| false)
            .unwrap()
            .read_key(&selection, Duration::from_millis(40), || false);
        // Report the actual code if this ever fails (seen once on CI).
        assert_eq!(result.err(), Some(ClientError::AuthenticationTimeout));
        assert!(start.elapsed() < Duration::from_secs(1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wallet_rechecks_cancellation_before_launch() {
        let result = AppSession::start(Path::new("/dev/null/not-an-executable"), 300, &|| true);
        assert_eq!(result.err(), Some(WalletError::Cancelled.into()));
    }

    #[test]
    fn wallet_never_sends_a_cancelled_frame() {
        let (root, helper) = fixture(
            r#"read -r line
case "$line" in
    *cancelled*) echo INVALID_INPUT >&2 ;;
    *) echo NOT_FOUND >&2 ;;
esac
exit 1
"#,
        );
        let mut selection = ed_selection();
        let mut session =
            AppSession::start(&helper, selection.authentication_ttl, &|| false).unwrap();
        let timeout = Duration::from_secs(2);
        selection.name = "cancelled".into();
        assert_eq!(
            session.read_key(&selection, timeout, || true).err(),
            Some(WalletError::Cancelled.into())
        );
        // The fixture reports which request reached it first.
        let result = session.read_key(&ed_selection(), timeout, || false);
        fs::remove_dir_all(root).unwrap();
        assert_eq!(result.err(), Some(WalletError::Missing.into()));
    }

    #[test]
    fn failed_unlock_can_be_retried_explicitly() {
        let (root, helper) = fixture("read request\nprintf 'CANCELLED\\n' >&2\nexit 1\n");
        let selection = ed_selection();
        assert_eq!(
            unlock(&helper, &selection, || false).err(),
            Some(WalletError::Cancelled.into())
        );
        fs::write(
            &helper,
            "#!/bin/sh\nread request\nprintf 'NOT_FOUND\\n' >&2\nexit 1\n",
        )
        .unwrap();
        assert_eq!(
            unlock(&helper, &selection, || false).err(),
            Some(WalletError::Missing.into())
        );
        fs::remove_dir_all(root).unwrap();
    }
}
