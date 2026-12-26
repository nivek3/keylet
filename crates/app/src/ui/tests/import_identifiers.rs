use super::import_form::WORDS;
use super::*;

#[test]
fn import_accepts_blank_identifiers_but_rejects_malformed_ones() {
    for (curve, label) in [
        (Curve::Secp256k1, "Ethereum address (optional)"),
        (Curve::Ed25519, "Ed25519 public key (hex, optional)"),
    ] {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.start_wallet_setup(WalletSetup::Import);
        app.curve = curve;
        app.path = crate::model::account_path(curve, 0);
        app.name = "demo".into();
        let screen = || test_ui::screen(440.0, 480.0);
        let draw = |app: &mut WalletApp, input| {
            test_ui::padded_panel(&ctx, input, 16, |ui| app.show_details(ui))
        };
        let out = draw(&mut app, screen());
        let mut click = screen();
        test_ui::click(
            &mut click,
            test_ui::text_rect(&out, label).left_bottom() + egui::vec2(50.0, 20.0),
        );
        draw(&mut app, click);
        let bytes = if curve == Curve::Ed25519 { 32 } else { 20 };
        let overlong = format!("0x{}deadbeef", "11".repeat(bytes));
        let mut paste = screen();
        paste.events.push(Event::Paste(overlong.clone()));
        let out = draw(&mut app, paste);
        assert_eq!(app.expected, overlong);
        let mut click = screen();
        test_ui::click(&mut click, test_ui::text_rect(&out, "Continue").center());
        draw(&mut app, click);
        assert_eq!(app.stage, Stage::Details);
        let padded = format!("0x{}{}", "11".repeat(bytes), " ".repeat(128));
        for (value, stage) in [
            (padded.as_str(), Stage::Details),
            ("0x123", Stage::Details),
            ("", Stage::Secrets),
        ] {
            app.expected = value.into();
            let output = draw(&mut app, screen());
            test_ui::text_rect(&output, label);
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&output, "Continue").center());
            draw(&mut app, click);
            assert_eq!(app.stage, stage);
            assert_eq!(app.message.is_empty(), stage == Stage::Secrets);
        }
    }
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
        let mut app = test_app();
        app.start_wallet_setup(WalletSetup::Import);
        app.curve = curve;
        app.path = crate::model::account_path(curve, 0);
        app.name = "demo".into();
        app.no_passphrase = true;
        app.import.paste_phrase(0, Some(WORDS)).unwrap();
        app.prepare_wallet().unwrap();
        assert_eq!(app.identifier, expected);
        app.expected = expected.into();
        app.prepare_wallet().unwrap();
        app.expected = format!("0x{}", "0".repeat(expected.len() - 2));
        assert_eq!(app.prepare_wallet().err(), Some(mismatch));
    }
}
