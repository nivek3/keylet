use super::{PendingNavigation, Stage, WalletApp};
use crate::{
    catalog::SignerCatalog,
    macos::{self, AuthContext},
    model::{
        self, Curve, ETH_DERIVATION_PATH, SOL_DERIVATION_PATH, SignerKey, SignerOrigin,
        SignerSummary, WalletError,
    },
    theme::{self, Action, RowValue},
};
use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SignerCopyField {
    PublicKey,
    SolanaAddress,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum NewSignerMode {
    #[default]
    Random,
    Derive,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SignerSnippetLang {
    #[default]
    Node,
    Python,
    Cli,
}

pub(super) struct SignerView {
    pub(super) mode: NewSignerMode,
    pub(super) name: String,
    pub(super) curve: Curve,
    pub(super) source_wallet: String,
    pub(super) path: String,
    pub(super) delete_target: Option<SignerSummary>,
    pub(super) delete_confirmed: bool,
}

impl Default for SignerView {
    fn default() -> Self {
        Self {
            mode: NewSignerMode::Random,
            name: String::new(),
            curve: Curve::Ed25519,
            source_wallet: String::new(),
            path: SOL_DERIVATION_PATH.into(),
            delete_target: None,
            delete_confirmed: false,
        }
    }
}

impl SignerView {
    pub(super) fn reset_form(&mut self, default_wallet: Option<&str>) {
        self.mode = NewSignerMode::Random;
        self.name.clear();
        self.curve = Curve::Ed25519;
        default_wallet
            .unwrap_or("")
            .clone_into(&mut self.source_wallet);
        self.path = SOL_DERIVATION_PATH.into();
    }

    pub(super) fn snippet(
        signer: &SignerSummary,
        lang: SignerSnippetLang,
        signer_ttl_secs: u64,
    ) -> String {
        let name = &signer.name;
        let is_ed = signer.curve != Some(Curve::Secp256k1);
        match lang {
            SignerSnippetLang::Node => {
                let payload = if is_ed {
                    "serializedSolanaMessage"
                } else {
                    "digest32Bytes"
                };
                format!(
                    "import {{ signWithSigner }} from 'keylet';\nconst {{ signature, publicKey }} = await signWithSigner({{\n  name: '{name}',\n  payload: {payload},\n}});"
                )
            }
            SignerSnippetLang::Python => {
                let payload = if is_ed {
                    "message_bytes"
                } else {
                    "digest_32_bytes"
                };
                format!(
                    "from keylet import sign_with_signer\nres = sign_with_signer(name=\"{name}\", payload={payload})"
                )
            }
            SignerSnippetLang::Cli => format!(
                "keylet signer session {name} --ttl {signer_ttl_secs}\n# stdin: {{\"payload\":\"0x<{}>\"}}",
                if is_ed {
                    "1..1232 bytes hex"
                } else {
                    "32-byte digest hex"
                }
            ),
        }
    }
}

pub(super) fn signer_subtitle(entry: &SignerSummary) -> String {
    let curve = match entry.curve {
        Some(Curve::Ed25519) => "Ed25519",
        Some(Curve::Secp256k1) => "secp256k1",
        None => "Local signer",
    };
    let origin = match &entry.origin {
        Some(SignerOrigin::Random) => " · Random",
        Some(SignerOrigin::Derived { .. }) => " · Derived",
        None => "",
    };
    format!("{curve}{origin}")
}

fn detail_subtitle(entry: &SignerSummary) -> String {
    let curve = match entry.curve {
        Some(Curve::Ed25519) => "Ed25519",
        Some(Curve::Secp256k1) => "secp256k1",
        None => "Not synced",
    };
    let origin = match &entry.origin {
        Some(SignerOrigin::Random) => " · Random on this Mac",
        Some(SignerOrigin::Derived { wallet, .. }) => {
            return format!("Local Signer · {curve} · Copy from {wallet}");
        }
        None => "",
    };
    format!("Local Signer · {curve}{origin}")
}

impl WalletApp {
    pub(super) fn start_new_signer(&mut self) {
        self.wipe_draft();
        self.message.clear();
        let default_wallet = self
            .selected_wallet
            .as_deref()
            .or_else(|| self.wallets.first().map(|w| w.name.as_str()));
        self.signer_view.reset_form(default_wallet);
        self.stage = Stage::NewSigner;
    }

    pub(super) fn select_signer(&mut self, name: String) {
        self.request_navigation(PendingNavigation::SelectSigner(name));
    }

    pub(super) fn visible_signers(&self) -> impl Iterator<Item = &SignerSummary> {
        self.signers
            .iter()
            .filter(|entry| entry.matches(&self.search))
    }

    pub(super) fn selected_signer_entry(&self) -> Option<&SignerSummary> {
        self.visible_signers()
            .find(|entry| Some(&entry.name) == self.selected_signer.as_ref())
            .or_else(|| self.visible_signers().next())
    }

    pub(super) fn signer_detail(&mut self, ui: &mut egui::Ui) {
        let Some(entry) = self.selected_signer_entry().cloned() else {
            if self.search.trim().is_empty() {
                self.signer_empty_state(ui);
            } else {
                self.empty_state(ui);
            }
            return;
        };
        let subtitle = detail_subtitle(&entry);
        theme::signer_detail_header(ui, &entry.name, &subtitle);
        ui.add_space(14.0);

        let copied = self.copied.filter(|_| self.clipboard.has_copy());
        let mut copy_field: Option<SignerCopyField> = None;
        let mut verify_clicked = false;
        let mut open_settings = false;
        let mut jump_wallet: Option<String> = None;

        let ttl_mins = self.cached_signer_ttl.unwrap_or(0) / 60;
        let session_value = if ttl_mins == 0 {
            "Ask every time".to_owned()
        } else {
            format!("{ttl_mins} min window")
        };

        theme::group(ui, |ui| {
            if let Some(pk) = &entry.public_key {
                let is_copied = copied == Some("Public key");
                if theme::address_row(ui, "Public Key", pk, is_copied).clicked() {
                    copy_field = Some(SignerCopyField::PublicKey);
                }
            } else if theme::field_row(
                ui,
                "Public Key",
                RowValue::Muted("Not cached"),
                Some("Verify"),
            )
            .clicked()
            {
                verify_clicked = true;
            }
            if let Some(addr) = &entry.address {
                theme::group_separator(ui);
                let is_copied = copied == Some("Solana address");
                if theme::address_row(ui, "Solana Address", addr, is_copied).clicked() {
                    copy_field = Some(SignerCopyField::SolanaAddress);
                }
            }
            theme::group_separator(ui);
            match &entry.origin {
                Some(SignerOrigin::Random) => {
                    theme::field_row(
                        ui,
                        "Backup",
                        RowValue::Warning("None · Device-only random key"),
                        None,
                    );
                }
                Some(SignerOrigin::Derived { wallet, path }) => {
                    let exists = self.wallets.iter().any(|w| w.name == *wallet);
                    let desc = format!("{wallet} · {path}");
                    if theme::field_row(
                        ui,
                        "Source",
                        RowValue::Mono(&desc),
                        exists.then_some("Open"),
                    )
                    .clicked()
                    {
                        jump_wallet = Some(wallet.clone());
                    }
                }
                None => {
                    theme::field_row(ui, "Origin", RowValue::Muted("Unknown"), None);
                }
            }
            theme::group_separator(ui);
            if theme::disclosure_row(ui, "Signing Session", Some(&session_value), false).clicked() {
                open_settings = true;
            }
            theme::group_separator(ui);
            if theme::field_row(
                ui,
                "Verification",
                RowValue::Muted("Re-read public key from Keychain"),
                Some("Touch ID"),
            )
            .clicked()
            {
                verify_clicked = true;
            }
        });

        let footnote = if entry.curve == Some(Curve::Secp256k1) {
            "Private keys stay in Keychain and are never exported. Keylet returns a 33-byte compressed public key and signs 32-byte digests blindly."
        } else {
            "Private keys stay in Keychain and are never exported. Keylet signs raw payloads blindly without decoding transactions."
        };
        theme::footnote(ui, footnote);

        if let Some(field) = copy_field {
            self.copy_signer_field(&entry, field);
        }
        if verify_clicked {
            self.refresh_signer_public_key(&entry);
        }
        if open_settings {
            self.open_settings();
            return;
        }
        if let Some(wallet_name) = jump_wallet {
            self.select_wallet(wallet_name);
            return;
        }

        ui.add_space(16.0);
        let delete =
            theme::group(ui, |ui| theme::destructive_row(ui, "Delete Local Signer…")).inner;
        if delete.clicked() {
            if entry.public_key.is_some() {
                self.signer_view.delete_target = Some(entry);
                self.signer_view.delete_confirmed = false;
                self.message.clear();
                self.stage = Stage::DeleteSigner;
            } else {
                self.message = "Verify this local signer from Keychain before deleting so its public key can be confirmed.".into();
            }
        }
        ui.add_space(12.0);
    }

    fn signer_empty_state(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.add_space((ui.available_height() * 0.22).clamp(24.0, 120.0));
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("No Local Signers").font(theme::medium_font(20.0)),
            );
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "Create a device-local signing key that returns signatures without exporting private keys.",
                    )
                    .color(p.muted),
                )
                .wrap(),
            );
            ui.add_space(14.0);
            if theme::primary(ui, "New Local Signer").clicked() {
                self.start_new_signer();
            }
        });
    }

    fn remember_signer(&mut self, summary: SignerSummary) {
        let _ = SignerCatalog::for_group(&self.vault.group).and_then(|c| c.upsert(summary.clone()));
        self.signers.retain(|s| s.name != summary.name);
        self.signers.push(summary);
        self.signers.sort_by(|a, b| a.name.cmp(&b.name));
    }

    fn copy_signer_field(&mut self, entry: &SignerSummary, field: SignerCopyField) {
        let verified = if self.vault.verified_signer(entry) {
            entry.clone()
        } else {
            self.prepare_authentication();
            let context = AuthContext::new(
                &format!(
                    "verify and copy the public key of local signer \"{}\"",
                    entry.name
                ),
                false,
            );
            match self
                .vault
                .refresh_signer(&entry.name, Some(entry), &context)
            {
                Ok(refreshed) => {
                    let key_changed =
                        entry.public_key.is_some() && entry.public_key != refreshed.public_key;
                    self.remember_signer(refreshed.clone());
                    if key_changed {
                        self.message = "This local signer changed in Keychain. Review the updated public key before copying.".into();
                        return;
                    }
                    refreshed
                }
                Err(error) => {
                    self.message = format!("Signer value not copied ({error}).");
                    return;
                }
            }
        };
        let (label, value) = match field {
            SignerCopyField::PublicKey => ("Public key", verified.public_key.as_deref()),
            SignerCopyField::SolanaAddress => ("Solana address", verified.address.as_deref()),
        };
        let Some(value) = value else {
            self.message = "Unable to read the requested signer value.".into();
            return;
        };
        if self.clipboard.copy(value).is_ok() {
            self.copied = Some(label);
            self.message.clear();
        } else {
            self.message = "Unable to copy to clipboard.".into();
        }
    }

    fn refresh_signer_public_key(&mut self, entry: &SignerSummary) {
        self.prepare_authentication();
        let context = AuthContext::new(
            &format!("read the public key of local signer \"{}\"", entry.name),
            false,
        );
        match self
            .vault
            .refresh_signer(&entry.name, Some(entry), &context)
        {
            Ok(summary) => {
                self.remember_signer(summary);
                self.message.clear();
                self.show_toast("Signer verified");
            }
            Err(error) => {
                self.message = format!("Unable to read signer public key ({error}).");
            }
        }
    }

    pub(super) fn show_new_signer(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        theme::segmented(
            ui,
            &[
                (NewSignerMode::Random, "Generate Random Key"),
                (NewSignerMode::Derive, "Derive from Wallet"),
            ],
            &mut self.signer_view.mode,
            160.0,
        );
        ui.add_space(10.0);

        theme::public_field(ui, "Signer Name", &mut self.signer_view.name, 64);

        theme::label(ui, "Curve");
        let curve_changed = theme::segmented(
            ui,
            &[
                (Curve::Ed25519, "Ed25519 (Solana)"),
                (Curve::Secp256k1, "secp256k1 (EVM / BTC)"),
            ],
            &mut self.signer_view.curve,
            150.0,
        )
        .changed();
        if curve_changed {
            self.signer_view.path = match self.signer_view.curve {
                Curve::Ed25519 => SOL_DERIVATION_PATH.into(),
                Curve::Secp256k1 => ETH_DERIVATION_PATH.into(),
            };
        }
        ui.add_space(8.0);

        if self.signer_view.mode == NewSignerMode::Derive {
            if self.wallets.is_empty() {
                theme::footnote_tinted(
                    ui,
                    "Add a wallet first before deriving a local signer copy from it.",
                    p.amber,
                );
            } else {
                if !self
                    .wallets
                    .iter()
                    .any(|w| w.name == self.signer_view.source_wallet)
                {
                    self.signer_view.source_wallet = self.wallets[0].name.clone();
                }
                theme::label(ui, "Source Wallet");
                egui::ComboBox::from_id_salt("signer-source-wallet")
                    .selected_text(&self.signer_view.source_wallet)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for wallet in &self.wallets {
                            ui.selectable_value(
                                &mut self.signer_view.source_wallet,
                                wallet.name.clone(),
                                &wallet.name,
                            );
                        }
                    });
                ui.add_space(6.0);
                theme::public_field(ui, "Derivation Path", &mut self.signer_view.path, 128);
                theme::hint(
                    ui,
                    "Authenticates once to copy the derived key. Deleting the wallet later will not remove this signer.",
                );
            }
        } else {
            theme::footnote_tinted(
                ui,
                "Random local signers are generated on this Mac and have no seed phrase backup. Fund them with limited amounts.",
                p.amber,
            );
        }

        ui.add_space(14.0);
        let can_submit = self.signer_view.mode == NewSignerMode::Random || !self.wallets.is_empty();
        let primary_label = if self.signer_view.mode == NewSignerMode::Derive {
            "Derive & Create"
        } else {
            "Create Signer"
        };
        let clicks = theme::button_bar(
            ui,
            None,
            Some("Cancel"),
            Action::primary(primary_label).enabled(can_submit),
        );
        if clicks.secondary {
            self.return_to_wallets();
        } else if clicks.default {
            self.create_local_signer();
        }
    }

    fn create_local_signer(&mut self) {
        let name = self.signer_view.name.trim().to_owned();
        if let Err(error) = model::validate_name(&name) {
            self.message = error.user_message().into();
            return;
        }
        let curve = self.signer_view.curve;
        let (key, origin) = match self.signer_view.mode {
            NewSignerMode::Random => match macos::random_secret::<32>() {
                Ok(secret) => (SignerKey { curve, secret }, SignerOrigin::Random),
                Err(error) => {
                    self.message = error.user_message().into();
                    return;
                }
            },
            NewSignerMode::Derive => {
                let wallet = self.signer_view.source_wallet.clone();
                let path = self.signer_view.path.trim().to_owned();
                if model::validate_name(&wallet).is_err() || !curve.valid_signer_path(&path) {
                    self.message = WalletError::Input.user_message().into();
                    return;
                }
                self.prepare_authentication();
                let context = AuthContext::new(
                    &format!(
                        "copy a key from wallet \"{wallet}\" into local signer \"{name}\"\nCurve: {curve}\nPath: {path}"
                    ),
                    false,
                );
                let stored = match self.vault.read(&wallet, &context) {
                    Ok(stored) => stored,
                    Err(error) => {
                        self.message = error.user_message().into();
                        return;
                    }
                };
                match model::derive_signer(&stored, curve, &path) {
                    Ok(key) => (key, SignerOrigin::Derived { wallet, path }),
                    Err(error) => {
                        self.message = error.user_message().into();
                        return;
                    }
                }
            }
        };

        let summary = match SignerSummary::from_key(&name, &key, Some(origin)) {
            Ok(summary) => summary,
            Err(error) => {
                self.message = error.user_message().into();
                return;
            }
        };
        let fingerprint = summary.fingerprint().ok();
        if let Err(error) = self.vault.insert_signer(&name, &key, fingerprint) {
            self.message = error.user_message().into();
            return;
        }
        self.remember_signer(summary);
        self.select_signer(name);
    }

    pub(super) fn show_delete_signer(&mut self, ui: &mut egui::Ui, focused: bool) {
        let Some(target) = self.signer_view.delete_target.clone() else {
            self.stage = Stage::Signers;
            return;
        };
        let Some(expected_public_key) = target.public_key.clone() else {
            self.signer_view.delete_target = None;
            self.signer_view.delete_confirmed = false;
            self.message = "Verify this local signer from Keychain before deleting so its public key can be confirmed.".into();
            self.stage = Stage::Signers;
            return;
        };
        let p = theme::palette(ui);
        let key_hint = format!(" ({})", theme::abbreviate_address(&expected_public_key));
        let title = format!("Delete local signer \u{201c}{}\u{201d}?", target.name);
        let (body, check_label) = match &target.origin {
            Some(SignerOrigin::Derived { wallet, path }) => (
                format!(
                    "This signing key{key_hint} will be removed from Keychain. You can only re-derive it if you still have the offline backup for wallet \u{201c}{wallet}\u{201d} and path {path}; otherwise deletion is permanent."
                ),
                "I understand deletion is permanent unless I can re-derive this key from its backup.",
            ),
            Some(SignerOrigin::Random) | None => (
                format!(
                    "This signing key{key_hint} exists only in Keychain on this Mac and has no verified seed phrase backup. Deleting it is permanent and cannot be undone."
                ),
                "I understand this signer has no backup and deletion is permanent.",
            ),
        };
        let clicks = theme::alert(
            ui,
            |ui| theme::signer_alert_icon(ui, Some(p.danger)),
            &title,
            &body,
            |ui| {
                ui.checkbox(&mut self.signer_view.delete_confirmed, check_label);
                let ready = focused && self.signer_view.delete_confirmed;
                theme::destructive_buttons(ui, "Cancel", "Delete", ready)
            },
        );
        if clicks.secondary {
            self.signer_view.delete_target = None;
            self.stage = Stage::Signers;
        } else if clicks.default && focused {
            self.prepare_authentication();
            match self
                .vault
                .delete_signer_matching(&target.name, &expected_public_key)
            {
                Ok(()) => {
                    self.signers.retain(|s| s.name != target.name);
                    let _ = SignerCatalog::for_group(&self.vault.group)
                        .and_then(|c| c.remove(&target.name));
                    self.signer_view.delete_target = None;
                    self.selected_signer = self.signers.first().map(|s| s.name.clone());
                    self.message.clear();
                    self.stage = if self.selected_signer.is_some() {
                        Stage::Signers
                    } else {
                        Stage::Wallets
                    };
                }
                Err(WalletError::PublicKey) => {
                    self.signer_view.delete_confirmed = false;
                    self.signer_view.delete_target = None;
                    self.message = "This local signer changed in Keychain and was not deleted. Verify or sync to review the updated public key before trying again.".into();
                    self.stage = Stage::Signers;
                }
                Err(error) => {
                    self.message = format!("Unable to delete local signer ({error}).");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signer_subtitle_and_snippets_match_curve_and_origin() {
        let ed = SignerSummary {
            name: "sol-bot".into(),
            curve: Some(Curve::Ed25519),
            public_key: Some(format!("0x{}", "11".repeat(32))),
            address: Some("oeYf6KAJkLYhBuR8CiGc6L4D4Xtfepr85fuDgA9kq96".into()),
            origin: Some(SignerOrigin::Random),
        };
        assert_eq!(signer_subtitle(&ed), "Ed25519 · Random");
        assert!(SignerView::snippet(&ed, SignerSnippetLang::Node, 0).contains("signWithSigner"));
        assert!(
            SignerView::snippet(&ed, SignerSnippetLang::Python, 0).contains("sign_with_signer")
        );
        assert!(SignerView::snippet(&ed, SignerSnippetLang::Cli, 300).contains("--ttl 300"));

        let evm = SignerSummary {
            name: "evm-hot".into(),
            curve: Some(Curve::Secp256k1),
            public_key: Some(format!("0x02{}", "22".repeat(32))),
            address: None,
            origin: Some(SignerOrigin::Derived {
                wallet: "trading".into(),
                path: "m/44'/60'/0'/0/2".into(),
            }),
        };
        assert_eq!(signer_subtitle(&evm), "secp256k1 · Derived");
        assert!(evm.matches("trading"));
        assert!(evm.matches("secp256k1"));
        assert!(!evm.matches("solana"));
    }
}
