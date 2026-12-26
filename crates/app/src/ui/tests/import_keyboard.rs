use super::import_phrase::*;
use super::*;

#[test]
fn passphrase_edits_reject_overflow_until_corrected_to_the_byte_limit() {
    let warning = "Use at most 4096 bytes per passphrase field.";
    let ascii = "a".repeat(4096);
    let multibyte = format!(" {} ", "é".repeat(2047));
    for setup in [WalletSetup::Import, WalletSetup::Create] {
        for (prefix, suffixes, ime) in [
            (&ascii, ['x', 'y'], false),
            (&ascii, ['x', 'y'], true),
            (&multibyte, ['x', 'x'], false),
        ] {
            let (mut app, ctx) = import_app();
            app.setup = setup;
            import_frame(&mut app, &ctx, screen());
            for (id, suffix) in passphrase::PASSPHRASE_IDS.into_iter().zip(suffixes) {
                ctx.memory_mut(|m| m.request_focus(Id::new(id)));
                let mut input = screen();
                let value = format!("{prefix}{suffix}");
                if ime {
                    use egui::ImeEvent;
                    input.events.extend([
                        Event::Ime(ImeEvent::Enabled),
                        Event::Ime(ImeEvent::Preedit("a".into())),
                        Event::Ime(ImeEvent::Commit(value)),
                    ]);
                } else {
                    input.events.push(Event::Text(value));
                }
                import_frame(&mut app, &ctx, input);
            }
            assert!(
                app.import.passphrase.validated().is_err(),
                "{setup:?} IME={ime}"
            );
            test_ui::text_rect(&import_frame(&mut app, &ctx, screen()), warning);
            for id in passphrase::PASSPHRASE_IDS {
                ctx.memory_mut(|m| m.request_focus(Id::new(id)));
                import_frame(
                    &mut app,
                    &ctx,
                    key_input(egui::Key::Backspace, egui::Modifiers::NONE),
                );
            }
            let out = import_frame(&mut app, &ctx, screen());
            assert!(!labels(&out).any(|s| s == warning));
            assert!(labels(&out).any(|s| s.contains("Spaces count.")));
            let corrected = app.import.passphrase.validated();
            assert!(corrected.is_ok_and(|value| value == prefix));
        }
    }
}

#[test]
fn import_click_then_paste_uses_the_new_field_and_keeps_password_masked() {
    let (mut app, ctx) = import_app();
    app.import.mnemonic.visible_until = Some(Instant::now() + Duration::from_secs(60));
    let out = import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, "Passphrase (optional)").left_bottom() + egui::vec2(50.0, 20.0),
    );
    queue_paste(&mut app, "coffee");
    let out = import_frame(&mut app, &ctx, click);
    assert_eq!(app.import.passphrase.values()[0], "coffee");
    assert!(app.import.mnemonic.words[0].is_empty());
    assert!(!labels(&out).any(|s| s.contains("coffee")));
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, "01").center() + egui::vec2(35.0, 0.0),
    );
    queue_paste(&mut app, "test");
    import_frame(&mut app, &ctx, click);
    let mut space = screen();
    space.events.push(Event::Text(" ".into()));
    import_frame(&mut app, &ctx, space);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "test");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
    assert_eq!(app.import.passphrase.values()[0], "coffee");
}

#[test]
fn tab_before_paste_selects_the_next_field_even_across_frames() {
    for split in [false, true] {
        let (mut app, ctx) = import_app();
        import_frame(&mut app, &ctx, screen());
        ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
        for (modifiers, value, target) in [
            (egui::Modifiers::NONE, "second", "repeat-passphrase"),
            (egui::Modifiers::SHIFT, "first", "passphrase"),
        ] {
            let mut input = key_input(egui::Key::Tab, modifiers);
            if split {
                import_frame(&mut app, &ctx, input);
                input = screen();
            }
            queue_paste(&mut app, value);
            import_frame(&mut app, &ctx, input);
            assert_eq!(ctx.memory(egui::Memory::focused), Some(Id::new(target)));
        }
        assert_eq!(app.import.passphrase.values()[0], "first");
        assert_eq!(app.import.passphrase.values()[1], "second");
    }
}

#[test]
fn import_select_all_paste_then_tab_preserves_order() {
    let (mut app, ctx) = import_app();
    type_passphrases(&mut app, &ctx, ["old", ""]);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    let mut input = select_all_input();
    queue_paste(&mut app, "replacement");
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut input, egui::Key::Tab);
    import_frame(&mut app, &ctx, input);
    import_frame(&mut app, &ctx, screen());
    assert_eq!(app.import.passphrase.values()[0], "replacement");
    assert_eq!(app.import.passphrase.values()[1], "");
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(Id::new("repeat-passphrase"))
    );
}

#[test]
fn tab_separates_pastes_in_the_same_frame() {
    for paste_again in [false, true] {
        let (mut app, ctx) = import_app();
        import_frame(&mut app, &ctx, screen());
        ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
        import_frame(&mut app, &ctx, screen());
        queue_paste(&mut app, "fixture");
        assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
        if paste_again {
            assert!(app.clipboard_gate.simulate_command_key("v", 9));
        }
        let mut tab = screen();
        test_ui::press(&mut tab, egui::Key::Tab);
        import_frame(&mut app, &ctx, tab);
        assert_eq!(app.import.passphrase.values()[0], "fixture");
        assert_eq!(
            app.import.passphrase.values()[1],
            if paste_again { "fixture" } else { "" }
        );
        assert_eq!(
            ctx.memory(egui::Memory::focused),
            Some(Id::new("repeat-passphrase"))
        );
    }
}

#[test]
fn import_command_v_only_pastes_into_the_focused_secret() {
    let (mut app, ctx) = import_app();
    let draw = |app: &mut WalletApp, focused| {
        let mut raw = test_ui::screen(440.0, 480.0);
        raw.focused = focused;
        import_frame(app, &ctx, raw);
    };
    draw(&mut app, true);
    let paste = |app: &mut WalletApp, id, focused| {
        ctx.memory_mut(|m| m.request_focus(id));
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        draw(app, focused);
        assert!(app.clipboard_gate.take_pastes(0).next().is_none());
    };
    app.clipboard.copy("fixture").unwrap();
    paste(&mut app, Id::new("wallet-search"), true);
    paste(&mut app, ImportPhrase::id(0), false);
    assert!(app.import.mnemonic.words[0].is_empty());
    paste(&mut app, ImportPhrase::id(0), true);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "fixture");
    let passphrase = "  测试 passphrase  ";
    app.clipboard.copy(passphrase).unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.import.passphrase.values()[0], passphrase);
    assert_eq!(app.import.passphrase.values()[1], "");
    paste(&mut app, Id::new("repeat-passphrase"), true);
    assert_eq!(app.import.passphrase.values()[1], passphrase);
    let id = Id::new("repeat-passphrase");
    let mut state = TextEdit::load_state(&ctx, id).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(2),
            egui::text::CCursor::new(4),
        )));
    state.store(&ctx, id);
    app.clipboard.copy("new").unwrap();
    paste(&mut app, Id::new("repeat-passphrase"), true);
    assert_eq!(app.import.passphrase.values()[1], "  new passphrase  ");
    for (key, code) in [("c", 8), ("x", 7)] {
        assert!(app.clipboard_gate.simulate_command_key(key, code));
        assert!(app.clipboard_gate.take_pastes(0).next().is_none());
    }
    app.clipboard.copy("invalid\npassphrase").unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.import.passphrase.values()[0], passphrase);
    let out = import_frame(&mut app, &ctx, screen());
    assert_eq!(passphrase_errors(&out), [true, false]);
    app.clipboard.copy(&"a".repeat(4096)).unwrap();
    paste(&mut app, ImportPhrase::id(0), true);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "fixture");
    app.setup = WalletSetup::Create;
    app.clipboard.copy("blocked").unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.import.passphrase.values()[0], passphrase);
}

#[test]
fn fast_typing_splits_words_and_paste_replaces_only_the_focused_word() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "01");
    let mut input = screen();
    input.events = ["test", " ", "j"].map(|s| Event::Text(s.into())).into();
    import_frame(&mut app, &ctx, input);
    assert_eq!(app.import.mnemonic.words[1].as_str(), "j");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));

    let mut more = screen();
    more.events.push(Event::Text("unk test ".into()));
    import_frame(&mut app, &ctx, more);
    assert_eq!(app.import.mnemonic.words[1].as_str(), "junk");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(3)));

    click_label(&mut app, &ctx, "02");
    queue_paste(&mut app, "coffee");
    import_frame(&mut app, &ctx, screen());
    let words = &app.import.mnemonic.words;
    assert_eq!(words[0].as_str(), "test");
    assert_eq!(words[1].as_str(), "coffee");
    assert_eq!(words[2].as_str(), "test");
    assert_eq!(app.import.phrase().err(), Some(WalletError::Mnemonic));
}
