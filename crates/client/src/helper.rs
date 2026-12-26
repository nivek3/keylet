//! Lifecycle and bounded, cancellable I/O for Keylet helper processes.

use super::{BridgeResult, ClientError, ClientError::InvalidHelperResponse, error::reported_error};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use wallet_crypto::error::WalletError;
use zeroize::Zeroizing;

pub(super) const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_STDERR_BYTES: usize = 1_024;

pub(super) fn check_cancelled(cancelled: &impl Fn() -> bool) -> BridgeResult<()> {
    if cancelled() {
        return Err(WalletError::Cancelled.into());
    }
    Ok(())
}

pub(super) fn discover(
    executable: impl FnOnce() -> BridgeResult<PathBuf>,
    cancelled: &impl Fn() -> bool,
) -> BridgeResult<PathBuf> {
    check_cancelled(cancelled)?;
    let path = executable();
    check_cancelled(cancelled)?;
    path
}

/// A helper command with a minimal environment; secrets never come from the environment.
pub(super) fn command(helper: &Path) -> Command {
    let mut command = Command::new(helper);
    command
        .stdin(Stdio::piped())
        .env_clear()
        .env("PATH", "/usr/bin:/bin");
    for name in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

fn nonblocking(pipe: Option<&impl AsRawFd>) -> BridgeResult<()> {
    let fd = pipe.ok_or(WalletError::Transport)?.as_raw_fd();
    // SAFETY: `fd` belongs to a live pipe or socket owned by the caller.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: as above; only the status flags change.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(WalletError::Transport.into());
    }
    Ok(())
}

fn drain(reader: &mut impl Read, output: &mut Vec<u8>, limit: usize) -> BridgeResult<bool> {
    let mut chunk = Zeroizing::new([0u8; 1024]);
    loop {
        match reader.read(&mut *chunk) {
            Ok(0) => return Ok(true),
            Ok(count) if output.len() + count <= limit => output.extend_from_slice(&chunk[..count]),
            Ok(_) => return Err(InvalidHelperResponse),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(_) => return Err(WalletError::Transport.into()),
        }
    }
}

/// Only the wallet protocol has a separate, private, fixed-length channel.
pub(super) enum Reply<'a> {
    SignerSession,
    PublicKey,
    Wallet {
        socket: &'a mut UnixStream,
        key: &'a mut Zeroizing<Vec<u8>>,
    },
}

pub(super) struct HelperProcess(Child);

impl Drop for HelperProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl HelperProcess {
    pub(super) fn spawn(
        command: &mut Command,
        cancelled: &impl Fn() -> bool,
    ) -> BridgeResult<Self> {
        check_cancelled(cancelled)?;
        let child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ClientError::HelperStartFailed)?;
        // Own the child before configuring its pipes, so even setup errors reap it.
        let process = Self(child);
        nonblocking(process.0.stdout.as_ref())?;
        nonblocking(process.0.stderr.as_ref())?;
        Ok(process)
    }

    pub(super) fn running(&mut self) -> BridgeResult<bool> {
        Ok(self
            .0
            .try_wait()
            .map_err(|_| WalletError::Transport)?
            .is_none())
    }

    pub(super) fn write_line(
        &mut self,
        frame: &serde_json::Value,
        cancelled: &impl Fn() -> bool,
    ) -> BridgeResult<()> {
        let stdin = self.0.stdin.as_mut().ok_or(WalletError::Transport)?;
        let line = format!("{frame}\n");
        check_cancelled(cancelled)?;
        stdin
            .write_all(line.as_bytes())
            .map_err(|_| WalletError::Transport.into())
    }

    pub(super) fn read_line(
        &mut self,
        mut reply: Reply<'_>,
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> BridgeResult<(Vec<u8>, Vec<u8>)> {
        let (limit, interval_ms) = match reply {
            Reply::Wallet { .. } => (2_048, 10),
            Reply::SignerSession | Reply::PublicKey => (4_096, 5),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let deadline = Instant::now() + timeout;
        loop {
            check_cancelled(&cancelled)?;
            let key_done = match &mut reply {
                Reply::Wallet { socket, key } => drain(*socket, key, 32)?,
                Reply::SignerSession | Reply::PublicKey => true,
            };
            let stdout = self.0.stdout.as_mut().ok_or(WalletError::Transport)?;
            let stderr = self.0.stderr.as_mut().ok_or(WalletError::Transport)?;
            let out_done = drain(stdout, &mut out, limit)?;
            let err_done = drain(stderr, &mut err, MAX_STDERR_BYTES)?;
            match &reply {
                Reply::Wallet { key, .. } if key.len() == 32 && out.last() == Some(&b'\n') => {
                    return Ok((out, err));
                }
                Reply::SignerSession if out.contains(&b'\n') => break,
                _ => {}
            }
            if let Some(status) = self.0.try_wait().map_err(|_| WalletError::Transport)?
                && key_done
                && out_done
                && err_done
            {
                if !status.success() {
                    return Err(reported_error(&err));
                }
                // Only the one-shot command requires both a successful exit and EOF.
                if matches!(reply, Reply::PublicKey) {
                    break;
                }
                return Err(InvalidHelperResponse);
            }
            if Instant::now() >= deadline {
                return Err(ClientError::AuthenticationTimeout);
            }
            thread::sleep(Duration::from_millis(interval_ms));
        }
        // Both signer commands require exactly one newline-terminated frame.
        if out.pop() != Some(b'\n') || out.contains(&b'\n') {
            return Err(InvalidHelperResponse);
        }
        Ok((out, err))
    }
}
