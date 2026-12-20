#[cfg(test)]
mod creation_tests;
use super::{PendingNavigation, Stage, WalletApp};
use crate::{
    catalog::SignerCatalog,
    macos::AuthContext,
    model::{
        Curve, ETH_DERIVATION_PATH, SOL_DERIVATION_PATH, SignerKey, SignerOrigin, SignerSummary,
        WalletError,
        record::{Policy, Source, State},
    },
    signer::{Create, parse_key},
    theme::{self, Action, RowValue},
};
use eframe::egui;
use zeroize::{Zeroize, Zeroizing};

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
    Import,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SignerSnippetLang {
    #[default]
    Node,
    Python,
    Cli,
}

enum ImportPreview {
    Empty,
    Invalid,
    Valid { label: &'static str, value: String },
}

fn validated_import(curve: Curve, text: &str) -> crate::model::Result<(SignerKey, ImportPreview)> {
    let key = parse_key(curve, text)?;
    let (public, address) = key.public_key_and_address()?;
    let (label, value) = match address {
        Some(address) => ("Verify Solana Address", address),
        None => ("Verify Compressed Public Key", public),
    };
    Ok((key, ImportPreview::Valid { label, value }))
}

pub(super) struct SignerView {
    pub(super) mode: NewSignerMode,
    pub(super) name: String,
    pub(super) curve: Curve,
    pub(super) source_wallet: String,
    pub(super) path: String,
    private_key: Zeroizing<String>,
    preview: Option<ImportPreview>,
    pub(super) exportable: bool,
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
            preview: None,
            private_key: Zeroizing::new(String::with_capacity(4096)),
            exportable: false,
            delete_target: None,
            delete_confirmed: false,
        }
    }
}

impl SignerView {
    pub(super) fn clear_import(&mut self) {
        self.private_key.zeroize();
        self.import_changed();
    }

    fn import_changed(&mut self) {
        self.preview = None;
        self.exportable = false;
    }

    fn import_preview(
        &mut self,
        validate: impl FnOnce(Curve, &str) -> crate::model::Result<(SignerKey, ImportPreview)>,
    ) -> &ImportPreview {
        self.preview.get_or_insert_with(|| {
            if self.private_key.is_empty() {
                return ImportPreview::Empty;
            }
            match validate(self.curve, &self.private_key) {
                Ok((_, preview)) => preview,
                Err(_) => ImportPreview::Invalid,
            }
        })
    }

    fn take_import(&mut self) -> crate::model::Result<Option<SignerKey>> {
        // Never authorize a submission from the cached display.
        let imported = if self.mode == NewSignerMode::Import {
            validated_import(self.curve, &self.private_key).map(|(key, _)| Some(key))
        } else {
            Ok(None)
        };
        self.clear_import();
        imported
    }

    pub(super) fn reset_form(&mut self, default_wallet: Option<&str>) {
        self.clear_import();
        self.mode = NewSignerMode::Random;
        self.name.clear();
        self.curve = Curve::Ed25519;
        default_wallet
            .unwrap_or("")
            .clone_into(&mut self.source_wallet);
        self.path = SOL_DERIVATION_PATH.into();
    }

    pub(crate) fn request(&self) -> Create {
        let origin = match self.mode {
            NewSignerMode::Random => SignerOrigin::Random,
            NewSignerMode::Import => SignerOrigin::Imported,
            NewSignerMode::Derive => SignerOrigin::Derived {
                wallet: self.source_wallet.clone(),
                path: self.path.trim().into(),
            },
        };
        Create {
            name: self.name.trim().into(),
            curve: self.curve,
            origin,
            policy: if self.exportable {
                Policy::Exportable
            } else {
                Policy::SignOnly
            },
        }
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
    if entry.state == State::Unavailable {
        return "Unavailable".into();
    }
    let curve = match entry.curve {
        Some(Curve::Ed25519) => "Ed25519",
        Some(Curve::Secp256k1) => "secp256k1",
        None => "Signer",
    };
    let origin = match &entry.origin {
        Some(SignerOrigin::Random) => " · Random",
        Some(SignerOrigin::Imported) => " · Imported",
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
        Some(SignerOrigin::Imported) => " · Imported private key",
        Some(SignerOrigin::Derived { wallet, .. }) => {
            return format!("Signer · {curve} · Cached source {wallet}");
        }
        None => "",
    };
    format!("Signer · {curve}{origin}")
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
        if entry.state == State::Unavailable {
            theme::signer_detail_header(ui, &entry.name, "Unavailable");
            theme::footnote(
                ui,
                "This record could not be verified. The original item and cache were left untouched.",
            );
            return;
        }
        let subtitle = detail_subtitle(&entry);
        theme::signer_detail_header(ui, &entry.name, &subtitle);
        ui.add_space(14.0);

        let mut export_clicked = false;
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
            if let Some(pk) = &entry.public_key
                && matches!(entry.state, State::Verified(_))
            {
                let is_copied = copied == Some("Public key");
                if theme::address_row(ui, "Public Key", pk, is_copied).clicked() {
                    copy_field = Some(SignerCopyField::PublicKey);
                }
            } else if theme::field_row(
                ui,
                "Public Key",
                RowValue::Muted("Not verified"),
                Some("Verify"),
            )
            .clicked()
            {
                verify_clicked = true;
            }
            if let Some(addr) = &entry.address
                && matches!(entry.state, State::Verified(_))
            {
                theme::group_separator(ui);
                let is_copied = copied == Some("Solana address");
                if theme::address_row(ui, "Solana Address", addr, is_copied).clicked() {
                    copy_field = Some(SignerCopyField::SolanaAddress);
                }
            }
            theme::group_separator(ui);
            let backup = match &entry.origin {
                Some(SignerOrigin::Random) => RowValue::Warning("Device-only random key"),
                Some(SignerOrigin::Imported) => RowValue::Text("Keep original key"),
                Some(SignerOrigin::Derived { .. }) => RowValue::Text("Derived from wallet"),
                None if matches!(entry.state, State::Verified(id) if id.source == Source::Wallet) => {
                    RowValue::Muted("Derived · path unknown")
                }
                None => RowValue::Muted("Unknown"),
            };
            // A cached row may open the dialog, but only the authenticated
            // Keychain record can authorize an export.
            if matches!(entry.state, State::Verified(id) if id.policy == Policy::SignOnly) {
                theme::status_row(ui, "Backup", backup, "Signing only");
            } else if crate::lab::ENABLED {
                let busy = self.clipboard.has_copy();
                let response = ui
                    .add_enabled_ui(!busy, |ui| {
                        theme::field_row(ui, "Backup", backup, Some("Export"))
                    })
                    .inner;
                export_clicked = !busy
                    && response
                        .on_disabled_hover_text("Finish the previous clipboard task first")
                        .clicked();
            } else {
                theme::field_row(ui, "Backup", backup, None);
            }
            theme::group_separator(ui);
            if let Some(SignerOrigin::Derived { wallet, path }) = &entry.origin {
                let exists = self.wallets.iter().any(|w| w.name == *wallet);
                let desc = format!("{wallet} · {path}");
                if theme::field_row(
                    ui,
                    "Cached source",
                    RowValue::Mono(&desc),
                    exists.then_some("Open"),
                )
                .clicked()
                {
                    jump_wallet = Some(wallet.clone());
                }
                theme::group_separator(ui);
            }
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
            "Keylet returns a 33-byte compressed public key and signs 32-byte digests blindly."
        } else {
            "Keylet signs raw payloads blindly without decoding transactions."
        };
        theme::footnote(ui, footnote);

        if export_clicked {
            self.clipboard_gate.set_blocked(true);
            self.export = Some(crate::export::ExportController::new(
                entry.name.clone(),
                Some(entry),
            ));
            ui.ctx().request_repaint();
            return;
        }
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
        let delete = theme::group(ui, |ui| theme::destructive_row(ui, "Delete Signer…")).inner;
        if delete.clicked() {
            if entry.public_key.is_some() && matches!(entry.state, State::Verified(_)) {
                self.signer_view.delete_target = Some(entry);
                self.signer_view.delete_confirmed = false;
                self.message.clear();
                self.stage = Stage::DeleteSigner;
            } else {
                self.message = "Verify this signer from Keychain before deleting so its public key can be confirmed.".into();
            }
        }
        ui.add_space(12.0);
    }

    fn signer_empty_state(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.add_space((ui.available_height() * 0.22).clamp(24.0, 120.0));
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("No Signers").font(theme::medium_font(20.0)));
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(
                        "Create a signer on this Mac. Signing only is the default.",
                    )
                    .color(p.muted),
                )
                .wrap(),
            );
            ui.add_space(14.0);
            if theme::primary(ui, "New Signer").clicked() {
                self.start_new_signer();
            }
        });
    }

    fn remember_signer(&mut self, summary: SignerSummary) {
        self.signers.retain(|s| s.name != summary.name);
        self.signers.push(summary);
        self.signers.sort_by(|a, b| a.name.cmp(&b.name));
    }

    fn copy_signer_field(&mut self, entry: &SignerSummary, field: SignerCopyField) {
        self.prepare_authentication();
        let context = AuthContext::new(
            &format!("verify and copy the public key of signer {}", entry.name),
            false,
        );
        let verified = match self
            .vault
            .refresh_signer(&entry.name, Some(entry), &context)
        {
            Ok(summary) => summary,
            Err(error) => {
                self.signer_error(entry, error);
                return;
            }
        };
        if entry.conflicts_with(&verified) {
            self.remember_signer(verified);
            self.message =
                "Signer changed. Review and verify the new public key before copying.".into();
            return;
        }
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

    fn signer_error(&mut self, entry: &SignerSummary, error: WalletError) {
        if error == WalletError::Corrupt {
            self.remember_signer(SignerSummary {
                name: entry.name.clone(),
                state: State::Unavailable,
                ..SignerSummary::default()
            });
        }
        self.message = format!("Unable to verify signer ({error}).");
    }

    fn refresh_signer_public_key(&mut self, entry: &SignerSummary) {
        self.prepare_authentication();
        let context = AuthContext::new(
            &format!("read the public key of signer \"{}\"", entry.name),
            false,
        );
        match self
            .vault
            .refresh_signer(&entry.name, Some(entry), &context)
        {
            Ok(summary) => {
                let changed = entry.conflicts_with(&summary);
                self.remember_signer(summary);
                if changed {
                    self.message = "Cached details conflict with Keychain. Review the verified signer before taking another action.".into();
                } else {
                    self.message.clear();
                    self.show_toast("Signer verified");
                }
            }
            Err(error) => self.signer_error(entry, error),
        }
    }

    fn import_field(&mut self, ui: &mut egui::Ui, focused: bool) {
        let view = &mut self.signer_view;
        if !focused {
            view.clear_import();
            theme::hint(ui, "Focus this window to enter a private key.");
            return;
        }
        let field =
            super::phrase::secret_field(ui, "Private Key", "signer-import", &mut *view.private_key);
        if field.changed() {
            view.import_changed();
            self.message.clear();
        }
        let format = match view.curve {
            Curve::Ed25519 => "Solana keypair (Base58 or JSON) or 32-byte hex seed.",
            Curve::Secp256k1 => "32-byte hex private key, with or without 0x.",
        };
        if theme::footnote_action(ui, format, "Paste").clicked() {
            view.clear_import();
            match self.clipboard.paste_text() {
                Ok(text) => {
                    view.private_key.push_str(&text);
                    self.message.clear();
                }
                Err(_) => self.message = "Unable to paste a private key.".into(),
            }
        }
        match view.import_preview(validated_import) {
            ImportPreview::Empty => {
                theme::footnote(
                    ui,
                    "Keep the original key backed up. Paste leaves your clipboard unchanged.",
                );
            }
            ImportPreview::Invalid => {
                theme::footnote_tinted(
                    ui,
                    "Check the private key and selected curve.",
                    theme::palette(ui).amber,
                );
            }
            ImportPreview::Valid { label, value } => {
                theme::label(ui, label);
                ui.add(egui::Label::new(egui::RichText::new(value.as_str()).monospace()).wrap());
            }
        }
    }

    pub(super) fn show_new_signer(&mut self, ui: &mut egui::Ui, focused: bool) {
        let before = self.signer_view.request();
        let p = theme::palette(ui);
        let mode_changed = theme::segmented(
            ui,
            &[
                (NewSignerMode::Random, "Random Key"),
                (NewSignerMode::Derive, "From Wallet"),
                (NewSignerMode::Import, "Import Key"),
            ],
            &mut self.signer_view.mode,
            104.0,
        )
        .changed();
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

        if mode_changed || curve_changed {
            self.signer_view.clear_import();
            self.message.clear();
        }
        if self.signer_view.mode == NewSignerMode::Import {
            self.import_field(ui, focused);
        } else if self.signer_view.mode == NewSignerMode::Derive {
            if self.wallets.is_empty() {
                theme::footnote_tinted(ui, "Add a wallet before deriving a signer.", p.amber);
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
                    "Authenticate once to save the derived key in Keychain on this Mac. Deleting the wallet will not remove this signer.",
                );
            }
        } else {
            theme::footnote_tinted(
                ui,
                "Random keys are stored in Keychain on this Mac and have no seed phrase backup. Fund them with limited amounts.",
                p.amber,
            );
        }

        ui.add_space(14.0);
        if before != self.signer_view.request() {
            self.signer_view.exportable = false;
        }
        ui.add_enabled_ui(crate::lab::ENABLED, |ui| {
            ui.checkbox(&mut self.signer_view.exportable, "Allow private key export");
        });
        theme::hint(
            ui,
            if crate::lab::ENABLED {
                "Enable private key export with authentication. This setting cannot be changed after creation."
            } else {
                "Private key export is unavailable in this build."
            },
        );
        let (primary_label, can_submit) = match self.signer_view.mode {
            NewSignerMode::Random => ("Create Signer", true),
            NewSignerMode::Derive => ("Derive & Create", !self.wallets.is_empty()),
            NewSignerMode::Import => (
                "Import Signer",
                matches!(self.signer_view.preview, Some(ImportPreview::Valid { .. }))
                    && self.signer_view.request().validate().is_ok(),
            ),
        };
        let clicks = theme::button_bar(
            ui,
            None,
            Some("Cancel"),
            Action::primary(primary_label).enabled(can_submit),
        );
        if clicks.secondary {
            self.return_to_wallets();
        } else if clicks.default && can_submit {
            self.create_local_signer();
        }
    }

    fn create_local_signer(&mut self) {
        let request = self.signer_view.request();
        let Ok(imported) = self.signer_view.take_import() else {
            self.message = "Check the private key and selected curve.".into();
            return;
        };
        self.prepare_authentication();
        match request.execute(&self.vault, imported) {
            Ok(created) => {
                self.remember_signer(created.summary);
                self.select_signer(request.name);
                if !created.cached {
                    self.message = "Signer created. The display cache could not be updated. Sync instead of creating again.".into();
                }
            }
            Err(WalletError::Cancelled) => {
                self.message = "Cancelled. No signer created.".into();
            }
            Err(WalletError::Duplicate) => {
                self.message = "That signer already exists. Nothing was overwritten.".into();
            }
            Err(error) => self.message = format!("Unable to create signer ({error})."),
        }
    }

    pub(super) fn show_delete_signer(&mut self, ui: &mut egui::Ui, focused: bool) {
        let Some(target) = self.signer_view.delete_target.clone() else {
            self.stage = Stage::Signers;
            return;
        };
        let Some(expected_public_key) = target
            .public_key
            .as_ref()
            .filter(|_| matches!(target.state, State::Verified(_)))
        else {
            self.signer_view.delete_target = None;
            self.signer_view.delete_confirmed = false;
            self.message = "Verify this signer from Keychain before deleting so its public key can be confirmed.".into();
            self.stage = Stage::Signers;
            return;
        };
        let p = theme::palette(ui);
        let title = format!("Delete signer “{}”?", target.name);
        let body = format!(
            "Public key {expected_public_key}\nThis action is permanent. Cached wallet details do not prove you have a backup."
        );
        let check_label = "I have verified the public key and understand deletion is permanent.";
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
        } else if clicks.default && focused && self.signer_view.delete_confirmed {
            self.prepare_authentication();
            match SignerCatalog::for_group(&self.vault.group).and_then(|catalog| {
                catalog.remove_after(&target.name, |cached| {
                    self.vault
                        .delete_signer(&target.name, Some(&target), cached)
                })
            }) {
                Ok(updated) => {
                    self.signers.retain(|s| s.name != target.name);
                    self.signer_view.delete_target = None;
                    self.selected_signer = self.signers.first().map(|s| s.name.clone());
                    self.message = if updated {
                        String::new()
                    } else {
                        "Signer deleted. Sync to refresh the display cache.".into()
                    };
                    self.stage = if self.selected_signer.is_some() {
                        Stage::Signers
                    } else {
                        Stage::Wallets
                    };
                }
                Err(WalletError::PublicKey) => {
                    self.signer_view.delete_confirmed = false;
                    self.signer_view.delete_target = None;
                    self.message = "This signer changed in Keychain and was not deleted. Verify or sync to review the updated public key before trying again.".into();
                    self.stage = Stage::Signers;
                }
                Err(error) => {
                    self.signer_view.delete_target = None;
                    self.signer_view.delete_confirmed = false;
                    self.stage = Stage::Signers;
                    self.signer_error(&target, error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_preview_caches_valid_and_invalid_edits_until_reset() {
        let mut view = SignerView::default();
        let mut calls = 0;
        for (text, valid) in [("11".repeat(32), true), ("invalid".into(), false)] {
            *view.private_key = text;
            view.import_changed();
            for _ in 0..3 {
                let preview = view.import_preview(|curve, text| {
                    calls += 1;
                    validated_import(curve, text)
                });
                assert_eq!(matches!(preview, ImportPreview::Valid { .. }), valid);
                assert_eq!(matches!(preview, ImportPreview::Invalid), !valid);
            }
            assert_eq!(calls, if valid { 1 } else { 2 });
        }
        view.reset_form(None);
        assert!(view.preview.is_none());
        assert!(view.private_key.is_empty());
        assert!(matches!(
            view.import_preview(|_, _| panic!("empty key")),
            ImportPreview::Empty
        ));
    }

    #[test]
    fn signer_submission_revalidates_and_clears_even_with_a_stale_preview() {
        let mut view = SignerView {
            mode: NewSignerMode::Import,
            private_key: Zeroizing::new("11".repeat(32)),
            ..SignerView::default()
        };
        assert!(matches!(
            view.import_preview(validated_import),
            ImportPreview::Valid { .. }
        ));
        view.private_key.push('x');
        assert!(matches!(view.take_import(), Err(WalletError::Input)));
        assert!(view.private_key.is_empty());
        assert!(view.preview.is_none());

        *view.private_key = "22".repeat(32);
        assert!(view.take_import().unwrap().is_some());
        assert!(view.private_key.is_empty());
        assert!(view.preview.is_none());
    }

    #[test]
    fn signer_subtitle_and_snippets_match_curve_and_origin() {
        let ed = SignerSummary {
            state: crate::model::record::State::Cached,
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
            state: crate::model::record::State::Cached,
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
