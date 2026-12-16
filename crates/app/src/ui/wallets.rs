use super::{
    PendingNavigation, Stage, WalletApp,
    accounts::WalletSnippetLang,
    signers::{SignerSnippetLang, signer_subtitle},
};
use crate::{
    model::{Curve, ETH_DERIVATION_PATH, KeyRequest, SOL_DERIVATION_PATH, WalletSummary},
    theme::{self, RowValue},
};
use eframe::egui::{self, Align, Frame, Id, Layout, Margin, RichText, ViewportCommand};
use std::time::Instant;

const FOCUS_SEARCH: &str = "focus-wallet-search";

const SEARCH_ID: &str = "wallet-search";

fn clear_query(search: &mut String) {
    search.clear();
    // AppKit keeps preedit text independently of the egui field.
    crate::macos::discard_marked_text();
}

fn reset_search_editor(ctx: &egui::Context) {
    egui::text_edit::TextEditState::default().store(ctx, Id::new(SEARCH_ID));
}

fn wallet_search(ui: &mut egui::Ui, search: &mut String) -> egui::Response {
    let p = theme::palette(ui);
    let search_id = Id::new(SEARCH_ID);
    let background = ui.interact(
        egui::Rect::from_min_size(
            ui.available_rect_before_wrap().min,
            egui::vec2(ui.available_width(), 30.0),
        ),
        Id::new("wallet-search-background"),
        egui::Sense::CLICK,
    );
    let field = theme::input_frame_ui(ui)
        .fill(p.soft)
        .stroke(egui::Stroke::NONE)
        .corner_radius(7)
        .inner_margin(Margin {
            left: 9,
            ..Margin::symmetric(8, 6)
        })
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 16.0;
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.horizontal(|ui| {
                theme::search_icon(ui);
                let mut cleared = false;
                let mut edit = if search.is_empty() {
                    ui.add(
                        egui::TextEdit::singleline(search)
                            .id(search_id)
                            .hint_text("Search")
                            .char_limit(128)
                            .frame(false)
                            .margin(Margin::ZERO)
                            .desired_width(f32::INFINITY),
                    )
                } else {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::clear_search_button(ui).clicked() {
                            cleared = true;
                        }
                        ui.add(
                            egui::TextEdit::singleline(search)
                                .id(search_id)
                                .hint_text("Search")
                                .char_limit(128)
                                .frame(false)
                                .margin(Margin::ZERO)
                                .desired_width(f32::INFINITY),
                        )
                    })
                    .inner
                };
                // egui surrenders widget focus on Escape during begin_pass, so lost_focus()
                // paired with Key::Escape catches Esc pressed while the search box was focused.
                if cleared
                    || (!search.is_empty()
                        && (edit.has_focus() || edit.lost_focus())
                        && ui
                            .ctx()
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
                {
                    clear_query(search);
                    reset_search_editor(ui.ctx());
                    edit.mark_changed();
                }
                edit
            })
            .inner
        });
    let focus_search = ui
        .data_mut(|data| data.remove_temp::<bool>(Id::new(FOCUS_SEARCH)))
        .unwrap_or(false);
    if background.clicked() || focus_search {
        field.inner.request_focus();
    }
    theme::focus_ring(ui, field.response.rect, field.inner.has_focus());
    field.inner
}

/// Lets the transparent title bar area drag the window, since content fills it.
fn window_drag_area(ui: &mut egui::Ui, rect: egui::Rect, id: &str) {
    let response = ui.interact(rect, Id::new(id), egui::Sense::click_and_drag());
    if response.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

fn toolbar_row(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let rect = egui::Rect::from_min_size(
        ui.available_rect_before_wrap().min,
        egui::vec2(ui.available_width(), theme::TOOLBAR_HEIGHT),
    );
    window_drag_area(ui, rect, id);
    ui.allocate_ui_with_layout(rect.size(), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(rect.size());
        ui.spacing_mut().item_spacing.x = 4.0;
        add(ui);
    });
}

impl WalletApp {
    fn visible_wallets(&self) -> impl Iterator<Item = &WalletSummary> {
        self.wallets
            .iter()
            .filter(|entry| entry.matches(&self.search))
    }

    pub(super) fn selected_entry(&self) -> Option<&WalletSummary> {
        self.visible_wallets()
            .find(|entry| Some(&entry.name) == self.selected_wallet.as_ref())
            .or_else(|| self.visible_wallets().next())
    }

    fn wallet_rows(&mut self, ui: &mut egui::Ui) {
        let selected = match (&self.selected_wallet, self.stage) {
            (_, Stage::Signers | Stage::NewSigner | Stage::DeleteSigner) => None,
            (Some(name), stage) if stage != Stage::Wallets => Some(name),
            _ => self.selected_entry().map(|entry| &entry.name),
        };
        let mut clicked = None;
        for entry in self.visible_wallets() {
            ui.push_id(("wallet", &entry.name), |ui| {
                let subtitle = entry
                    .ethereum_address
                    .as_deref()
                    .map_or_else(|| "Not synced".to_owned(), theme::abbreviate_address);
                if theme::wallet_row(ui, &entry.name, &subtitle, selected == Some(&entry.name))
                    .clicked()
                {
                    clicked = Some(entry.name.clone());
                }
            });
            ui.add_space(2.0);
        }
        if let Some(name) = clicked {
            self.select_wallet(name);
        }
    }

    fn signer_rows(&mut self, ui: &mut egui::Ui) {
        let selected = match (&self.selected_signer, self.stage) {
            (_, Stage::Signers) => self.selected_signer_entry().map(|s| s.name.as_str()),
            (Some(name), Stage::DeleteSigner) => Some(name.as_str()),
            _ => None,
        };
        let mut clicked = None;
        for entry in self.visible_signers() {
            ui.push_id(("signer", &entry.name), |ui| {
                let subtitle = signer_subtitle(entry);
                if theme::signer_row(
                    ui,
                    &entry.name,
                    &subtitle,
                    selected == Some(entry.name.as_str()),
                )
                .clicked()
                {
                    clicked = Some(entry.name.clone());
                }
            });
            ui.add_space(2.0);
        }
        if let Some(name) = clicked {
            self.select_signer(name);
        }
    }

    pub(super) fn add_wallet(&mut self) {
        self.wipe_draft();
        self.message.clear();
        self.stage = Stage::Welcome;
    }

    pub(super) fn empty_state(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.add_space((ui.available_height() * 0.22).clamp(24.0, 120.0));
        ui.vertical_centered(|ui| {
            let empty = self.search.trim().is_empty();
            ui.label(
                RichText::new(if empty { "No Wallets" } else { "No Results" })
                    .font(theme::medium_font(20.0)),
            );
            ui.add_space(2.0);
            let detail = if empty {
                "Create a new wallet, import an existing seed phrase, or add a local signer."
                    .to_owned()
            } else {
                format!(
                    "No wallets or local signers match \u{201c}{}\u{201d}.",
                    self.search.trim()
                )
            };
            ui.add(egui::Label::new(RichText::new(detail).color(p.muted)).wrap());
            if empty {
                ui.add_space(14.0);
                if theme::primary(ui, "Add Wallet").clicked() {
                    self.add_wallet();
                }
            }
        });
    }

    pub(super) fn wallet_detail(&mut self, ui: &mut egui::Ui) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.account_view = super::accounts::AccountView::default();
            self.empty_state(ui);
            return;
        };
        if self.name != entry.name {
            self.revealed.clear();
        }
        self.account_view.select_wallet(&entry.name);
        self.account_view.set_cached(&entry);
        theme::detail_header(ui, &entry.name, "Ethereum and Solana");
        ui.add_space(14.0);
        let copied = self.copied.filter(|_| self.clipboard.has_copy());
        let mut copy = None;
        let mut show_phrase = false;
        theme::group(ui, |ui| {
            for (label, curve, path, address) in [
                (
                    "Ethereum (0)",
                    Curve::Secp256k1,
                    ETH_DERIVATION_PATH,
                    entry.ethereum_address.as_deref(),
                ),
                (
                    "Solana (0)",
                    Curve::Ed25519,
                    SOL_DERIVATION_PATH,
                    entry.solana_address.as_deref(),
                ),
            ] {
                let row = match address {
                    Some(address) => theme::address_row(
                        ui,
                        label,
                        address,
                        copied == Some(label)
                            && self.account_view.copied_address() == Some(address),
                    ),
                    None => theme::field_row(ui, label, RowValue::Muted("Not synced"), None),
                };
                if address.is_some() && row.clicked() {
                    copy = Some((label, curve, path));
                }
                theme::group_separator(ui);
            }
            if theme::field_row(
                ui,
                "Seed Phrase",
                RowValue::Text("••••••••••••"),
                Some("Show"),
            )
            .clicked()
            {
                show_phrase = true;
            }
        });
        theme::footnote(
            ui,
            &format!("Cached from {ETH_DERIVATION_PATH} and {SOL_DERIVATION_PATH}."),
        );
        if let Some((label, curve, path)) = copy {
            let request = KeyRequest {
                name: entry.name.clone(),
                curve,
                path: path.into(),
            };
            self.message = self.copy_wallet_address(&request, label);
        }
        if show_phrase {
            self.wipe_draft();
            self.name.clone_from(&entry.name);
            self.selected_wallet = Some(entry.name.clone());
            self.message.clear();
            self.stage = Stage::ViewPhrase;
            return;
        }
        self.derived_account(ui);
        ui.add_space(16.0);
        let delete = theme::group(ui, |ui| theme::destructive_row(ui, "Delete Wallet…")).inner;
        if delete.clicked() {
            self.confirm_delete(vec![entry.name.clone()]);
        }
        ui.add_space(12.0);
    }

    pub(super) fn open_settings(&mut self) {
        if self.stage == Stage::Settings {
            return;
        }
        self.wipe_draft();
        self.message.clear();
        let mut minutes = |ttl: crate::model::Result<u64>, cache: &mut Option<u64>| {
            if let Ok(seconds) = ttl {
                *cache = Some(seconds);
                (seconds / 60).to_string()
            } else {
                self.message = "Unable to read settings. Enter a duration to save.".into();
                String::new()
            }
        };
        let mut cached_node = self.cached_node_ttl;
        let mut cached_signer = self.cached_signer_ttl;
        let node = minutes(self.vault.authentication_ttl(), &mut cached_node);
        let signer = minutes(self.vault.signer_authentication_ttl(), &mut cached_signer);
        self.cached_node_ttl = cached_node;
        self.cached_signer_ttl = cached_signer;
        self.authentication_minutes = node;
        self.signer_authentication_minutes = signer;
        self.stage = Stage::Settings;
    }

    fn copy_snippet(&mut self, label: &'static str, code: &str) {
        if self.clipboard.copy(code).is_ok() {
            self.copied = Some(label);
            self.message.clear();
        } else {
            self.message = "Unable to copy the snippet.".into();
        }
    }

    fn wallet_controls(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let more = theme::more_button(ui);
        theme::focus_ring(ui, more.rect, more.has_focus());
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(185.0);
            if ui.button("Settings…").clicked() {
                self.request_navigation(PendingNavigation::OpenSettings);
                ui.close();
            }
            ui.separator();
            if ui.button("Refresh").clicked() {
                self.show_wallets();
                ui.close();
            }
            if ui.button("Sync from Keychain").clicked() {
                self.sync_wallets();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    !self.wallets.is_empty(),
                    egui::Button::new(RichText::new("Delete All Wallets…").color(p.danger_ink)),
                )
                .clicked()
            {
                self.confirm_delete(
                    self.wallets
                        .iter()
                        .map(|entry| entry.name.clone())
                        .collect(),
                );
                ui.close();
            }
        });
        let add = theme::add_button(ui);
        theme::focus_ring(ui, add.rect, add.has_focus());
        egui::Popup::menu(&add).show(|ui| {
            ui.set_min_width(185.0);
            if ui.button("Create or Import Wallet…").clicked() {
                self.request_navigation(PendingNavigation::AddWallet);
                ui.close();
            }
            if ui.button("New Local Signer…").clicked() {
                self.request_navigation(PendingNavigation::NewSigner);
                ui.close();
            }
        });

        // Quiet `</>` toolbar menu for developer SDK snippets (keeps detail canvas uncluttered).
        let can_snippet = (self.stage == Stage::Wallets && self.selected_entry().is_some())
            || (self.stage == Stage::Signers
                && self
                    .selected_signer_entry()
                    .is_some_and(|entry| entry.state != crate::model::record::State::Unavailable));
        if can_snippet {
            let code = theme::code_button(ui);
            theme::focus_ring(ui, code.rect, code.has_focus());
            egui::Popup::menu(&code).show(|ui| {
                ui.set_min_width(190.0);
                if self.stage == Stage::Wallets {
                    let node_snippet = self.account_view.snippet(WalletSnippetLang::Node);
                    let py_snippet = self.account_view.snippet(WalletSnippetLang::Python);
                    if ui
                        .add_enabled(
                            node_snippet.is_some(),
                            egui::Button::new("Copy Node.js Snippet"),
                        )
                        .clicked()
                        && let Some(snippet) = node_snippet
                    {
                        self.copy_snippet("Node.js snippet", &snippet);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            py_snippet.is_some(),
                            egui::Button::new("Copy Python Snippet"),
                        )
                        .clicked()
                        && let Some(snippet) = py_snippet
                    {
                        self.copy_snippet("Python snippet", &snippet);
                        ui.close();
                    }
                } else if let Some(signer) = self.selected_signer_entry().cloned() {
                    let ttl = self.cached_signer_ttl.unwrap_or(0);
                    if ui.button("Copy Node.js Snippet").clicked() {
                        let snippet = super::signers::SignerView::snippet(
                            &signer,
                            SignerSnippetLang::Node,
                            ttl,
                        );
                        self.copy_snippet("Node.js snippet", &snippet);
                        ui.close();
                    }
                    if ui.button("Copy Python Snippet").clicked() {
                        let snippet = super::signers::SignerView::snippet(
                            &signer,
                            SignerSnippetLang::Python,
                            ttl,
                        );
                        self.copy_snippet("Python snippet", &snippet);
                        ui.close();
                    }
                    if ui.button("Copy CLI Session Command").clicked() {
                        let snippet = super::signers::SignerView::snippet(
                            &signer,
                            SignerSnippetLang::Cli,
                            ttl,
                        );
                        self.copy_snippet("CLI command", &snippet);
                        ui.close();
                    }
                }
            });
        }
    }

    fn sidebar_toggle(&mut self, ui: &mut egui::Ui) {
        let label = if self.sidebar_visible {
            "Hide sidebar"
        } else {
            "Show sidebar"
        };
        if theme::navigation_button(ui, label, Some(self.sidebar_visible)).clicked() {
            self.sidebar_visible = !self.sidebar_visible;
        }
    }

    fn content_toolbar(&mut self, ui: &mut egui::Ui) {
        toolbar_row(ui, "content-toolbar", |ui| {
            if self.sidebar_visible {
                ui.add_space(10.0);
            } else {
                ui.add_space(theme::TRAFFIC_LIGHTS);
                self.sidebar_toggle(ui);
                if theme::search_button(ui).clicked() {
                    self.sidebar_visible = true;
                    ui.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
                }
            }
            if self.stage.previous().is_some()
                && theme::navigation_button(ui, "Back", None).clicked()
            {
                self.navigate_back();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(10.0);
                if matches!(self.stage, Stage::Wallets | Stage::Signers) {
                    self.wallet_controls(ui);
                }
            });
        });
    }

    pub(super) fn clear_search(&mut self) {
        if !self.search.is_empty() {
            clear_query(&mut self.search);
            // Navigation can clear the query after the sidebar has rendered.
            self.reset_search_editor = true;
        }
    }

    fn sync_search_selection(&mut self) {
        if self.search.trim().is_empty() || !matches!(self.stage, Stage::Wallets | Stage::Signers) {
            return;
        }
        let wallet = self.selected_entry();
        let signer = self.selected_signer_entry();
        // Keep the current category for mixed or empty results. Remember the
        // displayed entry so clearing the filter doesn't select a different one.
        if let Some(entry) = signer
            && (self.stage == Stage::Signers || wallet.is_none())
        {
            if self.selected_signer.as_ref() != Some(&entry.name) {
                self.selected_signer = Some(entry.name.clone());
            }
            self.stage = Stage::Signers;
        } else if let Some(entry) = wallet {
            if self.selected_wallet.as_ref() != Some(&entry.name) {
                self.selected_wallet = Some(entry.name.clone());
            }
            self.stage = Stage::Wallets;
        }
    }

    fn wallet_sidebar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        toolbar_row(ui, "sidebar-toolbar", |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.sidebar_toggle(ui);
            });
        });
        ui.add_space(6.0);
        if std::mem::take(&mut self.reset_search_editor) {
            reset_search_editor(ui.ctx());
        }
        if wallet_search(ui, &mut self.search).changed() {
            self.revealed.clear();
            self.clipboard.clear();
        }
        self.sync_search_selection();
        ui.add_space(12.0);
        egui::ScrollArea::vertical()
            .id_salt("wallet-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Wallets")
                            .font(theme::medium_font(11.5))
                            .color(p.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(self.visible_wallets().count().to_string())
                                .size(11.0)
                                .color(p.muted),
                        );
                    });
                });
                ui.add_space(4.0);
                self.wallet_rows(ui);

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Local Signers")
                            .font(theme::medium_font(11.5))
                            .color(p.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(self.visible_signers().count().to_string())
                                .size(11.0)
                                .color(p.muted),
                        );
                    });
                });
                ui.add_space(4.0);
                if self.signers.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let add = ui.add(
                            egui::Button::new(
                                RichText::new("Add Local Signer…")
                                    .size(12.0)
                                    .color(p.accent_text),
                            )
                            .frame(false),
                        );
                        if add
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.request_navigation(PendingNavigation::NewSigner);
                        }
                    });
                } else {
                    self.signer_rows(ui);
                }
            });
    }

    fn step_selection(&mut self, forward: bool) {
        enum Item {
            Wallet(String),
            Signer(String),
        }
        let items: Vec<Item> = self
            .visible_wallets()
            .map(|w| Item::Wallet(w.name.clone()))
            .chain(self.visible_signers().map(|s| Item::Signer(s.name.clone())))
            .collect();
        if items.is_empty() {
            return;
        }
        let current = match self.stage {
            Stage::Wallets => {
                let target = self.selected_entry().map(|e| e.name.as_str());
                items.iter().position(
                    |item| matches!(item, Item::Wallet(name) if Some(name.as_str()) == target),
                )
            }
            Stage::Signers => {
                let target = self.selected_signer_entry().map(|e| e.name.as_str());
                items.iter().position(
                    |item| matches!(item, Item::Signer(name) if Some(name.as_str()) == target),
                )
            }
            _ => None,
        };
        let next = match current {
            Some(idx) if forward => (idx + 1) % items.len(),
            Some(idx) => (idx + items.len() - 1) % items.len(),
            None => 0,
        };
        match &items[next] {
            Item::Wallet(name) => self.select_wallet(name.clone()),
            Item::Signer(name) => self.select_signer(name.clone()),
        }
    }

    pub(super) fn wallet_browser(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::F,
            ))
        }) {
            self.sidebar_visible = true;
            ctx.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
        }
        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::Comma,
            ))
        }) && self.stage != Stage::Fatal
        {
            self.request_navigation(PendingNavigation::OpenSettings);
        }
        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::N,
            ))
        }) && self.stage != Stage::Fatal
        {
            self.request_navigation(PendingNavigation::AddWallet);
        }

        let p = theme::palette(ui);
        if self.sidebar_visible {
            egui::SidePanel::left("wallet-sidebar")
                .show_separator_line(true)
                .default_width(214.0)
                .width_range(186.0..=(ui.available_width() - 380.0).clamp(186.0, 300.0))
                .resizable(true)
                .frame(Frame::new().fill(p.sidebar).inner_margin(Margin {
                    left: 10,
                    right: 10,
                    top: 0,
                    bottom: 10,
                }))
                .show_inside(ui, |ui| {
                    if self.stage == Stage::Fatal {
                        ui.disable();
                    }
                    self.wallet_sidebar(ui);
                });
        } else {
            self.sync_search_selection();
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.canvas))
            .show_inside(ui, |ui| {
                self.content_toolbar(ui);
                // The phrase page has its own inline countdown and clear action.
                let toast_remaining = self
                    .clipboard
                    .remaining(Instant::now())
                    .filter(|_| self.stage != Stage::ViewPhrase);
                let status_toast = self
                    .status_toast
                    .as_ref()
                    .filter(|_| self.stage != Stage::ViewPhrase)
                    .map(|(msg, _)| msg.clone());
                let has_toast = toast_remaining.is_some() || status_toast.is_some();
                let toast_reserve = if has_toast { 40.0 } else { 0.0 };
                let body_height = (ui.available_height() - toast_reserve).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), body_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        Frame::new()
                            .inner_margin(theme::PAGE_MARGIN)
                            .show(ui, |ui| self.page_content(ui, ctx, focused));
                    },
                );
                if let Some(remaining) = toast_remaining {
                    let label = self.copied.unwrap_or("Copied");
                    let text = format!("Copied {label} · Clears in {}s", remaining.as_secs());
                    if theme::floating_toast(ui, &text, Some("Clear")) {
                        self.clipboard.clear();
                        self.copied = None;
                    }
                } else if let Some(msg) = status_toast {
                    let _ = theme::floating_toast(ui, &msg, None);
                }
            });
        // Handle Esc-to-back and Up/Down list stepping after widgets (e.g. search) have consumed Escape.
        if !ctx.wants_keyboard_input() && self.pending_navigation.is_none() {
            if matches!(
                self.stage,
                Stage::Settings
                    | Stage::ViewPhrase
                    | Stage::Welcome
                    | Stage::NewSigner
                    | Stage::Delete
                    | Stage::DeleteSigner
            ) && ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                self.navigate_back();
            } else if matches!(self.stage, Stage::Wallets | Stage::Signers) {
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.step_selection(true);
                } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.step_selection(false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;

    #[test]
    fn search_keeps_its_position_and_the_whole_field_clickable() {
        for width in [144.0, 320.0] {
            let ctx = test_ui::context();
            let mut search = String::new();
            let mut field_rect = egui::Rect::NOTHING;
            let output = test_ui::panel(&ctx, test_ui::screen(width, 160.0), |ui| {
                field_rect = ui.scope(|ui| wallet_search(ui, &mut search)).response.rect;
            });
            let pos = egui::pos2(field_rect.left() + 4.0, field_rect.center().y);
            let mut raw = egui::RawInput::default();
            test_ui::click(&mut raw, pos);
            test_ui::panel(&ctx, raw, |ui| {
                assert!(wallet_search(ui, &mut search).has_focus());
            });
            let focused = test_ui::panel(&ctx, egui::RawInput::default(), |ui| {
                assert!(wallet_search(ui, &mut search).has_focus());
            });
            let icon_x = |output: &egui::FullOutput| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Circle(circle)
                            if (circle.radius - 4.5).abs() < f32::EPSILON =>
                        {
                            Some(circle.center.x)
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            assert!((icon_x(&output) - icon_x(&focused)).abs() < 0.5);
            let typed = test_ui::panel(
                &ctx,
                egui::RawInput {
                    events: vec![egui::Event::Text("wallet".into())],
                    ..Default::default()
                },
                |ui| {
                    wallet_search(ui, &mut search);
                },
            );
            assert!((icon_x(&output) - icon_x(&typed)).abs() < 0.5);
            assert_eq!(search, "wallet");
        }
    }

    #[test]
    fn sidebar_rows_stack_below_search_within_the_sidebar() {
        for width in [180.0, 300.0] {
            let ctx = test_ui::context();
            let mut search = String::new();
            test_ui::padded_panel(
                &ctx,
                test_ui::screen(width, 400.0),
                Margin::symmetric(10, 12),
                |ui| {
                    let bounds = ui.max_rect();
                    let field = ui.scope(|ui| wallet_search(ui, &mut search)).response.rect;
                    assert!(bounds.contains_rect(field));
                    assert!(field.height() <= 32.0, "{field:?}");
                    let mut previous = field.bottom();
                    for name in ["First wallet", "Second wallet", "Third wallet"] {
                        let row = theme::wallet_row(ui, name, "0xf39F…2266", false).rect;
                        ui.add_space(2.0);
                        assert!(bounds.contains_rect(row));
                        assert!(row.top() >= previous);
                        previous = row.bottom();
                    }
                },
            );
        }
    }

    #[test]
    fn expanding_search_focuses_only_a_rendered_accessibility_node() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut search = String::new();
        for expanded in [false, true] {
            let output = test_ui::panel(
                &ctx,
                egui::RawInput {
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    if expanded {
                        assert!(wallet_search(ui, &mut search).has_focus());
                    } else {
                        theme::search_button(ui);
                        ui.data_mut(|data| {
                            data.insert_temp(Id::new(FOCUS_SEARCH), true);
                        });
                    }
                },
            );
            let tree = output.platform_output.accesskit_update.unwrap();
            assert!(tree.nodes.iter().any(|(id, _)| *id == tree.focus));
            if expanded {
                assert_eq!(
                    ctx.memory(eframe::egui::Memory::focused),
                    Some(Id::new(SEARCH_ID))
                );
            }
        }
    }

    #[test]
    fn clearing_search_resets_pending_composition() {
        use egui::{Event, ImeEvent};

        let ctx = test_ui::context();
        let mut search = String::new();
        let screen = || test_ui::screen(240.0, 120.0);
        let draw = |input, search: &mut String| {
            test_ui::panel(&ctx, input, |ui| {
                wallet_search(ui, search);
            })
        };
        let compose = |text: &str| {
            let mut input = screen();
            input.events.extend([
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit(text.into())),
            ]);
            input
        };
        let focus = || ctx.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
        focus();
        draw(screen(), &mut search);
        draw(compose("pe"), &mut search);
        assert_eq!(search, "pe");
        let output = draw(screen(), &mut search);
        let clear = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if (circle.radius - 6.5).abs() < f32::EPSILON => {
                    Some(circle.center)
                }
                _ => None,
            })
            .expect("search clear button");
        let mut click = screen();
        test_ui::click(&mut click, clear);
        draw(click, &mut search);
        assert_eq!(search, "");
        let state = egui::text_edit::TextEditState::load(&ctx, Id::new(SEARCH_ID)).unwrap();
        assert!(
            state.cursor.char_range().is_none(),
            "preedit selection should be reset"
        );
        focus();
        draw(screen(), &mut search);
        draw(compose("z"), &mut search);
        assert_eq!(search, "z");
    }

    #[test]
    fn escape_clears_focused_search_query() {
        let ctx = test_ui::context();
        let mut search = String::from("abc");
        let mut field_rect = egui::Rect::NOTHING;
        test_ui::panel(&ctx, test_ui::screen(240.0, 120.0), |ui| {
            field_rect = ui.scope(|ui| wallet_search(ui, &mut search)).response.rect;
        });
        let mut click = test_ui::screen(240.0, 120.0);
        test_ui::click(&mut click, field_rect.center());
        test_ui::panel(&ctx, click, |ui| {
            assert!(wallet_search(ui, &mut search).has_focus());
        });
        let mut esc = test_ui::screen(240.0, 120.0);
        test_ui::press(&mut esc, egui::Key::Escape);
        test_ui::panel(&ctx, esc, |ui| {
            wallet_search(ui, &mut search);
        });
        assert_eq!(search, "");
    }
}
