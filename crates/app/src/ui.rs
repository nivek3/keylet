mod accounts;
mod delete;
mod import_input;
mod passphrase;
mod phrase;
mod secret_input;
mod settings;
mod setup;
mod signers;
mod wallets;

use crate::catalog::{Catalog, PreferencesStore, SignerCatalog};
use crate::theme::{self, Appearance, PublicInput};
use crate::{
    macos::{self, Clipboard, ClipboardGate, SecureInput, Vault},
    model::{
        Curve, DeletePlan, ETH_DERIVATION_PATH, KeyRequest, PendingWallet, Result, SignerSummary,
        WalletError, WalletSetup, WalletSummary,
    },
};
use eframe::egui::{self, Event, ViewportCommand};
use import_input::ImportDraft;
use phrase::{BackupConfirmation, ImportPhrase, PhraseReveal};
#[cfg(test)]
use phrase::{MIN_RECOVERY_CARD_HEIGHT, phrase_card};
use setup::{curve_selector, discard_wallet_dialog};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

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
    fn page_column(self, ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
        let max_width = match self {
            Self::Wallets | Self::Signers | Self::ViewPhrase => 720.0,
            Self::Delete | Self::DeleteSigner | Self::Settings | Self::NewSigner => 540.0,
            Self::Reveal | Self::Backup => 560.0,
            _ => 460.0,
        };
        let width = ui.available_width().min(max_width);
        ui.vertical_centered(|ui| {
            ui.set_width(width);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), content);
        });
    }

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
            Self::Backup | Self::Confirm => Some(Self::Reveal),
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

#[derive(Clone, Copy)]
enum Sdk {
    Node,
    Python,
}

struct WalletApp {
    vault: Vault,
    stage: Stage,
    appearance: Appearance,
    appearance_unsaved: bool,
    applied_dark: Option<bool>,
    setup: WalletSetup,
    advanced_details: bool,
    name: PublicInput,
    path: PublicInput,
    curve: Curve,
    expected: PublicInput,
    import: ImportDraft,
    backup_confirmation: BackupConfirmation,
    backup_visible_until: Option<Instant>,
    pending: Option<PendingWallet>,
    revealed: PhraseReveal,
    public_key: String,
    identifier: String,
    message: String,
    authentication: settings::AuthenticationReuse,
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
    fn new(
        vault: Vault,
        session: Session,
        appearance: Appearance,
        clipboard: Clipboard,
        clipboard_gate: ClipboardGate,
    ) -> Self {
        Self {
            vault,
            stage: Stage::Welcome,
            appearance,
            appearance_unsaved: false,
            applied_dark: None,
            setup: WalletSetup::Import,
            advanced_details: false,
            name: PublicInput::default(),
            path: ETH_DERIVATION_PATH.into(),
            curve: Curve::Secp256k1,
            expected: PublicInput::default(),
            import: ImportDraft::default(),
            backup_confirmation: BackupConfirmation::default(),
            backup_visible_until: None,
            pending: None,
            revealed: PhraseReveal::default(),
            public_key: String::new(),
            identifier: String::new(),
            message: String::new(),
            authentication: settings::AuthenticationReuse::default(),
            clipboard,
            export: None,
            clipboard_gate,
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
            cli_result: Rc::default(),
        }
    }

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

    fn copy_public_text(&mut self, label: &'static str, value: &str, failure: &str) {
        if self.clipboard.copy(value).is_ok() {
            self.copied = Some(label);
            self.message.clear();
        } else {
            failure.clone_into(&mut self.message);
        }
    }

    fn request(&self) -> Result<KeyRequest> {
        let request = KeyRequest {
            name: self.name.complete()?.into(),
            path: self.path.complete()?.into(),
            curve: self.curve,
        };
        request.validate()?;
        Ok(request)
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
        self.import = ImportDraft::default();
        self.backup_confirmation.clear();
        self.backup_visible_until = None;
        self.pending = None;
        self.pending_navigation = None;
    }

    fn reveal_wallet(&mut self) -> Result<()> {
        self.wipe_draft();
        let name = self.name.complete()?;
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
            self.backup_visible_until = None;
        } else {
            let choice = self.import.passphrase.choice_only();
            self.wipe_draft();
            self.import.passphrase = choice;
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
                if !self.search.is_empty() && self.matching_wallet(&name).is_none() {
                    self.clear_search();
                }
                self.selected_wallet = Some(name);
            }
            PendingNavigation::SelectSigner(name) => {
                self.return_to_wallets();
                if !self.search.is_empty() && self.matching_signer(&name).is_none() {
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
        self.show_wallet_catalogs();
        self.authentication
            .refresh_signer(self.vault.signer_authentication_ttl());
    }

    fn show_wallet_catalogs(&mut self) {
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
    }

    fn sync_wallets(&mut self) {
        self.prepare_authentication();
        // Keychain rebuilds the derived caches and re-derives remembered paths.
        let vault = &self.vault;
        match Catalog::for_group(&vault.group)
            .and_then(|c| c.sync(&self.wallets, |hints| vault.summaries(hints)))
        {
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
        match SignerCatalog::for_group(&vault.group)
            .and_then(|c| c.sync(|disk| vault.signer_summaries(disk)))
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

    fn confirm_delete_all(&mut self) {
        self.confirm_delete(
            self.wallets
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
        );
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
            Stage::Fatal | Stage::Wallets | Stage::Signers | Stage::Settings | Stage::ViewPhrase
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
        // Keep the error in the title row so Save stays visible at the minimum window size.
        if self.stage == Stage::Settings && !self.message.is_empty() {
            self.stage.page_column(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(self.title());
                    ui.add(
                        egui::Label::new(egui::RichText::new(&self.message).color(p.danger_ink))
                            .wrap(),
                    );
                });
            });
            ui.add_space(4.0);
        } else if matches!(self.stage, Stage::Wallets | Stage::Signers) && !self.message.is_empty()
        {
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
        self.stage.page_column(ui, |ui| {
            // Wallet and signer pages draw their own header with an icon.
            if !matches!(
                self.stage,
                Stage::Wallets
                    | Stage::Signers
                    | Stage::ViewPhrase
                    | Stage::Delete
                    | Stage::DeleteSigner
            ) && (self.stage != Stage::Settings || self.message.is_empty())
            {
                let wallet = match self.stage {
                    Stage::Success(_) => self.name.complete().ok(),
                    Stage::Secrets if self.session == Session::Import => self.name.complete().ok(),
                    _ => None,
                };
                theme::page_header(ui, self.title(), wallet);
            }
            let has_pending = self.pending_navigation.is_some();
            self.content(ui, ctx, focused && !has_pending);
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
        self.discard_stale_signer_ime(raw);
        self.order_import_events(ctx, raw);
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
    let saved_appearance = PreferencesStore::for_group(&vault.group)
        .map_or(Appearance::System, |prefs| prefs.load_appearance());
    let mut app = WalletApp::new(vault, session, saved_appearance, Clipboard::new(), gate);
    let outcome = Rc::clone(&app.cli_result);
    if let Some((request, expected)) = import {
        app.name = request.name.into();
        app.path = request.path.into();
        app.curve = request.curve;
        app.expected = expected.into();
        app.stage = Stage::Secrets;
    }
    if let Some(name) = delete {
        app.name = name.as_str().into();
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
            app.sync_appearance(&cc.egui_ctx);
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
    mod import_identifiers;
    mod import_keyboard;
    mod import_phrase;
    mod import_recovery;
    mod setup_limits;
    mod signer_import;

    use super::phrase::phrase_actions;
    use super::settings::authentication_seconds;
    use super::setup::saved_message;
    use crate::model::StoredWallet;
    use crate::test_ui::{self, labels};
    use eframe::egui::{Id, TextEdit};
    use zeroize::Zeroize;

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
            let mut path = "custom".into();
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
                    assert_eq!(
                        path.complete().unwrap(),
                        crate::model::account_path(target, 0)
                    );
                } else {
                    assert_eq!(path.complete().unwrap(), "custom");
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
        let mut app = test_app();
        app.stage = Stage::Confirm;
        app.setup = WalletSetup::Create;
        app.backup_confirmation.shuffle();
        // The sidebar leaves at least 380 points for the page, including margins.
        for width in [380., 408., 468.] {
            let ctx = test_ui::context();
            let out = test_ui::padded_panel(
                &ctx,
                test_ui::screen(width, 400.),
                theme::PAGE_MARGIN,
                |ui| {
                    let bounds = ui.max_rect();
                    let page = ui.scope(|ui| app.page_body(ui, &ctx, true)).response.rect;
                    assert!(bounds.contains_rect(page), "{width} {page:?} {bounds:?}");
                },
            );
            let save = test_ui::text_rect(&out, "Save");
            for index in 1..=12 {
                assert!(test_ui::text_rect(&out, &format!("{index:02}")).bottom() < save.top());
            }
            for action in ["Skip & save", "Cancel"] {
                assert!(
                    save.y_range()
                        .contains(test_ui::text_rect(&out, action).center().y)
                );
            }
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
            (Stage::Confirm, Stage::Reveal),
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
            assert_eq!(authentication_seconds(&input.into()).unwrap(), seconds);
        }
        let largest = u64::MAX / 60;
        assert_eq!(
            authentication_seconds(&largest.to_string().into()).unwrap(),
            largest * 60
        );
        for input in [
            String::new(),
            "-1".into(),
            "1.5".into(),
            "abc".into(),
            (largest + 1).to_string(),
        ] {
            assert!(authentication_seconds(&input.into()).is_err());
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
            let contains = |text: &str| labels(&output).any(|label| label.contains(text));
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
    fn recovery_card_fits_and_keeps_its_height_when_hidden() {
        for width in [260., 356., 360., 400., 452., 560., 760.] {
            for count in [12, 24] {
                let ctx = test_ui::context();
                let phrase = "abstract ".repeat(count);
                let mut height = MIN_RECOVERY_CARD_HEIGHT;
                for shown in [true, false, true] {
                    test_ui::padded_panel(&ctx, test_ui::screen(width, 900.), 0, |ui| {
                        let bounds = ui.max_rect();
                        let card = phrase_card(ui, shown.then_some(phrase.as_str()), height).rect;
                        assert!(bounds.contains_rect(card), "{width} {count} {card:?}");
                        if height > 0. {
                            assert!(
                                (card.height() - height).abs() < 0.5,
                                "{width} {count} {shown}"
                            );
                        }
                        height = card.height();
                    });
                }
                if width >= 560. && count == 12 {
                    // Three 32-point rows, two 6-point gaps and 14 points of padding per side.
                    assert!(height <= 136.5, "{width} {height}");
                }
            }
        }
    }

    fn assert_preview_phrase_notice(output: &egui::FullOutput, height: f32) {
        for label in labels(output) {
            assert!(!matches!(label, "Copy" | "Copied" | "Clear clipboard"));
            assert!(!label.starts_with("Clipboard clears"));
        }
        assert!(
            test_ui::text_rect(output, super::phrase::PREVIEW_BACKUP_NOTICE).bottom() <= height
        );
    }

    fn backup_app(phrase: &str) -> WalletApp {
        let mut app = test_app();
        app.stage = Stage::Reveal;
        app.setup = WalletSetup::Create;
        app.pending = Some(PendingWallet::new(
            StoredWallet {
                version: 1,
                mnemonic: phrase.into(),
                passphrase: String::new(),
            },
            app.setup,
        ));
        app
    }

    #[test]
    fn masked_backup_keeps_controls_in_place_and_requires_focus_to_skip() {
        for width in [332., 392., 420., 560.] {
            let mut app = backup_app(import_phrase::WORDS);
            let ctx = test_ui::context();
            let draw = |app: &mut WalletApp, click, focused| {
                let mut input = test_ui::screen(width + 32., 500.);
                if let Some(pos) = click {
                    test_ui::click(&mut input, pos);
                }
                test_ui::padded_panel(&ctx, input, 16, |ui| app.content(ui, &ctx, focused))
            };
            let masked = draw(&mut app, None, true);
            let skip = test_ui::text_rect(&masked, "Skip");
            let cancel = test_ui::text_rect(&masked, "Cancel");
            let show = test_ui::text_rect(&masked, "Show");
            assert!(skip.right() < cancel.left() && cancel.right() < show.left());
            assert!(show.right() <= width + 16., "{width}");
            assert!((skip.center().y - cancel.center().y).abs() < 1.);
            assert!((show.center().y - cancel.center().y).abs() < 1.);
            assert!(!labels(&masked).any(|label| matches!(label, "test" | "junk")));
            draw(&mut app, Some(skip.center()), false);
            assert_eq!(app.stage, Stage::Reveal);
            assert!(app.pending.as_ref().unwrap().for_save().is_err());

            draw(&mut app, Some(show.center()), true);
            assert_eq!(app.stage, Stage::Backup);
            let visible = draw(&mut app, None, true);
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
                assert_preview_phrase_notice(&visible, 500.);
            } else {
                assert!(test_ui::text_rect(&visible, "Copy").top() > show.bottom());
            }
            draw(&mut app, Some(show.center()), true);
            assert_eq!(app.stage, Stage::Reveal);
            assert!(!app.clipboard.has_copy());
            draw(&mut app, None, true);
            draw(&mut app, Some(show.center()), true);
            draw(&mut app, None, true);
            draw(&mut app, Some(next.center()), true);
            assert_eq!(app.stage, Stage::Confirm);
        }
    }

    #[test]
    fn backup_requires_show_again_after_expiry_or_focus_loss() {
        let ctx = test_ui::context();
        let mut app = backup_app(import_phrase::WORDS);
        let screen = || test_ui::screen(590., 540.);
        let draw = |app: &mut WalletApp, mut input: egui::RawInput| {
            eframe::App::raw_input_hook(app, &ctx, &mut input);
            test_ui::padded_panel(&ctx, input, 16, |ui| {
                app.content(ui, &ctx, ctx.input(|i| i.focused));
            })
        };
        let visible = |out: &egui::FullOutput| labels(out).any(|label| label == "junk");
        for event in ["timeout", "blur", "fast switch"] {
            let masked = draw(&mut app, screen());
            assert!(!visible(&masked));
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&masked, "Show").center());
            let start = Instant::now();
            draw(&mut app, click);
            assert!(visible(&draw(&mut app, screen())));
            let deadline = app.backup_visible_until.unwrap();
            assert!(
                (start + Duration::from_secs(60)..=Instant::now() + Duration::from_secs(60))
                    .contains(&deadline)
            );
            let mut input = screen();
            match event {
                "timeout" => app.backup_visible_until = Some(Instant::now()),
                "blur" => input.focused = false,
                _ => input
                    .events
                    .extend([Event::WindowFocused(false), Event::WindowFocused(true)]),
            }
            assert!(!visible(&draw(&mut app, input)), "{event}");
            assert!(!visible(&draw(&mut app, screen())), "{event}");
            assert_eq!(app.stage, Stage::Reveal);
            assert!(app.pending.as_ref().unwrap().for_save().is_err());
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
                app.name = "W".repeat(64).into();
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
                assert!(test_ui::text_rect(&out, "Hide").center().distance(toggle) < 0.5);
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
                    assert!(test_ui::text_rect(&out, "Hide").center().distance(toggle) < 0.5);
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
                let shown = test_ui::text_rect(&draw(&mut app, screen()), "Show");
                assert!(shown.center().distance(toggle) < 0.5);
                app.clipboard.clear();
            }
        }
    }

    fn app_with_signers() -> WalletApp {
        let mut app = test_app();
        app.signers = ["alpha", "bot"]
            .map(|name| SignerSummary {
                name: name.into(),
                ..Default::default()
            })
            .into();
        app
    }

    #[test]
    fn search_shows_matching_category_without_leaving_forms() {
        let ctx = test_ui::context();
        let mut app = app_with_signers();
        app.wallets.push(WalletSummary::named("trading".into()));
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
    fn settings_auth_labels_fit_beside_the_presets() {
        let ctx = test_ui::context();
        let mut app = test_app();
        let out = test_ui::padded_panel(&ctx, test_ui::screen(400., 600.), 16, |ui| {
            app.show_settings(ui, &ctx);
        });
        for (caption, preset) in [("Node.js", "15m"), ("Signer", "1m")] {
            let label = test_ui::text_rect(&out, caption);
            let chip = test_ui::text_rect(&out, preset);
            assert!(label.right() < chip.left() && chip.y_range().contains(label.center().y));
        }
    }

    pub(super) fn test_app() -> WalletApp {
        let clipboard = Clipboard::isolated();
        let clipboard_gate = ClipboardGate::noop(&clipboard);
        let vault = Vault {
            group: "test.keylet.ui".into(),
        };
        WalletApp {
            stage: Stage::Wallets,
            applied_dark: Some(false),
            ..WalletApp::new(
                vault,
                Session::Browse,
                Appearance::Light,
                clipboard,
                clipboard_gate,
            )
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
            assert!(!labels(&initial).any(|label| label == "Add Signer…"));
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
                name: "peng".into(),
                ..Default::default()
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
        assert_eq!(app.signer_view.request().unwrap().policy, Policy::SignOnly);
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
                app.signer_view.request().unwrap().policy,
                if cfg!(feature = "signer-lab") {
                    Policy::Exportable
                } else {
                    Policy::SignOnly
                }
            );
            let mut input = screen();
            test_ui::click(&mut input, test_ui::text_rect(&output, target).center());
            draw(&mut app, input);
            assert_eq!(app.signer_view.request().unwrap().policy, Policy::SignOnly);
        }
        app.signer_view.exportable = true;
        app.start_new_signer();
        assert_eq!(app.signer_view.request().unwrap().policy, Policy::SignOnly);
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
            let count = |label: &str| labels(&first).filter(|&text| text == label).count();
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

    fn click_signer_action(app: &mut WalletApp, ctx: &egui::Context, label: &str) {
        let mut draw = |input| test_ui::padded_panel(ctx, input, 16, |ui| app.signer_detail(ui));
        let mut click = test_ui::screen(560., 560.);
        let out = draw(click.clone());
        test_ui::click(&mut click, test_ui::text_rect(&out, label).center());
        draw(click);
    }

    #[test]
    fn signer_delete_requires_cached_public_key_before_confirmation() {
        let mut app = test_app();
        app.stage = Stage::Signers;
        app.signers = vec![SignerSummary {
            name: "unverified-bot".into(),
            ..Default::default()
        }];
        app.selected_signer = Some("unverified-bot".into());

        let ctx = test_ui::context();
        click_signer_action(&mut app, &ctx, "Delete Signer…");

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

        click_signer_action(&mut app, &test_ui::context(), "Open");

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
        let mut app = app_with_signers();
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
