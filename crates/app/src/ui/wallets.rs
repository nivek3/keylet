use super::{
    Back, PendingNavigation, Sdk, Stage, WalletApp, WalletSetup,
    accounts::{AccountSelection, AccountView},
    signers::{SignerExamples, signer_subtitle},
};
use crate::{
    editor_events::{Composition, command_key},
    model::{
        Curve, ETH_DERIVATION_PATH, KeyRequest, SOL_DERIVATION_PATH, SignerSummary, WalletSummary,
    },
    theme::{self, ListItem, RowValue},
};
use eframe::egui::{self, Align, Event, Frame, Id, Key, Layout, Margin, RichText, ViewportCommand};
use std::time::Instant;

pub(super) const FOCUS_SEARCH: &str = "focus-wallet-search";

pub(super) const SEARCH_ID: &str = "wallet-search";
pub(super) const SEARCH_BACKGROUND: &str = "wallet-search-background";

fn primary_button_released(event: &Event) -> Option<bool> {
    match event {
        Event::PointerButton {
            button: egui::PointerButton::Primary,
            pressed,
            ..
        } => Some(!pressed),
        _ => None,
    }
}

// egui hit-tests the whole pass at the last pointer position. Keep the
// release position of a completed click, even if the mouse moved before ⌘N.
pub(super) fn preserve_draft_click(events: &mut Vec<Event>) {
    let mut after_click = None;
    for (index, event) in events.iter().enumerate() {
        if let Some(released) = primary_button_released(event) {
            after_click = released.then_some(index + 1);
        }
        if matches!(command_key(event), Some(Key::N | Key::Comma)) {
            if let Some(start) = after_click {
                events
                    .extract_if(start.., |event| {
                        matches!(event, Event::PointerMoved(_))
                            || primary_button_released(event).is_some()
                    })
                    .for_each(drop);
            }
            break;
        }
    }
}

fn clear_query(search: &mut String) {
    search.clear();
    // AppKit keeps preedit text independently of the egui field.
    crate::macos::discard_marked_text();
}

fn reset_search_editor(ctx: &egui::Context) {
    theme::reset_search(ctx, Id::new(SEARCH_ID));
}

fn wallet_search(ui: &mut egui::Ui, search: &mut String) -> egui::Response {
    let p = theme::palette(ui);
    let search_id = Id::new(SEARCH_ID);
    let background = ui.interact(
        egui::Rect::from_min_size(
            ui.available_rect_before_wrap().min,
            egui::vec2(ui.available_width(), 30.0),
        ),
        Id::new(SEARCH_BACKGROUND),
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
                let show_clear = !search.is_empty();
                let mut editor = |ui: &mut egui::Ui| {
                    theme::search_editor(ui, search_id, background.interact_rect, search)
                };
                let (mut edit, cleared) = if show_clear {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cleared = theme::clear_search_button(ui).clicked();
                        (editor(ui), cleared)
                    })
                    .inner
                } else {
                    (editor(ui), false)
                };
                if cleared {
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

fn sidebar_heading(ui: &mut egui::Ui, title: &str, count: usize) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(
            RichText::new(title)
                .font(theme::medium_font(11.5))
                .color(p.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(count.to_string()).size(11.0).color(p.muted));
        });
    });
    ui.add_space(4.0);
}

pub(super) struct FilteredList<'a, T> {
    entries: &'a [T],
    query: &'a str,
    selected: Option<&'a str>,
    item: fn(&T) -> ListItem<'_>,
    matches: fn(&T, &str) -> bool,
}

impl<'a, T> FilteredList<'a, T> {
    fn visible(&self) -> impl DoubleEndedIterator<Item = &'a T> {
        self.entries
            .iter()
            .filter(|entry| (self.matches)(entry, self.query))
    }

    pub(super) fn exact(&self, name: &str) -> Option<&'a T> {
        self.entries
            .iter()
            .find(|entry| (self.item)(entry).name() == name && (self.matches)(entry, self.query))
    }

    pub(super) fn displayed(&self) -> Option<&'a T> {
        self.selected
            .and_then(|name| self.exact(name))
            .or_else(|| self.visible().next())
    }

    fn displayed_item(&self) -> Option<ListItem<'a>> {
        self.displayed().map(self.item)
    }

    fn rows(
        &self,
        ui: &mut egui::Ui,
        title: &str,
        selected: Option<ListItem<'_>>,
        reveal_selection: bool,
        subtitle: impl Fn(&T) -> String,
    ) -> Option<String> {
        sidebar_heading(ui, title, self.visible().count());
        let mut clicked = None;
        for entry in self.visible() {
            let item = (self.item)(entry);
            let is_selected = selected == Some(item);
            let row = theme::sidebar_row(ui, item, is_selected, || subtitle(entry));
            if is_selected && reveal_selection {
                row.scroll_to_me(None);
            }
            if row.clicked() {
                clicked = Some(item.name().to_owned());
            }
            ui.add_space(2.0);
        }
        clicked
    }
}

impl WalletApp {
    pub(super) fn wallet_list(&self) -> FilteredList<'_, WalletSummary> {
        FilteredList {
            entries: &self.wallets,
            query: &self.search,
            selected: self.selected_wallet.as_deref(),
            item: |w| ListItem::Wallet(&w.name),
            matches: WalletSummary::matches,
        }
    }

    pub(super) fn signer_list(&self) -> FilteredList<'_, SignerSummary> {
        FilteredList {
            entries: &self.signers,
            query: &self.search,
            selected: self.selected_signer.as_deref(),
            item: |s| ListItem::Signer(&s.name),
            matches: SignerSummary::matches,
        }
    }

    fn sidebar_rows(&mut self, ui: &mut egui::Ui) {
        let reveal = std::mem::take(&mut self.reveal_sidebar_selection);
        let wallets = self.wallet_list();
        let selected = match (wallets.selected, self.stage) {
            (_, Stage::Signers | Stage::NewSigner | Stage::DeleteSigner) => None,
            (Some(name), stage) if stage != Stage::Wallets => Some(ListItem::Wallet(name)),
            _ => wallets.displayed_item(),
        };
        if let Some(name) = wallets.rows(ui, "Wallets", selected, reveal, |entry| {
            entry
                .ethereum_address
                .as_deref()
                .map_or_else(|| "Not synced".to_owned(), theme::abbreviate_address)
        }) {
            self.select_wallet(name);
        }

        ui.add_space(14.0);
        let signers = self.signer_list();
        let selected = match self.stage {
            Stage::Signers => signers.displayed_item(),
            Stage::DeleteSigner => signers.selected.map(ListItem::Signer),
            _ => None,
        };
        if let Some(name) = signers.rows(ui, "Signers", selected, reveal, signer_subtitle) {
            self.select_signer(name);
        }
    }

    pub(super) fn add_wallet(&mut self) {
        self.wipe_draft();
        self.message.clear();
        self.stage = Stage::Welcome;
    }

    pub(super) fn empty_state(&mut self, ui: &mut egui::Ui, section: Stage) {
        let p = theme::palette(ui);
        ui.add_space((ui.available_height() * 0.22).clamp(24.0, 120.0));
        ui.vertical_centered(|ui| {
            let (title, detail, action) = match (self.search.trim(), section) {
                ("", Stage::Signers) => (
                    "No Signers",
                    "Create a signer on this Mac. Signing only is the default.".into(),
                    Some(("New Signer", PendingNavigation::NewSigner)),
                ),
                ("", _) => (
                    "No Wallets",
                    "Create a new wallet, import an existing seed phrase, or add a signer.".into(),
                    Some(("Add Wallet", PendingNavigation::AddWallet)),
                ),
                (query, _) => (
                    "No Results",
                    format!("No wallets or signers match \u{201c}{query}\u{201d}."),
                    None,
                ),
            };
            ui.label(RichText::new(title).font(theme::medium_font(20.0)));
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(detail).color(p.muted)).wrap());
            if let Some((label, target)) = action {
                ui.add_space(14.0);
                if theme::primary(ui, label).clicked() {
                    self.request_navigation(target);
                }
            }
        });
    }

    // The toolbar renders before the detail page. Both must refer to the current
    // selection even on the frame when a filter changes the displayed wallet.
    fn sync_account_view(&mut self) -> Option<&AccountView> {
        let Some(entry) = self.wallet_list().displayed() else {
            self.account_view = AccountView::default();
            return None;
        };
        if self.account_view.cached != *entry {
            let summary = entry.clone();
            self.account_view.set_cached(summary);
        }
        Some(&self.account_view)
    }

    pub(super) fn wallet_detail(&mut self, ui: &mut egui::Ui) {
        if self.sync_account_view().is_none() {
            self.empty_state(ui, Stage::Wallets);
            return;
        }
        let entry = &self.account_view.cached;
        if self.name.complete() != Ok(entry.name.as_str()) {
            self.revealed.clear();
        }
        theme::detail_header(ui, ListItem::Wallet(&entry.name), "Ethereum and Solana");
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
            let entry = &self.account_view.cached;
            self.name = entry.name.as_str().into();
            self.selected_wallet = Some(entry.name.clone());
            self.wipe_draft();
            self.message.clear();
            self.stage = Stage::ViewPhrase;
            return;
        }
        self.derived_account(ui);
        ui.add_space(16.0);
        let delete = theme::group(ui, |ui| theme::destructive_row(ui, "Delete Wallet…")).inner;
        if delete.clicked() {
            self.confirm_delete(vec![self.account_view.cached.name.clone()]);
        }
        ui.add_space(12.0);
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
                self.confirm_delete_all();
                ui.close();
            }
        });
        let add = theme::add_button(ui);
        theme::focus_ring(ui, add.rect, add.has_focus());
        egui::Popup::menu(&add).show(|ui| {
            ui.set_min_width(185.0);
            for (label, target) in [
                (
                    "New Wallet",
                    PendingNavigation::StartWallet(WalletSetup::Create),
                ),
                (
                    "Import Wallet",
                    PendingNavigation::StartWallet(WalletSetup::Import),
                ),
                ("New Signer", PendingNavigation::NewSigner),
            ] {
                if ui.button(label).clicked() {
                    self.request_navigation(target);
                    ui.close();
                }
            }
        });

        let show_code = match self.stage {
            Stage::Wallets => self.wallet_list().displayed().is_some(),
            Stage::Signers => self
                .signer_list()
                .displayed()
                .is_some_and(|entry| entry.state != crate::model::record::State::Unavailable),
            _ => false,
        };
        if show_code {
            let code = theme::code_button(ui);
            theme::focus_ring(ui, code.rect, code.has_focus());
            egui::Popup::menu(&code).show(|ui| self.snippet_menu(ui));
        }
    }

    fn snippet_menu(&mut self, ui: &mut egui::Ui) {
        fn sdk_buttons<T>(
            ui: &mut egui::Ui,
            selected: Option<&T>,
            snippet: fn(&T, Sdk) -> String,
        ) -> Option<(&'static str, String)> {
            let enabled = selected.is_some();
            for (sdk, title, label) in [
                (Sdk::Node, "Copy Node.js Snippet", "Node.js snippet"),
                (Sdk::Python, "Copy Python Snippet", "Python snippet"),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(title)).clicked() {
                    return Some((label, snippet(selected?, sdk)));
                }
            }
            None
        }

        ui.set_min_width(190.0);
        let copy = match self.stage {
            Stage::Wallets => {
                let account = self
                    .sync_account_view()
                    .and_then(|view| view.selection().ok());
                sdk_buttons(ui, account.as_ref(), AccountSelection::snippet)
            }
            Stage::Signers => {
                let signer = self.signer_list().displayed().and_then(SignerExamples::new);
                if signer.is_none() {
                    theme::hint(ui, "Verify this signer first.");
                }
                sdk_buttons(ui, signer.as_ref(), SignerExamples::snippet).or_else(|| {
                    let cli = egui::Button::new("Copy CLI Session Command");
                    if !ui.add_enabled(signer.is_some(), cli).clicked() {
                        return None;
                    }
                    let code = signer?.session_command(self.authentication.command_ttl());
                    Some(("CLI command", code))
                })
            }
            _ => return,
        };
        if let Some((label, code)) = copy {
            self.copy_public_text(label, &code, "Unable to copy the snippet.");
            ui.close();
        }
    }

    fn sidebar_toggle(&mut self, ui: &mut egui::Ui) {
        if theme::sidebar_button(ui, self.sidebar_visible).clicked() {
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
            if let Some(destination) = self.stage.back_destination(Back::Toolbar)
                && theme::back_button(ui).clicked()
            {
                self.navigate_back(destination);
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
        let composing = self.signer_view.edits.end_search_composition()
            | self.wallet_edits.end_search_composition();
        if !self.search.is_empty() || composing {
            clear_query(&mut self.search);
            // Navigation can clear the query after the sidebar has rendered.
            self.reset_search_editor = true;
        }
    }

    fn sync_search_selection(&mut self) {
        if self.search.trim().is_empty() {
            return;
        }
        // Prefer the current category. Remember the displayed row so clearing search keeps it selected.
        let wallet = || self.wallet_list().displayed_item();
        let signer = || self.signer_list().displayed_item();
        let selected = match self.stage {
            Stage::Wallets => wallet().or_else(signer),
            Stage::Signers => signer().or_else(wallet),
            _ => return,
        };
        match selected {
            Some(ListItem::Wallet(name)) => {
                if self.selected_wallet.as_deref() != Some(name) {
                    self.selected_wallet = Some(name.to_owned());
                }
                self.stage = Stage::Wallets;
            }
            Some(ListItem::Signer(name)) => {
                if self.selected_signer.as_deref() != Some(name) {
                    self.selected_signer = Some(name.to_owned());
                }
                self.stage = Stage::Signers;
            }
            None => {}
        }
    }

    fn wallet_sidebar(&mut self, ui: &mut egui::Ui) {
        toolbar_row(ui, "sidebar-toolbar", |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.sidebar_toggle(ui);
            });
        });
        ui.add_space(6.0);
        if std::mem::take(&mut self.reset_search_editor) {
            reset_search_editor(ui.ctx());
        }
        let id = Id::new(SEARCH_ID);
        self.prepare_signer_editor(ui.ctx());
        if self.stage != Stage::NewSigner {
            self.signer_view.edits.finish_search(ui.ctx());
        }
        let edits = if self.stage == Stage::NewSigner || self.signer_view.edits.prepared(ui.ctx()) {
            &mut self.signer_view.edits
        } else {
            &mut self.wallet_edits
        };
        let was_filtered = !self.search.trim().is_empty();
        // An Escape can be followed by a new search in the same pass.
        let cleared = edits.clear_before_search(ui.ctx(), !self.search.is_empty());
        if cleared {
            clear_query(&mut self.search);
            reset_search_editor(ui.ctx());
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
        let search = edits.show(ui, id, |ui| wallet_search(ui, &mut self.search));
        // Consume Escape from the original events before browser navigation.
        // egui surrenders focus at begin_pass, so also check lost_focus().
        let had_candidate = edits.search_had_candidate(&search);
        let escape = !edits.prepared(ui.ctx())
            && (had_candidate || !self.search.is_empty())
            && (search.has_focus() || search.lost_focus())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if escape {
            self.clear_search();
        } else if search.changed() && self.search.is_empty() {
            Composition::end_public_editor(ui.ctx(), id);
            edits.end_search_composition();
        }
        if cleared || escape || search.changed() {
            self.revealed.clear();
            self.clipboard.clear();
        }
        if was_filtered
            && self.search.trim().is_empty()
            && matches!(self.stage, Stage::Wallets | Stage::Signers)
        {
            self.reveal_sidebar_selection = true;
        }
        self.sync_search_selection();
        ui.add_space(12.0);
        egui::ScrollArea::vertical()
            .id_salt("wallet-list")
            .animated(false) // An immediate reverse step must not keep scrolling to the old row.
            .auto_shrink([false, false])
            .show(ui, |ui| self.sidebar_rows(ui));
    }

    fn step_selection(&mut self, forward: bool) {
        // Walk in either direction, wrapping at the end without collecting the list.
        fn after<T: Copy + Eq>(mut items: impl Iterator<Item = T>, current: T) -> Option<T> {
            let first = items.next()?;
            if first != current {
                items.find(|&item| item == current)?;
            }
            items.next().or(Some(first))
        }
        let (next, changed) = {
            let wallets = self.wallet_list();
            let signers = self.signer_list();
            let mut items = wallets
                .visible()
                .map(wallets.item)
                .chain(signers.visible().map(signers.item));
            let current = match self.stage {
                Stage::Wallets => wallets.displayed_item(),
                Stage::Signers => signers.displayed_item(),
                _ => None,
            };
            let next = match current {
                Some(current) if forward => after(items, current),
                Some(current) => after(items.rev(), current),
                None => items.next(),
            };
            (next, next != current)
        };
        match next {
            Some(ListItem::Wallet(name)) => self.select_wallet(name.to_owned()),
            Some(ListItem::Signer(name)) => self.select_signer(name.to_owned()),
            None => return,
        }
        self.reveal_sidebar_selection = self.sidebar_visible && changed;
    }

    fn browser_shortcuts(&mut self, ui: &egui::Ui) -> Option<PendingNavigation> {
        let ctx = ui.ctx();
        let draft = self.stage.has_draft();
        let mut find = false;
        let mut settings = false;
        let mut add_wallet = false;
        let mut sidebar_first = false;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                // A sidebar row activates on release. Let it request navigation
                // before a later shortcut can claim the discard prompt.
                let accept = !draft || !(settings || add_wallet);
                if draft
                    && accept
                    && let Some(released) = primary_button_released(event)
                {
                    sidebar_first = released;
                }
                match command_key(event) {
                    // Keep the exact transition between two editors in this pass.
                    Some(Key::F) => {
                        find = true;
                        return true;
                    }
                    Some(Key::Comma) => settings |= accept,
                    Some(Key::N) => add_wallet |= accept,
                    _ => return true,
                }
                false
            });
        });
        if find {
            self.sidebar_visible = true;
            ctx.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
        }
        if self.stage == Stage::Fatal {
            return None;
        }
        // A shortcut can remove the import field before search runs. Resolve
        // this pass against the outgoing form while it still owns its edits.
        self.prepare_signer_editor(ctx);
        for (pressed, target) in [
            (settings, PendingNavigation::OpenSettings),
            (add_wallet, PendingNavigation::AddWallet),
        ] {
            if pressed {
                if sidebar_first {
                    return Some(target);
                }
                self.request_navigation(target);
            }
        }
        None
    }

    pub(super) fn wallet_browser(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let signer_form = self.stage == Stage::NewSigner;
        let after_sidebar = self.browser_shortcuts(ui);
        self.prepare_wallet_editors(ctx);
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
        if let Some(target) = after_sidebar {
            self.request_navigation(target);
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.canvas))
            .show_inside(ui, |ui| {
                // A shortcut or sidebar click can open the dialog in this pass,
                // before egui knows to block Back and the form's Cancel button.
                if self.pending_navigation.is_some() {
                    ui.disable();
                }
                self.content_toolbar(ui);
                if signer_form
                    && self.stage != Stage::NewSigner
                    && self.signer_view.edits.prepared(ctx)
                {
                    // Search has received its edits. Newly mounted controls
                    // must not replay the outgoing form's original text.
                    ui.input_mut(|input| {
                        input
                            .events
                            .retain(|event| !matches!(event, Event::Text(_) | Event::Ime(_)));
                    });
                }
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
        if self.pending_navigation.is_none() {
            if self.session.escape_back(ctx)
                && let Some(destination) = self.stage.back_destination(Back::Escape)
            {
                self.navigate_back(destination);
            } else if matches!(self.stage, Stage::Wallets | Stage::Signers)
                && !ctx.wants_keyboard_input()
            {
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.step_selection(true);
                } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.step_selection(false);
                }
                // The sidebar has already rendered this pass.
                if self.reveal_sidebar_selection {
                    ctx.request_repaint();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{SignerSummary, record::State},
        test_ui,
    };

    const SIGNER_EXAMPLES: [&str; 3] = [
        "Copy Node.js Snippet",
        "Copy Python Snippet",
        "Copy CLI Session Command",
    ];

    #[test]
    fn open_snippet_menu_follows_the_filtered_signer_before_copying() {
        for curve in [None, Some(Curve::Secp256k1)] {
            let mut app = super::super::tests::test_app();
            app.stage = Stage::Signers;
            app.signers = [("alpha", Some(Curve::Ed25519)), ("beta", curve)]
                .map(|(name, curve)| SignerSummary {
                    name: name.into(),
                    curve,
                    ..Default::default()
                })
                .into();
            app.clipboard.copy("keep me").unwrap();
            let ctx = test_ui::context();
            let screen = || test_ui::screen(742., 538.);
            let draw = |app: &mut WalletApp, input| {
                test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
            };
            draw(&mut app, screen());
            let mut click = screen();
            test_ui::click(&mut click, egui::pos2(654., 19.));
            draw(&mut app, click);
            let menu = draw(&mut app, screen());
            let mut click = screen();
            test_ui::click(
                &mut click,
                test_ui::text_rect(&menu, "Copy Python Snippet").center(),
            );
            app.search = "beta".into();
            let filtered = draw(&mut app, click);
            let copied = app.clipboard.paste_text().unwrap();
            if curve.is_some() {
                assert!(
                    copied.contains(r#"sign_with_signer(name="beta", payload=digest_32_bytes)"#)
                );
            } else {
                assert_eq!(copied.as_str(), "keep me");
                test_ui::text_rect(&filtered, "Verify");
                test_ui::text_rect(&filtered, "Verify this signer first.");
                assert!(
                    test_ui::labels(&filtered)
                        .any(|label| label.contains("Verify this signer to see its curve"))
                );
                assert!(!test_ui::labels(&filtered).any(
                    |label| label.contains("raw payloads") || label.contains("32-byte digests")
                ));
            }
        }
    }

    #[test]
    fn signer_snippets_follow_verification_and_ignore_unavailable_curve_metadata() {
        use crate::model::record::{Identity, Policy, Source};
        let mut app = super::super::tests::test_app();
        app.stage = Stage::Signers;
        app.signers.push(SignerSummary {
            name: "demo".into(),
            ..Default::default()
        });
        app.authentication.refresh_signer(Ok(61));
        let ctx = test_ui::context();
        let screen = || test_ui::screen(300., 160.);
        let verified = State::Verified(Identity {
            instance: [1; 16],
            policy: Policy::SignOnly,
            source: Source::Random,
        });
        let ed = [
            "payload: serializedSolanaMessage",
            "payload=message_bytes",
            "1..1232 bytes hex",
        ];
        let secp = [
            "payload: digest32Bytes",
            "payload=digest_32_bytes",
            "32-byte digest hex",
        ];
        for (state, curve, expected) in [
            (State::Cached, None, None),
            (verified, Some(Curve::Secp256k1), Some(secp)),
            (State::Cached, Some(Curve::Ed25519), Some(ed)),
            (State::Unavailable, Some(Curve::Ed25519), None),
        ] {
            app.signers[0].state = state;
            app.signers[0].curve = curve;
            for (i, title) in SIGNER_EXAMPLES.into_iter().enumerate() {
                app.clipboard.copy("keep me").unwrap();
                let menu = test_ui::panel(&ctx, screen(), |ui| app.snippet_menu(ui));
                let mut click = screen();
                test_ui::click(&mut click, test_ui::text_rect(&menu, title).center());
                test_ui::panel(&ctx, click, |ui| app.snippet_menu(ui));
                let copied = app.clipboard.paste_text().unwrap();
                if let Some(hints) = expected {
                    assert!(copied.contains(hints[i]), "{title}: {copied:?}");
                    if title == "Copy CLI Session Command" {
                        assert!(copied.starts_with("keylet signer session demo --ttl 61\n"));
                    }
                } else {
                    assert_eq!(copied.as_str(), "keep me", "{state:?}: {title}");
                }
            }
        }
    }

    #[test]
    fn arrow_keys_wrap_across_visible_rows_even_when_names_overlap() {
        let mut app = super::super::tests::test_app();
        app.wallets = ["alpha", "hidden", "beta"]
            .map(|name| WalletSummary::named(name.into()))
            .into();
        app.signers = vec![crate::model::SignerSummary {
            name: "alpha".into(),
            ..Default::default()
        }];
        app.search = " A ".into();
        for (forward, stage, name) in [
            (false, Stage::Signers, "alpha"),
            (true, Stage::Wallets, "alpha"),
            (true, Stage::Wallets, "beta"),
            (true, Stage::Signers, "alpha"),
            (false, Stage::Wallets, "beta"),
        ] {
            app.step_selection(forward);
            assert_eq!(app.stage, stage);
            let selected = if stage == Stage::Wallets {
                &app.selected_wallet
            } else {
                &app.selected_signer
            };
            assert_eq!(selected.as_deref(), Some(name));
        }
        app.search = "missing".into();
        app.step_selection(true);
        assert_eq!(app.selected_wallet.as_deref(), Some("beta"));
    }

    fn long_sidebar() -> WalletApp {
        let mut app = super::super::tests::test_app();
        app.wallets = (1..=12)
            .map(|i| WalletSummary::named(format!("Wallet {i}")))
            .collect();
        app.signers = ["Home", "Office", "Travel"]
            .map(|name| SignerSummary {
                name: name.into(),
                ..Default::default()
            })
            .into();
        app
    }

    fn selected_row_visible(output: &egui::FullOutput, name: &str) -> bool {
        let label = test_ui::text_rect(output, name);
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape,
                egui::Shape::Rect(row) if row.fill == theme::palette_for(false).accent
                    && row.rect.contains_rect(label) && shape.clip_rect.contains_rect(row.rect)
            )
        })
    }

    #[test]
    fn arrow_keys_scroll_the_selected_row_into_view_when_wrapping() {
        let ctx = test_ui::context();
        let mut app = long_sidebar();
        let screen = || test_ui::screen(900., 600.);
        let mut draw =
            |input| test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true));
        draw(screen());
        for (key, name) in [(Key::ArrowUp, "Travel"), (Key::ArrowDown, "Wallet 1")] {
            let mut input = screen();
            test_ui::press(&mut input, key);
            draw(input);
            draw(screen());
            let output = draw(screen());
            assert!(
                selected_row_visible(&output, name),
                "selected sidebar row {name} should be fully visible"
            );
        }
    }

    #[test]
    fn clearing_search_reveals_the_selected_row_once() {
        for (name, clear) in [
            ("Travel", Some(Key::Escape)),
            ("Travel", None),
            ("Wallet 12", Some(Key::Backspace)),
        ] {
            let ctx = test_ui::context();
            let mut app = long_sidebar();
            app.search = format!(" {name} ");
            let screen = || test_ui::screen(900., 600.);
            let draw = |app: &mut WalletApp, input| {
                test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
            };
            let mut find = screen();
            find.events.push(test_ui::shortcut(Key::F));
            draw(&mut app, find);
            assert!(selected_row_visible(&draw(&mut app, screen()), name));

            let mut input = screen();
            if let Some(key) = clear {
                if key == Key::Backspace {
                    input.events.push(test_ui::shortcut(Key::A));
                }
                test_ui::press(&mut input, key);
            } else {
                let bar = ctx.read_response(Id::new(SEARCH_BACKGROUND)).unwrap().rect;
                test_ui::click(&mut input, bar.right_center() - egui::vec2(16., 0.));
            }
            draw(&mut app, input);
            assert!(app.search.is_empty());
            assert!(
                selected_row_visible(&draw(&mut app, screen()), name),
                "{name} after {clear:?}"
            );

            let mut scroll = screen();
            scroll.events.extend([
                Event::PointerMoved(egui::pos2(100., 300.)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., 1000.),
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            draw(&mut app, scroll);
            draw(&mut app, screen());
            assert!(!selected_row_visible(&draw(&mut app, screen()), name));
        }
    }

    #[test]
    fn signer_duration_and_copied_command_distinguish_unknown_from_zero() {
        let mut app = super::super::tests::test_app();
        app.stage = Stage::Signers;
        app.signers.push(crate::model::SignerSummary {
            name: "demo".into(),
            curve: Some(Curve::Ed25519),
            origin: Some(crate::model::SignerOrigin::Random),
            ..Default::default()
        });
        for (ttl, label, command) in [
            (None, "Unknown", "--ttl 0"),
            (Some(0), "Ask every time", "--ttl 0"),
            (Some(1), "1 sec window", "--ttl 1"),
            (Some(61), "61 sec window", "--ttl 61"),
            (Some(300), "5 min window", "--ttl 300"),
        ] {
            app.authentication
                .refresh_signer(ttl.ok_or(crate::model::WalletError::Settings));
            let ctx = test_ui::context();
            let screen = || test_ui::screen(460., 390.);
            let out = test_ui::panel(&ctx, screen(), |ui| app.signer_detail(ui));
            assert!(test_ui::labels(&out).any(|value| value == label), "{ttl:?}");
            let menu = test_ui::panel(&ctx, screen(), |ui| app.snippet_menu(ui));
            let mut click = screen();
            test_ui::click(
                &mut click,
                test_ui::text_rect(&menu, "Copy CLI Session Command").center(),
            );
            test_ui::panel(&ctx, click, |ui| app.snippet_menu(ui));
            let code = app.clipboard.paste_text().unwrap();
            assert_eq!(
                code.lines().next().unwrap(),
                format!("keylet signer session demo {command}")
            );
            app.clipboard.clear();
        }
    }

    #[test]
    fn snippet_menu_uses_the_filtered_wallet_before_detail_redraws() {
        let ctx = test_ui::context();
        let mut app = super::super::tests::test_app();
        app.wallets = ["alpha", "beta"]
            .map(|name| WalletSummary::named(name.into()))
            .into();
        let input = || test_ui::screen(300., 160.);
        let output = test_ui::panel(&ctx, input(), |ui| app.snippet_menu(ui));
        assert!(!test_ui::labels(&output).any(|label| label == "Copy CLI Session Command"));
        let mut click = input();
        test_ui::click(
            &mut click,
            test_ui::text_rect(&output, "Copy Node.js Snippet").center(),
        );
        app.search = "beta".into();
        test_ui::panel(&ctx, click.clone(), |ui| app.snippet_menu(ui));
        let code = app.clipboard.paste_text().unwrap();
        assert!(code.contains("name: 'beta'"));
        assert_eq!(app.copied, Some("Node.js snippet"));

        app.clipboard.copy("keep me").unwrap();
        app.search = "missing".into();
        test_ui::panel(&ctx, click, |ui| app.snippet_menu(ui));
        assert_eq!(app.clipboard.paste_text().unwrap().as_str(), "keep me");
    }

    #[test]
    fn pasting_a_cached_address_selects_its_wallet_but_not_its_account() {
        let ctx = test_ui::context();
        let mut app = super::super::tests::test_app();
        let address = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
        app.wallets = vec![
            WalletSummary::named("alpha".into()),
            WalletSummary {
                ethereum_address: Some("eth0".into()),
                ethereum_accounts: vec!["eth0".into(), address.into()],
                ..WalletSummary::named("beta".into())
            },
        ];
        ctx.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
        let mut draw = |events| {
            let mut input = test_ui::screen(660., 440.);
            input.events = events;
            test_ui::panel(&ctx, input, |ui| app.wallet_browser(ui, &ctx, true))
        };
        draw(vec![]);
        let output = draw(vec![Event::Paste(address.into())]);
        test_ui::text_rect(&output, "beta");
        assert!(!test_ui::labels(&output).any(|label| label == "alpha"));
        let account = app.account_view.selection().unwrap();
        assert!(account.snippet(Sdk::Node).contains("index: 0"));
    }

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

            let mut input = test_ui::screen(width, 160.);
            input.events.push(Event::Text("x".into()));
            test_ui::click(&mut input, pos);
            input.events.push(Event::Text("y".into()));
            test_ui::panel(&ctx, input, |ui| {
                wallet_search(ui, &mut search);
            });
            assert_eq!(search, "walletxy");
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
                        let row = theme::sidebar_row(ui, ListItem::Wallet(name), false, || {
                            "0xf39F…2266".into()
                        })
                        .rect;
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
    fn search_limits_typed_and_pasted_text_by_character() {
        let prefix = "文".repeat(127);
        let expected = format!("{prefix}甲");
        for events in [
            vec![egui::Event::Text(prefix), egui::Event::Paste("甲乙".into())],
            vec![egui::Event::Paste(format!("{expected}乙"))],
        ] {
            let ctx = test_ui::context();
            let mut search = String::new();
            ctx.data_mut(|data| data.insert_temp(Id::new(FOCUS_SEARCH), true));
            let draw = |events, search: &mut String| {
                let mut input = test_ui::screen(240.0, 120.0);
                input.events = events;
                test_ui::panel(&ctx, input, |ui| {
                    wallet_search(ui, search);
                });
                assert!(ctx.memory(|memory| memory.has_focus(Id::new(SEARCH_ID))));
            };
            draw(vec![], &mut search);
            for event in events {
                draw(vec![event], &mut search);
            }
            assert_eq!(search, expected);
            draw(vec![egui::Event::Text("丙".into())], &mut search);
            assert_eq!(search, expected);
        }
    }

    #[test]
    fn find_routes_only_the_edits_after_the_shortcut_to_search() {
        use egui::ImeEvent::{Commit, Disabled};

        for composing in [false, true] {
            let mut name = theme::PublicInput::from("demo");
            let mut search = String::new();
            let ctx = test_ui::context();
            let draw = |input, name: &mut theme::PublicInput, search: &mut String| {
                test_ui::panel(&ctx, input, |ui| {
                    wallet_search(ui, search);
                    theme::public_field(ui, "Wallet name", name);
                })
            };
            let screen = || test_ui::screen(320., 240.);
            let page = draw(screen(), &mut name, &mut search);
            let mut click = screen();
            test_ui::click(&mut click, test_ui::text_rect(&page, "demo").right_center());
            draw(click, &mut name, &mut search);

            let mut input = screen();
            input.events.push(test_ui::shortcut(Key::A));
            if composing {
                input.events.extend(test_ui::ime_preedit("candidate"));
            } else {
                input.events.push(Event::Text("alpha".into()));
            }
            input.events.push(test_ui::shortcut(Key::F));
            if composing {
                input
                    .events
                    .extend([Event::Ime(Disabled), Event::Ime(Commit("alpha".into()))]);
            }
            input.events.push(Event::Text("beta".into()));
            draw(input, &mut name, &mut search);
            assert_eq!(name.complete(), Ok("alpha"));
            assert_eq!(search, "beta");
            assert!(ctx.memory(|m| m.has_focus(Id::new(SEARCH_ID))));
        }
    }

    #[test]
    fn search_keeps_its_marked_range_after_focusing_a_draft() {
        use egui::ImeEvent::{Commit, Disabled};
        let mut name = theme::PublicInput::from("demo");
        let mut search = String::from("prefix");
        let ctx = test_ui::context();
        let mut draw = |events| {
            let mut input = test_ui::screen(320., 240.);
            input.events = events;
            test_ui::panel(&ctx, input, |ui| {
                wallet_search(ui, &mut search);
                theme::public_field(ui, "Wallet name", &mut name);
            })
        };
        draw(vec![]);
        draw(vec![test_ui::shortcut(Key::F)]);
        let page = draw(test_ui::ime_preedit("candidate").into());
        let mut click = egui::RawInput::default();
        test_ui::click(&mut click, test_ui::text_rect(&page, "demo").right_center());
        draw(click.events);
        draw(vec![
            Event::Ime(Disabled),
            Event::Ime(Commit("alpha".into())),
            Event::Text("x".into()),
        ]);
        assert_eq!(search, "prefixalpha");
        assert_eq!(name.complete(), Ok("demox"));
    }

    #[test]
    fn clearing_search_resets_pending_composition() {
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
            input.events.extend(test_ui::ime_preedit(text));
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
        let mut app = super::super::tests::test_app();
        app.search = "abc".into();
        let screen = || test_ui::screen(240.0, 300.0);
        test_ui::panel(&ctx, screen(), |ui| app.wallet_sidebar(ui));
        let field = ctx.read_response(Id::new(SEARCH_ID)).unwrap();
        let mut click = screen();
        test_ui::click(&mut click, field.rect.center());
        test_ui::panel(&ctx, click, |ui| app.wallet_sidebar(ui));
        assert!(ctx.memory(|m| m.has_focus(field.id)));
        let mut esc = screen();
        test_ui::press(&mut esc, egui::Key::Escape);
        test_ui::panel(&ctx, esc, |ui| app.wallet_sidebar(ui));
        assert_eq!(app.search, "");
    }
}
