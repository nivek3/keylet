use super::import_form::WORDS;
use super::*;

fn screen() -> egui::RawInput {
    test_ui::screen(920.0, 740.0)
}

// Exercise the full browser including competing focus targets and the native gate.
fn draw(app: &mut WalletApp, ctx: &egui::Context, mut raw: egui::RawInput) -> egui::FullOutput {
    eframe::App::raw_input_hook(app, ctx, &mut raw);
    test_ui::padded_panel(ctx, raw, 0, |ui| {
        app.wallet_browser(ui, ctx, ctx.input(|i| i.focused));
        app.clipboard_gate.set_blocked(app.blocks_clipboard());
    })
}

fn form(id: Id) -> (WalletApp, egui::Context) {
    let mut app = test_app();
    let ctx = test_ui::context();
    app.name = "demo".into();
    app.stage = Stage::Secrets;
    app.import.paste_phrase(0, Some(WORDS)).unwrap();
    app.import.mnemonic.visible_until = Some(Instant::now() + Duration::from_secs(60));
    draw(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(id));
    draw(&mut app, &ctx, screen());
    (app, ctx)
}

fn paste(app: &mut WalletApp, text: &str) {
    app.clipboard.copy(text).unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
}

#[test]
fn pending_shortening_ignores_edits_and_shortcuts_until_escape_or_focus_loss() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    let full = format!("{WORDS} {WORDS}");
    app.import.paste_phrase(0, Some(&full)).unwrap();
    app.import.paste_phrase(0, Some("bad paste")).unwrap_err();
    *app.passphrase = "fixture".into();
    *app.repeated_passphrase = "fixture".into();
    for blur in [false, true] {
        for label in ["24 words", "12 words"] {
            let out = draw(&mut app, &ctx, screen());
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
            draw(&mut app, &ctx, click);
        }
        let out = draw(&mut app, &ctx, screen());
        test_ui::text_rect(&out, "This will clear 12 filled fields.");
        assert!(!out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if matches!(t.galley.text(), "test" | "junk" | "fixture"))
        ));
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        assert!(app.import.mnemonic.visible_until.is_none());
        paste(&mut app, WORDS);
        let mut edit = screen();
        edit.events.push(Event::Text("x".into()));
        edit.events.push(Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        test_ui::press(&mut edit, egui::Key::Tab);
        draw(&mut app, &ctx, edit);
        assert!(app.pending_navigation.is_none());
        assert!(!app.import.has_pending_input());
        let mut cancel = screen();
        // If cancellation and a click arrive together, never discard the draft.
        test_ui::click(
            &mut cancel,
            test_ui::text_rect(&out, "Remove words").center(),
        );
        if blur {
            cancel
                .events
                .extend([Event::WindowFocused(false), Event::WindowFocused(true)]);
        } else {
            test_ui::press(&mut cancel, egui::Key::Escape);
        }
        draw(&mut app, &ctx, cancel);
        draw(&mut app, &ctx, screen());
        assert_eq!(app.import.mnemonic.phrase().unwrap().as_str(), full);
        assert_eq!(app.passphrase.as_str(), "fixture");
        assert_eq!(app.repeated_passphrase.as_str(), "fixture");
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    }
}

#[test]
fn changed_board_never_displays_or_submits_an_unrequested_value() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    paste(&mut app, "today");
    app.clipboard.copy("coffee").unwrap();
    let out = draw(&mut app, &ctx, screen());
    assert!(
        !out.shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="coffee"))
    );
    assert_eq!(app.import.phrase().err(), Some(WalletError::Mnemonic));
    assert_eq!(app.import.mnemonic.words[0].as_str(), "test");

    let (mut app, ctx) = form(Id::new("passphrase"));
    let mut raw = screen();
    paste(&mut app, "first");
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut raw, egui::Key::Tab);
    paste(&mut app, "second");
    draw(&mut app, &ctx, raw);
    draw(&mut app, &ctx, screen());
    assert!(app.passphrase.is_empty());
    assert_eq!(app.repeated_passphrase.as_str(), "second");
    assert_eq!(app.import.failed_passphrases(), [true, false]);
    assert!(app.prepare_wallet().is_err());
}

#[test]
fn focus_and_selection_are_independent_of_frame_boundaries() {
    // Try every partition of the three actions over one, two or three frames.
    for backward in [false, true] {
        for split in 0..4 {
            let start = if backward {
                Id::new("repeat-passphrase")
            } else {
                ImportPhrase::id(10)
            };
            let (mut app, ctx) = form(start);
            if backward {
                *app.passphrase = "old".into();
                *app.repeated_passphrase = "old".into();
            }
            let mut raw = screen();
            for step in 0..2 {
                let (key, modifiers) = match (backward, step) {
                    (true, 0) => (egui::Key::Tab, egui::Modifiers::SHIFT),
                    (true, 1) => (egui::Key::A, egui::Modifiers::COMMAND),
                    _ => (egui::Key::Tab, egui::Modifiers::NONE),
                };
                for pressed in [true, false] {
                    raw.events.push(Event::Key {
                        key,
                        modifiers,
                        pressed,
                        physical_key: Some(key),
                        repeat: false,
                    });
                }
                if split & (1 << step) != 0 {
                    draw(&mut app, &ctx, raw);
                    raw = screen();
                }
            }
            paste(&mut app, "coffee");
            let out = draw(&mut app, &ctx, raw);
            assert!(
                !out.shapes
                    .iter()
                    .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="coffee"))
            );
            draw(&mut app, &ctx, screen());
            assert_eq!(
                app.passphrase.as_str(),
                "coffee",
                "backward={backward} split={split}"
            );
            assert_eq!(
                app.repeated_passphrase.as_str(),
                if backward { "old" } else { "" }
            );
            assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
        }
    }
}

#[test]
fn shrinking_grid_keeps_a_target_for_the_next_replacement() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    app.no_passphrase = true;
    app.import
        .paste_phrase(0, Some(&"abstract ".repeat(24)))
        .unwrap();
    draw(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(23)));
    draw(&mut app, &ctx, screen());
    paste(&mut app, "invalid length");
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.mnemonic.words.len(), 24);
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    paste(&mut app, WORDS);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, WORDS);
    draw(&mut app, &ctx, screen());
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(ImportPhrase::id(11))
    );
    let replacement = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    paste(&mut app, replacement);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, replacement);
}

#[test]
fn click_and_first_character_repair_a_failed_word_in_one_frame() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    *app.import.mnemonic.words[11] = "jun".into();
    paste(&mut app, "two words");
    draw(&mut app, &ctx, screen());
    assert!(app.import_blocked());
    let out = draw(&mut app, &ctx, screen());
    let mut raw = screen();
    test_ui::click(
        &mut raw,
        test_ui::text_rect(&out, "jun").right_center() + egui::vec2(2., 0.),
    );
    test_ui::press(&mut raw, egui::Key::K);
    raw.events.push(Event::Text("k".into()));
    draw(&mut app, &ctx, raw);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.mnemonic.words[11].as_str(), "junk");
    assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
}

#[test]
fn click_then_tab_chain_starts_from_clicked_cell_without_prior_focus() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    ctx.memory_mut(|m| m.surrender_focus(ImportPhrase::id(0)));
    let out = draw(&mut app, &ctx, screen());
    assert_eq!(ctx.memory(egui::Memory::focused), None);
    let mut raw = screen();
    test_ui::click(&mut raw, test_ui::text_rect(&out, "11").center());
    test_ui::press(&mut raw, egui::Key::Tab);
    test_ui::press(&mut raw, egui::Key::Tab);
    paste(&mut app, "coffee");
    draw(&mut app, &ctx, raw);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
    assert_eq!(app.passphrase.as_str(), "coffee");
}

#[test]
fn text_on_either_side_of_a_click_stays_in_its_own_field() {
    let (mut app, ctx) = form(Id::new("passphrase"));
    let out = draw(&mut app, &ctx, screen());
    let mut raw = screen();
    raw.events.push(Event::Text("coffee".into()));
    test_ui::click(&mut raw, test_ui::text_rect(&out, "01").center());
    raw.events.push(Event::Text("a".into()));
    draw(&mut app, &ctx, raw);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.passphrase.as_str(), "coffee");
    assert_eq!(app.import.mnemonic.words[0].as_str(), "atest");
}

#[test]
fn unmatched_native_key_cannot_shift_paste_across_tab() {
    let (mut app, ctx) = form(ImportPhrase::id(11));
    let mut raw = screen();
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut raw, egui::Key::Tab);
    paste(&mut app, "coffee");
    // Only AppKit sees this key-down, as when the input method consumes it.
    assert!(!app.clipboard_gate.simulate_key("", 0, false));
    draw(&mut app, &ctx, raw);
    assert_eq!(app.import.mnemonic.words[11].as_str(), "junk");
    assert!(app.passphrase.is_empty());
    assert!(app.import_blocked());
    paste(&mut app, "coffee");
    draw(&mut app, &ctx, screen());
    assert_eq!(app.passphrase.as_str(), "coffee");
    assert!(!app.import_blocked());
}

#[test]
fn focus_bounce_drops_queued_and_native_pastes_but_keeps_failures() {
    let (mut app, ctx) = form(Id::new("passphrase"));
    app.import.paste_phrase(0, None).unwrap_err();
    app.import
        .record_passphrase_paste(0, Err(WalletError::Input));
    paste(&mut app, "queued");
    let mut raw = screen();
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
    assert!(app.import.has_pending_input());

    paste(&mut app, "later");
    let mut bounce = screen();
    bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
    draw(&mut app, &ctx, bounce);
    assert!(!app.import.has_pending_input());
    assert!(app.clipboard_gate.take_pastes(0).next().is_none());
    assert!(app.import.mnemonic.visible_until.is_none());
    draw(&mut app, &ctx, screen());
    assert!(app.passphrase.is_empty());
    assert_eq!(app.import.failed_passphrases(), [true, false]);
    app.import.record_passphrase_paste(0, Ok(()));
    assert_eq!(app.import.ready().err(), Some(WalletError::Mnemonic));
}
