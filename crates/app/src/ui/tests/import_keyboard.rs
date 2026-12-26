use super::import_form::*;
use super::*;

#[test]
fn import_click_then_paste_uses_the_new_field_and_keeps_password_masked() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    app.import.mnemonic.visible_until = Some(Instant::now() + Duration::from_secs(60));
    let screen = || test_ui::screen(460.0, 670.0);
    let out = import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, "Passphrase (optional)").left_bottom() + egui::vec2(50.0, 20.0),
    );
    app.clipboard.copy("coffee").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    let out = import_frame(&mut app, &ctx, click);
    assert_eq!(app.passphrase.as_str(), "coffee");
    assert!(app.import.mnemonic.words[0].is_empty());
    assert!(
        !out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("coffee"))
        )
    );
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&out, "01").center() + egui::vec2(35.0, 0.0),
    );
    app.clipboard.copy("test").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    import_frame(&mut app, &ctx, click);
    let mut space = screen();
    space.events.push(Event::Text(" ".into()));
    import_frame(&mut app, &ctx, space);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "test");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
    assert_eq!(app.passphrase.as_str(), "coffee");
}

#[test]
fn import_paste_at_frame_start_follows_previous_shift_tab() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let screen = || test_ui::screen(460.0, 670.0);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("repeat-passphrase")));
    import_frame(&mut app, &ctx, screen());
    let mut previous = screen();
    previous.events.push(Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    });
    import_frame(&mut app, &ctx, previous);
    app.clipboard.copy("first").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    import_frame(&mut app, &ctx, screen());
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(Id::new("passphrase"))
    );
    assert_eq!(app.passphrase.as_str(), "first");
    assert!(app.repeated_passphrase.is_empty());
}

#[test]
fn import_tab_before_paste_in_both_directions() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    import_frame(&mut app, &ctx, test_ui::screen(460.0, 670.0));
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    for (modifiers, value) in [
        (egui::Modifiers::NONE, "second"),
        (egui::Modifiers::SHIFT, "first"),
    ] {
        let mut input = test_ui::screen(460.0, 670.0);
        input.events.push(Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        app.clipboard.copy(value).unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        import_frame(&mut app, &ctx, input);
    }
    assert_eq!(app.passphrase.as_str(), "first");
    assert_eq!(app.repeated_passphrase.as_str(), "second");
}

#[test]
fn import_select_all_paste_then_tab_preserves_order() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    *app.passphrase = "old".into();
    let screen = || test_ui::screen(460.0, 670.0);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    let mut input = select_all_input();
    app.clipboard.copy("replacement").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut input, egui::Key::Tab);
    import_frame(&mut app, &ctx, input);
    import_frame(&mut app, &ctx, screen());
    assert_eq!(app.passphrase.as_str(), "replacement");
    assert!(app.repeated_passphrase.is_empty());
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(Id::new("repeat-passphrase"))
    );
}

#[test]
fn import_paste_tab_paste_fills_both_fields_in_order() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let screen = || test_ui::screen(460.0, 600.0);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    app.clipboard.copy("fixture").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    let mut input = screen();
    test_ui::press(&mut input, egui::Key::Tab);
    import_frame(&mut app, &ctx, input);
    import_frame(&mut app, &ctx, screen());
    assert_eq!(app.passphrase.as_str(), "fixture");
    assert_eq!(app.repeated_passphrase.as_str(), "fixture");
}

#[test]
fn import_paste_precedes_tab_in_the_same_frame() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let screen = || test_ui::screen(460.0, 600.0);
    import_frame(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    import_frame(&mut app, &ctx, screen());
    app.clipboard.copy("fixture").unwrap();
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    let mut tab = screen();
    test_ui::press(&mut tab, egui::Key::Tab);
    import_frame(&mut app, &ctx, tab);
    assert_eq!(app.passphrase.as_str(), "fixture");
    assert!(app.repeated_passphrase.is_empty());
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(Id::new("repeat-passphrase"))
    );
}

#[test]
fn import_command_v_only_pastes_into_the_focused_secret() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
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
    assert!(app.import.mnemonic.words[0].is_empty());
    paste(&mut app, ImportPhrase::id(0), true);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "fixture");
    let passphrase = "  测试 passphrase  ";
    app.clipboard.copy(passphrase).unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.passphrase.as_str(), passphrase);
    assert!(app.repeated_passphrase.is_empty());
    paste(&mut app, Id::new("repeat-passphrase"), true);
    assert_eq!(app.repeated_passphrase.as_str(), passphrase);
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
    assert_eq!(app.repeated_passphrase.as_str(), "  new passphrase  ");
    for (key, code) in [("c", 8), ("x", 7)] {
        assert!(app.clipboard_gate.simulate_command_key(key, code));
        assert!(app.clipboard_gate.take_pastes(0).next().is_none());
    }
    app.clipboard.copy("invalid\npassphrase").unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.passphrase.as_str(), passphrase);
    assert_eq!(app.import.failed_passphrases(), [true, false]);
    app.clipboard.copy(&"a".repeat(4096)).unwrap();
    paste(&mut app, ImportPhrase::id(0), true);
    assert_eq!(app.import.mnemonic.words[0].as_str(), "fixture");
    app.setup = WalletSetup::Create;
    app.clipboard.copy("blocked").unwrap();
    paste(&mut app, Id::new("passphrase"), true);
    assert_eq!(app.passphrase.as_str(), passphrase);
}

#[test]
fn import_command_v_fills_masked_phrase_without_changing_clipboard() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::Secrets;
    let words = "test test test test test test\ntest test test test test junk";
    app.clipboard.copy(words).unwrap();
    let screen = || test_ui::screen(440.0, 480.0);
    let draw = |app: &mut WalletApp, input| import_frame(app, &ctx, input);
    let output = draw(&mut app, screen());
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&output, "05").center());
    draw(&mut app, click);
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(4)));
    assert!(app.clipboard_gate.simulate_command_key("v", 9));
    draw(&mut app, screen());
    let output = draw(&mut app, screen());
    assert_eq!(
        app.import.phrase().unwrap().as_str(),
        words.replace('\n', " ")
    );
    assert_eq!(app.clipboard.paste_text().unwrap().as_str(), words);
    assert!(app.passphrase.is_empty() && app.repeated_passphrase.is_empty());
    for shape in output.shapes {
        if let egui::Shape::Text(text) = shape.shape {
            assert!(!text.galley.text().contains("test"));
            assert!(!text.galley.text().contains("junk"));
            assert_ne!(text.galley.text(), "Paste");
        }
    }
}
