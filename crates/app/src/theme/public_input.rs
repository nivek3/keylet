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
    last_shown: Option<Presentation>,
}

struct Presentation {
    pass: u64,
    id: egui::Id,
    galley: std::sync::Arc<egui::Galley>,
    origin: egui::Pos2,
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

    pub(super) fn show(&mut self, ui: &mut Ui) -> egui::Response {
        // A preset or mode change can replace the draft before this row
        // renders. Only finish earlier edits on the draft that received them.
        let id = ui.next_auto_id();
        let previous = self
            .last_shown
            .take()
            .filter(|last| last.pass + 1 == ui.ctx().cumulative_pass_nr() && last.id == id);
        if let Some(last) = previous {
            ordered_editor(ui, id, |ui, click| {
                if let Some(pos) = click {
                    self.set_cursor(last.galley.cursor_from_pos(pos - last.origin));
                }
                super::with_ime_commits(ui, |ui| self.edit(ui))
            })
        } else {
            super::with_ime_commits(ui, |ui| self.edit(ui))
        }
    }

    fn edit(&mut self, ui: &mut Ui) -> egui::Response {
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
        self.last_shown = Some(Presentation {
            pass: ui.ctx().cumulative_pass_nr(),
            id,
            galley: output.galley,
            origin: output.galley_pos,
        });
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
    Click,
    Tab,
    Backtab,
}

struct Segment {
    events: std::ops::Range<usize>,
    click: Option<egui::Pos2>,
    leave: Option<Departure>,
}

// Split at every focus change. A field may be both entered and left
// before egui takes its pointer snapshot (e.g. click, paste, Save).
fn segment(
    events: &[Event],
    rect: egui::Rect,
    mut focused: bool,
    tab_target: bool,
) -> Option<Segment> {
    let mut start = 0;
    let mut click = None;
    let mut editing = false;
    let mut pending = false;
    for (index, event) in events.iter().enumerate() {
        let (leave, hit) = match event {
            Event::PointerButton {
                pressed: true,
                button: PointerButton::Primary,
                pos,
                ..
            } => (Departure::Click, rect.contains(*pos).then_some(*pos)),
            Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } => (
                if modifiers.shift {
                    Departure::Backtab
                } else {
                    Departure::Tab
                },
                None,
            ),
            Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Copy
            | Event::Ime(egui::ImeEvent::Commit(_))
            | Event::Key { pressed: true, .. } => {
                editing = true;
                continue;
            }
            _ => continue,
        };
        if focused && editing {
            if hit.is_some() {
                // A click within the field did not change the recipient.
                continue;
            }
            return Some(Segment {
                events: start..index,
                click,
                leave: Some(leave),
            });
        }
        pending |= editing;
        start = index;
        focused = hit.is_some() || (matches!(leave, Departure::Tab) && tab_target);
        click = hit;
        editing = false;
    }
    // Potential destination: let egui handle the final click and suffix.
    pending.then_some(Segment {
        events: start..events.len(),
        click: None,
        leave: None,
    })
}

pub(crate) fn ordered_editor(
    ui: &mut Ui,
    id: egui::Id,
    draw: impl FnOnce(&mut Ui, Option<egui::Pos2>) -> egui::Response,
) -> egui::Response {
    let (outgoing, focus) = ui.memory(|m| (m.had_focus_last_frame(id), m.focused()));
    // Even reading a previous response can surrender focus on a later
    // click. Let egui resolve the preceding Tab first on both fields.
    let tab_target = ui.input(|i| i.key_pressed(Key::Tab) && i.pointer.primary_pressed())
        && ui.memory_mut(|m| {
            m.interested_in_focus(id, ui.layer_id());
            m.has_focus(id)
        });
    let rect = ui
        .ctx()
        .read_response(id)
        .map_or(egui::Rect::NOTHING, |r| r.interact_rect);
    let Some(edit) = ui.input(|input| segment(&input.events, rect, outgoing, tab_target)) else {
        return draw(ui, None);
    };
    let (prefix, mut tail, pointer) = ui.input_mut(|input| {
        let tail = input.events.split_off(edit.events.end);
        let prefix = input.events.drain(..edit.events.start).collect::<Vec<_>>();
        let pointer = edit
            .leave
            .as_ref()
            .map(|_| std::mem::take(&mut input.pointer));
        (prefix, tail, pointer)
    });
    if edit.leave.is_some() {
        ui.memory_mut(|m| {
            if matches!(edit.leave, Some(Departure::Tab)) {
                m.move_focus(FocusDirection::None);
            }
            m.request_focus(id);
        });
    }
    let result = draw(ui, edit.click);
    ui.input_mut(|input| {
        input.events.splice(..0, prefix);
        input.events.append(&mut tail);
        if let Some(pointer) = pointer {
            input.pointer = pointer;
        }
    });
    match edit.leave {
        Some(Departure::Click) => ui.memory_mut(|m| {
            m.surrender_focus(id);
            if let Some(restore) = focus.filter(|old| *old != id) {
                m.request_focus(restore);
            }
        }),
        Some(Departure::Tab) => ui.memory_mut(|m| {
            m.move_focus(FocusDirection::Next);
            m.interested_in_focus(id, ui.layer_id());
        }),
        // egui already defers backward navigation to the next pass.
        Some(Departure::Backtab) | None => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_fit_uses_bytes_but_positions_and_counts_characters() {
        let suffix = "a".repeat(1017);
        let mut field = PublicInput::from(format!("文{suffix}"));
        assert_eq!(field.insert_text("🟢", 1), 1);
        let expected = format!("文🟢{suffix}");
        assert_eq!(expected.len(), 1024);
        assert_eq!(field.complete().unwrap(), expected);
        assert_eq!(field.trimmed(1019).unwrap(), expected);
        assert_eq!(field.trimmed(1018), Err(WalletError::Input));

        assert_eq!(field.insert_text("x", 2), 0);
        assert_eq!(field.as_str(), expected);
        assert_eq!(field.complete(), Err(WalletError::Input));
    }

    #[test]
    fn partial_insert_keeps_whole_characters_and_requires_a_fresh_field() {
        let prefix = "a".repeat(1020);
        let mut field = PublicInput::from(prefix.clone());
        assert_eq!(field.insert_text("文🟢", 1020), 1);
        assert_eq!(field.as_str(), format!("{prefix}文"));
        assert_eq!(field.complete(), Err(WalletError::Input));
        assert_eq!(field.trimmed(1024), Err(WalletError::Input));

        field.delete_char_range(1020..1021);
        assert_eq!(field.as_str(), prefix);
        assert_eq!(field.complete(), Err(WalletError::Input));
        field.delete_char_range(0..1020);
        assert_eq!(field.complete(), Ok(""));
        assert_eq!(field.insert_text("新", 0), 1);
        assert_eq!(field.complete(), Ok("新"));
    }
}
