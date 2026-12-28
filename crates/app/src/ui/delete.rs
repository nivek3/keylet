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
        let remaining = plan.remaining();
        let deleted = plan.deleted();
        let mut confirmed = plan.confirmed;
        let count = remaining.len();
        let title = match remaining {
            [name] => format!("Delete \u{201c}{name}\u{201d}?"),
            _ => format!("Delete {count} wallets?"),
        };
        let body = if count == 1 {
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
                if let [name] = remaining {
                    theme::wallet_alert_icon(ui, name, Some(p.danger));
                } else {
                    theme::alert_icon(ui, p.muted, &count.to_string(), Some(p.danger));
                }
            },
            &title,
            body,
            |ui| {
                if deleted > 0 {
                    theme::hint(ui, &format!("{deleted} deleted · {count} remaining"));
                }
                if count > 1 {
                    for name in remaining {
                        ui.label(egui::RichText::new(name).color(p.muted));
                    }
                }
                ui.checkbox(
                    &mut confirmed,
                    "I have an offline backup and understand deletion is permanent.",
                );
                theme::destructive_buttons(ui, "Cancel", "Delete", focused && confirmed)
            },
        );
        plan.confirmed = confirmed;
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
    let (result, deleted) = plan.execute(|name| {
        index_failed |= !Catalog::remove_after(catalog, name, &mut delete)?;
        Ok(())
    });
    if !deleted.is_empty() {
        wallets.retain(|entry| deleted.binary_search(&entry.name).is_err());
    }
    (result, index_failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str) -> WalletSummary {
        WalletSummary::named(name.into())
    }

    fn assert_rejected(plan: Option<&mut DeletePlan>) {
        let mut wallets = vec![row("a")];
        let outcome = delete_wallets(plan, None, &mut wallets, |_| panic!("unexpected deletion"));
        assert_eq!(outcome, (Err(WalletError::Input), false));
        assert_eq!(wallets, [row("a")]);
    }

    #[test]
    fn cancelling_immediately_keeps_the_wallet_without_a_cache_warning() {
        let mut plan = DeletePlan::new(vec!["kept".into()]).unwrap();
        let mut wallets = vec![row("kept")];
        plan.confirmed = true;
        let error = WalletError::Cancelled;
        let outcome = delete_wallets(Some(&mut plan), None, &mut wallets, |_| Err(error));
        assert_eq!(outcome, (Err(error), false));
        assert_eq!(wallets, [row("kept")]);
        assert_eq!(plan.deleted(), 0);
        assert_eq!(plan.remaining(), ["kept"]);
        assert!(!plan.confirmed);
    }

    #[test]
    fn retry_requires_confirmation_and_only_deletes_remaining_wallets() {
        assert_rejected(None);
        for error in [WalletError::Cancelled, WalletError::Authentication] {
            let mut plan =
                DeletePlan::new(vec!["c".into(), "a".into(), "b".into(), "a".into()]).unwrap();
            let mut wallets = vec![row("z"), row("c"), row("a"), row("b"), row("x")];
            assert_rejected(Some(&mut plan));
            plan.confirmed = true;
            let mut calls = Vec::new();
            let outcome = delete_wallets(Some(&mut plan), None, &mut wallets, |name| {
                calls.push(name.to_owned());
                if name == "b" { Err(error) } else { Ok(()) }
            });
            assert_eq!(outcome, (Err(error), true));
            assert_eq!(calls, ["a", "b"]);
            assert_eq!(wallets, [row("z"), row("c"), row("b"), row("x")]);
            assert_eq!(plan.deleted(), 1);
            assert_eq!(plan.remaining(), ["b", "c"]);
            assert!(!plan.confirmed);
            assert_rejected(Some(&mut plan));

            wallets.push(row("a")); // Recreated between attempts.
            plan.confirmed = true;
            let outcome = delete_wallets(Some(&mut plan), None, &mut wallets, |name| {
                calls.push(name.to_owned());
                Ok(())
            });
            assert_eq!(outcome, (Ok(()), true));
            assert_eq!(calls, ["a", "b", "b", "c"]);
            assert_eq!(wallets, [row("z"), row("x"), row("a")]);
            assert_eq!(plan.deleted(), 3);
            assert_eq!(plan.remaining(), &[] as &[String]);
            assert!(!plan.confirmed);
            plan.confirmed = true;
            assert_rejected(Some(&mut plan));
            assert!(!plan.confirmed);
        }
    }
}
