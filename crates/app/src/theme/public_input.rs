use crate::model::{Result, WalletError};
use eframe::egui::{
    self, Event, FocusDirection, Key, PointerButton, TextBuffer, TextEdit, Ui,
    text_edit::TextEditState,
};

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

enum Departure {
    Click(egui::Pos2),
    Tab,
    Backtab,
}

fn departure(events: &[Event]) -> Option<(usize, Departure)> {
    let mut editing = false;
    for (index, event) in events.iter().enumerate() {
        match event {
            Event::PointerButton {
                pressed: true,
                button: PointerButton::Primary,
                pos,
                ..
            } => {
                return editing.then_some((index, Departure::Click(*pos)));
            }
            Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } => {
                let tab = if modifiers.shift {
                    Departure::Backtab
                } else {
                    Departure::Tab
                };
                return editing.then_some((index, tab));
            }
            Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Copy
            | Event::Ime(egui::ImeEvent::Commit(_))
            | Event::Key { pressed: true, .. } => editing = true,
            _ => {}
        }
    }
    None
}

// TextEdit normally sees the final pointer/focus state and the entire pass.
// Finish the outgoing field's edits before navigation, even if egui already
// gave focus to an incoming field drawn earlier. Never queue an action.
pub(crate) fn ordered_editor(
    ui: &mut Ui,
    id: egui::Id,
    draw: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    let Some((index, leave)) = ui.input(|input| departure(&input.events)) else {
        return draw(ui);
    };
    let (outgoing, focus) = ui.memory(|m| (m.had_focus_last_frame(id), m.focused()));
    if !outgoing {
        // Hide only the prefix while rendering the potential destination.
        let prefix = ui.input_mut(|i| i.events.drain(..index).collect::<Vec<_>>());
        let result = draw(ui);
        ui.input_mut(|i| {
            i.events.splice(..0, prefix);
        });
        return result;
    }

    let pointer = match leave {
        Departure::Click(pos) => {
            if ui
                .ctx()
                .read_response(id)
                .is_some_and(|r| r.interact_rect.contains(pos))
            {
                return draw(ui);
            }
            Some(ui.input_mut(|i| std::mem::take(&mut i.pointer)))
        }
        Departure::Tab => {
            ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            None
        }
        // egui already defers backward navigation to the next pass.
        Departure::Backtab => None,
    };
    let mut tail = ui.input_mut(|i| i.events.split_off(index));
    ui.memory_mut(|m| m.request_focus(id));
    let result = draw(ui);
    ui.input_mut(|i| i.events.append(&mut tail));
    if let Some(pointer) = pointer {
        ui.input_mut(|i| i.pointer = pointer);
        ui.memory_mut(|m| {
            m.surrender_focus(id);
            if let Some(restore) = focus.filter(|old| *old != id) {
                m.request_focus(restore);
            }
        });
    } else if matches!(leave, Departure::Tab) {
        ui.memory_mut(|m| {
            m.move_focus(FocusDirection::Next);
            m.interested_in_focus(id, ui.layer_id());
        });
    }
    result
}
