use super::editor_input::EditorInput;
use crate::{
    model::{MAX_SECRET_BYTES, Result, WalletError},
    theme,
};
use eframe::egui::{
    self, Id, Response, TextBuffer, TextEdit, Ui,
    text::{CCursor, CCursorRange},
    util::undoer::{Settings, Undoer},
};
use zeroize::{Zeroize, Zeroizing};

// Keep room for a final UTF-8 character so a one-character overflow is editable.
const CAPACITY: usize = MAX_SECRET_BYTES + char::MAX.len_utf8();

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

impl EditorInput {
    pub(super) fn secret_field(
        &self,
        ui: &mut Ui,
        id: Id,
        label: &str,
        value: &mut dyn TextBuffer,
    ) -> Response {
        self.show(ui, id, |ui| {
            // Even within one frame, undo can restore a prefix without its incomplete flag.
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.set_undoer(Undoer::with_settings(Settings {
                max_undos: 0,
                ..Settings::default()
            }));
            state.store(ui.ctx(), id);

            theme::with_ime_commits(ui, |ui| {
                let label = theme::label(ui, label);
                let field = theme::input_frame_ui(ui).show(ui, |ui| {
                    // SecretInput must see the entire insertion before egui can truncate it.
                    let edit = TextEdit::singleline(value)
                        .id(id)
                        .margin(egui::Margin::ZERO)
                        .char_limit(usize::MAX);
                    show_secret_edit(ui, edit)
                });
                theme::focus_ring(ui, field.response.rect, field.inner.has_focus());
                field.inner.labelled_by(label.id)
            })
        })
    }
}

pub(super) fn show_secret_edit(ui: &mut Ui, edit: TextEdit<'_>) -> Response {
    let mut output = edit
        .password(true)
        .frame(false)
        .desired_width(f32::INFINITY)
        .show(ui);
    // Undo history would otherwise retain additional plaintext copies of secrets.
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
    output.response
}

pub(super) fn set_cursor(ctx: &egui::Context, id: Id, index: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(index))));
    state.store(ctx, id);
}

// egui can report a change on a no-op Backspace or a replacement with the
// original value. Snapshot only on the first mutation of a failed field and
// compare after the entire edit, including any word splitting.
struct TrackedSecretBuffer<T: Zeroize> {
    value: Zeroizing<T>,
    before: Option<Zeroizing<String>>,
}

impl<T: TextBuffer + Zeroize + 'static> TextBuffer for TrackedSecretBuffer<T> {
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }

    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.value.as_str()
    }

    fn insert_text(&mut self, text: &str, char_index: usize) -> usize {
        if !text.is_empty() {
            self.before
                .get_or_insert_with(|| Zeroizing::new(self.value.as_str().to_owned()));
        }
        self.value.insert_text(text, char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        if !range.is_empty() && range.start < self.value.as_str().chars().count() {
            self.before
                .get_or_insert_with(|| Zeroizing::new(self.value.as_str().to_owned()));
        }
        self.value.delete_char_range(range);
    }
}

pub(super) fn track_secret_edit<T: TextBuffer + Zeroize + Default + 'static>(
    value: &mut Zeroizing<T>,
    failed: bool,
    edit: impl FnOnce(&mut dyn TextBuffer) -> Response,
) -> (Response, Option<Zeroizing<String>>) {
    if !failed {
        return (edit(&mut **value), None);
    }
    let mut buffer = TrackedSecretBuffer {
        value: std::mem::take(value),
        before: None,
    };
    let response = edit(&mut buffer);
    *value = buffer.value;
    (response, buffer.before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_field_snapshots_only_the_first_real_mutation() {
        let mut buffer = TrackedSecretBuffer {
            value: Zeroizing::new(String::from("字a")),
            before: None,
        };
        buffer.delete_previous_char(CCursor::new(0));
        buffer.delete_char_range(1..1);
        buffer.delete_next_char(CCursor::new(2));
        buffer.insert_text("", 0);
        assert!(buffer.before.is_none());
        buffer.delete_char_range(0..1);
        assert_eq!(buffer.as_str(), "a");
        buffer.insert_text("字", 0);
        assert_eq!(buffer.before.as_ref(), Some(&buffer.value));
        buffer.insert_text("x", 2);
        assert_ne!(buffer.before.as_ref(), Some(&buffer.value));
    }
}
