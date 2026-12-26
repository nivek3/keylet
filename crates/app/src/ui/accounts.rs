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

struct AccountSelection {
    request: KeyRequest,
    // Only indexed Ethereum selections can use the SDK shorthand.
    sdk_index: Option<u32>,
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
    message: String,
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
            message: String::new(),
        }
    }
}

impl AccountView {
    pub(super) fn copied_address(&self) -> Option<&str> {
        self.copied.as_deref()
    }

    pub(super) fn set_cached(&mut self, entry: WalletSummary) {
        if self.cached.name != entry.name {
            *self = Self::default();
        }
        self.cached = entry;
    }

    #[cfg(test)]
    fn known_address(&self) -> Option<&str> {
        let request = self.request().ok()?;
        self.cached.cached_account(request.curve, &request.path)
    }

    fn selection(&self) -> Result<AccountSelection> {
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
                self.message.clear();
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
        self.message.clear();
        if request.is_none() {
            self.message = if self.full_path {
                "Enter a valid derivation path. End each hardened index with ' or h. Solana requires all indices to be hardened."
            } else {
                "Enter a whole-number index from 0 to 2147483647."
            }
            .into();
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
                    self.message.clear();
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

    pub(super) fn can_snippet(&self) -> bool {
        self.selection().is_ok()
    }

    pub(super) fn snippet(&self, sdk: Sdk) -> Option<String> {
        let selection = self.selection().ok()?;
        let KeyRequest {
            name: wallet,
            curve,
            path,
        } = selection.request;
        let (field, value) = match selection.sdk_index {
            Some(index) => ("index", index.to_string()),
            None => ("path", format!("\"{path}\"")),
        };
        Some(match sdk {
            Sdk::Node => format!(
                "import {{ getKeyPair }} from 'keylet';\nconst {{ privateKey }} = await getKeyPair({{\n  name: '{wallet}',\n  curve: '{curve}',\n  {field}: {value},\n}});"
            ),
            Sdk::Python => format!(
                "from keylet import get_key_pair\npair = get_key_pair(name=\"{wallet}\", curve=\"{curve}\", {field}={value})"
            ),
        })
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
            self.account_view.message = self.copy_wallet_address(&request, "Address");
        }
        if !self.account_view.message.is_empty() {
            theme::footnote(ui, &self.account_view.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{StoredWallet, derive};
    use crate::test_ui;

    fn custom_view() -> AccountView {
        let mut view = AccountView::default();
        view.set_cached(WalletSummary::named("public-test".into()));
        view.mode = AccountsViewMode::Custom;
        view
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
                assert_eq!(view.snippet(Sdk::Node).is_some(), corrected);
                assert_eq!(view.snippet(Sdk::Python).is_some(), corrected);
            }
        }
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
            assert_eq!(view.can_snippet(), valid);
            assert_eq!(view.snippet(Sdk::Node).is_some(), valid);
            assert_eq!(view.snippet(Sdk::Python).is_some(), valid);
            if let Some(request) = action {
                assert_eq!(request.path, "m/44'/60'/0'/0/2147483647");
            }
        }
    }

    #[test]
    fn index_edit_updates_preview_address_and_copy_request_together() {
        let mut view = custom_view();
        view.cached.ethereum_accounts = vec!["first".into(), "second".into()];
        let (edited, action) = edit_and_copy(&mut view, "0", "1");
        let path = "m/44'/60'/0'/0/1";
        test_ui::text_rect(&edited, path);
        test_ui::text_rect(&edited, "second");
        assert_eq!(action.expect("copy request").path, path);
        assert!(view.snippet(Sdk::Node).unwrap().contains("index: 1,"));
        assert!(view.snippet(Sdk::Python).unwrap().ends_with("index=1)"));
    }

    #[test]
    fn invalid_custom_path_hides_cached_address_and_blocks_copy() {
        let mut view = custom_view();
        view.curve = Curve::Ed25519;
        view.full_path = true;
        view.path = crate::model::SOL_DERIVATION_PATH.into();
        view.cached.solana_address = Some("cached".into());
        assert_eq!(view.known_address(), Some("cached"));

        let (edited, action) = edit_and_copy(&mut view, crate::model::SOL_DERIVATION_PATH, "x");
        assert!(!edited.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(text) if text.galley.text() == "cached"
        )));
        assert!(action.is_none());
        assert!(view.message.contains("valid derivation path"));
        assert!(!view.can_snippet());
        assert!(view.snippet(Sdk::Node).is_none());
        assert!(view.snippet(Sdk::Python).is_none());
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
            assert!(view.message.contains("whole-number index"));

            let mut input = screen();
            test_ui::click(&mut input, target);
            draw(&mut view, input);
            if target == field {
                assert_ne!(view.message, "");
                let mut edit = screen();
                test_ui::press(&mut edit, egui::Key::Backspace);
                draw(&mut view, edit);
                assert_eq!(view.index.complete().unwrap(), "");
                assert!(!view.can_snippet());
                assert!(view.snippet(Sdk::Node).is_none());
                assert!(view.snippet(Sdk::Python).is_none());
            }
            assert_eq!(view.message, "");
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
    fn cached_and_derived_accounts_match_public_vectors_and_mask_unknown_addresses() {
        let wallet = StoredWallet {
            version: 1,
            mnemonic: "test test test test test test test test test test test junk".into(),
            passphrase: String::new(),
        };
        let summary = WalletSummary::from_wallet("public-test", &wallet, &[]).unwrap();
        let mut view = custom_view();
        view.set_cached(summary.clone());
        assert_eq!(
            (view.curve, view.index.complete().unwrap()),
            (Curve::Secp256k1, "0")
        );
        for (curve, index, expected) in [
            (
                Curve::Secp256k1,
                "0",
                "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266",
            ),
            (
                Curve::Secp256k1,
                "2",
                "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc",
            ),
            (
                Curve::Ed25519,
                "0",
                "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96",
            ),
        ] {
            view.curve = curve;
            view.index = index.into();
            assert_eq!(view.known_address(), Some(expected));
            let key = derive(&wallet, &view.request().unwrap(), None).unwrap();
            assert_eq!(key.address, expected);
        }
        view.curve = Curve::Ed25519;
        // Beyond the cached range or off the standard path, the key must be read.
        view.index = (crate::model::CACHED_ACCOUNTS).to_string().into();
        assert!(view.known_address().is_none());
        view.full_path = true;
        view.path = "m/44'/501'/0'/1'".into();
        assert!(view.known_address().is_none());
        // Wallets without any cached address stay unknown.
        view.set_cached(WalletSummary::named("public-test".into()));
        view.full_path = false;
        view.index = "0".into();
        assert!(view.known_address().is_none());
        // Wallets saved before the index cache still know index 0 from their defaults.
        let mut legacy = summary;
        legacy.ethereum_accounts.clear();
        legacy.solana_accounts.clear();
        view.set_cached(legacy.clone());
        view.curve = Curve::Secp256k1;
        assert_eq!(view.known_address(), legacy.ethereum_address.as_deref());
        view.curve = Curve::Ed25519;
        assert_eq!(view.known_address(), legacy.solana_address.as_deref());
        view.index = "1".into();
        assert!(view.known_address().is_none());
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
    fn a_changed_cache_replaces_the_derived_address() {
        let stored = |mnemonic: &str| StoredWallet {
            version: 1,
            mnemonic: mnemonic.into(),
            passphrase: String::new(),
        };
        let old = stored("test test test test test test test test test test test junk");
        let new = stored(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        );
        let mut view = custom_view();
        view.index = "12".into();
        let request = view.request().unwrap();
        let old_address = derive(&old, &request, None).unwrap().address;
        let mut summary = WalletSummary::from_wallet("public-test", &old, &[]).unwrap();
        summary.remember(request.curve, &request.path, &old_address);
        view.set_cached(summary.clone());
        assert_eq!(view.known_address(), Some(old_address.as_str()));
        // The wallet is replaced under the same name and Sync re-derives the cache.
        let synced =
            WalletSummary::from_wallet("public-test", &new, &summary.saved_accounts).unwrap();
        view.set_cached(synced);
        let new_address = derive(&new, &request, None).unwrap().address;
        assert_ne!(new_address, old_address);
        assert_eq!(view.known_address(), Some(new_address.as_str()));
    }

    #[test]
    fn switching_wallets_clears_the_previous_address_and_inputs() {
        let mut view = AccountView::default();
        view.set_cached(WalletSummary::named("first".into()));
        view.index = "2".into();
        view.cached.ethereum_address = Some("previous address".into());
        view.message = "Address copied.".into();
        view.set_cached(WalletSummary::named("second".into()));
        assert_eq!(view.request().unwrap().name, "second");
        assert_eq!(view.index.complete().unwrap(), "0");
        assert!(view.known_address().is_none());
        assert_eq!(view.message, "");
    }

    #[test]
    fn copy_and_snippets_follow_cached_rows_network_and_remembered_paths() {
        let mut view = AccountView::default();
        let mut summary = WalletSummary::named("public-test".into());
        summary.ethereum_accounts = vec!["eth0".into(), "eth1".into(), "eth2".into()];
        summary.solana_accounts = vec!["sol0".into(), "sol1".into(), "sol2".into()];
        // Even a standard Ethereum path stays explicit when selected from Remembered.
        let remembered = "m/44'/60'/0'/0/12";
        summary.remember(Curve::Secp256k1, remembered, "eth12");
        let change = "m/44'/60'/0'/1/7";
        summary.remember(Curve::Secp256k1, change, "change7");
        view.set_cached(summary);

        let ctx = test_ui::context();
        let click = |view: &mut AccountView, label: &str| {
            let screen = || test_ui::screen(560.0, 600.0);
            let output = test_ui::panel(&ctx, screen(), |ui| {
                assert!(view.show_section(ui, false).is_none());
            });
            let mut input = screen();
            test_ui::click(&mut input, test_ui::text_rect(&output, label).center());
            let mut action = None;
            test_ui::panel(&ctx, input, |ui| action = view.show_section(ui, false));
            action
        };
        let snippets = |view: &AccountView, curve: &str, field: &str, value: &str| {
            assert!(view.can_snippet());
            let wallet = &view.cached.name;
            assert!(view.snippet(Sdk::Node).unwrap().contains(&format!(
                "name: '{wallet}',\n  curve: '{curve}',\n  {field}: {value},"
            )));
            assert!(view.snippet(Sdk::Python).unwrap().ends_with(&format!(
                "name=\"{wallet}\", curve=\"{curve}\", {field}={value})"
            )));
        };
        let copy = |view: &mut AccountView, label: &str, curve, path: &str| {
            let request = click(view, label).expect("copy request");
            assert_eq!(request.name, "public-test");
            assert_eq!(request.curve, curve);
            assert_eq!(request.path, path);
        };
        copy(&mut view, "Account 2", Curve::Secp256k1, "m/44'/60'/0'/0/2");
        snippets(&view, "secp256k1", "index", "2");

        assert!(click(&mut view, "Solana").is_none());
        snippets(&view, "ed25519", "path", "\"m/44'/501'/2'/0'\"");
        assert!(click(&mut view, "Show Accounts 0–9 or Custom Path…").is_none());
        assert!(click(&mut view, "Custom Derivation Path…").is_none());
        copy(&mut view, "sol2", Curve::Ed25519, "m/44'/501'/2'/0'");
        snippets(&view, "ed25519", "path", "\"m/44'/501'/2'/0'\"");

        assert!(click(&mut view, "Ethereum").is_none());
        snippets(&view, "secp256k1", "index", "2");
        copy(
            &mut view,
            &format!("{remembered} · eth12"),
            Curve::Secp256k1,
            remembered,
        );
        snippets(&view, "secp256k1", "path", "\"m/44'/60'/0'/0/12\"");
        copy(&mut view, "eth12", Curve::Secp256k1, remembered);
        copy(
            &mut view,
            &format!("{change} · change7"),
            Curve::Secp256k1,
            change,
        );
        snippets(&view, "secp256k1", "path", "\"m/44'/60'/0'/1/7\"");
        assert!(click(&mut view, "Back to 0–9").is_none());
        snippets(&view, "secp256k1", "index", "2");

        view.set_cached(WalletSummary::named("other".into()));
        snippets(&view, "secp256k1", "index", "0");
    }

    #[test]
    fn legacy_cache_exposes_custom_path() {
        let mut legacy = AccountView::default();
        legacy.set_cached(WalletSummary::named("public-test".into()));
        legacy.cached.ethereum_address = Some("0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266".into());
        let ctx = test_ui::context();
        let output = test_ui::panel(&ctx, test_ui::screen(560.0, 240.0), |ui| {
            theme::group(ui, |ui| legacy.show_cached_rows(ui, false));
        });
        let disclosure = test_ui::text_rect(&output, "Custom Derivation Path…");
        let mut click = test_ui::screen(560.0, 240.0);
        test_ui::click(&mut click, disclosure.center());
        test_ui::panel(&ctx, click, |ui| {
            theme::group(ui, |ui| legacy.show_cached_rows(ui, false));
        });
        assert_eq!(legacy.mode, AccountsViewMode::Custom);
    }
}
