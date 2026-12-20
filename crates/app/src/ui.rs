mod accounts;
mod delete;
mod import_input;
mod phrase;
mod settings;
mod setup;
mod signers;
mod wallets;

use crate::catalog::{Catalog, PreferencesStore, SignerCatalog};
use crate::theme::{self, Appearance};
use crate::{
    macos::{self, Clipboard, ClipboardGate, SecureInput, Vault},
    model::{
        Curve, DeletePlan, ETH_DERIVATION_PATH, KeyRequest, PendingWallet, Result, SignerSummary,
        WalletError, WalletSetup, WalletSummary,
    },
};
use eframe::egui::{self, Event, ViewportCommand};
use phrase::{BackupConfirmation, ImportPhrase, PhraseReveal};
#[cfg(test)]
use phrase::{MIN_RECOVERY_CARD_HEIGHT, phrase_card};
use setup::{curve_selector, discard_wallet_dialog};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum WalletOutcome {
    BackupVerified,
    BackupSkipped,
    Imported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Stage {
    Welcome,
    Wallets,
    Signers,
    NewSigner,
    DeleteSigner,
    Settings,
    Details,
    Secrets,
    Reveal,
    Backup,
    Confirm,
    Success(WalletOutcome),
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
            Self::Wallets | Self::Signers | Self::Fatal => None,
            Self::DeleteSigner => Some(Self::Signers),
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

/// Deferred navigation target held while confirming discard of an unfinished wallet draft.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum PendingNavigation {
    SelectWallet(String),
    SelectSigner(String),
    AddWallet,
    StartWallet(WalletSetup),
    NewSigner,
    OpenSettings,
}

struct WalletApp {
    vault: Vault,
    stage: Stage,
    appearance: Appearance,
    applied_dark: Option<bool>,
    setup: WalletSetup,
    advanced_details: bool,
    name: String,
    path: String,
    curve: Curve,
    expected: String,
    mnemonic: ImportPhrase,
    import_input: import_input::ImportInput,
    passphrase: Zeroizing<String>,
    repeated_passphrase: Zeroizing<String>,
    backup_confirmation: BackupConfirmation,
    no_passphrase: bool,
    pending: Option<PendingWallet>,
    revealed: PhraseReveal,
    public_key: String,
    identifier: String,
    message: String,
    authentication_minutes: String,
    signer_authentication_minutes: String,
    cached_node_ttl: Option<u64>,
    cached_signer_ttl: Option<u64>,
    clipboard: Clipboard,
    export: Option<crate::export::ExportController>,
    clipboard_gate: ClipboardGate,
    secure_input: SecureInput,
    session: Session,
    wallets: Vec<WalletSummary>,
    signers: Vec<SignerSummary>,
    search: String,
    reset_search_editor: bool,
    selected_wallet: Option<String>,
    selected_signer: Option<String>,
    account_view: accounts::AccountView,
    signer_view: signers::SignerView,
    sidebar_visible: bool,
    copied: Option<&'static str>,
    status_toast: Option<(String, Instant)>,
    pending_navigation: Option<PendingNavigation>,
    deletion: Option<DeletePlan>,
    cli_result: Rc<Cell<Option<Result<()>>>>,
}

pub(crate) fn filter_input(raw: &mut egui::RawInput, blocked: bool) {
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
    fn show_toast(&mut self, message: impl Into<String>) {
        self.status_toast = Some((message.into(), Instant::now() + Duration::from_secs(3)));
    }

    fn sync_appearance(&mut self, ctx: &egui::Context) {
        let system_dark = ctx.system_theme() == Some(egui::Theme::Dark);
        let want_dark = self.appearance.resolve_dark(system_dark);
        if self.applied_dark != Some(want_dark) {
            theme::apply_appearance(ctx, self.appearance, system_dark);
            let bg = theme::palette_for(want_dark).canvas;
            let _ = macos::configure_window_background([bg.r(), bg.g(), bg.b()]);
            self.applied_dark = Some(want_dark);
        }
    }

    fn set_appearance(&mut self, ctx: &egui::Context, appearance: Appearance) {
        self.appearance = appearance;
        let _ = PreferencesStore::for_group(&self.vault.group)
            .and_then(|prefs| prefs.save_appearance(appearance));
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(match appearance {
            Appearance::System => egui::SystemTheme::SystemDefault,
            Appearance::Light => egui::SystemTheme::Light,
            Appearance::Dark => egui::SystemTheme::Dark,
        }));
        self.applied_dark = None;
        self.sync_appearance(ctx);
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

    fn importing_signer(&self) -> bool {
        self.stage == Stage::NewSigner && self.signer_view.mode == signers::NewSignerMode::Import
    }

    fn blocks_clipboard(&self) -> bool {
        self.export.is_some() || self.stage.blocks_clipboard() || self.importing_signer()
    }

    fn wipe_draft(&mut self) {
        self.signer_view.clear_import();
        self.account_view = accounts::AccountView::default();
        self.revealed.clear();
        self.clipboard.clear();
        self.mnemonic = ImportPhrase::default();
        self.import_input = import_input::ImportInput::default();
        self.passphrase.zeroize();
        self.repeated_passphrase.zeroize();
        self.backup_confirmation.clear();
        self.pending = None;
        self.pending_navigation = None;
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
        if previous == Stage::Wallets {
            self.show_wallets();
        } else {
            self.stage = previous;
        }
    }

    fn return_to_wallets(&mut self) {
        self.wipe_draft();
        self.deletion = None;
        self.message.clear();
        self.stage = Stage::Wallets;
    }

    pub(super) fn request_navigation(&mut self, target: PendingNavigation) {
        if self.stage.has_draft() {
            self.revealed.clear();
            self.clipboard.clear();
            self.pending_navigation = Some(target);
        } else {
            self.execute_navigation(target);
        }
    }

    fn execute_navigation(&mut self, target: PendingNavigation) {
        match target {
            PendingNavigation::SelectWallet(name) => {
                self.return_to_wallets();
                if !self.search.is_empty()
                    && !self
                        .wallets
                        .iter()
                        .any(|w| w.name == name && w.matches(&self.search))
                {
                    self.clear_search();
                }
                self.selected_wallet = Some(name);
            }
            PendingNavigation::SelectSigner(name) => {
                self.return_to_wallets();
                if !self.search.is_empty()
                    && !self
                        .signers
                        .iter()
                        .any(|s| s.name == name && s.matches(&self.search))
                {
                    self.clear_search();
                }
                self.selected_signer = Some(name);
                self.stage = Stage::Signers;
            }
            PendingNavigation::AddWallet => self.add_wallet(),
            PendingNavigation::StartWallet(setup) => self.start_wallet_setup(setup),
            PendingNavigation::NewSigner => self.start_new_signer(),
            PendingNavigation::OpenSettings => self.open_settings(),
        }
    }

    fn select_wallet(&mut self, name: String) {
        self.request_navigation(PendingNavigation::SelectWallet(name));
    }

    fn show_wallets(&mut self) {
        // A signer-only filter would immediately redirect Settings back to Signers.
        if self.stage == Stage::Settings && self.selected_entry().is_none() {
            self.clear_search();
        }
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
        match SignerCatalog::for_group(&self.vault.group).and_then(|c| c.load()) {
            Ok(entries) => self.signers = entries,
            Err(_) => self
                .message
                .push_str(" Signer cache unavailable. Sync to verify from Keychain."),
        }
        self.cached_node_ttl = self.vault.authentication_ttl().ok();
        self.cached_signer_ttl = self.vault.signer_authentication_ttl().ok();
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
            Err(WalletError::CatalogChanged) => {
                self.message =
                    "The wallet list changed during sync. Run Sync from Keychain again.".into();
                return;
            }
            Err(error) => {
                self.message = format!("Sync stopped ({error}). The previous list was kept.");
                return;
            }
        }
        let vault = &self.vault;
        match SignerCatalog::for_group(&vault.group)
            .and_then(|c| c.sync(|disk| vault.signer_summaries(&disk)))
        {
            Ok(sync) => {
                self.signers = sync.entries;
                let unavailable = self
                    .signers
                    .iter()
                    .filter(|s| s.state == crate::model::record::State::Unavailable)
                    .count();
                if unavailable > 0 || !sync.saved {
                    self.message = format!(
                        "{unavailable} unavailable signers. Their records were left untouched.{}",
                        if sync.saved {
                            ""
                        } else {
                            " The display cache was not updated."
                        }
                    );
                } else {
                    self.message.clear();
                    self.show_toast("Synced from Keychain");
                }
            }
            Err(WalletError::CatalogChanged) => {
                self.message =
                    "Wallets synced, but signers changed during sync. Run Sync again.".into();
            }
            Err(error) => {
                self.message = format!(
                    "Wallets synced, but signer sync stopped ({error}). Previous signers were kept."
                );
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
            Stage::Welcome => "Add to Keylet",
            Stage::Wallets => "Wallets",
            Stage::Signers => "Signers",
            Stage::NewSigner => "New Signer",
            Stage::DeleteSigner | Stage::Delete => "Confirm deletion",
            Stage::Settings => "Settings",
            Stage::Details | Stage::Secrets => match self.setup {
                WalletSetup::Create => "New wallet",
                WalletSetup::Import => "Import wallet",
            },
            Stage::Reveal | Stage::Backup | Stage::ViewPhrase => "Seed phrase",
            Stage::Confirm => "Verify backup",
            Stage::Success(WalletOutcome::Imported) => "Wallet imported",
            Stage::Success(WalletOutcome::BackupVerified | WalletOutcome::BackupSkipped) => {
                "Wallet created"
            }
            Stage::Fatal => "Unable to open the wallet",
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        match self.stage {
            Stage::Welcome => self.show_welcome(ui),
            Stage::Wallets => self.wallet_detail(ui),
            Stage::Signers => self.signer_detail(ui),
            Stage::NewSigner => self.show_new_signer(ui, focused),
            Stage::DeleteSigner => self.show_delete_signer(ui, focused),
            Stage::Settings => self.show_settings(ui, ctx),
            Stage::Details => self.show_details(ui),
            Stage::Secrets => self.show_secrets(ui, ctx, focused),
            Stage::Reveal => self.show_reveal(ui, focused),
            Stage::Backup => self.show_backup(ui, ctx, focused),
            Stage::Confirm => self.show_confirm(ui, focused),
            Stage::Success(outcome) => self.show_success(ui, ctx, outcome),
            Stage::ViewPhrase => self.show_view_phrase(ui, ctx, focused),
            Stage::Delete => self.show_delete(ui, ctx, focused),
            Stage::Fatal => {
                ui.label(&self.message);
                if theme::button_bar(ui, None, None, theme::Action::secondary("Quit")).default {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if !matches!(
            self.stage,
            Stage::Fatal | Stage::Wallets | Stage::Signers | Stage::ViewPhrase
        ) && !self.message.is_empty()
        {
            let p = theme::palette(ui);
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(p.danger_soft)
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.colored_label(p.danger_ink, &self.message);
                });
        }
    }

    fn page_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let p = theme::palette(ui);
        if matches!(self.stage, Stage::Wallets | Stage::Signers) && !self.message.is_empty() {
            ui.colored_label(p.danger_ink, &self.message);
            ui.add_space(8.0);
        }
        // The phrase page scrolls only its word grid. Its header and controls
        // must stay anchored even when an error is displayed.
        if self.stage == Stage::ViewPhrase {
            self.page_body(ui, ctx, focused);
        } else {
            page_scroll(self.stage).show(ui, |ui| self.page_body(ui, ctx, focused));
        }
    }

    fn page_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let max_width = match self.stage {
            Stage::Wallets | Stage::Signers | Stage::ViewPhrase => 720.0,
            Stage::Delete | Stage::DeleteSigner | Stage::Settings | Stage::NewSigner => 540.0,
            Stage::Reveal | Stage::Backup => 560.0,
            _ => 460.0,
        };
        let width = ui.available_width().min(max_width);
        ui.vertical_centered(|ui| {
            ui.set_width(width);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                // Wallet and signer pages draw their own header with an icon.
                if !matches!(
                    self.stage,
                    Stage::Wallets
                        | Stage::Signers
                        | Stage::ViewPhrase
                        | Stage::Delete
                        | Stage::DeleteSigner
                ) {
                    let wallet = match self.stage {
                        Stage::Success(_) => Some(self.name.as_str()),
                        Stage::Secrets if self.session == Session::Import => {
                            Some(self.name.as_str())
                        }
                        _ => None,
                    };
                    theme::page_header(ui, self.title(), wallet);
                }
                let has_pending = self.pending_navigation.is_some();
                self.content(ui, ctx, focused && !has_pending);
            });
        });
    }
}

impl eframe::App for WalletApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::palette_for(self.applied_dark.unwrap_or(false))
            .canvas
            .to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        filter_input(raw, self.blocks_clipboard());
        // AppKit can deliver loss and regain before a single redraw. Give the
        // sensitive page one unfocused frame before accepting input again.
        if self.blocks_clipboard()
            && raw.focused
            && raw.events.contains(&Event::WindowFocused(false))
        {
            raw.focused = false;
            ctx.request_repaint();
        }
        if self.stage == Stage::Secrets
            && self.setup == WalletSetup::Import
            && raw.focused
            && self.pending_navigation.is_none()
        {
            self.order_import_events(ctx, raw);
        } else {
            self.import_input.clear_events();
            self.clipboard_gate.clear_pastes();
        }
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(controller) = &mut self.export {
            if let Some(result) = controller.update(
                ctx,
                &self.vault,
                &self.clipboard_gate,
                &mut self.secure_input,
            ) {
                let quit = controller.quit_requested();
                self.export = None;
                self.clipboard_gate
                    .set_blocked(self.stage.blocks_clipboard());
                if let Err(error) = result {
                    self.show_toast(error.to_string());
                }
                if quit {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ctx.request_repaint();
            }
            return;
        }
        self.sync_appearance(ctx);
        let focused = ctx.input(|i| i.focused);
        let now = Instant::now();
        if self
            .status_toast
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline)
        {
            self.status_toast = None;
        }
        if self.stage != Stage::ViewPhrase {
            self.revealed.clear();
        }
        let phrase_visible = self.revealed.visible(now, focused).is_some();
        let contains_secrets = phrase_visible
            || self.importing_signer()
            || matches!(
                self.stage,
                Stage::Secrets | Stage::Reveal | Stage::Backup | Stage::Confirm
            );
        if let Err(error) = self.secure_input.set(focused && contains_secrets) {
            self.wipe_draft();
            self.cli_result.set(Some(Err(error)));
            self.message = error.user_message().into();
            self.stage = Stage::Fatal;
        }
        self.clipboard.tick(now);
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = theme::palette_for(self.applied_dark.unwrap_or(false));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.canvas)
                    .inner_margin(if self.session.command_line() {
                        theme::PAGE_MARGIN
                    } else {
                        egui::Margin::ZERO
                    }),
            )
            .show(ctx, |ui| {
                if self.session.command_line() {
                    self.page_content(ui, ctx, focused);
                } else {
                    self.wallet_browser(ui, ctx, focused);
                }
            });
        if self.pending_navigation.is_some() {
            match discard_wallet_dialog(ctx, self.setup) {
                Some(true) => {
                    if let Some(target) = self.pending_navigation.take() {
                        self.execute_navigation(target);
                    }
                }
                Some(false) => {
                    self.pending_navigation = None;
                }
                None => {}
            }
        }
        self.clipboard_gate.set_blocked(self.blocks_clipboard());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(controller) = &mut self.export {
            let _ = controller.fallback();
        }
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
    crate::export::install_exit_guard()?;
    let gate = ClipboardGate::new()?;
    let session = match (import.is_some(), delete.is_some()) {
        (_, true) => Session::Delete,
        (true, false) => Session::Import,
        (false, false) => Session::Browse,
    };
    let cli_mode = session.command_line();
    let outcome = Rc::new(Cell::new(None));
    let saved_appearance = PreferencesStore::for_group(&vault.group)
        .map_or(Appearance::System, |prefs| prefs.load_appearance());
    let mut app = WalletApp {
        vault,
        stage: Stage::Welcome,
        appearance: saved_appearance,
        applied_dark: None,
        setup: WalletSetup::Import,
        advanced_details: false,
        name: String::new(),
        path: ETH_DERIVATION_PATH.into(),
        curve: Curve::Secp256k1,
        expected: String::new(),
        mnemonic: ImportPhrase::default(),
        import_input: import_input::ImportInput::default(),
        passphrase: Zeroizing::new(String::new()),
        repeated_passphrase: Zeroizing::new(String::new()),
        backup_confirmation: BackupConfirmation::default(),
        no_passphrase: false,
        pending: None,
        revealed: PhraseReveal::default(),
        public_key: String::new(),
        identifier: String::new(),
        message: String::new(),
        authentication_minutes: String::new(),
        signer_authentication_minutes: String::new(),
        cached_node_ttl: None,
        cached_signer_ttl: None,
        clipboard: Clipboard::new(),
        export: None,
        clipboard_gate: gate,
        secure_input: SecureInput::new(),
        session,
        wallets: Vec::new(),
        signers: Vec::new(),
        search: String::new(),
        reset_search_editor: false,
        selected_wallet: None,
        selected_signer: None,
        account_view: accounts::AccountView::default(),
        signer_view: signers::SignerView::default(),
        sidebar_visible: true,
        copied: None,
        status_toast: None,
        pending_navigation: None,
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
                [920.0, 640.0]
            })
            .with_min_inner_size(if cli_mode {
                [640.0, 400.0]
            } else {
                [660.0, 440.0]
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
            let system_dark = cc.egui_ctx.system_theme() == Some(egui::Theme::Dark);
            theme::apply_appearance(&cc.egui_ctx, app.appearance, system_dark);
            let want_dark = app.appearance.resolve_dark(system_dark);
            app.applied_dark = Some(want_dark);
            let color = theme::palette_for(want_dark).canvas;
            let _ = macos::configure_window_background([color.r(), color.g(), color.b()]);
            Ok(Box::new(app))
        }),
    )
    .map_err(|_| WalletError::Configuration)?;
    if cli_mode {
        outcome.take().unwrap_or(Err(WalletError::Cancelled))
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
    mod import_events;
    use super::phrase::{backup_fields, phrase_actions, recovery_words};
    use super::settings::authentication_seconds;
    use super::setup::saved_message;
    use crate::model::StoredWallet;
    use crate::test_ui;
    use eframe::egui::{Id, TextEdit};

    #[test]
    fn embedded_app_icon_decodes() {
        let icon = super::app_icon();
        assert_eq!((icon.width, icon.height), (1024, 1024));
        assert_eq!(icon.rgba.len(), 1024 * 1024 * 4);
    }

    #[test]
    fn opening_settings_does_not_inherit_backup_scroll() {
        let ctx = test_ui::context();
        let render_page = |stage, scroll| {
            let mut input = test_ui::screen(304.0, 344.0);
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
            test_ui::panel(&ctx, input, |ui| {
                page_scroll(stage).show(ui, |ui| {
                    top = ui.label("Page heading").rect.top();
                    if stage == Stage::Backup {
                        ui.allocate_space(egui::vec2(1.0, 600.0));
                    }
                });
            });
            top
        };
        let settings_top = render_page(Stage::Settings, false);
        let backup_top = render_page(Stage::Backup, false);
        for _ in 0..8 {
            render_page(Stage::Backup, true);
        }
        assert!(render_page(Stage::Backup, false) < backup_top);
        // The same page must lay out at exactly the same offset.
        assert_eq!(
            render_page(Stage::Settings, false).to_bits(),
            settings_top.to_bits()
        );
    }

    #[test]
    fn curve_segments_fit_the_form_and_switch_both_ways() {
        for width in [280.0, 420.0] {
            let ctx = test_ui::context();
            let mut curve = Curve::Secp256k1;
            let mut path = String::from("custom");
            let mut bounds = egui::Rect::NOTHING;
            for target in [None, Some(Curve::Ed25519), Some(Curve::Secp256k1)] {
                let mut input = test_ui::screen(width + 32.0, 100.0);
                if let Some(target) = target {
                    let pos = egui::pos2(
                        bounds.left()
                            + bounds.width() * if target == Curve::Ed25519 { 0.75 } else { 0.25 },
                        bounds.center().y,
                    );
                    test_ui::click(&mut input, pos);
                }
                test_ui::padded_panel(&ctx, input, 16, |ui| {
                    bounds = curve_selector(ui, &mut curve, &mut path).rect;
                    assert!(ui.max_rect().contains_rect(bounds));
                });
                if let Some(target) = target {
                    assert_eq!(curve, target);
                    assert_eq!(path, crate::model::account_path(target, 0));
                } else {
                    assert_eq!(path, "custom");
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
            let ctx = test_ui::context();
            let mut confirmation = BackupConfirmation::default();
            confirmation.shuffle();
            test_ui::padded_panel(&ctx, test_ui::screen(width + 48.0, 360.0), 24, |ui| {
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
                let actions = ui.scope(|ui| {
                    theme::backup_buttons(ui, Some(theme::Action::secondary("Skip & save")), "Save")
                });
                assert!(
                    bounds.contains_rect(actions.response.rect),
                    "width={width}, actions={:?}, bounds={bounds:?}",
                    actions.response.rect
                );
            });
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
            assert_eq!(from.previous(), Some(to));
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
    fn success_page_only_suggests_backing_up_later_when_skipped() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.name = "demo".into();
        for (outcome, title) in [
            (WalletOutcome::BackupSkipped, "Wallet created"),
            (WalletOutcome::BackupVerified, "Wallet created"),
            (WalletOutcome::Imported, "Wallet imported"),
        ] {
            app.stage = Stage::Success(outcome);
            let output = test_ui::panel(&ctx, test_ui::screen(440.0, 480.0), |ui| {
                app.page_content(ui, &ctx, true);
            });
            test_ui::text_rect(&output, title);
            let contains = |text: &str| {
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text().contains(text))
                })
            };
            assert_eq!(
                contains("Backup complete."),
                outcome == WalletOutcome::BackupVerified
            );
            assert_eq!(
                contains("To back up later"),
                outcome == WalletOutcome::BackupSkipped
            );
        }
    }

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
            Stage::Success(WalletOutcome::BackupVerified),
            Stage::Success(WalletOutcome::BackupSkipped),
            Stage::Success(WalletOutcome::Imported),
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
            let ctx = test_ui::context();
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
            let title_left = test_ui::text_rect(&output, title).left();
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
            let ctx = test_ui::context();
            for escape in [false, true] {
                let mut input = egui::RawInput::default();
                if escape {
                    test_ui::press(&mut input, egui::Key::Escape);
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
        let message = saved_message(true, Err(WalletError::Transport));
        assert!(message.contains("Wallet saved in Keychain"));
        assert!(message.contains("Do not import it again"));
        assert!(!message.contains("Nothing was saved"));
        let message = saved_message(false, Err(WalletError::Transport));
        assert!(message.contains("Sync from Keychain"));
        assert!(message.contains("could not be delivered"));
    }

    #[test]
    fn hiding_phrase_keeps_card_and_actions_in_place() {
        for width in [260.0, 356.0, 400.0, 560.0, 760.0] {
            for count in [12, 24] {
                let ctx = test_ui::context();
                let mut height = MIN_RECOVERY_CARD_HEIGHT;
                let mut actions_top: Option<f32> = None;
                for revealed in [true, false, true] {
                    let phrase = "abstract ".repeat(count);
                    test_ui::padded_panel(&ctx, test_ui::screen(width + 32.0, 900.0), 16, |ui| {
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
                        let actions = ui.scope(|ui| phrase_actions(ui, revealed, false));
                        let top = actions.response.rect.top();
                        if let Some(previous) = actions_top {
                            assert!(
                                (top - previous).abs() < 0.5,
                                "width={width} count={count} revealed={revealed}"
                            );
                        }
                        actions_top = Some(top);
                    });
                }
            }
        }
    }

    fn assert_preview_phrase_notice(output: &egui::FullOutput, height: f32) {
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                let label = text.galley.text();
                assert!(!matches!(label, "Copy" | "Copied" | "Clear clipboard"));
                assert!(!label.starts_with("Clipboard clears"));
            }
        }
        assert!(
            test_ui::text_rect(output, super::phrase::PREVIEW_BACKUP_NOTICE).bottom() <= height
        );
    }

    #[test]
    fn masked_backup_offers_save_later_without_revealing_words() {
        let mut app = test_app();
        app.stage = Stage::Reveal;
        app.setup = WalletSetup::Create;
        let phrase = "abandon amount liar amount expire adjust cage candy arch gather drum buyer";
        app.pending = Some(PendingWallet::new(
            StoredWallet {
                version: 1,
                mnemonic: phrase.into(),
                passphrase: String::new(),
            },
            app.setup,
        ));
        for width in [332.0, 392.0, 560.0] {
            let ctx = test_ui::context();
            let draw = |app: &mut WalletApp, input, focused| {
                test_ui::padded_panel(&ctx, input, 16, |ui| app.show_reveal(ui, focused))
            };
            let screen = || test_ui::screen(width + 32.0, 500.0);
            let output = draw(&mut app, screen(), true);
            let later = test_ui::text_rect(&output, "Skip");
            let cancel = test_ui::text_rect(&output, "Cancel");
            let show = test_ui::text_rect(&output, "Show");
            assert!(
                later.right() < cancel.left() && show.right() <= width + 16.0,
                "{width}"
            );
            assert!(!output.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("abandon"))
            ));
            let mut input = screen();
            test_ui::click(&mut input, later.center());
            draw(&mut app, input, false);
            assert_eq!(app.stage, Stage::Reveal);
            assert!(app.pending.as_ref().unwrap().for_save().is_err());
            let mut input = screen();
            test_ui::click(&mut input, show.center());
            draw(&mut app, input, true);
            assert_eq!(app.stage, Stage::Backup);
            let visible = test_ui::padded_panel(&ctx, screen(), 16, |ui| {
                app.show_backup(ui, &ctx, true);
            });
            assert!(
                test_ui::text_rect(&visible, "Hide")
                    .center()
                    .distance(show.center())
                    < 0.5
            );
            assert_eq!(test_ui::text_rect(&visible, "Cancel"), cancel);
            let next = test_ui::text_rect(&visible, "Continue");
            assert!((next.center().y - show.center().y).abs() < 0.5);
            if cfg!(feature = "signer-lab") {
                assert_preview_phrase_notice(&visible, 500.0);
            } else {
                assert!(test_ui::text_rect(&visible, "Copy").top() > show.bottom());
            }
            let mut input = screen();
            test_ui::click(&mut input, show.center());
            test_ui::padded_panel(&ctx, input, 16, |ui| app.show_backup(ui, &ctx, true));
            assert_eq!(app.stage, Stage::Reveal);
            assert!(!app.clipboard.has_copy());
        }
    }

    #[test]
    fn backup_buttons_stay_on_one_row() {
        for width in [392.0, 420.0, 560.0] {
            let ctx = test_ui::context();
            let render = |input| {
                let mut clicks = None;
                let output = test_ui::padded_panel(&ctx, input, 16, |ui| {
                    let bounds = ui.max_rect();
                    let row = ui.scope(|ui| {
                        theme::backup_buttons(
                            ui,
                            Some(theme::Action::secondary("Copy")),
                            "Continue",
                        )
                    });
                    assert!(bounds.contains_rect(row.response.rect), "{width}");
                    clicks = Some(row.inner);
                });
                (output, clicks.expect("button row drawn"))
            };
            let (output, _) = render(test_ui::screen(width + 32.0, 200.0));
            let cancel = test_ui::text_rect(&output, "Cancel").center();
            for label in ["Copy", "Cancel", "Continue"] {
                let center = test_ui::text_rect(&output, label).center();
                assert!((center.y - cancel.y).abs() < 1.0, "{label} at {width}");
                let mut input = test_ui::screen(width + 32.0, 200.0);
                test_ui::click(&mut input, center);
                let (_, clicks) = render(input);
                assert_eq!(clicks.leading, label == "Copy");
                assert_eq!(clicks.secondary, label == "Cancel");
                assert_eq!(clicks.default, label == "Continue");
            }
        }
    }

    #[test]
    fn phrase_controls_stay_visible_through_reveal_scroll_copy_and_hide() {
        for (w, h, sidebar) in [
            (660.0, 440.0, 214.0),
            (660.0, 440.0, 280.0),
            (920.0, 640.0, 300.0),
        ] {
            for count in [12, 24] {
                let ctx = test_ui::context();
                ctx.data_mut(|data| {
                    data.insert_persisted(
                        Id::new("wallet-sidebar"),
                        egui::containers::panel::PanelState {
                            rect: egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(sidebar, h),
                            ),
                        },
                    );
                });
                let mut app = test_app();
                app.stage = Stage::ViewPhrase;
                app.name = "W".repeat(64);
                let draw = |app: &mut WalletApp, input| {
                    test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
                };
                let screen = || test_ui::screen(w, h);
                app.show_toast("Settings saved");
                let masked = draw(&mut app, screen());
                let toggle = test_ui::text_rect(&masked, "Show").center();
                app.status_toast = None;
                app.message = "Seed phrase not shown (AUTHENTICATION_FAILED).".into();
                let error = draw(&mut app, screen());
                assert!(test_ui::text_rect(&error, &app.message).bottom() <= h);
                assert!(test_ui::text_rect(&error, "Show").contains(toggle));
                app.message.clear();
                app.revealed.show("example ".repeat(count), Instant::now());
                let mut out = draw(&mut app, screen());
                assert!(test_ui::text_rect(&out, "Hide").contains(toggle));
                if count == 24 {
                    let mut scroll = screen();
                    scroll.events.extend([
                        Event::PointerMoved(egui::pos2(400.0, 220.0)),
                        Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -400.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                    draw(&mut app, scroll);
                    for _ in 0..24 {
                        out = draw(&mut app, screen());
                    }
                    assert!(test_ui::text_rect(&out, "24").bottom() < toggle.y);
                }
                if cfg!(feature = "signer-lab") {
                    assert_preview_phrase_notice(&out, h);
                } else {
                    let mut click = screen();
                    test_ui::click(&mut click, test_ui::text_rect(&out, "Copy").center());
                    draw(&mut app, click);
                    out = draw(&mut app, screen());
                    let clear = test_ui::text_rect(&out, "Clear clipboard");
                    assert!(clear.right() < test_ui::text_rect(&out, "Copied").left());
                    assert!(test_ui::text_rect(&out, "Hide").contains(toggle));
                    assert!(
                        out.shapes.iter().any(|shape| {
                            matches!(&shape.shape, egui::Shape::Text(t)
                            if t.galley.text().starts_with("Clipboard clears")
                                && t.pos.y + t.galley.size().y <= h)
                        }),
                        "clipboard notice must fit at {w} × {h}"
                    );
                }
                let mut hide = screen();
                test_ui::click(&mut hide, toggle);
                draw(&mut app, hide);
                assert!(test_ui::text_rect(&draw(&mut app, screen()), "Show").contains(toggle));
                app.clipboard.clear();
            }
        }
    }

    #[test]
    fn search_shows_matching_category_without_leaving_forms() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.wallets.push(WalletSummary {
            name: "trading".into(),
            ..Default::default()
        });
        app.signers.push(SignerSummary {
            state: crate::model::record::State::Cached,
            name: "bot".into(),
            curve: None,
            public_key: None,
            address: None,
            origin: None,
        });
        let mut first = app.signers[0].clone();
        "alpha".clone_into(&mut first.name);
        app.signers.insert(0, first);
        for (query, stage) in [
            ("t", Stage::Wallets),
            ("bot", Stage::Signers),
            ("", Stage::Signers),
            ("t", Stage::Signers),
            ("missing", Stage::Signers),
            ("", Stage::Signers),
            ("trading", Stage::Wallets),
            ("missing", Stage::Wallets),
            ("bot", Stage::Signers),
        ] {
            query.clone_into(&mut app.search);
            let out = test_ui::panel(&ctx, test_ui::screen(660.0, 440.0), |ui| {
                app.wallet_browser(ui, &ctx, true);
            });
            assert_eq!(app.stage, stage, "{query}");
            if query == "missing" {
                test_ui::text_rect(&out, "No Results");
            } else if stage == Stage::Signers {
                assert_eq!(
                    app.selected_signer_entry().map(|s| s.name.as_str()),
                    Some("bot")
                );
            }
        }
        app.stage = Stage::Settings;
        test_ui::panel(&ctx, test_ui::screen(660.0, 440.0), |ui| {
            app.wallet_browser(ui, &ctx, true);
        });
        assert_eq!(app.stage, Stage::Settings);
        app.navigate_back();
        test_ui::panel(&ctx, test_ui::screen(660.0, 440.0), |ui| {
            app.wallet_browser(ui, &ctx, true);
        });
        assert_eq!(app.stage, Stage::Wallets);
        assert!(
            app.search.is_empty(),
            "leaving Settings should keep the wallet homepage visible"
        );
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
    fn wide_backup_keeps_three_compact_rows() {
        let ctx = test_ui::context();
        test_ui::padded_panel(&ctx, test_ui::screen(560.0, 440.0), 0, |ui| {
            let card = phrase_card(ui, Some(&"example ".repeat(12)), MIN_RECOVERY_CARD_HEIGHT);
            // Three 32-point rows, two 6-point gaps and 14 points of padding per side.
            assert!(card.rect.height() <= 136.5, "{:?}", card.rect);
        });
    }

    #[test]
    fn recovery_grid_fits_twelve_and_twenty_four_words() {
        for width in [360.0, 400.0, 452.0] {
            for count in [12, 24] {
                let ctx = test_ui::context();
                let raw = test_ui::screen(width + 32.0, 600.0);
                test_ui::padded_panel(&ctx, raw, 16, |ui| {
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
            }
        }
    }

    #[test]
    fn clipboard_editor_copies_cuts_and_pastes_only_on_public_pages() {
        let mut app = test_app();
        let ctx = test_ui::context();
        let mut text = String::from("public fixture");
        let mut frame = |stage, events: Vec<Event>| {
            app.stage = stage;
            let mut raw = test_ui::screen(600., 440.);
            raw.events = events;
            eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
            let output = test_ui::panel(&ctx, raw, |ui| {
                ui.add(TextEdit::singleline(&mut text)).request_focus();
            });
            let copy = output
                .platform_output
                .commands
                .into_iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(value) => Some(value),
                    _ => None,
                });
            (text.clone(), copy)
        };
        let select_all = || Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        frame(Stage::Wallets, vec![]);
        let (value, copy) = frame(Stage::Wallets, vec![select_all(), Event::Copy]);
        assert_eq!(value, "public fixture");
        assert_eq!(copy.as_deref(), Some("public fixture"));
        let (value, copy) = frame(
            Stage::ViewPhrase,
            vec![Event::Cut, Event::Paste("blocked".into())],
        );
        assert_eq!(value, "public fixture");
        assert!(copy.is_none());
        let (value, copy) = frame(Stage::Wallets, vec![select_all(), Event::Cut]);
        assert_eq!(value, "");
        assert_eq!(copy.as_deref(), Some("public fixture"));
        let (value, _) = frame(Stage::Wallets, vec![Event::Paste(copy.unwrap())]);
        assert_eq!(value, "public fixture");
    }

    #[test]
    fn clipboard_shortcuts_resume_after_export() {
        let mut app = test_app();
        app.stage = Stage::Signers;
        let ctx = egui::Context::default();
        for exporting in [false, true, false] {
            app.export =
                exporting.then(|| crate::export::ExportController::new("fixture".into(), None));
            let mut raw = egui::RawInput {
                events: vec![
                    Event::Copy,
                    Event::Cut,
                    Event::Paste("public fixture".into()),
                ],
                ..Default::default()
            };
            eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
            assert_eq!(raw.events.len(), if exporting { 0 } else { 3 });
        }
    }

    #[test]
    fn clipboard_is_allowed_on_public_pages_and_blocked_on_secret_pages() {
        for (stage, blocked) in [
            (Stage::Welcome, false),
            (Stage::Wallets, false),
            (Stage::Signers, false),
            (Stage::NewSigner, false),
            (Stage::DeleteSigner, false),
            (Stage::Settings, false),
            (Stage::Details, false),
            (Stage::Secrets, true),
            (Stage::Reveal, true),
            (Stage::Backup, true),
            (Stage::Confirm, true),
            (Stage::Success(WalletOutcome::BackupVerified), false),
            (Stage::Success(WalletOutcome::BackupSkipped), false),
            (Stage::Success(WalletOutcome::Imported), false),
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
            let mut app = test_app();
            app.stage = stage;
            eframe::App::raw_input_hook(&mut app, &egui::Context::default(), &mut raw);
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
            test_ui::panel(&ctx, egui::RawInput::default(), |ui| {
                ui.add(
                    TextEdit::singleline(&mut text)
                        .id(Id::new("clipboard-field"))
                        .password(blocked),
                )
                .request_focus();
            });
            test_ui::panel(&ctx, raw, |ui| {
                ui.add(
                    TextEdit::singleline(&mut text)
                        .id(Id::new("clipboard-field"))
                        .password(blocked),
                );
            });
            assert_eq!(text, if blocked { "t" } else { "public sentinelt" });
        }
    }

    #[test]
    fn seed_phrase_page_with_progress_hairline_keeps_actions_stationary() {
        let ctx = test_ui::context();
        let mut toggle_centers = Vec::new();
        for (phrase, remaining) in [
            (None, None),
            (
                Some("abandon amount liar amount expire adjust cage candy arch gather drum buyer"),
                Some(52_u64),
            ),
            (None, None),
        ] {
            let output = test_ui::padded_panel(
                &ctx,
                test_ui::screen(560.0, 480.0),
                theme::PAGE_MARGIN,
                |ui| {
                    theme::detail_header(ui, "trading", "Seed Phrase");
                    ui.add_space(14.0);
                    theme::group(ui, |ui| {
                        phrase_card(ui, phrase, MIN_RECOVERY_CARD_HEIGHT);
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 14,
                                right: 14,
                                top: 0,
                                bottom: 10,
                            })
                            .show(ui, |ui| {
                                theme::progress_hairline(ui, remaining, 60);
                            });
                    });
                    theme::footnote(ui, "Anyone with these words can take your funds.");
                    ui.add_space(14.0);
                    phrase_actions(ui, phrase.is_some(), false);
                },
            );
            let label = if phrase.is_some() { "Hide" } else { "Show" };
            toggle_centers.push(test_ui::text_rect(&output, label).center());
        }
        assert!(
            toggle_centers
                .iter()
                .all(|pos| pos.distance(toggle_centers[0]) < 0.5),
            "{toggle_centers:?}"
        );
    }

    #[test]
    fn clicking_show_again_hides_instead_of_copying() {
        use super::phrase::PhraseAction;
        for width in [332.0, 560.0, 720.0] {
            let ctx = test_ui::context();
            let screen = || test_ui::screen(width + 32.0, 90.0);
            let draw = |input, shown, copied| {
                let mut action = None;
                let output = test_ui::padded_panel(&ctx, input, 16, |ui| {
                    action = phrase_actions(ui, shown, copied);
                });
                (output, action)
            };
            let (masked, _) = draw(screen(), false, false);
            let toggle = test_ui::text_rect(&masked, "Show").center();
            for copied in [false, true] {
                let (shown, _) = draw(screen(), true, copied);
                if cfg!(feature = "signer-lab") {
                    let mut input = screen();
                    test_ui::click(&mut input, toggle);
                    assert_eq!(draw(input, true, copied).1, Some(PhraseAction::Hide));
                    continue;
                }
                let copy = test_ui::text_rect(&shown, if copied { "Copied" } else { "Copy" });
                assert!(copy.right() < toggle.x);
                for (pos, expected) in [
                    (toggle, PhraseAction::Hide),
                    (copy.center(), PhraseAction::Copy),
                ] {
                    let mut input = screen();
                    test_ui::click(&mut input, pos);
                    assert_eq!(draw(input, true, copied).1, Some(expected));
                }
            }
        }
    }

    #[test]
    fn settings_auth_labels_fit_narrow_window_without_truncation() {
        let ctx = test_ui::context();
        let mut node = String::from("5");
        let mut signer = String::from("0");
        let output = test_ui::padded_panel(&ctx, test_ui::screen(400.0, 240.0), 16, |ui| {
            theme::group(ui, |ui| {
                theme::form_row(ui, "Node.js", |ui| {
                    theme::text_field(ui, &mut node, 20, 56.0);
                });
                theme::group_separator(ui);
                theme::form_row(ui, "Signer", |ui| {
                    theme::text_field(ui, &mut signer, 20, 56.0);
                });
            });
        });
        test_ui::text_rect(&output, "Node.js");
        test_ui::text_rect(&output, "Signer");
    }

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
        app.clipboard.copy(&fixture).unwrap();
        let empty = "Keep the original key backed up. Paste leaves your clipboard unchanged.";
        for (preview, next) in [
            ("Verify Solana Address", "secp256k1 (EVM / BTC)"),
            ("Verify Compressed Public Key", "Random Key"),
        ] {
            click(&mut app, "Paste");
            let output = draw(&mut app, screen(), true);
            test_ui::text_rect(&output, preview);
            assert!(test_ui::text_rect(&output, "Import Signer").right() <= 414.0);
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    assert!(!text.galley.text().contains(&fixture));
                }
            }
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
    }

    fn test_app() -> WalletApp {
        let clipboard = Clipboard::isolated();
        let clipboard_gate = ClipboardGate::noop(&clipboard);
        WalletApp {
            vault: Vault {
                group: "test.keylet.ui".into(),
            },
            stage: Stage::Wallets,
            appearance: Appearance::Light,
            applied_dark: Some(false),
            setup: WalletSetup::Import,
            advanced_details: false,
            name: String::new(),
            path: ETH_DERIVATION_PATH.into(),
            curve: Curve::Secp256k1,
            expected: String::new(),
            mnemonic: ImportPhrase::default(),
            import_input: import_input::ImportInput::default(),
            passphrase: Zeroizing::new(String::new()),
            repeated_passphrase: Zeroizing::new(String::new()),
            backup_confirmation: BackupConfirmation::default(),
            no_passphrase: false,
            pending: None,
            revealed: PhraseReveal::default(),
            public_key: String::new(),
            identifier: String::new(),
            message: String::new(),
            authentication_minutes: String::new(),
            signer_authentication_minutes: String::new(),
            cached_node_ttl: None,
            cached_signer_ttl: None,
            clipboard,
            export: None,
            clipboard_gate,
            secure_input: SecureInput::new(),
            session: Session::Browse,
            wallets: Vec::new(),
            signers: Vec::new(),
            search: String::new(),
            reset_search_editor: false,
            selected_wallet: None,
            selected_signer: None,
            account_view: accounts::AccountView::default(),
            signer_view: signers::SignerView::default(),
            sidebar_visible: true,
            copied: None,
            status_toast: None,
            pending_navigation: None,
            deletion: None,
            cli_result: Rc::new(Cell::new(None)),
        }
    }

    fn import_frame(
        app: &mut WalletApp,
        ctx: &egui::Context,
        mut input: egui::RawInput,
    ) -> egui::FullOutput {
        eframe::App::raw_input_hook(app, ctx, &mut input);
        test_ui::padded_panel(ctx, input, 16, |ui| {
            app.show_secrets(ui, ctx, ctx.input(|i| i.focused));
        })
    }

    #[test]
    fn failed_phrase_replacement_blocks_import_even_after_pasting_passphrases() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        app.name = "demo".into();
        let words = "test test test test test test test test test test test junk";
        let screen = || test_ui::screen(460.0, 660.0);
        import_frame(&mut app, &ctx, screen());
        let paste = |app: &mut WalletApp, id, text: &str| {
            ctx.memory_mut(|m| m.request_focus(id));
            app.clipboard.copy(text).unwrap();
            assert!(app.clipboard_gate.simulate_command_key("v", 9));
            import_frame(app, &ctx, screen())
        };
        paste(&mut app, ImportPhrase::id(0), words);
        app.no_passphrase = true;
        app.prepare_wallet().unwrap();
        paste(&mut app, ImportPhrase::id(0), &"abandon ".repeat(11));
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
        app.no_passphrase = false;
        paste(&mut app, Id::new("passphrase"), "fixture");
        let out = paste(&mut app, Id::new("repeat-passphrase"), "fixture");
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
        assert!(out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
        ));
        paste(&mut app, ImportPhrase::id(0), "test");
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Mnemonic));
        let mut edit = screen();
        test_ui::press(&mut edit, egui::Key::Backspace);
        import_frame(&mut app, &ctx, edit);
        assert!(!app.mnemonic.paste_failed);
        paste(&mut app, ImportPhrase::id(0), "wrong length");
        assert!(app.mnemonic.paste_failed);
        paste(&mut app, ImportPhrase::id(0), words);
        app.prepare_wallet().unwrap();
    }

    #[test]
    fn import_click_then_paste_uses_the_new_field_and_keeps_password_masked() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        app.mnemonic.visible_until = Some(Instant::now() + Duration::from_secs(60));
        let screen = || test_ui::screen(460.0, 670.0);
        let out = import_frame(&mut app, &ctx, screen());
        ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
        let mut click = screen();
        test_ui::click(
            &mut click,
            test_ui::text_rect(&out, "Passphrase (optional)").left_bottom()
                + egui::vec2(50.0, 20.0),
        );
        app.clipboard.copy("coffee").unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        let out = import_frame(&mut app, &ctx, click);
        assert_eq!(app.passphrase.as_str(), "coffee");
        assert!(app.mnemonic.words[0].is_empty());
        assert!(!out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("coffee"))
        ));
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
        assert_eq!(app.mnemonic.words[0].as_str(), "test");
        assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
        assert_eq!(app.passphrase.as_str(), "coffee");
    }

    fn select_all_input() -> egui::RawInput {
        let mut input = test_ui::screen(460.0, 670.0);
        input.events.push(Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        input
    }

    #[test]
    fn import_failed_passwords_require_independent_correction_even_after_seed_paste() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        app.name = "demo".into();
        let screen = || test_ui::screen(460.0, 670.0);
        let words = "test test test test test test test test test test test junk";
        app.mnemonic.paste(0, words).unwrap();
        *app.passphrase = "old".into();
        *app.repeated_passphrase = "old".into();
        import_frame(&mut app, &ctx, screen());
        let paste = |app: &mut WalletApp, id, text: &str, input| {
            ctx.memory_mut(|m| m.request_focus(id));
            app.clipboard.copy(text).unwrap();
            assert!(app.clipboard_gate.simulate_command_key("v", 9));
            import_frame(app, &ctx, input)
        };
        for id in phrase::PASSPHRASE_IDS {
            paste(&mut app, Id::new(id), "bad\n", select_all_input());
        }
        let out = paste(&mut app, ImportPhrase::id(0), words, screen());
        assert_eq!(out.shapes.iter().filter(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
        ).count(), 2);
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        paste(&mut app, Id::new("passphrase"), "old", select_all_input());
        assert_eq!(app.import_input.failed_passphrases, [false, true]);
        assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
        for id in phrase::PASSPHRASE_IDS {
            paste(&mut app, Id::new(id), "新 pass", select_all_input());
        }
        assert_eq!(app.prepare_wallet().unwrap().passphrase, "新 pass");
    }

    #[test]
    fn import_noop_backspace_keeps_failed_passphrase_blocked() {
        for (index, field) in phrase::PASSPHRASE_IDS.into_iter().enumerate() {
            let ctx = test_ui::context();
            let mut app = test_app();
            app.stage = Stage::Secrets;
            app.name = "demo".into();
            app.mnemonic
                .paste(
                    0,
                    "test test test test test test test test test test test junk",
                )
                .unwrap();
            *app.passphrase = "old".into();
            *app.repeated_passphrase = "old".into();
            let screen = || test_ui::screen(460.0, 670.0);
            import_frame(&mut app, &ctx, screen());
            ctx.memory_mut(|m| m.request_focus(Id::new(field)));
            app.clipboard.copy("invalid\n").unwrap();
            assert!(app.clipboard_gate.simulate_command_key("v", 9));
            import_frame(&mut app, &ctx, screen());
            assert!(app.import_input.failed_passphrases[index]);
            let mut home = screen();
            test_ui::press(&mut home, egui::Key::Home);
            import_frame(&mut app, &ctx, home);
            let mut backspace = screen();
            test_ui::press(&mut backspace, egui::Key::Backspace);
            let output = import_frame(&mut app, &ctx, backspace);
            assert_eq!(app.passphrase.as_str(), "old");
            assert_eq!(app.repeated_passphrase.as_str(), "old");
            assert!(app.import_paste_blocked());
            assert_eq!(app.prepare_wallet().err(), Some(WalletError::Input));
            assert!(output.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Paste failed"))
            ));
            let mut edit = screen();
            edit.events.push(Event::Text("x".into()));
            import_frame(&mut app, &ctx, edit);
            assert!(!app.import_paste_blocked());
        }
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
        assert!(app.mnemonic.words[0].is_empty());
        paste(&mut app, ImportPhrase::id(0), true);
        assert_eq!(app.mnemonic.words[0].as_str(), "fixture");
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
        assert_eq!(app.import_input.failed_passphrases, [true, false]);
        app.clipboard.copy(&"a".repeat(4096)).unwrap();
        paste(&mut app, ImportPhrase::id(0), true);
        assert_eq!(app.mnemonic.words[0].as_str(), "fixture");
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
            app.mnemonic.phrase().unwrap().as_str(),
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

    #[test]
    fn import_can_show_words_without_revealing_passphrases_or_losing_the_draft() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        let words = "test test test test test test test test test test test junk";
        app.clipboard.copy(words).unwrap();
        *app.passphrase = "secret fixture".into();
        *app.repeated_passphrase = "secret fixture".into();
        let screen = || test_ui::screen(352.0, 720.0);
        let draw = |app: &mut WalletApp, mut input: egui::RawInput, focused| {
            input.focused = focused;
            import_frame(app, &ctx, input)
        };
        let toggle = |app: &mut WalletApp, label| {
            let output = draw(app, screen(), true);
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&output, label).center());
            draw(app, click, true)
        };
        let check = |output: &egui::FullOutput, shown| {
            let mut visible = Vec::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    let value = text.galley.text();
                    assert!(!value.contains("secret fixture"));
                    if matches!(value, "test" | "junk") {
                        visible.push(value);
                    }
                }
            }
            assert_eq!(visible.join(" "), if shown { words } else { "" });
            assert!(
                !output
                    .platform_output
                    .commands
                    .iter()
                    .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_)))
            );
        };
        draw(&mut app, screen(), true);
        ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        check(&draw(&mut app, screen(), true), false);
        check(&toggle(&mut app, "Show"), true);
        check(&toggle(&mut app, "Hide"), false);
        check(&toggle(&mut app, "Show"), true);
        check(&draw(&mut app, screen(), false), false);
        check(&draw(&mut app, screen(), true), false);
        check(&toggle(&mut app, "Show"), true);
        let mut bounce = screen();
        bounce.events = vec![Event::WindowFocused(false), Event::WindowFocused(true)];
        check(&import_frame(&mut app, &ctx, bounce), false);
        check(&draw(&mut app, screen(), true), false);
        check(&toggle(&mut app, "Show"), true);
        app.mnemonic.visible_until = Some(Instant::now());
        check(&draw(&mut app, screen(), true), false);
        assert_eq!(app.mnemonic.phrase().unwrap().as_str(), words);
        assert_eq!(app.clipboard.paste_text().unwrap().as_str(), words);
        check(&toggle(&mut app, "Show"), true);
        app.navigate_back();
        assert!(app.mnemonic.visible_until.is_none());
    }

    #[test]
    fn import_grid_advances_on_space_and_replaces_only_one_word() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        let screen = || test_ui::screen(440.0, 540.0);
        let draw = |app: &mut WalletApp, input| import_frame(app, &ctx, input);
        let output = draw(&mut app, screen());
        let mut click = screen();
        test_ui::click(
            &mut click,
            test_ui::text_rect(&output, "01").center() + egui::vec2(42.0, 0.0),
        );
        draw(&mut app, click);
        let mut type_word = screen();
        type_word.events.push(Event::Text("test ".into()));
        draw(&mut app, type_word);
        assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
        app.clipboard.copy("junk").unwrap();
        assert!(app.clipboard_gate.simulate_command_key("v", 9));
        draw(&mut app, screen());
        assert_eq!(app.mnemonic.words[0].as_str(), "test");
        assert_eq!(app.mnemonic.words[1].as_str(), "junk");
        assert_eq!(app.mnemonic.phrase().err(), Some(WalletError::Mnemonic));
    }

    #[test]
    fn import_grid_splits_fast_typing_across_cells() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        let screen = || test_ui::screen(460.0, 600.0);
        import_frame(&mut app, &ctx, screen());
        ctx.memory_mut(|m| m.request_focus(ImportPhrase::id(0)));
        let mut input = screen();
        input.events = ["test", " ", "j"].map(|s| Event::Text(s.into())).into();
        import_frame(&mut app, &ctx, input);
        assert_eq!(app.mnemonic.words[0].as_str(), "test");
        assert_eq!(app.mnemonic.words[1].as_str(), "j");
        assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(1)));
        let mut more = screen();
        more.events.push(Event::Text("unk test ".into()));
        import_frame(&mut app, &ctx, more);
        assert_eq!(app.mnemonic.words[1].as_str(), "junk");
        assert_eq!(app.mnemonic.words[2].as_str(), "test");
        assert_eq!(ctx.memory(egui::Memory::focused), Some(ImportPhrase::id(3)));
    }

    #[test]
    fn import_grid_supports_all_phrase_lengths_and_preserves_words_on_bad_paste() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Secrets;
        for count in [12, 15, 18, 21, 24] {
            let words = "abstract ".repeat(count);
            app.mnemonic.paste(0, &words).unwrap();
            assert_eq!(app.mnemonic.phrase().unwrap().as_str(), words.trim());
            assert!(app.mnemonic.paste(0, "too few words").is_err());
            assert!(
                app.mnemonic
                    .words
                    .iter()
                    .all(|word| word.as_str() == "abstract")
            );
            assert_eq!(app.mnemonic.words.len(), count);
            assert!(app.mnemonic.phrase().is_err());
            for width in [320.0, 380.0, 460.0] {
                let out =
                    test_ui::padded_panel(&ctx, test_ui::screen(width + 32.0, 880.0), 16, |ui| {
                        app.show_secrets(ui, &ctx, true);
                    });
                let pass = test_ui::text_rect(&out, "Passphrase (optional)");
                for i in 1..=count {
                    let number = test_ui::text_rect(&out, &format!("{i:02}"));
                    assert!(number.right() < width && number.bottom() < pass.top());
                }
            }
        }
        app.wipe_draft();
        assert_eq!(app.mnemonic.words.len(), 12);
        assert!(app.mnemonic.words.iter().all(|word| word.is_empty()));
    }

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
            app.mnemonic
                .paste(
                    0,
                    "test test test test test test test test test test test junk",
                )
                .unwrap();
            app.prepare_wallet().unwrap();
            assert_eq!(app.identifier, expected);
            app.expected = expected.into();
            app.prepare_wallet().unwrap();
            app.expected = format!("0x{}", "0".repeat(expected.len() - 2));
            assert_eq!(app.prepare_wallet().err(), Some(mismatch));
        }
    }

    #[test]
    fn add_menu_opens_each_form_directly_without_a_sidebar_action() {
        for (label, setup, title) in [
            ("New Wallet", Some(WalletSetup::Create), "New wallet"),
            ("Import Wallet", Some(WalletSetup::Import), "Import wallet"),
            ("New Signer", None, "New Signer"),
        ] {
            let ctx = test_ui::context();
            let mut app = test_app();
            let screen = || test_ui::screen(920.0, 640.0);
            let draw = |app: &mut WalletApp, input| {
                test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
            };
            let initial = draw(&mut app, screen());
            test_ui::text_rect(&initial, "Signers");
            assert!(!initial.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Add Signer…")));
            let mut click = screen();
            test_ui::click(&mut click, egui::pos2(864.0, 19.0));
            draw(&mut app, click);
            let menu = draw(&mut app, screen());
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&menu, label).center());
            draw(&mut app, click);
            if let Some(expected) = setup {
                assert_eq!(app.stage, Stage::Details);
                assert_eq!(app.setup, expected);
            } else {
                assert_eq!(app.stage, Stage::NewSigner);
            }
            test_ui::text_rect(&draw(&mut app, screen()), title);
            app.navigate_back();
            assert_eq!(
                app.stage,
                if setup.is_some() {
                    Stage::Welcome
                } else {
                    Stage::Wallets
                }
            );
        }
    }

    #[test]
    fn returning_from_settings_resets_search_preedit() {
        for escape in [false, true] {
            let ctx = test_ui::context();
            let mut app = test_app();
            app.signers.push(SignerSummary {
                state: crate::model::record::State::Cached,
                name: "peng".into(),
                curve: None,
                public_key: None,
                address: None,
                origin: None,
            });
            let screen = || test_ui::screen(920.0, 640.0);
            let draw = |app: &mut WalletApp, input| {
                test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
            };
            let search = Id::new("wallet-search");
            let compose = |app: &mut WalletApp, text: &str| {
                ctx.memory_mut(|memory| memory.request_focus(search));
                draw(app, screen());
                let mut input = screen();
                input.events.extend([
                    Event::Ime(egui::ImeEvent::Enabled),
                    Event::Ime(egui::ImeEvent::Preedit(text.into())),
                ]);
                draw(app, input);
                assert_eq!(app.search, text);
            };
            draw(&mut app, screen());
            compose(&mut app, "pe");
            assert_eq!(app.stage, Stage::Signers);
            ctx.memory_mut(|memory| memory.surrender_focus(search));
            app.open_settings();
            draw(&mut app, screen());
            let mut back = screen();
            if escape {
                test_ui::press(&mut back, egui::Key::Escape);
            } else {
                test_ui::click(&mut back, egui::pos2(239.0, 19.0));
            }
            draw(&mut app, back);
            draw(&mut app, screen());
            assert_eq!(app.stage, Stage::Wallets);
            assert_eq!(app.search, "");
            let state = egui::text_edit::TextEditState::load(&ctx, search).unwrap();
            assert!(state.cursor.char_range().is_none(), "stale search cursor");
            compose(&mut app, "z");
        }
    }

    #[test]
    fn settings_returns_to_wallets_from_either_section() {
        for source in [Stage::Wallets, Stage::Signers] {
            let mut app = test_app();
            app.stage = source;
            app.selected_signer = Some("bot".into());
            app.open_settings();
            assert_eq!(app.stage, Stage::Settings);
            app.navigate_back();
            assert_eq!(app.stage, Stage::Wallets);

            app.stage = source;
            app.request_navigation(PendingNavigation::OpenSettings);
            let ctx = test_ui::context();
            let mut input = test_ui::screen(920.0, 640.0);
            test_ui::press(&mut input, egui::Key::Escape);
            test_ui::panel(&ctx, input, |ui| app.wallet_browser(ui, &ctx, true));
            assert_eq!(app.stage, Stage::Wallets);
        }
    }

    #[test]
    fn signer_form_defaults_to_sign_only_and_resets_on_source_and_curve_changes() {
        use crate::model::record::Policy;
        let ctx = test_ui::context();
        let mut app = test_app();
        app.wallets = vec![WalletSummary::named("test".into())];
        app.start_new_signer();
        assert_eq!(app.signer_view.request().policy, Policy::SignOnly);
        let draw = |app: &mut WalletApp, input| {
            test_ui::padded_panel(&ctx, input, 16, |ui| app.show_new_signer(ui, true))
        };
        let screen = || test_ui::screen(640.0, 720.0);
        for target in ["From Wallet", "secp256k1 (EVM / BTC)", "Random Key"] {
            let output = draw(&mut app, screen());
            let mut input = screen();
            test_ui::click(
                &mut input,
                test_ui::text_rect(&output, "Allow private key export").center(),
            );
            let output = draw(&mut app, input);
            assert_eq!(
                app.signer_view.request().policy,
                if cfg!(feature = "signer-lab") {
                    Policy::Exportable
                } else {
                    Policy::SignOnly
                }
            );
            let mut input = screen();
            test_ui::click(&mut input, test_ui::text_rect(&output, target).center());
            draw(&mut app, input);
            assert_eq!(app.signer_view.request().policy, Policy::SignOnly);
        }
        app.signer_view.exportable = true;
        app.start_new_signer();
        assert_eq!(app.signer_view.request().policy, Policy::SignOnly);
    }

    #[test]
    fn empty_signer_list_offers_new_signer() {
        let ctx = test_ui::context();
        let mut app = test_app();
        let output = test_ui::panel(&ctx, test_ui::screen(560., 440.), |ui| {
            app.signer_detail(ui);
        });
        test_ui::text_rect(&output, "No Signers");
        test_ui::text_rect(&output, "New Signer");
    }

    #[test]
    fn backup_row_routes_export_and_keeps_sign_only_read_only() {
        use crate::model::{
            SignerOrigin,
            record::{Identity, Policy, Source, State},
        };
        let verified = |policy| {
            State::Verified(Identity {
                instance: [1; 16],
                policy,
                source: Source::Random,
            })
        };
        for (state, busy) in [
            (State::Cached, false),
            (verified(Policy::Exportable), false),
            (verified(Policy::Exportable), true),
            (verified(Policy::SignOnly), false),
        ] {
            let ctx = test_ui::context();
            let mut app = test_app();
            app.stage = Stage::Signers;
            app.signers.push(SignerSummary {
                name: "demo".into(),
                curve: Some(Curve::Ed25519),
                state,
                origin: Some(SignerOrigin::Random),
                public_key: Some(format!("0x{}", "11".repeat(32))),
                ..Default::default()
            });
            if busy {
                app.clipboard.copy("public fixture").unwrap();
            }
            let screen = || test_ui::screen(560., 560.);
            let draw = |app: &mut WalletApp, input| {
                test_ui::padded_panel(&ctx, input, 16, |ui| app.signer_detail(ui))
            };
            let first = draw(&mut app, screen());
            let count = |label: &str| {
                first
                    .shapes
                    .iter()
                    .filter(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==label))
                    .count()
            };
            let sign_only = state == verified(Policy::SignOnly);
            let export = crate::lab::ENABLED && !sign_only;
            assert_eq!(count("Signer · Ed25519 · Random on this Mac"), 1);
            assert_eq!(count("Permission"), 0);
            assert_eq!(count("Export Private Key"), 0);
            assert_eq!(count("Backup"), 1);
            assert_eq!(count("Export"), usize::from(export));
            assert_eq!(count("Signing only"), usize::from(sign_only));
            let backup = test_ui::text_rect(&first, "Backup");
            let status = if export || sign_only {
                let right =
                    test_ui::text_rect(&first, if export { "Export" } else { "Signing only" });
                assert!(
                    right.left() > test_ui::text_rect(&first, "Device-only random key").right()
                );
                assert!((right.center().y - backup.center().y).abs() < 2.);
                right
            } else {
                backup
            };
            let mut click = screen();
            test_ui::click(&mut click, status.center());
            draw(&mut app, click);
            assert_eq!(app.export.is_some(), export && !busy);
            assert_eq!(app.stage, Stage::Signers);
        }
    }

    #[test]
    fn signer_delete_requires_cached_public_key_before_confirmation() {
        let ctx = test_ui::context();
        let mut app = test_app();
        app.stage = Stage::Signers;
        app.signers = vec![SignerSummary {
            state: crate::model::record::State::Cached,
            name: "unverified-bot".into(),
            curve: None,
            public_key: None,
            address: None,
            origin: None,
        }];
        app.selected_signer = Some("unverified-bot".into());

        let first = test_ui::padded_panel(&ctx, test_ui::screen(560.0, 560.0), 16, |ui| {
            app.signer_detail(ui);
        });
        let delete_rect = test_ui::text_rect(&first, "Delete Signer…");
        let mut click = test_ui::screen(560.0, 560.0);
        test_ui::click(&mut click, delete_rect.center());
        test_ui::padded_panel(&ctx, click, 16, |ui| {
            app.signer_detail(ui);
        });

        assert_eq!(app.stage, Stage::Signers);
        assert!(app.signer_view.delete_target.is_none());
        assert!(app.message.contains("Verify"));

        // Even if DeleteSigner were reached directly without a public key, it refuses.
        app.signer_view.delete_target = app.signers.first().cloned();
        app.stage = Stage::DeleteSigner;
        test_ui::padded_panel(&ctx, test_ui::screen(560.0, 560.0), 16, |ui| {
            app.show_delete_signer(ui, true);
        });
        assert_eq!(app.stage, Stage::Signers);
        assert!(app.signer_view.delete_target.is_none());
    }

    #[test]
    fn opening_source_wallet_clears_mismatched_search_query() {
        use crate::model::SignerOrigin;

        let ctx = test_ui::context();
        let mut app = test_app();
        app.wallets = vec![WalletSummary::named("trading".into())];
        app.signers = vec![SignerSummary {
            state: crate::model::record::State::Cached,
            name: "bot".into(),
            curve: Some(Curve::Ed25519),
            public_key: Some(format!("0x{}", "11".repeat(32))),
            address: Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96".into()),
            origin: Some(SignerOrigin::Derived {
                wallet: "trading".into(),
                path: "m/44'/501'/0'/0'".into(),
            }),
        }];
        app.search = "bot".into();
        app.stage = Stage::Signers;
        app.selected_signer = Some("bot".into());

        let first = test_ui::padded_panel(&ctx, test_ui::screen(560.0, 560.0), 16, |ui| {
            app.signer_detail(ui);
        });
        let open_rect = test_ui::text_rect(&first, "Open");
        let mut click = test_ui::screen(560.0, 560.0);
        test_ui::click(&mut click, open_rect.center());
        test_ui::padded_panel(&ctx, click, 16, |ui| {
            app.signer_detail(ui);
        });

        assert_eq!(app.stage, Stage::Wallets);
        assert_eq!(app.search, "");
        assert_eq!(
            app.selected_entry().map(|entry| entry.name.as_str()),
            Some("trading")
        );

        // Selecting a matching wallet preserves an active search filter.
        app.search = "trad".into();
        app.select_wallet("trading".into());
        assert_eq!(app.search, "trad");
        assert_eq!(
            app.selected_entry().map(|entry| entry.name.as_str()),
            Some("trading")
        );
    }

    #[test]
    fn selecting_newly_created_signer_clears_mismatched_search_query() {
        use crate::model::SignerOrigin;

        let mut app = test_app();
        app.signers = vec![
            SignerSummary {
                state: crate::model::record::State::Cached,
                name: "alpha".into(),
                curve: Some(Curve::Ed25519),
                public_key: Some(format!("0x{}", "22".repeat(32))),
                address: Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96".into()),
                origin: Some(SignerOrigin::Random),
            },
            SignerSummary {
                state: crate::model::record::State::Cached,
                name: "bot".into(),
                curve: Some(Curve::Ed25519),
                public_key: Some(format!("0x{}", "11".repeat(32))),
                address: Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96".into()),
                origin: Some(SignerOrigin::Random),
            },
        ];
        app.search = "bot".into();
        app.stage = Stage::NewSigner;
        app.selected_signer = Some("bot".into());

        app.select_signer("alpha".into());

        assert!(app.pending_navigation.is_none());
        assert_eq!(app.stage, Stage::Signers);
        assert_eq!(app.search, "");
        assert_eq!(
            app.selected_signer_entry().map(|entry| entry.name.as_str()),
            Some("alpha")
        );
    }
}
