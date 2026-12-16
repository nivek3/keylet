//! Main-thread ownership survives focus changes and a paused egui renderer.
//! Only the non-secret request number crosses an Objective-C callback boundary.
use super::{
    Error, Result,
    clipboard::{Lease, PrivateKeyClipboard},
    encoding::Encoded,
};
use crate::macos::{ClipboardGate, SecureInput};
use block2::RcBlock;
use eframe::egui;
use objc2::{
    ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSApplicationDidBecomeActiveNotification,
    NSApplicationDidResignActiveNotification, NSApplicationWillHideNotification, NSWindow,
    NSWindowDidResignKeyNotification, NSWindowWillMiniaturizeNotification, NSWorkspace,
    NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSObjectProtocol, NSOperationQueue, NSRunLoop,
    NSRunLoopCommonModes, NSTimer,
};
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::{Rc, Weak},
    time::Duration,
};

// Darwin CLOCK_MONOTONIC includes time spent asleep.
pub(super) fn now() -> Result<Duration> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid Darwin clock id and a writable timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut t) } != 0 {
        return Err(Error::Interrupted);
    }
    Ok(Duration::new(
        t.tv_sec.try_into().map_err(|_| Error::Interrupted)?,
        t.tv_nsec.try_into().map_err(|_| Error::Interrupted)?,
    ))
}

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;
thread_local! {
    static ACTIVE:RefCell<Weak<Native>>=const {RefCell::new(Weak::new())};
}
fn active() -> Option<Rc<Native>> {
    ACTIVE.with(|slot| slot.borrow().upgrade())
}

define_class!(
    // SAFETY: NSApplication has no additional subclass requirements.
    // This subclass is confined to the main thread and has no ivars.
    #[unsafe(super(NSApplication))]
    #[thread_kind = MainThreadOnly]
    #[name = "KeyletGuardedApplication"]
    struct GuardedApplication;
    impl GuardedApplication {
        // SAFETY: matches NSApplication's terminate: ABI.
        #[unsafe(method(terminate:))]
        fn request_quit(&self,sender:Option<&AnyObject>) {
            if let Some(current)=active() {
                current.quit.set(true);
                current.interrupt(Error::Cancelled);
                return;
            }
            // SAFETY: forward the original sender when no request is pending.
            unsafe {let _:()=msg_send![super(self),terminate:sender];}
        }
    }
);

// Install before winit's first sharedApplication. Never replace its delegate
// or alter an existing application's class.
pub(crate) fn install_exit_guard() -> crate::error::Result<()> {
    if !crate::lab::ENABLED {
        return Ok(());
    }
    crate::macos::require_graphics()?;
    // SAFETY: inherited class method returns the retained main-thread singleton.
    let app: Retained<NSApplication> =
        unsafe { msg_send![GuardedApplication::class(), sharedApplication] };
    if !app.isKindOfClass(GuardedApplication::class()) {
        return Err(crate::model::WalletError::Configuration);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Event {
    Blur,
    Interrupt,
    Resume,
}

pub(super) struct Native {
    id: u64,
    ctx: egui::Context,
    window: Retained<NSWindow>,
    tokens: RefCell<Vec<(Retained<NSNotificationCenter>, Token)>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    pub quit: Cell<bool>,
    pub interrupted: Cell<Option<Error>>,
    pub epoch: Cell<u64>,
    pub shown: RefCell<Option<(Encoded, Duration)>>,
    pub lease: RefCell<Option<Lease>>,
    pub outcome: Cell<Option<Result<()>>>,
    hidden: Cell<bool>,
}

impl Native {
    pub fn start(id: u64, ctx: &egui::Context) -> Result<Rc<Self>> {
        if active().is_some() {
            return Err(Error::Busy);
        }
        let app = NSApplication::sharedApplication(MainThreadMarker::new().ok_or(Error::Gui)?);
        if !app.isKindOfClass(GuardedApplication::class()) {
            return Err(Error::Gui);
        }
        let window = app.keyWindow().ok_or(Error::Interrupted)?;
        let state = Rc::new(Self {
            id,
            ctx: ctx.clone(),
            window,
            tokens: RefCell::default(),
            timer: RefCell::default(),
            quit: Cell::default(),
            interrupted: Cell::default(),
            epoch: Cell::default(),
            shown: RefCell::default(),
            lease: RefCell::default(),
            outcome: Cell::default(),
            hidden: Cell::default(),
        });
        ACTIVE.with(|slot| slot.replace(Rc::downgrade(&state)));
        let standard = NSNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let queue = NSOperationQueue::mainQueue();
        // SAFETY: process-lifetime notification names, the main queue owns a
        // copy of each block. Each token is unregistered on the original center.
        unsafe {
            for (center, name, event) in [
                (
                    &standard,
                    NSApplicationDidResignActiveNotification,
                    Event::Blur,
                ),
                (
                    &standard,
                    objc2_app_kit::NSApplicationProtectedDataWillBecomeUnavailableNotification,
                    Event::Interrupt,
                ),
                (&standard, NSApplicationWillHideNotification, Event::Blur),
                (&standard, NSWindowDidResignKeyNotification, Event::Blur),
                (&standard, NSWindowWillMiniaturizeNotification, Event::Blur),
                (
                    &standard,
                    NSApplicationDidBecomeActiveNotification,
                    Event::Resume,
                ),
                (
                    &workspace,
                    NSWorkspaceSessionDidResignActiveNotification,
                    Event::Interrupt,
                ),
                (
                    &workspace,
                    NSWorkspaceWillSleepNotification,
                    Event::Interrupt,
                ),
                (
                    &workspace,
                    NSWorkspaceScreensDidSleepNotification,
                    Event::Interrupt,
                ),
                (&workspace, NSWorkspaceDidWakeNotification, Event::Interrupt),
            ] {
                let callback = RcBlock::new(move |_: NonNull<NSNotification>| {
                    if let Some(current) = active().filter(|x| x.id == id) {
                        match event {
                            Event::Blur => {
                                current.epoch.set(current.epoch.get().wrapping_add(1));
                                current.conceal(Err(Error::Interrupted));
                            }
                            Event::Interrupt => current.interrupt(Error::Interrupted),
                            Event::Resume => current.check_deadlines(),
                        }
                        current.ctx.request_repaint();
                    }
                });
                let token = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&queue),
                    &callback,
                );
                state.tokens.borrow_mut().push((center.clone(), token));
            }
        }
        Ok(state)
    }

    pub fn arm(&self, deadline: Duration) -> Result<()> {
        let delay = deadline.checked_sub(now()?).ok_or(Error::Timeout)?;
        let id = self.id;
        let callback = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(state) = active().filter(|x| x.id == id) {
                if now().is_ok_and(|t| t < deadline) && state.arm(deadline).is_err() {
                    state.interrupt(Error::Interrupted);
                }
                state.check_deadlines();
                state.ctx.request_repaint();
            }
        });
        // SAFETY: only the main run loop schedules and fires this block.
        let timer = unsafe {
            let timer =
                NSTimer::timerWithTimeInterval_repeats_block(delay.as_secs_f64(), false, &callback);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        if !timer.isValid() {
            return Err(Error::Interrupted);
        }
        if let Some(old) = self.timer.replace(Some(timer)) {
            old.invalidate();
        }
        Ok(())
    }

    // AppKit may restore the key window after LocalAuthentication replies.
    // Never activate a background window ourselves or wait on another key window.
    pub fn focus_restored(&self) -> Result<bool> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().ok_or(Error::Gui)?);
        let key = app.keyWindow();
        if app.isHidden()
            || !self.window.isVisible()
            || self.window.isMiniaturized()
            || key.as_deref().is_some_and(|window| window != &*self.window)
            || !session_unlocked(&app)
        {
            return Err(Error::Interrupted);
        }
        Ok(app.isActive() && self.window.isKeyWindow() && key.is_some())
    }

    pub fn guard(&self, epoch: u64, gate: &ClipboardGate, input: &SecureInput) -> Result<Duration> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().ok_or(Error::Gui)?);
        if !app.isActive()
            || app.isHidden()
            || !self.window.isVisible()
            || self.window.isMiniaturized()
            || !self.window.isKeyWindow()
            || app.keyWindow().as_deref() != Some(&*self.window)
            || self
                .window
                .contentView()
                .is_none_or(|view| view.isHiddenOrHasHiddenAncestor())
            || !input.ready()
            || !gate.ready()
            || self.epoch.get() != epoch
            || !session_unlocked(&app)
        {
            return Err(Error::Interrupted);
        }
        if let Some(e) = self.interrupted.get() {
            return Err(e);
        }
        now()
    }

    pub fn conceal(&self, result: Result<()>) {
        if self.shown.try_borrow().is_ok_and(|shown| shown.is_some()) {
            if !self.hidden.replace(true)
                && let Some(view) = self.window.contentView()
            {
                view.setHidden(true);
            }
            self.shown.take();
            self.outcome.set(Some(result));
            self.ctx.request_repaint();
        }
    }

    pub fn clean(&self, result: Result<()>) {
        let Ok(mut task) = self.lease.try_borrow_mut() else {
            return;
        };
        if let Some(lease) = task.as_mut() {
            match PrivateKeyClipboard::open() {
                Ok(board) => {
                    if lease.clean(&board, self.id, result) {
                        self.outcome.set(Some(lease.outcome));
                        *task = None;
                    }
                }
                Err(_) => lease.outcome = Err(Error::Unconfirmed),
            }
        }
        self.ctx.request_repaint();
    }

    pub fn interrupt(&self, error: Error) {
        self.interrupted.set(Some(error));
        self.conceal(Err(error));
        self.clean(Err(error));
        self.ctx.request_repaint();
    }

    pub fn check_deadlines(&self) {
        let Ok(t) = now() else {
            self.interrupt(Error::Interrupted);
            return;
        };
        if self
            .shown
            .try_borrow()
            .is_ok_and(|v| v.as_ref().is_some_and(|(_, d)| t >= *d))
        {
            self.conceal(Err(Error::Timeout));
        }
        if self.lease.try_borrow().is_ok_and(|v| {
            v.as_ref()
                .is_some_and(|l| t >= l.deadline && l.outcome != Err(Error::Unconfirmed))
        }) {
            self.clean(Ok(()));
        }
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> core_foundation::dictionary::CFDictionaryRef;
}

// The optional WindowServer lock indicator is a veto only. Require positive
// protected-data availability AND this user's logged-in local console.
fn session_unlocked(app: &NSApplication) -> bool {
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::CFDictionary,
        number::CFNumber,
        string::CFString,
    };
    // SAFETY: Copy returns a retained dictionary or NULL. CGSession.h
    // specifies string keys with property-list values. geteuid has no inputs.
    let (session, uid) = unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            return false;
        }
        (
            CFDictionary::<CFString, CFType>::wrap_under_create_rule(dict),
            libc::geteuid(),
        )
    };
    let flag = |key: &str| {
        session
            .find(CFString::new(key))
            .map(|v| *v == CFBoolean::true_value().as_CFType())
    };
    let lock = session.find(CFString::new("CGSSessionScreenIsLocked"));
    let owner = session
        .find(CFString::new("kCGSSessionUserIDKey"))
        .and_then(|n| n.downcast::<CFNumber>())
        .and_then(|n| n.to_i64());
    session_ready(
        app.isProtectedDataAvailable(),
        flag("kCGSSessionOnConsoleKey"),
        flag("kCGSessionLoginDoneKey"),
        lock.is_none_or(|v| *v == CFBoolean::false_value().as_CFType()),
        owner == Some(i64::from(uid)),
    )
}

fn session_ready(
    protected: bool,
    console: Option<bool>,
    logged_in: Option<bool>,
    lock_clear: bool,
    same_user: bool,
) -> bool {
    protected && console == Some(true) && logged_in == Some(true) && lock_clear && same_user
}

#[cfg(test)]
#[test]
fn export_session_rejects_locked_switched_missing_and_background_sessions() {
    let yes = Some(true);
    assert!(session_ready(true, yes, yes, true, true));
    assert!(!session_ready(false, yes, yes, true, true));
    assert!(!session_ready(true, None, yes, true, true));
    assert!(!session_ready(true, yes, Some(false), true, true));
    assert!(!session_ready(true, yes, yes, false, true));
    assert!(!session_ready(true, yes, yes, true, false));
}

impl Drop for Native {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
        for (center, token) in self.tokens.take() {
            // SAFETY: each token is retained and removed from its issuing center exactly once.
            unsafe {
                center.removeObserver((*token).as_ref());
            }
        }
        if self.hidden.get()
            && let Some(view) = self.window.contentView()
        {
            view.setHidden(false);
        }
    }
}
