use crate::model::{Result, WalletError};
use eframe::egui::{self, Key, TextBuffer, TextEdit, Ui, text_edit::TextEditState};

// Editing room for correcting a paste. Domain limits still apply on submission.
const EDIT_BYTES: usize = 1024;

#[derive(Default)]
pub(crate) struct PublicInput {
    text: String,
    incomplete: bool,
    editor: TextEditState,
}

impl From<String> for PublicInput {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl From<&str> for PublicInput {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl PublicInput {
    pub(crate) fn complete(&self) -> Result<&str> {
        if self.incomplete {
            Err(WalletError::Input)
        } else {
            Ok(&self.text)
        }
    }

    /// Count Unicode characters, including padding, before trimming.
    pub(crate) fn trimmed(&self, max_chars: usize) -> Result<&str> {
        let text = self.complete()?;
        if text.chars().count() > max_chars {
            return Err(WalletError::Input);
        }
        Ok(text.trim())
    }

    pub(crate) fn set_cursor(&mut self, cursor: egui::text::CCursor) {
        self.editor
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
    }

    pub(super) fn edit(&mut self, ui: &mut Ui) -> egui::Response {
        // Keep the cursor and history with this draft, even when another field
        // (e.g. the custom path instead of the index) occupies the same row.
        let id = ui.next_auto_id();
        self.editor.clone().store(ui.ctx(), id);
        let output = TextEdit::singleline(self)
            .id(id)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_width(f32::INFINITY)
            .show(ui);
        self.editor = output.state;
        // egui only locks arrows after a full frame of focus. A selection
        // just after a click must not also move focus to another field.
        let arrows = [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ];
        if output.response.has_focus()
            && ui
                .input(|i| !i.key_pressed(Key::Tab) && arrows.into_iter().any(|k| i.key_pressed(k)))
        {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        output.response
    }
}

impl TextBuffer for PublicInput {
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
        let end = text.floor_char_boundary(EDIT_BYTES.saturating_sub(self.text.len()));
        if end < text.len() {
            self.incomplete = true;
            // egui's shared undoer stores only strings, never completeness.
            // Clear it during the edit so even same-frame undo can't save a prefix.
            self.editor.clear_undoer();
        }
        self.text.insert_text(&text[..end], char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        self.text.delete_char_range(range);
        if self.incomplete && self.text.is_empty() {
            self.editor.clear_undoer();
            self.incomplete = false;
        }
    }

    fn replace_with(&mut self, text: &str) {
        // Undo/redo during recovery must leave the restored prefix incomplete.
        text.clone_into(&mut self.text);
    }
}
