#[cfg(test)]
mod creation_tests;
use super::{PendingNavigation, Stage, WalletApp};
use crate::{
    catalog::SignerCatalog,
    macos::AuthContext,
    model::{
        Curve, ETH_DERIVATION_PATH, SOL_DERIVATION_PATH, SignerOrigin, SignerSummary, WalletError,
        record::{Policy, Source, State},
    },
    signer::Create,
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
            exportable: false,
            delete_target: None,
            delete_confirmed: false,
        }
    }
}

impl SignerView {
    pub(super) fn reset_form(&mut self, default_wallet: Option<&str>) {
        self.exportable = false;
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
            return format!("Local Signer · {curve} · Cached source {wallet}");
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
        if entry.state == State::Unavailable {
            theme::signer_detail_header(ui, &entry.name, "Unavailable / 不可用");
            theme::footnote(
                ui,
                "This record could not be verified. The original item and cache were left untouched.",
            );
            return;
        }
        let subtitle = detail_subtitle(&entry);
        theme::signer_detail_header(ui, &entry.name, &subtitle);
        ui.add_space(14.0);

        if ui
            .add_enabled(
                !self.clipboard.has_copy(),
                egui::Button::new("Back up private key / 备份私钥"),
            )
            .on_disabled_hover_text("Finish the previous clipboard task first / 请先结束上次复制")
            .clicked()
        {
            self.clipboard_gate.set_blocked(true);
            self.export = Some(crate::export::ExportController::new(
                entry.name.clone(),
                Some(entry),
            ));
            ui.ctx().request_repaint();
            return;
        }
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
            let access = match entry.state {
                State::Verified(id) if id.policy == Policy::Exportable => {
                    "Export allowed at creation"
                }
                State::Verified(_) => "Signing only",
                State::Cached | State::Unavailable => "Verify to check permissions",
            };
            theme::field_row(ui, "Permission", RowValue::Muted(access), None);
            theme::group_separator(ui);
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
            match &entry.origin {
                Some(SignerOrigin::Random) => {
                    theme::field_row(
                        ui,
                        "Backup",
                        RowValue::Warning("Device-only random key"),
                        None,
                    );
                }
                Some(SignerOrigin::Derived { wallet, path }) => {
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
                }
                None => {
                    let kind = if matches!(entry.state,State::Verified(id) if id.source == Source::Wallet)
                    {
                        "Derived · path unknown"
                    } else {
                        "Unknown"
                    };
                    theme::field_row(ui, "Origin", RowValue::Muted(kind), None);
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
            "Keylet returns a 33-byte compressed public key and signs 32-byte digests blindly."
        } else {
            "Keylet signs raw payloads blindly without decoding transactions."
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
            if entry.public_key.is_some() && matches!(entry.state, State::Verified(_)) {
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
            ui.label(egui::RichText::new("No Local Signers").font(theme::medium_font(20.0)));
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new("Create a local signing key. Signing only is the default.")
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
        self.signers.retain(|s| s.name != summary.name);
        self.signers.push(summary);
        self.signers.sort_by(|a, b| a.name.cmp(&b.name));
    }

    fn copy_signer_field(&mut self, entry: &SignerSummary, field: SignerCopyField) {
        self.prepare_authentication();
        let context = AuthContext::new(
            &format!(
                "verify and copy the public key of local signer {}",
                entry.name
            ),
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
        self.message = format!("Unable to verify local signer ({error}).");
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

    pub(super) fn show_new_signer(&mut self, ui: &mut egui::Ui) {
        let before = self.signer_view.request();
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
        if before != self.signer_view.request() {
            self.signer_view.exportable = false;
        }
        ui.add_enabled_ui(crate::lab::ENABLED, |ui| {
            ui.checkbox(
                &mut self.signer_view.exportable,
                "Allow future private key export / 允许今后导出私钥",
            );
        });
        if !crate::lab::ENABLED {
            theme::hint(
                ui,
                "Export unavailable pending device verification / 待设备验证，暂不可导出",
            );
        }
        theme::hint(
            ui,
            "Signing only by default. The same seed, curve and equivalent path may produce the same key. Wallet bridge access is independent. 默认只签，创建后不可更改。同种子、曲线和等价路径可产生同一密钥。Wallet bridge 权限独立。",
        );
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
        let request = self.signer_view.request();
        self.signer_view.exportable = false;
        self.prepare_authentication();
        match request.execute(&self.vault) {
            Ok(created) => {
                self.remember_signer(created.summary);
                self.select_signer(request.name);
                if !created.cached {
                    self.message = "Signer created. The display cache could not be updated. Sync instead of creating again.".into();
                }
            }
            Err(WalletError::Cancelled) => {
                self.message = "Cancelled. No signer created. / 已取消，未创建签名条目。".into();
            }
            Err(WalletError::Duplicate) => {
                self.message = "That signer already exists. Nothing was overwritten.".into();
            }
            Err(error) => self.message = format!("Unable to create local signer ({error})."),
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
            self.message = "Verify this local signer from Keychain before deleting so its public key can be confirmed.".into();
            self.stage = Stage::Signers;
            return;
        };
        let p = theme::palette(ui);
        let title = format!("Delete local signer “{}”?", target.name);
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
                    self.message = "This local signer changed in Keychain and was not deleted. Verify or sync to review the updated public key before trying again.".into();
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
