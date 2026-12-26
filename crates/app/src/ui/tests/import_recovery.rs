use super::import_form::*;
use super::*;

#[test]
fn back_to_details_keeps_only_the_no_passphrase_choice_until_a_new_import() {
    let mut app = test_app();
    app.start_wallet_setup(WalletSetup::Import);
    app.name = "demo".into();
    app.stage = Stage::Secrets;
    app.no_passphrase = true;
    app.import
        .paste_phrase(0, Some(&"abstract ".repeat(24)))
        .unwrap();
    app.import.paste_phrase(0, None).unwrap_err();
    *app.passphrase = "fixture".into();
    *app.repeated_passphrase = "fixture".into();
    app.navigate_back();
    assert_eq!(app.stage, Stage::Details);
    assert_eq!(app.name, "demo");
    assert!(app.no_passphrase);
    assert!(app.passphrase.is_empty() && app.repeated_passphrase.is_empty());
    assert_eq!(app.import.mnemonic.words.len(), 12);
    assert!(app.import.mnemonic.words.iter().all(|word| word.is_empty()));
    assert!(!app.import_blocked());
    let ctx = test_ui::context();
    let mut input = test_ui::screen(460., 670.);
    let out = test_ui::panel(&ctx, input.clone(), |ui| app.show_details(ui));
    test_ui::click(&mut input, test_ui::text_rect(&out, "Continue").center());
    test_ui::panel(&ctx, input, |ui| app.show_details(ui));
    assert_eq!(app.stage, Stage::Secrets);
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    assert_eq!(app.prepare_wallet().unwrap().passphrase, "");
    app.start_wallet_setup(WalletSetup::Import);
    assert!(!app.no_passphrase);
}

#[test]
fn failed_phrase_replacement_blocks_import_even_after_pasting_passphrases() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.name = "demo".into();
    let screen = || test_ui::screen(460.0, 660.0);
    import_frame(&mut app, &ctx, screen());
    let paste = |app: &mut WalletApp, id, text: &str| {
        ctx.memory_mut(|m| m.request_focus(id));
        app.clipboard.copy(text).unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        import_frame(app, &ctx, screen())
    };
    paste(&mut app, ImportPhrase::id(0), WORDS);
    app.no_passphrase = true;
    app.prepare_wallet().unwrap();
    paste(&mut app, ImportPhrase::id(0), &"abandon ".repeat(11));
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    app.no_passphrase = false;
    paste(&mut app, Id::new("passphrase"), "fixture");
    let out = paste(&mut app, Id::new("repeat-passphrase"), "fixture");
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    assert!(out.shapes.iter().any(
        |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
    ));
    paste(&mut app, ImportPhrase::id(0), "test");
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    let mut edit = screen();
    test_ui::press(&mut edit, egui::Key::Backspace);
    import_frame(&mut app, &ctx, edit);
    assert!(app.import.ready().is_ok());
    paste(&mut app, ImportPhrase::id(0), "wrong length");
    assert!(app.import_blocked());
    paste(&mut app, ImportPhrase::id(0), WORDS);
    app.prepare_wallet().unwrap();
}

#[test]
fn import_failed_passwords_require_independent_correction_even_after_seed_paste() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.name = "demo".into();
    let screen = || test_ui::screen(460.0, 670.0);
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    *app.passphrase = "old".into();
    *app.repeated_passphrase = "old".into();
    import_frame(&mut app, &ctx, screen());
    let paste = |app: &mut WalletApp, id, text: &str, input| {
        ctx.memory_mut(|m| m.request_focus(id));
        app.clipboard.copy(text).unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        import_frame(app, &ctx, input)
    };
    for id in phrase::PASSPHRASE_IDS {
        paste(&mut app, Id::new(id), "bad\n", select_all_input());
    }
    let out = paste(&mut app, ImportPhrase::id(0), WORDS, screen());
    assert_eq!(out.shapes.iter().filter(
        |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
    ).count(), 2);
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    paste(&mut app, Id::new("passphrase"), "old", select_all_input());
    assert_eq!(app.import.failed_passphrases(), [false, true]);
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    for id in phrase::PASSPHRASE_IDS {
        paste(&mut app, Id::new(id), "新 pass", select_all_input());
    }
    assert_eq!(app.prepare_wallet().unwrap().passphrase, "新 pass");
}

#[test]
fn import_noop_backspace_keeps_failed_passphrase_blocked() {
    for (index, field) in phrase::PASSPHRASE_IDS.into_iter().enumerate() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        app.name = "demo".into();
        app.import.paste_phrase(0, Some(WORDS)).unwrap();
        *app.passphrase = "old".into();
        *app.repeated_passphrase = "old".into();
        let screen = || test_ui::screen(460.0, 670.0);
        import_frame(&mut app, &ctx, screen());
        ctx.memory_mut(|m| m.request_focus(Id::new(field)));
        app.clipboard.copy("invalid\n").unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        import_frame(&mut app, &ctx, screen());
        assert!(app.import.failed_passphrases()[index]);
        let mut home = screen();
        test_ui::press(&mut home, egui::Key::Home);
        import_frame(&mut app, &ctx, home);
        let mut backspace = screen();
        test_ui::press(&mut backspace, egui::Key::Backspace);
        let output = import_frame(&mut app, &ctx, backspace);
        assert_eq!(app.passphrase.as_str(), "old");
        assert_eq!(app.repeated_passphrase.as_str(), "old");
        assert!(app.import_blocked());
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        assert!(output.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
        ));
        let mut edit = screen();
        edit.events.push(Event::Text("x".into()));
        import_frame(&mut app, &ctx, edit);
        assert!(!app.import_blocked());
    }
}

#[test]
fn retyping_the_same_password_does_not_clear_a_failed_paste() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    *app.passphrase = "old".into();
    let screen = || test_ui::screen(460., 670.);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    app.clipboard.copy("invalid\n").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    import_frame(&mut app, &ctx, screen());
    assert!(app.import_blocked());

    let mut input = select_all_input();
    input.events.push(Event::Text("old".into()));
    import_frame(&mut app, &ctx, input);
    assert_eq!(app.passphrase.as_str(), "old");
    assert!(app.import_blocked());

    app.clipboard.copy("old").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    import_frame(&mut app, &ctx, select_all_input());
    assert_eq!(app.passphrase.as_str(), "old");
    assert!(!app.import_blocked());
}

#[test]
fn no_passphrase_only_clears_password_failures_when_both_fields_are_empty() {
    for (first, second) in [("", ""), ("old", ""), ("", "old"), ("old", "old")] {
        let mut app = test_app();
        app.stage = Stage::Secrets;
        *app.passphrase = first.into();
        *app.repeated_passphrase = second.into();
        for i in 0..2 {
            app.import
                .record_passphrase_paste(i, Err(WalletError::Input));
        }
        app.import.paste_phrase(0, None).unwrap_err();
        let ctx = test_ui::context();
        let screen = || test_ui::screen(460., 740.);
        let out = import_frame(&mut app, &ctx, screen());
        let mut click = screen();
        test_ui::click(
            &mut click,
            test_ui::text_rect(&out, "No passphrase").center(),
        );
        import_frame(&mut app, &ctx, click);
        assert!(app.no_passphrase);
        let blocked = !first.is_empty() || !second.is_empty();
        assert_eq!(app.import.failed_passphrases(), [blocked; 2]);
        for i in 0..2 {
            app.import.record_passphrase_paste(i, Ok(()));
        }
        assert_eq!(app.import.ready().err(), Some(WalletError::Mnemonic));
    }
}

#[test]
fn pending_input_blocks_prepare_at_every_stage_only_for_import() {
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.name = "demo".into();
    app.no_passphrase = true;
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    let ctx = test_ui::context();
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));

    let mut before = egui::RawInput::default();
    test_ui::press(&mut before, egui::Key::Tab);
    let mut after = select_all_input();
    test_ui::press(&mut after, egui::Key::Tab);
    let mut pending = egui::RawInput::default();
    test_ui::click(&mut pending, egui::Pos2::ZERO);
    test_ui::click(&mut pending, egui::Pos2::ZERO);

    for mut input in [before, after, pending] {
        app.order_import_events(&ctx, &mut input);
        assert!(app.import_blocked());
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        let mut blurred = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        app.order_import_events(&ctx, &mut blurred);
        assert!(!app.import_blocked());
    }
    app.prepare_wallet().unwrap();
    app.import.paste_phrase(0, None).unwrap_err();
    app.no_passphrase = false;
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    app.no_passphrase = true;
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));

    let mut input = select_all_input();
    test_ui::press(&mut input, egui::Key::Tab);
    app.order_import_events(&ctx, &mut input);
    assert!(app.import.has_pending_input());
    for i in 0..2 {
        app.import
            .record_passphrase_paste(i, Err(WalletError::Input));
    }
    app.setup = WalletSetup::Create;
    assert!(!app.import_blocked());
    assert!(app.prepare_wallet().is_ok());
    app.wipe_draft();
    app.setup = WalletSetup::Import;
    assert!(!app.import_blocked());
}
