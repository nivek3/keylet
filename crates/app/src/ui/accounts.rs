use super::{Sdk, WalletApp, curve_selector, setup::path_label};
use crate::catalog::Catalog;
use crate::{
    macos,
    model::{
        Curve, ETH_DERIVATION_PATH, KeyRequest, Result, WalletError, WalletSummary, account_path,
    },
    theme::{self, PublicInput},
};
use eframe::egui;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AccountsViewMode {
    #[default]
    Compact,
    AllCached,
    Custom,
}

const MAX_INDEX_DIGITS: usize = 10;

pub(super) struct AccountSelection {
    request: KeyRequest,
    // Only indexed Ethereum selections can use the SDK shorthand.
    sdk_index: Option<u32>,
}

impl AccountSelection {
    pub(super) fn snippet(&self, sdk: Sdk) -> String {
        let KeyRequest { name, curve, path } = &self.request;
        let (field, value) = match self.sdk_index {
            Some(index) => ("index", index.to_string()),
            None => ("path", format!("\"{path}\"")),
        };
        match sdk {
            Sdk::Node => format!(
                "import {{ getKeyPair }} from 'keylet';\nconst {{ privateKey }} = await getKeyPair({{\n  name: '{name}',\n  curve: '{curve}',\n  {field}: {value},\n}});"
            ),
            Sdk::Python => format!(
                "from keylet import get_key_pair\npair = get_key_pair(name=\"{name}\", curve=\"{curve}\", {field}={value})"
            ),
        }
    }
}

enum AccountFeedback {
    Validation(&'static str),
    Copy(String),
}

pub(super) struct AccountView {
    curve: Curve,
    mode: AccountsViewMode,
    selected_cached_index: u32,
    full_path: bool,
    index: PublicInput,
    path: PublicInput,
    /// Public addresses cached for this wallet's first account indices.
    pub(super) cached: WalletSummary,
    /// The address most recently copied from this row.
    copied: Option<String>,
    feedback: Option<AccountFeedback>,
}

impl Default for AccountView {
    fn default() -> Self {
        Self {
            curve: Curve::Secp256k1,
            mode: AccountsViewMode::Compact,
            selected_cached_index: 0,
            full_path: false,
            index: "0".into(),
            path: ETH_DERIVATION_PATH.into(),
            cached: WalletSummary::default(),
            copied: None,
            feedback: None,
        }
    }
}

impl AccountView {
    fn message(&self) -> &str {
        match &self.feedback {
            Some(AccountFeedback::Validation(text)) => text,
            Some(AccountFeedback::Copy(text)) => text,
            None => "",
        }
    }

    pub(super) fn copied_address(&self) -> Option<&str> {
        self.copied.as_deref()
    }

    pub(super) fn set_cached(&mut self, entry: WalletSummary) {
        if self.cached.name != entry.name {
            *self = Self::default();
        }
        self.cached = entry;
    }

    pub(super) fn selection(&self) -> Result<AccountSelection> {
        let index = match self.mode {
            AccountsViewMode::Compact | AccountsViewMode::AllCached => {
                Some(self.selected_cached_index)
            }
            AccountsViewMode::Custom if self.full_path => None,
            AccountsViewMode::Custom => {
                let index = self.index.complete()?;
                if index.len() > MAX_INDEX_DIGITS
                    || !index.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return Err(WalletError::Input);
                }
                let index = index.parse::<u32>().map_err(|_| WalletError::Input)?;
                if index >= 0x8000_0000 {
                    return Err(WalletError::Input);
                }
                Some(index)
            }
        };
        let request = KeyRequest {
            name: self.cached.name.clone(),
            curve: self.curve,
            path: match index {
                Some(i) => account_path(self.curve, i),
                None => self.path.complete()?.to_owned(),
            },
        };
        request.validate()?;
        Ok(AccountSelection {
            request,
            sdk_index: index.filter(|_| self.curve == Curve::Secp256k1),
        })
    }

    fn request(&self) -> Result<KeyRequest> {
        self.selection().map(|selection| selection.request)
    }

    /// Resolve the request after editing so the preview and copy action agree.
    fn inputs(&mut self, ui: &mut egui::Ui) -> Option<KeyRequest> {
        let network = theme::form_row(ui, "Network", |ui| {
            curve_selector(ui, &mut self.curve, &mut self.path)
        });
        theme::group_separator(ui);
        // Finish editing the row the user saw before clicking the checkbox.
        // The request and preview already use the newly selected mode.
        let editing_path = self.full_path;
        let mode = theme::form_row(ui, "Custom path", |ui| {
            ui.checkbox(&mut self.full_path, "")
                .on_hover_text("Enter a full derivation path instead of an account index")
        });
        theme::group_separator(ui);
        let label = if editing_path {
            path_label(self.curve)
        } else {
            "Account index"
        };
        let request = theme::form_row(ui, label, |ui| {
            let field = if editing_path {
                theme::text_field(ui, &mut self.path, f32::INFINITY)
            } else {
                theme::text_field(ui, &mut self.index, 96.0)
            };
            if network.changed() || mode.changed() || field.changed() {
                self.feedback = None;
            }
            let request = self.request().ok();
            if !self.full_path {
                ui.add_space(4.0);
                // Shown even before editing so the index's meaning is clear; reserves
                // its line when invalid so the action below never moves.
                let text = request.as_ref().map_or("", |request| request.path.as_str());
                let p = theme::palette(ui);
                ui.add(
                    egui::Label::new(egui::RichText::new(text).monospace().color(p.muted))
                        .truncate(),
                );
            }
            request
        });
        theme::group_separator(ui);
        request
    }

    /// Draw the account form and return the displayed request when Copy is clicked.
    fn show(&mut self, ui: &mut egui::Ui, copied: bool) -> Option<KeyRequest> {
        let request = self.inputs(ui);
        let focused = ui.ctx().input(|input| input.focused);
        let known = request
            .as_ref()
            .and_then(|request| self.cached.cached_account(request.curve, &request.path));
        // Full while this exact address is on the clipboard, abbreviated otherwise.
        let row = match known {
            Some(address) => theme::address_row(
                ui,
                "Address",
                address,
                copied && self.copied.as_deref() == Some(address),
            ),
            None => {
                ui.add_enabled_ui(focused, |ui| {
                    theme::field_row(
                        ui,
                        "Address",
                        // Unknown until the click authenticates; it is then remembered.
                        theme::RowValue::Mono(""),
                        Some("Copy"),
                    )
                })
                .inner
            }
        };
        if !row.clicked() {
            return None;
        }
        self.feedback = None;
        if request.is_none() {
            let hint = if self.full_path {
                "Enter a valid derivation path. End each hardened index with ' or h. Solana requires all indices to be hardened."
            } else {
                "Enter a whole-number index from 0 to 2147483647."
            };
            self.feedback = Some(AccountFeedback::Validation(hint));
        }
        request
    }

    fn show_cached_rows(&mut self, ui: &mut egui::Ui, copied: bool) -> Option<KeyRequest> {
        let accounts: &[String] = match self.curve {
            Curve::Secp256k1 => &self.cached.ethereum_accounts,
            Curve::Ed25519 => &self.cached.solana_accounts,
        };
        if accounts.is_empty() {
            theme::field_row(
                ui,
                "Accounts",
                theme::RowValue::Muted("Not synced — use Sync from Keychain"),
                None,
            );
            theme::group_separator(ui);
            if theme::disclosure_row(ui, "Custom Derivation Path…", None, true).clicked() {
                self.mode = AccountsViewMode::Custom;
            }
            return None;
        }
        // Compact view starts at Account 1 (Account 0 is already shown in the primary card).
        let range: std::ops::Range<usize> = match self.mode {
            AccountsViewMode::Compact => 1..accounts.len().min(3),
            AccountsViewMode::AllCached | AccountsViewMode::Custom => 0..accounts.len(),
        };
        let mut clicked = None;
        for (offset, idx) in range.enumerate() {
            if offset > 0 {
                theme::group_separator(ui);
            }
            let address = &accounts[idx];
            let index = idx as u32;
            let is_copied = copied && self.copied.as_deref() == Some(address.as_str());
            let row_label = format!("Account {index}");
            if theme::address_row(ui, &row_label, address, is_copied).clicked() {
                self.selected_cached_index = index;
                self.index = index.to_string().into();
                clicked = self.request().ok();
                if let Some(request) = &clicked {
                    self.path = request.path.as_str().into();
                }
            }
        }
        theme::group_separator(ui);
        match self.mode {
            AccountsViewMode::Compact => {
                if theme::disclosure_row(ui, "Show Accounts 0–9 or Custom Path…", None, true)
                    .clicked()
                {
                    self.mode = AccountsViewMode::AllCached;
                }
            }
            AccountsViewMode::AllCached => {
                if theme::disclosure_row(ui, "Custom Derivation Path…", None, true).clicked() {
                    self.mode = AccountsViewMode::Custom;
                }
                theme::group_separator(ui);
                if theme::field_row(ui, "", theme::RowValue::Muted(""), Some("Show Less")).clicked()
                {
                    self.mode = AccountsViewMode::Compact;
                }
            }
            AccountsViewMode::Custom => {}
        }
        clicked
    }

    fn show_saved_chips(&mut self, ui: &mut egui::Ui) -> Option<KeyRequest> {
        let mut saved = self
            .cached
            .saved_accounts
            .iter()
            .filter(|item| item.curve == self.curve)
            .peekable();
        saved.peek()?;
        let p = theme::palette(ui);
        ui.add_space(6.0);
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(14.0);
            ui.label(egui::RichText::new("Remembered:").size(11.5).color(p.muted));
            for item in saved {
                let chip_text = format!(
                    "{} · {}",
                    item.path,
                    theme::abbreviate_address(&item.address)
                );
                let chip = ui.add(
                    egui::Button::new(
                        egui::RichText::new(chip_text)
                            .monospace()
                            .size(11.0)
                            .color(p.ink),
                    )
                    .fill(p.soft)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .corner_radius(6),
                );
                if chip.clicked() {
                    clicked = Some(&item.path);
                }
            }
        });
        let path = clicked?;
        self.full_path = true;
        self.path = path.as_str().into();
        self.request().ok()
    }

    fn show_section(&mut self, ui: &mut egui::Ui, copied: bool) -> Option<KeyRequest> {
        theme::section_with_trailing(ui, "Derived Accounts", |ui| {
            if self.mode == AccountsViewMode::Custom {
                if theme::secondary_compact(ui, "Back to 0–9").clicked() {
                    self.mode = AccountsViewMode::AllCached;
                    if matches!(self.feedback, Some(AccountFeedback::Validation(_))) {
                        self.feedback = None;
                    }
                }
            } else {
                let prev = self.curve;
                theme::segmented(
                    ui,
                    &[(Curve::Secp256k1, "Ethereum"), (Curve::Ed25519, "Solana")],
                    &mut self.curve,
                    72.0,
                );
                if self.curve != prev {
                    self.path = account_path(self.curve, 0).into();
                    self.feedback = None;
                }
            }
        });
        match self.mode {
            AccountsViewMode::Compact | AccountsViewMode::AllCached => {
                theme::group(ui, |ui| self.show_cached_rows(ui, copied)).inner
            }
            AccountsViewMode::Custom => {
                let form = theme::group(ui, |ui| self.show(ui, copied)).inner;
                let saved = self.show_saved_chips(ui);
                form.or(saved)
            }
        }
    }
}

impl WalletApp {
    fn remember_summary(&mut self, summary: WalletSummary) -> Result<()> {
        let stored = Catalog::for_group(&self.vault.group)
            .and_then(|catalog| catalog.upsert(summary.clone()));
        self.account_view.set_cached(summary.clone());
        if let Some(entry) = self.wallets.iter_mut().find(|e| e.name == summary.name) {
            *entry = summary;
        }
        stored
    }

    pub(super) fn copy_wallet_address(
        &mut self,
        request: &KeyRequest,
        label: &'static str,
    ) -> String {
        let cached = &self.account_view.cached;
        let mut warning = String::new();
        let address = if let Some(address) = self.vault.verified_address(request, cached) {
            address
        } else {
            self.prepare_authentication();
            let reason = format!(
                "copy an address for wallet \"{}\"\nCurve: {}\nPath: {}",
                request.name, request.curve, request.path
            );
            let context = macos::AuthContext::new(&reason, false);
            match self
                .vault
                .refresh_address(request, &self.account_view.cached, &context)
            {
                Ok((address, summary)) => {
                    if self.remember_summary(summary).is_err() {
                        warning = "The verified address could not be cached for next time.".into();
                    }
                    address
                }
                Err(error) => return format!("Address not copied ({error})."),
            }
        };
        if self.clipboard.copy(&address).is_err() {
            return "Unable to copy the address.".into();
        }
        self.copied = Some(label);
        self.account_view.copied = Some(address);
        warning
    }

    pub(super) fn derived_account(&mut self, ui: &mut egui::Ui) {
        let copied = self.copied == Some("Address") && self.clipboard.has_copy();
        if let Some(request) = self.account_view.show_section(ui, copied) {
            let message = self.copy_wallet_address(&request, "Address");
            self.account_view.feedback = Some(AccountFeedback::Copy(message));
        }
        let message = self.account_view.message();
        if !message.is_empty() {
            theme::footnote(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;

    const WALLET: &str = "public-test";

    fn custom_view() -> AccountView {
        let mut view = AccountView::default();
        view.set_cached(WalletSummary::named(WALLET.into()));
        view.mode = AccountsViewMode::Custom;
        view
    }

    fn indexed_summary(prefix: &str) -> WalletSummary {
        let accounts = |network: &str| {
            (0..3)
                .map(|i| format!("{prefix}{network}{i}"))
                .collect::<Vec<_>>()
        };
        let mut summary = WalletSummary::named(WALLET.into());
        summary.ethereum_accounts = accounts("eth");
        summary.solana_accounts = accounts("sol");
        summary.ethereum_address = summary.ethereum_accounts.first().cloned();
        summary.solana_address = summary.solana_accounts.first().cloned();
        summary
    }

    fn click(view: &mut AccountView, label: &str) -> (egui::FullOutput, Option<KeyRequest>) {
        let ctx = test_ui::context();
        let screen = || test_ui::screen(560.0, 600.0);
        let output = test_ui::panel(&ctx, screen(), |ui| {
            assert!(view.show_section(ui, false).is_none());
        });
        let mut input = screen();
        test_ui::click(&mut input, test_ui::text_rect(&output, label).center());
        let mut action = None;
        test_ui::panel(&ctx, input, |ui| action = view.show_section(ui, false));
        (output, action)
    }

    fn navigate(view: &mut AccountView, label: &str) {
        assert!(click(view, label).1.is_none(), "unexpected copy on {label}");
    }

    fn assert_address(output: &egui::FullOutput, expected: Option<&str>) {
        // Only inspect the Address row. Remembered chips can show the same address.
        let mut labels = test_ui::labels(output).filter(|text| !text.is_empty());
        assert!(labels.any(|text| text == "Address"));
        if let Some(address) = expected {
            assert_eq!(labels.next(), Some(address));
        }
        assert_eq!(labels.next(), Some("Copy"));
    }

    fn assert_copy(action: Option<KeyRequest>, wallet: &str, curve: Curve, path: &str) {
        let request = action.expect("copy request");
        assert_eq!(request.name, wallet);
        assert_eq!(request.curve, curve);
        assert_eq!(request.path, path);
    }

    fn assert_snippets(view: &AccountView, wallet: &str, curve: &str, field: &str, value: &str) {
        let selection = view.selection().unwrap();
        assert!(selection.snippet(Sdk::Node).contains(&format!(
            "name: '{wallet}',\n  curve: '{curve}',\n  {field}: {value},"
        )));
        assert!(selection.snippet(Sdk::Python).ends_with(&format!(
            "name=\"{wallet}\", curve=\"{curve}\", {field}={value})"
        )));
    }

    fn assert_preview(view: &mut AccountView, address: Option<&str>, curve: Curve, path: &str) {
        let (output, action) = click(view, "Copy");
        assert_address(&output, address);
        assert_copy(action, WALLET, curve, path);
    }

    fn edit_and_copy(
        view: &mut AccountView,
        field_text: &str,
        typed: &str,
    ) -> (egui::FullOutput, Option<KeyRequest>) {
        edit_with_events(view, field_text, vec![egui::Event::Text(typed.into())])
    }

    fn edit_with_events(
        view: &mut AccountView,
        field_text: &str,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<KeyRequest>) {
        let ctx = test_ui::context();
        let screen = || test_ui::screen(560.0, 300.0);
        let mut draw = |input| {
            let mut action = None;
            let output = test_ui::panel(&ctx, input, |ui| {
                action = view.show(ui, false);
            });
            (output, action)
        };

        let (initial, _) = draw(screen());
        let mut focus = screen();
        test_ui::click(
            &mut focus,
            test_ui::text_rect(&initial, field_text).right_center(),
        );
        draw(focus);
        let mut edit = screen();
        edit.events = events;
        let (edited, _) = draw(edit);
        let mut copy = screen();
        test_ui::click(&mut copy, test_ui::text_rect(&edited, "Copy").center());
        let (_, action) = draw(copy);
        (edited, action)
    }

    #[test]
    fn partial_corrections_cannot_copy_or_generate_snippets_for_a_shorter_account() {
        use egui::{Event, Key, Modifiers};
        let path = format!("m{}/10'", "/0'".repeat(41));
        for (full_path, valid, expected) in [
            (false, "2147483647", "m/44'/60'/0'/0/2147483647"),
            (true, path.as_str(), path.as_str()),
        ] {
            for corrected in [false, true] {
                let mut view = custom_view();
                view.full_path = full_path;
                let field = if full_path {
                    view.curve = Curve::Ed25519;
                    view.path = crate::model::SOL_DERIVATION_PATH.into();
                    crate::model::SOL_DERIVATION_PATH
                } else {
                    "0"
                };
                let mut events = vec![
                    test_ui::key_event(Key::A, Modifiers::COMMAND),
                    Event::Paste(format!("{valid}89")),
                    test_ui::key_event(Key::Backspace, Modifiers::NONE),
                ];
                if corrected {
                    events.push(test_ui::key_event(Key::Backspace, Modifiers::NONE));
                }
                let (_, action) = edit_with_events(&mut view, field, events);
                assert_eq!(
                    action.as_ref().map(|r| r.path.as_str()),
                    corrected.then_some(expected)
                );
                assert_eq!(view.selection().is_ok(), corrected);
            }
        }
    }

    #[test]
    fn tab_sequence_validates_the_returned_index() {
        use egui::{Event, Key, Modifiers};
        let mut view = custom_view();
        view.index = "1".into();
        let back = || test_ui::key_event(Key::Tab, Modifiers::SHIFT);
        let forward = || test_ui::key_event(Key::Tab, Modifiers::NONE);
        let (_, action) = edit_with_events(
            &mut view,
            "1",
            vec![
                back(),
                back(),
                forward(),
                forward(),
                test_ui::key_event(Key::A, Modifiers::COMMAND),
                Event::Text("x".into()),
            ],
        );
        assert_eq!(view.index.complete(), Ok("x"));
        assert!(action.is_none());
    }

    #[test]
    fn pasted_index_cannot_be_truncated_to_another_account() {
        for (text, valid) in [
            ("2147483647", true),
            ("2147483648", false),
            ("21474836470", false),
            ("000000000012345", false),
        ] {
            let mut view = custom_view();
            let select_all = test_ui::key_event(egui::Key::A, egui::Modifiers::COMMAND);
            let (_, action) = edit_with_events(
                &mut view,
                "0",
                vec![select_all, egui::Event::Paste(text.into())],
            );
            assert_eq!(
                action.is_some(),
                valid,
                "{text} became {}",
                view.index.complete().unwrap()
            );
            assert_eq!(view.selection().is_ok(), valid);
            if let Some(request) = action {
                assert_eq!(request.path, "m/44'/60'/0'/0/2147483647");
            }
        }
    }

    #[test]
    fn index_edit_updates_preview_address_and_copy_request_together() {
        let mut view = custom_view();
        view.set_cached(indexed_summary(""));
        let (edited, action) = edit_and_copy(&mut view, "0", "1");
        let path = "m/44'/60'/0'/0/1";
        test_ui::text_rect(&edited, path);
        assert_address(&edited, Some("eth1"));
        assert_copy(action, WALLET, Curve::Secp256k1, path);
        assert_snippets(&view, WALLET, "secp256k1", "index", "1");
    }

    #[test]
    fn invalid_custom_path_hides_cached_address_and_blocks_copy() {
        let mut view = custom_view();
        view.curve = Curve::Ed25519;
        view.full_path = true;
        view.path = crate::model::SOL_DERIVATION_PATH.into();
        view.cached.ethereum_address = Some("eth0".into());
        view.cached.solana_address = Some("cached".into());
        assert_preview(
            &mut view,
            Some("cached"),
            Curve::Ed25519,
            "m/44'/501'/0'/0'",
        );

        let (edited, action) = edit_and_copy(&mut view, crate::model::SOL_DERIVATION_PATH, "x");
        assert_address(&edited, None);
        assert!(action.is_none());
        assert!(view.message().contains("valid derivation path"));
        assert!(view.selection().is_err());
    }

    #[test]
    fn back_to_accounts_dismisses_custom_validation_but_keeps_the_draft() {
        for (full_path, draft) in [(true, "m/x"), (false, "x")] {
            let mut view = custom_view();
            view.full_path = full_path;
            if full_path {
                view.set_cached(indexed_summary(""));
                view.path = draft.into();
            } else {
                view.index = draft.into();
            }
            navigate(&mut view, "Copy");
            assert_ne!(view.message(), "");

            navigate(&mut view, "Back to 0–9");
            assert!(view.selection().is_ok());
            assert_eq!(view.message(), "");

            navigate(&mut view, "Custom Derivation Path…");
            let (output, action) = click(&mut view, "Copy");
            test_ui::text_rect(&output, draft);
            assert!(action.is_none());
        }
    }

    #[test]
    fn back_to_accounts_keeps_copy_feedback() {
        let mut view = custom_view();
        let warning = "The verified address could not be cached for next time.";
        view.feedback = Some(AccountFeedback::Copy(warning.into()));
        navigate(&mut view, "Back to 0–9");
        assert_eq!(view.mode, AccountsViewMode::AllCached);
        assert_eq!(view.message(), warning);
    }

    #[test]
    fn switching_path_mode_finishes_the_index_edit_without_replacing_the_path() {
        let ctx = test_ui::context();
        let mut view = custom_view();
        let screen = || test_ui::screen(560.0, 300.0);
        let draw = |view: &mut AccountView, input| {
            test_ui::panel(&ctx, input, |ui| {
                view.inputs(ui);
            })
        };
        let out = draw(&mut view, screen());
        let field = test_ui::text_rect(&out, "0").right_center();
        let checkbox = egui::pos2(field.x, test_ui::text_rect(&out, "Custom path").center().y);
        let mut focus = screen();
        test_ui::click(&mut focus, field);
        draw(&mut view, focus);
        let mut edit = screen();
        edit.events.extend([
            test_ui::key_event(egui::Key::A, egui::Modifiers::COMMAND),
            egui::Event::Paste("44".into()),
        ]);
        test_ui::click(&mut edit, checkbox);
        draw(&mut view, edit);
        assert!(view.full_path);
        assert_eq!(view.request().unwrap().path, ETH_DERIVATION_PATH);
        draw(&mut view, screen());
        let mut back = screen();
        test_ui::click(&mut back, checkbox);
        draw(&mut view, back);
        assert!(!view.full_path);
        assert_eq!(view.request().unwrap().path, "m/44'/60'/0'/0/44");
    }

    #[test]
    fn editing_index_switching_network_or_toggling_path_clears_copy_error() {
        let ctx = test_ui::context();
        let mut view = custom_view();
        view.index = "x".into();
        let screen = || test_ui::screen(560.0, 300.0);
        let draw = |view: &mut AccountView, input| {
            test_ui::panel(&ctx, input, |ui| {
                assert!(view.show(ui, false).is_none());
            })
        };
        let initial = draw(&mut view, screen());
        let copy = test_ui::text_rect(&initial, "Copy").center();
        let field = test_ui::text_rect(&initial, "x").right_center();
        let solana = test_ui::text_rect(&initial, "Solana").center();
        // The checkbox shares the input column with the index field.
        let checkbox = egui::pos2(
            field.x,
            test_ui::text_rect(&initial, "Custom path").center().y,
        );
        for target in [field, solana, checkbox] {
            let mut submit = screen();
            test_ui::click(&mut submit, copy);
            draw(&mut view, submit);
            assert!(view.message().contains("whole-number index"));

            let mut input = screen();
            test_ui::click(&mut input, target);
            draw(&mut view, input);
            if target == field {
                assert_ne!(view.message(), "");
                let mut edit = screen();
                test_ui::press(&mut edit, egui::Key::Backspace);
                draw(&mut view, edit);
                assert_eq!(view.index.complete().unwrap(), "");
                assert!(view.selection().is_err());
            }
            assert_eq!(view.message(), "");
        }
        assert_eq!(view.curve, Curve::Ed25519);
        assert!(view.full_path);
    }

    #[test]
    fn editing_account_index_keeps_the_address_row_in_place() {
        let ctx = test_ui::context();
        let mut view = custom_view();
        let mut positions = Vec::new();
        for index in ["0", "", "2147483648", "2147483647", "2"] {
            view.index = index.into();
            let output = test_ui::panel(&ctx, test_ui::screen(420.0, 300.0), |ui| {
                assert!(view.show(ui, false).is_none());
            });
            positions.push(test_ui::text_rect(&output, "Address").top());
        }
        assert!(
            positions.iter().all(|y| (y - positions[0]).abs() < 0.5),
            "{positions:?}"
        );
    }

    #[test]
    fn form_captions_share_one_column_at_every_width() {
        for width in [400.0, 560.0] {
            let ctx = test_ui::context();
            let mut view = custom_view();
            let mut bounds = egui::Rect::NOTHING;
            let output = test_ui::panel(&ctx, test_ui::screen(width, 400.0), |ui| {
                bounds = ui.max_rect();
                let card = theme::group(ui, |ui| {
                    assert!(view.show(ui, false).is_none());
                });
                assert!(bounds.contains_rect(card.response.rect), "{width}");
            });
            let network = test_ui::text_rect(&output, "Network").left();
            for label in ["Custom path", "Account index", "Address"] {
                let x = test_ui::text_rect(&output, label).left();
                assert!(
                    (x - network).abs() < 1.0,
                    "{label} at {x}, Network at {network}"
                );
            }
        }
    }

    #[test]
    fn address_row_keeps_its_height_once_derived() {
        let ctx = test_ui::context();
        let mut view = custom_view();
        let mut heights = Vec::new();
        for (address, copied) in [
            (None, false),
            (Some("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266"), false),
            (Some("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266"), true),
        ] {
            view.cached.ethereum_address = address.map(Into::into);
            view.cached.solana_address = address.map(|_| "sol0".into());
            view.copied = address.filter(|_| copied).map(Into::into);
            test_ui::panel(&ctx, test_ui::screen(600.0, 400.0), |ui| {
                let card = theme::group(ui, |ui| {
                    assert!(view.show(ui, copied).is_none());
                });
                heights.push(card.response.rect.height());
            });
        }
        assert!(
            heights.iter().all(|h| (h - heights[0]).abs() < 1.0),
            "{heights:?}"
        );
    }

    #[test]
    fn uncached_indices_and_nonstandard_paths_leave_the_preview_blank() {
        let mut view = custom_view();
        view.curve = Curve::Ed25519;
        view.set_cached(indexed_summary(""));
        assert_preview(&mut view, Some("sol0"), Curve::Ed25519, "m/44'/501'/0'/0'");
        view.index = "10".into();
        assert_preview(&mut view, None, Curve::Ed25519, "m/44'/501'/10'/0'");
        view.full_path = true;
        view.path = "m/44'/501'/0'/1'".into();
        assert_preview(&mut view, None, Curve::Ed25519, "m/44'/501'/0'/1'");
        view.set_cached(WalletSummary::named(WALLET.into()));
        view.full_path = false;
        view.index = "0".into();
        assert_preview(&mut view, None, Curve::Ed25519, "m/44'/501'/0'/0'");
    }

    #[test]
    fn account_indices_and_custom_paths_use_the_selected_curve() {
        let mut view = custom_view();
        for (curve, path) in [
            (Curve::Secp256k1, "m/44'/60'/0'/0/2"),
            (Curve::Ed25519, "m/44'/501'/2'/0'"),
        ] {
            view.curve = curve;
            view.index = "2".into();
            assert_eq!(view.request().unwrap().path, path);
            view.index = "2147483647".into();
            assert!(view.request().is_ok());
            for invalid in ["", "-1", "+1", "1.5", " 2", "2147483648", "4294967296"] {
                view.index = invalid.into();
                assert!(view.request().is_err());
            }
            view.full_path = true;
            view.path = path.into();
            assert_eq!(view.request().unwrap().path, path);
            view.path = "m/44'/501'/2'/0".into();
            assert!(view.request().is_err());
            view.full_path = false;
        }
    }

    #[test]
    fn replacing_or_clearing_the_same_wallet_updates_the_remembered_preview() {
        let mut view = custom_view();
        view.index = "12".into();
        let path = "m/44'/60'/0'/0/12";
        let refreshed = |prefix: &str| {
            let mut summary = indexed_summary(prefix);
            summary.remember(Curve::Secp256k1, path, &format!("{prefix}eth12"));
            summary
        };
        for (summary, address) in [
            (refreshed("old"), Some("oldeth12")),
            (refreshed("new"), Some("neweth12")),
            (WalletSummary::named(WALLET.into()), None),
        ] {
            view.set_cached(summary);
            assert_preview(&mut view, address, Curve::Secp256k1, path);
            assert_snippets(&view, WALLET, "secp256k1", "index", "12");
        }
    }

    #[test]
    fn switching_wallets_clears_the_previous_address_and_inputs() {
        let mut view = custom_view();
        view.set_cached(indexed_summary(""));
        assert_preview(
            &mut view,
            Some("eth0"),
            Curve::Secp256k1,
            "m/44'/60'/0'/0/0",
        );
        view.index = "2".into();
        assert_preview(
            &mut view,
            Some("eth2"),
            Curve::Secp256k1,
            "m/44'/60'/0'/0/2",
        );
        view.feedback = Some(AccountFeedback::Copy("Address copied.".into()));
        view.set_cached(WalletSummary::named("second".into()));
        assert_eq!(view.message(), "");
        navigate(&mut view, "Custom Derivation Path…");
        let (output, action) = click(&mut view, "Copy");
        assert_address(&output, None);
        assert_copy(action, "second", Curve::Secp256k1, "m/44'/60'/0'/0/0");
    }

    #[test]
    fn copy_and_snippets_follow_cached_rows_network_and_remembered_paths() {
        let mut view = AccountView::default();
        let mut summary = indexed_summary("");
        // Even a standard Ethereum path stays explicit when selected from Remembered.
        let remembered = "m/44'/60'/0'/0/12";
        summary.remember(Curve::Secp256k1, remembered, "eth12");
        let change = "m/44'/60'/0'/1/7";
        summary.remember(Curve::Secp256k1, change, "change7");
        view.set_cached(summary);

        let copy = |view: &mut AccountView, label: &str, curve, path: &str| {
            assert_copy(click(view, label).1, WALLET, curve, path);
        };
        copy(&mut view, "Account 2", Curve::Secp256k1, "m/44'/60'/0'/0/2");
        assert_snippets(&view, WALLET, "secp256k1", "index", "2");

        navigate(&mut view, "Solana");
        assert_snippets(&view, WALLET, "ed25519", "path", "\"m/44'/501'/2'/0'\"");
        navigate(&mut view, "Show Accounts 0–9 or Custom Path…");
        navigate(&mut view, "Custom Derivation Path…");
        copy(&mut view, "sol2", Curve::Ed25519, "m/44'/501'/2'/0'");
        assert_snippets(&view, WALLET, "ed25519", "path", "\"m/44'/501'/2'/0'\"");

        navigate(&mut view, "Ethereum");
        assert_snippets(&view, WALLET, "secp256k1", "index", "2");
        copy(
            &mut view,
            &format!("{remembered} · eth12"),
            Curve::Secp256k1,
            remembered,
        );
        assert_snippets(&view, WALLET, "secp256k1", "path", "\"m/44'/60'/0'/0/12\"");
        copy(&mut view, "eth12", Curve::Secp256k1, remembered);
        copy(
            &mut view,
            &format!("{change} · change7"),
            Curve::Secp256k1,
            change,
        );
        assert_snippets(&view, WALLET, "secp256k1", "path", "\"m/44'/60'/0'/1/7\"");
        navigate(&mut view, "Back to 0–9");
        assert_snippets(&view, WALLET, "secp256k1", "index", "2");

        view.set_cached(WalletSummary::named("other".into()));
        assert_snippets(&view, "other", "secp256k1", "index", "0");
    }

    #[test]
    fn legacy_defaults_preview_only_at_index_zero() {
        let mut view = AccountView::default();
        view.set_cached(WalletSummary::named(WALLET.into()));
        view.cached.ethereum_address = Some("eth0".into());
        view.cached.solana_address = Some("sol0".into());
        navigate(&mut view, "Custom Derivation Path…");
        assert_preview(
            &mut view,
            Some("eth0"),
            Curve::Secp256k1,
            "m/44'/60'/0'/0/0",
        );
        navigate(&mut view, "Solana");
        assert_preview(&mut view, Some("sol0"), Curve::Ed25519, "m/44'/501'/0'/0'");
        view.index = "1".into();
        assert_preview(&mut view, None, Curve::Ed25519, "m/44'/501'/1'/0'");
    }
}
