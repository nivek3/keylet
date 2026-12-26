use super::*;

#[test]
fn signer_import_masks_paste_previews_public_identity_and_discards_input() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.start_new_signer();
    app.signer_view.name = "bot".into();
    let screen = || test_ui::screen(414.0, 640.0);
    let draw = |app: &mut WalletApp, mut input: egui::RawInput, focused| {
        input.focused = focused;
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        test_ui::padded_panel(&ctx, input, 16, |ui| {
            app.show_new_signer(ui, ctx.input(|i| i.focused));
        })
    };
    let click = |app: &mut WalletApp, target| {
        let output = draw(app, screen(), true);
        let mut input = screen();
        test_ui::click(&mut input, test_ui::text_rect(&output, target).center());
        draw(app, input, true);
    };
    click(&mut app, "Import Key");
    assert!(app.blocks_clipboard());
    let mut raw = screen();
    raw.events = vec![Event::Copy, Event::Cut, Event::Paste("ignored".into())];
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
    assert_eq!(raw.events, []);
    let fixture = "11".repeat(32);
    // A valid key padded to the byte limit must not hide a typed suffix.
    app.clipboard.copy(&format!("{fixture:<4096}")).unwrap();
    let empty = "Keep the original key backed up. Paste leaves your clipboard unchanged.";
    for (preview, next) in [
        ("Verify Solana Address", "secp256k1 (EVM / BTC)"),
        ("Verify Compressed Public Key", "Random Key"),
    ] {
        click(&mut app, "Paste");
        let output = draw(&mut app, screen(), true);
        test_ui::text_rect(&output, preview);
        assert!(test_ui::text_rect(&output, "Import Signer").right() <= 414.0);
        assert!(!labels(&output).any(|label| label.contains(&fixture)));
        ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
        let mut edit = screen();
        test_ui::press(&mut edit, egui::Key::End);
        edit.events.push(Event::Text("xy".into()));
        test_ui::press(&mut edit, egui::Key::Backspace);
        test_ui::text_rect(
            &draw(&mut app, edit, true),
            "Check the private key and selected curve.",
        );

        let mut correct = screen();
        test_ui::press(&mut correct, egui::Key::Backspace);
        test_ui::text_rect(&draw(&mut app, correct, true), preview);
        let mut large = screen();
        large.events.push(Event::Text("界".repeat(10000)));
        test_ui::press(&mut large, egui::Key::Backspace);
        let invalid = draw(&mut app, large, true);
        assert!(!labels(&invalid).any(|label| label == preview));
        assert!(labels(&invalid).any(|label| label.contains("Clear or replace")));
        click(&mut app, "Paste");
        test_ui::text_rect(&draw(&mut app, screen(), true), preview);
        draw(&mut app, screen(), false);
        test_ui::text_rect(&draw(&mut app, screen(), true), empty);
        click(&mut app, "Paste");
        let mut bounce = screen();
        bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
        draw(&mut app, bounce, true);
        test_ui::text_rect(&draw(&mut app, screen(), true), empty);
        click(&mut app, "Paste");
        app.signer_view.exportable = true;
        click(&mut app, next);
        assert!(!app.signer_view.exportable);
        if !app.importing_signer() {
            assert!(!app.blocks_clipboard());
            click(&mut app, "Import Key");
        }
        test_ui::text_rect(&draw(&mut app, screen(), true), empty);
    }
    app.clipboard.copy("invalid").unwrap();
    click(&mut app, "Paste");
    test_ui::text_rect(
        &draw(&mut app, screen(), true),
        "Check the private key and selected curve.",
    );
    click(&mut app, "Import Signer");
    assert_eq!(app.stage, Stage::NewSigner);
    click(&mut app, "Cancel");
    assert!(!app.blocks_clipboard());
    assert_eq!(app.stage, Stage::Wallets);
    // Inspect the discarded form before a new setup can reset it again.
    test_ui::text_rect(&draw(&mut app, screen(), true), empty);
}
