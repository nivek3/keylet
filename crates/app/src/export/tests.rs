use super::{
    Action, Error, Result, authorization,
    clipboard::{self, Board, Publication},
    flow::{Flow, Phase, Target},
};
use crate::{
    macos::CheckedSigner,
    model::{
        Curve, SignerKey,
        record::{Identity, Policy, Record, Source},
    },
};
use core_foundation::data::CFData;
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};
use zeroize::Zeroizing;

const NOW: Duration = Duration::ZERO;
fn signer(curve: Curve) -> CheckedSigner {
    CheckedSigner {
        reference: CFData::from_buffer(b"fixture"),
        record: Record {
            identity: Identity {
                instance: [1; 16],
                policy: Policy::Exportable,
                source: Source::Random,
            },
            key: SignerKey {
                curve,
                secret: Zeroizing::new([7; 32]),
            },
        },
    }
}

fn start(action: Action) -> Flow<()> {
    let mut flow = Flow::new(1, NOW);
    flow.start(action, NOW, ()).unwrap();
    flow
}

fn ready(curve: Curve, action: Action) -> Flow<()> {
    let mut flow = start(action);
    flow.reply(1, action, Ok(()), NOW).unwrap();
    assert_eq!(
        flow.arm(NOW, |()| Target::verify("test", signer(curve), None))
            .unwrap(),
        action
    );
    flow
}

#[test]
fn both_actions_require_a_fresh_matching_approval_and_consume_it_once() {
    for curve in [Curve::Ed25519, Curve::Secp256k1] {
        for action in [Action::Show, Action::Copy] {
            let mut flow = start(action);
            assert!(flow.start(action, NOW, ()).is_err());
            flow.reply(2, action, Ok(()), NOW).unwrap();
            assert!(matches!(flow.phase, Phase::Authenticating(..)));
            flow.reply(1, action, authorization(true, true, 0), NOW)
                .unwrap();
            assert_eq!(
                flow.arm(NOW, |()| Target::verify("test", signer(curve), None))
                    .unwrap(),
                action
            );
            let text = flow
                .take(action, NOW, true, |_, ()| Ok(signer(curve)))
                .unwrap();
            assert!(super::recipient_tests::matches_public(
                text.bytes(),
                &signer(curve).record.key.public_bytes().unwrap()
            ));
            flow.reply(1, action, Ok(()), NOW).unwrap();
            assert!(
                flow.take(action, NOW, true, |_, ()| panic!("reused approval"))
                    .is_err()
            );
        }
    }
}

#[test]
fn cancel_timeout_blur_and_action_switch_never_read_a_secret() {
    let show = Action::Show;
    let mut flow = start(show);
    flow.reply(1, Action::Copy, Ok(()), NOW).unwrap();
    assert!(matches!(flow.phase, Phase::Authenticating(..)));
    assert_eq!(
        flow.reply(1, show, authorization(false, false, -2), NOW),
        Err(Error::Cancelled)
    );
    flow.reply(1, show, Ok(()), NOW).unwrap();
    assert!(matches!(flow.phase, Phase::Consumed));
    let mut late = start(show);
    assert_eq!(
        late.reply(1, show, Ok(()), Duration::from_secs(60)),
        Err(Error::Timeout)
    );
    for (action, seconds, safe) in [(show, 10, true), (show, 0, false), (Action::Copy, 0, true)] {
        let mut flow = ready(Curve::Ed25519, show);
        assert!(
            flow.take(action, Duration::from_secs(seconds), safe, |_, ()| panic!(
                "unsafe read"
            ))
            .is_err()
        );
        assert!(matches!(flow.phase, Phase::Consumed));
    }
}

#[test]
fn sign_only_or_replaced_records_are_rejected() {
    let fixture = || signer(Curve::Ed25519);
    let mut denied = fixture();
    denied.record.identity.policy = Policy::SignOnly;
    assert!(matches!(
        Target::verify("test", denied, None),
        Err(Error::Denied)
    ));
    for change in 0..5 {
        let mut next = fixture();
        match change {
            0 => next.reference = CFData::from_buffer(b"other"),
            1 => next.record.identity.instance = [2; 16],
            2 => next.record.identity.policy = Policy::SignOnly,
            3 => next.record.key.secret[0] ^= 1,
            _ => next.record.identity.source = Source::Wallet,
        }
        let mut flow = ready(Curve::Ed25519, Action::Copy);
        assert!(matches!(
            flow.take(Action::Copy, NOW, true, |_, ()| Ok(next)),
            Err(Error::Denied)
        ));
    }
}

#[derive(Default)]
struct FakeBoard {
    generation: Cell<isize>,
    types: RefCell<Vec<Vec<String>>>,
    writes: Cell<usize>,
    unreadable: Cell<bool>,
    fail_clear: Cell<bool>,
}
impl Board for FakeBoard {
    type Item = Vec<String>;
    fn assemble(&self, marker: &str, _: &[u8]) -> Result<Self::Item> {
        Ok([
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "public.utf8-plain-text",
            marker,
        ]
        .map(String::from)
        .into())
    }
    fn count(&self) -> isize {
        self.generation.get()
    }
    fn prepare_local(&self) -> isize {
        self.generation.set(self.count() + 1);
        self.types.borrow_mut().clear();
        self.count()
    }
    fn write(&self, item: &Self::Item) -> bool {
        self.writes.set(self.writes.get() + 1);
        self.types.borrow_mut().push(item.clone());
        true
    }
    fn metadata(&self) -> Option<Vec<Vec<String>>> {
        (!self.unreadable.get()).then(|| self.types.borrow().clone())
    }
    fn clear(&self) -> isize {
        if self.fail_clear.get() {
            self.count()
        } else {
            self.prepare_local()
        }
    }
}

fn publish(board: &impl Board) -> Publication {
    clipboard::publish(
        board,
        1,
        b"public test",
        Duration::from_secs(10),
        || Ok(NOW),
        |_| Ok(()),
    )
    .unwrap()
}

#[test]
fn cleanup_preserves_replacements_and_rejects_stale_timers() {
    let board = FakeBoard::default();
    let Publication::Live(mut lease) = publish(&board) else {
        panic!("publish failed")
    };
    assert_eq!(lease.deadline, Duration::from_secs(30));
    assert!(!lease.clean(&board, 2, Ok(())));
    assert!(!board.types.borrow().is_empty());
    board.prepare_local();
    board.write(&vec!["unrelated".into()]);
    assert!(lease.clean(&board, 1, Ok(())));
    assert_eq!(board.types.borrow()[0][0], "unrelated");
}

#[test]
fn failed_cleanup_remains_a_failure_after_retry() {
    let board = FakeBoard::default();
    let Publication::Live(mut lease) = publish(&board) else {
        panic!("publish failed")
    };
    board.fail_clear.set(true);
    assert!(!lease.clean(&board, 1, Ok(())));
    board.fail_clear.set(false);
    assert!(lease.clean(&board, 1, Ok(())));
    assert_eq!(lease.outcome, Err(Error::Unconfirmed));
    assert_eq!(board.writes.get(), 1);
}

#[test]
fn cancellation_after_prepare_or_during_write_never_retries() {
    for interrupt in [3, 4] {
        let board = FakeBoard::default();
        let mut calls = 0;
        let result = clipboard::publish(
            &board,
            1,
            b"test",
            Duration::from_secs(10),
            || {
                calls += 1;
                if calls == interrupt {
                    Err(Error::Interrupted)
                } else {
                    Ok(NOW)
                }
            },
            |_| Ok(()),
        );
        assert!(matches!(
            result,
            Err(Error::Interrupted) | Ok(Publication::Finished(Err(Error::Interrupted)))
        ));
        assert!(board.types.borrow().is_empty());
        assert_eq!(board.writes.get(), usize::from(interrupt == 4));
    }
}

#[test]
fn clearing_the_board_elsewhere_is_not_a_cleanup_failure() {
    let board = FakeBoard::default();
    let Publication::Live(mut lease) = publish(&board) else {
        panic!("publish failed")
    };
    let cleared = board.clear();
    assert!(lease.clean(&board, 1, Ok(())));
    assert_eq!(board.count(), cleared);
    assert_eq!(lease.outcome, Ok(()));
}

#[test]
fn unreadable_metadata_and_replayed_marker_never_authorize_cleanup() {
    let board = FakeBoard::default();
    let Publication::Live(mut lease) = publish(&board) else {
        panic!("publish failed")
    };
    board.unreadable.set(true);
    assert!(!lease.clean(&board, 1, Ok(())));
    board.unreadable.set(false);
    board.generation.set(board.count() + 1);
    assert!(!lease.clean(&board, 1, Ok(())));
    assert!(!board.types.borrow().is_empty());
    assert_eq!(lease.outcome, Err(Error::Unconfirmed));
}

#[test]
fn export_cli_requires_one_name_and_no_output_options() {
    let args = ["signer", "export", "demo"].map(String::from);
    assert_eq!(crate::export_name(&args).unwrap(), Some("demo"));
    assert!(crate::export_name(&args[..2]).is_err());
    assert!(
        crate::export_name(&["signer", "list"].map(String::from))
            .unwrap()
            .is_none()
    );
    for extra in [
        "",
        "demo --stdout",
        "demo --format hex",
        "demo --output file",
    ] {
        let mut command = args[..2].to_vec();
        command.extend(extra.split(' ').map(String::from));
        assert!(crate::export_name(&command).is_err());
    }
}

#[test]
fn expiry_before_write_blocks_publication_and_expiry_during_write_cleans_immediately() {
    for (sample, seconds) in [(2, 10), (3, 10), (4, 30)] {
        let board = FakeBoard::default();
        let mut calls = 0;
        let result = clipboard::publish(
            &board,
            1,
            b"public test",
            Duration::from_secs(10),
            || {
                calls += 1;
                Ok(if calls == sample {
                    Duration::from_secs(seconds)
                } else {
                    NOW
                })
            },
            |_| Ok(()),
        );
        if sample == 4 {
            assert!(matches!(
                result,
                Ok(Publication::Finished(Err(Error::Timeout)))
            ));
        } else {
            assert!(matches!(result, Err(Error::Timeout)));
        }
        assert_eq!(board.writes.get(), usize::from(sample == 4));
        assert!(board.types.borrow().is_empty());
    }
}

#[test]
fn timer_failure_preserves_existing_clipboard() {
    let board = FakeBoard::default();
    board.types.borrow_mut().push(vec!["existing".into()]);
    let result = clipboard::publish(
        &board,
        1,
        b"public test",
        Duration::from_secs(10),
        || Ok(NOW),
        |_| Err(Error::Copy),
    );
    assert!(matches!(result, Err(Error::Copy)));
    assert_eq!(board.writes.get(), 0);
    assert_eq!(board.types.borrow()[0][0], "existing");
}

#[test]
fn approval_expires_before_a_delayed_focus_return_and_cannot_be_reused() {
    for action in [Action::Show, Action::Copy] {
        let mut flow = start(action);
        flow.reply(1, action, Ok(()), NOW).unwrap();
        assert_eq!(
            flow.arm(Duration::from_secs(2), |()| panic!("late verification")),
            Err(Error::Timeout)
        );
        assert!(matches!(flow.phase, Phase::Consumed));
        let mut flow = start(action);
        flow.reply(1, action, Ok(()), NOW).unwrap();
        assert_eq!(
            flow.arm(Duration::from_millis(100), |()| Err(Error::Denied)),
            Err(Error::Denied)
        );
        assert!(matches!(flow.phase, Phase::Consumed));
    }
}
