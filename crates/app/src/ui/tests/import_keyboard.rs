use super::import_phrase::*;
use super::*;
use egui::ImeEvent;

fn preedit(text: &str) -> [Event; 2] {
    [
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit(text.into())),
    ]
}

fn commit(text: impl Into<String>) -> [Event; 2] {
    [
        Event::Ime(ImeEvent::Commit(text.into())),
        Event::Ime(ImeEvent::Disabled),
    ]
}

fn secret_text(value: String, ime: bool) -> egui::RawInput {
    let mut input = screen();
    if ime {
        input.events.extend(preedit("a"));
        input.events.push(Event::Ime(ImeEvent::Commit(value)));
    } else {
        input.events.push(Event::Text(value));
    }
    input
}

#[test]
fn passphrase_edits_reject_overflow_until_corrected_to_the_byte_limit() {
    let warning = "Use at most 4096 bytes per passphrase field.";
    let ascii = "a".repeat(4096);
    let multibyte = format!(" {} ", "é".repeat(2047));
    for setup in [WalletSetup::Import, WalletSetup::Create] {
        for (prefix, suffixes, ime) in [
            (&ascii, ["x", "y"], false),
            (&ascii, ["x", "y"], true),
            (&ascii, ["xy", "zw"], false),
            (&ascii, ["xy", "xy"], true),
            (&multibyte, ["x", "x"], false),
            (&multibyte, ["𠮷", "𠮷"], true),
        ] {
            let (mut app, ctx) = import_app();
            app.setup = setup;
            import_frame(&mut app, &ctx, screen());
            for (id, suffix) in passphrase::PASSPHRASE_IDS.into_iter().zip(suffixes) {
                ctx.memory_mut(|m| m.request_focus(Id::new(id)));
                let mut input = secret_text(format!("{prefix}{suffix}"), ime);
                if suffix.chars().count() > 1 {
                    test_ui::press(&mut input, egui::Key::Backspace);
                }
                import_frame(&mut app, &ctx, input);
            }
            for (value, suffix) in app.import.passphrase.values().into_iter().zip(suffixes) {
                assert_eq!(
                    value.len(),
                    4096 + suffix.chars().next().unwrap().len_utf8()
                );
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
fn ime_commit_after_click_or_reverse_selection_never_submits_the_candidate() {
    let prefix = "z".repeat(4096);
    for (click, initial) in [(true, "b"), (true, ""), (false, "b")] {
        for (suffix, split) in [("x", true), ("𠮷", false), ("", true), ("", false)] {
            let (mut app, ctx) = import_app();
            type_passphrases(&mut app, &ctx, [initial; 2]);
            for (i, id) in passphrase::PASSPHRASE_IDS.into_iter().enumerate() {
                let mut input = screen();
                if click {
                    let out = import_frame(&mut app, &ctx, screen());
                    let label = ["Passphrase (optional)", "Confirm passphrase"][i];
                    let pos = test_ui::text_rect(&out, label).left_bottom();
                    test_ui::click(&mut input, pos + egui::vec2(50.0, 20.0));
                    if !initial.is_empty() {
                        input.events.extend(select_all_input().events);
                    }
                } else {
                    ctx.memory_mut(|m| m.request_focus(Id::new(id)));
                    input = key_input(egui::Key::ArrowLeft, egui::Modifiers::SHIFT);
                }
                input.events.extend(preedit("a"));
                if split {
                    let composing = import_frame(&mut app, &ctx, input);
                    assert!(composing.platform_output.ime.is_some());
                    assert_eq!(app.import.passphrase.values()[i], initial);
                    input = screen();
                } else {
                    // AppKit may send Disabled immediately before the commit.
                    input.events.push(Event::Ime(ImeEvent::Disabled));
                }
                input.events.extend(commit(format!("{prefix}{suffix}")));
                import_frame(&mut app, &ctx, input);
                let value = app.import.passphrase.values()[i];
                assert_eq!(value.len(), 4096 + suffix.len());
                assert_eq!(value.strip_prefix(&prefix), Some(suffix));
                assert!(ctx.input(|state| state.events.iter().any(|event| {
                    matches!(event, Event::Ime(ImeEvent::Commit(text)) if text.strip_prefix(&prefix) == Some(suffix))
                })));
            }
            let result = app.import.passphrase.validated();
            if suffix.is_empty() {
                assert!(result.is_ok_and(|value| value == prefix), "click={click}");
            } else {
                assert!(result.is_err(), "click={click}");
            }
        }
    }
}

#[test]
fn long_ime_preedit_can_commit_a_passphrase_at_the_byte_limit() {
    let (mut app, ctx) = import_app();
    let prefix = "a".repeat(4093);
    type_passphrases(&mut app, &ctx, [&prefix; 2]);
    for (id, split) in passphrase::PASSPHRASE_IDS.into_iter().zip([true, false]) {
        ctx.memory_mut(|m| m.request_focus(Id::new(id)));
        let mut input = screen();
        input.events.extend(preedit("zhongguo"));
        if split {
            import_frame(&mut app, &ctx, input);
            input = screen();
        }
        input.events.extend(commit("中"));
        import_frame(&mut app, &ctx, input);
    }
    let result = app.import.passphrase.validated();
    assert!(result.is_ok_and(|value| value == format!("{prefix}中")));
}

#[test]
fn incomplete_passphrases_require_clearing_or_full_replacement() {
    let (mut app, ctx) = import_app();
    let prefix = "a".repeat(4096);
    type_passphrases(&mut app, &ctx, [&prefix; 2]);
    for (id, ime) in passphrase::PASSPHRASE_IDS.into_iter().zip([true, false]) {
        ctx.memory_mut(|m| m.request_focus(Id::new(id)));
        let input = secret_text("界".repeat(10000), ime);
        import_frame(&mut app, &ctx, input);
        let mut edit = screen();
        test_ui::press(&mut edit, egui::Key::Backspace);
        if ime {
            // Ignoring a long candidate must not undo an earlier lost suffix.
            edit.events.extend(preedit("zhongguo"));
            edit.events.extend(commit("中"));
            test_ui::press(&mut edit, egui::Key::Backspace);
        }
        let out = import_frame(&mut app, &ctx, edit);
        assert!(app.import.passphrase.validated().is_err());
        assert!(labels(&out).any(|s| s.contains("Clear or replace")));
        let mut undo = key_input(egui::Key::Z, egui::Modifiers::COMMAND);
        undo.events.insert(0, Event::Text("x".into()));
        let out = import_frame(&mut app, &ctx, undo);
        assert!(app.import.passphrase.validated().is_err());
        assert!(labels(&out).any(|s| s.contains("Clear or replace")));
    }
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    queue_paste(&mut app, "replacement");
    import_frame(&mut app, &ctx, select_all_input());
    ctx.memory_mut(|m| m.request_focus(Id::new("repeat-passphrase")));
    let mut replace = select_all_input();
    replace.events.push(Event::Text("replacement".into()));
    import_frame(&mut app, &ctx, replace);
    let corrected = app.import.passphrase.validated();
    assert!(corrected.is_ok_and(|value| value == "replacement"));
}

#[test]
fn passphrase_paste_checks_the_byte_count_after_replacing_the_selection() {
    let (mut app, ctx) = import_app();
    let original = "a".repeat(4095);
    let corrected = format!("{}é", "a".repeat(4094));
    type_passphrases(&mut app, &ctx, [&original, &corrected]);
    let id = Id::new("passphrase");
    ctx.memory_mut(|m| m.request_focus(id));
    queue_paste(&mut app, "é");
    let out = import_frame(&mut app, &ctx, screen());
    assert_eq!(passphrase_errors(&out), [true, false]);
    assert!(app.import.ready().is_err());
    let [first, _] = app.import.passphrase.values();
    assert!(first.eq(&original));

    let select_last = key_input(egui::Key::ArrowLeft, egui::Modifiers::SHIFT);
    import_frame(&mut app, &ctx, select_last);
    queue_paste(&mut app, "é");
    let out = import_frame(&mut app, &ctx, screen());
    assert_eq!(passphrase_errors(&out), [false; 2]);
    let result = app.import.passphrase.validated();
    assert!(result.is_ok_and(|value| value == corrected));
}

#[test]
fn import_click_then_paste_uses_the_new_field_and_keeps_password_masked() {
    let (mut app, ctx) = import_app();
    app.import
        .mnemonic
        .reveal_until(Instant::now() + Duration::from_secs(60));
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
    assert!(app.import.mnemonic.words()[0].is_empty());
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
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "test");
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
    assert!(app.import.mnemonic.words()[0].is_empty());
    paste(&mut app, ImportPhrase::id(0), true);
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "fixture");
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
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "fixture");
    app.setup = WalletSetup::Create;
    app.clipboard.copy("blocked").unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.import.passphrase.values()[0], passphrase);
}

fn phrase_paste_warning(out: &egui::FullOutput) -> bool {
    labels(out).any(|label| label.starts_with("Paste failed. Paste the full phrase"))
}

#[test]
fn typing_the_next_word_clears_a_failed_paste_across_frame_boundaries() {
    for (split, last) in [(true, "junk"), (false, "junk"), (false, "junk ")] {
        let (mut app, ctx) = import_app();
        click_label(&mut app, &ctx, "01");
        let prefix = WORDS.strip_suffix(" junk").unwrap();
        import_frame(&mut app, &ctx, secret_text(prefix.into(), false));
        app.import.mnemonic.paste(10, None).unwrap_err();
        let failed = import_frame(&mut app, &ctx, screen());
        assert!(phrase_paste_warning(&failed));
        assert_eq!(app.import.ready(), Err(WalletError::Mnemonic));

        let mut input = secret_text(" ".into(), false);
        if split {
            let out = import_frame(&mut app, &ctx, input);
            assert_eq!(
                ctx.memory(egui::Memory::focused),
                Some(ImportPhrase::id(11))
            );
            assert!(phrase_paste_warning(&out));
            assert_eq!(app.import.ready(), Err(WalletError::Mnemonic));
            input = screen();
        }
        input.events.push(Event::Text(last.into()));
        let out = import_frame(&mut app, &ctx, input);
        assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), WORDS);
        assert!(!phrase_paste_warning(&out));
        assert_eq!(app.import.ready(), Ok(()));
    }
}

#[test]
fn filling_multiple_words_keeps_an_independent_passphrase_error() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "01");
    import_frame(&mut app, &ctx, secret_text("test".into(), false));
    app.import.mnemonic.paste(0, None).unwrap_err();
    app.import.passphrase.paste(&ctx, 0, None);

    let out = import_frame(&mut app, &ctx, secret_text(" test junk".into(), false));
    assert_eq!(app.import.mnemonic.words()[2].as_str(), "junk");
    assert!(!phrase_paste_warning(&out));
    assert_eq!(passphrase_errors(&out), [true, false]);
    assert_eq!(app.import.ready(), Err(WalletError::Input));
}

#[test]
fn fast_typing_splits_words_and_paste_replaces_only_the_focused_word() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "01");
    let mut input = screen();
    input.events = ["test", " ", "j"].map(|s| Event::Text(s.into())).into();
    import_frame(&mut app, &ctx, input);
    assert_eq!(app.import.mnemonic.words()[1].as_str(), "j");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));

    let mut more = screen();
    more.events.push(Event::Text("unk test ".into()));
    import_frame(&mut app, &ctx, more);
    assert_eq!(app.import.mnemonic.words()[1].as_str(), "junk");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(3)));

    click_label(&mut app, &ctx, "02");
    queue_paste(&mut app, "coffee");
    import_frame(&mut app, &ctx, screen());
    let words = app.import.mnemonic.words();
    assert_eq!(words[0].as_str(), "test");
    assert_eq!(words[1].as_str(), "coffee");
    assert_eq!(words[2].as_str(), "test");
    assert_eq!(app.import.phrase().err(), Some(WalletError::Mnemonic));
}
