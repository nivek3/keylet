use super::*;

pub(super) const WORDS: &str = "test test test test test test test test test test test junk";

pub(super) fn import_details(curve: Curve) -> WalletApp {
    let mut app = test_app();
    app.start_wallet_setup(WalletSetup::Import);
    app.name = "demo".into();
    app.curve = curve;
    app.path = crate::model::account_path(curve, 0).into();
    app
}

pub(super) fn import_app() -> (WalletApp, egui::Context) {
    let mut app = import_details(Curve::Secp256k1);
    app.stage = Stage::Secrets;
    (app, test_ui::context())
}

pub(super) fn screen() -> egui::RawInput {
    test_ui::screen(460., 740.)
}

pub(super) fn queue_paste(app: &mut WalletApp, text: &str) {
    app.clipboard.copy(text).unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
}

pub(super) fn import_frame(
    app: &mut WalletApp,
    ctx: &egui::Context,
    mut input: egui::RawInput,
) -> egui::FullOutput {
    eframe::App::raw_input_hook(app, ctx, &mut input);
    test_ui::padded_panel(ctx, input, 16, |ui| {
        app.show_secrets(ui, ctx, ctx.input(|i| i.focused));
    })
}

pub(super) fn type_passphrases(app: &mut WalletApp, ctx: &egui::Context, values: [&str; 2]) {
    import_frame(app, ctx, screen());
    for (id, value) in passphrase::PASSPHRASE_IDS.into_iter().zip(values) {
        if !value.is_empty() {
            ctx.memory_mut(|m| m.request_focus(Id::new(id)));
            let mut input = screen();
            input.events.push(Event::Text(value.into()));
            import_frame(app, ctx, input);
        }
    }
    assert_eq!(app.import.passphrase.values(), values);
}

pub(super) fn passphrase_errors(out: &egui::FullOutput) -> [bool; 2] {
    let mut errors = [false; 2];
    let mut index = 0;
    for label in labels(out) {
        if label == "Confirm passphrase" {
            index = 1;
        } else if label.starts_with("Paste failed. Paste again") {
            errors[index] = true;
        }
    }
    errors
}

pub(super) fn select_all_input() -> egui::RawInput {
    key_input(egui::Key::A, egui::Modifiers::COMMAND)
}

pub(super) fn key_input(key: egui::Key, modifiers: egui::Modifiers) -> egui::RawInput {
    let mut input = screen();
    input.events.push(test_ui::key_event(key, modifiers));
    input
}

pub(super) fn click_label(
    app: &mut WalletApp,
    ctx: &egui::Context,
    label: &str,
) -> egui::FullOutput {
    let out = import_frame(app, ctx, screen());
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
    import_frame(app, ctx, click)
}

fn resize(app: &mut WalletApp, ctx: &egui::Context, count: usize) {
    let current = app.import.mnemonic.word_count();
    click_label(app, ctx, &format!("{current} words"));
    click_label(app, ctx, &format!("{count} words"));
}

#[test]
fn keep_editing_overrides_remove_words_in_either_order() {
    let full = format!("{WORDS} {WORDS}");
    for buttons in [
        ["Keep editing", "Remove words"],
        ["Remove words", "Keep editing"],
    ] {
        let (mut app, ctx) = import_app();
        app.import.mnemonic.paste(0, Some(&full)).unwrap();
        resize(&mut app, &ctx, 12);
        let prompt = import_frame(&mut app, &ctx, screen());
        let mut input = screen();
        for label in buttons {
            test_ui::click(&mut input, test_ui::text_rect(&prompt, label).center());
        }
        import_frame(&mut app, &ctx, input);
        assert_eq!(app.import.phrase().unwrap().as_str(), full);
    }
}

#[test]
fn shortening_waits_for_confirmation_before_import() {
    let (mut app, ctx) = import_app();
    click_label(&mut app, &ctx, "No passphrase");
    let full = format!("{WORDS}{}", " abstract".repeat(12));
    app.import.mnemonic.paste(0, Some(&full)).unwrap();

    resize(&mut app, &ctx, 12);
    assert!(app.import_blocked());
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
    click_label(&mut app, &ctx, "Keep editing");
    assert_eq!(app.import.phrase().unwrap().as_str(), full);

    resize(&mut app, &ctx, 12);
    click_label(&mut app, &ctx, "Remove words");
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, WORDS);
}

#[test]
fn resizing_counts_only_filled_cells_and_preserves_paste_errors() {
    let (mut app, ctx) = import_app();
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    resize(&mut app, &ctx, 24);
    resize(&mut app, &ctx, 15);
    assert_eq!(app.import.mnemonic.word_count(), 15);
    assert!(!app.import_blocked());

    app.import.mnemonic.paste(14, Some("abstract")).unwrap();
    app.import.mnemonic.paste(0, Some("bad paste")).unwrap_err();
    resize(&mut app, &ctx, 12);
    let out = import_frame(&mut app, &ctx, screen());
    test_ui::text_rect(&out, "This will clear 1 filled field.");
    click_label(&mut app, &ctx, "Remove words");
    assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), WORDS);
    assert_eq!(app.import.ready().err(), Some(WalletError::Mnemonic));
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    assert!(!app.import_blocked());
}

#[test]
fn only_seed_words_can_be_revealed_and_focus_loss_masks_them() {
    let (mut app, ctx) = import_app();
    let pasted = WORDS.replacen(' ', "\n", 1);
    click_label(&mut app, &ctx, "05");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(4)));
    queue_paste(&mut app, &pasted);
    let check = |out: egui::FullOutput, shown| {
        let mut visible = Vec::new();
        for label in labels(&out) {
            assert!(!label.contains("secret fixture"));
            assert_ne!(label, "Paste");
            if label.contains("test") || label.contains("junk") {
                visible.push(label);
            }
        }
        assert_eq!(visible.join(" "), if shown { WORDS } else { "" });
        assert!(
            !out.platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_)))
        );
    };
    check(import_frame(&mut app, &ctx, screen()), false);
    assert_eq!(app.import.passphrase.values(), ["", ""]);
    type_passphrases(&mut app, &ctx, ["secret fixture"; 2]);
    let toggle = |app: &mut WalletApp, label| check(click_label(app, &ctx, label), label == "Show");
    let start = Instant::now();
    toggle(&mut app, "Show");
    let deadline = app.import.mnemonic.visible_until().unwrap();
    assert!(
        (start + Duration::from_secs(60)..=Instant::now() + Duration::from_secs(60))
            .contains(&deadline)
    );
    toggle(&mut app, "Hide");
    assert!(app.import.mnemonic.visible_until().is_none());
    let mut blur = screen();
    blur.focused = false;
    let mut bounce = screen();
    bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
    for input in [blur, bounce] {
        toggle(&mut app, "Show");
        check(import_frame(&mut app, &ctx, input), false);
        check(import_frame(&mut app, &ctx, screen()), false);
    }
    toggle(&mut app, "Show");
    app.import.mnemonic.reveal_until(Instant::now());
    check(import_frame(&mut app, &ctx, screen()), false);
    assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
    assert_eq!(app.clipboard.paste_text().unwrap().as_str(), pasted);
    toggle(&mut app, "Show");
    app.navigate_back(Stage::Details);
    assert!(app.import.mnemonic.visible_until().is_none());
}

#[test]
fn every_phrase_length_fits_and_survives_an_invalid_paste() {
    let (mut app, ctx) = import_app();
    for count in [12, 15, 18, 21, 24] {
        let words = "abstract ".repeat(count);
        app.import.mnemonic.paste(0, Some(&words)).unwrap();
        assert_eq!(app.import.phrase().unwrap().as_str(), words.trim());
        app.import
            .mnemonic
            .paste(0, Some("too few words"))
            .unwrap_err();
        assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), words.trim());
        assert!(app.import_blocked());
        for width in [320., 380., 460.] {
            let out = import_frame(&mut app, &ctx, test_ui::screen(width + 32., 880.));
            let pass = test_ui::text_rect(&out, "Passphrase (optional)");
            for i in 1..=count {
                let number = test_ui::text_rect(&out, &format!("{i:02}"));
                assert!(number.right() < width && number.bottom() < pass.top());
            }
        }
    }
}
