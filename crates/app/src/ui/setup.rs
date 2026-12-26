use super::phrase::{
    MIN_RECOVERY_CARD_HEIGHT, PASSPHRASE_IDS, PREVIEW_BACKUP_NOTICE, SEED_CLIPBOARD_NOTICE,
    SEED_COPY_ERROR, backup_fields, phrase_card, secret_field, track_secret_edit,
};
use super::{Session, Stage, WalletApp, WalletOutcome};
use crate::{
    catalog::Catalog,
    macos,
    model::{
        Curve, ETH_DERIVATION_PATH, PendingWallet, Result, StoredWallet, WalletError, WalletSetup,
        WalletSummary, account_path, check_passphrase, derive,
    },
    theme::{self, Action},
};
use eframe::egui::{self, Id, ViewportCommand};
use std::time::Instant;
use zeroize::{Zeroize, Zeroizing};

const IDENTIFIER_INPUT_LIMIT: usize = 128;

pub(super) fn path_label(curve: Curve) -> &'static str {
    match curve {
        Curve::Secp256k1 => "Path",
        Curve::Ed25519 => "Hardened path",
    }
}

pub(super) fn curve_selector(
    ui: &mut egui::Ui,
    curve: &mut Curve,
    path: &mut String,
) -> egui::Response {
    let response = theme::segmented(
        ui,
        &[(Curve::Secp256k1, "Ethereum"), (Curve::Ed25519, "Solana")],
        curve,
        110.0,
    );
    if response.changed() {
        *path = account_path(*curve, 0);
    }
    response
}

pub(super) fn saved_message(indexed: bool, output: Result<()>) -> String {
    let mut message = String::new();
    if !indexed {
        message.push_str("Wallet saved in Keychain, but the wallet list could not be updated. Use Sync from Keychain to repair it.");
    }
    if output.is_err() {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str("Wallet saved in Keychain, but the command-line result could not be delivered. Do not import it again.");
    }
    message
}

pub(super) fn discard_wallet_dialog(ctx: &egui::Context, setup: WalletSetup) -> Option<bool> {
    let response = egui::Modal::new(Id::new("discard-wallet-setup"))
        .frame(
            egui::Frame::popup(&ctx.style())
                .inner_margin(egui::Margin::same(22))
                .corner_radius(14),
        )
        .backdrop_color(egui::Color32::from_black_alpha(76))
        .show(ctx, |ui| {
            ui.set_width(380.0);
            theme::alert(
                ui,
                |ui| {
                    let glyph = if setup == WalletSetup::Create {
                        "+"
                    } else {
                        "↓"
                    };
                    theme::alert_icon(ui, theme::choice_tile(setup), glyph, None);
                },
                match setup {
                    WalletSetup::Create => "Discard wallet setup?",
                    WalletSetup::Import => "Discard import?",
                },
                "The details you entered for this wallet won\u{2019}t be kept.",
                |ui| {
                    let clicks = theme::destructive_buttons(ui, "Keep editing", "Discard", true);
                    (clicks.default || clicks.secondary).then_some(clicks.default)
                },
            )
        });
    response
        .inner
        .or_else(|| response.should_close().then_some(false))
}

#[derive(Default)]
pub(super) struct ImportDraftGuard {
    pub(super) phrase_failed: bool,
    pub(super) failed_passphrases: [bool; 2],
}

impl ImportDraftGuard {
    pub(super) fn record_passphrase_paste(&mut self, index: usize, result: Result<()>) {
        self.failed_passphrases[index] = result.is_err();
    }

    fn input_blocked(&self, pending: bool) -> bool {
        pending || self.failed_passphrases.contains(&true)
    }

    fn submit_blocked(&self, pending: bool) -> bool {
        self.phrase_failed || self.input_blocked(pending)
    }

    fn passphrase_field(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        label: &str,
        value: &mut Zeroizing<String>,
    ) {
        let failed = &mut self.failed_passphrases[index];
        let (_, before) = track_secret_edit(value, *failed, |buffer| {
            secret_field(ui, label, PASSPHRASE_IDS[index], buffer)
        });
        if before.is_some_and(|old| old != *value) {
            *failed = false;
        }
    }
}

impl WalletApp {
    pub(super) fn paste_phrase(&mut self, index: usize, text: Option<&str>) -> Result<()> {
        let result = text.ok_or(WalletError::Input).and_then(|text| {
            self.mnemonic
                .paste(index, text, self.import_guard.phrase_failed)
        });
        self.import_guard.phrase_failed = result.is_err();
        result
    }

    pub(super) fn import_phrase(&self) -> Result<Zeroizing<String>> {
        if self.import_guard.phrase_failed {
            return Err(WalletError::Mnemonic);
        }
        self.mnemonic.phrase()
    }

    pub(super) fn import_paste_blocked(&self) -> bool {
        self.setup == WalletSetup::Import
            && self
                .import_guard
                .submit_blocked(self.import_input.has_pending())
    }

    fn expected_identifier(&self) -> Option<&str> {
        // At the field limit a suffix may have been truncated. Never trim
        // such a value into a valid address or an empty optional field.
        let expected = if self.expected.len() >= IDENTIFIER_INPUT_LIMIT {
            self.expected.as_str()
        } else {
            self.expected.trim()
        };
        (self.setup == WalletSetup::Import && !expected.is_empty()).then_some(expected)
    }

    pub(super) fn prepare_wallet(&mut self) -> Result<StoredWallet> {
        let request = self.request();
        request.validate()?;
        // Report passphrase and pending-input errors before mnemonic errors.
        if self.setup == WalletSetup::Import
            && self
                .import_guard
                .input_blocked(self.import_input.has_pending())
        {
            return Err(WalletError::Input);
        }
        check_passphrase(
            &self.passphrase,
            &self.repeated_passphrase,
            self.no_passphrase,
        )?;
        let mut words = if self.setup == WalletSetup::Create {
            macos::generate_mnemonic()?
        } else {
            self.import_phrase()?
        };
        let wallet = StoredWallet {
            version: 1,
            mnemonic: std::mem::take(&mut *words),
            // Keep the form value available for retry after derivation or save errors.
            passphrase: self.passphrase.to_string(),
        };
        let pair = derive(&wallet, &request, self.expected_identifier())?;
        self.public_key = pair.public_key;
        self.identifier = pair.identifier;
        Ok(wallet)
    }

    fn submit_secrets(&mut self) -> Result<()> {
        let wallet = self.prepare_wallet()?;
        self.pending = Some(PendingWallet::new(wallet, self.setup));
        if self.setup == WalletSetup::Create {
            self.passphrase.zeroize();
            self.repeated_passphrase.zeroize();
            self.message.clear();
            self.stage = Stage::Reveal;
            Ok(())
        } else {
            // Keep the form inputs for retry and drop the extra prepared copy.
            let result = self.save(WalletOutcome::Imported);
            self.pending = None;
            result
        }
    }

    fn save(&mut self, outcome: WalletOutcome) -> Result<()> {
        self.prepare_authentication();
        let wallet = self
            .pending
            .as_ref()
            .ok_or(WalletError::Input)?
            .for_save()?;
        let summary = WalletSummary::from_wallet(&self.name, wallet, &[])?;
        self.vault.insert(&summary, wallet)?;
        let indexed = Catalog::for_group(&self.vault.group)
            .and_then(|c| c.upsert(summary.clone()))
            .is_ok();
        self.wallets.retain(|entry| entry.name != summary.name);
        self.wallets.push(summary);
        self.wallets.sort_by(|a, b| a.name.cmp(&b.name));
        self.wipe_draft();
        let metadata = if self.curve == Curve::Secp256k1 {
            serde_json::json!({"name":self.name,"curve":self.curve,"path":self.path,"publicKey":self.public_key,"address":self.identifier})
        } else {
            serde_json::json!({"name":self.name,"curve":self.curve,"path":self.path,"publicKey":self.public_key})
        };
        let output = if self.session == Session::Import {
            crate::emit(&metadata)
        } else {
            Ok(())
        };
        self.message = saved_message(indexed, output);
        self.stage = Stage::Success(outcome);
        self.clear_search();
        self.selected_wallet = Some(self.name.clone());
        self.cli_result.set(Some(output));
        Ok(())
    }

    pub(super) fn show_welcome(&mut self, ui: &mut egui::Ui) {
        let mut choice = None;
        let width = ui.available_width();
        let card_width = ((width - ui.spacing().item_spacing.x) / 2.0).floor();
        ui.horizontal(|ui| {
            for setup in [WalletSetup::Create, WalletSetup::Import] {
                if theme::wallet_choice(ui, card_width, setup).clicked() {
                    choice = Some(setup);
                }
            }
        });
        ui.add_space(10.0);
        if theme::signer_choice(ui, width).clicked() {
            self.start_new_signer();
            return;
        }
        if let Some(setup) = choice {
            self.start_wallet_setup(setup);
        }
    }

    pub(super) fn start_wallet_setup(&mut self, setup: WalletSetup) {
        self.wipe_draft();
        self.setup = setup;
        self.no_passphrase = false;
        self.advanced_details = false;
        self.name.clear();
        self.expected.clear();
        self.curve = Curve::Secp256k1;
        self.path = ETH_DERIVATION_PATH.into();
        self.message.clear();
        self.stage = Stage::Details;
    }

    pub(super) fn show_details(&mut self, ui: &mut egui::Ui) {
        let steps: &[&str] = match self.setup {
            WalletSetup::Create => &["Setup", "Passphrase", "Backup", "Verify"],
            WalletSetup::Import => &["Setup", "Secrets", "Done"],
        };
        theme::stepper(ui, steps, 0);
        if self.setup == WalletSetup::Create {
            theme::public_field(ui, "Wallet name", &mut self.name, 64);
            theme::hint(
                ui,
                "Ethereum and Solana indices 0–9 are cached automatically on creation.",
            );
            ui.add_space(6.0);
            let p = theme::palette(ui);
            let label = if self.advanced_details {
                "▾ Advanced preview options"
            } else {
                "▸ Advanced preview options"
            };
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(label).size(12.0).color(p.accent_text))
                        .frame(false),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.advanced_details = !self.advanced_details;
            }
            if self.advanced_details {
                ui.add_space(6.0);
                curve_selector(ui, &mut self.curve, &mut self.path);
                ui.add_space(6.0);
                theme::public_field(ui, path_label(self.curve), &mut self.path, 128);
            }
        } else {
            if curve_selector(ui, &mut self.curve, &mut self.path).changed() {
                self.expected.clear();
            }
            ui.add_space(8.0);
            theme::public_field(ui, "Wallet name", &mut self.name, 64);
            theme::public_field(ui, path_label(self.curve), &mut self.path, 128);
            theme::public_field(
                ui,
                if self.curve == Curve::Secp256k1 {
                    "Ethereum address (optional)"
                } else {
                    "Ed25519 public key (hex, optional)"
                },
                &mut self.expected,
                IDENTIFIER_INPUT_LIMIT,
            );
        }
        ui.add_space(12.0);
        if theme::button_bar(ui, None, None, Action::primary("Continue")).default {
            let request = self.request();
            if let Err(error) = request.validate() {
                self.message = error.user_message().into();
            } else if let Some(expected) = self.expected_identifier()
                && request.validate_identifier(expected).is_err()
            {
                self.message = match self.curve {
                    Curve::Secp256k1 => "Enter a 0x-prefixed Ethereum address or leave it blank.",
                    Curve::Ed25519 => "Enter a 0x-prefixed Ed25519 public key or leave it blank.",
                }
                .into();
            } else {
                self.message.clear();
                self.stage = Stage::Secrets;
            }
        }
    }

    pub(super) fn show_secrets(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        if self.session != Session::Import {
            let steps: &[&str] = match self.setup {
                WalletSetup::Create => &["Setup", "Passphrase", "Backup", "Verify"],
                WalletSetup::Import => &["Setup", "Secrets", "Done"],
            };
            theme::stepper(ui, steps, 1);
        }
        if self.session == Session::Import {
            theme::hint(ui, &format!("{} · {}", self.curve, self.path));
        }
        if focused {
            let importing = self.setup == WalletSetup::Import;
            if importing {
                self.apply_import_commands(ctx);
                self.mnemonic.show(ui, &mut self.import_guard.phrase_failed);
            }
            for (index, (label, value)) in [
                ("Passphrase (optional)", &mut self.passphrase),
                ("Confirm passphrase", &mut self.repeated_passphrase),
            ]
            .into_iter()
            .enumerate()
            {
                self.import_guard.passphrase_field(ui, index, label, value);
                if importing && self.import_guard.failed_passphrases[index] {
                    theme::footnote_tinted(
                        ui,
                        "Paste failed. Paste again or edit this field to continue.",
                        theme::palette(ui).danger_ink,
                    );
                }
            }
            if ui
                .checkbox(&mut self.no_passphrase, "No passphrase")
                .changed()
                && self.no_passphrase
                && self.passphrase.is_empty()
                && self.repeated_passphrase.is_empty()
            {
                self.import_guard.failed_passphrases = [false; 2];
            }
            let p = theme::palette(ui);
            if !self.no_passphrase && !self.passphrase.is_empty() {
                theme::footnote_tinted(
                    ui,
                    "A BIP-39 passphrase derives a completely different wallet. Spaces count. It is not your Mac login password.",
                    p.amber,
                );
            } else {
                theme::hint(ui, "A BIP-39 passphrase changes the wallet. Spaces count.");
            }
        } else {
            self.mnemonic.visible_until = None;
            ui.label("Focus this window to enter wallet secrets.");
        }
        ui.add_space(20.0);
        let primary = match self.setup {
            WalletSetup::Create => "Continue",
            WalletSetup::Import => "Import",
        };
        let can_submit = !self.import_paste_blocked();
        let clicks = theme::button_bar(
            ui,
            None,
            Some("Cancel"),
            Action::primary(primary).enabled(can_submit),
        );
        if clicks.secondary {
            if self.session == Session::Import {
                self.cli_result.set(Some(Err(WalletError::Cancelled)));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            self.show_wallets();
        } else if clicks.default
            && focused
            && let Err(error) = self.submit_secrets()
        {
            self.message = error.user_message().into();
        }
    }

    fn save_without_verification(&mut self) {
        let Some(pending) = &mut self.pending else {
            self.message = WalletError::Input.user_message().into();
            return;
        };
        pending.skip_backup();
        if let Err(error) = self.save(WalletOutcome::BackupSkipped) {
            self.message = error.user_message().into();
        }
    }

    pub(super) fn show_reveal(&mut self, ui: &mut egui::Ui, focused: bool) {
        theme::stepper(ui, &["Setup", "Passphrase", "Backup", "Verify"], 2);
        // The words stay masked until asked for, like the wallet's Seed phrase page.
        let card = theme::group(ui, |ui| phrase_card(ui, None, MIN_RECOVERY_CARD_HEIGHT));
        ui.add_space(16.0);
        let later = Action::secondary("Skip").enabled(focused);
        let clicks = theme::backup_buttons(ui, Some(later), "Show");
        theme::footnote(
            ui,
            if self.copied == Some("Seed phrase") && self.clipboard.has_copy() {
                SEED_CLIPBOARD_NOTICE
            } else {
                "Skip saves this wallet now. You can back up later from wallet details. \
                 Without a backup, losing this Mac could mean losing your wallet."
            },
        );
        if clicks.secondary {
            self.show_wallets();
        } else if focused && clicks.leading {
            self.save_without_verification();
        } else if focused && (clicks.default || card.inner.clicked()) {
            self.message.clear();
            self.backup_visible_until = Some(Instant::now() + super::phrase::REVEAL_DURATION);
            self.stage = Stage::Backup;
        }
    }

    pub(super) fn show_backup(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        if !focused
            || self
                .backup_visible_until
                .is_none_or(|end| Instant::now() >= end)
        {
            self.backup_visible_until = None;
            self.stage = Stage::Reveal;
            // A click intended for Continue must never activate Skip on the new page.
            ui.add_enabled_ui(false, |ui| self.show_reveal(ui, false));
            ctx.request_repaint();
            return;
        }
        theme::stepper(ui, &["Setup", "Passphrase", "Backup", "Verify"], 2);
        let phrase = self.pending.as_ref().map(PendingWallet::phrase);
        theme::group(ui, |ui| phrase_card(ui, phrase, MIN_RECOVERY_CARD_HEIGHT));
        ui.add_space(16.0);
        let clicks = theme::button_bar(
            ui,
            Some(Action::primary("Continue")),
            Some("Cancel"),
            Action::secondary("Hide"),
        );
        let copy = if macos::Clipboard::CAN_COPY_PHRASE {
            let copied = self.copied == Some("Seed phrase") && self.clipboard.has_copy();
            theme::footnote_action(
                ui,
                if copied {
                    SEED_CLIPBOARD_NOTICE
                } else {
                    "Write the words down in order and keep them offline."
                },
                if copied { "Copied" } else { "Copy" },
            )
            .clicked()
        } else {
            theme::footnote(ui, PREVIEW_BACKUP_NOTICE);
            false
        };
        if copy && let Some(pending) = &self.pending {
            match self.clipboard.copy_phrase(pending.phrase()) {
                Ok(()) => {
                    self.copied = Some("Seed phrase");
                    self.message.clear();
                    ctx.request_repaint();
                }
                Err(_) => self.message = SEED_COPY_ERROR.into(),
            }
        }
        if clicks.leading {
            self.backup_visible_until = None;
            self.message.clear();
            self.clipboard.clear();
            self.backup_confirmation.shuffle();
            self.stage = Stage::Confirm;
        }
        if clicks.default {
            self.backup_visible_until = None;
            // Masks the words only; a copy stays until its 60-second clear.
            self.message.clear();
            self.stage = Stage::Reveal;
        }
        if clicks.secondary {
            self.show_wallets();
        }
    }

    pub(super) fn show_confirm(&mut self, ui: &mut egui::Ui, focused: bool) {
        theme::stepper(ui, &["Setup", "Passphrase", "Backup", "Verify"], 3);
        if focused {
            ui.label("Match each word to its number.");
            ui.add_space(8.0);
            backup_fields(ui, &mut self.backup_confirmation);
        } else {
            ui.label("Focus this window to enter your backup.");
        }
        ui.add_space(16.0);
        let clicks = theme::backup_buttons(ui, Some(Action::secondary("Skip & save")), "Save");
        if clicks.secondary {
            self.show_wallets();
        } else if focused && clicks.leading {
            self.save_without_verification();
        } else if focused && clicks.default {
            let confirmation = self.backup_confirmation.phrase().and_then(|phrase| {
                self.pending
                    .as_mut()
                    .ok_or(WalletError::Input)?
                    .confirm(&phrase)
            });
            match confirmation.and_then(|()| self.save(WalletOutcome::BackupVerified)) {
                Err(WalletError::Input) => {
                    self.message = "Check each word against its number. Nothing was saved.".into();
                }
                Err(error) => self.message = error.user_message().into(),
                Ok(()) => {}
            }
        }
    }

    pub(super) fn show_success(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        outcome: WalletOutcome,
    ) {
        match outcome {
            WalletOutcome::BackupVerified => {
                theme::footnote(ui, "Backup complete.");
            }
            WalletOutcome::BackupSkipped => {
                theme::footnote(
                    ui,
                    "To back up later, open Seed Phrase in wallet details and authenticate with macOS.",
                );
            }
            WalletOutcome::Imported => {}
        }
        theme::hint(ui, &format!("{} · {}", self.curve, self.path));
        theme::label(ui, "Public key");
        ui.label(egui::RichText::new(&self.public_key).monospace());
        if self.curve == Curve::Secp256k1 {
            theme::label(ui, "Address");
            ui.label(egui::RichText::new(&self.identifier).monospace());
        }
        ui.add_space(12.0);
        if theme::button_bar(ui, None, None, Action::primary("Done")).default {
            if self.session == Session::Import {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                self.show_wallets();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;

    #[test]
    fn only_a_net_edit_or_successful_paste_repairs_each_password() {
        let mut guard = ImportDraftGuard::default();
        for i in 0..2 {
            guard.record_passphrase_paste(i, Err(WalletError::Input));
        }
        let mut value = Zeroizing::new("old".into());
        let ctx = test_ui::context();
        let screen = || test_ui::screen(460., 200.);
        let mut draw = |guard: &mut ImportDraftGuard, input| {
            test_ui::panel(&ctx, input, |ui| {
                guard.passphrase_field(ui, 0, "Password", &mut value);
            });
        };
        draw(&mut guard, screen());
        ctx.memory_mut(|m| m.request_focus(Id::new(PASSPHRASE_IDS[0])));
        let mut replace = screen();
        replace.events.push(egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        replace.events.push(egui::Event::Text("old".into()));
        draw(&mut guard, replace);
        assert_eq!(guard.failed_passphrases, [true, true]);
        let mut edit = screen();
        edit.events.push(egui::Event::Text("x".into()));
        draw(&mut guard, edit);
        assert_eq!(guard.failed_passphrases, [false, true]);
        assert!(guard.submit_blocked(false));
        guard.record_passphrase_paste(1, Ok(()));
        assert!(!guard.submit_blocked(false));
        assert!(guard.submit_blocked(true));
    }
}
