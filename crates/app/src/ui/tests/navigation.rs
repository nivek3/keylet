use super::*;

const BACK: egui::Pos2 = egui::pos2(239., 19.);

fn app_frame(
    app: &mut WalletApp,
    ctx: &egui::Context,
    mut input: egui::RawInput,
) -> egui::FullOutput {
    eframe::App::raw_input_hook(app, ctx, &mut input);
    ctx.run(input, |ctx| {
        eframe::App::update(app, ctx, &mut eframe::Frame::_new_kittest());
    })
}

fn screen() -> egui::RawInput {
    test_ui::screen(920., 640.)
}

fn click_label(out: &egui::FullOutput, label: &str) -> egui::RawInput {
    let mut input = screen();
    test_ui::click(&mut input, test_ui::text_rect(out, label).center());
    input
}

fn import_discard_prompt() -> (WalletApp, egui::Context, egui::FullOutput) {
    let mut app = import_phrase::import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    app.request_navigation(PendingNavigation::AddWallet);
    app_frame(&mut app, &ctx, screen());
    let prompt = app_frame(&mut app, &ctx, screen());
    (app, ctx, prompt)
}

#[test]
fn discard_requires_a_click_and_keep_editing_wins_across_frames() {
    let (mut app, ctx, prompt) = import_discard_prompt();
    let discard = test_ui::text_rect(&prompt, "Discard").center();
    let keep = test_ui::text_rect(&prompt, "Keep editing").center();
    let mut hover = click_label(&prompt, "Discard import?");
    hover.events.push(Event::PointerMoved(discard));
    app_frame(&mut app, &ctx, hover);
    test_ui::text_rect(&app_frame(&mut app, &ctx, screen()), "Discard import?");

    let mut down = screen();
    test_ui::pointer_down(&mut down, keep);
    app_frame(&mut app, &ctx, down);
    let mut up = screen();
    test_ui::pointer_up(&mut up, keep);
    test_ui::click(&mut up, discard);
    app_frame(&mut app, &ctx, up);
    let details = app_frame(&mut app, &ctx, screen());
    assert!(!labels(&details).any(|s| s == "Discard import?"));
    test_ui::text_rect(&details, "demo");
    assert_eq!(app.stage, Stage::Details);
}

#[test]
fn reopening_discard_ignores_clicks_from_before_it_appeared() {
    for split in [true, false] {
        let (mut app, ctx, prompt) = import_discard_prompt();
        app_frame(&mut app, &ctx, click_label(&prompt, "Keep editing"));
        assert!(app.pending_navigation.is_none());
        let discard = test_ui::text_rect(&prompt, "Discard").center();
        let mut reopen = screen();
        let mut next = screen();
        test_ui::pointer_down(&mut reopen, discard);
        test_ui::pointer_up(if split { &mut next } else { &mut reopen }, discard);
        reopen.events.push(shortcut(egui::Key::N));
        app_frame(&mut app, &ctx, reopen);
        app_frame(&mut app, &ctx, next);
        assert_eq!(app.stage, Stage::Details);
        let mut confirm = screen();
        test_ui::click(&mut confirm, discard);
        app_frame(&mut app, &ctx, confirm);
        assert_eq!(app.stage, Stage::Welcome);
    }
}

#[test]
fn releasing_discard_after_escape_cannot_confirm_the_next_destination() {
    let (mut app, ctx, out) = import_discard_prompt();
    let discard = test_ui::text_rect(&out, "Discard").center();
    let mut down = screen();
    test_ui::pointer_down(&mut down, discard);
    test_ui::press(&mut down, egui::Key::Escape);
    app_frame(&mut app, &ctx, down);
    assert!(app.pending_navigation.is_none());

    app.request_navigation(PendingNavigation::NewSigner);
    let mut up = screen();
    test_ui::pointer_up(&mut up, discard);
    app_frame(&mut app, &ctx, up);
    test_ui::text_rect(&app_frame(&mut app, &ctx, screen()), "Discard import?");
    assert_eq!(app.stage, Stage::Details);
}

#[test]
fn escape_keeps_the_wallet_draft_and_discard_opens_the_original_target() {
    use egui::Key;
    for (setup, title) in [
        (WalletSetup::Create, "Discard wallet setup?"),
        (WalletSetup::Import, "Discard import?"),
    ] {
        let mut app = test_app();
        app.wallets.push(WalletSummary::named("other".into()));
        app.start_wallet_setup(setup);
        app.name = "demo".into();
        let ctx = test_ui::context();
        // This choice survives Back to Details, but belongs to this draft only.
        app.stage = Stage::Secrets;
        import_phrase::click_label(&mut app, &ctx, "No passphrase");
        click_back(&mut app, &ctx);
        assert_eq!(app.import.passphrase.validated(), Ok(""));

        let draw = |app: &mut WalletApp, input| app_frame(app, &ctx, input);
        let prompt = |app: &mut WalletApp| {
            let target = Some(PendingNavigation::SelectWallet("other".into()));
            app.select_wallet("other".into());
            // The toolbar may still receive a click before the modal's first frame.
            let mut back = screen();
            test_ui::click(&mut back, BACK);
            draw(app, back);
            assert_eq!(app.stage, Stage::Details);
            assert!(app.pending_navigation == target);
            for key in [Key::N, Key::Comma] {
                let mut input = screen();
                input.events.push(shortcut(key));
                test_ui::text_rect(&draw(app, input), title);
                assert!(app.pending_navigation == target);
            }
        };

        draw(&mut app, screen());
        prompt(&mut app);
        let mut cancel = screen();
        test_ui::press(&mut cancel, Key::Escape);
        draw(&mut app, cancel);
        let details = draw(&mut app, screen());
        assert!(!labels(&details).any(|s| s == title));
        test_ui::text_rect(&details, "demo");
        assert!(app.pending_navigation.is_none());
        assert!(app.selected_wallet.is_none());
        assert_eq!(app.stage, Stage::Details);
        assert_eq!(app.setup, setup);
        assert_eq!(app.name.complete(), Ok("demo"));
        assert_eq!(app.import.passphrase.validated(), Ok(""));

        prompt(&mut app);
        let out = draw(&mut app, screen());
        draw(&mut app, click_label(&out, "Discard"));
        draw(&mut app, screen());
        assert_eq!(app.stage, Stage::Wallets);
        assert_eq!(app.selected_wallet.as_deref(), Some("other"));
        assert!(app.pending_navigation.is_none());
        assert_eq!(app.import.passphrase.validated(), Err(WalletError::Input));

        app.start_wallet_setup(setup);
        let fresh = draw(&mut app, screen());
        test_ui::text_rect(&fresh, "Wallet name");
        assert_eq!(app.name.complete(), Ok(""));
    }
}

#[test]
fn sidebar_click_and_shortcut_leave_for_the_first_destination() {
    enum Action {
        ClickRow,
        ClickBlank,
        MoveToRow,
        MoveToBlank,
        Add,
    }
    use Action::{Add, ClickBlank, ClickRow, MoveToBlank, MoveToRow};

    for (actions, destination) in [
        (&[ClickRow, Add][..], Stage::Wallets),
        (&[Add, ClickRow], Stage::Welcome),
        (&[ClickRow, Add, ClickBlank], Stage::Wallets),
        (&[ClickBlank, Add, ClickRow], Stage::Welcome),
        (&[ClickRow, MoveToBlank, Add], Stage::Wallets),
        (&[ClickBlank, MoveToRow, Add], Stage::Welcome),
    ] {
        let mut app = backup_app();
        app.wallets.push(WalletSummary::named("other".into()));
        let ctx = test_ui::context();
        let draw = |app: &mut WalletApp, mut input: egui::RawInput| {
            // Keep the synthetic backup window out of system secure input.
            input.focused = false;
            app_frame(app, &ctx, input)
        };
        let out = draw(&mut app, screen());
        let mut input = screen();
        let row = test_ui::text_rect(&out, "other").center();
        let blank = egui::pos2(100., 600.);
        for action in actions {
            match action {
                ClickRow => test_ui::click(&mut input, row),
                ClickBlank => test_ui::click(&mut input, blank),
                MoveToRow => input.events.push(Event::PointerMoved(row)),
                MoveToBlank => input.events.push(Event::PointerMoved(blank)),
                Add => input.events.push(shortcut(egui::Key::N)),
            }
        }
        draw(&mut app, input);
        let out = draw(&mut app, screen());
        test_ui::text_rect(&out, "Discard wallet setup?");
        assert!(app.pending.is_some());
        draw(&mut app, click_label(&out, "Discard"));
        assert!(app.pending.is_none());
        assert_eq!(app.stage, destination);
        if destination == Stage::Wallets {
            assert_eq!(app.selected_wallet.as_deref(), Some("other"));
        }
    }
}

#[test]
fn first_navigation_shortcut_owns_the_prompt_across_frame_boundaries() {
    use egui::{Key, Modifiers};
    for (keys, target) in [
        ([Key::N, Key::Comma], PendingNavigation::AddWallet),
        ([Key::Comma, Key::N], PendingNavigation::OpenSettings),
    ] {
        for per_frame in [1, 2] {
            let mut app = import_phrase::import_details(Curve::Secp256k1);
            let ctx = test_ui::context();
            for batch in keys.chunks(per_frame) {
                let mut input = screen();
                test_ui::press(&mut input, Key::N);
                input.events.extend(
                    batch
                        .iter()
                        .map(|&key| test_ui::key_event(key, Modifiers::COMMAND | Modifiers::SHIFT)),
                );
                browser(&mut app, &ctx, input);
                assert_eq!(app.stage, Stage::Details);
                assert!(app.pending_navigation.as_ref() == Some(&target), "{keys:?}");
                assert_eq!(ctx.input(|i| i.num_presses(Key::N)), 1);
            }
        }
    }
}

#[test]
fn exit_discards_the_unsaved_wallet_and_its_clipboard_copy() {
    let mut app = backup_app();
    app.clipboard.copy("draft fixture").unwrap();
    eframe::App::on_exit(&mut app, None);
    assert!(app.pending.is_none());
    assert!(app.clipboard.paste_text().is_err());
}

#[test]
fn switching_wallets_defers_selection_only_during_setup() {
    for stage in [
        Stage::Details,
        Stage::Secrets,
        Stage::Reveal,
        Stage::Backup,
        Stage::Confirm,
    ] {
        let mut app = test_app();
        app.stage = stage;
        app.clipboard.copy("draft fixture").unwrap();
        app.select_wallet("other".into());
        assert_eq!(app.stage, stage);
        assert!(app.selected_wallet.is_none());
        assert!(app.pending_navigation == Some(PendingNavigation::SelectWallet("other".into())));
        assert!(app.clipboard.paste_text().is_err());
    }

    for stage in [
        Stage::Welcome,
        Stage::Wallets,
        Stage::Signers,
        Stage::NewSigner,
        Stage::DeleteSigner,
        Stage::Settings,
        Stage::Success(WalletOutcome::BackupVerified),
        Stage::Success(WalletOutcome::BackupSkipped),
        Stage::Success(WalletOutcome::Imported),
        Stage::ViewPhrase,
        Stage::Delete,
        Stage::Fatal,
    ] {
        let mut app = test_app();
        app.stage = stage;
        app.select_wallet("other".into());
        assert_eq!(app.selected_wallet.as_deref(), Some("other"), "{stage:?}");
        assert!(app.pending_navigation.is_none());
    }
}

fn browser(app: &mut WalletApp, ctx: &egui::Context, input: egui::RawInput) -> egui::FullOutput {
    test_ui::padded_panel(ctx, input, 0, |ui| app.wallet_browser(ui, ctx, true))
}

pub(super) fn click_back(app: &mut WalletApp, ctx: &egui::Context) -> egui::FullOutput {
    let mut click = screen();
    browser(app, ctx, click.clone());
    test_ui::click(&mut click, BACK);
    browser(app, ctx, click)
}

fn return_from_settings(
    app: &mut WalletApp,
    ctx: &egui::Context,
    screen: egui::RawInput,
    via: Back,
) {
    let query = app.search.clone();
    let mut open = screen.clone();
    open.events.push(shortcut(egui::Key::Comma));
    let settings = browser(app, ctx, open);
    assert_eq!(app.stage, Stage::Settings);
    assert_eq!(app.search, query);
    test_ui::text_rect(&settings, "Settings");

    let mut back = screen.clone();
    match via {
        Back::Toolbar => test_ui::click(&mut back, BACK),
        Back::Escape => test_ui::press(&mut back, egui::Key::Escape),
    }
    browser(app, ctx, back);
    // A lingering signer-only filter can redirect the next frame to Signers.
    let home = browser(app, ctx, screen);
    assert_eq!(app.stage, Stage::Wallets);
    assert_eq!(app.search, "");
    test_ui::text_rect(&home, "bot");
}

#[test]
fn settings_returns_to_wallets_from_either_section_without_a_query() {
    for source in [Stage::Wallets, Stage::Signers] {
        for via in [Back::Toolbar, Back::Escape] {
            let mut app = app_with_signers();
            app.stage = source;
            app.selected_signer = Some("bot".into());
            let ctx = test_ui::context();
            browser(&mut app, &ctx, screen());
            assert_eq!(app.stage, source);
            return_from_settings(&mut app, &ctx, screen(), via);
        }
    }
}

#[test]
fn leaving_settings_clears_signer_search_and_accepts_the_next_edit() {
    for via in [Back::Toolbar, Back::Escape] {
        for (screen, query, events) in [
            (
                test_ui::screen(660., 440.),
                "bot",
                vec![Event::Text("bot".into())],
            ),
            (screen(), "bo", test_ui::ime_preedit("bo").into()),
        ] {
            let mut app = app_with_signers();
            app.wallets.push(WalletSummary::named("trading".into()));
            let ctx = test_ui::context();
            let search = Id::new("wallet-search");
            let find = |app: &mut WalletApp, events| {
                let mut focus = screen.clone();
                focus.events.push(shortcut(egui::Key::F));
                browser(app, &ctx, focus);
                let mut input = screen.clone();
                input.events = events;
                browser(app, &ctx, input);
            };
            let cursor = || {
                TextEdit::load_state(&ctx, search)
                    .unwrap()
                    .cursor
                    .char_range()
            };
            find(&mut app, events);
            assert_eq!(app.search, query);
            assert_eq!(app.stage, Stage::Signers);
            assert!(cursor().is_some());

            ctx.memory_mut(|memory| memory.surrender_focus(search));
            return_from_settings(&mut app, &ctx, screen.clone(), via);
            assert!(cursor().is_none(), "stale search cursor");
            find(&mut app, test_ui::ime_preedit("z").into());
            assert_eq!(app.search, "z");
        }
    }
}

#[test]
fn toolbar_steps_back_through_setup_while_escape_leaves_it_alone() {
    for start in [Stage::Backup, Stage::Confirm] {
        let mut app = backup_app();
        app.stage = start;
        if start == Stage::Backup {
            app.backup_visible_until = Some(Instant::now() + Duration::from_secs(60));
        } else {
            app.backup_confirmation.words[0].insert_text(&"x".repeat(8192), 0);
            assert!(app.backup_confirmation.words[0].complete().is_err());
        }
        app.clipboard.copy("draft fixture").unwrap();
        let ctx = test_ui::context();
        for (destination, title) in [
            (Stage::Reveal, "Seed phrase"),
            (Stage::Secrets, "New wallet"),
            (Stage::Details, "New wallet"),
            (Stage::Welcome, "Add to Keylet"),
        ] {
            let current = app.stage;
            let mut input = screen();
            test_ui::press(&mut input, egui::Key::Escape);
            browser(&mut app, &ctx, input);
            assert_eq!(app.stage, current);

            let out = click_back(&mut app, &ctx);
            assert_eq!(app.stage, destination);
            assert_eq!(labels(&out).filter(|&s| s == title).count(), 1, "{title}");
            assert!(
                app.backup_confirmation.words[0]
                    .complete()
                    .is_ok_and(str::is_empty)
            );
            assert!(app.backup_visible_until.is_none());
            assert!(app.clipboard.paste_text().is_err());
            assert_eq!(
                app.pending.as_ref().map(PendingWallet::phrase),
                (destination == Stage::Reveal).then_some(WORDS)
            );
        }
    }
}

#[test]
fn opening_discard_and_cancelling_backup_in_one_frame_keeps_the_backup() {
    let mut app = backup_app();
    let ctx = test_ui::context();
    let mut input = screen();
    let out = browser(&mut app, &ctx, input.clone());
    input.events.push(shortcut(egui::Key::N));
    test_ui::click(&mut input, test_ui::text_rect(&out, "Cancel").center());
    browser(&mut app, &ctx, input);
    assert_eq!(app.stage, Stage::Reveal);
    assert!(app.pending_navigation == Some(PendingNavigation::AddWallet));
    assert!(app.pending.is_some());
}

#[test]
fn toolbar_back_from_import_clears_secrets_and_preserves_the_passphrase_choice() {
    for no_passphrase in [false, true] {
        let (mut app, ctx) = import_phrase::import_app();
        if no_passphrase {
            import_phrase::click_label(&mut app, &ctx, "No passphrase");
        } else {
            import_phrase::type_passphrases(&mut app, &ctx, ["fixture"; 2]);
        }
        app.import.mnemonic.paste(0, Some(WORDS)).unwrap();
        let mut input = test_ui::screen(920., 740.);
        let form = browser(&mut app, &ctx, input.clone());
        test_ui::text_rect(&form, "Import wallet");
        assert!(!labels(&form).any(|s| s == "demo"));
        test_ui::click(&mut input, BACK);
        let out = browser(&mut app, &ctx, input);
        test_ui::text_rect(&out, "Wallet name");
        assert_eq!(app.import.passphrase.values(), ["", ""]);
        assert_eq!(app.import.passphrase.validated().is_ok(), no_passphrase);
        assert!(app.import.mnemonic.words().iter().all(|w| w.is_empty()));
    }
}

#[test]
fn toolbar_returns_from_auxiliary_pages_and_is_absent_on_top_level_pages() {
    for stage in [
        Stage::Settings,
        Stage::ViewPhrase,
        Stage::Delete,
        Stage::Success(WalletOutcome::Imported),
        Stage::Wallets,
        Stage::Signers,
        Stage::Fatal,
    ] {
        let mut app = test_app();
        app.stage = stage;
        if stage == Stage::Delete {
            app.confirm_delete(vec!["demo".into()]);
        }
        let ctx = test_ui::context();
        ctx.enable_accesskit();
        let out = browser(&mut app, &ctx, screen());
        let tree = out.platform_output.accesskit_update.unwrap();
        let visible = tree
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Back"));
        if matches!(stage, Stage::Wallets | Stage::Signers | Stage::Fatal) {
            assert!(!visible, "{stage:?}");
        } else {
            assert!(visible, "{stage:?}");
            if matches!(stage, Stage::Success(_)) {
                let mut escape = screen();
                test_ui::press(&mut escape, egui::Key::Escape);
                browser(&mut app, &ctx, escape);
                assert_eq!(app.stage, stage);
            }
            click_back(&mut app, &ctx);
            assert_eq!(app.stage, Stage::Wallets, "{stage:?}");
        }
    }
}

#[test]
fn command_line_import_names_the_wallet_above_the_secret_fields() {
    let (mut app, ctx) = import_phrase::import_app();
    app.session = Session::Import;
    let out = test_ui::panel(&ctx, test_ui::screen(640., 440.), |ui| {
        app.page_content(ui, &ctx, true);
    });
    let title = test_ui::text_rect(&out, "Import wallet");
    let wallet = test_ui::text_rect(&out, "demo");
    assert!(title.y_range().contains(wallet.center().y));
}

#[test]
fn leaving_wallet_deletion_for_a_new_wallet_drops_the_checked_plan() {
    let mut app = test_app();
    let ctx = test_ui::context();
    app.confirm_delete(vec!["demo".into()]);
    let prompt = browser(&mut app, &ctx, screen());
    let label = "I have an offline backup and understand deletion is permanent.";
    browser(&mut app, &ctx, click_label(&prompt, label));
    assert!(app.deletion.as_ref().unwrap().plan.confirmed);

    let mut leave = screen();
    leave.events.push(shortcut(egui::Key::N));
    browser(&mut app, &ctx, leave);
    assert_eq!(app.stage, Stage::Welcome);

    // A stale route alone must never resurrect the previous request.
    app.stage = Stage::Delete;
    let out = browser(&mut app, &ctx, screen());
    assert!(!labels(&out).any(|s| s == label));
}

#[test]
fn signer_deletion_discards_the_checked_prompt_on_exit() {
    use egui::accesskit::Toggled;
    let checkbox = "I have verified the public key and understand deletion is permanent.";
    let checked = |out: &egui::FullOutput| {
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(checkbox))
            .unwrap();
        node.toggled().unwrap()
    };
    for via in [Some(Back::Toolbar), Some(Back::Escape), None] {
        let mut app = test_app();
        app.signers = vec![
            signer_fixture("alpha", 1, Some(Policy::SignOnly)),
            signer_fixture("bot", 2, Some(Policy::SignOnly)),
        ];
        app.stage = Stage::Signers;
        let ctx = test_ui::context();
        ctx.enable_accesskit();
        click_signer_action(&mut app, &ctx, "Delete Signer…");
        let prompt = browser(&mut app, &ctx, screen());
        test_ui::text_rect(&prompt, "Delete signer “alpha”?");
        let prompt = browser(&mut app, &ctx, click_label(&prompt, checkbox));
        assert_eq!(checked(&prompt), Toggled::True);

        let mut exit = screen();
        match via {
            Some(Back::Toolbar) => test_ui::click(&mut exit, BACK),
            Some(Back::Escape) => test_ui::press(&mut exit, egui::Key::Escape),
            None => test_ui::click(&mut exit, test_ui::text_rect(&prompt, "Cancel").center()),
        }
        browser(&mut app, &ctx, exit);
        assert_eq!(app.stage, Stage::Signers);

        // Re-entering without a new request must not resurrect the old prompt.
        app.stage = Stage::DeleteSigner;
        browser(&mut app, &ctx, screen());
        assert_eq!(app.stage, Stage::Signers);

        app.select_signer("bot".into());
        click_signer_action(&mut app, &ctx, "Delete Signer…");
        let prompt = browser(&mut app, &ctx, screen());
        test_ui::text_rect(&prompt, "Delete signer “bot”?");
        assert_eq!(checked(&prompt), Toggled::False);
    }
}

const SIGNER_IMPORT_TEXT: &str = "fixture";

fn signer_frame(app: &mut WalletApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    let mut input = test_ui::screen(960., 680.);
    input.predicted_dt = 1.; // Independent clicks.
    input.events = events;
    let out = app_frame(app, ctx, input);
    assert!(!labels(&out).any(|s| s.contains(SIGNER_IMPORT_TEXT)));
    assert!(!app.search.contains(SIGNER_IMPORT_TEXT));
    out
}

fn focus_signer_field(app: &mut WalletApp, ctx: &egui::Context, id: Id) {
    let mut click = egui::RawInput::default();
    test_ui::click(&mut click, ctx.read_response(id).unwrap().rect.center());
    signer_frame(app, ctx, click.events);
    assert!(ctx.memory(|m| m.has_focus(id)));
}

fn signer_import_window(field: &str) -> (WalletApp, egui::Context) {
    let mut app = test_app();
    app.start_new_signer();
    let ctx = test_ui::context();
    let first = signer_frame(&mut app, &ctx, vec![]);
    let mut open = egui::RawInput::default();
    test_ui::click(&mut open, test_ui::text_rect(&first, "Import Key").center());
    signer_frame(&mut app, &ctx, open.events);
    focus_signer_field(&mut app, &ctx, Id::new(field));
    (app, ctx)
}

#[test]
fn signer_name_keeps_its_selection_when_entering_import() {
    use egui::{ImeEvent::*, Key};
    for split in [false, true] {
        let mut app = test_app();
        app.start_new_signer();
        app.signer_view.name = "demo".into();
        let ctx = test_ui::context();
        let out = signer_frame(&mut app, &ctx, vec![]);
        let mut input = egui::RawInput::default();
        test_ui::click(&mut input, test_ui::text_rect(&out, "demo").right_center());
        signer_frame(&mut app, &ctx, std::mem::take(&mut input.events));
        signer_frame(
            &mut app,
            &ctx,
            vec![
                shortcut(Key::A),
                Event::Ime(Enabled),
                Event::Ime(Preedit("candidate".into())),
            ],
        );
        test_ui::click(&mut input, test_ui::text_rect(&out, "Import Key").center());
        if split {
            signer_frame(&mut app, &ctx, std::mem::take(&mut input.events));
        }
        input
            .events
            .extend([Event::Ime(Disabled), Event::Ime(Commit("alpha".into()))]);
        signer_frame(&mut app, &ctx, input.events);
        assert_eq!(app.signer_view.name.complete(), Ok("alpha"));
        assert_eq!(app.search, "");
    }
}

#[test]
fn find_accepts_the_first_search_edit_after_leaving_signer_import() {
    use egui::{ImeEvent::*, Key};
    for edit in [
        vec![Event::Text("query".into())],
        vec![
            Event::Ime(Disabled),
            Event::Ime(Commit(SIGNER_IMPORT_TEXT.into())),
            Event::Ime(Enabled),
            Event::Ime(Preedit("q".into())),
            Event::Ime(Commit("query".into())),
        ],
    ] {
        let (mut app, ctx) = signer_import_window("signer-import");
        signer_frame(
            &mut app,
            &ctx,
            test_ui::ime_preedit(SIGNER_IMPORT_TEXT).into(),
        );
        signer_frame(&mut app, &ctx, vec![shortcut(Key::N)]);
        let mut events = vec![shortcut(Key::F)];
        events.extend(edit);
        let out = signer_frame(&mut app, &ctx, events);
        test_ui::text_rect(&out, "query");
        assert_eq!(app.search, "query");
        assert!(ctx.memory(|m| m.has_focus(Id::new("wallet-search"))));
    }
}

#[test]
fn leaving_signer_import_keeps_its_composition_out_of_search_and_history() {
    use egui::{
        ImeEvent::{Commit, Disabled, Enabled, Preedit},
        Key,
    };
    let commit = || Event::Ime(Commit(SIGNER_IMPORT_TEXT.into()));
    let candidate = || Event::Ime(Preedit(SIGNER_IMPORT_TEXT.into()));
    let disabled = || Event::Ime(Disabled);
    let finish = || Vec::from(test_ui::delayed_commit(SIGNER_IMPORT_TEXT));
    for (key, destination) in [(Key::N, Stage::Welcome), (Key::Comma, Stage::Settings)] {
        let nav = || shortcut(key);
        for frames in [
            vec![finish(), vec![nav()]],
            vec![vec![nav()], finish()],
            vec![vec![disabled(), commit(), disabled(), nav()]],
            vec![vec![nav(), disabled(), commit(), disabled()]],
            vec![vec![nav(), candidate()], finish()],
            vec![vec![disabled(), nav(), shortcut(Key::F), commit()]],
            vec![vec![nav(), disabled()]],
        ] {
            let (mut app, ctx) = signer_import_window("signer-import");
            signer_frame(&mut app, &ctx, vec![Event::Ime(Enabled), candidate()]);
            let search = Id::new("wallet-search");
            focus_signer_field(&mut app, &ctx, search);
            for events in frames {
                signer_frame(&mut app, &ctx, events);
            }
            signer_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.stage, destination);
            assert_eq!(app.search, "");
            assert!(ctx.memory(|m| m.has_focus(search)));

            let public = vec![
                Event::Ime(Enabled),
                Event::Ime(Preedit("query".into())),
                Event::Ime(Commit("query".into())),
                Event::Ime(Disabled),
                Event::Text("x".into()),
            ];
            test_ui::text_rect(&signer_frame(&mut app, &ctx, public), "queryx");
            for (key, expected) in [(Key::Z, ""), (Key::Y, "queryx")] {
                signer_frame(&mut app, &ctx, vec![shortcut(key)]);
                assert_eq!(app.search, expected);
            }
        }
    }
}

fn compose_in_search_and_leave(app: &mut WalletApp, ctx: &egui::Context, key: egui::Key) {
    let mut compose = Vec::from(test_ui::ime_preedit("candidate"));
    compose.push(shortcut(key));
    signer_frame(app, ctx, compose);
    assert!(ctx.memory(|m| m.has_focus(Id::new("wallet-search"))));
}

#[test]
fn search_can_finish_or_cancel_its_own_composition_after_leaving_signer_import() {
    use egui::{
        ImeEvent::{Commit, Disabled},
        Key, Modifiers,
    };
    for (key, destination) in [(Key::N, Stage::Welcome), (Key::Comma, Stage::Settings)] {
        for (prefix, action, expected) in [
            ("x", Event::Ime(Commit("query".into())), "xquery"),
            ("", test_ui::key_event(Key::Escape, Modifiers::NONE), ""),
            ("", Event::Paste("query".into()), "query"),
        ] {
            let (mut app, ctx) = signer_import_window("wallet-search");
            if !prefix.is_empty() {
                signer_frame(&mut app, &ctx, vec![Event::Text(prefix.into())]);
            }
            assert_eq!(app.search, prefix);
            compose_in_search_and_leave(&mut app, &ctx, key);
            signer_frame(&mut app, &ctx, vec![Event::Ime(Disabled), action]);
            let out = signer_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.stage, destination);
            assert_eq!(app.search, expected);
            test_ui::text_rect(
                &out,
                if expected.is_empty() {
                    "Search"
                } else {
                    expected
                },
            );
        }
    }
}

#[test]
fn search_commit_is_not_replayed_in_settings_after_leaving_signer_import() {
    for delay in [0, 1, 4] {
        let (mut app, ctx) = signer_import_window("wallet-search");
        compose_in_search_and_leave(&mut app, &ctx, egui::Key::Comma);
        app.authentication.refresh_signer(Ok(5280));
        let out = signer_frame(&mut app, &ctx, vec![]);
        let mut input = egui::RawInput::default();
        test_ui::click(&mut input, test_ui::text_rect(&out, "88").right_center());
        for _ in 0..delay {
            signer_frame(&mut app, &ctx, std::mem::take(&mut input.events));
        }
        input.events.extend(test_ui::delayed_commit("query"));
        input.events.push(Event::Text("5".into()));
        signer_frame(&mut app, &ctx, input.events);
        let out = signer_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.search, "query");
        test_ui::text_rect(&out, "885");
    }
}

#[test]
fn escape_does_not_reassign_an_earlier_import_candidate_to_search() {
    use egui::{
        ImeEvent::{Commit, Disabled},
        Key, Modifiers,
    };
    for (split, start) in [
        (false, None),
        (true, None),
        (false, Some("")),
        (false, Some("old")),
    ] {
        let (mut app, ctx) = signer_import_window("signer-import");
        let mut events = Vec::from(test_ui::ime_preedit(SIGNER_IMPORT_TEXT));
        if let Some(prefix) = start {
            signer_frame(&mut app, &ctx, std::mem::take(&mut events));
            focus_signer_field(&mut app, &ctx, Id::new("wallet-search"));
            if !prefix.is_empty() {
                signer_frame(&mut app, &ctx, vec![Event::Text(prefix.into())]);
            }
            assert_eq!(app.search, prefix);
        }
        events.extend([
            test_ui::key_event(Key::Escape, Modifiers::NONE),
            shortcut(Key::N),
            shortcut(Key::F),
        ]);
        if split {
            signer_frame(&mut app, &ctx, std::mem::take(&mut events));
            assert_eq!(app.search, "");
        }
        events.extend(test_ui::delayed_commit(SIGNER_IMPORT_TEXT));
        events.extend(test_ui::ime_preedit("q"));
        events.extend([Event::Ime(Commit("query".into())), Event::Ime(Disabled)]);
        signer_frame(&mut app, &ctx, events);
        signer_frame(&mut app, &ctx, vec![]);
        assert!(ctx.memory(|m| m.has_focus(Id::new("wallet-search"))));
        assert_eq!(app.search, "query");
        assert_eq!(app.stage, Stage::Welcome);
    }
}

#[test]
fn sidebar_search_accepts_commits_after_tabbing_away_and_back() {
    use egui::{ImeEvent::Commit, Key, Modifiers};
    let id = Id::new("wallet-search");
    for protected in [false, true] {
        for (leave, back) in [
            (Modifiers::NONE, Modifiers::SHIFT),
            (Modifiers::SHIFT, Modifiers::NONE),
        ] {
            let (mut app, ctx) = if protected {
                signer_import_window("wallet-search")
            } else {
                let mut app = import_phrase::import_details(Curve::Secp256k1);
                let ctx = test_ui::context();
                signer_frame(&mut app, &ctx, vec![]);
                focus_signer_field(&mut app, &ctx, id);
                (app, ctx)
            };
            signer_frame(
                &mut app,
                &ctx,
                vec![
                    Event::Text("x".into()),
                    test_ui::key_event(Key::Tab, leave),
                    test_ui::key_event(Key::Tab, back),
                    Event::Ime(Commit("文".into())),
                ],
            );
            assert_eq!(app.search, "x文");
            assert!(ctx.memory(|m| m.has_focus(id)));
            signer_frame(&mut app, &ctx, vec![Event::Text("z".into())]);
            assert_eq!(app.search, "x文z");
        }
    }
}

#[test]
fn tab_can_reach_the_new_clear_button_after_the_first_edit() {
    use egui::{Key, Modifiers};
    let (mut app, ctx) = signer_import_window("wallet-search");
    signer_frame(
        &mut app,
        &ctx,
        vec![
            Event::Text("x".into()),
            test_ui::key_event(Key::Tab, Modifiers::SHIFT),
        ],
    );
    // The Clear button now sits between the search frame and the editor.
    signer_frame(
        &mut app,
        &ctx,
        vec![
            test_ui::key_event(Key::Tab, Modifiers::NONE),
            Event::Text("y".into()),
        ],
    );
    assert_eq!(app.search, "x");
    assert!(!ctx.memory(|m| m.has_focus(Id::new("wallet-search"))));
    signer_frame(
        &mut app,
        &ctx,
        vec![test_ui::key_event(Key::Enter, Modifiers::NONE)],
    );
    assert_eq!(app.search, "");
}

#[test]
fn leaving_wallet_details_discards_its_candidate_before_the_import_search_runs() {
    use egui::{ImeEvent::*, Key};
    let mut app = import_phrase::import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    let screen = || test_ui::screen(960., 680.);
    let page = app_frame(&mut app, &ctx, screen());
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&page, "demo").right_center());
    app_frame(&mut app, &ctx, click);
    let mut next = screen();
    next.events.extend(test_ui::ime_preedit("candidate"));
    test_ui::click(&mut next, test_ui::text_rect(&page, "Continue").center());
    app_frame(&mut app, &ctx, next);
    assert_eq!(app.stage, Stage::Secrets);
    let mut find = screen();
    find.events.extend([
        shortcut(Key::F),
        Event::Ime(Disabled),
        Event::Ime(Commit("old".into())),
        Event::Text("query".into()),
    ]);
    app_frame(&mut app, &ctx, find);
    assert_eq!(app.search, "query");
}

#[test]
fn clearing_public_search_releases_the_next_direct_commit_to_wallet_name() {
    use egui::{ImeEvent::*, Key};

    for clear in [Some(Key::Escape), Some(Key::Backspace), None] {
        let mut app = import_phrase::import_details(Curve::Secp256k1);
        let ctx = test_ui::context();
        let screen = || test_ui::screen(960., 680.);
        app_frame(&mut app, &ctx, screen());
        let mut query = screen();
        query.events.extend([
            shortcut(Key::F),
            Event::Ime(Enabled),
            Event::Ime(Preedit("candidate".into())),
        ]);
        app_frame(&mut app, &ctx, query);
        assert_eq!(app.search, "candidate");

        let page = app_frame(&mut app, &ctx, screen());
        let mut reset = screen();
        if let Some(key) = clear {
            if key == Key::Backspace {
                reset.events.push(shortcut(Key::A));
            }
            test_ui::press(&mut reset, key);
        } else {
            let bar = ctx
                .read_response(Id::new("wallet-search-background"))
                .unwrap()
                .rect;
            test_ui::click(&mut reset, bar.right_center() - egui::vec2(16., 0.));
        }
        app_frame(&mut app, &ctx, reset);
        assert_eq!(app.search, "");

        let mut edit = screen();
        test_ui::click(&mut edit, test_ui::text_rect(&page, "demo").right_center());
        edit.events
            .extend([shortcut(Key::A), Event::Ime(Commit("alpha".into()))]);
        app_frame(&mut app, &ctx, edit);
        assert_eq!(app.name.complete(), Ok("alpha"));
        assert_eq!(app.search, "");
    }
}

#[test]
fn returning_from_the_search_clear_button_accepts_a_direct_commit() {
    use egui::{ImeEvent::Commit, Key, Modifiers};
    let mut app = import_phrase::import_details(Curve::Secp256k1);
    let ctx = test_ui::context();
    let search = Id::new("wallet-search");
    signer_frame(&mut app, &ctx, vec![]);
    focus_signer_field(&mut app, &ctx, search);
    signer_frame(&mut app, &ctx, vec![Event::Text("x".into())]);
    signer_frame(
        &mut app,
        &ctx,
        vec![test_ui::key_event(Key::Tab, Modifiers::SHIFT)],
    );
    signer_frame(
        &mut app,
        &ctx,
        vec![
            test_ui::key_event(Key::Tab, Modifiers::NONE),
            Event::Ime(Commit("文".into())),
        ],
    );
    assert!(ctx.memory(|m| m.has_focus(search)));
    assert_eq!(app.search, "x文");
}

#[test]
fn phrase_auth_returns_to_the_original_window_then_hides_on_any_switch() {
    for split in [true, false] {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::ViewPhrase;
        app.name = "demo".into();
        let masked = |out: &egui::FullOutput| {
            assert_eq!(labels(out).filter(|s| *s == "••••••").count(), 12);
            assert!(!labels(out).any(|s| s == "mockword" || s == "Hide"));
        };
        masked(&app_frame(&mut app, &ctx, screen()));
        let (tx, rx) = std::sync::mpsc::channel();
        app.revealed.begin("demo", rx, |_, _| {
            Ok(Some(StoredWallet {
                version: 1,
                mnemonic: "mockword ".repeat(12),
                passphrase: String::new(),
            }))
        });
        tx.send((Ok(()), std::time::SystemTime::now())).unwrap();
        let switch = |app: &mut WalletApp| {
            let mut input = screen();
            input.events.push(Event::WindowFocused(false));
            if split {
                input.focused = false;
            } else {
                input.events.push(Event::WindowFocused(true));
            }
            masked(&app_frame(app, &ctx, input));
        };
        switch(&mut app);
        let mut back = screen();
        back.events.push(Event::WindowFocused(true));
        let shown = app_frame(&mut app, &ctx, back.clone());
        assert_eq!(labels(&shown).filter(|s| *s == "mockword").count(), 12);
        test_ui::text_rect(&shown, "Hide");
        switch(&mut app);
        assert!(app.revealed.phrase.is_empty());
        masked(&app_frame(&mut app, &ctx, back));
    }
}

#[test]
fn phrase_auth_does_not_read_on_failure_expiry_or_navigation() {
    use std::time::SystemTime;
    for case in ["failed", "cancelled", "expired", "other wallet", "back"] {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::ViewPhrase;
        app.name = "demo".into();
        let (tx, rx) = std::sync::mpsc::channel();
        app.revealed
            .begin("demo", rx, |_, _| panic!("unexpected read"));
        let waiting = app_frame(&mut app, &ctx, screen());
        assert!(labels(&waiting).any(|s| s.starts_with("Waiting for macOS")));
        assert!(app.revealed.phrase.is_empty());
        let now = SystemTime::now();
        let reply = match case {
            "failed" => (Err(WalletError::Authentication), now),
            "cancelled" => (Err(WalletError::Cancelled), now),
            "expired" => (Ok(()), now - Duration::from_secs(3)),
            "other wallet" => {
                app.name = "other".into();
                (Ok(()), now)
            }
            _ => {
                app.return_to_wallets();
                assert!(tx.send((Ok(()), now)).is_err());
                assert!(!app.revealed.pending());
                continue;
            }
        };
        tx.send(reply).unwrap();
        let out = app_frame(&mut app, &ctx, screen());
        assert!(labels(&out).any(|s| s.starts_with("Seed phrase not shown")));
        assert!(!app.revealed.pending());
        assert!(app.revealed.phrase.is_empty());
        test_ui::text_rect(&out, "Show");
    }
}

#[test]
fn phrase_auth_waits_for_native_focus_and_consumes_approval_once() {
    let ctx = test_ui::context();
    let mut app = test_app();
    app.stage = Stage::ViewPhrase;
    app.name = "demo".into();
    let (tx, rx) = std::sync::mpsc::channel();
    let active = Rc::new(Cell::new(false));
    let native_focus = Rc::clone(&active);
    app.revealed.begin("demo", rx, move |_, name| {
        assert_eq!(name, "demo");
        Ok(native_focus.get().then(|| fixtures::wallet("")))
    });
    tx.send((Ok(()), std::time::SystemTime::now())).unwrap();
    let pending = app_frame(&mut app, &ctx, screen());
    let show = test_ui::text_rect(&pending, "Show");
    app_frame(&mut app, &ctx, click_label(&pending, "Show"));
    assert!(app.revealed.pending());
    assert!(app.revealed.phrase.is_empty());
    active.set(true);
    let shown = app_frame(&mut app, &ctx, screen());
    test_ui::text_rect(&shown, "junk");
    assert!(!app.revealed.pending());
    assert!(
        show.center()
            .distance(test_ui::text_rect(&shown, "Hide").center())
            < 0.5
    );
    app_frame(&mut app, &ctx, click_label(&shown, "Hide"));
    assert!(app.revealed.phrase.is_empty());
    test_ui::text_rect(&app_frame(&mut app, &ctx, screen()), "Show");
}
