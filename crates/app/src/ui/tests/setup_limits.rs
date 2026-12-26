use super::import_phrase::{screen, select_all_input};
use super::*;

fn draw(app: &mut WalletApp, ctx: &egui::Context, input: egui::RawInput) -> egui::FullOutput {
    test_ui::padded_panel(ctx, input, 16, |ui| match app.stage {
        Stage::NewSigner => app.show_new_signer(ui, true),
        _ => app.show_details(ui),
    })
}

fn paste(app: &mut WalletApp, ctx: &egui::Context, label: &str, value: &str) {
    let out = draw(app, ctx, screen());
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, label).left_bottom() + egui::vec2(50.0, 20.0),
    );
    draw(app, ctx, click);
    let mut input = select_all_input();
    input.events.push(Event::Paste(value.into()));
    draw(app, ctx, input);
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
            for (value, stage) in [
                (format!("{valid}x"), Stage::Details),
                (valid.clone(), Stage::Secrets),
            ] {
                paste(&mut app, &ctx, label, &value);
                let out = draw(&mut app, &ctx, screen());
                let mut click = screen();
                test_ui::click(&mut click, test_ui::text_rect(&out, "Continue").center());
                draw(&mut app, &ctx, click);
                assert_eq!(app.stage, stage, "{setup:?} {label}");
                assert_eq!(app.message.is_empty(), stage == Stage::Secrets);
            }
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
        for suffix in ["x", " x"] {
            paste(&mut app, &ctx, label, &format!("{valid}{suffix}"));
            assert_eq!(
                app.signer_view.request().validate(),
                Err(WalletError::Input)
            );
        }
        paste(&mut app, &ctx, label, &valid);
        app.signer_view.request().validate().unwrap();
    }
    let name = "a".repeat(62);
    paste(
        &mut app,
        &ctx,
        "Signer Name",
        &format!("\u{3000}{name}\u{3000}"),
    );
    assert_eq!(app.signer_view.request().name, name);
}
