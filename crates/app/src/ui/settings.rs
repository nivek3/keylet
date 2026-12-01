use super::WalletApp;
use crate::{
    model::{Result, WalletError},
    theme,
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

impl WalletApp {
    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui) {
        theme::group(ui, |ui| {
            theme::form_row(ui, "Reuse Node auth", |ui| {
                theme::text_field(ui, &mut self.authentication_minutes, 20, 64.0);
                ui.label(egui::RichText::new("minutes").color(theme::MUTED));
            });
            theme::form_row(ui, "Reuse signer auth", |ui| {
                theme::text_field(ui, &mut self.signer_authentication_minutes, 20, 64.0);
                ui.label(egui::RichText::new("minutes").color(theme::MUTED));
            });
        });
        theme::footnote(
            ui,
            "How long a Node.js process or signer session may reuse your authentication. A signer session signs any payload during this time. 0 asks every time.",
        );
        ui.add_space(14.0);
        let (_, save) = theme::button_bar(ui, &[], &[theme::Action::primary("Save")]);
        if save[0] {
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
                        self.message.clear();
                        self.back();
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
