use super::*;
use crate::test_ui;
use std::cell::RefCell;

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
fn minute_fields_never_accept_a_shorter_prefix_of_a_paste() {
    let max = 18_446_744_073_709_551_600;
    for (field, node, signer) in [("77", max, 5280), ("88", 4620, max)] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        assert_eq!(auth.open(&store), "");
        let ctx = test_ui::context();
        let screen = || test_ui::screen(460., 440.);
        let draw = |auth: &mut AuthenticationReuse, input| {
            let mut result = None;
            let out = test_ui::padded_panel(&ctx, input, 16, |ui| {
                result = auth.show(ui, &store);
            });
            (out, result)
        };
        let (out, _) = draw(&mut auth, screen());
        let position = test_ui::text_rect(&out, field).center();
        for (text, correction) in [
            (
                format!("{}15x", "0".repeat(19)),
                Some(egui::Modifiers::NONE),
            ),
            (
                format!("15 {}", "x".repeat(64 * 1024)),
                Some(egui::Modifiers::ALT),
            ),
            (format!("{}15", "0".repeat(19)), None),
            (format!("{:<25}x", "15"), None),
            ("307445734561825861".into(), None),
            ("307445734561825860".into(), None),
        ] {
            let mut click = screen();
            test_ui::click(&mut click, position);
            draw(&mut auth, click);
            let mut input = screen();
            input
                .events
                .push(test_ui::key_event(egui::Key::A, egui::Modifiers::COMMAND));
            input.events.push(egui::Event::Paste(text.clone()));
            if let Some(modifiers) = correction {
                input
                    .events
                    .push(test_ui::key_event(egui::Key::Backspace, modifiers));
            }
            let (edited, _) = draw(&mut auth, input);
            if correction == Some(egui::Modifiers::ALT) {
                test_ui::text_rect(&edited, "15 ");
            }
            let (out, _) = draw(&mut auth, screen());
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&out, "Save").center());
            let (_, result) = draw(&mut auth, click);
            if text == "307445734561825860" {
                assert_eq!(result, Some(Ok(())));
                assert_eq!(store.writes.take(), [("node", node), ("signer", signer)]);
                assert_eq!(auth.command_ttl(), signer);
            } else {
                assert_eq!(result, Some(Err("Enter whole minutes, 0 or more.".into())));
                assert!(store.writes.borrow().is_empty());
            }
        }
    }
}

#[test]
fn clicking_a_preset_replaces_pending_edits_only_in_that_row() {
    use egui::{Event, Key, Modifiers};
    for (preset, node, signer) in [("5m", 5, 88), ("1m", 15, 1)] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut input = egui::RawInput::default();
        test_ui::click(&mut input, test_ui::text_rect(&out, "77").center());
        draw(&mut auth, std::mem::take(&mut input.events));
        input.events.extend([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Paste("15".into()),
        ]);
        test_ui::click(&mut input, test_ui::text_rect(&out, preset).center());
        draw(&mut auth, input.events);
        auth.save(&store).unwrap();
        assert_eq!(
            store.writes.take(),
            [("node", node * 60), ("signer", signer * 60)]
        );
    }
}

#[test]
fn saving_minutes_in_the_same_pass_as_entering_a_field() {
    use egui::{Event, Key, Modifiers};
    for (from, next, node, signer) in [
        ("77", None, 15, 88),
        ("77", Some("77"), 15, 88),
        ("77", Some("88"), 15, 33),
        ("88", Some("77"), 33, 15),
        ("77", Some("Tab"), 15, 88), // Tab lands on a preset button.
    ] {
        for valid in [true, false] {
            let store = Store::new();
            let mut auth = AuthenticationReuse::default();
            auth.open(&store);
            let ctx = test_ui::context();
            let draw = minute_form(&ctx, &store);
            let out = draw(&mut auth, vec![]);
            let mut input = test_ui::screen(460., 440.);
            test_ui::click(&mut input, test_ui::text_rect(&out, from).right_center());
            if next.is_some() {
                draw(&mut auth, std::mem::take(&mut input.events));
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
            let mut saved = None;
            test_ui::padded_panel(&ctx, input, 16, |ui| saved = auth.show(ui, &store));
            assert_eq!(saved.unwrap().is_ok(), valid, "{from} -> {next:?}");
            if valid {
                assert_eq!(
                    store.writes.take(),
                    [("node", node * 60), ("signer", signer * 60)],
                    "{from} -> {next:?}"
                );
            } else {
                assert!(store.writes.borrow().is_empty());
            }
        }
    }
}

#[test]
fn edits_on_each_side_of_a_click_follow_their_own_duration() {
    use egui::{Event, ImeEvent, Key, Modifiers};
    for (from, to, node, signer) in [("77", "88", 15, 883), ("88", "77", 773, 15)] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut focus = egui::RawInput::default();
        test_ui::click(&mut focus, test_ui::text_rect(&out, from).center());
        draw(&mut auth, focus.events);
        let mut edit = egui::RawInput::default();
        edit.events.extend([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Ime(ImeEvent::Commit("15".into())),
        ]);
        test_ui::click(&mut edit, test_ui::text_rect(&out, to).right_center());
        edit.events.push(Event::Text("3".into()));
        draw(&mut auth, edit.events);
        auth.save(&store).unwrap();
        assert_eq!(
            store.writes.take(),
            [("node", node * 60), ("signer", signer * 60)]
        );
    }
}

#[test]
fn saving_minutes_applies_edits_before_the_click_or_tab_only_once() {
    use egui::{Event, Key, Modifiers};
    for (field, node, signer) in [("77", 900, 5280), ("88", 4620, 900)] {
        for tab in [false, true] {
            for valid in [false, true] {
                let store = Store::new();
                let mut auth = AuthenticationReuse::default();
                auth.open(&store);
                let ctx = test_ui::context();
                let draw = minute_form(&ctx, &store);
                let initial = draw(&mut auth, vec![]);
                let mut click = egui::RawInput::default();
                test_ui::click(&mut click, test_ui::text_rect(&initial, field).center());
                let out = draw(&mut auth, click.events);
                let mut submit = test_ui::screen(460., 440.);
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
                    draw(&mut auth, std::mem::take(&mut submit.events));
                }
                test_ui::click(&mut submit, test_ui::text_rect(&out, "Save").center());
                submit.events.push(Event::Text("9".into()));
                let mut saved = None;
                test_ui::padded_panel(&ctx, submit, 16, |ui| saved = auth.show(ui, &store));
                if valid {
                    assert_eq!(saved, Some(Ok(())));
                    assert_eq!(store.writes.take(), [("node", node), ("signer", signer)]);
                } else {
                    assert!(saved.unwrap().is_err(), "{:?}", store.writes);
                    assert!(store.writes.borrow().is_empty());
                }
            }
        }
    }
}

fn minute_form<'a>(
    ctx: &'a egui::Context,
    store: &'a Store,
) -> impl Fn(&mut AuthenticationReuse, Vec<egui::Event>) -> egui::FullOutput + 'a {
    |auth, events| {
        let mut input = test_ui::screen(460., 440.);
        input.events = events;
        input.predicted_dt = 1.0;
        test_ui::padded_panel(ctx, input, 16, |ui| {
            assert!(auth.show(ui, store).is_none());
        })
    }
}

#[test]
fn arrow_selection_never_redirects_an_edit_to_the_other_duration() {
    use egui::{Event, Key, Modifiers};
    for (target, arrow, node, signer) in [
        ("88", Key::ArrowUp, 77, 5),
        ("77", Key::ArrowDown, 5, 88),
        ("88", Key::ArrowLeft, 77, 85),
        ("77", Key::ArrowRight, 57, 88),
    ] {
        for same_frame in [true, false] {
            let store = Store::new();
            let mut auth = AuthenticationReuse::default();
            auth.open(&store);
            let ctx = test_ui::context();
            let draw = minute_form(&ctx, &store);
            let rect = test_ui::text_rect(&draw(&mut auth, vec![]), target);
            let mut click = egui::RawInput::default();
            test_ui::click(
                &mut click,
                if target == "88" {
                    rect.right_center()
                } else {
                    rect.left_center()
                },
            );
            if !same_frame {
                draw(&mut auth, std::mem::take(&mut click.events));
            }
            click
                .events
                .push(test_ui::key_event(arrow, Modifiers::SHIFT));
            draw(&mut auth, click.events);
            draw(&mut auth, vec![Event::Text("5".into())]);
            auth.save(&store).unwrap();
            assert_eq!(
                store.writes.take(),
                [("node", node * 60), ("signer", signer * 60)],
                "{arrow:?}, same frame: {same_frame}"
            );
        }
    }
}

#[test]
fn reverse_selection_must_not_save_the_ime_candidate_after_a_long_commit() {
    use egui::{Event, ImeEvent, Key, Modifiers};
    for focus_with_preedit in [false, true] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let initial = draw(&mut auth, vec![]);
        let mut focus = egui::RawInput::default();
        test_ui::click(
            &mut focus,
            test_ui::text_rect(&initial, "88").right_center(),
        );
        if !focus_with_preedit {
            draw(&mut auth, std::mem::take(&mut focus.events));
        }
        focus.events.extend([
            test_ui::key_event(Key::ArrowLeft, Modifiers::SHIFT),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("15".into())),
        ]);
        draw(&mut auth, focus.events);
        draw(
            &mut auth,
            vec![
                Event::Ime(ImeEvent::Disabled),
                Event::Ime(ImeEvent::Commit("5".repeat(64 * 1024))),
                Event::Ime(ImeEvent::Disabled),
            ],
        );
        draw(
            &mut auth,
            vec![test_ui::key_event(Key::Backspace, Modifiers::NONE)],
        );
        assert!(auth.save(&store).is_err());
        // Cancelling a candidate over a full selection is not a replacement.
        draw(
            &mut auth,
            vec![
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("3".into())),
                Event::Ime(ImeEvent::Disabled),
            ],
        );
        assert!(auth.save(&store).is_err());
        assert!(store.writes.borrow().is_empty());
    }
}

#[test]
fn ime_can_commit_a_short_duration_after_a_long_candidate() {
    use egui::{Event, ImeEvent};
    let mut store = Store::new();
    store.signer = Ok(60);
    let mut auth = AuthenticationReuse::default();
    auth.open(&store);
    let ctx = test_ui::context();
    let draw = minute_form(&ctx, &store);
    let initial = draw(&mut auth, vec![]);
    let mut focus = egui::RawInput::default();
    test_ui::click(&mut focus, test_ui::text_rect(&initial, "1").right_center());
    draw(&mut auth, focus.events);
    draw(
        &mut auth,
        vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("a".repeat(1024))),
        ],
    );
    assert_eq!(auth.signer_minutes.complete(), Ok("1"));
    let commit = vec![
        Event::Ime(ImeEvent::Commit("5".into())),
        Event::Ime(ImeEvent::Disabled),
    ];
    draw(&mut auth, commit.clone());
    ctx.input(|input| assert_eq!(input.events, commit));
    assert_eq!(auth.save(&store), Ok(()));
    assert_eq!(store.writes.take(), [("node", 4620), ("signer", 900)]);
}

#[test]
fn undo_cannot_restore_a_dropped_suffix_as_a_complete_duration() {
    use egui::{Event, ImeEvent, Key, Modifiers};
    let store = Store::new();
    let mut auth = AuthenticationReuse::default();
    auth.open(&store);
    let ctx = test_ui::context();
    let draw = minute_form(&ctx, &store);
    let initial = draw(&mut auth, vec![]);
    let mut focus = egui::RawInput::default();
    test_ui::click(&mut focus, test_ui::text_rect(&initial, "88").center());
    draw(&mut auth, focus.events);

    let select_all = || test_ui::key_event(Key::A, Modifiers::COMMAND);
    let undo = || test_ui::key_event(Key::Z, Modifiers::COMMAND);
    draw(
        &mut auth,
        vec![select_all(), Event::Text("9".into()), undo()],
    );
    assert_eq!(auth.signer_minutes.complete(), Ok("88"));

    draw(
        &mut auth,
        vec![
            select_all(),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Commit(format!("15 {}", "a".repeat(64 * 1024)))),
            Event::Ime(ImeEvent::Disabled),
        ],
    );
    let partial = draw(
        &mut auth,
        vec![test_ui::key_event(Key::Backspace, Modifiers::ALT)],
    );
    test_ui::text_rect(&partial, "15 ");
    let badge = test_ui::text_rect(&partial, "!").center();
    let has_hint = |out| test_ui::labels(out).any(|text| text.contains("Clear or replace"));
    assert!(!has_hint(&partial));
    draw(&mut auth, vec![Event::PointerMoved(badge)]);
    draw(&mut auth, vec![]);
    assert!(has_hint(&draw(&mut auth, vec![])));
    draw(&mut auth, vec![undo()]);
    assert!(auth.save(&store).is_err());
    assert!(store.writes.borrow().is_empty());
    assert_eq!(auth.command_ttl(), 5280);

    let corrected = draw(
        &mut auth,
        vec![select_all(), Event::Paste("3".into()), undo()],
    );
    assert!(!test_ui::labels(&corrected).any(|text| text == "!"));
    assert_eq!(auth.save(&store), Ok(()));
    assert_eq!(store.writes.take(), [("node", 4620), ("signer", 180)]);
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

#[test]
fn settings_errors_and_save_are_visible_at_minimum_window_size() {
    let check = |app: &mut WalletApp| {
        let ctx = test_ui::context();
        let input = test_ui::screen(660., 440.);
        let window = input.screen_rect.unwrap();
        let output = test_ui::padded_panel(&ctx, input, 0, |ui| {
            app.wallet_browser(ui, &ctx, true);
        });
        for label in ["Settings", app.message.as_str(), "Save"] {
            assert_eq!(
                test_ui::labels(&output).filter(|&t| t == label).count(),
                1,
                "{label}"
            );
            assert!(
                window.contains_rect(test_ui::text_rect(&output, label)),
                "{label}"
            );
        }
    };

    let mut app = crate::ui::tests::test_app();
    app.stage = Stage::Settings;
    let mut store = Store::new();
    for signer in [Err(WalletError::Settings), Ok(61)] {
        store.signer = signer;
        app.message = app.authentication.open(&store);
        check(&mut app);
    }

    app.message = app.authentication.save(&store).unwrap_err();
    check(&mut app);
    store.signer = Ok(300);
    store.fail = Some("signer");
    app.authentication.open(&store);
    app.message = app.authentication.save(&store).unwrap_err();
    check(&mut app);
}

#[test]
fn settings_title_stays_aligned_with_the_form_when_an_error_appears() {
    let mut app = crate::ui::tests::test_app();
    app.stage = Stage::Settings;
    for width in [660., 1280.] {
        let ctx = test_ui::context();
        let render = |app: &mut WalletApp| {
            test_ui::padded_panel(&ctx, test_ui::screen(width, 440.), 0, |ui| {
                app.wallet_browser(ui, &ctx, true);
            })
        };
        app.message.clear();
        let before = render(&mut app);
        app.message = "Unable to read settings. Enter a duration to save.".into();
        let after = render(&mut app);
        let left = |out| {
            assert_eq!(test_ui::labels(out).filter(|&s| s == "Settings").count(), 1);
            test_ui::text_rect(out, "Settings").left()
        };
        assert!(
            (left(&before) - left(&after)).abs() < 1.,
            "{width}: {} -> {}",
            left(&before),
            left(&after)
        );
    }
}

#[test]
fn failed_theme_save_keeps_preview_and_authentication_feedback_at_minimum_size() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let mut store = Store::new();
    store.fail = Some("signer");
    app.authentication.open(&store);
    let error = app.authentication.save(&store).unwrap_err();
    app.message.clone_from(&error);

    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let draw = |app: &mut WalletApp, input| {
        test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
    };
    let mut out = draw(&mut app, screen());
    for label in ["15m", "Dark"] {
        let mut click = screen();
        test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
        draw(&mut app, click);
        out = draw(&mut app, screen());
    }
    assert!(ctx.style().visuals.dark_mode);
    for label in ["Temporary. Save failed.", "Retry", &error, "15", "Save"] {
        assert!(fully_visible(&out, label), "{label}");
    }
}

#[test]
fn retry_or_a_new_selection_saves_the_current_preview_only() {
    use egui::ThemePreference as Preview;

    crate::catalog::with_preferences_fixture(|prefs| {
        let mut app = crate::ui::tests::test_app();
        let ctx = test_ui::context();
        let screen = || test_ui::screen(380., 180.);
        let mut render = |input, writable| {
            test_ui::panel(&ctx, input, |ui| {
                app.show_appearance(ui, &ctx, |_, appearance| {
                    if writable {
                        prefs.save_appearance(appearance)
                    } else {
                        Err(WalletError::Catalog)
                    }
                });
            })
        };
        let mut out = render(screen(), true);
        for (label, writable, preview, saved) in [
            ("Dark", false, Preview::Dark, Appearance::System),
            ("Retry", false, Preview::Dark, Appearance::System),
            ("Retry", true, Preview::Dark, Appearance::Dark),
            ("System", false, Preview::System, Appearance::Dark),
            ("Light", true, Preview::Light, Appearance::Light),
            ("System", true, Preview::System, Appearance::System),
        ] {
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
            render(click, writable);
            out = render(screen(), true);
            assert_eq!(ctx.options(|o| o.theme_preference), preview);
            for feedback in ["Retry", "Temporary. Save failed."] {
                assert_eq!(test_ui::labels(&out).any(|s| s == feedback), !writable);
            }
            assert_eq!(prefs.load_appearance(), saved);
        }
    });
}

fn fully_visible(out: &egui::FullOutput, label: &str) -> bool {
    out.shapes.iter().any(|shape| {
        matches!(&shape.shape,
            egui::Shape::Text(t) if t.galley.text() == label
                && shape.clip_rect.contains_rect(t.visual_bounding_rect())
        )
    })
}

#[test]
fn theme_save_failure_reveals_the_offscreen_retry_once() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let scroll = || {
        let mut input = screen();
        input.events.extend([
            egui::Event::PointerMoved(egui::pos2(400., 200.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -88.),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        input
    };
    let mut draw =
        |input| test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
    draw(screen());
    let mut settle = |input| {
        let mut out = draw(input);
        for _ in 0..30 {
            out = draw(screen());
        }
        out
    };
    let out = settle(scroll());
    assert!(!fully_visible(&out, "Appearance"));
    assert!(fully_visible(&out, "Dark"));
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&out, "Dark").center());
    let out = settle(click);
    assert!(ctx.style().visuals.dark_mode);
    for label in ["Temporary. Save failed.", "Retry", "Dark"] {
        assert!(fully_visible(&out, label), "{label}");
    }
    assert!(!fully_visible(&settle(scroll()), "Retry"));
}

#[test]
fn recent_authentication_save_does_not_claim_the_temporary_theme_was_saved() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let store = Store::new();
    app.authentication.open(&store);
    app.authentication.save(&store).unwrap();
    app.authentication_saved();

    // Reopen before the toast expires, using the test store instead of Keychain.
    app.stage = Stage::Settings;
    app.message = app.authentication.open(&store);
    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let mut draw =
        |input| test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
    let out = draw(screen());
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&out, "Dark").center());
    draw(click);
    let out = draw(screen());
    assert!(fully_visible(&out, "Temporary. Save failed."));
    assert!(!test_ui::labels(&out).any(|s| s == "Settings saved"));
    assert!(fully_visible(&out, "Authentication reuse saved"));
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
fn saving_minutes_uses_the_last_edit_after_returning_to_the_field() {
    use egui::{Event, Key, Modifiers};
    for valid in [true, false] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut raw = test_ui::screen(460., 440.);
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
        let mut result = None;
        test_ui::padded_panel(&ctx, raw, 16, |ui| result = auth.show(ui, &store));
        assert_eq!(result.unwrap().is_ok(), valid);
        if valid {
            assert_eq!(store.writes.take(), [("node", 300), ("signer", 1980)]);
        } else {
            assert!(store.writes.borrow().is_empty());
        }
    }
}

#[test]
fn saving_minutes_keeps_shift_click_and_double_click_selection() {
    for shift in [true, false] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let out = minute_form(&ctx, &store)(&mut auth, vec![]);
        let rect = test_ui::text_rect(&out, "77");
        let mut raw = test_ui::screen(460., 440.);
        let end = rect.right_center() - egui::vec2(1., 0.);
        test_ui::click(&mut raw, end);
        if shift {
            let start = raw.events.len();
            test_ui::click(&mut raw, rect.left_center() + egui::vec2(1., 0.));
            for event in &mut raw.events[start..] {
                if let egui::Event::PointerButton { modifiers, .. } = event {
                    *modifiers = egui::Modifiers::SHIFT;
                }
            }
        } else {
            test_ui::click(&mut raw, end - egui::vec2(1., 0.));
        }
        raw.events.push(egui::Event::Text("5".into()));
        test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            assert_eq!(auth.show(ui, &store), Some(Ok(())));
        });
        assert_eq!(store.writes.take(), [("node", 300), ("signer", 5280)]);
    }
}

#[test]
fn tabbing_away_and_back_cannot_save_the_previous_duration() {
    use egui::{Event, Key, Modifiers};
    for (leave, back, pause, while_away) in [
        (Modifiers::NONE, Modifiers::SHIFT, true, None),
        (Modifiers::NONE, Modifiers::SHIFT, false, None),
        (Modifiers::SHIFT, Modifiers::NONE, false, None),
        (
            Modifiers::NONE,
            Modifiers::SHIFT,
            false,
            Some(Event::Text("out".into())),
        ),
        (
            Modifiers::SHIFT,
            Modifiers::NONE,
            false,
            Some(test_ui::key_event(Key::Backspace, Modifiers::NONE)),
        ),
    ] {
        for field in ["77", "88"] {
            let store = Store::new();
            let mut auth = AuthenticationReuse::default();
            auth.open(&store);
            let ctx = test_ui::context();
            let draw = minute_form(&ctx, &store);
            let out = draw(&mut auth, vec![]);
            let mut raw = test_ui::screen(460., 440.);
            test_ui::click(&mut raw, test_ui::text_rect(&out, field).center());
            draw(&mut auth, std::mem::take(&mut raw.events));
            let select = || test_ui::key_event(Key::A, Modifiers::COMMAND);
            raw.events.extend([
                select(),
                Event::Text("15".into()),
                test_ui::key_event(Key::Tab, leave),
            ]);
            if pause {
                draw(&mut auth, std::mem::take(&mut raw.events));
                for _ in 0..4 {
                    draw(&mut auth, vec![]);
                }
            }
            raw.events.extend(while_away.clone());
            raw.events.extend([
                test_ui::key_event(Key::Tab, back),
                select(),
                Event::Paste("x".repeat(2048)),
            ]);
            test_ui::press(&mut raw, Key::Backspace);
            test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
            let mut result = None;
            test_ui::padded_panel(&ctx, raw, 16, |ui| result = auth.show(ui, &store));
            assert_eq!(store.writes.take(), []);
            assert!(matches!(result, Some(Err(_))));
        }
    }
}

#[test]
fn typing_on_a_preset_does_not_edit_the_previous_duration() {
    use egui::{Event, Key};
    let store = Store::new();
    let mut auth = AuthenticationReuse::default();
    auth.open(&store);
    let ctx = test_ui::context();
    let draw = minute_form(&ctx, &store);
    let out = draw(&mut auth, vec![]);
    let mut raw = test_ui::screen(460., 440.);
    test_ui::click(&mut raw, test_ui::text_rect(&out, "77").center());
    draw(&mut auth, std::mem::take(&mut raw.events));
    test_ui::press(&mut raw, Key::Tab);
    raw.events.push(Event::Text("out".into()));
    test_ui::press(&mut raw, Key::Backspace);
    draw(&mut auth, raw.events);
    assert_eq!(auth.node_minutes.complete(), Ok("77"));
    assert_eq!(auth.signer_minutes.complete(), Ok("88"));
}

#[test]
fn tabbing_across_presets_validates_the_destination_before_saving() {
    use egui::{Event, Key, Modifiers};
    for round_trip in [false, true] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut raw = test_ui::screen(460., 440.);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "77").center());
        let select = || test_ui::key_event(Key::A, Modifiers::COMMAND);
        raw.events.extend([select(), Event::Text("15".into())]);
        // Two steps back and forward return to Node. Four forward
        // cross the three Signer presets to reach the second field.
        for step in 0..4 {
            let mods = if round_trip && step < 2 {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            raw.events.push(test_ui::key_event(Key::Tab, mods));
            if round_trip && step == 1 {
                draw(&mut auth, std::mem::take(&mut raw.events));
            }
        }
        raw.events
            .extend([select(), Event::Paste("x".repeat(2048))]);
        test_ui::press(&mut raw, Key::Backspace);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            assert!(matches!(auth.show(ui, &store), Some(Err(_))));
        });
        assert_eq!(store.writes.take(), []);
        assert_eq!(auth.node_minutes.complete().is_err(), round_trip);
        assert_eq!(auth.signer_minutes.complete().is_err(), !round_trip);
    }
}

#[test]
fn tab_sequence_activates_the_preset_instead_of_save() {
    use egui::Key;
    for key in [Key::Enter, Key::Space] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut raw = test_ui::screen(460., 440.);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "77").center());
        draw(&mut auth, std::mem::take(&mut raw.events));
        test_ui::press(&mut raw, Key::Tab);
        test_ui::press(&mut raw, key);
        for _ in 0..4 {
            test_ui::press(&mut raw, Key::Tab);
        }
        let mut result = None;
        test_ui::padded_panel(&ctx, raw, 16, |ui| result = auth.show(ui, &store));
        assert_eq!(store.writes.take(), []);
        assert!(result.is_none());
        assert_eq!(auth.signer_minutes.complete(), Ok("0"));

        // Save really is focused now. Activate it before moving back.
        let mut raw = test_ui::screen(460., 440.);
        test_ui::press(&mut raw, key);
        raw.events
            .push(test_ui::key_event(Key::Tab, egui::Modifiers::SHIFT));
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            assert_eq!(auth.show(ui, &store), Some(Ok(())));
        });
        assert_eq!(store.writes.take(), [("node", 4620), ("signer", 0)]);
    }
}

#[test]
fn save_checks_edits_after_the_last_keyboard_preset() {
    use egui::{Event, Key, Modifiers};
    for (replacement, expected) in [
        (None, Some(60)),
        (Some("6x".into()), Some(360)),
        (Some("x".repeat(2048)), None),
    ] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut raw = test_ui::screen(460., 440.);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").center());
        draw(&mut auth, std::mem::take(&mut raw.events));
        // Select 5m, then 1m, in reverse display order.
        for _ in 0..2 {
            raw.events
                .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
            test_ui::press(&mut raw, Key::Enter);
        }
        for _ in 0..2 {
            test_ui::press(&mut raw, Key::Tab);
        }
        if let Some(text) = replacement {
            raw.events
                .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
            raw.events.push(Event::Paste(text));
            test_ui::press(&mut raw, Key::Backspace);
        }
        test_ui::press(&mut raw, Key::Tab);
        test_ui::press(&mut raw, Key::Enter);
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            assert_eq!(auth.show(ui, &store).unwrap().is_ok(), expected.is_some());
        });
        if let Some(seconds) = expected {
            assert_eq!(store.writes.take(), [("node", 4620), ("signer", seconds)]);
        } else {
            assert_eq!(store.writes.take(), []);
        }
    }
}

#[test]
fn a_click_after_a_keyboard_preset_positions_the_new_caret() {
    use egui::{Event, Key, Modifiers};
    let store = Store::new();
    let mut auth = AuthenticationReuse::default();
    auth.open(&store);
    let ctx = test_ui::context();
    let draw = minute_form(&ctx, &store);
    let out = draw(&mut auth, vec![]);
    let field = test_ui::text_rect(&out, "88");
    let mut raw = test_ui::screen(460., 440.);
    test_ui::click(&mut raw, field.center());
    draw(&mut auth, std::mem::take(&mut raw.events));
    raw.events
        .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
    test_ui::press(&mut raw, Key::Enter);
    test_ui::click(&mut raw, field.left_center() + egui::vec2(1., 0.));
    raw.events.push(Event::Text("1".into()));
    test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
    test_ui::padded_panel(&ctx, raw, 16, |ui| {
        assert_eq!(auth.show(ui, &store), Some(Ok(())));
    });
    assert_eq!(store.writes.take(), [("node", 4620), ("signer", 900)]);
}

#[test]
fn returning_to_the_field_after_save_edits_only_the_draft() {
    use egui::{Event, Key, Modifiers};
    for (mouse, invalid) in [(true, false), (false, false), (false, true)] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let field = test_ui::text_rect(&out, "88").center();
        let mut raw = test_ui::screen(460., 440.);
        test_ui::click(&mut raw, field);
        draw(&mut auth, std::mem::take(&mut raw.events));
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
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            assert_eq!(auth.show(ui, &store).unwrap().is_err(), invalid);
        });
        if invalid {
            assert_eq!(store.writes.take(), []);
        } else {
            assert_eq!(store.writes.take(), [("node", 4620), ("signer", 0)]);
        }
        assert_eq!(auth.signer_minutes.complete(), Ok("5"));
    }
}

#[test]
fn duration_composition_keeps_its_selection_when_the_other_row_gets_focus() {
    use egui::{Event, ImeEvent::*, Key, Modifiers};

    for (from, to, node, signer) in [("77", "88", 15, 885), ("88", "77", 775, 15)] {
        for split in [false, true] {
            let store = Store::new();
            let mut auth = AuthenticationReuse::default();
            auth.open(&store);
            let ctx = test_ui::context();
            let draw = minute_form(&ctx, &store);
            let form = draw(&mut auth, vec![]);
            let mut input = test_ui::screen(460., 440.);
            input.predicted_dt = 1.;
            test_ui::click(&mut input, test_ui::text_rect(&form, from).right_center());
            draw(&mut auth, std::mem::take(&mut input.events));
            input.events.extend([
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Ime(Enabled),
                Event::Ime(Preedit("candidate".into())),
            ]);
            if split {
                draw(&mut auth, std::mem::take(&mut input.events));
            }
            test_ui::click(&mut input, test_ui::text_rect(&form, to).right_center());
            if split {
                draw(&mut auth, std::mem::take(&mut input.events));
            }
            input.events.extend([
                Event::Ime(Disabled),
                Event::Ime(Commit("15".into())),
                Event::Text("5".into()),
            ]);
            test_ui::click(&mut input, test_ui::text_rect(&form, "Save").center());
            test_ui::padded_panel(&ctx, input, 16, |ui| {
                assert_eq!(auth.show(ui, &store), Some(Ok(())));
            });
            assert_eq!(
                store.writes.take(),
                [("node", node * 60), ("signer", signer * 60)]
            );
        }
    }
}

#[test]
fn delayed_duration_commit_uses_the_initial_selection_only_on_the_original_draft() {
    use egui::{Event, ImeEvent::*, Key, Modifiers};
    for reload in [false, true] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let form = draw(&mut auth, vec![]);
        let click = |auth: &mut AuthenticationReuse, label| {
            let mut input = egui::RawInput::default();
            test_ui::click(&mut input, test_ui::text_rect(&form, label).right_center());
            draw(auth, input.events);
        };
        click(&mut auth, "77");
        draw(
            &mut auth,
            vec![
                test_ui::key_event(Key::ArrowLeft, Modifiers::SHIFT),
                Event::Ime(Enabled),
                Event::Ime(Preedit("candidate".into())),
            ],
        );
        click(&mut auth, "88");
        if reload {
            auth.open(&store);
            draw(&mut auth, vec![]);
        }
        click(&mut auth, "77");
        draw(&mut auth, vec![Event::Ime(Commit("3".into()))]);
        auth.save(&store).unwrap();
        let expected = if reload { 77 } else { 73 };
        assert_eq!(
            store.writes.take(),
            [("node", expected * 60), ("signer", 5280)]
        );
    }
}

#[test]
fn a_keyboard_preset_drops_only_the_previous_drafts_composition() {
    use egui::{Event, ImeEvent::*, Key, Modifiers};
    for fresh in [false, true] {
        let store = Store::new();
        let mut auth = AuthenticationReuse::default();
        auth.open(&store);
        let ctx = test_ui::context();
        let draw = minute_form(&ctx, &store);
        let out = draw(&mut auth, vec![]);
        let mut raw = test_ui::screen(460., 440.);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").right_center());
        draw(&mut auth, std::mem::take(&mut raw.events));
        raw.events.extend([
            Event::Ime(Enabled),
            Event::Ime(Preedit("old".into())),
            test_ui::key_event(Key::Tab, Modifiers::SHIFT),
        ]);
        test_ui::press(&mut raw, Key::Enter); // replace the draft with 5m
        test_ui::press(&mut raw, Key::Tab);
        raw.events
            .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
        if fresh {
            raw.events
                .extend([Event::Ime(Enabled), Event::Ime(Preedit("new".into()))]);
        }
        raw.events
            .extend([Event::Ime(Disabled), Event::Ime(Commit("3".into()))]);
        draw(&mut auth, raw.events);
        assert_eq!(
            auth.signer_minutes.complete(),
            Ok(if fresh { "3" } else { "5" })
        );
    }
}

#[test]
fn returning_after_save_keeps_only_the_surviving_drafts_composition() {
    use egui::{Event, ImeEvent::*, Key, Modifiers};
    for (field, target, expected) in [("77", "88", "15"), ("88", "77", "77")] {
        for delayed in [false, true] {
            let store = Store::new();
            let mut auth = AuthenticationReuse::default();
            auth.open(&store);
            let ctx = test_ui::context();
            let draw = minute_form(&ctx, &store);
            let out = draw(&mut auth, vec![]);
            let mut input = test_ui::screen(460., 440.);
            test_ui::click(&mut input, test_ui::text_rect(&out, field).right_center());
            draw(&mut auth, std::mem::take(&mut input.events));
            input.events.extend([
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Ime(Enabled),
                Event::Ime(Preedit("candidate".into())),
            ]);
            if !delayed {
                input.events.push(Event::Ime(Disabled));
            }
            test_ui::click(&mut input, test_ui::text_rect(&out, "Save").center());
            test_ui::click(&mut input, test_ui::text_rect(&out, target).right_center());
            let commit = Event::Ime(Commit("15".into()));
            if !delayed {
                input.events.push(commit.clone());
            }
            test_ui::padded_panel(&ctx, input, 16, |ui| {
                assert_eq!(auth.show(ui, &store), Some(Ok(())));
            });
            if delayed {
                draw(&mut auth, vec![commit]);
            }
            assert_eq!(store.writes.take(), [("node", 4620), ("signer", 5280)]);
            assert_eq!(
                auth.node_minutes.complete(),
                Ok(expected),
                "{field} {delayed}"
            );
            assert_eq!(
                auth.signer_minutes.complete(),
                Ok("88"),
                "{field} {delayed}"
            );
        }
    }
}
