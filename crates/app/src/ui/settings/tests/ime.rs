use super::*;

#[test]
fn reverse_selection_must_not_save_the_ime_candidate_after_a_long_commit() {
    for focus_with_preedit in [false, true] {
        let (mut form, initial) = minute_form();
        let mut focus = RawInput::default();
        test_ui::click(
            &mut focus,
            test_ui::text_rect(&initial, "88").right_center(),
        );
        if !focus_with_preedit {
            form.draw(take(&mut focus.events));
        }
        focus.events.extend([
            test_ui::key_event(Key::ArrowLeft, Modifiers::SHIFT),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("15".into())),
        ]);
        form.draw(focus.events);
        form.draw([
            Event::Ime(ImeEvent::Disabled),
            Event::Ime(ImeEvent::Commit("5".repeat(64 * 1024))),
            Event::Ime(ImeEvent::Disabled),
        ]);
        form.draw([test_ui::key_event(Key::Backspace, Modifiers::NONE)]);
        assert!(form.auth.save(&form.store).is_err());
        // Cancelling a candidate over a full selection is not a replacement.
        form.draw([
            test_ui::key_event(Key::A, Modifiers::COMMAND),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("3".into())),
            Event::Ime(ImeEvent::Disabled),
        ]);
        assert!(form.auth.save(&form.store).is_err());
        assert!(form.store.writes.borrow().is_empty());
    }
}

#[test]
fn ime_can_commit_a_short_duration_after_a_long_candidate() {
    let mut store = Store::new();
    store.signer = Ok(60);
    let mut form = Form::open(store);
    let initial = form.draw([]);
    let mut focus = RawInput::default();
    test_ui::click(&mut focus, test_ui::text_rect(&initial, "1").right_center());
    form.draw(focus.events);
    form.draw([
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("a".repeat(1024))),
    ]);
    assert_eq!(form.auth.signer_minutes.complete(), Ok("1"));
    let commit = vec![
        Event::Ime(ImeEvent::Commit("5".into())),
        Event::Ime(ImeEvent::Disabled),
    ];
    form.draw(commit.clone());
    form.ctx.input(|input| assert_eq!(input.events, commit));
    assert_eq!(form.auth.save(&form.store), Ok(()));
    assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 900)]);
}

#[test]
fn duration_composition_keeps_its_selection_when_the_other_row_gets_focus() {
    for (from, to, node, signer) in [("77", "88", 15, 885), ("88", "77", 775, 15)] {
        for split in [false, true] {
            let (mut form, out) = minute_form();
            let mut input = RawInput {
                predicted_dt: 1.,
                ..Default::default()
            };
            test_ui::click(&mut input, test_ui::text_rect(&out, from).right_center());
            form.draw(take(&mut input.events));
            input.events.extend([
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("candidate".into())),
            ]);
            if split {
                form.draw(take(&mut input.events));
            }
            test_ui::click(&mut input, test_ui::text_rect(&out, to).right_center());
            if split {
                form.draw(take(&mut input.events));
            }
            input.events.extend([
                Event::Ime(ImeEvent::Disabled),
                Event::Ime(ImeEvent::Commit("15".into())),
                Event::Text("5".into()),
            ]);
            test_ui::click(&mut input, test_ui::text_rect(&out, "Save").center());
            form.frame(input, |saved| assert_eq!(saved, Some(Ok(()))));
            assert_eq!(
                form.store.writes.take(),
                [("node", node * 60), ("signer", signer * 60)]
            );
        }
    }
}

#[test]
fn delayed_duration_commit_uses_the_initial_selection_only_on_the_original_draft() {
    for reload in [false, true] {
        let (mut form, out) = minute_form();
        let click = |form: &mut Form, label| {
            let mut input = RawInput::default();
            test_ui::click(&mut input, test_ui::text_rect(&out, label).right_center());
            form.draw(input.events);
        };
        click(&mut form, "77");
        form.draw([
            test_ui::key_event(Key::ArrowLeft, Modifiers::SHIFT),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("candidate".into())),
        ]);
        click(&mut form, "88");
        if reload {
            form.auth.open(&form.store);
            form.draw([]);
        }
        click(&mut form, "77");
        form.draw([Event::Ime(ImeEvent::Commit("3".into()))]);
        form.auth.save(&form.store).unwrap();
        let expected = if reload { 77 } else { 73 };
        assert_eq!(
            form.store.writes.take(),
            [("node", expected * 60), ("signer", 5280)]
        );
    }
}

#[test]
fn a_keyboard_preset_drops_only_the_previous_drafts_composition() {
    for fresh in [false, true] {
        let (mut form, out) = minute_form();
        let mut raw = RawInput::default();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "88").right_center());
        form.draw(take(&mut raw.events));
        raw.events.extend([
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("old".into())),
            test_ui::key_event(Key::Tab, Modifiers::SHIFT),
        ]);
        test_ui::press(&mut raw, Key::Enter); // replace the draft with 5m
        test_ui::press(&mut raw, Key::Tab);
        raw.events
            .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
        if fresh {
            raw.events.extend([
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("new".into())),
            ]);
        }
        raw.events.extend([
            Event::Ime(ImeEvent::Disabled),
            Event::Ime(ImeEvent::Commit("3".into())),
        ]);
        form.draw(raw.events);
        assert_eq!(
            form.auth.signer_minutes.complete(),
            Ok(if fresh { "3" } else { "5" })
        );
    }
}

#[test]
fn returning_after_save_keeps_only_the_surviving_drafts_composition() {
    for (field, target, expected) in [("77", "88", "15"), ("88", "77", "77")] {
        for delayed in [false, true] {
            let (mut form, out) = minute_form();
            let mut input = RawInput::default();
            test_ui::click(&mut input, test_ui::text_rect(&out, field).right_center());
            form.draw(take(&mut input.events));
            input.events.extend([
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("candidate".into())),
            ]);
            if !delayed {
                input.events.push(Event::Ime(ImeEvent::Disabled));
            }
            test_ui::click(&mut input, test_ui::text_rect(&out, "Save").center());
            test_ui::click(&mut input, test_ui::text_rect(&out, target).right_center());
            let commit = Event::Ime(ImeEvent::Commit("15".into()));
            if !delayed {
                input.events.push(commit.clone());
            }
            form.frame(input, |saved| assert_eq!(saved, Some(Ok(()))));
            if delayed {
                form.draw([commit]);
            }
            assert_eq!(form.store.writes.take(), [("node", 4620), ("signer", 5280)]);
            assert_eq!(
                form.auth.node_minutes.complete(),
                Ok(expected),
                "{field} {delayed}"
            );
            assert_eq!(
                form.auth.signer_minutes.complete(),
                Ok("88"),
                "{field} {delayed}"
            );
        }
    }
}
