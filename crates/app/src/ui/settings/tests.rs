mod ime;
mod keyboard;
mod window;

use super::*;
use crate::test_ui;
use egui::{Event, ImeEvent, Key, Modifiers, RawInput};
use std::{cell::RefCell, mem::take};

struct Store {
    node: Result<u64>,
    signer: Result<u64>,
    fail: Option<&'static str>,
    writes: RefCell<Vec<(&'static str, u64)>>,
}

impl Store {
    fn new() -> Self {
        Self {
            node: Ok(4620),
            signer: Ok(5280),
            fail: None,
            writes: RefCell::default(),
        }
    }

    fn write(&self, target: &'static str, seconds: u64) -> Result<()> {
        self.writes.borrow_mut().push((target, seconds));
        if self.fail == Some(target) {
            Err(WalletError::Settings)
        } else {
            Ok(())
        }
    }
}

impl ReuseStore for Store {
    fn read(&self) -> (Result<u64>, Result<u64>) {
        (self.node, self.signer)
    }

    fn write_node(&self, seconds: u64) -> Result<()> {
        self.write("node", seconds)
    }

    fn write_signer(&self, seconds: u64) -> Result<()> {
        self.write("signer", seconds)
    }
}

#[test]
fn custom_authentication_minutes_accept_long_windows_and_reject_overflow() {
    for (input, seconds) in [("0", 0), ("5", 300), ("90", 5400), ("1440", 86400)] {
        assert_eq!(authentication_seconds(&input.into()).unwrap(), seconds);
    }
    let largest = u64::MAX / 60;
    assert_eq!(
        authentication_seconds(&largest.to_string().into()).unwrap(),
        largest * 60
    );
    for input in [
        String::new(),
        "-1".into(),
        "1.5".into(),
        "abc".into(),
        (largest + 1).to_string(),
    ] {
        assert!(authentication_seconds(&input.into()).is_err());
    }
}

#[test]
fn minute_input_counts_padding_and_preserves_exact_seconds() {
    for padding in ["0", "　"] {
        let at_limit = format!("{}1", padding.repeat(19));
        assert_eq!(authentication_seconds(&at_limit.clone().into()), Ok(60));
        assert_eq!(
            authentication_seconds(&format!("{at_limit} ").into()),
            Err(WalletError::Input)
        );
    }
    for (seconds, display, draft) in [(59, "59 sec", ""), (60, "1 min", "1"), (61, "61 sec", "")] {
        assert_eq!(duration(seconds), display);
        assert_eq!(minute_draft(Some(seconds)).complete().unwrap(), draft);
    }
}

#[test]
fn loading_a_failed_read_clears_a_previously_known_signer() {
    let mut auth = AuthenticationReuse::default();
    let mut store = Store::new();
    assert_eq!(auth.open(&store), "");
    assert_eq!(auth.command_ttl(), 5280);
    store.signer = Err(WalletError::Settings);
    assert_eq!(
        auth.open(&store),
        "Unable to read settings. Enter a duration to save."
    );
    assert_eq!(auth.node_minutes.complete().unwrap(), "77");
    assert_eq!(auth.signer_minutes.complete().unwrap(), "");
    assert_eq!(auth.session_label(), "Unknown");
    assert_eq!(auth.command_ttl(), 0);
}

#[test]
fn partial_save_reports_both_settings_and_adopts_readback_before_retry() {
    let mut auth = AuthenticationReuse::default();
    let mut store = Store::new();
    auth.open(&store);
    store.fail = Some("signer");
    store.signer = Ok(300);
    assert_eq!(
        auth.save(&store).unwrap_err(),
        "Node auth saved. Current duration is 77 min. Signer auth save failed. Current duration is 5 min."
    );
    assert_eq!(store.writes.take(), [("node", 4620), ("signer", 5280)]);
    assert_eq!(auth.node_minutes.complete().unwrap(), "77");
    assert_eq!(auth.signer_minutes.complete().unwrap(), "5");
    assert_eq!(auth.command_ttl(), 300);
    assert_eq!(auth.session_label(), "5 min window");

    store.fail = Some("node");
    store.node = Ok(0);
    store.signer = Err(WalletError::Settings);
    assert_eq!(
        auth.save(&store).unwrap_err(),
        "Node auth save failed. Current duration is 0 min. Signer auth save skipped. Current duration is unknown."
    );
    assert_eq!(store.writes.take(), [("node", 4620)]);
    assert_eq!(auth.node_minutes.complete().unwrap(), "0");
    assert_eq!(auth.signer_minutes.complete().unwrap(), "");
    assert_eq!(auth.command_ttl(), 0);
    assert_eq!(auth.session_label(), "Unknown");

    store.fail = None;
    auth.signer_minutes = "1".into();
    assert_eq!(auth.save(&store), Ok(()));
    assert_eq!(store.writes.take(), [("node", 0), ("signer", 60)]);
    assert_eq!(auth.command_ttl(), 60);
    assert_eq!(auth.session_label(), "1 min window");
}

#[test]
fn non_minute_seconds_are_never_rounded_into_a_valid_draft() {
    let mut auth = AuthenticationReuse::default();
    let mut store = Store::new();
    store.signer = Ok(61);
    assert!(auth.open(&store).contains("Enter whole minutes"));
    assert_eq!(auth.command_ttl(), 61);
    assert_eq!(auth.signer_minutes.complete().unwrap(), "");
    assert!(auth.save(&store).is_err());
    assert!(store.writes.borrow().is_empty());

    store.node = Err(WalletError::Settings);
    store.signer = Ok(0);
    assert!(auth.open(&store).contains("Unable to read settings"));
    assert_eq!(auth.node_minutes.complete().unwrap(), "");
    assert_eq!(auth.signer_minutes.complete().unwrap(), "0");
    assert_eq!(auth.session_label(), "Ask every time");
}

struct Form {
    ctx: egui::Context,
    auth: AuthenticationReuse,
    store: Store,
}

impl Form {
    fn open(store: Store) -> Self {
        let mut auth = AuthenticationReuse::default();
        assert_eq!(auth.open(&store), "");
        Self {
            ctx: test_ui::context(),
            auth,
            store,
        }
    }

    fn frame(
        &mut self,
        mut input: RawInput,
        mut check: impl FnMut(Option<std::result::Result<(), String>>),
    ) -> egui::FullOutput {
        input.screen_rect = test_ui::screen(460., 440.).screen_rect;
        test_ui::padded_panel(&self.ctx, input, 16, |ui| {
            check(self.auth.show(ui, &self.store));
        })
    }

    // Space edits a second apart. Submission and double-click tests control their own timing.
    fn draw(&mut self, events: impl Into<Vec<Event>>) -> egui::FullOutput {
        let input = RawInput {
            events: events.into(),
            predicted_dt: 1.0,
            ..Default::default()
        };
        self.frame(input, |saved| assert_eq!(saved, None))
    }
}

fn minute_form() -> (Form, egui::FullOutput) {
    let mut form = Form::open(Store::new());
    let initial = form.draw([]);
    (form, initial)
}

#[test]
fn minute_fields_never_accept_a_shorter_prefix_of_a_paste() {
    let max = 18_446_744_073_709_551_600;
    for (field, node, signer) in [("77", max, 5280), ("88", 4620, max)] {
        let mut form = Form::open(Store::new());
        let no_save = |saved: Option<_>| assert_eq!(saved, None);
        let out = form.frame(RawInput::default(), no_save);
        let position = test_ui::text_rect(&out, field).center();
        for (text, correction) in [
            (format!("{}15x", "0".repeat(19)), Some(Modifiers::NONE)),
            (
                format!("15 {}", "x".repeat(64 * 1024)),
                Some(Modifiers::ALT),
            ),
            (format!("{}15", "0".repeat(19)), None),
            (format!("{:<25}x", "15"), None),
            ("307445734561825861".into(), None),
            ("307445734561825860".into(), None),
        ] {
            let mut click = RawInput::default();
            test_ui::click(&mut click, position);
            form.frame(click, no_save);
            let mut input = RawInput::default();
            input
                .events
                .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
            input.events.push(Event::Paste(text.clone()));
            if let Some(modifiers) = correction {
                input
                    .events
                    .push(test_ui::key_event(Key::Backspace, modifiers));
            }
            let edited = form.frame(input, no_save);
            if correction == Some(Modifiers::ALT) {
                test_ui::text_rect(&edited, "15 ");
            }
            let out = form.frame(RawInput::default(), no_save);
            let mut click = RawInput::default();
            test_ui::click(&mut click, test_ui::text_rect(&out, "Save").center());
            let mut result = None;
            form.frame(click, |saved| result = saved);
            if text == "307445734561825860" {
                assert_eq!(result, Some(Ok(())));
                assert_eq!(
                    form.store.writes.take(),
                    [("node", node), ("signer", signer)]
                );
                assert_eq!(form.auth.command_ttl(), signer);
            } else {
                assert_eq!(result, Some(Err("Enter whole minutes, 0 or more.".into())));
                assert!(form.store.writes.borrow().is_empty());
            }
        }
    }
}

#[test]
fn clicking_a_preset_replaces_pending_edits_only_in_that_row() {
    for (preset, node, signer) in [("5m", 5, 88), ("1m", 15, 1)] {
        let (mut form, out) = minute_form();
        let mut input = RawInput::default();
        test_ui::click(&mut input, test_ui::text_rect(&out, "77").center());
        form.draw(take(&mut input.events));
        input.events.extend([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Paste("15".into()),
        ]);
        test_ui::click(&mut input, test_ui::text_rect(&out, preset).center());
        form.draw(input.events);
        form.auth.save(&form.store).unwrap();
        assert_eq!(
            form.store.writes.take(),
            [("node", node * 60), ("signer", signer * 60)]
        );
    }
}

#[test]
fn clicking_after_a_preset_places_the_caret_in_the_new_duration() {
    for (preset, minutes, via, node, signer) in [
        ("1m", "1", None, 77, 19),
        ("15m", "15", None, 159, 88),
        ("15m", "15", Some("88"), 159, 88),
    ] {
        let (mut form, out) = minute_form();
        let mut clicks = |positions: &[egui::Pos2]| {
            let mut raw = RawInput::default();
            for &pos in positions {
                // Deliver the previous release with the next press.
                test_ui::pointer_down(&mut raw, pos);
                raw.predicted_dt = 0.095;
                form.frame(take(&mut raw), |saved| assert_eq!(saved, None));
                test_ui::pointer_up(&mut raw, pos);
            }
            form.frame(raw, |saved| assert_eq!(saved, None));
            form.frame(RawInput::default(), |saved| assert_eq!(saved, None))
        };
        let out = clicks(&[test_ui::text_rect(&out, preset).center()]);
        let field = test_ui::text_rect(&out, minutes).right_center();
        if let Some(other) = via {
            clicks(&[field, test_ui::text_rect(&out, other).right_center(), field]);
        } else {
            clicks(&[field]);
        }
        let out = form.draw([Event::Text("9".into())]);
        let mut save = RawInput::default();
        test_ui::click(&mut save, test_ui::text_rect(&out, "Save").center());
        form.frame(save, |saved| assert_eq!(saved, Some(Ok(()))));
        assert_eq!(
            form.store.writes.take(),
            [("node", node * 60), ("signer", signer * 60)],
            "{preset}"
        );
    }
}

#[test]
fn saving_minutes_in_the_same_pass_as_entering_a_field() {
    for (from, next, node, signer) in [
        ("77", None, 15, 88),
        ("77", Some("77"), 15, 88),
        ("77", Some("88"), 15, 33),
        ("88", Some("77"), 33, 15),
        ("77", Some("Tab"), 15, 88), // Tab lands on a preset button.
    ] {
        for valid in [true, false] {
            let (mut form, out) = minute_form();
            let mut input = RawInput::default();
            test_ui::click(&mut input, test_ui::text_rect(&out, from).right_center());
            if next.is_some() {
                form.draw(take(&mut input.events));
            }
            let select = test_ui::key_event(Key::A, Modifiers::COMMAND);
            let paste = if valid {
                "15x".into()
            } else {
                "x".repeat(2048)
            };
            input.events.extend([select.clone(), Event::Paste(paste)]);
            test_ui::press(&mut input, Key::Backspace);
            if let Some(next) = next {
                if next == "Tab" {
                    test_ui::press(&mut input, Key::Tab);
                } else {
                    test_ui::click(&mut input, test_ui::text_rect(&out, next).right_center());
                }
                if next != from {
                    input.events.extend([select, Event::Text("33".into())]);
                }
            }
            test_ui::click(&mut input, test_ui::text_rect(&out, "Save").center());
            form.frame(input, |saved| {
                assert_eq!(saved.unwrap().is_ok(), valid, "{from} -> {next:?}");
            });
            if valid {
                assert_eq!(
                    form.store.writes.take(),
                    [("node", node * 60), ("signer", signer * 60)],
                    "{from} -> {next:?}"
                );
            } else {
                assert!(form.store.writes.borrow().is_empty());
            }
        }
    }
}

#[test]
fn edits_on_each_side_of_a_click_follow_their_own_duration() {
    for (from, to, node, signer) in [("77", "88", 15, 883), ("88", "77", 773, 15)] {
        let (mut form, out) = minute_form();
        let mut focus = RawInput::default();
        test_ui::click(&mut focus, test_ui::text_rect(&out, from).center());
        form.draw(focus.events);
        let mut edit = RawInput::default();
        edit.events.extend([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Ime(ImeEvent::Commit("15".into())),
        ]);
        test_ui::click(&mut edit, test_ui::text_rect(&out, to).right_center());
        edit.events.push(Event::Text("3".into()));
        form.draw(edit.events);
        form.auth.save(&form.store).unwrap();
        assert_eq!(
            form.store.writes.take(),
            [("node", node * 60), ("signer", signer * 60)]
        );
    }
}

#[test]
fn saving_minutes_applies_edits_before_the_click_or_tab_only_once() {
    for (field, node, signer) in [("77", 900, 5280), ("88", 4620, 900)] {
        for tab in [false, true] {
            for valid in [false, true] {
                let (mut form, initial) = minute_form();
                let mut click = RawInput::default();
                test_ui::click(&mut click, test_ui::text_rect(&initial, field).center());
                let out = form.draw(click.events);
                let mut submit = RawInput::default();
                submit
                    .events
                    .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
                submit.events.push(Event::Paste(if valid {
                    "15x".into()
                } else {
                    "x".repeat(2048)
                }));
                test_ui::press(&mut submit, Key::Backspace);
                if tab {
                    test_ui::press(&mut submit, Key::Tab);
                    form.draw(take(&mut submit.events));
                }
                test_ui::click(&mut submit, test_ui::text_rect(&out, "Save").center());
                submit.events.push(Event::Text("9".into()));
                let mut saved = None;
                form.frame(submit, |result| saved = result);
                if valid {
                    assert_eq!(saved, Some(Ok(())));
                    assert_eq!(
                        form.store.writes.take(),
                        [("node", node), ("signer", signer)]
                    );
                } else {
                    assert!(saved.unwrap().is_err(), "{:?}", form.store.writes);
                    assert!(form.store.writes.borrow().is_empty());
                }
            }
        }
    }
}

#[test]
fn arrow_selection_never_redirects_an_edit_to_the_other_duration() {
    for (target, arrow, node, signer) in [
        ("88", Key::ArrowUp, 77, 5),
        ("77", Key::ArrowDown, 5, 88),
        ("88", Key::ArrowLeft, 77, 85),
        ("77", Key::ArrowRight, 57, 88),
    ] {
        for same_frame in [true, false] {
            let (mut form, out) = minute_form();
            let rect = test_ui::text_rect(&out, target);
            let mut click = RawInput::default();
            test_ui::click(
                &mut click,
                if target == "88" {
                    rect.right_center()
                } else {
                    rect.left_center()
                },
            );
            if !same_frame {
                form.draw(take(&mut click.events));
            }
            click
                .events
                .push(test_ui::key_event(arrow, Modifiers::SHIFT));
            form.draw(click.events);
            form.draw([Event::Text("5".into())]);
            form.auth.save(&form.store).unwrap();
            assert_eq!(
                form.store.writes.take(),
                [("node", node * 60), ("signer", signer * 60)],
                "{arrow:?}, same frame: {same_frame}"
            );
        }
    }
}

#[test]
fn undo_cannot_restore_a_dropped_suffix_as_a_complete_duration() {
    let (mut form, initial) = minute_form();
    let mut focus = RawInput::default();
    test_ui::click(&mut focus, test_ui::text_rect(&initial, "88").center());
    form.draw(focus.events);

    let select_all = || test_ui::key_event(Key::A, Modifiers::COMMAND);
    let undo = || test_ui::key_event(Key::Z, Modifiers::COMMAND);
    form.draw([select_all(), Event::Text("9".into()), undo()]);
    assert_eq!(form.auth.signer_minutes.complete(), Ok("88"));

    form.draw([
        select_all(),
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Commit(format!("15 {}", "a".repeat(64 * 1024)))),
        Event::Ime(ImeEvent::Disabled),
    ]);
    let partial = form.draw([test_ui::key_event(Key::Backspace, Modifiers::ALT)]);
    test_ui::text_rect(&partial, "15 ");
    let badge = test_ui::text_rect(&partial, "!").center();
    let has_hint = |out| test_ui::labels(out).any(|text| text.contains("Clear or replace"));
    assert!(!has_hint(&partial));
    form.draw([Event::PointerMoved(badge)]);
    form.draw([]);
    assert!(has_hint(&form.draw([])));
    form.draw([undo()]);
    assert!(form.auth.save(&form.store).is_err());
    assert!(form.store.writes.borrow().is_empty());
    assert_eq!(form.auth.command_ttl(), 5280);

    let corrected = form.draw([select_all(), Event::Paste("3".into()), undo()]);
    assert!(!test_ui::labels(&corrected).any(|text| text == "!"));
    assert_eq!(form.auth.save(&form.store), Ok(()));
    assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 180)]);
}

#[test]
fn saving_minutes_uses_the_last_edit_after_returning_to_the_field() {
    for valid in [true, false] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        let last = if valid { "5".into() } else { "x".repeat(2048) };
        for (label, value) in [("77", "15".into()), ("88", "33".into()), ("77", last)] {
            test_ui::click(&mut raw, test_ui::text_rect(&out, label).right_center());
            raw.events.extend([
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Paste(value),
            ]);
        }
        if !valid {
            test_ui::press(&mut raw, Key::Backspace);
        }
        test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
        form.frame(raw, |result| assert_eq!(result.unwrap().is_ok(), valid));
        if valid {
            assert_eq!(form.store.writes.take(), [("node", 300), ("signer", 1980)]);
        } else {
            assert!(form.store.writes.borrow().is_empty());
        }
    }
}

#[test]
fn saving_minutes_keeps_shift_click_and_double_click_selection() {
    for shift in [true, false] {
        let (mut form, out) = minute_form();
        let rect = test_ui::text_rect(&out, "77");
        let mut raw = RawInput::default();
        let end = rect.right_center() - egui::vec2(1., 0.);
        test_ui::click(&mut raw, end);
        if shift {
            let start = raw.events.len();
            test_ui::click(&mut raw, rect.left_center() + egui::vec2(1., 0.));
            for event in &mut raw.events[start..] {
                if let Event::PointerButton { modifiers, .. } = event {
                    *modifiers = Modifiers::SHIFT;
                }
            }
        } else {
            test_ui::click(&mut raw, end - egui::vec2(1., 0.));
        }
        raw.events.push(Event::Text("5".into()));
        test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
        form.frame(raw, |saved| assert_eq!(saved, Some(Ok(()))));
        assert_eq!(form.store.writes.take(), [("node", 300), ("signer", 5280)]);
    }
}

#[test]
fn returning_to_the_field_after_save_edits_only_the_draft() {
    for (mouse, invalid) in [(true, false), (false, false), (false, true)] {
        let (mut form, out) = minute_form();
        let field = test_ui::text_rect(&out, "88").center();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, field);
        form.draw(take(&mut raw.events));
        let select = || test_ui::key_event(Key::A, Modifiers::COMMAND);
        raw.events.extend([
            select(),
            Event::Paste(if invalid {
                "x".repeat(2048)
            } else {
                "0".into()
            }),
        ]);
        if mouse {
            test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
            test_ui::click(&mut raw, field);
        } else {
            test_ui::press(&mut raw, Key::Tab);
            test_ui::press(&mut raw, Key::Enter);
            raw.events
                .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
        }
        raw.events.extend([select(), Event::Text("5".into())]);
        form.frame(raw, |saved| assert_eq!(saved.unwrap().is_err(), invalid));
        if invalid {
            assert_eq!(form.store.writes.take(), []);
        } else {
            assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 0)]);
        }
        assert_eq!(form.auth.signer_minutes.complete(), Ok("5"));
    }
}
