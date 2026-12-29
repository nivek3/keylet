use super::*;

#[test]
fn settings_shows_the_build_at_minimum_window_size() {
    let mut app = crate::ui::tests::test_app();
    app.stage = Stage::Settings;
    let ctx = test_ui::context();
    let out = test_ui::padded_panel(&ctx, test_ui::screen(660., 440.), 0, |ui| {
        app.wallet_browser(ui, &ctx, true);
    });
    for label in ["Settings", crate::BUILD_INFO, "Save"] {
        assert!(fully_visible(&out, label), "{label}");
    }
}

#[test]
fn settings_errors_and_save_are_visible_at_minimum_window_size() {
    let check = |app: &mut WalletApp| {
        let ctx = test_ui::context();
        let input = test_ui::screen(660., 440.);
        let window = input.screen_rect.unwrap();
        let output = test_ui::padded_panel(&ctx, input, 0, |ui| {
            app.wallet_browser(ui, &ctx, true);
        });
        for label in ["Settings", app.message.as_str(), "Save"] {
            assert_eq!(
                test_ui::labels(&output).filter(|&t| t == label).count(),
                1,
                "{label}"
            );
            assert!(
                window.contains_rect(test_ui::text_rect(&output, label)),
                "{label}"
            );
        }
    };

    let mut app = crate::ui::tests::test_app();
    app.stage = Stage::Settings;
    let mut store = Store::new();
    for signer in [Err(WalletError::Settings), Ok(61)] {
        store.signer = signer;
        app.message = app.authentication.open(&store);
        check(&mut app);
    }

    app.message = app.authentication.save(&store).unwrap_err();
    check(&mut app);
    store.signer = Ok(300);
    store.fail = Some("signer");
    app.authentication.open(&store);
    app.message = app.authentication.save(&store).unwrap_err();
    check(&mut app);
}

#[test]
fn settings_title_stays_aligned_with_the_form_when_an_error_appears() {
    let mut app = crate::ui::tests::test_app();
    app.stage = Stage::Settings;
    for width in [660., 1280.] {
        let ctx = test_ui::context();
        let render = |app: &mut WalletApp| {
            test_ui::padded_panel(&ctx, test_ui::screen(width, 440.), 0, |ui| {
                app.wallet_browser(ui, &ctx, true);
            })
        };
        app.message.clear();
        let before = render(&mut app);
        app.message = "Unable to read settings. Enter a duration to save.".into();
        let after = render(&mut app);
        let left = |out| {
            assert_eq!(test_ui::labels(out).filter(|&s| s == "Settings").count(), 1);
            test_ui::text_rect(out, "Settings").left()
        };
        assert!(
            (left(&before) - left(&after)).abs() < 1.,
            "{width}: {} -> {}",
            left(&before),
            left(&after)
        );
    }
}

#[test]
fn failed_theme_save_keeps_preview_and_authentication_feedback_at_minimum_size() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let mut store = Store::new();
    store.fail = Some("signer");
    app.authentication.open(&store);
    let error = app.authentication.save(&store).unwrap_err();
    app.message.clone_from(&error);

    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let draw = |app: &mut WalletApp, input| {
        test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
    };
    let mut out = draw(&mut app, screen());
    for label in ["15m", "Dark"] {
        let mut click = screen();
        test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
        draw(&mut app, click);
        out = draw(&mut app, screen());
    }
    assert!(ctx.style().visuals.dark_mode);
    for label in ["Temporary. Save failed.", "Retry", &error, "15", "Save"] {
        assert!(fully_visible(&out, label), "{label}");
    }
}

#[test]
fn retry_or_a_new_selection_saves_the_current_preview_only() {
    use egui::ThemePreference as Preview;

    crate::catalog::with_preferences_fixture(|prefs| {
        let mut app = crate::ui::tests::test_app();
        let ctx = test_ui::context();
        let screen = || test_ui::screen(380., 180.);
        let mut render = |input, writable| {
            test_ui::panel(&ctx, input, |ui| {
                app.show_appearance(ui, &ctx, |_, appearance| {
                    if writable {
                        prefs.save_appearance(appearance)
                    } else {
                        Err(WalletError::Catalog)
                    }
                });
            })
        };
        let mut out = render(screen(), true);
        for (label, writable, preview, saved) in [
            ("Dark", false, Preview::Dark, Appearance::System),
            ("Retry", false, Preview::Dark, Appearance::System),
            ("Retry", true, Preview::Dark, Appearance::Dark),
            ("System", false, Preview::System, Appearance::Dark),
            ("Light", true, Preview::Light, Appearance::Light),
            ("System", true, Preview::System, Appearance::System),
        ] {
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
            render(click, writable);
            out = render(screen(), true);
            assert_eq!(ctx.options(|o| o.theme_preference), preview);
            for feedback in ["Retry", "Temporary. Save failed."] {
                assert_eq!(test_ui::labels(&out).any(|s| s == feedback), !writable);
            }
            assert_eq!(prefs.load_appearance(), saved);
        }
    });
}

fn fully_visible(out: &egui::FullOutput, label: &str) -> bool {
    out.shapes.iter().any(|shape| {
        matches!(&shape.shape,
            egui::Shape::Text(t) if t.galley.text() == label
                && shape.clip_rect.contains_rect(t.visual_bounding_rect())
        )
    })
}

#[test]
fn theme_save_failure_reveals_the_offscreen_retry_once() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let scroll = || {
        let mut input = screen();
        input.events.extend([
            egui::Event::PointerMoved(egui::pos2(400., 200.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -88.),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        input
    };
    let mut draw =
        |input| test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
    draw(screen());
    let mut settle = |input| {
        let mut out = draw(input);
        for _ in 0..30 {
            out = draw(screen());
        }
        out
    };
    let out = settle(scroll());
    assert!(!fully_visible(&out, "Appearance"));
    assert!(fully_visible(&out, "Dark"));
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&out, "Dark").center());
    let out = settle(click);
    assert!(ctx.style().visuals.dark_mode);
    for label in ["Temporary. Save failed.", "Retry", "Dark"] {
        assert!(fully_visible(&out, label), "{label}");
    }
    assert!(!fully_visible(&settle(scroll()), "Retry"));
}

#[test]
fn recent_authentication_save_does_not_claim_the_temporary_theme_was_saved() {
    let mut app = crate::ui::tests::test_app();
    app.vault.group = "../invalid".into();
    app.stage = Stage::Settings;
    let store = Store::new();
    app.authentication.open(&store);
    app.authentication.save(&store).unwrap();
    app.authentication_saved();

    // Reopen before the toast expires, using the test store instead of Keychain.
    app.stage = Stage::Settings;
    app.message = app.authentication.open(&store);
    let ctx = test_ui::context();
    let screen = || test_ui::screen(660., 440.);
    let mut draw =
        |input| test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
    let out = draw(screen());
    let mut click = screen();
    test_ui::click(&mut click, test_ui::text_rect(&out, "Dark").center());
    draw(click);
    let out = draw(screen());
    assert!(fully_visible(&out, "Temporary. Save failed."));
    assert!(!test_ui::labels(&out).any(|s| s == "Settings saved"));
    assert!(fully_visible(&out, "Authentication reuse saved"));
}
