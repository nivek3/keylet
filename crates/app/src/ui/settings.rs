use super::{Stage, Vault, WalletApp};
use crate::{
    model::{Result, WalletError},
    theme::{self, Appearance, PublicInput, RowValue},
};
use eframe::egui;

trait ReuseStore {
    fn read(&self) -> (Result<u64>, Result<u64>);
    fn write_node(&self, seconds: u64) -> Result<()>;
    fn write_signer(&self, seconds: u64) -> Result<()>;
}

impl ReuseStore for Vault {
    fn read(&self) -> (Result<u64>, Result<u64>) {
        (self.authentication_ttl(), self.signer_authentication_ttl())
    }

    fn write_node(&self, seconds: u64) -> Result<()> {
        self.set_authentication_ttl(seconds)
    }

    fn write_signer(&self, seconds: u64) -> Result<()> {
        self.set_signer_authentication_ttl(seconds)
    }
}

#[derive(Default)]
pub(super) struct AuthenticationReuse {
    tabs: theme::TabGroup,
    node_minutes: PublicInput,
    signer_minutes: PublicInput,
    // Only a read or a successful save can change the session shown and copied.
    signer_seconds: Option<u64>,
}

const SECONDS_PER_MINUTE: u64 = 60;
const MAX_MINUTE_INPUT_CHARS: usize = 20;

fn whole_minutes(seconds: u64) -> Option<u64> {
    seconds
        .is_multiple_of(SECONDS_PER_MINUTE)
        .then_some(seconds / SECONDS_PER_MINUTE)
}

fn duration(seconds: u64) -> String {
    match whole_minutes(seconds) {
        Some(minutes) => format!("{minutes} min"),
        None => format!("{seconds} sec"),
    }
}

fn minute_draft(seconds: Option<u64>) -> PublicInput {
    seconds
        .and_then(whole_minutes)
        .map_or_else(String::new, |minutes| minutes.to_string())
        .into()
}

fn save_status(write: Option<Result<()>>, current: Option<u64>) -> String {
    let status = match write {
        Some(Ok(())) => "saved",
        Some(Err(_)) => "save failed",
        None => "save skipped",
    };
    let current = current.map_or_else(|| "unknown".to_owned(), duration);
    format!("{status}. Current duration is {current}")
}

pub(super) fn authentication_seconds(input: &PublicInput) -> Result<u64> {
    let minutes = input.trimmed(MAX_MINUTE_INPUT_CHARS)?;
    if minutes.is_empty() || !minutes.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(WalletError::Input);
    }
    minutes
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(SECONDS_PER_MINUTE))
        .ok_or(WalletError::Input)
}

fn minute_field(
    ui: &mut egui::Ui,
    tabs: &mut theme::TabControls<'_>,
    value: &mut PublicInput,
    presets: &[u64],
) {
    let p = theme::palette(ui);
    tabs.choices(presets.len(), |i| {
        *value = presets[i].to_string().into();
        true
    });
    let current = authentication_seconds(value)
        .ok()
        .map(|seconds| seconds / SECONDS_PER_MINUTE);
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
        if tabs.choice_clicked(&chip) {
            *value = minutes.to_string().into();
        }
    }
    tabs.text_field(ui, value, 56.0);
    ui.label(egui::RichText::new("min").color(p.muted));
}

impl AuthenticationReuse {
    pub(super) fn refresh_signer(&mut self, read: Result<u64>) {
        self.signer_seconds = read.ok();
        self.signer_minutes = minute_draft(self.signer_seconds);
    }

    pub(super) fn session_label(&self) -> String {
        match self.signer_seconds {
            None => "Unknown".into(),
            Some(0) => "Ask every time".into(),
            Some(seconds) => format!("{} window", duration(seconds)),
        }
    }

    pub(super) fn command_ttl(&self) -> u64 {
        self.signer_seconds.unwrap_or(0)
    }

    fn reload(&mut self, store: &impl ReuseStore) -> (Option<u64>, Option<u64>) {
        let (node, signer) = store.read();
        self.node_minutes = minute_draft(node.ok());
        self.refresh_signer(signer);
        (node.ok(), self.signer_seconds)
    }

    fn open(&mut self, store: &impl ReuseStore) -> String {
        let (node, signer) = self.reload(store);
        if node.is_none() || signer.is_none() {
            "Unable to read settings. Enter a duration to save.".into()
        } else if self.node_minutes.complete() == Ok("") || self.signer_minutes.complete() == Ok("")
        {
            "A saved duration is not in whole minutes. Enter whole minutes to save.".into()
        } else {
            String::new()
        }
    }

    fn save(&mut self, store: &impl ReuseStore) -> std::result::Result<(), String> {
        let (Ok(node), Ok(signer)) = (
            authentication_seconds(&self.node_minutes),
            authentication_seconds(&self.signer_minutes),
        ) else {
            return Err("Enter whole minutes, 0 or more.".into());
        };
        let node_write = store.write_node(node);
        let signer_write = node_write.is_ok().then(|| store.write_signer(signer));
        if signer_write == Some(Ok(())) {
            self.refresh_signer(Ok(signer));
            return Ok(());
        }

        let (node, signer) = self.reload(store);
        let node = save_status(Some(node_write), node);
        let signer = save_status(signer_write, signer);
        Err(format!("Node auth {node}. Signer auth {signer}."))
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        store: &impl ReuseStore,
    ) -> Option<std::result::Result<(), String>> {
        let p = theme::palette(ui);
        theme::section(ui, "Authentication reuse");
        let mut group = std::mem::take(&mut self.tabs);
        let mut result = None;
        group.show(ui, |ui, tabs| {
            theme::group(ui, |ui| {
                theme::form_row(ui, "Node.js", |ui| {
                    minute_field(ui, tabs, &mut self.node_minutes, &[0, 5, 15]);
                });
                theme::group_separator(ui);
                theme::form_row(ui, "Signer", |ui| {
                    minute_field(ui, tabs, &mut self.signer_minutes, &[0, 1, 5]);
                });
            });

            if let Ok(seconds) = authentication_seconds(&self.signer_minutes)
                && seconds > 0
            {
                let signer_min = seconds / SECONDS_PER_MINUTE;
                theme::footnote_tinted(
                    ui,
                    &format!(
                        "With this setting, a signer session can sign any payload for {signer_min} min after authentication without asking again."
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
            if tabs.submit(ui, "Save") && !matches!(result, Some(Ok(()))) {
                result = Some(self.save(store));
            }
        });
        self.tabs = group;
        result
    }
}

impl WalletApp {
    pub(super) fn open_settings(&mut self) {
        if self.stage != Stage::Settings {
            self.wipe_draft();
            self.message = self.authentication.open(&self.vault);
            self.stage = Stage::Settings;
        }
    }

    fn show_appearance(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        save: impl FnOnce(&str, Appearance) -> Result<()>,
    ) {
        let header = ui.next_widget_position();
        let retry = if self.appearance_unsaved {
            theme::section_with_trailing(ui, "Appearance", |ui| {
                let retry = theme::secondary_compact(ui, "Retry");
                ui.colored_label(theme::palette(ui).danger_ink, "Temporary. Save failed.");
                retry.clicked()
            })
        } else {
            theme::section(ui, "Appearance");
            false
        };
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
        let changed = next_appearance != self.appearance;
        if changed {
            self.set_appearance(ctx, next_appearance);
        }
        if changed || retry {
            self.appearance_unsaved = save(&self.vault.group, next_appearance).is_err();
            if self.appearance_unsaved {
                ui.scroll_to_rect(
                    egui::Rect::from_two_pos(header, ui.next_widget_position()),
                    None,
                );
            }
        }
    }

    fn authentication_saved(&mut self) {
        self.show_wallet_catalogs();
        self.show_toast("Authentication reuse saved");
    }

    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.show_appearance(ui, ctx, |group, appearance| {
            super::PreferencesStore::for_group(group)?.save_appearance(appearance)
        });

        match self.authentication.show(ui, &self.vault) {
            Some(Ok(())) => self.authentication_saved(),
            Some(Err(message)) => self.message = message,
            None => {}
        }

        // Keychain & catalog card
        theme::section(ui, "Keychain & catalog");
        let has_wallets = !self.wallets.is_empty();
        let (sync_clicked, delete_all_clicked) = theme::group(ui, |ui| {
            theme::field_row(ui, "Access group", RowValue::Mono(&self.vault.group), None);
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
            self.confirm_delete_all();
        }
        ui.add_space(12.0);
    }
}

#[cfg(test)]
mod tests;
