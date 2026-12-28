use super::*;

#[test]
fn tabbing_away_and_back_cannot_save_the_previous_duration() {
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
            let (mut form, out) = minute_form();
            let mut raw = RawInput::default();
            test_ui::click(&mut raw, test_ui::text_rect(&out, field).center());
            form.draw(take(&mut raw.events));
            let select = || test_ui::key_event(Key::A, Modifiers::COMMAND);
            raw.events.extend([
                select(),
                Event::Text("15".into()),
                test_ui::key_event(Key::Tab, leave),
            ]);
            if pause {
                form.draw(take(&mut raw.events));
                for _ in 0..4 {
                    form.draw([]);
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
            form.frame(raw, |result| assert!(matches!(result, Some(Err(_)))));
            assert_eq!(form.store.writes.take(), []);
        }
    }
}

#[test]
fn typing_on_a_preset_does_not_edit_the_previous_duration() {
    let (mut form, out) = minute_form();
    let mut raw = RawInput::default();
    test_ui::click(&mut raw, test_ui::text_rect(&out, "77").center());
    form.draw(take(&mut raw.events));
    test_ui::press(&mut raw, Key::Tab);
    raw.events.push(Event::Text("out".into()));
    test_ui::press(&mut raw, Key::Backspace);
    form.draw(raw.events);
    assert_eq!(form.auth.node_minutes.complete(), Ok("77"));
    assert_eq!(form.auth.signer_minutes.complete(), Ok("88"));
}

#[test]
fn tabbing_across_presets_validates_the_destination_before_saving() {
    for round_trip in [false, true] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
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
                form.draw(take(&mut raw.events));
            }
        }
        raw.events
            .extend([select(), Event::Paste("x".repeat(2048))]);
        test_ui::press(&mut raw, Key::Backspace);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
        form.frame(raw, |saved| assert!(matches!(saved, Some(Err(_)))));
        assert_eq!(form.store.writes.take(), []);
        assert_eq!(form.auth.node_minutes.complete().is_err(), round_trip);
        assert_eq!(form.auth.signer_minutes.complete().is_err(), !round_trip);
    }
}

#[test]
fn tab_sequence_activates_the_preset_instead_of_save() {
    for key in [Key::Enter, Key::Space] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "77").center());
        form.draw(take(&mut raw.events));
        test_ui::press(&mut raw, Key::Tab);
        test_ui::press(&mut raw, key);
        for _ in 0..4 {
            test_ui::press(&mut raw, Key::Tab);
        }
        form.frame(raw, |result| assert!(result.is_none()));
        assert_eq!(form.store.writes.take(), []);
        assert_eq!(form.auth.signer_minutes.complete(), Ok("0"));

        // Save really is focused now. Activate it before moving back.
        let mut raw = RawInput::default();
        test_ui::press(&mut raw, key);
        raw.events
            .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
        form.frame(raw, |saved| assert_eq!(saved, Some(Ok(()))));
        assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 0)]);
    }
}

#[test]
fn save_checks_edits_after_the_last_keyboard_preset() {
    for (replacement, expected) in [
        (None, Some(60)),
        (Some("6x".into()), Some(360)),
        (Some("x".repeat(2048)), None),
    ] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").center());
        form.draw(take(&mut raw.events));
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
        form.frame(raw, |saved| {
            assert_eq!(saved.unwrap().is_ok(), expected.is_some());
        });
        if let Some(seconds) = expected {
            assert_eq!(
                form.store.writes.take(),
                [("node", 4620), ("signer", seconds)]
            );
        } else {
            assert_eq!(form.store.writes.take(), []);
        }
    }
}

#[test]
fn a_click_after_a_keyboard_preset_positions_the_new_caret() {
    let (mut form, out) = minute_form();
    let field = test_ui::text_rect(&out, "88");
    let mut raw = RawInput::default();
    test_ui::click(&mut raw, field.center());
    form.draw(take(&mut raw.events));
    raw.events
        .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
    test_ui::press(&mut raw, Key::Enter);
    test_ui::click(&mut raw, field.left_center() + egui::vec2(1., 0.));
    raw.events.push(Event::Text("1".into()));
    test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
    form.frame(raw, |saved| assert_eq!(saved, Some(Ok(()))));
    assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 900)]);
}

#[test]
fn each_save_uses_the_draft_before_the_next_correction() {
    let saved = [
        ("node", 4620),
        ("signer", 900),
        ("node", 4620),
        ("signer", 60),
    ];
    for (seed, draft, writes) in [("5xx", "5", &[][..]), ("15", "", &saved[..])] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").center());
        raw.events.extend([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Paste(seed.into()),
        ]);
        form.draw(take(&mut raw.events));
        for _ in 0..2 {
            test_ui::press(&mut raw, Key::Tab);
            test_ui::press(&mut raw, Key::Enter);
            raw.events
                .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
            test_ui::press(&mut raw, Key::Backspace);
        }
        form.frame(raw, |saved| {
            assert_eq!(saved.unwrap().is_ok(), !writes.is_empty());
        });
        assert_eq!(form.store.writes.take(), writes);
        assert_eq!(form.auth.signer_minutes.complete(), Ok(draft));
    }
}

#[test]
fn a_preset_discards_the_edits_that_preceded_its_activation() {
    let (mut form, out) = minute_form();
    let mut raw = RawInput::default();
    test_ui::click(&mut raw, test_ui::text_rect(&out, "88").right_center());
    raw.events.push(Event::Text("9".into()));
    raw.events
        .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
    test_ui::press(&mut raw, Key::Enter);
    form.draw(raw.events);
    assert_eq!(form.auth.signer_minutes.complete(), Ok("5"));
}

#[test]
fn a_clicked_preset_blurs_the_old_field_or_button_before_the_next_action() {
    for focus_save in [false, true] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").right_center());
        if focus_save {
            test_ui::press(&mut raw, Key::Tab);
        }
        form.draw(take(&mut raw.events));
        raw.events.push(Event::Text("3".into()));
        test_ui::click(&mut raw, test_ui::text_rect(&out, "1m").center());
        if focus_save {
            test_ui::press(&mut raw, Key::Enter);
            form.draw(raw.events);
            assert!(form.store.writes.borrow().is_empty());
        } else {
            test_ui::click(&mut raw, test_ui::text_rect(&out, "Save").center());
            form.frame(raw, |saved| assert_eq!(saved, Some(Ok(()))));
            assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 60)]);
        }
        assert_eq!(form.auth.signer_minutes.complete(), Ok("1"));
    }
}

#[test]
fn a_new_click_after_save_can_edit_the_replacement_before_resubmitting() {
    for split in [false, true] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        let save = test_ui::text_rect(&out, "Save").center();
        let saved = |saved| assert_eq!(saved, Some(Ok(())));
        test_ui::click(&mut raw, save);
        form.frame(take(&mut raw), saved);
        assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 5280)]);

        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").right_center());
        test_ui::press(&mut raw, Key::Backspace);
        test_ui::pointer_down(&mut raw, save);
        if split {
            form.frame(take(&mut raw), |result| assert_eq!(result, None));
        }
        test_ui::pointer_up(&mut raw, save);
        test_ui::click(&mut raw, test_ui::text_rect(&out, "1m").center());
        form.frame(raw, saved);
        assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 480)]);
        assert_eq!(form.auth.signer_minutes.complete(), Ok("1"));
    }
}
