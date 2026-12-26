use crate::model::{MAX_SECRET_BYTES, Result, WalletError};
use eframe::egui::{Event, ImeEvent, Response, TextBuffer, Ui};
use zeroize::Zeroize;

// Keep room for a final UTF-8 character so a one-character overflow is editable.
const CAPACITY: usize = MAX_SECRET_BYTES + char::MAX.len_utf8();

pub(super) const INCOMPLETE_INPUT: &str = "Input too long. Clear or replace this entire field.";

#[derive(Default, Zeroize)]
pub(super) struct SecretInput {
    text: String,
    incomplete: bool,
}

impl SecretInput {
    pub(super) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(super) fn complete(&self) -> Result<&str> {
        if self.incomplete {
            Err(WalletError::Input)
        } else {
            Ok(&self.text)
        }
    }
}

impl TextBuffer for SecretInput {
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }

    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        &self.text
    }

    fn insert_text(&mut self, text: &str, char_index: usize) -> usize {
        if self.text.is_empty() {
            self.text.reserve_exact(CAPACITY);
        }
        let end = text.floor_char_boundary(CAPACITY - self.text.len());
        // Once any suffix is lost, even a later deletion below the limit
        // cannot make the remaining prefix safe to submit.
        self.incomplete |= end < text.len();
        self.text.insert_text(&text[..end], char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        self.text.delete_char_range(range);
        if self.text.is_empty() {
            self.zeroize();
        }
    }
}

// egui writes the temporary IME candidate into the same buffer as the final
// commit. If a candidate might not fit, keep just the composition cursor for
// this widget. Only committed text may make the field incomplete.
pub(super) fn secret_input_field(
    ui: &mut Ui,
    label: &str,
    id: &str,
    value: &mut dyn TextBuffer,
) -> Response {
    let mut hidden = Vec::new();
    ui.input_mut(|input| {
        let mut room = CAPACITY - value.as_str().len();
        for (index, event) in input.events.iter_mut().enumerate() {
            match event {
                Event::Ime(ImeEvent::Preedit(text)) if text.len() > room => {
                    hidden.push((
                        index,
                        std::mem::replace(event, Event::Ime(ImeEvent::Enabled)),
                    ));
                }
                Event::Text(text)
                | Event::Ime(ImeEvent::Commit(text) | ImeEvent::Preedit(text)) => {
                    room = room.saturating_sub(text.len());
                }
                _ => {}
            }
        }
    });
    // SecretInput must see the entire insertion before egui can truncate it.
    let response = super::phrase::secret_field(ui, label, id, value, usize::MAX);
    if !hidden.is_empty() {
        ui.input_mut(|input| {
            for (index, event) in hidden {
                // egui removes all IME events on focus changes.
                if let Some(slot @ Event::Ime(ImeEvent::Enabled)) = input.events.get_mut(index) {
                    *slot = event;
                }
            }
        });
    }
    response
}
