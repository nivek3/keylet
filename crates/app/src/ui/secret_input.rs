use crate::model::{MAX_SECRET_BYTES, Result, WalletError};
use eframe::egui::{
    Event, Id, ImeEvent, Response, TextBuffer, TextEdit, Ui,
    util::undoer::{Settings, Undoer},
};
use zeroize::{Zeroize, Zeroizing};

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

    pub(super) fn paste(&mut self, selection: std::ops::Range<usize>, text: &str) -> Result<()> {
        let start = self.byte_index_from_char_index(selection.start);
        let stop = self.byte_index_from_char_index(selection.end);
        let remaining = self.text.len() - (stop - start);
        if remaining + text.len() > MAX_SECRET_BYTES || (remaining != 0 && self.incomplete) {
            return Err(WalletError::Input);
        }
        // Wipe the entire old allocation, including any suffix beyond the new length.
        let mut updated = Zeroizing::new(String::with_capacity(CAPACITY));
        updated.push_str(&self.text[..start]);
        updated.push_str(text);
        updated.push_str(&self.text[stop..]);
        std::mem::swap(&mut self.text, &mut updated);
        self.incomplete = false;
        Ok(())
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

pub(super) fn secret_input_field(
    ui: &mut Ui,
    label: &str,
    id: &str,
    value: &mut dyn TextBuffer,
) -> Response {
    // Even within one frame, undo can restore a prefix without its incomplete flag.
    let field_id = Id::new(id);
    let mut state = TextEdit::load_state(ui.ctx(), field_id).unwrap_or_default();
    state.set_undoer(Undoer::with_settings(Settings {
        max_undos: 0,
        ..Settings::default()
    }));
    state.store(ui.ctx(), field_id);

    // egui can collapse a composition selection on focus changes and discard
    // the commit. Feed only committed text through the normal editing path,
    // moving strings back afterwards so other widgets see the original events.
    let mut ime = Vec::new();
    ui.input_mut(|input| {
        for (index, event) in input.events.iter_mut().enumerate() {
            let text = match event {
                Event::Ime(ImeEvent::Commit(text)) => std::mem::take(text),
                Event::Ime(_) => String::new(),
                _ => continue,
            };
            ime.push((index, std::mem::replace(event, Event::Text(text))));
        }
    });
    // SecretInput must see the entire insertion before egui can truncate it.
    let response = super::phrase::secret_field(ui, label, id, value, usize::MAX);
    if !ime.is_empty() {
        ui.input_mut(|input| {
            for (index, mut original) in ime {
                let slot = &mut input.events[index];
                if let (Event::Ime(ImeEvent::Commit(commit)), Event::Text(text)) =
                    (&mut original, &mut *slot)
                {
                    *commit = std::mem::take(text);
                }
                *slot = original;
            }
        });
    }
    response
}
