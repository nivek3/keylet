use super::phrase::{set_cursor, track_secret_edit};
use super::secret_input::{INCOMPLETE_INPUT, SecretInput, secret_input_field};
use crate::{
    model::{MAX_SECRET_BYTES, Result, WalletError, WalletSetup, check_passphrase},
    theme,
};
use eframe::egui::{self, Id, TextBuffer, TextEdit};
use zeroize::Zeroizing;

pub(super) const PASSPHRASE_IDS: [&str; 2] = ["passphrase", "repeat-passphrase"];

#[derive(Default)]
struct PassphraseField {
    value: Zeroizing<SecretInput>,
    paste_failed: bool,
}

#[derive(Default)]
pub(super) struct PassphraseDraft {
    fields: [PassphraseField; 2],
    no_passphrase: bool,
}

impl PassphraseDraft {
    /// Stepping back drops both Zeroizing buffers and their errors, but keeps
    /// the explicit choice for this setup.
    pub(super) fn choice_only(&self) -> Self {
        Self {
            no_passphrase: self.no_passphrase,
            ..Self::default()
        }
    }

    pub(super) fn has_failed_paste(&self) -> bool {
        self.fields.iter().any(|field| field.paste_failed)
    }

    pub(super) fn validated(&self) -> Result<&str> {
        let [first, second] = &self.fields;
        let passphrase = first.value.complete()?;
        check_passphrase(passphrase, second.value.complete()?, self.no_passphrase)?;
        Ok(passphrase)
    }

    pub(super) fn paste(&mut self, ctx: &egui::Context, index: usize, text: Option<&str>) {
        let field = &mut self.fields[index];
        let id = Id::new(PASSPHRASE_IDS[index]);
        field.paste_failed =
            text.is_none_or(|text| paste_passphrase(ctx, id, &mut field.value, text).is_err());
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, setup: WalletSetup) {
        let importing = setup == WalletSetup::Import;
        let labels = ["Passphrase (optional)", "Confirm passphrase"];
        for (index, field) in self.fields.iter_mut().enumerate() {
            let (_, before) = track_secret_edit(
                &mut field.value,
                importing && field.paste_failed,
                |buffer| secret_input_field(ui, labels[index], PASSPHRASE_IDS[index], buffer),
            );
            if before.is_some_and(|old| old.as_str() != field.value.as_str()) {
                field.paste_failed = false;
            }
            if field.value.complete().is_err() {
                theme::footnote_tinted(ui, INCOMPLETE_INPUT, theme::palette(ui).danger_ink);
            }
            if importing && field.paste_failed {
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
            && importing
            && self.fields.iter().all(|field| field.value.is_empty())
        {
            for field in &mut self.fields {
                field.paste_failed = false;
            }
        }
        if self
            .fields
            .iter()
            .any(|field| field.value.as_str().len() > MAX_SECRET_BYTES)
        {
            theme::footnote_tinted(
                ui,
                &format!("Use at most {MAX_SECRET_BYTES} bytes per passphrase field."),
                theme::palette(ui).danger_ink,
            );
        } else if !self.no_passphrase && !self.fields[0].value.is_empty() {
            theme::footnote_tinted(
                ui,
                "A BIP-39 passphrase derives a completely different wallet. Spaces count. It is not your Mac login password.",
                theme::palette(ui).amber,
            );
        } else {
            theme::hint(ui, "A BIP-39 passphrase changes the wallet. Spaces count.");
        }
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> [&str; 2] {
        self.fields.each_ref().map(|field| field.value.as_str())
    }
}

fn paste_passphrase(
    ctx: &egui::Context,
    id: Id,
    value: &mut SecretInput,
    text: &str,
) -> Result<()> {
    if text.is_empty() || text.contains(['\n', '\r']) {
        return Err(WalletError::Input);
    }
    // Keep the plaintext out of egui's shared input events and undo history.
    let state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = value.as_str().chars().count();
    let selection = state
        .cursor
        .char_range()
        .map_or(end..end, |r| r.as_sorted_char_range());
    let start = value.byte_index_from_char_index(selection.start);
    let stop = value.byte_index_from_char_index(selection.end);
    let remaining = value.as_str().len() - (stop - start);
    if remaining + text.len() > MAX_SECRET_BYTES || (remaining != 0 && value.complete().is_err()) {
        return Err(WalletError::Input);
    }
    value.delete_char_range(selection.clone());
    value.insert_text(text, selection.start);
    set_cursor(ctx, id, selection.start.min(end) + text.chars().count());
    Ok(())
}
