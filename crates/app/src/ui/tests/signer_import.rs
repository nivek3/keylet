use super::import_phrase::{key_input, select_all_input};
use super::*;
use egui::ImeEvent::{Commit, Disabled, Enabled, Preedit};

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

fn signer_edit_form() -> (WalletApp, egui::Context, egui::Pos2) {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.start_new_signer();
    app.signer_view.name = "demo".into();
    let out = draw_signer(&mut app, &ctx, vec![]);
    let mut input = egui::RawInput::default();
    test_ui::click(&mut input, test_ui::text_rect(&out, "Import Key").center());
    let out = draw_signer(&mut app, &ctx, input.events);
    ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
    (app, ctx, test_ui::text_rect(&out, "demo").right_center())
}

fn draw_signer(app: &mut WalletApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    let mut raw = test_ui::screen(414.0, 640.0);
    raw.events = events;
    raw.predicted_dt = 1.0; // Independent clicks, not a double click.
    eframe::App::raw_input_hook(app, ctx, &mut raw);
    test_ui::padded_panel(ctx, raw, 16, |ui| {
        app.show_new_signer(ui, ctx.input(|i| i.focused));
    })
}

#[test]
fn signer_edit_keeps_text_on_each_side_of_a_click_in_its_own_field() {
    let (mut app, ctx, name) = signer_edit_form();
    let mut input = egui::RawInput::default();
    input.events.push(Event::Text("fixture".into()));
    test_ui::click(&mut input, name);
    input.events.push(Event::Text("x".into()));
    let out = draw_signer(&mut app, &ctx, input.events);
    assert!(!labels(&out).any(|s| s.contains("fixture")));
    test_ui::text_rect(&out, "demox");
    test_ui::text_rect(&out, "Check the private key and selected curve.");
    draw_signer(&mut app, &ctx, vec![]);
    for (key, expected) in [(egui::Key::Z, "demo"), (egui::Key::Y, "demox")] {
        let command = key_input(key, egui::Modifiers::COMMAND);
        let out = draw_signer(&mut app, &ctx, command.events);
        test_ui::text_rect(&out, expected);
        assert!(!labels(&out).any(|s| s.contains("fixture")));
    }
}

#[test]
fn signer_edit_keeps_selection_and_corrections_before_pointer_down() {
    let (mut app, ctx, name) = signer_edit_form();
    draw_signer(&mut app, &ctx, vec![Event::Text("previous".into())]);
    let mut input = select_all_input();
    input.events.push(Event::Text("xyz".into()));
    test_ui::press(&mut input, egui::Key::Backspace);
    test_ui::click(&mut input, name);
    let release = input.events.pop().unwrap();
    input.events.push(Event::Text("b".into()));
    let out = draw_signer(&mut app, &ctx, input.events);
    test_ui::text_rect(&out, "••");
    test_ui::text_rect(&out, "demob");

    draw_signer(&mut app, &ctx, vec![release]);
    let key = ctx
        .read_response(Id::new("signer-import"))
        .unwrap()
        .rect
        .right_center()
        - egui::vec2(1.0, 0.0);
    let mut input = egui::RawInput::default();
    input.events.push(Event::Text("c".into()));
    test_ui::click(&mut input, key);
    input.events.pop();
    input.events.push(Event::Text("fixture".into()));
    let out = draw_signer(&mut app, &ctx, input.events);
    test_ui::text_rect(&out, "demobc");
    test_ui::text_rect(&out, "•••••••••");
}

#[test]
fn signer_edit_composition_stays_with_its_origin_until_commit_or_cancellation() {
    for split in [false, true] {
        for cancel in [false, true] {
            let (mut app, ctx, name) = signer_edit_form();
            let mut input = egui::RawInput::default();
            input
                .events
                .extend([Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))]);
            if split {
                draw_signer(&mut app, &ctx, std::mem::take(&mut input.events));
            }
            test_ui::click(&mut input, name);
            if split {
                draw_signer(&mut app, &ctx, std::mem::take(&mut input.events));
            }
            input.events.push(Event::Ime(Disabled));
            if cancel {
                draw_signer(&mut app, &ctx, std::mem::take(&mut input.events));
            } else {
                input
                    .events
                    .extend([Event::Ime(Commit("fixture".into())), Event::Ime(Disabled)]);
            }
            input.events.push(Event::Ime(Commit("a".into())));
            let out = draw_signer(&mut app, &ctx, input.events);
            test_ui::text_rect(&out, "demoa");
            if cancel {
                test_ui::text_rect(
                    &out,
                    "Keep the original key backed up. Paste leaves your clipboard unchanged.",
                );
            } else {
                test_ui::text_rect(&out, "•••••••");
            }
        }
    }
}

#[test]
fn signer_edit_tab_keeps_the_preceding_commit() {
    let (mut app, ctx, name) = signer_edit_form();
    let mut input = egui::RawInput::default();
    test_ui::click(&mut input, name);
    draw_signer(&mut app, &ctx, input.events);
    let mut input = egui::RawInput::default();
    input
        .events
        .push(Event::Ime(egui::ImeEvent::Commit("x".into())));
    test_ui::press(&mut input, egui::Key::Tab);
    let out = draw_signer(&mut app, &ctx, input.events);
    test_ui::text_rect(&out, "demox");
}

#[test]
fn signer_edit_can_switch_twice_in_one_frame() {
    let (mut app, ctx, name) = signer_edit_form();
    let key = ctx
        .read_response(Id::new("signer-import"))
        .unwrap()
        .rect
        .center();
    let mut input = egui::RawInput::default();
    test_ui::click(&mut input, key);
    input
        .events
        .push(Event::Ime(egui::ImeEvent::Commit("fixture".repeat(1000))));
    test_ui::press(&mut input, egui::Key::Backspace);
    test_ui::click(&mut input, name);
    let out = draw_signer(&mut app, &ctx, input.events);
    test_ui::text_rect(&out, "demo");
    assert!(labels(&out).any(|s| s.contains("Clear or replace")));
}

fn screen() -> egui::RawInput {
    test_ui::screen(960.0, 680.0)
}

fn signer_window(ctx: &egui::Context) -> impl FnMut(egui::RawInput) -> egui::FullOutput + '_ {
    let mut app = test_app();
    app.start_new_signer();
    let mut draw = move |mut raw: egui::RawInput| {
        eframe::App::raw_input_hook(&mut app, ctx, &mut raw);
        test_ui::padded_panel(ctx, raw, 0, |ui| app.wallet_browser(ui, ctx, true))
    };
    let first = draw(screen());
    let mut click = screen();
    test_ui::click(
        &mut click,
        test_ui::text_rect(&first, "Import Key").center(),
    );
    draw(click);
    draw
}

#[test]
fn signer_edit_search_receives_only_the_text_after_the_click() {
    let ctx = test_ui::context();
    let mut draw = signer_window(&ctx);
    let search = ctx
        .read_response(Id::new("wallet-search"))
        .unwrap()
        .rect
        .center();
    ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
    let mut raw = screen();
    raw.events.push(Event::Text("fixture".into()));
    test_ui::click(&mut raw, search);
    raw.events.push(Event::Text("query".into()));
    let out = draw(raw);
    test_ui::text_rect(&out, "query");
    test_ui::text_rect(&out, "•••••••");

    let mut escape = screen();
    escape.events.push(Event::Ime(egui::ImeEvent::Disabled));
    test_ui::press(&mut escape, egui::Key::Escape);
    let cleared = draw(escape);
    test_ui::text_rect(&cleared, "•••••••");
    let cleared = draw(screen());
    test_ui::text_rect(&cleared, "Search");

    let icon = ctx
        .read_response(Id::new("wallet-search-background"))
        .unwrap()
        .rect
        .left_center()
        + egui::vec2(4., 0.);
    ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
    let mut input = screen();
    test_ui::click(&mut input, icon);
    input.events.push(Event::Text("icon".into()));
    test_ui::text_rect(&draw(input), "icon");
    let mut compose = screen();
    compose
        .events
        .extend([Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))]);
    draw(compose);
    let mut escape = screen();
    escape.events.extend([
        Event::Ime(Disabled),
        Event::Ime(Commit("v".into())),
        Event::Ime(Disabled),
    ]);
    test_ui::press(&mut escape, egui::Key::Escape);
    draw(escape);
    let cleared = draw(screen());
    test_ui::text_rect(&cleared, "Search");
    test_ui::text_rect(&cleared, "•••••••");

    ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
    let mut find = screen();
    find.events.push(Event::Text("x".into()));
    find.events
        .extend(key_input(egui::Key::F, egui::Modifiers::COMMAND).events);
    find.events.push(Event::Text("find".into()));
    test_ui::text_rect(&draw(find), "find");
    let mut typing = screen();
    typing.events.push(Event::Text("more".into()));
    let out = draw(typing);
    test_ui::text_rect(&out, "findmore");
    test_ui::text_rect(&out, "••••••••");
    test_ui::text_rect(&out, "Import Key");
}

#[test]
fn signer_edit_is_discarded_when_the_curve_changes_in_the_same_frame() {
    let (mut app, ctx, _) = signer_edit_form();
    for (target, edit) in [
        ("secp256k1 (EVM / BTC)", Event::Text("fixture".into())),
        (
            "Ed25519 (Solana)",
            Event::Ime(egui::ImeEvent::Commit("fixture".into())),
        ),
    ] {
        let out = draw_signer(&mut app, &ctx, vec![]);
        ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
        let mut input = egui::RawInput::default();
        input.events.push(edit);
        test_ui::click(&mut input, test_ui::text_rect(&out, target).center());
        let out = draw_signer(&mut app, &ctx, input.events);
        test_ui::text_rect(
            &out,
            "Keep the original key backed up. Paste leaves your clipboard unchanged.",
        );
    }
}

#[test]
fn signer_edit_late_commit_after_focus_loss_is_discarded() {
    let (mut app, ctx, name) = signer_edit_form();
    draw_signer(
        &mut app,
        &ctx,
        vec![Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))],
    );
    let mut input = egui::RawInput::default();
    test_ui::click(&mut input, name);
    draw_signer(&mut app, &ctx, input.events);
    draw_signer(
        &mut app,
        &ctx,
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
    );
    let out = draw_signer(
        &mut app,
        &ctx,
        vec![
            Event::Ime(Disabled),
            Event::Ime(Commit("fixture".into())),
            Event::Ime(Disabled),
            Event::Text("x".into()),
        ],
    );
    test_ui::text_rect(&out, "demox");
}

#[test]
fn signer_edit_uses_the_intermediate_click_position() {
    let (mut app, ctx, _) = signer_edit_form();
    let out = draw_signer(&mut app, &ctx, vec![]);
    let key = ctx
        .read_response(Id::new("signer-import"))
        .unwrap()
        .rect
        .center();
    let mut input = egui::RawInput::default();
    test_ui::click(
        &mut input,
        test_ui::text_rect(&out, "demo").left_center() + egui::vec2(1., 0.),
    );
    input.events.push(Event::Text("x".into()));
    test_ui::click(&mut input, key);
    let out = draw_signer(&mut app, &ctx, input.events);
    test_ui::text_rect(&out, "xdemo");
}

#[test]
fn signer_edit_delayed_commit_survives_only_for_an_existing_field() {
    for (source, change, expected) in [
        ("signer-import", "Random Key", "x"),
        ("wallet-search", "secp256k1 (EVM / BTC)", "fixturex"),
        ("wallet-search", "Random Key", "fixturex"),
    ] {
        let ctx = test_ui::context();
        let mut draw = signer_window(&ctx);
        ctx.memory_mut(|m| m.request_focus(Id::new(source)));
        let mut compose = screen();
        compose
            .events
            .extend([Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))]);
        let out = draw(compose);
        let mut input = screen();
        test_ui::click(&mut input, test_ui::text_rect(&out, change).center());
        draw(input);
        let mut input = screen();
        test_ui::click(
            &mut input,
            ctx.read_response(Id::new("wallet-search"))
                .unwrap()
                .rect
                .center(),
        );
        draw(input);
        let mut late = screen();
        late.events.extend([
            Event::Ime(Disabled),
            Event::Ime(Commit("fixture".into())),
            Event::Ime(Disabled),
            Event::Text("x".into()),
        ]);
        let out = draw(late);
        test_ui::text_rect(&out, expected);
        if change == "Random Key" {
            let mut import = screen();
            test_ui::click(&mut import, test_ui::text_rect(&out, "Import Key").center());
            draw(import);
            ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
            let mut key = screen();
            key.events.push(Event::Ime(Commit("again".into())));
            let out = draw(key);
            test_ui::text_rect(&out, expected);
            test_ui::text_rect(&out, "•••••");
        }
    }
}

#[test]
fn signer_edit_escape_dismisses_an_empty_search_candidate_before_returning() {
    for split in [false, true] {
        let ctx = test_ui::context();
        let mut draw = signer_window(&ctx);
        ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
        let mut key = screen();
        key.events.push(Event::Text("draft".into()));
        draw(key);
        ctx.memory_mut(|m| m.request_focus(Id::new("wallet-search")));
        let mut compose = screen();
        compose
            .events
            .extend([Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))]);
        draw(compose);
        let mut cancel = screen();
        cancel.events.push(Event::Ime(Disabled));
        if split {
            draw(cancel);
            cancel = screen();
        }
        test_ui::press(&mut cancel, egui::Key::Escape);
        draw(cancel);
        test_ui::text_rect(&draw(screen()), "•••••");
        let mut back = screen();
        test_ui::press(&mut back, egui::Key::Escape);
        draw(back);
        assert!(!labels(&draw(screen())).any(|s| s == "Import Key"));
    }
}

#[test]
fn signer_edit_clearing_search_ends_its_composition_before_a_new_key_commit() {
    for escape in [false, true] {
        let ctx = test_ui::context();
        let mut draw = signer_window(&ctx);
        ctx.memory_mut(|m| m.request_focus(Id::new("wallet-search")));
        let mut query = screen();
        query.events.push(Event::Text("query".into()));
        draw(query);
        let mut compose = screen();
        compose
            .events
            .extend([Event::Ime(Enabled), Event::Ime(Preedit("candidate".into()))]);
        draw(compose);
        let mut clear = screen();
        if escape {
            test_ui::press(&mut clear, egui::Key::Escape);
        } else {
            let bar = ctx
                .read_response(Id::new("wallet-search-background"))
                .unwrap()
                .rect;
            test_ui::click(&mut clear, bar.right_center() - egui::vec2(16., 0.));
        }
        draw(clear);
        test_ui::text_rect(&draw(screen()), "Search");
        ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
        let mut commit = screen();
        commit.events.push(Event::Ime(Commit("fixture".into())));
        let out = draw(commit);
        test_ui::text_rect(&out, "Search");
        test_ui::text_rect(&out, "•••••••");
    }
}

#[test]
fn signer_edit_search_background_only_takes_its_own_release() {
    let ctx = test_ui::context();
    let mut draw = signer_window(&ctx);
    draw(screen());
    let key = ctx
        .read_response(Id::new("signer-import"))
        .unwrap()
        .rect
        .center();
    let search = ctx
        .read_response(Id::new("wallet-search-background"))
        .unwrap()
        .rect
        .left_center()
        + egui::vec2(4., 0.);
    let mut input = screen();
    test_ui::click(&mut input, key);
    input.events.push(Event::Text("alpha".into()));
    test_ui::click(&mut input, search);
    input.events.push(Event::Text("beta".into()));
    let out = draw(input);
    test_ui::text_rect(&out, "beta");
    test_ui::text_rect(&out, "•••••");
    assert!(!labels(&out).any(|s| s.contains("alpha")));

    let mut again = screen();
    again.events.push(Event::Text("x".into()));
    test_ui::click(&mut again, search);
    again.events.push(Event::Text("y".into()));
    test_ui::text_rect(&draw(again), "betaxy");
    assert!(ctx.memory(|m| m.has_focus(Id::new("wallet-search"))));
}

#[test]
fn signer_name_edits_follow_each_click_in_order() {
    for visit_key in [true, false] {
        let (mut app, ctx, name) = signer_edit_form();
        let mut raw = egui::RawInput::default();
        test_ui::click(&mut raw, name);
        let out = draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
        let start = test_ui::text_rect(&out, "demo").left_center() + egui::vec2(1., 0.);
        raw.events.push(Event::Text("x".into()));
        if visit_key {
            let key = ctx
                .read_response(Id::new("signer-import"))
                .unwrap()
                .rect
                .center();
            test_ui::click(&mut raw, key);
            raw.events.push(Event::Text("fixture".into()));
        }
        test_ui::click(&mut raw, start);
        raw.events.push(Event::Text("y".into()));
        let out = draw_signer(&mut app, &ctx, raw.events);
        assert_eq!(
            app.signer_view.name.complete(),
            Ok("ydemox"),
            "visit_key={visit_key}"
        );
        test_ui::text_rect(&out, "ydemox");
        assert!(!labels(&out).any(|s| s.contains("fixture")));
        if visit_key {
            test_ui::text_rect(&out, "•••••••");
        }
    }
}

#[test]
fn signer_name_selection_keeps_distinct_clicks_separate() {
    for (double, visit_key) in [(true, false), (true, true), (false, false)] {
        let (mut app, ctx, name) = signer_edit_form();
        let mut raw = egui::RawInput::default();
        let out = draw_signer(&mut app, &ctx, vec![]);
        let start = test_ui::text_rect(&out, "demo").left_center() + egui::vec2(1., 0.);
        test_ui::click(&mut raw, name);
        if double {
            draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
        }
        raw.events.push(Event::Text("x".into()));
        if visit_key {
            let key = ctx
                .read_response(Id::new("signer-import"))
                .unwrap()
                .rect
                .center();
            test_ui::click(&mut raw, key);
            raw.events.push(Event::Text("fixture".into()));
        }
        if double {
            test_ui::click(&mut raw, start);
        }
        test_ui::click(&mut raw, start);
        raw.events.push(Event::Text("y".into()));
        draw_signer(&mut app, &ctx, raw.events);
        assert_eq!(
            app.signer_view.name.complete(),
            Ok(if double { "y" } else { "ydemox" })
        );
    }
}

#[test]
fn signer_private_click_uses_last_position_before_input() {
    let (mut app, ctx, name) = signer_edit_form();
    draw_signer(&mut app, &ctx, vec![Event::Text("fixture".into())]);
    let id = Id::new("signer-import");
    let rect = ctx.read_response(id).unwrap().rect;
    let mut raw = screen();
    test_ui::click(&mut raw, rect.center());
    test_ui::click(&mut raw, name);
    test_ui::click(&mut raw, rect.left_center() + egui::vec2(1., 0.));
    raw.events.push(Event::Text("x".into()));
    test_ui::click(&mut raw, name);
    let out = draw_signer(&mut app, &ctx, raw.events);
    test_ui::text_rect(&out, "••••••••");
    assert_eq!(
        egui::TextEdit::load_state(&ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap()
            .primary
            .index,
        1
    );
}

#[test]
fn search_keeps_edits_before_the_first_caret_click() {
    for find in [true, false] {
        let ctx = test_ui::context();
        let mut draw = signer_window(&ctx);
        ctx.memory_mut(|m| m.request_focus(Id::new("signer-import")));
        draw(screen());
        let mut raw = screen();
        if find {
            raw.events
                .push(test_ui::key_event(egui::Key::F, egui::Modifiers::COMMAND));
        } else {
            let icon = ctx
                .read_response(Id::new("wallet-search-background"))
                .unwrap()
                .rect
                .left_center()
                + egui::vec2(4., 0.);
            test_ui::click(&mut raw, icon);
        }
        raw.events.push(Event::Text("x".into()));
        let search = ctx
            .read_response(Id::new("wallet-search"))
            .unwrap()
            .rect
            .center();
        test_ui::click(&mut raw, search);
        raw.events.push(Event::Text("y".into()));
        test_ui::text_rect(&draw(raw), "xy");
    }
}

#[test]
fn only_nearby_consecutive_clicks_select_a_word() {
    for (visit_key, clicks, expected) in [
        (true, 1, "alpha betax"),
        (false, 1, "xalpha beta"),
        (true, 2, "alpha x"),
    ] {
        let (mut app, ctx, _) = signer_edit_form();
        app.signer_view.name = "alpha beta".into();
        let out = draw_signer(&mut app, &ctx, vec![]);
        let rect = test_ui::text_rect(&out, "alpha beta");
        let mut raw = screen();
        test_ui::click(&mut raw, rect.right_center());
        let caret = if visit_key {
            let key = ctx.read_response(Id::new("signer-import")).unwrap().rect;
            test_ui::click(&mut raw, key.center());
            rect.right_center()
        } else {
            rect.left_center() + egui::vec2(1., 0.)
        };
        for _ in 0..clicks {
            test_ui::click(&mut raw, caret);
        }
        raw.events.push(Event::Text("x".into()));
        draw_signer(&mut app, &ctx, raw.events);
        assert_eq!(app.signer_view.name.complete(), Ok(expected));
    }
}

#[test]
fn signer_name_keeps_both_tab_directions_in_edit_order() {
    use egui::{Key, Modifiers};
    for (leave, back) in [
        (Modifiers::NONE, Modifiers::SHIFT),
        (Modifiers::SHIFT, Modifiers::NONE),
    ] {
        for (split, while_away) in [
            (false, None),
            (true, None),
            (true, Some(Event::Text("out".into()))),
            (
                true,
                Some(test_ui::key_event(Key::Backspace, Modifiers::NONE)),
            ),
        ] {
            let (mut app, ctx, name) = signer_edit_form();
            let mut raw = screen();
            test_ui::click(&mut raw, name);
            raw.events
                .extend([Event::Text("x".into()), test_ui::key_event(Key::Tab, leave)]);
            if split {
                draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
            }
            raw.events.extend(while_away);
            raw.events.extend([
                test_ui::key_event(Key::Tab, back),
                Event::Ime(Commit("文".into())),
            ]);
            let out = draw_signer(&mut app, &ctx, raw.events);
            test_ui::text_rect(&out, "demox文");
        }
    }
}

#[test]
fn leaving_name_and_clicking_key_keeps_focus_on_the_key() {
    use egui::{Key, Modifiers};
    for shift in [Modifiers::SHIFT, Modifiers::NONE] {
        let (mut app, ctx, name) = signer_edit_form();
        let key = ctx
            .read_response(Id::new("signer-import"))
            .unwrap()
            .rect
            .center();
        let mut raw = screen();
        test_ui::click(&mut raw, name);
        raw.events.extend([
            Event::Text("x".into()),
            test_ui::key_event(Key::Tab, shift),
            Event::Text("out".into()),
        ]);
        test_ui::click(&mut raw, key);
        raw.events.push(Event::Text("fixture".into()));
        draw_signer(&mut app, &ctx, raw.events);
        let out = draw_signer(&mut app, &ctx, vec![Event::Text("z".into())]);
        test_ui::text_rect(&out, "demox");
        test_ui::text_rect(&out, "••••••••");
        assert!(!labels(&out).any(|s| s.contains("fixture")));
    }
}

#[test]
fn tabbing_back_then_clicking_key_finishes_the_name_first() {
    use egui::{Key, Modifiers};
    let (mut app, ctx, name) = signer_edit_form();
    let mut raw = screen();
    test_ui::click(&mut raw, name);
    raw.events.push(Event::Text("x".into()));
    test_ui::press(&mut raw, Key::Tab);
    draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
    raw.events.extend([
        Event::Text("out".into()),
        test_ui::key_event(Key::Tab, Modifiers::SHIFT),
        Event::Text("y".into()),
    ]);
    let key = ctx
        .read_response(Id::new("signer-import"))
        .unwrap()
        .rect
        .center();
    test_ui::click(&mut raw, key);
    raw.events.push(Event::Text("fixture".into()));
    let out = draw_signer(&mut app, &ctx, raw.events);
    test_ui::text_rect(&out, "demoxy");
    test_ui::text_rect(&out, "•••••••");
    assert!(!labels(&out).any(|s| s.contains("fixture")));
}

#[test]
fn tab_sequence_returns_to_the_public_name_after_multiple_controls() {
    use egui::{Key, Modifiers};
    for (leave, back, split) in [
        (Modifiers::NONE, Modifiers::SHIFT, false),
        (Modifiers::NONE, Modifiers::SHIFT, true),
        (Modifiers::SHIFT, Modifiers::NONE, true),
    ] {
        let (mut app, ctx, name) = signer_edit_form();
        let mut raw = screen();
        test_ui::click(&mut raw, name);
        draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
        raw.events.push(Event::Text("x".into()));
        for _ in 0..2 {
            raw.events.push(test_ui::key_event(Key::Tab, leave));
        }
        if split {
            draw_signer(&mut app, &ctx, std::mem::take(&mut raw.events));
        }
        for _ in 0..2 {
            raw.events.push(Event::Text("outside".into()));
            raw.events.push(test_ui::key_event(Key::Tab, back));
        }
        raw.events.push(Event::Ime(Commit("y".into())));
        draw_signer(&mut app, &ctx, raw.events);
        assert_eq!(app.signer_view.name.complete(), Ok("demoxy"));
    }
}
