use super::import_phrase::{import_details, key_input, screen, select_all_input};
use super::*;

fn draw(app: &mut WalletApp, ctx: &egui::Context, input: egui::RawInput) -> egui::FullOutput {
    test_ui::padded_panel(ctx, input, 16, |ui| app.content(ui, ctx, true))
}

fn paste(app: &mut WalletApp, ctx: &egui::Context, label: &str, value: &str) {
    replace_field(app, ctx, label, screen(), Event::Paste(value.into()));
}

fn replace_field(
    app: &mut WalletApp,
    ctx: &egui::Context,
    label: &str,
    mut input: egui::RawInput,
    edit: Event,
) {
    let out = draw(app, ctx, input.clone());
    let mut click = input.clone();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, label).left_bottom() + egui::vec2(50.0, 20.0),
    );
    draw(app, ctx, click);
    input.events.push(shortcut(egui::Key::A));
    input.events.push(edit);
    draw(app, ctx, input);
}

fn backspace(app: &mut WalletApp, ctx: &egui::Context) {
    draw(
        app,
        ctx,
        key_input(egui::Key::Backspace, egui::Modifiers::NONE),
    );
}

fn click_continue(input: &mut egui::RawInput, out: &egui::FullOutput) {
    test_ui::click(input, test_ui::text_rect(out, "Continue").center());
}

fn paste_oversized_value(input: &mut egui::RawInput) {
    input
        .events
        .extend([shortcut(egui::Key::A), Event::Paste("x".repeat(2048))]);
}

fn submit_details(app: &mut WalletApp, ctx: &egui::Context, input: egui::RawInput) {
    let mut click = egui::RawInput {
        screen_rect: input.screen_rect,
        ..Default::default()
    };
    let out = draw(app, ctx, input);
    click_continue(&mut click, &out);
    draw(app, ctx, click);
}

#[test]
fn each_failed_continue_reveals_the_error_once_at_minimum_window_size() {
    let mut app = import_details(Curve::Secp256k1);
    app.name = "My Wallet".into();
    check_error_reveal(app, "Continue", 660., 440.);
}

#[test]
fn each_failed_import_reveals_the_error_once() {
    for (words, width, height) in [(24, 920., 640.), (12, 660., 440.)] {
        let mut app = import_details(Curve::Secp256k1);
        app.stage = Stage::Secrets;
        app.import
            .mnemonic
            .paste(0, Some(&"abstract ".repeat(words)))
            .unwrap();
        check_error_reveal(app, "Import", width, height);
    }
}

fn check_error_reveal(mut app: WalletApp, button: &str, width: f32, height: f32) {
    let ctx = test_ui::context();
    let screen = || test_ui::screen(width, height);
    let settle = |app: &mut WalletApp, input| {
        let mut draw =
            |raw| test_ui::padded_panel(&ctx, raw, 0, |ui| app.wallet_browser(ui, &ctx, true));
        let mut out = draw(input);
        for _ in 0..30 {
            out = draw(screen());
        }
        out
    };
    let visible = |out: &egui::FullOutput, label: &str| {
        out.shapes.iter().any(|shape| {
            matches!(&shape.shape,
                egui::Shape::Text(t) if t.galley.text() == label
                    && shape.clip_rect.contains_rect(t.visual_bounding_rect())
            )
        })
    };
    let scroll = |delta| {
        let mut input = screen();
        input
            .events
            .push(Event::PointerMoved(egui::pos2(width * 0.75, height * 0.5)));
        input.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., delta),
            modifiers: egui::Modifiers::NONE,
        });
        input
    };
    let mut out = settle(&mut app, screen());
    if app.stage == Stage::Secrets {
        out = settle(&mut app, scroll(-1000.));
    }
    for _ in 0..2 {
        assert!(visible(&out, button));
        let mut click = screen();
        test_ui::click(&mut click, test_ui::text_rect(&out, button).center());
        out = settle(&mut app, click);
        assert!(!app.message.is_empty());
        assert!(visible(&out, &app.message), "{button} at {width}×{height}");
        out = settle(&mut app, scroll(48.));
        assert!(!visible(&out, &app.message));
    }
}

#[test]
fn continue_explains_wallet_name_errors_before_other_fields() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.start_wallet_setup(WalletSetup::Import);
    app.path = "invalid".into();
    app.expected = "0x123".into();
    for (name, hint) in [
        ("", "Enter a wallet name"),
        ("My Wallet", "no spaces"),
        ("_demo", "Start"),
        (&"x".repeat(65), "64"),
        (&"x".repeat(2048), "replace"),
    ] {
        paste(&mut app, &ctx, "Wallet name", name);
        submit_details(&mut app, &ctx, screen());
        assert_eq!(app.stage, Stage::Details);
        assert!(app.message.contains(hint), "{}", app.message);
        assert!(!app.message.contains("passphrase"));
        assert!(name.is_empty() || !app.message.contains(name));
    }
}

fn check_details(app: &mut WalletApp, ctx: &egui::Context, label: &str, valid: &str) {
    for (suffix, stage) in [
        ("xy", Stage::Details),
        (" x", Stage::Details),
        ("x", Stage::Secrets),
    ] {
        paste(app, ctx, label, &format!("{valid}{suffix}"));
        backspace(app, ctx);
        submit_details(app, ctx, screen());
        assert_eq!(app.stage, stage, "{:?} {label}", app.setup);
        assert_eq!(app.message.is_empty(), stage == Stage::Secrets);
    }
}

#[test]
fn continue_guides_path_then_identifier_corrections_for_each_curve() {
    for (curve, expected, _) in IDENTIFIER_FIELDS {
        let field = setup::path_label(curve);
        let (hint, valid_path, identifier) = match curve {
            Curve::Secp256k1 => ("Ethereum BIP-44", "m/44'/60'/0'/0/0", "Ethereum address"),
            Curve::Ed25519 => (
                "fully hardened Solana",
                "m/44'/501'/0'/0'",
                "Ed25519 public key",
            ),
        };
        let ctx = test_ui::context();
        let mut app = import_details(curve);
        paste(&mut app, &ctx, expected, &"x".repeat(2048));
        paste(&mut app, &ctx, field, &"x".repeat(2048));
        submit_details(&mut app, &ctx, screen());
        assert!(app.message.contains("path") && app.message.contains("replace"));

        paste(&mut app, &ctx, field, "m/44'/60'/0'/0");
        submit_details(&mut app, &ctx, screen());
        assert!(app.message.contains(hint) && app.message.contains(valid_path));
        paste(&mut app, &ctx, field, valid_path);
        submit_details(&mut app, &ctx, screen());
        assert!(app.message.contains(identifier) && app.message.contains("replace"));

        paste(&mut app, &ctx, expected, "0x123");
        submit_details(&mut app, &ctx, screen());
        assert_eq!(
            app.message,
            format!("Enter a 0x-prefixed {identifier} or leave it blank.")
        );
    }
}

#[test]
fn wallet_details_reject_overflow_until_the_pasted_value_is_corrected() {
    let name = "a".repeat(64);
    let path = format!("m{}/10'", "/0'".repeat(41));
    for setup in [WalletSetup::Create, WalletSetup::Import] {
        for (label, valid) in [("Wallet name", &name), ("Hardened path", &path)] {
            let ctx = test_ui::context();
            let mut app = test_app();
            app.start_wallet_setup(setup);
            app.advanced_details = true;
            app.curve = Curve::Ed25519;
            app.path = "m/0'".into();
            if label == "Hardened path" {
                app.name = "demo".into();
            }
            check_details(&mut app, &ctx, label, valid);
        }
    }
}

#[test]
fn signer_rejects_pasted_suffixes_even_after_padding() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.wallets.push(WalletSummary::named("demo".into()));
    app.start_new_signer();
    app.signer_view.mode = signers::NewSignerMode::Derive;
    for (label, valid) in [
        ("Signer Name", "a".repeat(64)),
        ("Derivation Path", format!("{:>128}", "m/0'")),
    ] {
        for suffix in ["xy", " x", " xy"] {
            paste(&mut app, &ctx, label, &format!("{valid}{suffix}"));
            backspace(&mut app, &ctx);
            assert_eq!(
                app.signer_view
                    .request()
                    .and_then(|request| request.validate()),
                Err(WalletError::Input)
            );
        }
        paste(&mut app, &ctx, label, &valid);
        app.signer_view
            .request()
            .and_then(|request| request.validate())
            .unwrap();
    }
    let name = "a".repeat(62);
    paste(
        &mut app,
        &ctx,
        "Signer Name",
        &format!("\u{3000}{name}\u{3000}"),
    );
    assert_eq!(app.signer_view.request().unwrap().name, name);
}

const IDENTIFIER_FIELDS: [(Curve, &str, usize); 2] = [
    (Curve::Secp256k1, "Ethereum address (optional)", 20),
    (Curve::Ed25519, "Ed25519 public key (hex, optional)", 32),
];

#[test]
fn import_rejects_malformed_pasted_identifiers_until_cleared() {
    let compact = || test_ui::screen(440.0, 480.0);
    for (curve, label, bytes) in IDENTIFIER_FIELDS {
        let identifier = format!("0x{}", "11".repeat(bytes));
        for value in [
            format!("{identifier}deadbeef"),
            format!("{identifier}{}", " ".repeat(128)),
            "0x123".into(),
        ] {
            let mut app = import_details(curve);
            let ctx = test_ui::context();
            replace_field(
                &mut app,
                &ctx,
                label,
                compact(),
                Event::Paste(value.clone()),
            );
            assert_eq!(app.expected.complete(), Ok(value.as_str()), "{label}");
            submit_details(&mut app, &ctx, compact());
            assert_eq!(app.stage, Stage::Details, "{label}: {value:?}");
            assert!(!app.message.is_empty(), "{label}: {value:?}");

            let delete = test_ui::key_event(egui::Key::Backspace, egui::Modifiers::NONE);
            replace_field(&mut app, &ctx, label, compact(), delete);
            assert_eq!(app.expected.complete(), Ok(""), "{label}");
            submit_details(&mut app, &ctx, compact());
            assert_eq!(app.stage, Stage::Secrets, "{label}");
            assert!(app.message.is_empty(), "{label}");
        }
    }
}

#[test]
fn expected_identifier_cannot_drop_a_suffix_after_padding() {
    for (curve, label, bytes) in IDENTIFIER_FIELDS {
        let mut app = import_details(curve);
        let ctx = test_ui::context();
        let identifier = format!("0x{}", "11".repeat(bytes));
        let valid = format!("{identifier:<127}");
        check_details(&mut app, &ctx, label, &valid);
    }
}

#[test]
fn expected_identifier_checks_the_commit_instead_of_the_ime_candidate() {
    use egui::{ImeEvent, Key, Modifiers};
    let mut app = import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    let identifier = format!("0x{}", "1".repeat(40));
    paste(&mut app, &ctx, "Ethereum address (optional)", &identifier);
    let mut composing = key_input(Key::ArrowLeft, Modifiers::SHIFT);
    composing.events.extend([
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("1".into())),
    ]);
    draw(&mut app, &ctx, composing);
    let mut commit = screen();
    commit.events.extend([
        Event::Ime(ImeEvent::Commit("12".into())),
        Event::Ime(ImeEvent::Disabled),
    ]);
    submit_details(&mut app, &ctx, commit);
    assert_eq!(app.stage, Stage::Details);
    assert_eq!(app.expected.complete().unwrap(), format!("{identifier}2"));
}

#[test]
fn tab_still_changes_fields_after_an_arrow_selection() {
    use egui::{Key, Modifiers};
    let mut app = import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    paste(&mut app, &ctx, "Wallet name", "demo");
    let mut next = key_input(Key::ArrowLeft, Modifiers::SHIFT);
    test_ui::press(&mut next, Key::Tab);
    draw(&mut app, &ctx, next);
    let mut replace = select_all_input();
    replace.events.push(Event::Text("m/44'/60'/0'/0/5".into()));
    draw(&mut app, &ctx, replace);
    draw(&mut app, &ctx, key_input(Key::Tab, Modifiers::SHIFT));
    let mut replace = select_all_input();
    replace.events.push(Event::Text("new".into()));
    draw(&mut app, &ctx, replace);
    assert_eq!(app.path.complete(), Ok("m/44'/60'/0'/0/5"));
    assert_eq!(app.name.complete(), Ok("new"));
}

#[test]
fn continue_validates_the_field_edited_after_tab_in_the_same_pass() {
    for (backwards, edit_before_tab) in [(false, false), (false, true), (true, false), (true, true)]
    {
        let mut app = import_details(Curve::Secp256k1);
        let ctx = test_ui::context();
        let (source, initial, replacement) = if backwards {
            ("Path", "m/0'", "m/44'/60'/0'/0/5")
        } else {
            ("Wallet name", "demo", "renamed")
        };
        paste(&mut app, &ctx, source, initial);
        let out = draw(&mut app, &ctx, screen());
        let mut input = screen();
        if edit_before_tab {
            input.events.push(shortcut(egui::Key::A));
            input.events.push(Event::Text(replacement.into()));
        }
        let modifiers = if backwards {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        input
            .events
            .push(test_ui::key_event(egui::Key::Tab, modifiers));
        paste_oversized_value(&mut input);
        test_ui::press(&mut input, egui::Key::Backspace);
        click_continue(&mut input, &out);
        draw(&mut app, &ctx, input);
        assert_eq!(app.stage, Stage::Details);
        let (from, to) = if backwards {
            (&app.path, &app.name)
        } else {
            (&app.name, &app.path)
        };
        assert_eq!(
            from.complete(),
            Ok(if edit_before_tab {
                replacement
            } else {
                initial
            })
        );
        assert!(to.complete().is_err());
    }
}

#[test]
fn continue_validates_the_last_identifier_after_reentry() {
    for (curve, label, n) in [
        (Curve::Secp256k1, "Ethereum address (optional)", 40),
        (Curve::Ed25519, "Ed25519 public key (hex, optional)", 64),
    ] {
        let mut app = import_details(curve);
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let at = |label| test_ui::text_rect(&out, label).left_bottom() + egui::vec2(50., 20.);
        let mut raw = screen();
        for digits in [n, n + 1] {
            if digits > n {
                test_ui::click(&mut raw, at("Wallet name"));
            }
            test_ui::click(&mut raw, at(label));
            raw.events.push(shortcut(egui::Key::A));
            raw.events
                .push(Event::Paste(format!("0x{}", "1".repeat(digits))));
        }
        click_continue(&mut raw, &out);
        draw(&mut app, &ctx, raw);
        assert_eq!(app.stage, Stage::Details);
        assert_eq!(app.expected.complete().unwrap().len(), n + 3);
    }
}

#[test]
fn tab_returns_to_the_clicked_caret_and_can_leave_the_editor_group() {
    for split in [true, false] {
        let mut app = import_details(Curve::Secp256k1);
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let path = test_ui::text_rect(&out, "Path").left_bottom() + egui::vec2(50., 20.);
        let mut raw = screen();
        test_ui::click(
            &mut raw,
            test_ui::text_rect(&out, "demo").left_center() + egui::vec2(1., 0.),
        );
        test_ui::click(&mut raw, path);
        if split {
            draw(&mut app, &ctx, std::mem::replace(&mut raw, screen()));
        }
        raw.events
            .push(test_ui::key_event(egui::Key::Tab, egui::Modifiers::SHIFT));
        raw.events.push(Event::Text("x".into()));
        draw(&mut app, &ctx, raw);
        assert_eq!(app.name.complete(), Ok("xdemo"));
        let mut raw = screen();
        raw.events.push(Event::Text("y".into()));
        draw(&mut app, &ctx, raw);
        assert_eq!(app.name.complete(), Ok("xydemo"));

        let mut raw = screen();
        test_ui::click(&mut raw, path);
        test_ui::press(&mut raw, egui::Key::Tab);
        test_ui::press(&mut raw, egui::Key::Tab);
        draw(&mut app, &ctx, raw);

        draw(
            &mut app,
            &ctx,
            key_input(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert_eq!(app.stage, Stage::Secrets);
    }
}

#[test]
fn shift_tab_from_continue_validates_the_last_field() {
    use egui::{Key, Modifiers};
    for (setup, label) in [
        (WalletSetup::Import, "Ethereum address (optional)"),
        (WalletSetup::Create, "Path"),
    ] {
        let mut app = wallet_details(setup);
        app.advanced_details = true;
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let mut raw = screen();
        test_ui::click(
            &mut raw,
            test_ui::text_rect(&out, label).left_bottom() + egui::vec2(40., 20.),
        );
        test_ui::press(&mut raw, Key::Tab);
        draw(&mut app, &ctx, raw);

        let mut raw = key_input(Key::Tab, Modifiers::SHIFT);
        if setup == WalletSetup::Create {
            raw.events.push(shortcut(egui::Key::A));
        }
        raw.events.push(Event::Paste("0x123".into()));
        click_continue(&mut raw, &out);
        draw(&mut app, &ctx, raw);
        let field = if setup == WalletSetup::Create {
            &app.path
        } else {
            &app.expected
        };
        assert_eq!(field.complete(), Ok("0x123"));
        assert_eq!(app.stage, Stage::Details);
    }
}

#[test]
fn clicking_name_then_tabbing_away_and_back_validates_the_replacement() {
    use egui::{Key, Modifiers};
    for (leave, back) in [
        (Modifiers::SHIFT, Modifiers::NONE),
        (Modifiers::NONE, Modifiers::SHIFT),
    ] {
        let mut app = wallet_details(WalletSetup::Create);
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let surrender = ctx.options(|o| o.input_options.surrender_focus_on);
        let mut raw = screen();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "demo").right_center());
        raw.events.push(test_ui::key_event(Key::Tab, leave));
        draw(&mut app, &ctx, raw);
        assert_eq!(
            ctx.options(|o| o.input_options.surrender_focus_on),
            surrender
        );
        let mut raw = key_input(Key::Tab, back);
        paste_oversized_value(&mut raw);
        click_continue(&mut raw, &out);
        draw(&mut app, &ctx, raw);
        assert!(app.name.complete().is_err());
        assert_eq!(app.stage, Stage::Details);
    }
}

#[test]
fn tabbing_across_curve_controls_validates_the_destination() {
    use egui::{Key, Modifiers};
    for setup in [WalletSetup::Create, WalletSetup::Import] {
        let mut app = wallet_details(setup);
        app.advanced_details = true;
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let mut raw = screen();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "demo").right_center());
        // Create crosses Advanced and both curves to reach Path.
        // Import visits both curves and returns to Wallet name.
        for step in 0..4 {
            let mods = if setup == WalletSetup::Import && step < 2 {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            raw.events.push(test_ui::key_event(Key::Tab, mods));
        }
        paste_oversized_value(&mut raw);
        click_continue(&mut raw, &out);
        draw(&mut app, &ctx, raw);
        assert_eq!(app.stage, Stage::Details);
        assert_eq!(app.name.complete().is_err(), setup == WalletSetup::Import);
        assert_eq!(app.path.complete().is_err(), setup == WalletSetup::Create);
    }
}

#[test]
fn tab_sequence_expands_advanced_without_continuing() {
    let mut app = wallet_details(WalletSetup::Create);
    let ctx = test_ui::context();
    let out = draw(&mut app, &ctx, screen());
    let mut raw = screen();
    test_ui::click(&mut raw, test_ui::text_rect(&out, "demo").right_center());
    draw(&mut app, &ctx, std::mem::replace(&mut raw, screen()));
    for key in [egui::Key::Tab, egui::Key::Enter, egui::Key::Tab] {
        test_ui::press(&mut raw, key);
    }
    draw(&mut app, &ctx, raw);
    assert_eq!(app.stage, Stage::Details);
    assert!(app.advanced_details);

    // Both activations target Advanced, even as the next tab stop changes.
    let mut raw = key_input(egui::Key::Tab, egui::Modifiers::SHIFT);
    test_ui::press(&mut raw, egui::Key::Enter);
    test_ui::press(&mut raw, egui::Key::Space);
    draw(&mut app, &ctx, raw);
    assert!(app.advanced_details);
    assert_eq!(app.stage, Stage::Details);
}

#[test]
fn switching_curves_discards_the_previous_identifier_but_validates_later_edits() {
    use egui::{Key, Modifiers};
    for round_trip in [false, true] {
        let mut app = import_details(Curve::Secp256k1);
        app.expected = "stale".into();
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let mut raw = screen();
        test_ui::click(&mut raw, test_ui::text_rect(&out, "demo").right_center());
        draw(&mut app, &ctx, std::mem::replace(&mut raw, screen()));
        let previous = || test_ui::key_event(Key::Tab, Modifiers::SHIFT);
        raw.events.push(previous());
        test_ui::press(&mut raw, Key::Enter); // Solana
        if round_trip {
            raw.events.push(previous());
            test_ui::press(&mut raw, Key::Enter); // Ethereum
        } else {
            for _ in 0..3 {
                test_ui::press(&mut raw, Key::Tab);
            }
            raw.events.push(Event::Text("0x123".into()));
        }
        click_continue(&mut raw, &out);
        draw(&mut app, &ctx, raw);
        if round_trip {
            assert_eq!(app.curve, Curve::Secp256k1);
            assert_eq!(app.expected.complete(), Ok(""));
            assert_eq!(app.stage, Stage::Secrets);
        } else {
            assert_eq!(app.curve, Curve::Ed25519);
            assert_eq!(app.expected.complete(), Ok("0x123"));
            assert_eq!(app.stage, Stage::Details);
        }
    }
}

#[test]
fn correcting_the_identifier_after_continue_requires_another_submission() {
    use egui::{Key, Modifiers};
    let mut app = import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    let valid = format!("0x{}", "1".repeat(40));
    paste(
        &mut app,
        &ctx,
        "Ethereum address (optional)",
        &format!("{valid}1"),
    );
    let mut submit_then_correct = key_input(Key::Tab, Modifiers::NONE);
    test_ui::press(&mut submit_then_correct, Key::Enter);
    submit_then_correct
        .events
        .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
    test_ui::press(&mut submit_then_correct, Key::Backspace);
    draw(&mut app, &ctx, submit_then_correct.clone());
    assert_eq!(app.stage, Stage::Details);
    assert_ne!(app.message, "");
    assert_eq!(app.expected.complete(), Ok(valid.as_str()));

    // Successful navigation ends input for the outgoing form.
    draw(&mut app, &ctx, submit_then_correct);
    assert_eq!(app.stage, Stage::Secrets);
    assert_eq!(app.expected.complete(), Ok(valid.as_str()));
}

#[test]
fn collapsing_advanced_keeps_path_edits_before_continue() {
    use egui::{Key, Modifiers};
    for (path, stage) in [
        ("invalid", Stage::Details),
        ("m/44'/60'/0'/0/5", Stage::Secrets),
    ] {
        let mut app = wallet_details(WalletSetup::Create);
        app.advanced_details = true;
        let ctx = test_ui::context();
        let out = draw(&mut app, &ctx, screen());
        let mut raw = screen();
        test_ui::click(
            &mut raw,
            test_ui::text_rect(&out, app.path.complete().unwrap()).right_center(),
        );
        draw(&mut app, &ctx, raw);

        let mut raw = select_all_input();
        raw.events.push(Event::Paste(path.into()));
        for _ in 0..3 {
            raw.events
                .push(test_ui::key_event(Key::Tab, Modifiers::SHIFT));
        }
        for key in [Key::Enter, Key::Tab, Key::Enter] {
            test_ui::press(&mut raw, key);
        }
        draw(&mut app, &ctx, raw);
        assert!(!app.advanced_details);
        assert_eq!(app.path.complete(), Ok(path));
        assert_eq!(app.stage, stage);
        if stage == Stage::Details {
            assert!(app.message.contains("Advanced preview options"));
            assert!(app.message.contains("Ethereum BIP-44"));
        }
        assert_eq!(app.message.is_empty(), stage == Stage::Secrets);
    }
}
