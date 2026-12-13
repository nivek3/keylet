use super::WalletApp;
use crate::{
    model::{Result, WalletError},
    theme::{self, Appearance, RowValue},
};
use eframe::egui;

fn reload_setting(field: &mut String, write: Option<Result<()>>, read: Result<u64>) -> String {
    let status = match write {
        Some(Ok(())) => "saved",
        Some(Err(_)) => "save failed",
        None => "save skipped",
    };
    if let Ok(seconds) = read {
        *field = (seconds / 60).to_string();
        format!("{status}. Current duration is {field} min")
    } else {
        field.clear();
        format!("{status}. Current duration is unknown")
    }
}

pub(super) fn authentication_seconds(minutes: &str) -> Result<u64> {
    let minutes = minutes.trim();
    if minutes.is_empty() || !minutes.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(WalletError::Input);
    }
    minutes
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(60))
        .ok_or(WalletError::Input)
}

fn ttl_preset_chips(ui: &mut egui::Ui, value: &mut String, presets: &[u64]) {
    let p = theme::palette(ui);
    let current = value.trim().parse::<u64>().ok();
    for &minutes in presets {
        let selected = current == Some(minutes);
        let label = format!("{minutes}m");
        let chip = ui.add(
            egui::Button::new(egui::RichText::new(label).size(11.5).color(if selected {
                p.accent_ink
            } else {
                p.ink
            }))
            .fill(if selected { p.accent } else { p.soft })
            .stroke(egui::Stroke::NONE)
            .corner_radius(6)
            .min_size(egui::vec2(30.0, 24.0)),
        );
        if chip.clicked() {
            *value = minutes.to_string();
        }
    }
}

impl WalletApp {
    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = theme::palette(ui);

        // Appearance card
        theme::section(ui, "Appearance");
        let mut next_appearance = self.appearance;
        theme::group(ui, |ui| {
            theme::form_row(ui, "Theme", |ui| {
                theme::segmented(
                    ui,
                    &[
                        (Appearance::System, "System"),
                        (Appearance::Light, "Light"),
                        (Appearance::Dark, "Dark"),
                    ],
                    &mut next_appearance,
                    64.0,
                );
            });
        });
        if next_appearance != self.appearance {
            self.set_appearance(ctx, next_appearance);
        }

        // Authentication reuse card
        theme::section(ui, "Authentication reuse");
        theme::group(ui, |ui| {
            theme::form_row(ui, "Node.js", |ui| {
                ttl_preset_chips(ui, &mut self.authentication_minutes, &[0, 5, 15]);
                theme::text_field(ui, &mut self.authentication_minutes, 20, 56.0);
                ui.label(egui::RichText::new("min").color(p.muted));
            });
            theme::group_separator(ui);
            theme::form_row(ui, "Local Signer", |ui| {
                ttl_preset_chips(ui, &mut self.signer_authentication_minutes, &[0, 1, 5]);
                theme::text_field(ui, &mut self.signer_authentication_minutes, 20, 56.0);
                ui.label(egui::RichText::new("min").color(p.muted));
            });
        });

        let signer_min = self
            .signer_authentication_minutes
            .trim()
            .parse::<u64>()
            .unwrap_or(0);
        if signer_min > 0 {
            theme::footnote_tinted(
                ui,
                &format!(
                    "Signer window active ({signer_min} min): once authenticated, a running signer session can sign any payload without prompting until the timer expires."
                ),
                p.amber,
            );
        } else {
            theme::footnote(
                ui,
                "How long a Node.js process or signer session may reuse your authentication. 0 asks every time. Timers do not extend on use.",
            );
        }

        ui.add_space(12.0);
        if theme::button_bar(ui, None, None, theme::Action::primary("Save")).default {
            match (
                authentication_seconds(&self.authentication_minutes),
                authentication_seconds(&self.signer_authentication_minutes),
            ) {
                (Ok(node), Ok(signer)) => {
                    let node_result = self.vault.set_authentication_ttl(node);
                    let signer_result = node_result
                        .is_ok()
                        .then(|| self.vault.set_signer_authentication_ttl(signer));
                    if signer_result == Some(Ok(())) {
                        self.cached_node_ttl = Some(node);
                        self.cached_signer_ttl = Some(signer);
                        self.message.clear();
                        self.show_wallets();
                        self.show_toast("Settings saved");
                    } else {
                        let node = reload_setting(
                            &mut self.authentication_minutes,
                            Some(node_result),
                            self.vault.authentication_ttl(),
                        );
                        let signer = reload_setting(
                            &mut self.signer_authentication_minutes,
                            signer_result,
                            self.vault.signer_authentication_ttl(),
                        );
                        self.message = format!("Node auth {node}. Signer auth {signer}.");
                    }
                }
                _ => self.message = "Enter whole minutes, 0 or more.".into(),
            }
        }

        // Keychain & catalog card
        theme::section(ui, "Keychain & catalog");
        let group = self.vault.group.clone();
        let has_wallets = !self.wallets.is_empty();
        let (sync_clicked, delete_all_clicked) = theme::group(ui, |ui| {
            theme::field_row(ui, "Access group", RowValue::Mono(&group), None);
            theme::group_separator(ui);
            let sync = theme::field_row(
                ui,
                "Catalog",
                RowValue::Text("Rebuild wallets and signers from Keychain"),
                Some("Sync now"),
            )
            .clicked();
            theme::group_separator(ui);
            let delete_all = ui
                .add_enabled_ui(has_wallets, |ui| {
                    theme::destructive_row(ui, "Delete all wallets…")
                })
                .inner
                .clicked();
            (sync, delete_all)
        })
        .inner;
        if sync_clicked {
            self.sync_wallets();
        }
        if delete_all_clicked {
            self.confirm_delete(
                self.wallets
                    .iter()
                    .map(|entry| entry.name.clone())
                    .collect(),
            );
        }
        ui.add_space(12.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn partial_settings_save_displays_readback_and_marks_unknown_values() {
        use crate::model::WalletError;
        let mut field = String::from("90");
        assert_eq!(
            super::reload_setting(&mut field, Some(Err(WalletError::Settings)), Ok(300)),
            "save failed. Current duration is 5 min"
        );
        assert_eq!(field, "5");
        assert_eq!(
            super::reload_setting(&mut field, Some(Ok(())), Ok(0)),
            "saved. Current duration is 0 min"
        );
        assert_eq!(field, "0");
        assert_eq!(
            super::reload_setting(&mut field, None, Err(WalletError::Settings)),
            "save skipped. Current duration is unknown"
        );
        assert_eq!(field, "");
    }
}
