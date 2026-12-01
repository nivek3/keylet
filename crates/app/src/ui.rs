mod accounts;
mod delete;
mod phrase;
mod settings;
mod setup;
mod wallets;

use crate::catalog::Catalog;
use crate::theme;
use crate::{
    macos::{self, Clipboard, ClipboardGate, SecureInput, Vault},
    model::{
        Curve, DEFAULT_ETH_PATH, DeletePlan, Failure, KeyRequest, PendingWallet, Result,
        WalletSetup, WalletSummary,
    },
};
use eframe::egui::{self, Event, ViewportCommand};
use phrase::{BackupConfirmation, MIN_RECOVERY_CARD_HEIGHT, PhraseReveal, phrase_card};
use setup::{curve_selector, discard_wallet_dialog};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Stage {
    Welcome,
    Wallets,
    Settings,
    Details,
    Secrets,
    Reveal,
    Backup,
    Confirm,
    Success,
    ViewPhrase,
    Delete,
    Fatal,
}

impl Stage {
    fn blocks_clipboard(self) -> bool {
        matches!(
            self,
            Self::Secrets | Self::Reveal | Self::Backup | Self::Confirm | Self::ViewPhrase
        )
    }

    fn has_draft(self) -> bool {
        matches!(
            self,
            Self::Details | Self::Secrets | Self::Reveal | Self::Backup | Self::Confirm
        )
    }

    fn previous(self) -> Option<Self> {
        match self {
            Self::Wallets | Self::Fatal => None,
            Self::Details => Some(Self::Welcome),
            Self::Secrets => Some(Self::Details),
            Self::Reveal => Some(Self::Secrets),
            Self::Backup => Some(Self::Reveal),
            Self::Confirm => Some(Self::Backup),
            _ => Some(Self::Wallets),
        }
    }
}

/// How this window was opened. Import and delete are the command-line flows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Browse,
    Import,
    Delete,
}

impl Session {
    fn command_line(self) -> bool {
        matches!(self, Self::Import | Self::Delete)
    }
}

struct WalletApp {
    vault: Vault,
    stage: Stage,
    setup: WalletSetup,
    name: String,
    path: String,
    curve: Curve,
    expected: String,
    mnemonic: Zeroizing<String>,
    passphrase: Zeroizing<String>,
    repeated_passphrase: Zeroizing<String>,
    backup_confirmation: BackupConfirmation,
    no_passphrase: bool,
    pending: Option<PendingWallet>,
    revealed: PhraseReveal,
    recovery_card_height: f32,
    public_key: String,
    identifier: String,
    message: String,
    authentication_minutes: String,
    signer_authentication_minutes: String,
    clipboard: Clipboard,
    clipboard_gate: ClipboardGate,
    secure_input: SecureInput,
    session: Session,
    wallets: Vec<WalletSummary>,
    search: String,
    selected_wallet: Option<String>,
    account_view: accounts::AccountView,
    sidebar_visible: bool,
    copied: Option<&'static str>,
    pending_wallet_selection: Option<String>,
    deletion: Option<DeletePlan>,
    cli_result: Rc<Cell<Option<Result<()>>>>,
}

fn filter_input(raw: &mut egui::RawInput, blocked: bool) {
    raw.dropped_files.clear();
    raw.hovered_files.clear();
    if blocked {
        raw.events
            .retain(|event| !matches!(event, Event::Copy | Event::Cut | Event::Paste(_)));
    }
}

fn page_scroll(stage: Stage) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(("page-scroll", stage))
        .auto_shrink([false, false])
}

impl WalletApp {
    fn set_error(&mut self, error: Failure) {
        self.message = match error {
            Failure::Settings => {
                "Unable to read authentication settings. Open Settings and save an option."
            }
            Failure::Mnemonic => "Check the seed phrase words and their order.",
            Failure::Address => {
                "The seed phrase, passphrase, or path doesn't match this Ethereum address."
            }
            Failure::PublicKey => {
                "The seed phrase, passphrase, or path doesn't match this Ed25519 public key."
            }
            Failure::Duplicate => "That name already exists. The existing wallet was not changed.",
            Failure::Configuration => {
                "The app's signing or secure-input configuration is invalid. Rebuild with your Personal Team."
            }
            Failure::Authentication => "macOS authentication was not completed. Nothing was unlocked.",
            _ => "Check the name, path, and passphrase. Nothing was saved.",
        }
        .into();
    }

    fn prepare_authentication(&mut self) {
        self.revealed.clear();
        // Authentication can block the UI timer; clear our sensitive copy first.
        self.clipboard.clear();
    }

    fn request(&self) -> KeyRequest {
        KeyRequest {
            name: self.name.clone(),
            path: self.path.clone(),
            curve: self.curve,
        }
    }

    fn wipe_draft(&mut self) {
        self.account_view = accounts::AccountView::default();
        self.revealed.clear();
        self.clipboard.clear();
        self.mnemonic.zeroize();
        self.passphrase.zeroize();
        self.repeated_passphrase.zeroize();
        self.backup_confirmation.clear();
        self.pending = None;
        self.pending_wallet_selection = None;
    }

    fn reveal_wallet(&mut self, name: &str) -> Result<()> {
        self.wipe_draft();
        self.prepare_authentication();
        self.secure_input.set(true)?;
        let context = macos::AuthContext::new(
            &format!("show the seed phrase for wallet \"{name}\""),
            false,
        );
        let mut wallet = match self.vault.read(name, &context) {
            Ok(wallet) => wallet,
            Err(error) => {
                let _ = self.secure_input.set(false);
                return Err(error);
            }
        };
        self.revealed
            .show(std::mem::take(&mut wallet.mnemonic), Instant::now());
        name.clone_into(&mut self.name);
        self.message.clear();
        Ok(())
    }

    fn back(&mut self) {
        self.show_wallets();
    }

    fn navigate_back(&mut self) {
        let Some(previous) = self.stage.previous() else {
            self.revealed.clear();
            self.sidebar_visible = true;
            return;
        };
        // Keep the unsaved backup when stepping back within its confirmation flow.
        if matches!(self.stage, Stage::Backup | Stage::Confirm) {
            self.clipboard.clear();
            self.backup_confirmation.clear();
        } else {
            self.wipe_draft();
        }
        self.message.clear();
        self.stage = previous;
        if previous == Stage::Wallets {
            self.show_wallets();
        }
    }

    fn return_to_wallets(&mut self) {
        self.wipe_draft();
        self.deletion = None;
        self.message.clear();
        self.stage = Stage::Wallets;
    }

    fn select_wallet(&mut self, name: String) {
        if self.stage.has_draft() {
            self.revealed.clear();
            self.clipboard.clear();
            self.pending_wallet_selection = Some(name);
        } else {
            self.return_to_wallets();
            self.selected_wallet = Some(name);
        }
    }

    fn show_wallets(&mut self) {
        self.return_to_wallets();
        self.wallets.clear();
        match Catalog::for_group(&self.vault.group).and_then(|c| c.load()) {
            Ok(entries) => self.wallets = entries,
            Err(error) => {
                self.message = format!(
                    "Unable to load the wallet list ({error}). Use Sync from Keychain to rebuild it."
                );
            }
        }
    }

    fn sync_wallets(&mut self) {
        self.prepare_authentication();
        // Keychain rebuilds the derived caches and re-derives remembered paths.
        let summaries = || self.vault.summaries(&self.wallets);
        match Catalog::for_group(&self.vault.group).and_then(|c| c.sync(summaries)) {
            Ok(entries) => {
                self.wallets = entries;
                self.message.clear();
            }
            Err(Failure::CatalogChanged) => {
                self.message =
                    "The wallet list changed during sync. Run Sync from Keychain again.".into();
            }
            Err(error) => {
                self.message = format!("Sync stopped ({error}). The previous list was kept.");
            }
        }
    }

    fn confirm_delete(&mut self, names: Vec<String>) {
        self.revealed.clear();
        match DeletePlan::new(names) {
            Ok(plan) => {
                self.deletion = Some(plan);
                self.message.clear();
                self.stage = Stage::Delete;
            }
            Err(error) => self.message = format!("Unable to prepare deletion ({error})."),
        }
    }

    fn title(&self) -> &'static str {
        match self.stage {
            Stage::Welcome => "Add wallet",
            Stage::Wallets => "Wallets",
            Stage::Settings => "Settings",
            Stage::Details | Stage::Secrets => match self.setup {
                WalletSetup::Create => "New wallet",
                WalletSetup::Import => "Import wallet",
            },
            Stage::Reveal | Stage::Backup | Stage::ViewPhrase => "Seed phrase",
            Stage::Confirm => "Verify backup",
            Stage::Success => match self.setup {
                WalletSetup::Create => "Wallet created",
                WalletSetup::Import => "Wallet imported",
            },
            Stage::Delete => "Confirm deletion",
            Stage::Fatal => "Unable to open the wallet",
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        match self.stage {
            Stage::Welcome => self.show_welcome(ui),
            Stage::Wallets => self.wallet_detail(ui),
            Stage::Settings => self.show_settings(ui),
            Stage::Details => self.show_details(ui),
            Stage::Secrets => self.show_secrets(ui, ctx, focused),
            Stage::Reveal => self.show_reveal(ui),
            Stage::Backup => self.show_backup(ui, ctx, focused),
            Stage::Confirm => self.show_confirm(ui, focused),
            Stage::Success => self.show_success(ui, ctx),
            Stage::ViewPhrase => self.show_view_phrase(ui, ctx, focused),
            Stage::Delete => self.show_delete(ui, ctx, focused),
            Stage::Fatal => {
                ui.label(&self.message);
                let (_, quit) = theme::button_bar(ui, &[], &[theme::Action::secondary("Quit")]);
                if quit[0] {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if !matches!(self.stage, Stage::Fatal | Stage::Wallets) && !self.message.is_empty() {
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(theme::DANGER_SOFT)
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.colored_label(theme::DANGER_INK, &self.message);
                });
        }
    }

    fn page_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        if self.stage == Stage::Wallets && !self.message.is_empty() {
            ui.colored_label(theme::DANGER_INK, &self.message);
            ui.add_space(8.0);
        }
        page_scroll(self.stage).show(ui, |ui| {
            let max_width = match self.stage {
                Stage::Wallets | Stage::ViewPhrase => 760.0,
                Stage::Delete => 520.0,
                Stage::Reveal | Stage::Backup => 560.0,
                _ => 420.0,
            };
            let width = ui.available_width().min(max_width);
            ui.vertical_centered(|ui| {
                ui.set_width(width);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    // Wallet pages draw their own header with the wallet's icon.
                    if !matches!(
                        self.stage,
                        Stage::Wallets | Stage::ViewPhrase | Stage::Delete
                    ) {
                        let wallet = match self.stage {
                            Stage::ViewPhrase | Stage::Success => Some(self.name.as_str()),
                            Stage::Secrets if self.session == Session::Import => {
                                Some(self.name.as_str())
                            }
                            _ => None,
                        };
                        theme::page_header(ui, self.title(), wallet);
                    }
                    self.content(ui, ctx, focused && self.pending_wallet_selection.is_none());
                });
            });
        });
    }
}

impl eframe::App for WalletApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::CANVAS.to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        filter_input(raw, self.stage.blocks_clipboard());
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let focused = ctx.input(|i| i.focused);
        if self.stage != Stage::ViewPhrase {
            self.revealed.clear();
        }
        let phrase_visible = self.revealed.visible(Instant::now(), focused).is_some();
        let contains_secrets = phrase_visible
            || matches!(
                self.stage,
                Stage::Secrets | Stage::Reveal | Stage::Backup | Stage::Confirm
            );
        if let Err(error) = self.secure_input.set(focused && contains_secrets) {
            self.wipe_draft();
            self.cli_result.set(Some(Err(error)));
            self.set_error(error);
            self.stage = Stage::Fatal;
        }
        self.clipboard.tick(Instant::now());
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::CANVAS).inner_margin(
                if self.session.command_line() {
                    theme::PAGE_MARGIN
                } else {
                    egui::Margin::ZERO
                },
            ))
            .show(ctx, |ui| {
                if self.session.command_line() {
                    self.page_content(ui, ctx, focused);
                } else {
                    self.wallet_browser(ui, ctx, focused);
                }
            });
        if self.pending_wallet_selection.is_some() {
            match discard_wallet_dialog(ctx, self.setup) {
                Some(true) => {
                    if let Some(name) = self.pending_wallet_selection.take() {
                        self.return_to_wallets();
                        self.selected_wallet = Some(name);
                    }
                }
                Some(false) => self.pending_wallet_selection = None,
                None => {}
            }
        }
        self.clipboard_gate
            .set_blocked(self.stage.blocks_clipboard());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.wipe_draft();
        self.clipboard.clear();
        let _ = self.secure_input.set(false);
    }
}

pub fn run(
    vault: Vault,
    import: Option<(KeyRequest, String)>,
    delete: Option<String>,
) -> Result<()> {
    let gate = ClipboardGate::new()?;
    let session = match (import.is_some(), delete.is_some()) {
        (_, true) => Session::Delete,
        (true, false) => Session::Import,
        (false, false) => Session::Browse,
    };
    let cli_mode = session.command_line();
    let outcome = Rc::new(Cell::new(None));
    let mut app = WalletApp {
        vault,
        stage: Stage::Welcome,
        setup: WalletSetup::Import,
        name: String::new(),
        path: DEFAULT_ETH_PATH.into(),
        curve: Curve::Secp256k1,
        expected: String::new(),
        mnemonic: Zeroizing::new(String::new()),
        passphrase: Zeroizing::new(String::new()),
        repeated_passphrase: Zeroizing::new(String::new()),
        backup_confirmation: BackupConfirmation::default(),
        no_passphrase: false,
        pending: None,
        revealed: PhraseReveal::default(),
        recovery_card_height: MIN_RECOVERY_CARD_HEIGHT,
        public_key: String::new(),
        identifier: String::new(),
        message: String::new(),
        authentication_minutes: String::new(),
        signer_authentication_minutes: String::new(),
        clipboard: Clipboard::new(),
        clipboard_gate: gate,
        secure_input: SecureInput::new(),
        session,
        wallets: Vec::new(),
        search: String::new(),
        selected_wallet: None,
        account_view: accounts::AccountView::default(),
        sidebar_visible: true,
        copied: None,
        pending_wallet_selection: None,
        deletion: None,
        cli_result: Rc::clone(&outcome),
    };
    if let Some((request, expected)) = import {
        app.name = request.name;
        app.path = request.path;
        app.curve = request.curve;
        app.expected = expected;
        app.stage = Stage::Secrets;
    }
    if let Some(name) = delete {
        app.name.clone_from(&name);
        app.confirm_delete(vec![name]);
    }
    if !cli_mode {
        app.show_wallets();
    }
    app.clipboard_gate.set_blocked(app.stage.blocks_clipboard());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(if cli_mode {
                [640.0, 440.0]
            } else {
                [860.0, 600.0]
            })
            .with_min_inner_size(if cli_mode {
                [640.0, 400.0]
            } else {
                [640.0, 420.0]
            })
            // The sidebar runs under the transparent title bar, as in Passwords.
            .with_fullsize_content_view(!cli_mode)
            .with_title_shown(false)
            .with_drag_and_drop(false)
            // eframe otherwise replaces the Dock icon with its default egui icon.
            // An empty icon (decode failure) falls back to the bundle's AppIcon.icns.
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Keylet",
        options,
        Box::new(move |cc| {
            theme::configure(&cc.egui_ctx);
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::SetTheme(egui::SystemTheme::Light));
            let color = theme::CANVAS;
            let _ = macos::configure_window_background([color.r(), color.g(), color.b()]);
            Ok(Box::new(app))
        }),
    )
    .map_err(|_| Failure::Configuration)?;
    if cli_mode {
        outcome.take().unwrap_or(Err(Failure::Cancelled))
    } else {
        outcome.take().unwrap_or(Ok(()))
    }
}

/// The Keylet icon, decoded from the same PNG the bundle's AppIcon.icns is built from.
fn app_icon() -> egui::IconData {
    const PNG: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/app-icon.png"));
    eframe::icon_data::from_png_bytes(PNG).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::phrase::{
        SEED_CLIPBOARD_NOTICE, backup_buttons, backup_fields, phrase_actions, recovery_words,
    };
    use super::settings::authentication_seconds;
    use super::setup::saved_message;
    use crate::model::StoredWallet;
    use eframe::egui::{Id, TextEdit};

    #[test]
    fn embedded_app_icon_decodes() {
        let icon = super::app_icon();
        assert_eq!((icon.width, icon.height), (1024, 1024));
        assert_eq!(icon.rgba.len(), 1024 * 1024 * 4);
    }

    #[test]
    fn opening_settings_does_not_inherit_seed_phrase_scroll() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(304.0, 344.0));
        let render_page = |stage, scroll| {
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            if scroll {
                input.events.extend([
                    Event::PointerMoved(egui::pos2(150.0, 200.0)),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -400.0),
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            let mut top = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    page_scroll(stage).show(ui, |ui| {
                        top = ui.label("Page heading").rect.top();
                        if stage == Stage::ViewPhrase {
                            ui.allocate_space(egui::vec2(1.0, 600.0));
                        }
                    });
                });
            });
            top
        };
        let settings_top = render_page(Stage::Settings, false);
        let phrase_top = render_page(Stage::ViewPhrase, false);
        for _ in 0..8 {
            render_page(Stage::ViewPhrase, true);
        }
        assert!(render_page(Stage::ViewPhrase, false) < phrase_top);
        // The same page must lay out at exactly the same offset.
        assert_eq!(
            render_page(Stage::Settings, false).to_bits(),
            settings_top.to_bits()
        );
    }

    #[test]
    fn curve_segments_fit_the_form_and_switch_both_ways() {
        for width in [280.0, 420.0] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut curve = Curve::Secp256k1;
            let mut bounds = egui::Rect::NOTHING;
            for target in [None, Some(Curve::Ed25519), Some(Curve::Secp256k1)] {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 32.0, 100.0),
                    )),
                    ..Default::default()
                };
                if let Some(target) = target {
                    let pos = egui::pos2(
                        bounds.left()
                            + bounds.width() * if target == Curve::Ed25519 { 0.75 } else { 0.25 },
                        bounds.center().y,
                    );
                    input.events.push(egui::Event::PointerMoved(pos));
                    for pressed in [true, false] {
                        input.events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                }
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(16))
                        .show(ctx, |ui| {
                            bounds = curve_selector(ui, &mut curve).rect;
                            assert!(ui.max_rect().contains_rect(bounds));
                        });
                });
                if let Some(target) = target {
                    assert_eq!(curve, target);
                }
            }
        }
    }

    #[test]
    fn shuffled_backup_requires_every_word_at_its_original_number() {
        let phrase = "abandon amount liar amount expire adjust cage candy arch gather drum buyer";
        let mut confirmation = BackupConfirmation::default();
        for _ in 0..24 {
            confirmation.shuffle();
            let mut indices = confirmation.order;
            indices.sort_unstable();
            assert_eq!(indices, std::array::from_fn(|index| index));
            assert_ne!(confirmation.order, indices);
            assert!(confirmation.phrase().is_err());
        }
        let order = confirmation.order;
        for index in order {
            confirmation.words[index].push_str(phrase.split_whitespace().nth(index).unwrap());
        }
        assert_eq!(confirmation.order, order);
        let mut pending = PendingWallet::new(
            StoredWallet {
                version: 1,
                mnemonic: phrase.into(),
                passphrase: String::new(),
            },
            WalletSetup::Create,
        );
        assert!(pending.for_save().is_err());
        assert!(pending.confirm(&confirmation.phrase().unwrap()).is_ok());
        assert!(pending.for_save().is_ok());
        confirmation.words.swap(0, 1);
        assert!(pending.confirm(&confirmation.phrase().unwrap()).is_err());
        assert!(pending.for_save().is_err());
        for input in ["", "two words", "word1", "toooolong"] {
            confirmation.words[0].zeroize();
            confirmation.words[0].push_str(input);
            assert!(confirmation.phrase().is_err());
        }
        confirmation.shuffle();
        assert!(confirmation.words.iter().all(|word| word.is_empty()));
    }

    #[test]
    fn twelve_backup_fields_and_actions_fit_compact_page() {
        for width in [272.0, 360.0, 420.0] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut confirmation = BackupConfirmation::default();
            confirmation.shuffle();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 48.0, 360.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(24))
                        .show(ctx, |ui| {
                            let bounds = ui.max_rect();
                            theme::page_header(ui, "Verify backup", None);
                            ui.label("Match each word to its number.");
                            ui.add_space(8.0);
                            let grid = ui.scope(|ui| backup_fields(ui, &mut confirmation));
                            assert!(
                                bounds.contains_rect(grid.response.rect),
                                "width={width}, grid={:?}, bounds={bounds:?}",
                                grid.response.rect
                            );
                            ui.add_space(16.0);
                            let actions = ui.scope(theme::backup_actions);
                            assert!(
                                bounds.contains_rect(actions.response.rect),
                                "width={width}, actions={:?}, bounds={bounds:?}",
                                actions.response.rect
                            );
                        });
                },
            );
        }
    }

    #[test]
    fn toolbar_back_follows_creation_steps_and_returns_auxiliary_pages_to_wallets() {
        use super::Stage;
        for (from, to) in [
            (Stage::Details, Stage::Welcome),
            (Stage::Secrets, Stage::Details),
            (Stage::Reveal, Stage::Secrets),
            (Stage::Backup, Stage::Reveal),
            (Stage::Confirm, Stage::Backup),
            (Stage::ViewPhrase, Stage::Wallets),
            (Stage::Settings, Stage::Wallets),
            (Stage::Delete, Stage::Wallets),
        ] {
            assert!(from.previous() == Some(to));
        }
        assert!(Stage::Wallets.previous().is_none());
        assert!(Stage::Fatal.previous().is_none());
    }

    #[test]
    fn custom_authentication_minutes_accept_long_windows_and_reject_overflow() {
        for (input, seconds) in [("0", 0), ("5", 300), ("90", 5400), ("1440", 86400)] {
            assert_eq!(authentication_seconds(input).unwrap(), seconds);
        }
        let largest = u64::MAX / 60;
        assert_eq!(
            authentication_seconds(&largest.to_string()).unwrap(),
            largest * 60
        );
        for input in [
            String::new(),
            "-1".into(),
            "1.5".into(),
            "abc".into(),
            (largest + 1).to_string(),
        ] {
            assert!(authentication_seconds(&input).is_err());
        }
    }
    use super::*;
    #[test]
    fn only_unfinished_wallet_setup_requires_discard_confirmation() {
        for stage in [
            Stage::Details,
            Stage::Secrets,
            Stage::Reveal,
            Stage::Backup,
            Stage::Confirm,
        ] {
            assert!(stage.has_draft());
        }
        for stage in [
            Stage::Welcome,
            Stage::Wallets,
            Stage::Settings,
            Stage::Success,
            Stage::ViewPhrase,
            Stage::Delete,
            Stage::Fatal,
        ] {
            assert!(!stage.has_draft());
        }
    }

    #[test]
    fn discard_confirmation_uses_the_alert_layout() {
        for (setup, title) in [
            (WalletSetup::Import, "Discard import?"),
            (WalletSetup::Create, "Discard wallet setup?"),
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.style_mut(|style| style.animation_time = 0.0);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 400.0));
            let render = || {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        discard_wallet_dialog(ctx, setup);
                    },
                )
            };
            let _ = render();
            let output = render();
            let button = |fill| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
                        _ => None,
                    })
                    .expect("dialog action should be visible")
            };
            let keep = button(theme::SECONDARY);
            let discard = button(theme::DANGER);
            let center = screen.center().x;
            // The destructive default sits at the trailing edge, Keep editing before it.
            assert!(
                (discard.right() - (center + 190.0)).abs() < 1.0,
                "{title}: {discard:?}"
            );
            assert!(keep.right() < discard.left(), "{title}: {keep:?}");
            assert!((keep.center().y - discard.center().y).abs() < 1.0);
            let title_left = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == title => Some(text.pos.x),
                    _ => None,
                })
                .expect("dialog title should be visible");
            // The title starts to the right of the 64pt icon.
            assert!(
                title_left > center - 190.0 + 64.0,
                "{title}: title at {title_left}"
            );
        }
    }

    #[test]
    fn escape_from_discard_confirmation_keeps_the_wallet_draft() {
        for setup in [WalletSetup::Import, WalletSetup::Create] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            for escape in [false, true] {
                let mut input = egui::RawInput::default();
                if escape {
                    input.events.push(egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let _ = ctx.run(input, |ctx| {
                    assert_eq!(
                        discard_wallet_dialog(ctx, setup),
                        if escape { Some(false) } else { None }
                    );
                });
            }
        }
    }

    #[test]
    fn saved_wallet_reports_delivery_failure_without_claiming_save_failed() {
        assert_eq!(saved_message(true, Ok(())), "");
        let message = saved_message(true, Err(Failure::Transport));
        assert!(message.contains("Wallet saved in Keychain"));
        assert!(message.contains("Do not import it again"));
        assert!(!message.contains("Nothing was saved"));
        let message = saved_message(false, Err(Failure::Transport));
        assert!(message.contains("Sync from Keychain"));
        assert!(message.contains("could not be delivered"));
    }

    #[test]
    fn hiding_phrase_keeps_card_and_actions_in_place() {
        for width in [260.0, 356.0, 400.0, 560.0, 760.0] {
            for count in [12, 24] {
                let ctx = egui::Context::default();
                theme::configure(&ctx);
                let mut height = MIN_RECOVERY_CARD_HEIGHT;
                let mut actions_top: Option<f32> = None;
                for revealed in [true, false, true] {
                    let phrase = "abstract ".repeat(count);
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width + 32.0, 900.0),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default()
                                .frame(egui::Frame::new().inner_margin(16))
                                .show(ctx, |ui| {
                                    let bounds = ui.max_rect();
                                    let card = theme::group(ui, |ui| {
                                        phrase_card(ui, revealed.then_some(phrase.as_str()), height)
                                    })
                                    .inner;
                                    assert!(
                                        bounds.contains_rect(card.rect),
                                        "width={width} count={count} card={:?}",
                                        card.rect
                                    );
                                    if !revealed {
                                        assert!(
                                            (card.rect.height() - height).abs() < 0.5,
                                            "hidden card should keep the revealed height"
                                        );
                                    }
                                    if revealed {
                                        height = card.rect.height();
                                    }
                                    ui.add_space(14.0);
                                    let actions =
                                        ui.scope(|ui| phrase_actions(ui, revealed, false));
                                    let top = actions.response.rect.top();
                                    if let Some(previous) = actions_top {
                                        assert!(
                                            (top - previous).abs() < 0.5,
                                            "width={width} count={count} revealed={revealed}"
                                        );
                                    }
                                    actions_top = Some(top);
                                });
                        },
                    );
                }
            }
        }
    }

    #[test]
    fn backup_buttons_stay_on_one_row() {
        for width in [392.0, 420.0, 560.0] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 32.0, 200.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(16))
                        .show(ctx, |ui| {
                            let bounds = ui.max_rect();
                            let mut copy = false;
                            let row = ui.scope(|ui| {
                                backup_buttons(ui, Some(("Copy", true, &mut copy)), "Continue")
                            });
                            assert!(bounds.contains_rect(row.response.rect), "{width}");
                        });
                },
            );
            let center_y = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.pos.y + text.galley.size().y / 2.0)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{label} missing at {width}"))
            };
            let row = center_y("Cancel");
            for label in ["Copy", "Continue"] {
                assert!((center_y(label) - row).abs() < 1.0, "{label} at {width}");
            }
        }
    }

    #[test]
    fn copied_seed_phrase_notice_is_visible_at_supported_sizes() {
        for (width, height, words, scroll) in [
            (392.0, 420.0, 12, true),
            (560.0, 560.0, 12, false),
            (760.0, 560.0, 12, false),
            (560.0, 420.0, 24, true),
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut visible = false;
            for frame in 0..if scroll { 24 } else { 1 } {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width + 48.0, height),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::new().inner_margin(theme::PAGE_MARGIN))
                            .show(ctx, |ui| {
                                let page = page_scroll(Stage::ViewPhrase).show(ui, |ui| {
                                    theme::detail_header(
                                        ui,
                                        &"wallet-name-".repeat(5),
                                        "Seed phrase",
                                    );
                                    ui.add_space(14.0);
                                    theme::group(ui, |ui| {
                                        phrase_card(
                                            ui,
                                            Some(&"abstract ".repeat(words)),
                                            MIN_RECOVERY_CARD_HEIGHT,
                                        )
                                    });
                                    theme::footnote(ui, "Keep your screen private.");
                                    ui.add_space(14.0);
                                    phrase_actions(ui, true, true);
                                    let notice = theme::footnote(ui, SEED_CLIPBOARD_NOTICE);
                                    if scroll && frame == 0 {
                                        notice.scroll_to_me(None);
                                    }
                                    notice.rect
                                });
                                assert!(page.content_size.x <= width + 0.5);
                                visible = page.inner_rect.contains_rect(page.inner);
                            });
                    },
                );
                if visible {
                    break;
                }
            }
            assert!(
                visible,
                "{words} words at {width} × {height}: notice outside the viewport"
            );
        }
    }

    #[test]
    fn revealed_phrase_expires_and_cannot_reappear_after_focus_loss() {
        let now = Instant::now();
        let mut reveal = PhraseReveal::default();
        assert!(reveal.visible(now, true).is_none());
        reveal.show("public display fixture".into(), now);
        assert_eq!(
            reveal.visible(now + Duration::from_secs(59), true),
            Some("public display fixture")
        );
        assert!(
            reveal
                .visible(now + Duration::from_secs(60), true)
                .is_none()
        );
        assert!(reveal.phrase.is_empty());
        assert!(reveal.deadline.is_none());

        reveal.show("another public fixture".into(), now);
        assert!(reveal.visible(now, false).is_none());
        assert!(reveal.phrase.is_empty());
        assert!(reveal.visible(now, true).is_none());

        reveal.show("public display fixture".into(), now);
        reveal.clear();
        assert!(reveal.phrase.is_empty());
        assert!(reveal.visible(now, true).is_none());
    }

    #[test]
    fn recovery_grid_fits_twelve_and_twenty_four_words() {
        for width in [360.0, 400.0, 452.0] {
            for count in [12, 24] {
                let ctx = egui::Context::default();
                theme::configure(&ctx);
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width + 32.0, 600.0),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run(raw, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(16))
                        .show(ctx, |ui| {
                            let bounds = ui.max_rect();
                            let grid = ui.scope(|ui| {
                                recovery_words(ui, &"abstract ".repeat(count), 0.0, theme::INK);
                            });
                            assert!(
                                bounds.contains_rect(grid.response.rect),
                                "width={width}, count={count}, bounds={bounds:?}, grid={:?}",
                                grid.response.rect
                            );
                        });
                });
            }
        }
    }

    #[test]
    fn clipboard_is_allowed_on_public_pages_and_blocked_on_secret_pages() {
        for (stage, blocked) in [
            (Stage::Welcome, false),
            (Stage::Wallets, false),
            (Stage::Settings, false),
            (Stage::Details, false),
            (Stage::Secrets, true),
            (Stage::Reveal, true),
            (Stage::Backup, true),
            (Stage::Confirm, true),
            (Stage::Success, false),
            (Stage::ViewPhrase, true),
            (Stage::Delete, false),
            (Stage::Fatal, false),
        ] {
            assert_eq!(stage.blocks_clipboard(), blocked);
            let events = vec![
                Event::Copy,
                Event::Cut,
                Event::Paste("public sentinel".into()),
                Event::Text("t".into()),
            ];
            let mut raw = egui::RawInput {
                events: events.clone(),
                dropped_files: vec![egui::DroppedFile::default()],
                hovered_files: vec![egui::HoveredFile::default()],
                ..Default::default()
            };
            filter_input(&mut raw, stage.blocks_clipboard());
            assert_eq!(
                raw.events,
                if blocked {
                    vec![Event::Text("t".into())]
                } else {
                    events
                }
            );
            assert_eq!(raw.dropped_files, []);
            assert_eq!(raw.hovered_files, []);

            let ctx = egui::Context::default();
            let mut text = String::new();
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(
                        TextEdit::singleline(&mut text)
                            .id(Id::new("clipboard-field"))
                            .password(blocked),
                    )
                    .request_focus();
                });
            });
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(
                        TextEdit::singleline(&mut text)
                            .id(Id::new("clipboard-field"))
                            .password(blocked),
                    );
                });
            });
            assert_eq!(text, if blocked { "t" } else { "public sentinelt" });
        }
    }
}
