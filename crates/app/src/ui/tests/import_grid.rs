use super::import_form::*;
use super::*;

fn click_label(app: &mut WalletApp, ctx: &egui::Context, label: &str) {
    let mut input = test_ui::screen(460.0, 900.0);
    let out = import_frame(app, ctx, input.clone());
    test_ui::click(&mut input, test_ui::text_rect(&out, label).center());
    import_frame(app, ctx, input);
}

#[test]
fn shortening_a_populated_phrase_requires_confirmation_before_import() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.name = "demo".into();
    app.no_passphrase = true;
    let full = format!("{WORDS} {WORDS}");
    app.import.paste_phrase(0, Some(&full)).unwrap();
    click_label(&mut app, &ctx, "24 words");
    click_label(&mut app, &ctx, "12 words");
    assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), full);
    assert!(app.import_blocked());
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    click_label(&mut app, &ctx, "Keep editing");
    assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), full);
    assert!(!app.import_blocked());
    click_label(&mut app, &ctx, "24 words");
    click_label(&mut app, &ctx, "12 words");
    click_label(&mut app, &ctx, "Remove words");
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, WORDS);
}

#[test]
fn only_nonempty_removed_cells_need_confirmation_and_a_resize_cannot_repair_a_bad_paste() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    for label in ["12 words", "24 words", "24 words", "15 words"] {
        click_label(&mut app, &ctx, label);
    }
    assert_eq!(app.import.mnemonic.words.len(), 15);
    assert!(!app.import_blocked());
    app.import.paste_phrase(14, Some("abstract")).unwrap();
    app.import
        .paste_phrase(0, Some("invalid length"))
        .unwrap_err();
    click_label(&mut app, &ctx, "15 words");
    click_label(&mut app, &ctx, "12 words");
    let out = import_frame(&mut app, &ctx, test_ui::screen(460., 900.));
    test_ui::text_rect(&out, "This will clear 1 filled field.");
    click_label(&mut app, &ctx, "Remove words");
    assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), WORDS);
    assert!(app.import_blocked());
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    assert!(!app.import_blocked());
}

#[test]
fn import_can_show_words_without_revealing_passphrases_or_losing_the_draft() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.clipboard.copy(WORDS).unwrap();
    *app.passphrase = "secret fixture".into();
    *app.repeated_passphrase = "secret fixture".into();
    let screen = || test_ui::screen(352.0, 720.0);
    let draw = |app: &mut WalletApp, mut input: egui::RawInput, focused| {
        input.focused = focused;
        import_frame(app, &ctx, input)
    };
    let toggle = |app: &mut WalletApp, label| {
        let output = draw(app, screen(), true);
        let mut click = screen();
        test_ui::click(&mut click, test_ui::text_rect(&output, label).center());
        draw(app, click, true)
    };
    let check = |output: &egui::FullOutput, shown| {
        let mut visible = Vec::new();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                let value = text.galley.text();
                assert!(!value.contains("secret fixture"));
                if matches!(value, "test" | "junk") {
                    visible.push(value);
                }
            }
        }
        assert_eq!(visible.join(" "), if shown { WORDS } else { "" });
        assert!(
            !output
                .platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_)))
        );
    };
    draw(&mut app, screen(), true);
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    check(&draw(&mut app, screen(), true), false);
    check(&toggle(&mut app, "Show"), true);
    check(&toggle(&mut app, "Hide"), false);
    check(&toggle(&mut app, "Show"), true);
    check(&draw(&mut app, screen(), false), false);
    check(&draw(&mut app, screen(), true), false);
    check(&toggle(&mut app, "Show"), true);
    let mut bounce = screen();
    bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
    check(&import_frame(&mut app, &ctx, bounce), false);
    check(&draw(&mut app, screen(), true), false);
    check(&toggle(&mut app, "Show"), true);
    app.import.mnemonic.visible_until = Some(Instant::now());
    check(&draw(&mut app, screen(), true), false);
    assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
    assert_eq!(app.clipboard.paste_text().unwrap().as_str(), WORDS);
    check(&toggle(&mut app, "Show"), true);
    app.navigate_back();
    assert!(app.import.mnemonic.visible_until.is_none());
}

#[test]
fn import_grid_advances_on_space_and_replaces_only_one_word() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let screen = || test_ui::screen(440.0, 540.0);
    let draw = |app: &mut WalletApp, input| import_frame(app, &ctx, input);
    let output = draw(&mut app, screen());
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&output, "01").center() + egui::vec2(42.0, 0.0),
    );
    draw(&mut app, click);
    let mut type_word = screen();
    type_word.events.push(Event::Text("test ".into()));
    draw(&mut app, type_word);
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
    app.clipboard.copy("junk").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    draw(&mut app, screen());
    assert_eq!(app.import.mnemonic.words[0].as_str(), "test");
    assert_eq!(app.import.mnemonic.words[1].as_str(), "junk");
    assert_eq!(app.import.phrase().err(), Some(WalletError::Mnemonic));
}

#[test]
fn import_grid_splits_fast_typing_across_cells() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let screen = || test_ui::screen(460.0, 600.0);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
    let mut input = screen();
    input.events = ["test", " ", "j"].map(|s| Event::Text(s.into())).into();
    import_frame(&mut app, &ctx, input);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "test");
    assert_eq!(app.import.mnemonic.words[1].as_str(), "j");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
    let mut more = screen();
    more.events.push(Event::Text("unk test ".into()));
    import_frame(&mut app, &ctx, more);
    assert_eq!(app.import.mnemonic.words[1].as_str(), "junk");
    assert_eq!(app.import.mnemonic.words[2].as_str(), "test");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(3)));
}

#[test]
fn import_grid_supports_all_phrase_lengths_and_preserves_words_on_bad_paste() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    for count in [12, 15, 18, 21, 24] {
        let words = "abstract ".repeat(count);
        app.import.paste_phrase(0, Some(&words)).unwrap();
        assert_eq!(app.import.phrase().unwrap().as_str(), words.trim());
        assert!(app.import.paste_phrase(0, Some("too few words")).is_err());
        assert!(
            app.import
                .mnemonic
                .words
                .iter()
                .all(|word| word.as_str() == "abstract")
        );
        assert_eq!(app.import.mnemonic.words.len(), count);
        assert!(app.import.phrase().is_err());
        for width in [320.0, 380.0, 460.0] {
            let out = test_ui::padded_panel(&ctx, test_ui::screen(width + 32.0, 880.0), 16, |ui| {
                app.show_secrets(ui, &ctx, true);
            });
            let pass = test_ui::text_rect(&out, "Passphrase (optional)");
            for i in 1..=count {
                let number = test_ui::text_rect(&out, &format!("{i:02}"));
                assert!(number.right() < width && number.bottom() < pass.top());
            }
        }
    }
    app.wipe_draft();
    assert_eq!(app.import.mnemonic.words.len(), 12);
    assert!(app.import.mnemonic.words.iter().all(|word| word.is_empty()));
}
