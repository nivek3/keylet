//! One-shot main-run-loop timers, with no egui frames or window.
use super::board::{Board, Cleanup, Ticket};
use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::{NSDate, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use std::{cell::Cell, ptr::NonNull, time::Duration};

// On Darwin CLOCK_MONOTONIC includes sleep. A timer is only a wakeup; the
// deadline must also be checked on resume and before/after committing.
pub(super) fn continuous() -> Option<Duration> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the clock id is valid on macOS and the output points to a live timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut t) } != 0 {
        return None;
    }
    Some(Duration::new(
        t.tv_sec.try_into().ok()?,
        t.tv_nsec.try_into().ok()?,
    ))
}

struct Active {
    id: u64,
    deadline: Duration,
    board: Board,
    ticket: Ticket,
}

thread_local! {
    static ACTIVE: Cell<Option<Active>> = const { Cell::new(None) };
    static STALE: Cell<usize> = const { Cell::new(0) };
    static RESULT: Cell<Option<(Duration, Cleanup)>> = const { Cell::new(None) };
}

fn fire(id: u64) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Some(active) = ACTIVE.take() else { return };
    if id != active.id {
        STALE.set(STALE.get() + 1);
        ACTIVE.set(Some(active));
        return;
    }
    if let Some(now) = continuous().filter(|now| *now >= active.deadline) {
        let result = active.board.clean(&active.ticket, true);
        RESULT.set(Some((now, result)));
    } else {
        ACTIVE.set(Some(active));
    }
}

fn schedule(id: u64, delay: Duration) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| fire(id));
    // SAFETY: the block only captures a Send integer. Only the main thread
    // schedules and runs the timer, using the system common modes constant.
    let timer = unsafe {
        let timer =
            NSTimer::timerWithTimeInterval_repeats_block(delay.as_secs_f64(), false, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    };
    assert!(timer.isValid(), "timer did not arm");
    timer
}

pub(super) fn verify(delay: Duration) {
    let board = Board::new();
    let old = schedule(1, Duration::from_millis(20));
    let start = continuous().expect("clock unavailable");
    let deadline = start + delay;
    let timer = schedule(2, delay);
    let ticket = board.publish(Some(deadline));
    assert!(
        continuous().is_some_and(|t| t < deadline),
        "publication missed the deadline"
    );
    ACTIVE.set(Some(Active {
        id: 2,
        deadline,
        board,
        ticket,
    }));
    // Drive the real main loop for a bounded interval. No application is started.
    NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(
        delay.as_secs_f64() + 0.5,
    ));
    assert_eq!(
        STALE.get(),
        1,
        "old callback must observe and leave the live task"
    );
    assert!(
        !old.isValid() && !timer.isValid(),
        "one-shot timers must expire"
    );
    assert!(ACTIVE.take().is_none(), "live callback did not complete");
    let (fired, outcome) = RESULT.take().expect("no main-thread cleanup");
    assert_eq!(outcome, Cleanup::Cleared, "deadline cleanup did not verify");
    println!(
        "PASS old callback ignored, main-thread timer delay={delay:?} elapsed={:?}",
        fired
            .checked_sub(start)
            .expect("monotonic clock moved backwards")
    );
}
