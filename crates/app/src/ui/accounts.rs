use super::{WalletApp, curve_selector, setup::path_label};
use crate::catalog::Catalog;
use crate::{
    macos,
    model::{Curve, ETH_DERIVATION_PATH, KeyRequest, Result, WalletError, WalletSummary},
    theme,
};
use eframe::egui;

pub(super) struct AccountView {
    wallet: String,
    curve: Curve,
    full_path: bool,
    index: String,
    path: String,
    /// Public addresses cached for this wallet's first account indices.
    cached: WalletSummary,
    /// The address most recently copied from this row.
    copied: Option<String>,
    message: String,
}

impl Default for AccountView {
    fn default() -> Self {
        Self {
            wallet: String::new(),
            curve: Curve::Secp256k1,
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

    pub(super) fn select_wallet(&mut self, name: &str) {
        if self.wallet != name {
            *self = Self {
                wallet: name.into(),
                ..Self::default()
            };
        }
    }

    pub(super) fn set_cached(&mut self, entry: &WalletSummary) {
        if self.cached != *entry {
            self.cached = entry.clone();
        }
    }

    #[cfg(test)]
    fn known_address(&self) -> Option<&str> {
        let request = self.request().ok()?;
        self.cached.cached_account(request.curve, &request.path)
    }

    fn request(&self) -> Result<KeyRequest> {
        let path = if self.full_path {
            self.path.clone()
        } else {
            if self.index.is_empty() || !self.index.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(WalletError::Input);
            }
            let index = self.index.parse::<u32>().map_err(|_| WalletError::Input)?;
            if index >= 0x8000_0000 {
                return Err(WalletError::Input);
            }
            crate::model::account_path(self.curve, index)
        };
        let request = KeyRequest {
            name: self.wallet.clone(),
            curve: self.curve,
            path,
        };
        request.validate()?;
        Ok(request)
    }

    /// Resolve the request after editing so the preview and copy action agree.
    fn inputs(&mut self, ui: &mut egui::Ui) -> Option<KeyRequest> {
        let network = theme::form_row(ui, "Network", |ui| {
            curve_selector(ui, &mut self.curve, &mut self.path)
        });
        theme::group_separator(ui);
        let mode = theme::form_row(ui, "Custom path", |ui| {
            ui.checkbox(&mut self.full_path, "")
                .on_hover_text("Enter a full derivation path instead of an account index")
        });
        theme::group_separator(ui);
        let label = if self.full_path {
            path_label(self.curve)
        } else {
            "Account index"
        };
        let request = theme::form_row(ui, label, |ui| {
            let field = if self.full_path {
                theme::text_field(ui, &mut self.path, 128, f32::INFINITY)
            } else {
                theme::text_field(ui, &mut self.index, 10, 96.0)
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
                ui.add(
                    egui::Label::new(egui::RichText::new(text).monospace().color(theme::MUTED))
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
}

impl WalletApp {
    fn remember_summary(&mut self, summary: WalletSummary) -> Result<()> {
        let stored = Catalog::for_group(&self.vault.group)
            .and_then(|catalog| catalog.upsert(summary.clone()));
        self.account_view.set_cached(&summary);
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
        let action = theme::group(ui, |ui| self.account_view.show(ui, copied)).inner;
        if let Some(request) = action {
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

    fn account_view() -> AccountView {
        let mut view = AccountView::default();
        view.select_wallet("public-test");
        view
    }

    fn edit_and_copy(
        view: &mut AccountView,
        field_text: &str,
        typed: &str,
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
        edit.events.push(egui::Event::Text(typed.into()));
        let (edited, _) = draw(edit);
        let mut copy = screen();
        test_ui::click(&mut copy, test_ui::text_rect(&edited, "Copy").center());
        let (_, action) = draw(copy);
        (edited, action)
    }

    #[test]
    fn index_edit_updates_preview_address_and_copy_request_together() {
        let mut view = account_view();
        view.cached.ethereum_accounts = vec!["first".into(), "second".into()];
        let (edited, action) = edit_and_copy(&mut view, "0", "1");
        let path = "m/44'/60'/0'/0/1";
        test_ui::text_rect(&edited, path);
        test_ui::text_rect(&edited, "second");
        assert_eq!(action.expect("copy request").path, path);
    }

    #[test]
    fn invalid_custom_path_hides_cached_address_and_blocks_copy() {
        let mut view = account_view();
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
    }

    #[test]
    fn editing_index_switching_network_or_toggling_path_clears_copy_error() {
        let ctx = test_ui::context();
        let mut view = account_view();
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
                assert!(!view.message.is_empty());
                let mut edit = screen();
                test_ui::press(&mut edit, egui::Key::Backspace);
                draw(&mut view, edit);
                assert!(view.index.is_empty());
            }
            assert!(view.message.is_empty());
        }
        assert_eq!(view.curve, Curve::Ed25519);
        assert!(view.full_path);
    }

    #[test]
    fn editing_account_index_keeps_the_address_row_in_place() {
        let ctx = test_ui::context();
        let mut view = account_view();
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
            let mut view = account_view();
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
        let mut view = account_view();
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
    fn cached_accounts_show_without_authentication_and_fall_back_to_the_mask() {
        let wallet = StoredWallet {
            version: 1,
            mnemonic: "test test test test test test test test test test test junk".into(),
            passphrase: String::new(),
        };
        let summary = WalletSummary::from_wallet("public-test", &wallet, &[]).unwrap();
        let mut view = account_view();
        view.set_cached(&summary);
        view.index = "2".into();
        assert_eq!(
            view.known_address(),
            Some("0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc")
        );
        view.curve = Curve::Ed25519;
        view.index = "0".into();
        assert_eq!(
            view.known_address(),
            Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96")
        );
        // Beyond the cached range or off the standard path, the key must be read.
        view.index = (crate::model::CACHED_ACCOUNTS).to_string();
        assert!(view.known_address().is_none());
        view.full_path = true;
        view.path = "m/44'/501'/0'/1'".into();
        assert!(view.known_address().is_none());
        // Wallets without any cached address stay unknown.
        view.set_cached(&WalletSummary::named("public-test".into()));
        view.full_path = false;
        view.index = "0".into();
        assert!(view.known_address().is_none());
        // Wallets saved before the index cache still know index 0 from their defaults.
        let mut legacy = summary.clone();
        legacy.ethereum_accounts.clear();
        legacy.solana_accounts.clear();
        view.set_cached(&legacy);
        view.curve = Curve::Secp256k1;
        assert_eq!(view.known_address(), legacy.ethereum_address.as_deref());
        view.curve = Curve::Ed25519;
        assert_eq!(view.known_address(), legacy.solana_address.as_deref());
        view.index = "1".into();
        assert!(view.known_address().is_none());
    }

    #[test]
    fn account_indices_and_custom_paths_use_the_selected_curve() {
        let mut view = account_view();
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
        let mut view = account_view();
        view.index = "12".into();
        let request = view.request().unwrap();
        let old_address = derive(&old, &request, None).unwrap().address;
        let mut summary = WalletSummary::from_wallet("public-test", &old, &[]).unwrap();
        summary.remember(request.curve, &request.path, &old_address);
        view.set_cached(&summary);
        assert_eq!(view.known_address(), Some(old_address.as_str()));
        // The wallet is replaced under the same name and Sync re-derives the cache.
        let synced =
            WalletSummary::from_wallet("public-test", &new, &summary.saved_accounts).unwrap();
        view.set_cached(&synced);
        let new_address = derive(&new, &request, None).unwrap().address;
        assert_ne!(new_address, old_address);
        assert_eq!(view.known_address(), Some(new_address.as_str()));
    }

    #[test]
    fn switching_wallets_clears_the_previous_address_and_inputs() {
        let mut view = AccountView::default();
        view.select_wallet("first");
        view.index = "2".into();
        view.cached.ethereum_address = Some("previous address".into());
        view.message = "Address copied.".into();
        view.select_wallet("second");
        assert_eq!(view.request().unwrap().name, "second");
        assert_eq!(view.index, "0");
        assert!(view.known_address().is_none());
        assert_eq!(view.message, "");
    }

    #[test]
    fn displayed_addresses_match_independent_public_vectors() {
        let wallet = StoredWallet {
            version: 1,
            mnemonic: "test test test test test test test test test test test junk".into(),
            passphrase: String::new(),
        };
        let mut view = account_view();
        assert_eq!(
            derive(&wallet, &view.request().unwrap(), None)
                .unwrap()
                .address,
            "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"
        );
        view.index = "2".into();
        assert_eq!(
            derive(&wallet, &view.request().unwrap(), None)
                .unwrap()
                .address,
            "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc"
        );
        view.curve = Curve::Ed25519;
        view.index = "0".into();
        assert_eq!(
            derive(&wallet, &view.request().unwrap(), None)
                .unwrap()
                .address,
            "oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96"
        );
    }
}
