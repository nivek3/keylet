use super::{DeletePlan, Result, Session, WalletApp, WalletSummary};
use crate::{catalog::Catalog, model::WalletError, theme};
use eframe::egui::{self, ViewportCommand};
use std::io::Write;

const DELETE_INDEX_WARNING: &str = "A wallet was deleted from Keychain, but the wallet list could not be updated. Use Sync from Keychain to repair it.";

impl WalletApp {
    pub(super) fn show_delete(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let Some(plan) = &mut self.deletion else {
            return;
        };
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
        let p = theme::palette(ui);
        let clicks = theme::alert(
            ui,
            |ui| {
                if let [name] = plan.remaining.as_slice() {
                    theme::wallet_alert_icon(ui, name, Some(p.danger));
                } else {
                    let count = plan.remaining.len().to_string();
                    theme::alert_icon(ui, p.muted, &count, Some(p.danger));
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
                        ui.label(egui::RichText::new(name).color(p.muted));
                    }
                }
                ui.checkbox(
                    &mut plan.confirmed,
                    "I have an offline backup and understand deletion is permanent.",
                );
                let ready = focused && plan.confirmed;
                theme::destructive_buttons(ui, "Cancel", "Delete", ready)
            },
        );
        if clicks.secondary {
            if self.session == Session::Delete {
                self.cli_result.set(Some(Err(WalletError::Cancelled)));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                self.return_to_wallets();
            }
        } else if clicks.default && focused {
            self.finish_delete(ctx);
        }
    }

    fn finish_delete(&mut self, ctx: &egui::Context) {
        self.prepare_authentication();
        let catalog = Catalog::for_group(&self.vault.group).ok();
        let (result, index_failed) = delete_wallets(
            self.deletion.as_mut(),
            catalog.as_ref(),
            &mut self.wallets,
            |name| self.vault.delete_authenticated(name),
        );
        match result {
            Ok(()) if self.session == Session::Delete => {
                if index_failed {
                    let _ = writeln!(std::io::stderr(), "{DELETE_INDEX_WARNING}");
                }
                let output = self
                    .name
                    .complete()
                    .and_then(|name| crate::emit(&serde_json::json!({"name":name})));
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

// Keep a cache warning even if authentication stops the batch at a later name.
fn delete_wallets(
    plan: Option<&mut DeletePlan>,
    catalog: Option<&Catalog>,
    wallets: &mut Vec<WalletSummary>,
    mut delete: impl FnMut(&str) -> Result<()>,
) -> (Result<()>, bool) {
    let Some(plan) = plan else {
        return (Err(WalletError::Input), false);
    };
    let mut index_failed = false;
    let result = plan.execute(|name| {
        index_failed |= !Catalog::remove_after(catalog, name, &mut delete)?;
        wallets.retain(|entry| entry.name != name);
        Ok(())
    });
    (result, index_failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallet_deletion_keeps_progress_and_cache_warning_on_cancellation() {
        let mut plan = DeletePlan::new(vec!["a".into(), "b".into(), "c".into()]).unwrap();
        let mut wallets: Vec<_> = plan
            .remaining
            .iter()
            .cloned()
            .map(WalletSummary::named)
            .collect();
        plan.confirmed = true;
        let mut calls = Vec::new();
        let (result, index_failed) = delete_wallets(Some(&mut plan), None, &mut wallets, |name| {
            calls.push(name.to_owned());
            if name == "b" {
                return Err(WalletError::Cancelled);
            }
            Ok(())
        });
        assert_eq!(result, Err(WalletError::Cancelled));
        assert!(index_failed);
        assert_eq!(calls, ["a", "b"]);
        assert_eq!(plan.deleted, 1);
        assert_eq!(plan.remaining, ["b", "c"]);
        assert!(!plan.confirmed);
        assert_eq!(
            wallets,
            [
                WalletSummary::named("b".into()),
                WalletSummary::named("c".into())
            ]
        );
    }
}
