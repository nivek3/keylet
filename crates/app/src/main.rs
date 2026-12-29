//! Keylet: the macOS wallet app and its `keylet` command-line helper.
mod catalog;
mod editor_events;
mod error;
mod export;
mod lab;
mod macos;
mod model;
mod signer;
#[cfg(test)]
mod test_ui;
mod theme;
mod ui;

use model::{Curve, KeyRequest, Result, WalletError};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::fd::{AsFd, AsRawFd, FromRawFd},
};

const BUILD_INFO: &str = concat!(
    "Keylet ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("VERGEN_GIT_SHA"),
    ")"
);

fn emit(value: &serde_json::Value) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, value).map_err(|_| WalletError::Transport)?;
    stdout
        .write_all(b"\n")
        .map_err(|_| WalletError::Transport)?;
    stdout.flush().map_err(|_| WalletError::Transport)
}

fn pipe_descriptor(fd: i32) -> bool {
    // SAFETY: `stat` is a zeroed plain C struct that fstat fills in; an invalid descriptor makes fstat fail, which is checked.
    unsafe {
        let mut stat = std::mem::zeroed::<libc::stat>();
        if libc::fstat(fd, &raw mut stat) != 0 {
            return false;
        }
        matches!(stat.st_mode & libc::S_IFMT, libc::S_IFIFO | libc::S_IFSOCK)
    }
}

/// Poll below the buffer: queued frames must not wait for new input. On an
/// empty buffer (including a partial line), idle authentication still expires.
struct SessionInput {
    source: std::fs::File,
    auth: macos::AuthenticationSession,
}

fn session_input(source: &impl AsFd) -> Result<BufReader<SessionInput>> {
    // Use a dedicated descriptor so dropping the buffer never closes stdin.
    let fd = source
        .as_fd()
        .try_clone_to_owned()
        .map_err(|_| WalletError::Transport)?;
    Ok(BufReader::new(SessionInput {
        source: fd.into(),
        auth: macos::AuthenticationSession::default(),
    }))
}

impl Read for SessionInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut poll = libc::pollfd {
            fd: self.source.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let now = std::time::Instant::now();
            self.auth.expire(now);
            let timeout = self
                .auth
                .remaining(now)
                .map_or(-1, |time| time.as_millis().min(i32::MAX as u128) as i32);
            // SAFETY: poll points to one initialized pollfd backed by the live file.
            let ready = unsafe { libc::poll(&raw mut poll, 1, timeout) };
            if ready > 0 {
                return self.source.read(buf);
            }
            if ready < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
}

/// Allow exactly `max_len` bytes plus a mandatory newline. Reject an oversized
/// frame immediately, even if the writer hasn't sent the delimiter.
fn read_frame(input: &mut impl BufRead, max_len: usize) -> Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    input
        .take((max_len + 1) as u64)
        .read_until(b'\n', &mut data)
        .map_err(|_| WalletError::Transport)?;
    match data.pop() {
        None => Ok(None),
        Some(b'\n') => Ok(Some(data)),
        Some(_) => Err(WalletError::Input),
    }
}

fn decode_request<T: serde::de::DeserializeOwned>(frame: &[u8]) -> Result<T> {
    // Serde also accepts positional arrays for structs. Require an object and
    // deserialize directly so repeated fields remain visible to the decoder.
    if !frame.trim_ascii_start().starts_with(b"{") {
        return Err(WalletError::Input);
    }
    serde_json::from_slice(frame).map_err(|_| WalletError::Input)
}

fn read_request(input: &mut impl BufRead) -> Result<Option<KeyRequest>> {
    let Some(data) = read_frame(input, 2048)? else {
        return Ok(None);
    };
    let request: KeyRequest = decode_request(&data)?;
    request.validate()?;
    Ok(Some(request))
}

fn bridge(vault: &macos::Vault, requested_ttl: u64) -> Result<()> {
    if !pipe_descriptor(0) || !pipe_descriptor(3) {
        return Err(WalletError::Transport);
    }
    macos::initialize_accessory()?;
    let mut input = session_input(&io::stdin())?;
    // SAFETY: the client passes its private key pipe as fd 3, checked above; only this File owns it.
    let mut secret_pipe = unsafe { std::fs::File::from_raw_fd(3) };
    while let Some(request) = read_request(&mut input)? {
        let session = &mut input.get_mut().auth;
        objc2::rc::autoreleasepool(|_| -> Result<()> {
            // Reuse requires a saved policy in the app's private Keychain group.
            let ttl = requested_ttl.min(vault.authentication_ttl()?);
            let reason = format!(
                "provide a private key from wallet \"{}\" to your script\nCurve: {}\nPath: {}",
                request.name, request.curve, request.path
            );
            let context = session.context(
                &reason,
                std::time::Duration::from_secs(ttl),
                std::time::Instant::now(),
            );
            let wallet = vault.read(&request.name, context);
            session.complete(wallet.is_ok(), std::time::Instant::now());
            let pair = model::derive(&wallet?, &request, None)?;
            // Only the selected key crosses the inherited private pipe, never stdout.
            secret_pipe
                .write_all(&*pair.key)
                .map_err(|_| WalletError::Transport)?;
            emit(
                &serde_json::json!({"name":request.name,"path":request.path,"curve":request.curve,"publicKey":pair.public_key}),
            )
        })?;
    }
    Ok(())
}

fn export_name(args: &[String]) -> Result<Option<&str>> {
    match args {
        [command, operation, rest @ ..] if command == "signer" && operation == "export" => {
            let [name] = rest else {
                return Err(WalletError::Input);
            };
            model::validate_name(name)?;
            Ok(Some(name))
        }
        _ => Ok(None),
    }
}

fn main_impl() -> export::Result<()> {
    // SAFETY: `limit` is a valid rlimit for the call, and ignoring SIGPIPE installs no handler code.
    unsafe {
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::setrlimit(libc::RLIMIT_CORE, &raw const limit) != 0 {
            return Err(WalletError::Configuration.into());
        }
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().map_err(|_| WalletError::Input))
        .collect::<Result<Vec<_>>>()?;
    if args == ["--version"] || args == ["-V"] {
        println!("{BUILD_INFO}");
        return Ok(());
    }
    let vault = macos::Vault::new()?;
    if let Some(name) = export_name(&args)? {
        return export::run(vault, name.to_owned());
    }
    dispatch(vault, &args).map_err(Into::into)
}

fn dispatch(vault: macos::Vault, args: &[String]) -> Result<()> {
    if args == ["check-signing"] {
        return emit(
            &serde_json::json!({"status":"SIGNING_CONFIGURATION_OK","accessGroup":vault.group}),
        );
    }
    if args.is_empty() {
        return ui::run(vault, None, None);
    }
    if args.len() == 2 && args[0] == "--bridge" {
        return bridge(&vault, args[1].parse().map_err(|_| WalletError::Input)?);
    }
    if let [command, operation, name, options @ ..] = args
        && command == "signer"
    {
        return signer::run(&vault, operation, name, options);
    }
    if args == ["list"] {
        macos::initialize_accessory()?;
        for entry in catalog::Catalog::for_group(&vault.group)?.load()? {
            emit(&serde_json::json!({"name":entry.name}))?;
        }
        return Ok(());
    }
    if args.len() == 2 && args[0] == "delete" {
        model::validate_name(&args[1])?;
        return ui::run(vault, None, Some(args[1].clone()));
    }
    if args.len() != 4 || !matches!(args[0].as_str(), "import" | "address") {
        return Err(WalletError::Input);
    }
    let request = KeyRequest {
        name: args[1].clone(),
        path: args[2].clone(),
        curve: Curve::Secp256k1,
    };
    request.validate_identifier(&args[3])?;
    if args[0] == "import" {
        return ui::run(vault, Some((request, args[3].clone())), None);
    }
    macos::initialize_accessory()?;
    let context = macos::AuthContext::new(
        &format!(
            "verify the Ethereum address for wallet \"{}\"\nPath: {}\nExpected address: {}",
            request.name, request.path, args[3]
        ),
        false,
    );
    let wallet = vault.read(&request.name, &context)?;
    let pair = model::derive(&wallet, &request, Some(&args[3]))?;
    emit(&serde_json::json!({"name":request.name,"path":request.path,"address":pair.identifier}))
}

fn main() {
    // Suppress panic payloads and backtraces, which may contain secret-bearing inputs.
    std::panic::set_hook(Box::new(|_| eprintln!("{}", WalletError::Internal)));
    let outcome = objc2::rc::autoreleasepool(|_| main_impl());
    if let Err(error) = outcome {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_request_is_bounded_and_does_not_accept_secret_arguments() {
        let request = r#"{"name":"public-test","curve":"ed25519","path":"m/0'"}"#;
        for size in [request.len(), 2048] {
            let line = format!("{request:<size$}\n");
            let mut input = line.as_bytes();
            assert!(read_request(&mut input).unwrap().is_some(), "size={size}");
            assert!(read_request(&mut input).unwrap().is_none());
        }
        assert!(read_request(&mut request.as_bytes()).is_err());
        for frame in [
            "{}",
            &format!("{request:<2049}"),
            r#"{"name":"test","curve":"ed25519","path":"m/0'/1"}"#,
            r#"{"name":"test","curve":"ed25519","path":"m/0'","extra":true}"#,
            r#"{"name":"a","name":"test","curve":"ed25519","path":"m/0'"}"#,
            r#"["test","m/0'","ed25519"]"#,
        ] {
            assert_eq!(
                read_request(&mut format!("{frame}\n").as_bytes()).err(),
                Some(WalletError::Input),
                "{} bytes: {frame:.80}",
                frame.len()
            );
        }
    }

    #[test]
    fn idle_bridge_expires_authentication_and_reads_multiple_frames() {
        use std::time::{Duration, Instant};
        let (reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut input = session_input(&reader).unwrap();
        let session = &mut input.get_mut().auth;
        session.context(
            "Public pipe fixture",
            Duration::from_millis(20),
            Instant::now(),
        );
        session.complete(true, Instant::now());
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            for _ in 0..2 {
                writeln!(
                    writer,
                    "{{\"name\":\"test\",\"curve\":\"ed25519\",\"path\":\"m/0'\"}}"
                )
                .unwrap();
            }
        });
        assert!(read_request(&mut input).unwrap().is_some());
        assert!(input.get_ref().auth.remaining(Instant::now()).is_none());
        assert!(read_request(&mut input).unwrap().is_some());
        assert!(read_request(&mut input).unwrap().is_none());
        sender.join().unwrap();
    }

    #[test]
    fn buffered_frames_respect_boundaries_and_do_not_poll_for_queued_lines() {
        let (reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut input = session_input(&reader).unwrap();
        writer.write_all(b"1234\nab\n12345").unwrap();
        assert_eq!(read_frame(&mut input, 4).unwrap().unwrap(), b"1234");
        assert_eq!(read_frame(&mut input, 4).unwrap().unwrap(), b"ab");
        assert_eq!(read_frame(&mut input, 4), Err(WalletError::Input));
    }

    #[test]
    fn secret_transport_rejects_regular_files() {
        let exe = std::env::current_exe().unwrap();
        let file = std::fs::File::open(exe).unwrap();
        assert!(!pipe_descriptor(file.as_raw_fd()));
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(pipe_descriptor(a.as_raw_fd()));
    }
}
