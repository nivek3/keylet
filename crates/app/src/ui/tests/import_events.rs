use super::import_phrase::{
    WORDS, click_label, import_app, passphrase_errors, queue_paste, type_passphrases,
};
use super::*;
use egui::{ImeEvent, Key, Modifiers};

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
    let (mut app, ctx) = import_app();
    app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
    app.import
        .mnemonic
        .reveal_until(Instant::now() + Duration::from_secs(60));
    draw(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(id));
    draw(&mut app, &ctx, screen());
    (app, ctx)
}

#[test]
fn pending_shortening_ignores_edits_and_shortcuts_until_escape_or_focus_loss() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    let full = format!("{WORDS} {WORDS}");
    app.import.mnemonic.paste(0, Some(&full)).unwrap();
    app.import.mnemonic.paste(0, Some("bad paste")).unwrap_err();
    type_passphrases(&mut app, &ctx, ["fixture"; 2]);
    for blur in [false, true] {
        for label in ["24 words", "12 words"] {
            let out = draw(&mut app, &ctx, screen());
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
            draw(&mut app, &ctx, click);
        }
        let out = draw(&mut app, &ctx, screen());
        test_ui::text_rect(&out, "This will clear 12 filled fields.");
        assert!(!labels(&out).any(|s| matches!(s, "test" | "junk" | "fixture")));
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        assert!(app.import.mnemonic.visible_until().is_none());
        queue_paste(&mut app, WORDS);
        let mut edit = screen();
        edit.events.push(Event::Text("x".into()));
        edit.events
            .push(test_ui::key_event(Key::N, Modifiers::COMMAND));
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
        assert_eq!(app.import.passphrase.values(), ["fixture"; 2]);
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    }
}

#[test]
fn changed_board_never_displays_or_submits_an_unrequested_value() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    queue_paste(&mut app, "today");
    app.clipboard.copy("coffee").unwrap();
    let out = draw(&mut app, &ctx, screen());
    assert!(!labels(&out).any(|s| s == "coffee"));
    assert_eq!(app.import.phrase().err(), Some(WalletError::Mnemonic));
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "test");

    let (mut app, ctx) = form(Id::new("passphrase"));
    let mut raw = screen();
    queue_paste(&mut app, "first");
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut raw, egui::Key::Tab);
    queue_paste(&mut app, "second");
    draw(&mut app, &ctx, raw);
    let out = draw(&mut app, &ctx, screen());
    assert_eq!(app.import.passphrase.values(), ["", "second"]);
    assert_eq!(passphrase_errors(&out), [true, false]);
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
                type_passphrases(&mut app, &ctx, ["old"; 2]);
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
            queue_paste(&mut app, "coffee");
            let out = draw(&mut app, &ctx, raw);
            assert!(!labels(&out).any(|s| s == "coffee"));
            draw(&mut app, &ctx, screen());
            assert_eq!(
                app.import.passphrase.values()[0],
                "coffee",
                "backward={backward} split={split}"
            );
            assert_eq!(
                app.import.passphrase.values()[1],
                if backward { "old" } else { "" }
            );
            assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
            assert_eq!(
                ctx.memory(egui::Memory::focused),
                Some(Id::new("passphrase"))
            );
            assert!(!app.import.has_pending_input());
        }
    }
}

#[test]
fn shrinking_grid_keeps_a_target_for_the_next_replacement() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    click_label(&mut app, &ctx, "No passphrase");
    app.import
        .mnemonic
        .paste(0, Some(&"abstract ".repeat(24)))
        .unwrap();
    draw(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(23)));
    draw(&mut app, &ctx, screen());
    queue_paste(&mut app, "invalid length");
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.mnemonic.word_count(), 24);
    assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
    queue_paste(&mut app, WORDS);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, WORDS);
    draw(&mut app, &ctx, screen());
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(ImportPhrase::id(11))
    );
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(3)));
    let replacement = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    queue_paste(&mut app, replacement);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.prepare_wallet().unwrap().mnemonic, replacement);
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(3)));
}

#[test]
fn click_and_first_character_repair_a_failed_word_in_one_frame() {
    let (mut app, ctx) = form(ImportPhrase::id(0));
    app.import.mnemonic.paste(11, Some("jun")).unwrap();
    queue_paste(&mut app, "two words");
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
    assert_eq!(app.import.mnemonic.words()[11].as_str(), "junk");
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
    queue_paste(&mut app, "coffee");
    draw(&mut app, &ctx, raw);
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.phrase().unwrap().as_str(), WORDS);
    assert_eq!(app.import.passphrase.values()[0], "coffee");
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
    assert_eq!(app.import.passphrase.values()[0], "coffee");
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "atest");
}

#[test]
fn unmatched_native_key_cannot_shift_paste_across_tab() {
    let (mut app, ctx) = form(ImportPhrase::id(11));
    let mut raw = screen();
    assert!(!app.clipboard_gate.simulate_key("\t", 48, false));
    test_ui::press(&mut raw, egui::Key::Tab);
    queue_paste(&mut app, "coffee");
    // Only AppKit sees this key-down, as when the input method consumes it.
    assert!(!app.clipboard_gate.simulate_key("", 0, false));
    draw(&mut app, &ctx, raw);
    assert_eq!(app.import.mnemonic.words()[11].as_str(), "junk");
    assert_eq!(app.import.passphrase.values()[0], "");
    assert!(app.import_blocked());
    queue_paste(&mut app, "coffee");
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.passphrase.values()[0], "coffee");
    assert!(!app.import_blocked());
}

#[test]
fn focus_bounce_drops_queued_and_native_pastes_but_keeps_failures() {
    let (mut app, ctx) = form(Id::new("passphrase"));
    app.import.mnemonic.paste(0, None).unwrap_err();
    queue_paste(&mut app, "invalid\n");
    draw(&mut app, &ctx, screen());
    queue_paste(&mut app, "queued");
    let mut raw = screen();
    eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
    assert!(app.import.has_pending_input());

    queue_paste(&mut app, "later");
    let mut bounce = screen();
    bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
    draw(&mut app, &ctx, bounce);
    assert!(!app.import.has_pending_input());
    assert!(app.clipboard_gate.take_pastes(0).next().is_none());
    assert!(app.import.mnemonic.visible_until().is_none());
    let out = draw(&mut app, &ctx, screen());
    assert_eq!(app.import.passphrase.values()[0], "");
    assert_eq!(passphrase_errors(&out), [true, false]);
    ctx.memory_mut(|m| m.request_focus(Id::new("passphrase")));
    queue_paste(&mut app, "retry");
    draw(&mut app, &ctx, screen());
    assert_eq!(app.import.ready().err(), Some(WalletError::Mnemonic));
}

fn begin_composition() -> egui::RawInput {
    let mut input = screen();
    input.events.extend([
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit("candidate".into())),
    ]);
    input
}

fn wallet_editor(stage: Stage, setup: WalletSetup, id: Id) -> (WalletApp, egui::Context) {
    let (mut app, ctx) = import_app();
    app.stage = stage;
    app.setup = setup;
    draw(&mut app, &ctx, screen());
    ctx.memory_mut(|m| m.request_focus(id));
    draw(&mut app, &ctx, screen());
    assert!(ctx.memory(|m| m.has_focus(id)));
    (app, ctx)
}

#[test]
fn wallet_editor_keeps_private_edits_out_of_search_and_undo() {
    use Stage::{Confirm, Secrets};
    use WalletSetup::{Create, Import};
    let search = Id::new(wallets::SEARCH_ID);
    let [first, second] = passphrase::PASSPHRASE_IDS.map(Id::new);
    let word = ImportPhrase::id(11);
    let backup = Id::new("backup-word-0");
    for (stage, setup, owner) in [
        (Secrets, Create, first),
        (Secrets, Import, second),
        (Secrets, Import, word),
        (Confirm, Create, backup),
    ] {
        let delayed = owner != first;
        let (mut app, ctx) = wallet_editor(stage, setup, owner);
        let mut edit = screen();
        if delayed {
            draw(&mut app, &ctx, begin_composition());
        } else {
            edit.events.push(Event::Text("alpha".into()));
        }
        if owner == word {
            edit.events
                .push(test_ui::key_event(Key::F, Modifiers::COMMAND));
        } else {
            let rect = ctx.read_response(search).unwrap().rect;
            let pos = if owner == backup {
                rect.left_center() - egui::vec2(6., 0.)
            } else {
                rect.center()
            };
            test_ui::click(&mut edit, pos);
        }
        if delayed {
            draw(&mut app, &ctx, edit);
            draw(&mut app, &ctx, screen());
            edit = screen();
            edit.events.extend([
                Event::Ime(ImeEvent::Disabled),
                Event::Ime(ImeEvent::Commit("alpha".into())),
                Event::Ime(ImeEvent::Disabled),
            ]);
        }
        edit.events.push(Event::Text("beta".into()));
        let out = draw(&mut app, &ctx, edit);
        assert_eq!(app.search, "beta");
        test_ui::text_rect(&out, "beta");
        assert!(ctx.memory(|m| m.has_focus(search)));
        let [pass, repeat] = app.import.passphrase.values();
        for (field, value) in [
            (first, pass),
            (second, repeat),
            (word, app.import.mnemonic.words()[11].as_str()),
            (backup, app.backup_confirmation.words[0].as_str()),
        ] {
            assert_eq!(value, if owner == field { "alpha" } else { "" });
        }
        for modifiers in [Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT] {
            let mut undo = screen();
            undo.events.push(test_ui::key_event(Key::Z, modifiers));
            let out = draw(&mut app, &ctx, undo);
            assert!(!labels(&out).any(|s| s.contains("alpha") || s.contains("candidate")));
            assert!(matches!(app.search.as_str(), "" | "beta"));
        }
    }
}

#[test]
fn wallet_editor_drops_old_compositions_without_blocking_a_fresh_search() {
    for (leave, queued) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut app, ctx) =
            wallet_editor(Stage::Secrets, WalletSetup::Import, ImportPhrase::id(0));
        let mut compose = screen();
        if queued {
            compose.events.extend([
                Event::Text("x".into()),
                test_ui::key_event(Key::Tab, Modifiers::NONE),
            ]);
        }
        compose.events.extend(begin_composition().events);
        draw(&mut app, &ctx, compose);
        assert_eq!(app.import.has_pending_input(), queued);
        if leave {
            app.navigate_back(Stage::Details);
        } else {
            let mut blur = screen();
            blur.events
                .extend([Event::WindowFocused(false), Event::WindowFocused(true)]);
            draw(&mut app, &ctx, blur);
        }
        let mut find = screen();
        find.events
            .push(test_ui::key_event(Key::F, Modifiers::COMMAND));
        draw(&mut app, &ctx, find);
        let mut late = screen();
        late.events.extend([
            Event::Ime(ImeEvent::Disabled),
            Event::Ime(ImeEvent::Commit("alpha".into())),
            Event::Ime(ImeEvent::Disabled),
        ]);
        draw(&mut app, &ctx, late);
        assert_eq!(app.search, "");
        assert_eq!(
            app.import.mnemonic.words()[0].as_str(),
            if queued && !leave { "x" } else { "" }
        );
        let mut fresh = begin_composition();
        fresh.events.extend([
            Event::Ime(ImeEvent::Disabled), // cancel
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Commit("beta".into())),
            Event::Ime(ImeEvent::Disabled),
        ]);
        draw(&mut app, &ctx, fresh);
        assert_eq!(app.search, "beta");
    }
}

#[test]
fn wallet_editor_tab_keeps_both_edits_in_display_order() {
    for stage in [Stage::Secrets, Stage::Confirm] {
        let ids = match stage {
            Stage::Secrets => passphrase::PASSPHRASE_IDS,
            _ => ["backup-word-0", "backup-word-11"],
        }
        .map(Id::new);
        for (index, modifiers) in [(0, Modifiers::NONE), (1, Modifiers::SHIFT)] {
            let (mut app, ctx) = wallet_editor(stage, WalletSetup::Create, ids[index]);
            // Verify the displayed order, independent of the numbered labels.
            if stage == Stage::Confirm {
                app.backup_confirmation.order.swap(1, 11);
            }
            let mut edit = screen();
            edit.events.extend([
                Event::Text("alpha".into()),
                test_ui::key_event(Key::Tab, modifiers),
                Event::Text("omega".into()),
            ]);
            draw(&mut app, &ctx, edit);
            draw(&mut app, &ctx, screen());
            let values = match stage {
                Stage::Secrets => app.import.passphrase.values(),
                _ => [0, 11].map(|i| app.backup_confirmation.words[i].as_str()),
            };
            assert_eq!(values[index], "alpha");
            assert_eq!(values[1 - index], "omega");
            assert_eq!(ctx.memory(egui::Memory::focused), Some(ids[1 - index]));
        }
    }
}

#[test]
fn consecutive_clicks_do_not_steal_the_previous_edit() {
    let first = Id::new("passphrase");
    let second = Id::new("repeat-passphrase");
    let (mut app, ctx) = form(first);
    for id in [second, first] {
        ctx.memory_mut(|m| m.request_focus(id));
        let mut fill = screen();
        fill.events.push(Event::Text("alpha".into()));
        draw(&mut app, &ctx, fill);
    }
    draw(&mut app, &ctx, screen());
    let second = ctx.read_response(second).unwrap().rect.center();
    let mut edit = screen();
    for pos in [second, egui::pos2(2., 2.)] {
        edit.events
            .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
        edit.events.push(Event::Text("beta".into()));
        test_ui::click(&mut edit, pos);
    }
    draw(&mut app, &ctx, edit);
    for _ in 0..3 {
        draw(&mut app, &ctx, screen());
    }
    assert_eq!(app.import.passphrase.values(), ["beta"; 2]);
    assert!(!app.import.has_pending_input());
}

#[test]
fn wallet_focus_split_word_does_not_reclaim_focus_after_find() {
    for delayed in [false, true] {
        let (mut app, ctx) =
            wallet_editor(Stage::Secrets, WalletSetup::Import, ImportPhrase::id(0));
        let mut edit = screen();
        if delayed {
            draw(&mut app, &ctx, begin_composition());
        } else {
            edit.events.push(Event::Text("alpha ".into()));
        }
        edit.events
            .push(test_ui::key_event(Key::F, Modifiers::COMMAND));
        edit.events.push(Event::Text("beta".into()));
        draw(&mut app, &ctx, edit);
        if delayed {
            let mut late = screen();
            late.events
                .push(Event::Ime(ImeEvent::Commit("alpha ".into())));
            draw(&mut app, &ctx, late);
        }
        let mut more = screen();
        more.events.push(Event::Text("gamma".into()));
        draw(&mut app, &ctx, more);
        assert_eq!(app.search, "betagamma");
        assert_eq!(app.import.mnemonic.words()[0].as_str(), "alpha");
        assert_eq!(app.import.mnemonic.words()[1].as_str(), "");
    }
}

#[test]
fn wallet_focus_search_can_tab_after_typing() {
    let search = Id::new(wallets::SEARCH_ID);
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
        let (mut app, ctx) = wallet_editor(Stage::Secrets, WalletSetup::Import, search);
        let mut edit = screen();
        edit.events.extend([
            Event::Text("alpha".into()),
            test_ui::key_event(Key::Tab, modifiers),
        ]);
        draw(&mut app, &ctx, edit);
        draw(&mut app, &ctx, screen());
        assert_eq!(app.search, "alpha");
        assert!(!ctx.memory(|m| m.has_focus(search)));
    }
}

#[test]
fn wallet_focus_click_places_the_caret_between_selection_and_find() {
    for find in [false, true] {
        let field = Id::new("passphrase");
        let (mut app, ctx) = wallet_editor(Stage::Secrets, WalletSetup::Create, field);
        let mut fill = screen();
        fill.events.push(Event::Text("alpha".into()));
        draw(&mut app, &ctx, fill);
        let mut edit = screen();
        edit.events
            .push(test_ui::key_event(Key::A, Modifiers::COMMAND));
        test_ui::click(
            &mut edit,
            ctx.read_response(field).unwrap().rect.left_center() + egui::vec2(1., 0.),
        );
        edit.events.push(Event::Text("x".into()));
        if find {
            edit.events.extend([
                test_ui::key_event(Key::F, Modifiers::COMMAND),
                Event::Text("beta".into()),
            ]);
        }
        draw(&mut app, &ctx, edit);
        for _ in 0..3 {
            draw(&mut app, &ctx, screen());
        }
        assert_eq!(app.import.passphrase.values()[0], "xalpha");
        assert_eq!(app.search, if find { "beta" } else { "" });
    }
}

#[test]
fn wallet_focus_search_background_release_accepts_fresh_text() {
    let (mut app, ctx) = wallet_editor(
        Stage::Confirm,
        WalletSetup::Create,
        Id::new("backup-word-0"),
    );
    let mut press = screen();
    let rect = ctx.read_response(Id::new(wallets::SEARCH_ID)).unwrap().rect;
    test_ui::click(&mut press, rect.left_center() - egui::vec2(6., 0.));
    let mut release = screen();
    release
        .events
        .extend([press.events.pop().unwrap(), Event::Text("beta".into())]);
    draw(&mut app, &ctx, press);
    draw(&mut app, &ctx, release);
    assert_eq!(app.search, "beta");
}

#[test]
fn wallet_focus_only_the_active_word_can_advance_after_a_delayed_commit() {
    let (mut app, ctx) = wallet_editor(Stage::Secrets, WalletSetup::Import, ImportPhrase::id(7));
    draw(&mut app, &ctx, begin_composition());
    ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
    let mut input = screen();
    input.events.extend([
        Event::Ime(ImeEvent::Commit("alpha ".into())),
        Event::Text("beta ".into()),
    ]);
    draw(&mut app, &ctx, input);
    assert_eq!(app.import.mnemonic.words()[7].as_str(), "alpha");
    assert_eq!(app.import.mnemonic.words()[0].as_str(), "beta");
    assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
}

#[test]
fn wallet_focus_cli_find_has_no_search_to_receive_input() {
    let (mut app, ctx) = import_app();
    app.session = Session::Import;
    let render = |app: &mut WalletApp, events: Vec<Event>| {
        let mut input = screen();
        input.events = events;
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        test_ui::padded_panel(&ctx, input, 16, |ui| app.page_content(ui, &ctx, true));
    };
    let id = Id::new("passphrase");
    render(&mut app, vec![]);
    ctx.memory_mut(|m| m.request_focus(id));
    render(
        &mut app,
        vec![
            Event::Text("alpha".into()),
            test_ui::key_event(Key::F, Modifiers::COMMAND),
            Event::Text("beta".into()),
        ],
    );
    render(&mut app, vec![Event::Text("gamma".into())]);
    assert_eq!(app.import.passphrase.values()[0], "alphabetagamma");
    assert!(ctx.memory(|m| m.has_focus(id)));
}

#[test]
fn wallet_editor_ignores_composition_started_while_losing_focus() {
    for modal in [false, true] {
        let (mut app, ctx) =
            wallet_editor(Stage::Secrets, WalletSetup::Create, Id::new("passphrase"));
        let mut interrupted = begin_composition();
        if modal {
            app.pending_navigation = Some(PendingNavigation::OpenSettings);
        } else {
            interrupted
                .events
                .extend([Event::WindowFocused(false), Event::WindowFocused(true)]);
        }
        draw(&mut app, &ctx, interrupted);
        app.pending_navigation = None;
        let mut find = screen();
        find.events
            .push(test_ui::key_event(Key::F, Modifiers::COMMAND));
        draw(&mut app, &ctx, find);
        let mut late = screen();
        late.events.extend([
            Event::Ime(ImeEvent::Disabled),
            Event::Ime(ImeEvent::Commit("alpha".into())),
            Event::Ime(ImeEvent::Disabled),
            Event::Text("beta".into()),
        ]);
        draw(&mut app, &ctx, late);
        assert_eq!(app.import.passphrase.values(), [""; 2]);
        assert_eq!(app.search, "beta");
    }
}

#[test]
fn backup_rejects_truncated_words_until_replaced() {
    let mut app = backup_app(WORDS);
    app.stage = Stage::Confirm;
    let ctx = test_ui::context();
    draw(&mut app, &ctx, screen());
    let edit = |app: &mut WalletApp, index, events| {
        ctx.memory_mut(|m| m.request_focus(Id::new(BackupConfirmation::field_name(index))));
        let mut raw = screen();
        raw.events = events;
        draw(app, &ctx, raw)
    };
    let mut words = WORDS.split_whitespace();
    let last = words.next_back().unwrap();
    for (index, word) in words.enumerate() {
        edit(&mut app, index, vec![Event::Text(word.into())]);
    }
    let verify = |app: &mut WalletApp| {
        let phrase = app.backup_confirmation.phrase()?;
        app.pending.as_mut().unwrap().confirm(&phrase)
    };
    let padded = format!("{last:<4096}");
    let out = edit(&mut app, 11, vec![Event::Text(format!("{padded} wrong"))]);
    assert!(!labels(&out).any(|label| label.contains(last)));
    assert_eq!(verify(&mut app), Err(WalletError::Input));
    let cmd = |key| test_ui::key_event(key, Modifiers::COMMAND);
    let delete = || test_ui::key_event(Key::Backspace, Modifiers::NONE);
    // Removing padding below the limit cannot restore a lost suffix.
    edit(&mut app, 0, vec![]);
    edit(&mut app, 11, vec![delete(); 5]);
    assert_eq!(verify(&mut app), Err(WalletError::Input));

    // One excess byte is retained for editing, but must count before trimming.
    edit(
        &mut app,
        11,
        vec![cmd(Key::A), Event::Text(format!("{padded} "))],
    );
    assert_eq!(verify(&mut app), Err(WalletError::Input));
    edit(&mut app, 11, vec![delete()]);
    assert!(verify(&mut app).is_ok());

    edit(
        &mut app,
        11,
        vec![
            cmd(Key::A),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Commit(format!(
                "{last}{}wrong",
                "\u{3000}".repeat(4200)
            ))),
            Event::Ime(ImeEvent::Disabled),
            cmd(Key::Z),
            cmd(Key::Y),
        ],
    );
    assert_eq!(verify(&mut app), Err(WalletError::Input));
    edit(&mut app, 11, vec![cmd(Key::A), Event::Text(last.into())]);
    assert!(verify(&mut app).is_ok());

    edit(&mut app, 0, vec![Event::Text("x".repeat(8192))]);
    app.return_to_wallets();
    assert!(app.pending.is_none());
    assert!(
        app.backup_confirmation
            .words
            .iter()
            .all(|word| word.complete().is_ok_and(str::is_empty))
    );
}
