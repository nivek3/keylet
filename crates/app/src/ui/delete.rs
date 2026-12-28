use super::{DeletePlan, Result, Session, WalletApp, WalletSummary};
use crate::{catalog::Catalog, model::WalletError, theme};
use eframe::egui::{self, ViewportCommand};
use std::io::Write;

const DELETE_INDEX_WARNING: &str = "A wallet was deleted from Keychain, but the wallet list could not be updated. Use Sync from Keychain to repair it.";

pub(super) struct WalletDeletion {
    pub(super) plan: DeletePlan,
    pub(super) buttons: theme::ConfirmationButtons,
}

impl Session {
    pub(super) fn delete_buttons(
        self,
        ui: &mut egui::Ui,
        enabled: bool,
        buttons: &mut theme::ConfirmationButtons,
    ) -> Option<theme::Confirmation> {
        // The browser handles Back after rendering. Don't start authentication
        // first if Escape is still pending after the search field ran.
        buttons
            .show(ui, "Cancel", "Delete", enabled)
            .filter(|_| !self.escape_back(ui.ctx()))
    }
}

impl WalletDeletion {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: Session,
        focused: bool,
    ) -> Option<theme::Confirmation> {
        let plan = &mut self.plan;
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
        let action = theme::alert(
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
                session.delete_buttons(ui, focused && confirmed, &mut self.buttons)
            },
        );
        plan.confirmed = confirmed;
        action
    }
}

impl WalletApp {
    pub(super) fn show_delete(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, focused: bool) {
        let Some(prompt) = &mut self.deletion else {
            return;
        };
        match prompt.show(ui, self.session, focused) {
            Some(theme::Confirmation::Cancel) if self.session == Session::Delete => {
                self.deletion = None;
                self.cli_result.set(Some(Err(WalletError::Cancelled)));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Some(theme::Confirmation::Cancel) => self.return_to_wallets(),
            Some(theme::Confirmation::Confirm) if focused && prompt.plan.confirmed => {
                prompt.buttons = theme::ConfirmationButtons::default();
                self.finish_delete(ctx);
            }
            _ => {}
        }
    }

    fn finish_delete(&mut self, ctx: &egui::Context) {
        self.prepare_authentication();
        let catalog = Catalog::for_group(&self.vault.group).ok();
        let (result, index_failed) = delete_wallets(
            self.deletion.as_mut().map(|prompt| &mut prompt.plan),
            catalog.as_ref(),
            &mut self.wallets,
            |name| self.vault.delete_authenticated(name),
        );
        match result {
            Ok(()) if self.session == Session::Delete => {
                self.deletion = None;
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
    use crate::test_ui;

    #[test]
    fn wallet_deletion_ignores_presses_on_a_previously_disabled_button() {
        for refocus in [false, true] {
            let ctx = test_ui::context();
            let screen = || test_ui::screen(540., 400.);
            let mut prompt = WalletDeletion {
                plan: DeletePlan::new(vec!["demo".into()]).unwrap(),
                buttons: theme::ConfirmationButtons::default(),
            };
            let mut render = |input: egui::RawInput, expected| {
                let focused = input.focused;
                test_ui::panel(&ctx, input, |ui| {
                    assert_eq!(prompt.show(ui, Session::Browse, focused), expected);
                })
            };
            let out = render(screen(), None);
            let delete = test_ui::text_rect(&out, "Delete").center();
            let mut prepare = screen();
            if refocus {
                let label = "I have an offline backup and understand deletion is permanent.";
                test_ui::click(&mut prepare, test_ui::text_rect(&out, label).center());
                render(prepare, None);
                prepare = screen();
                prepare.focused = false;
            } else {
                test_ui::press(&mut prepare, egui::Key::Tab);
            }
            render(prepare, None);
            let mut down = screen();
            test_ui::click(&mut down, delete);
            let mut up = screen();
            up.events.push(down.events.pop().unwrap());
            if !refocus {
                test_ui::press(&mut down, egui::Key::Space);
            }
            render(down, None);
            test_ui::click(&mut up, egui::pos2(10., 350.));
            up.events.push(egui::Event::PointerMoved(delete));
            render(up, None);
            let mut click = screen();
            test_ui::click(&mut click, delete);
            render(click, Some(theme::Confirmation::Confirm));
        }
    }

    #[test]
    fn wallet_deletion_requires_an_explicit_click_after_checking() {
        use theme::Confirmation::{Cancel, Confirm};
        let ctx = test_ui::context();
        let screen = || test_ui::screen(540., 400.);
        let mut prompt = WalletDeletion {
            plan: DeletePlan::new(vec!["demo".into()]).unwrap(),
            buttons: theme::ConfirmationButtons::default(),
        };
        // Observe the prompt's decision without invoking the deletion handler.
        let mut render = |input, session, expected| {
            test_ui::panel(&ctx, input, |ui| {
                assert_eq!(prompt.show(ui, session, true), expected);
            })
        };
        let out = render(screen(), Session::Browse, None);
        let pos = |label| test_ui::text_rect(&out, label).center();
        let click = |label| {
            let mut input = screen();
            test_ui::click(&mut input, pos(label));
            input
        };
        render(click("Delete"), Session::Browse, None);
        let label = "I have an offline backup and understand deletion is permanent.";
        render(click(label), Session::Browse, None);
        let mut hover = click("Delete “demo”?");
        hover.events.push(egui::Event::PointerMoved(pos("Delete")));
        render(hover, Session::Browse, None);
        let mut drag = click("Delete");
        drag.events
            .insert(2, egui::Event::PointerMoved(pos("Cancel")));
        render(drag, Session::Browse, None);
        let mut conflict = click("Cancel");
        test_ui::click(&mut conflict, pos("Delete"));
        render(conflict, Session::Browse, Some(Cancel));
        render(click("Delete"), Session::Browse, Some(Confirm));

        // Only the browser has an Escape-to-Back shortcut.
        let mut escape = click("Delete");
        test_ui::press(&mut escape, egui::Key::Escape);
        render(escape.clone(), Session::Browse, None);
        render(escape, Session::Delete, Some(Confirm));
    }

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
