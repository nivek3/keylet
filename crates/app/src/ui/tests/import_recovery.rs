use super::import_phrase::*;
use super::*;

#[test]
fn back_to_details_keeps_only_the_no_passphrase_choice_until_a_new_import() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "No passphrase");
    app.import
        .mnemonic
        .paste(0, Some(&"abstract ".repeat(24)))
        .unwrap();
    app.import.mnemonic.paste(0, None).unwrap_err();
    type_passphrases(&mut app, &ctx, ["fixture"; 2]);
    queue_paste(&mut app, "invalid\n");
    import_frame(&mut app, &ctx, screen());
    assert_eq!(app.import.ready().err(), Some(WalletError::Input));
    queue_paste(&mut app, "pending");
    eframe::App::raw_input_hook(&mut app, &ctx, &mut screen());
    assert!(app.import.has_pending_input());
    app.navigate_back(Stage::Details);
    assert_eq!(app.stage, Stage::Details);
    assert_eq!(app.name.complete().unwrap(), "demo");
    assert_eq!(app.import.passphrase.validated(), Ok(""));
    assert_eq!(app.import.passphrase.values(), ["", ""]);
    assert_eq!(app.import.mnemonic.word_count(), 12);
    assert!(app.import.mnemonic.words().iter().all(|w| w.is_empty()));
    assert!(!app.import_blocked());
    let mut input = test_ui::screen(460., 670.);
    let out = test_ui::panel(&ctx, input.clone(), |ui| app.content(ui, &ctx, true));
    test_ui::click(&mut input, test_ui::text_rect(&out, "Continue").center());
    test_ui::panel(&ctx, input, |ui| app.content(ui, &ctx, true));
    assert_eq!(app.stage, Stage::Secrets);
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    assert_eq!(app.prepare_wallet().unwrap().passphrase, "");
    app.start_wallet_setup(WalletSetup::Import);
    assert_eq!(app.import.passphrase.validated(), Err(WalletError::Input));
}

#[test]
fn failed_phrase_replacement_blocks_import_even_after_pasting_passphrases() {
    let (mut app, ctx) = import_app();
    import_frame(&mut app, &ctx, screen());
    let paste = |app: &mut WalletApp, id, text: &str| {
        ctx.memory_mut(|m| m.request_focus(id));
        queue_paste(app, text);
        import_frame(app, &ctx, screen())
    };
    paste(&mut app, ImportPhrase::id(0), WORDS);
    click_label(&mut app, &ctx, "No passphrase");
    app.prepare_wallet().unwrap();
    paste(&mut app, ImportPhrase::id(0), &"abandon ".repeat(11));
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    click_label(&mut app, &ctx, "No passphrase");
    paste(&mut app, Id::new("passphrase"), "fixture");
    let out = paste(&mut app, Id::new("repeat-passphrase"), "fixture");
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    assert!(labels(&out).any(|s| s.contains("Paste failed")));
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

fn filled_import() -> (WalletApp, egui::Context) {
    let (mut app, ctx) = import_app();
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    type_passphrases(&mut app, &ctx, ["old"; 2]);
    (app, ctx)
}

#[test]
fn import_checks_supplied_identifiers_before_saving() {
    for (curve, expected, mismatch) in [
        (
            Curve::Secp256k1,
            "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266",
            WalletError::Address,
        ),
        (
            Curve::Ed25519,
            "0x0bf32b9f0db09672038fea36139b18f98a5f0149ef4ce0332e44b9a77e83c22d",
            WalletError::PublicKey,
        ),
    ] {
        let mut app = import_details(curve);
        app.stage = Stage::Secrets;
        click_label(&mut app, &test_ui::context(), "No passphrase");
        app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
        app.prepare_wallet().unwrap();
        assert_eq!(app.identifier, expected);
        app.expected = expected.into();
        app.prepare_wallet().unwrap();
        app.expected = format!("0x{}", "0".repeat(expected.len() - 2)).into();
        assert_eq!(app.prepare_wallet().err(), Some(mismatch));
    }
}

#[test]
fn expected_identifier_mismatch_allows_retry_without_reentering_secrets() {
    let (mut app, _ctx) = filled_import();
    app.expected = format!("0x{}", "00".repeat(20)).into();
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Address));
    app.expected = PublicInput::default();
    assert_eq!(app.prepare_wallet().unwrap().passphrase, "old");
}

#[test]
fn creation_clears_the_passphrase_editor_before_backup() {
    let mut app = test_app();
    let ctx = test_ui::context();
    app.start_wallet_setup(WalletSetup::Create);
    app.name = "demo".into();
    app.stage = Stage::Secrets;
    type_passphrases(&mut app, &ctx, ["fixture"; 2]);
    click_label(&mut app, &ctx, "Continue");
    assert_eq!(app.stage, Stage::Reveal);
    assert_eq!(app.import.passphrase.values(), ["", ""]);
    assert!(app.pending.is_some());
}

#[test]
fn import_failed_passwords_require_independent_correction_even_after_seed_paste() {
    let (mut app, ctx) = filled_import();
    let paste = |app: &mut WalletApp, id, text: &str, input| {
        ctx.memory_mut(|m| m.request_focus(id));
        queue_paste(app, text);
        import_frame(app, &ctx, input)
    };
    let overlong = format!("{}x", "é".repeat(2048));
    for (id, text) in passphrase::PASSPHRASE_IDS
        .into_iter()
        .zip(["bad\n", &overlong])
    {
        paste(&mut app, Id::new(id), text, select_all_input());
    }
    let out = paste(&mut app, ImportPhrase::id(0), WORDS, screen());
    assert_eq!(
        labels(&out).filter(|s| s.contains("Paste failed")).count(),
        2
    );
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));

    // Retyping the same text is a no-op. A successful paste explicitly repairs it.
    let first = Id::new("passphrase");
    ctx.memory_mut(|m| m.request_focus(first));
    let mut retype = select_all_input();
    retype.events.push(Event::Text("old".into()));
    let out = import_frame(&mut app, &ctx, retype);
    assert_eq!(app.import.passphrase.values()[0], "old");
    assert_eq!(passphrase_errors(&out), [true, true]);
    let mut edit = screen();
    edit.events.push(Event::Text("x".into()));
    let out = import_frame(&mut app, &ctx, edit);
    assert_eq!(passphrase_errors(&out), [false, true]);
    assert_eq!(app.import.ready().err(), Some(WalletError::Input));
    paste(
        &mut app,
        Id::new("repeat-passphrase"),
        "old",
        select_all_input(),
    );
    assert_eq!(app.import.passphrase.values()[1], "old");
    assert!(app.import.ready().is_ok());
    for id in passphrase::PASSPHRASE_IDS {
        paste(&mut app, Id::new(id), "新 pass", select_all_input());
    }
    assert_eq!(app.prepare_wallet().unwrap().passphrase, "新 pass");
}

#[test]
fn import_noop_backspace_keeps_failed_passphrase_blocked() {
    for (index, field) in passphrase::PASSPHRASE_IDS.into_iter().enumerate() {
        let (mut app, ctx) = filled_import();
        ctx.memory_mut(|m| m.request_focus(Id::new(field)));
        queue_paste(&mut app, "invalid\n");
        let out = import_frame(&mut app, &ctx, screen());
        assert!(passphrase_errors(&out)[index]);
        let mut home = screen();
        test_ui::press(&mut home, egui::Key::Home);
        import_frame(&mut app, &ctx, home);
        let mut backspace = screen();
        test_ui::press(&mut backspace, egui::Key::Backspace);
        let output = import_frame(&mut app, &ctx, backspace);
        assert_eq!(app.import.passphrase.values(), ["old"; 2]);
        assert!(app.import_blocked());
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        assert!(labels(&output).any(|s| s.contains("Paste failed")));
        let mut edit = screen();
        edit.events.push(Event::Text("x".into()));
        import_frame(&mut app, &ctx, edit);
        assert!(!app.import_blocked());
    }
}

#[test]
fn no_passphrase_only_clears_password_failures_when_both_fields_are_empty() {
    for (first, second) in [("", ""), ("old", ""), ("", "old"), ("old", "old")] {
        let (mut app, ctx) = import_app();
        type_passphrases(&mut app, &ctx, [first, second]);
        fail_both_pastes(&mut app, &ctx);
        app.import.mnemonic.paste(0, None).unwrap_err();
        click_label(&mut app, &ctx, "No passphrase");
        let out = import_frame(&mut app, &ctx, screen());
        let blocked = !first.is_empty() || !second.is_empty();
        assert_eq!(passphrase_errors(&out), [blocked; 2]);
        if blocked {
            assert_eq!(app.import.ready().err(), Some(WalletError::Input));
            for id in passphrase::PASSPHRASE_IDS {
                ctx.memory_mut(|m| m.request_focus(Id::new(id)));
                queue_paste(&mut app, "retry");
                import_frame(&mut app, &ctx, select_all_input());
            }
            assert_eq!(app.import.passphrase.values(), ["retry"; 2]);
            assert_eq!(app.import.passphrase.validated(), Err(WalletError::Input));
        } else {
            assert_eq!(app.import.passphrase.validated(), Ok(""));
        }
        assert_eq!(app.import.ready().err(), Some(WalletError::Mnemonic));
    }
}

fn fail_both_pastes(app: &mut WalletApp, ctx: &egui::Context) {
    for id in passphrase::PASSPHRASE_IDS {
        ctx.memory_mut(|m| m.request_focus(Id::new(id)));
        queue_paste(app, "invalid\n");
        import_frame(app, ctx, screen());
    }
    assert_eq!(app.import.ready().err(), Some(WalletError::Input));
}

#[test]
fn pending_input_blocks_prepare_at_every_stage_only_for_import() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "No passphrase");
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));

    let mut before = egui::RawInput::default();
    test_ui::press(&mut before, egui::Key::Tab);
    let mut after = select_all_input();
    test_ui::press(&mut after, egui::Key::Tab);
    let mut pending = egui::RawInput::default();
    test_ui::click(&mut pending, egui::Pos2::ZERO);
    test_ui::click(&mut pending, egui::Pos2::ZERO);

    for mut input in [before, after, pending] {
        eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
        assert!(app.import_blocked());
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        let mut blurred = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        eframe::App::raw_input_hook(&mut app, &ctx, &mut blurred);
        assert!(!app.import_blocked());
    }
    app.prepare_wallet().unwrap();
    app.import.mnemonic.paste(0, None).unwrap_err();
    click_label(&mut app, &ctx, "No passphrase");
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    click_label(&mut app, &ctx, "No passphrase");
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));

    fail_both_pastes(&mut app, &ctx);
    let mut input = select_all_input();
    test_ui::press(&mut input, egui::Key::Tab);
    eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
    assert!(app.import.has_pending_input());
    app.setup = WalletSetup::Create;
    assert!(!app.import_blocked());
    assert!(app.prepare_wallet().is_ok());
    app.wipe_draft();
    app.setup = WalletSetup::Import;
    assert!(!app.import_blocked());
}
