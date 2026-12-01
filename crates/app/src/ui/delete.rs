use super::{Session, WalletApp};
use crate::{catalog::Catalog, model::WalletError, theme};
use eframe::egui::{self, ViewportCommand};
use std::io::Write;

const DELETE_INDEX_WARNING: &str = "A wallet was deleted from Keychain, but the wallet list could not be updated. Use Sync from Keychain to repair it.";

impl WalletApp {
    pub(super) fn show_delete(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let mut cancel = false;
        let mut delete = false;
        if let Some(plan) = &mut self.deletion {
            let single = plan.remaining.len() == 1;
            let title = match plan.remaining.as_slice() {
                [name] => format!("Delete \u{201c}{name}\u{201d}?"),
                names => format!("Delete {} wallets?", names.len()),
            };
            let body = if single {
                "Its seed phrase will be removed from Keychain on this Mac. \
                 Only your offline backup can restore it."
            } else {
                "Their seed phrases will be removed from Keychain on this Mac. \
                 Each wallet asks for authentication; if you stop, earlier deletions still apply."
            };
            let first = plan.remaining.first().cloned().unwrap_or_default();
            theme::alert(
                ui,
                |ui| {
                    if single {
                        theme::wallet_alert_icon(ui, &first, Some(theme::DANGER));
                    } else {
                        let count = plan.remaining.len().to_string();
                        theme::alert_icon(ui, theme::MUTED, &count, Some(theme::DANGER));
                    }
                },
                &title,
                body,
                |ui| {
                    if plan.deleted > 0 {
                        theme::hint(
                            ui,
                            &format!(
                                "{} deleted · {} remaining",
                                plan.deleted,
                                plan.remaining.len()
                            ),
                        );
                    }
                    if !single {
                        for name in &plan.remaining {
                            ui.label(egui::RichText::new(name).color(theme::MUTED));
                        }
                    }
                    ui.checkbox(
                        &mut plan.confirmed,
                        "I have an offline backup and understand deletion is permanent.",
                    );
                    let ready = focused && plan.confirmed;
                    (delete, cancel) = theme::alert_buttons(ui, "Cancel", "Delete", true, ready);
                },
            );
        }
        if cancel {
            if self.session == Session::Delete {
                self.cli_result.set(Some(Err(WalletError::Cancelled)));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                self.return_to_wallets();
            }
        }
        if delete && focused {
            self.finish_delete(ctx);
        }
    }

    fn finish_delete(&mut self, ctx: &egui::Context) {
        self.prepare_authentication();
        let vault = &self.vault;
        let wallets = &mut self.wallets;
        let mut index_failed = false;
        let result = self
            .deletion
            .as_mut()
            .ok_or(WalletError::Input)
            .and_then(|plan| {
                plan.execute(|name| {
                    vault.delete_authenticated(name)?;
                    wallets.retain(|entry| entry.name != name);
                    if Catalog::for_group(&vault.group)
                        .and_then(|c| c.remove(name))
                        .is_err()
                    {
                        index_failed = true;
                    }
                    Ok(())
                })
            });
        match result {
            Ok(()) if self.session == Session::Delete => {
                if index_failed {
                    let _ = writeln!(std::io::stderr(), "{DELETE_INDEX_WARNING}");
                }
                let output = crate::emit(&serde_json::json!({"name":self.name}));
                self.cli_result.set(Some(output));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Ok(()) => self.return_to_wallets(),
            Err(error) => {
                self.message = format!(
                    "Deletion stopped ({error}). Review the remaining wallets before trying again."
                );
            }
        }
        if index_failed && self.session != Session::Delete {
            if !self.message.is_empty() {
                self.message.push(' ');
            }
            self.message.push_str(DELETE_INDEX_WARNING);
        }
    }
}
