//! Checks the two input boundaries without starting a window or dispatching keys.
//! The native Quit menu and applicationShouldTerminate: still require a desktop test.
use block2::RcBlock;
use eframe::egui::{Context, RawInput, ViewportCommand, ViewportEvent, ViewportId};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSEventType};
use objc2_foundation::{NSPoint, NSString};
use std::{cell::Cell, ptr::NonNull, rc::Rc};

pub(super) fn close_request() {
    let ctx = Context::default();
    for pending in [true, true, false] {
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .expect("root viewport")
            .events
            .push(ViewportEvent::Close);
        let output = ctx.run(input, |ctx| {
            assert!(
                ctx.input(|i| i.viewport().close_requested()),
                "close request lost"
            );
            if pending {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        });
        // This is the command eframe's EpiIntegration::update checks in the same pass.
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        assert_eq!(
            commands.contains(&ViewportCommand::CancelClose),
            pending,
            "close gate"
        );
    }
    println!("PASS egui root close cancellation and release");
}

pub(super) fn quit_key() {
    let requested = Rc::new(Cell::new(false));
    let flag = Rc::clone(&requested);
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: both AppKit and the direct probe below keep the event alive throughout this call.
        let key = unsafe { event.as_ref() };
        let modifiers =
            key.modifierFlags() & (Flags::Command | Flags::Option | Flags::Shift | Flags::Control);
        if modifiers == Flags::Command
            && key
                .charactersIgnoringModifiers()
                .is_some_and(|chars| chars.to_string().eq_ignore_ascii_case("q"))
        {
            flag.set(true);
            return std::ptr::null_mut();
        }
        event.as_ptr()
    });
    // SAFETY: local to this test process. The block returns the input pointer or null.
    let token = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    }
    .expect("local event monitor not available");
    // SAFETY: remove exactly the token returned above, before driving any run loop.
    unsafe { NSEvent::removeMonitor(&token) };

    // Call the same block directly. Never post these events to an app or the desktop.
    for (key, code, flags, intercept) in [
        ("q", 12, Flags::empty(), false),
        ("c", 8, Flags::Command, false),
        ("q", 12, Flags::Command | Flags::Control, false),
        ("q", 12, Flags::Command, true),
    ] {
        let chars = NSString::from_str(key);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), flags, 0.0, 0, None, &chars, &chars, false, code
        ).expect("cannot construct isolated key event");
        let input = NonNull::from(&*event);
        let output = handler.call((input,));
        assert_eq!(requested.replace(false), intercept, "incorrect quit signal");
        assert_eq!(
            output,
            if intercept {
                std::ptr::null_mut()
            } else {
                input.as_ptr()
            },
            "incorrect key disposition"
        );
    }
    println!("PASS local registration and isolated Cmd+Q block");
}
