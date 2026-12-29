#[cfg(test)]
mod creation_tests;
mod input;
use super::editor_input::EditorInput;
use super::secret_input::SecretInput;
use super::{PendingNavigation, Sdk, Stage, WalletApp};
use crate::{
    catalog::SignerCatalog,
    macos::{AuthContext, LegacySigner},
    model::{
        Curve, SOL_DERIVATION_PATH, SignerKey, SignerOrigin, SignerSummary, WalletError,
        account_path,
        record::{Policy, Source, State},
        validate_name,
    },
    signer::{Create, parse_key},
    theme::{self, Action, PublicInput, RowValue},
};
use eframe::egui::{self, TextBuffer};
use wallet_crypto::{MAX_DERIVATION_PATH_LENGTH, MAX_WALLET_NAME_LENGTH};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SignerCopyField {
    PublicKey,
    SolanaAddress,
}

enum DetailAction {
    Copy(SignerCopyField),
    Verify,
    Export,
    Navigate(PendingNavigation),
    Delete,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum NewSignerMode {
    #[default]
    Random,
    Derive,
    Import,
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

enum DeletionTarget {
    Verified(SignerSummary),
    Legacy(LegacySigner),
}

impl DeletionTarget {
    fn summary(&self) -> &SignerSummary {
        match self {
            Self::Verified(entry) => entry,
            Self::Legacy(reviewed) => reviewed.summary(),
        }
    }
}

struct PendingDeletion {
    target: DeletionTarget,
    confirmed: bool,
    buttons: theme::ConfirmationButtons,
}

fn deletion_key(target: &SignerSummary) -> Option<&str> {
    target
        .public_key
        .as_deref()
        .filter(|_| matches!(target.state, State::Verified(_)))
}

pub(super) struct SignerView {
    pub(super) mode: NewSignerMode,
    pub(super) name: PublicInput,
    pub(super) curve: Curve,
    pub(super) source_wallet: String,
    pub(super) path: PublicInput,
    name_id: Option<egui::Id>,
    pub(super) edits: EditorInput,
    private_key: Zeroizing<SecretInput>,
    preview: Option<ImportPreview>,
    pub(super) exportable: bool,
    deletion: Option<PendingDeletion>,
}

impl Default for SignerView {
    fn default() -> Self {
        Self {
            mode: NewSignerMode::Random,
            name: PublicInput::default(),
            curve: Curve::Ed25519,
            source_wallet: String::new(),
            path: SOL_DERIVATION_PATH.into(),
            preview: None,
            name_id: None,
            edits: EditorInput::default(),
            private_key: Zeroizing::default(),
            exportable: false,
            deletion: None,
        }
    }
}

impl SignerView {
    pub(super) fn wipe_draft(&mut self) {
        self.deletion = None;
        self.clear_import();
    }

    fn clear_import(&mut self) {
        self.edits.discard(egui::Id::new(IMPORT_ID));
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
            let Ok(text) = self.private_key.complete() else {
                return ImportPreview::Invalid;
            };
            if text.is_empty() {
                return ImportPreview::Empty;
            }
            match validate(self.curve, text) {
                Ok((_, preview)) => preview,
                Err(_) => ImportPreview::Invalid,
            }
        })
    }

    fn take_import(&mut self) -> crate::model::Result<Option<SignerKey>> {
        // Never authorize a submission from the cached display.
        let imported = if self.mode == NewSignerMode::Import {
            self.private_key
                .complete()
                .and_then(|text| validated_import(self.curve, text))
                .map(|(key, _)| Some(key))
        } else {
            Ok(None)
        };
        self.clear_import();
        imported
    }

    pub(super) fn reset_form(&mut self, default_wallet: Option<&str>) {
        self.clear_import();
        self.mode = NewSignerMode::Random;
        self.name = PublicInput::default();
        self.curve = Curve::Ed25519;
        default_wallet
            .unwrap_or("")
            .clone_into(&mut self.source_wallet);
        self.path = SOL_DERIVATION_PATH.into();
    }

    pub(crate) fn request(&self) -> crate::model::Result<Create> {
        let origin = match self.mode {
            NewSignerMode::Random => SignerOrigin::Random,
            NewSignerMode::Import => SignerOrigin::Imported,
            NewSignerMode::Derive => SignerOrigin::Derived {
                wallet: self.source_wallet.clone(),
                path: self.path.trimmed(MAX_DERIVATION_PATH_LENGTH)?.into(),
            },
        };
        Ok(Create {
            name: self.name.trimmed(MAX_WALLET_NAME_LENGTH)?.into(),
            curve: self.curve,
            origin,
            policy: if self.exportable {
                Policy::Exportable
            } else {
                Policy::SignOnly
            },
        })
    }
}

pub(super) struct SignerExamples<'a> {
    name: &'a str,
    node: &'static str,
    python: &'static str,
    cli: &'static str,
    footnote: &'static str,
}

impl<'a> SignerExamples<'a> {
    pub(super) fn new(entry: &'a SignerSummary) -> Option<Self> {
        if entry.state == State::Unavailable {
            return None;
        }
        let name = &entry.name;
        Some(match entry.curve? {
            Curve::Secp256k1 => Self {
                name,
                node: "digest32Bytes",
                python: "digest_32_bytes",
                cli: "32-byte digest hex",
                footnote: "Keylet returns a 33-byte compressed public key and signs 32-byte digests blindly.",
            },
            Curve::Ed25519 => Self {
                name,
                node: "serializedSolanaMessage",
                python: "message_bytes",
                cli: "1..1232 bytes hex",
                footnote: "Keylet signs raw payloads blindly without decoding transactions.",
            },
        })
    }

    pub(super) fn snippet(&self, sdk: Sdk) -> String {
        let Self {
            name, node, python, ..
        } = self;
        match sdk {
            Sdk::Node => format!(
                "import {{ signWithSigner }} from 'keylet';\nconst {{ signature, publicKey }} = await signWithSigner({{\n  name: '{name}',\n  payload: {node},\n}});"
            ),
            Sdk::Python => format!(
                "from keylet import sign_with_signer\nres = sign_with_signer(name=\"{name}\", payload={python})"
            ),
        }
    }

    pub(super) fn session_command(&self, ttl: u64) -> String {
        let name = self.name;
        let payload = self.cli;
        format!(
            "keylet signer session {name} --ttl {ttl}\n# stdin: {{\"payload\":\"0x<{payload}>\"}}"
        )
    }
}

fn curve_label(curve: Curve) -> &'static str {
    match curve {
        Curve::Ed25519 => "Ed25519",
        Curve::Secp256k1 => "secp256k1",
    }
}

pub(super) fn signer_subtitle(entry: &SignerSummary) -> String {
    if entry.state == State::Unavailable {
        return "Unavailable".into();
    }
    let curve = entry.curve.map_or("Signer", curve_label);
    let origin = match &entry.origin {
        Some(SignerOrigin::Random) => " · Random",
        Some(SignerOrigin::Imported) => " · Imported",
        Some(SignerOrigin::Derived { .. }) => " · Derived",
        None => "",
    };
    format!("{curve}{origin}")
}

fn detail_subtitle(entry: &SignerSummary) -> String {
    let curve = entry.curve.map_or("Not synced", curve_label);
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

const IMPORT_ID: &str = "signer-import";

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

    pub(super) fn signer_detail(&mut self, ui: &mut egui::Ui) {
        let Some(entry) = self.signer_list().displayed() else {
            self.empty_state(ui, Stage::Signers);
            return;
        };
        if entry.state == State::Unavailable {
            theme::detail_header(ui, theme::ListItem::Signer(&entry.name), "Unavailable");
            if validate_name(&entry.name).is_err() {
                theme::footnote(
                    ui,
                    "This account cannot be identified safely. Nothing was changed.",
                );
                return;
            }
            theme::footnote(
                ui,
                "Authenticate to check whether this key was created by an older version of Keylet. Deletion requires a separate confirmation and authentication.",
            );
            ui.add_space(16.0);
            let review = theme::group(ui, |ui| {
                theme::disclosure_row(ui, "Review Legacy Signer…", None, true)
            });
            if review.inner.clicked() {
                let name = entry.name.clone();
                self.review_legacy_signer(&name);
            }
            return;
        }
        let subtitle = detail_subtitle(entry);
        theme::detail_header(ui, theme::ListItem::Signer(&entry.name), &subtitle);
        ui.add_space(14.0);

        let mut action = None;
        let verified = matches!(entry.state, State::Verified(_));
        let copied = self.copied.filter(|_| self.clipboard.has_copy());

        let session_value = self.authentication.session_label();

        theme::group(ui, |ui| {
            if let Some(pk) = &entry.public_key
                && verified
            {
                let is_copied = copied == Some("Public key");
                if theme::address_row(ui, "Public Key", pk, is_copied).clicked() {
                    action = Some(DetailAction::Copy(SignerCopyField::PublicKey));
                }
            } else if theme::field_row(
                ui,
                "Public Key",
                RowValue::Muted("Not verified"),
                Some("Verify"),
            )
            .clicked()
            {
                action = Some(DetailAction::Verify);
            }
            if let Some(addr) = &entry.address
                && verified
            {
                theme::group_separator(ui);
                let is_copied = copied == Some("Solana address");
                if theme::address_row(ui, "Solana Address", addr, is_copied).clicked() {
                    action = Some(DetailAction::Copy(SignerCopyField::SolanaAddress));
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
                if !busy
                    && response
                        .on_disabled_hover_text("Finish the previous clipboard task first")
                        .clicked()
                {
                    action = Some(DetailAction::Export);
                }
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
                    action = Some(DetailAction::Navigate(PendingNavigation::SelectWallet(
                        wallet.clone(),
                    )));
                }
                theme::group_separator(ui);
            }
            if theme::disclosure_row(ui, "Signing Session", Some(&session_value), false).clicked() {
                action = Some(DetailAction::Navigate(PendingNavigation::OpenSettings));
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
                action = Some(DetailAction::Verify);
            }
        });

        let footnote = SignerExamples::new(entry).map_or(
            "Verify this signer to see its curve and copy SDK and CLI examples.",
            |examples| examples.footnote,
        );
        theme::footnote(ui, footnote);

        ui.add_space(16.0);
        let delete = theme::group(ui, |ui| theme::destructive_row(ui, "Delete Signer…")).inner;
        if delete.clicked() {
            action = Some(DetailAction::Delete);
        }
        ui.add_space(12.0);

        let Some(action) = action else { return };
        let entry = entry.clone();
        match action {
            DetailAction::Navigate(target) => self.request_navigation(target),
            DetailAction::Copy(field) => self.copy_signer_field(&entry, field),
            DetailAction::Verify => self.refresh_signer_public_key(&entry),
            DetailAction::Export => {
                self.clipboard_gate.set_blocked(true);
                self.export = Some(crate::export::ExportController::new(
                    entry.name.clone(),
                    Some(entry),
                ));
                ui.ctx().request_repaint();
            }
            DetailAction::Delete if deletion_key(&entry).is_some() => {
                self.begin_signer_deletion(DeletionTarget::Verified(entry));
            }
            DetailAction::Delete => self.reject_signer_deletion(),
        }
    }

    fn remember_signer(&mut self, summary: SignerSummary) {
        self.signers.retain(|s| s.name != summary.name);
        self.signers.push(summary);
        self.signers.sort_by(|a, b| a.name.cmp(&b.name));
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

    fn verify_signer(&mut self, entry: &SignerSummary, reason: &str) -> Option<SignerSummary> {
        self.prepare_authentication();
        let context = AuthContext::new(reason, false);
        match self
            .vault
            .refresh_signer(&entry.name, Some(entry), &context)
        {
            Ok(summary) => Some(summary),
            Err(error) => {
                self.signer_error(entry, error);
                None
            }
        }
    }

    fn copy_signer_field(&mut self, entry: &SignerSummary, field: SignerCopyField) {
        let reason = format!("verify and copy the public key of signer {}", entry.name);
        let Some(verified) = self.verify_signer(entry, &reason) else {
            return;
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
        self.copy_public_text(label, value, "Unable to copy to clipboard.");
    }

    fn refresh_signer_public_key(&mut self, entry: &SignerSummary) {
        let reason = format!("read the public key of signer \"{}\"", entry.name);
        let Some(summary) = self.verify_signer(entry, &reason) else {
            return;
        };
        let changed = entry.conflicts_with(&summary);
        self.remember_signer(summary);
        if changed {
            self.message = "Cached details conflict with Keychain. Review the verified signer before taking another action.".into();
        } else {
            self.message.clear();
            self.show_toast("Signer verified");
        }
    }

    fn import_field(&mut self, ui: &mut egui::Ui, focused: bool) {
        if !focused {
            self.signer_view.clear_import();
            theme::hint(ui, "Focus this window to enter a private key.");
            return;
        }
        let id = egui::Id::new(IMPORT_ID);
        self.position_intermediate_click(ui, id);
        let view = &mut self.signer_view;
        let field = view
            .edits
            .secret_field(ui, id, "Private Key", &mut *view.private_key);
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
                    view.private_key.insert_text(&text, 0);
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
                    if view.private_key.complete().is_err() {
                        theme::INCOMPLETE_INPUT
                    } else {
                        "Check the private key and selected curve."
                    },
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

        self.prepare_signer_editor(ui.ctx());
        let mut name =
            |ui: &mut egui::Ui| theme::public_field(ui, "Signer Name", &mut self.signer_view.name);
        self.signer_view.name_id = Some(if let Some(id) = self.signer_view.name_id {
            self.signer_view.edits.show(ui, id, name)
        } else {
            name(ui)
        });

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
            self.signer_view.path = account_path(self.signer_view.curve, 0).into();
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
                theme::public_field(ui, "Derivation Path", &mut self.signer_view.path);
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
                    && self
                        .signer_view
                        .request()
                        .and_then(|request| request.validate())
                        .is_ok(),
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
        let request = match self.signer_view.request() {
            Ok(request) => request,
            Err(error) => {
                self.message = error.user_message().into();
                return;
            }
        };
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

    fn begin_signer_deletion(&mut self, target: DeletionTarget) {
        self.signer_view.deletion = Some(PendingDeletion {
            target,
            confirmed: false,
            buttons: theme::ConfirmationButtons::default(),
        });
        self.message.clear();
        self.stage = Stage::DeleteSigner;
    }

    fn review_legacy_signer(&mut self, name: &str) {
        self.prepare_authentication();
        let result = SignerCatalog::for_group(&self.vault.group).and_then(|catalog| {
            let cached = catalog.selection(name)?.ok_or(WalletError::PublicKey)?;
            self.vault.review_legacy_signer(name, &cached)
        });
        match result {
            Ok(reviewed) => self.begin_signer_deletion(DeletionTarget::Legacy(reviewed)),
            Err(error) => self.legacy_cleanup_error(error),
        }
    }

    fn legacy_cleanup_error(&mut self, error: WalletError) {
        self.message = match error {
            WalletError::Cancelled => "Cancelled. Nothing was deleted.".into(),
            WalletError::PublicKey => "The legacy signer does not match the saved public key or item. Nothing was deleted.".into(),
            WalletError::Corrupt => "Keylet could not identify a supported legacy signer. Nothing was deleted.".into(),
            _ => format!("Could not check the legacy signer ({error}). Nothing was deleted."),
        };
    }

    fn reject_signer_deletion(&mut self) {
        self.signer_view.deletion = None;
        self.message =
            "Verify this signer from Keychain before deleting so its public key can be confirmed."
                .into();
        self.stage = Stage::Signers;
    }

    pub(super) fn show_delete_signer(&mut self, ui: &mut egui::Ui, focused: bool) {
        let Some(pending) = &mut self.signer_view.deletion else {
            self.stage = Stage::Signers;
            return;
        };
        let (kind, public_key) = match &pending.target {
            DeletionTarget::Verified(entry) => ("signer", deletion_key(entry)),
            DeletionTarget::Legacy(reviewed) => {
                ("legacy signer", reviewed.summary().public_key.as_deref())
            }
        };
        let Some(expected_public_key) = public_key else {
            self.reject_signer_deletion();
            return;
        };
        let p = theme::palette(ui);
        let title = format!("Delete {kind} “{}”?", pending.target.summary().name);
        let body = match &pending.target {
            DeletionTarget::Legacy(reviewed) => {
                let curve = reviewed.summary().curve.map_or("Legacy", curve_label);
                format!(
                    "{curve} public key\n{expected_public_key}\nDeleting this key is permanent. It may be the only copy. Authenticate again to delete it."
                )
            }
            DeletionTarget::Verified(_) => format!(
                "Public key {expected_public_key}\nThis action is permanent. Cached wallet details do not prove you have a backup."
            ),
        };
        let check_label = "I have verified the public key and understand deletion is permanent.";
        let Some(action) = theme::alert(
            ui,
            |ui| theme::signer_alert_icon(ui, Some(p.danger)),
            &title,
            &body,
            |ui| {
                ui.checkbox(&mut pending.confirmed, check_label);
                self.session
                    .delete_buttons(ui, focused && pending.confirmed, &mut pending.buttons)
            },
        ) else {
            return;
        };
        if action == theme::Confirmation::Cancel {
            self.signer_view.deletion = None;
            self.stage = Stage::Signers;
        } else if focused
            && pending.confirmed
            && let Some(PendingDeletion { target, .. }) = self.signer_view.deletion.take()
        {
            self.stage = Stage::Signers;
            self.prepare_authentication();
            let name = &target.summary().name;
            match SignerCatalog::for_group(&self.vault.group).and_then(|catalog| {
                catalog.remove_after(name, |cached| match &target {
                    DeletionTarget::Verified(entry) => {
                        self.vault.delete_signer(name, Some(entry), cached)
                    }
                    DeletionTarget::Legacy(reviewed) => self
                        .vault
                        .delete_legacy_signer(reviewed, cached.ok_or(WalletError::PublicKey)?),
                })
            }) {
                Ok(updated) => {
                    self.signers.retain(|s| s.name != *name);
                    self.selected_signer = self.signers.first().map(|s| s.name.clone());
                    self.message = if updated {
                        String::new()
                    } else {
                        "Signer deleted. Sync to refresh the display cache.".into()
                    };
                    if self.selected_signer.is_none() {
                        self.stage = Stage::Wallets;
                    }
                }
                Err(error) if matches!(target, DeletionTarget::Legacy(_)) => {
                    self.legacy_cleanup_error(error);
                }
                Err(WalletError::PublicKey) => {
                    self.message = "This signer changed in Keychain and was not deleted. Verify or sync to review the updated public key before trying again.".into();
                }
                Err(error) => self.signer_error(target.summary(), error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_signer_offers_only_legacy_review_for_a_valid_name() {
        use crate::{test_ui, ui::tests::test_app};
        for (name, eligible) in [("test-old", true), ("Invalid account #1", false)] {
            let mut app = test_app();
            app.signers.push(SignerSummary {
                name: name.into(),
                state: State::Unavailable,
                ..SignerSummary::default()
            });
            app.stage = Stage::Signers;
            app.message = "Unable to verify signer (INVALID_ITEM).".into();
            let ctx = test_ui::context();
            let out = test_ui::padded_panel(&ctx, test_ui::screen(660., 440.), 0, |ui| {
                app.wallet_browser(ui, &ctx, true);
            });
            let labels: Vec<_> = test_ui::labels(&out).collect();
            assert_eq!(labels.contains(&"Review Legacy Signer…"), eligible);
            for forbidden in ["Delete Signer…", "Export", "Delete"] {
                assert!(!labels.contains(&forbidden));
            }
        }
    }

    #[test]
    fn legacy_confirmation_shows_the_authenticated_key_and_discards_consent_on_cancel() {
        use crate::{test_ui, ui::tests::test_app};
        let mut app = test_app();
        app.signers.push(SignerSummary {
            name: "test-old".into(),
            state: State::Unavailable,
            ..SignerSummary::default()
        });
        app.selected_signer = Some("test-old".into());
        let reviewed = LegacySigner::fixture();
        let public = reviewed.summary().public_key.clone().unwrap();
        app.begin_signer_deletion(DeletionTarget::Legacy(reviewed));
        let ctx = test_ui::context();
        let screen = || test_ui::screen(660., 440.);
        let draw = |app: &mut WalletApp, input| {
            test_ui::padded_panel(&ctx, input, 0, |ui| app.wallet_browser(ui, &ctx, true))
        };
        let out = draw(&mut app, screen());
        let labels: Vec<_> = test_ui::labels(&out).collect();
        assert!(labels.contains(&"Delete legacy signer “test-old”?"));
        assert!(labels.iter().any(|label| label.contains(&public)));
        let click = |out, label| {
            let mut input = screen();
            test_ui::click(&mut input, test_ui::text_rect(out, label).center());
            input
        };
        let out = draw(&mut app, click(&out, "Delete"));
        assert!(!app.signer_view.deletion.as_ref().unwrap().confirmed);
        let check = "I have verified the public key and understand deletion is permanent.";
        let out = draw(&mut app, click(&out, check));
        assert!(app.signer_view.deletion.as_ref().unwrap().confirmed);
        draw(&mut app, click(&out, "Cancel"));
        assert_eq!(app.stage, Stage::Signers);
        assert!(app.signer_view.deletion.is_none());
        assert_eq!(app.signers[0].state, State::Unavailable);
    }

    #[test]
    fn signer_deletion_requires_verification_and_a_cached_key() {
        use crate::{
            test_ui,
            ui::tests::{click_signer_action, signer_fixture, test_app},
        };

        let mut missing_key = signer_fixture("missing", 1, Some(Policy::SignOnly));
        missing_key.public_key = None;
        for target in [missing_key, signer_fixture("cached", 2, None)] {
            let ctx = test_ui::context();
            let mut app = test_app();
            app.stage = Stage::Signers;
            app.signers.push(target);
            click_signer_action(&mut app, &ctx, "Delete Signer…");
            assert_eq!(app.stage, Stage::Signers);
            assert!(app.signer_view.deletion.is_none());
            assert!(app.message.contains("Verify"));

            // A checked but ineligible target must also fail at render time.
            app.stage = Stage::DeleteSigner;
            app.message.clear();
            app.signer_view.deletion = Some(PendingDeletion {
                target: DeletionTarget::Verified(app.signers.remove(0)),
                confirmed: true,
                buttons: theme::ConfirmationButtons::default(),
            });
            test_ui::panel(&ctx, test_ui::screen(560., 560.), |ui| {
                app.show_delete_signer(ui, true);
            });
            assert_eq!(app.stage, Stage::Signers);
            assert!(app.signer_view.deletion.is_none());
            assert!(app.message.contains("Verify"));
        }
    }

    #[test]
    fn import_preview_caches_valid_and_invalid_edits_until_reset() {
        let mut view = SignerView::default();
        let mut calls = 0;
        for (text, valid) in [("11".repeat(32), true), ("invalid".into(), false)] {
            view.private_key.replace_with(&text);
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
            ..SignerView::default()
        };
        view.private_key.replace_with(&"11".repeat(32));
        assert!(matches!(
            view.import_preview(validated_import),
            ImportPreview::Valid { .. }
        ));
        view.private_key.insert_text("x", 0);
        assert!(matches!(view.take_import(), Err(WalletError::Input)));
        assert!(view.private_key.is_empty());
        assert!(view.preview.is_none());

        view.private_key.replace_with(&"11".repeat(32));
        assert!(matches!(
            view.import_preview(validated_import),
            ImportPreview::Valid { .. }
        ));
        view.private_key.insert_text(&"x".repeat(5000), 64);
        view.private_key.delete_char_range(64..5064);
        assert!(matches!(view.take_import(), Err(WalletError::Input)));

        view.private_key.replace_with(&"22".repeat(32));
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
        let examples = SignerExamples::new(&ed).unwrap();
        assert!(examples.snippet(Sdk::Node).contains("signWithSigner"));
        assert!(examples.snippet(Sdk::Python).contains("sign_with_signer"));
        assert!(examples.session_command(300).contains("--ttl 300"));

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
