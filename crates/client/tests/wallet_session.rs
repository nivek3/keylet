//! Process-wide wallet session behavior through the public development fixture.
#![cfg(debug_assertions)]

use serde_json::json;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wallet_client::{ClientError, key_pair_for_test};
use wallet_crypto::error::WalletError;

const LIMIT: Duration = Duration::from_secs(2);

// Public fixture using 32 ASCII zeros. Hold the first reply until the test releases it.
const HELPER: &str = r#"#!/bin/sh
cd "${0%/*}" || exit 1
if [ -f pid ] && read -r previous < pid && kill -0 "$previous" 2>/dev/null; then
    echo overlap >> history
fi
echo $$ > pid
echo "start ${0##*/} $2" >> history
while read -r line; do
    echo request >> history
    while [ ! -f release ]; do /bin/sleep 0.01; done
    [ ! -f disconnect ] || exec 0<&-
    printf '%032d' 0 >&3
    if [ -f invalid ]; then echo '{}'; continue; fi
    echo "{\"name\":\"test\",\"curve\":\"ed25519\",\"path\":\"m/0'\",\"publicKey\":\"0x1ba4075b77c9e3fb3ecde15cdaf5221f3c10373e623f7b0e1ef76366b0af7137\"}"
    [ ! -f disconnect ] || exec /bin/sleep 8
done
"#;

fn request(helper: &Path, ttl: u64, cancelled: impl Fn() -> bool) -> Result<(), ClientError> {
    let input = json!({"name":"test", "curve":"ed25519", "path":"m/0'", "authTTL":ttl});
    let start = Instant::now();
    key_pair_for_test(&input, helper.to_owned(), || {
        start.elapsed() > LIMIT * 3 || cancelled()
    })
    .map(drop)
}

// Each test needs uninterrupted use of the process-wide wallet session.
struct Fixture {
    root: PathBuf,
    helper: PathBuf,
    _exclusive: MutexGuard<'static, ()>,
}

impl Fixture {
    fn new() -> Self {
        static TESTS: Mutex<()> = Mutex::new(());
        let guard = TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let root = std::env::temp_dir().join(format!(
            "keylet-session-{}-{}",
            std::process::id(),
            thread::current().name().expect("named test thread")
        ));
        fs::create_dir(&root).expect("create fixture directory");
        let helper = root.join("helper");
        fs::write(&helper, HELPER).expect("write fixture helper");
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))
            .expect("make fixture executable");
        Self {
            root,
            helper,
            _exclusive: guard,
        }
    }

    fn history(&self) -> String {
        fs::read_to_string(self.root.join("history")).unwrap_or_default()
    }

    fn release(&self) {
        fs::write(self.root.join("release"), "").expect("release active request");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn cancelling_a_waiter_leaves_the_active_session_reusable() {
    check_cancelled_waiter(ResumeWaiter::WhileBusy, 0);
}

#[test]
fn cancellation_during_handoff_preserves_the_just_returned_session() {
    check_cancelled_waiter(ResumeWaiter::AfterRelease, 300);
}

#[test]
fn cancellation_during_handoff_prevents_a_duration_change() {
    check_cancelled_waiter(ResumeWaiter::AfterRelease, 0);
}

#[derive(Clone, Copy)]
enum ResumeWaiter {
    WhileBusy,
    AfterRelease,
}

fn check_cancelled_waiter(when: ResumeWaiter, ttl: u64) {
    let fixture = Fixture::new();
    let helper = &fixture.helper;
    let cancel = AtomicBool::new(false);
    let (queued, waiting) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let (done, result) = mpsc::channel();
    thread::scope(|scope| {
        let active = scope.spawn(|| request(helper, 300, || false));
        let deadline = Instant::now() + LIMIT;
        while !fixture.history().contains("request") {
            assert!(
                Instant::now() < deadline,
                "active helper did not receive a request"
            );
            thread::sleep(Duration::from_millis(5));
        }

        let cancelled = &cancel;
        scope.spawn(move || {
            let checks = Cell::new(0);
            let response = request(helper, ttl, || {
                // Skip both discovery checks and the initial attempt to acquire
                // the busy session. Pause a later queue poll with a stale answer.
                checks.set(checks.get() + 1);
                let sampled = cancelled.load(Ordering::Acquire);
                if !sampled && checks.get() > 3 {
                    queued.send(()).expect("announce waiter");
                    paused.recv_timeout(LIMIT).expect("resume queue poll");
                }
                sampled
            });
            done.send(response).expect("deliver waiter result");
        });
        waiting.recv_timeout(LIMIT).expect("observe queue poll");
        cancel.store(true, Ordering::Release);
        let finish_active = || {
            fixture.release();
            active
                .join()
                .expect("active thread")
                .expect("active request");
        };
        let resume_waiter = || {
            resume.send(()).expect("resume waiter");
            assert_eq!(
                result.recv_timeout(Duration::from_millis(500)),
                Ok(Err(WalletError::Cancelled.into())),
                "waiter must cancel promptly"
            );
        };
        match when {
            ResumeWaiter::WhileBusy => {
                resume_waiter();
                finish_active();
            }
            ResumeWaiter::AfterRelease => {
                finish_active();
                resume_waiter();
            }
        }
    });
    request(helper, 300, || false).expect("subsequent request");
    assert_eq!(
        fixture.history(),
        "start helper 300\nrequest\nrequest\n",
        "cancelled waiter must preserve the session"
    );
}

#[test]
fn panicking_during_authentication_discards_the_session_and_allows_a_fresh_request() {
    let fixture = Fixture::new();
    let interrupted = std::panic::catch_unwind(|| {
        request(&fixture.helper, 300, || {
            assert!(
                !fixture.history().contains("request"),
                "predicate failed during authentication"
            );
            false
        })
    });
    assert!(interrupted.is_err());
    fixture.release();
    request(&fixture.helper, 300, || false).unwrap();
    assert_eq!(
        fixture.history(),
        "start helper 300\nrequest\nstart helper 300\nrequest\n"
    );
}

#[test]
fn only_a_new_request_can_restart_after_startup_invalid_reply_and_transport_failures() {
    let fixture = Fixture::new();
    fixture.release();
    let helper = &fixture.helper;
    let read = || request(helper, 300, || false);
    assert_eq!(
        request(&fixture.root.join("missing"), 300, || false),
        Err(ClientError::HelperStartFailed)
    );
    let invalid = fixture.root.join("invalid");
    fs::write(&invalid, "").unwrap();
    assert_eq!(read(), Err(ClientError::InvalidHelperResponse));
    assert_eq!(fixture.history(), "start helper 300\nrequest\n");
    fs::remove_file(invalid).unwrap();

    // Close stdin before the successful reply, keeping the helper alive.
    // The next write fails, so only an explicit third read may start a new helper.
    let disconnect = fixture.root.join("disconnect");
    fs::write(&disconnect, "").unwrap();
    read().unwrap();
    assert_eq!(read(), Err(WalletError::Transport.into()));
    assert_eq!(
        fixture.history(),
        "start helper 300\nrequest\nstart helper 300\nrequest\n"
    );
    fs::remove_file(disconnect).unwrap();
    read().unwrap();
    assert_eq!(fixture.history(), "start helper 300\nrequest\n".repeat(3));
}

#[test]
fn switching_helper_or_duration_reaps_the_old_session_before_starting_another() {
    let fixture = Fixture::new();
    fixture.release();
    let other = fixture.root.join("other");
    fs::copy(&fixture.helper, &other).unwrap();
    request(&fixture.helper, 300, || false).unwrap();
    request(&fixture.helper, 0, || false).unwrap();
    request(&other, 0, || false).unwrap();
    request(&other, 0, || false).unwrap();
    assert_eq!(
        fixture.history(),
        "start helper 300\nrequest\nstart helper 0\nrequest\nstart other 0\nrequest\nrequest\n"
    );
}
