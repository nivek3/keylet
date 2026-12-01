use super::phrase::{
    MIN_RECOVERY_CARD_HEIGHT, SEED_CLIPBOARD_NOTICE, SEED_COPY_ERROR, backup_buttons,
    backup_fields, phrase_card, secret_field,
};
use super::{Session, Stage, WalletApp};
use crate::{
    catalog::Catalog,
    macos,
    model::{
        Curve, DEFAULT_ETH_PATH, DEFAULT_SOL_PATH, PendingWallet, Result, StoredWallet,
        WalletError, WalletSetup, WalletSummary, check_passphrase, derive, normalize,
    },
    theme::{self, WalletChoice},
};
use eframe::egui::{self, Id, ViewportCommand};
use zeroize::Zeroize;

pub(super) fn curve_selector(ui: &mut egui::Ui, curve: &mut Curve) -> egui::Response {
    egui::Frame::new()
        .fill(theme::SELECTED)
        .corner_radius(8)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (value, label) in [(Curve::Secp256k1, "Ethereum"), (Curve::Ed25519, "Solana")] {
                    let selected = *curve == value;
                    let response = ui.add(
                        egui::Button::new(if selected {
                            egui::RichText::new(label).font(theme::medium_font(13.0))
                        } else {
                            egui::RichText::new(label)
                        })
                        .selected(selected)
                        .min_size(egui::vec2(110.0, 24.0))
                        .fill(if selected {
                            theme::SURFACE
                        } else {
                            theme::TRANSPARENT
                        })
                        .stroke(if selected {
                            egui::Stroke::new(1.0_f32, theme::BORDER)
                        } else {
                            egui::Stroke::NONE
                        })
                        .corner_radius(6),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::RadioButton,
                            ui.is_enabled(),
                            selected,
                            label,
                        )
                    });
                    theme::focus_ring(ui, response.rect, response.has_focus());
                    if response.clicked() {
                        *curve = value;
                    }
                }
            });
        })
        .response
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
    let mut choice = None;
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
                    let (choice, glyph) = match setup {
                        WalletSetup::Create => (theme::WalletChoice::Create, "+"),
                        WalletSetup::Import => (theme::WalletChoice::Import, "↓"),
                    };
                    theme::alert_icon(ui, theme::choice_tile(choice), glyph, None);
                },
                match setup {
                    WalletSetup::Create => "Discard wallet setup?",
                    WalletSetup::Import => "Discard import?",
                },
                "The details you entered for this wallet won\u{2019}t be kept.",
                |ui| {
                    let (discard, keep) =
                        theme::alert_buttons(ui, "Keep editing", "Discard", true, true);
                    if keep {
                        choice = Some(false);
                    }
                    if discard {
                        choice = Some(true);
                    }
                },
            );
        });
    if choice.is_none() && response.should_close() {
        Some(false)
    } else {
        choice
    }
}

impl WalletApp {
    fn prepare(&mut self) -> Result<()> {
        let request = self.request();
        request.validate()?;
        check_passphrase(
            &self.passphrase,
            &self.repeated_passphrase,
            self.no_passphrase,
        )?;
        let words = if self.setup == WalletSetup::Create {
            macos::generate_mnemonic()?
        } else {
            normalize(&self.mnemonic)
        };
        let wallet = StoredWallet {
            version: 1,
            mnemonic: words.to_string(),
            passphrase: self.passphrase.to_string(),
        };
        let pair = derive(
            &wallet,
            &request,
            if self.setup == WalletSetup::Create {
                None
            } else {
                Some(&self.expected)
            },
        )?;
        self.public_key = pair.public_key;
        self.identifier = pair.identifier;
        self.pending = Some(PendingWallet::new(wallet, self.setup));
        if self.setup == WalletSetup::Create {
            self.mnemonic.zeroize();
            self.passphrase.zeroize();
            self.repeated_passphrase.zeroize();
            self.stage = Stage::Reveal;
            Ok(())
        } else {
            // Keep the form inputs for retry and drop the extra prepared copy.
            let result = self.save();
            self.pending = None;
            result
        }
    }

    fn save(&mut self) -> Result<()> {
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
            serde_json::json!({"name":self.name,"curve":self.curve.name(),"path":self.path,"publicKey":self.public_key,"address":self.identifier})
        } else {
            serde_json::json!({"name":self.name,"curve":self.curve.name(),"path":self.path,"publicKey":self.public_key})
        };
        let output = if self.session == Session::Import {
            crate::emit(&metadata)
        } else {
            Ok(())
        };
        self.message = saved_message(indexed, output);
        self.stage = Stage::Success;
        self.search.clear();
        self.selected_wallet = Some(self.name.clone());
        self.cli_result.set(Some(output));
        Ok(())
    }

    pub(super) fn show_welcome(&mut self, ui: &mut egui::Ui) {
        let mut choice = None;
        let card_width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
        ui.horizontal(|ui| {
            if theme::wallet_choice(ui, card_width, WalletChoice::Create).clicked() {
                choice = Some(WalletChoice::Create);
            }
            if theme::wallet_choice(ui, card_width, WalletChoice::Import).clicked() {
                choice = Some(WalletChoice::Import);
            }
        });
        if let Some(choice) = choice {
            self.setup = match choice {
                WalletChoice::Create => WalletSetup::Create,
                WalletChoice::Import => WalletSetup::Import,
            };
            self.no_passphrase = false;
            self.name.clear();
            self.expected.clear();
            self.curve = Curve::Secp256k1;
            self.path = DEFAULT_ETH_PATH.into();
            self.message.clear();
            self.stage = Stage::Details;
        }
    }

    pub(super) fn show_details(&mut self, ui: &mut egui::Ui) {
        let previous = self.curve;
        curve_selector(ui, &mut self.curve);
        ui.add_space(8.0);
        if self.curve != previous {
            self.expected.clear();
            self.path = if self.curve == Curve::Secp256k1 {
                DEFAULT_ETH_PATH.into()
            } else {
                DEFAULT_SOL_PATH.into()
            };
        }
        theme::public_field(ui, "Wallet name", &mut self.name, 64);
        theme::public_field(
            ui,
            if self.curve == Curve::Ed25519 {
                "Hardened path"
            } else {
                "Path"
            },
            &mut self.path,
            128,
        );
        if self.setup == WalletSetup::Import {
            theme::public_field(
                ui,
                if self.curve == Curve::Secp256k1 {
                    "Ethereum address"
                } else {
                    "Ed25519 public key (hex)"
                },
                &mut self.expected,
                66,
            );
        }
        ui.add_space(12.0);
        let (_, next) = theme::button_bar(ui, &[], &[theme::Action::primary("Continue")]);
        if next[0] {
            let result = if self.setup == WalletSetup::Create {
                self.request().validate()
            } else {
                self.request().validate_identifier(&self.expected)
            };
            match result {
                Ok(()) => {
                    self.message.clear();
                    self.stage = Stage::Secrets;
                }
                Err(error) => self.message = error.user_message().into(),
            }
        }
    }

    pub(super) fn show_secrets(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        if self.session == Session::Import {
            theme::hint(ui, &format!("{} · {}", self.curve.name(), self.path));
        }
        if focused {
            if self.setup == WalletSetup::Import {
                secret_field(ui, "English seed phrase", "mnemonic", &mut self.mnemonic);
            }
            secret_field(
                ui,
                "Passphrase (optional)",
                "passphrase",
                &mut self.passphrase,
            );
            secret_field(
                ui,
                "Confirm passphrase",
                "repeat-passphrase",
                &mut self.repeated_passphrase,
            );
            ui.checkbox(&mut self.no_passphrase, "No passphrase");
            theme::hint(ui, "A BIP-39 passphrase changes the wallet. Spaces count.");
        } else {
            ui.label("Focus this window to enter wallet secrets.");
        }
        let (next, cancel) = theme::actions(
            ui,
            "Cancel",
            match self.setup {
                WalletSetup::Create => "Continue",
                WalletSetup::Import => "Import",
            },
        );
        if next
            && focused
            && let Err(error) = self.prepare()
        {
            self.message = error.user_message().into();
        }
        if cancel {
            if self.session == Session::Import {
                self.cli_result.set(Some(Err(WalletError::Cancelled)));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            self.back();
        }
    }

    pub(super) fn show_reveal(&mut self, ui: &mut egui::Ui) {
        // The words stay masked until asked for, like the wallet's Seed phrase page.
        let card = theme::group(ui, |ui| phrase_card(ui, None, MIN_RECOVERY_CARD_HEIGHT));
        theme::footnote(
            ui,
            if self.clipboard.has_copy() {
                SEED_CLIPBOARD_NOTICE
            } else {
                "Write the words down in order and keep them offline. \
                 Anyone with them can take your funds."
            },
        );
        ui.add_space(16.0);
        let (reveal, cancel) = backup_buttons(ui, None, "Show");
        if reveal || card.inner.clicked() {
            self.message.clear();
            self.stage = Stage::Backup;
        }
        if cancel {
            self.back();
        }
    }

    pub(super) fn show_backup(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let phrase = self
            .pending
            .as_ref()
            .filter(|_| focused)
            .map(PendingWallet::phrase);
        theme::group(ui, |ui| phrase_card(ui, phrase, MIN_RECOVERY_CARD_HEIGHT));
        let hide = theme::footnote_action(
            ui,
            if !focused {
                "Seed phrase hidden while this window is inactive."
            } else if self.clipboard.has_copy() {
                SEED_CLIPBOARD_NOTICE
            } else {
                "Write the words down in order and keep them offline."
            },
            "Hide",
        )
        .clicked();
        ui.add_space(16.0);
        let copy_label = if self.clipboard.has_copy() {
            "Copied"
        } else {
            "Copy"
        };
        let (next, cancel, copy) = {
            let mut copy = false;
            let (next, cancel) =
                backup_buttons(ui, Some((copy_label, focused, &mut copy)), "Continue");
            (next, cancel, copy)
        };
        if copy
            && focused
            && let Some(pending) = &self.pending
        {
            match self.clipboard.copy(pending.phrase()) {
                Ok(()) => {
                    self.message.clear();
                    ctx.request_repaint();
                }
                Err(_) => self.message = SEED_COPY_ERROR.into(),
            }
        }
        if next && focused {
            self.message.clear();
            self.clipboard.clear();
            self.backup_confirmation.shuffle();
            self.stage = Stage::Confirm;
        }
        if hide {
            // Masks the words only; a copy stays until its 60-second clear.
            self.message.clear();
            self.stage = Stage::Reveal;
        }
        if cancel {
            self.back();
        }
    }

    pub(super) fn show_confirm(&mut self, ui: &mut egui::Ui, focused: bool) {
        if focused {
            ui.label("Match each word to its number.");
            ui.add_space(8.0);
            backup_fields(ui, &mut self.backup_confirmation);
        } else {
            ui.label("Focus this window to enter your backup.");
        }
        ui.add_space(16.0);
        let (save, skip, cancel) = theme::backup_actions(ui);
        if (save || skip) && focused {
            let confirmation = if skip {
                self.pending
                    .as_mut()
                    .ok_or(WalletError::Input)
                    .map(PendingWallet::skip_backup)
            } else {
                self.backup_confirmation.phrase().and_then(|phrase| {
                    self.pending
                        .as_mut()
                        .ok_or(WalletError::Input)?
                        .confirm(&phrase)
                })
            };
            let result = confirmation.and_then(|()| self.save());
            match result {
                Err(WalletError::Input) if !skip => {
                    self.message = "Check each word against its number. Nothing was saved.".into();
                }
                Err(error) => self.message = error.user_message().into(),
                Ok(()) => {}
            }
        }
        if cancel {
            self.back();
        }
    }

    pub(super) fn show_success(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        theme::hint(ui, &format!("{} · {}", self.curve.name(), self.path));
        theme::label(ui, "Public key");
        ui.label(egui::RichText::new(&self.public_key).monospace());
        if self.curve == Curve::Secp256k1 {
            theme::label(ui, "Address");
            ui.label(egui::RichText::new(&self.identifier).monospace());
        }
        ui.add_space(12.0);
        let (_, done) = theme::button_bar(ui, &[], &[theme::Action::primary("Done")]);
        if done[0] {
            if self.session == Session::Import {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                self.back();
            }
        }
    }
}
