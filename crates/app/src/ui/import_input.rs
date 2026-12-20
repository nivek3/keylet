use super::{
    ImportPhrase, WalletApp, WalletSetup,
    phrase::{PASSPHRASE_IDS, set_cursor},
};
use crate::model::{Result, WalletError};
use eframe::egui::{self, Event, Id, Key, TextBuffer, TextEdit};
use std::collections::VecDeque;
use zeroize::Zeroizing;

fn paste_passphrase(
    ctx: &egui::Context,
    id: Id,
    value: &mut Zeroizing<String>,
    text: &str,
) -> Result<()> {
    if text.is_empty() || text.contains(['\n', '\r']) {
        return Err(WalletError::Input);
    }
    // Keep the plaintext out of egui's shared input events and undo history.
    let state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = value.chars().count();
    let selection = state
        .cursor
        .char_range()
        .map_or(end..end, |r| r.as_sorted_char_range());
    let start = value.byte_index_from_char_index(selection.start);
    let stop = value.byte_index_from_char_index(selection.end);
    let len = value.len() - (stop - start) + text.len();
    if len > 4096 {
        return Err(WalletError::Input);
    }
    let mut updated = Zeroizing::new(String::with_capacity(len));
    updated.push_str(&value[..start]);
    updated.push_str(text);
    updated.push_str(&value[stop..]);
    *value = updated;
    set_cursor(ctx, id, selection.start.min(end) + text.chars().count());
    Ok(())
}

#[derive(Clone, Copy)]
enum Command {
    Paste(Option<isize>),
    Tab { backwards: bool },
}

enum Input {
    Widget(Event),
    Paste(Option<isize>),
}

#[derive(Default)]
pub(super) struct ImportInput {
    pub(super) failed_passphrases: [bool; 2],
    pending: VecDeque<Input>,
    before: Vec<Command>,
    after: Vec<Command>,
}

fn is_press(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            }
    )
}

impl ImportInput {
    pub(super) fn clear_events(&mut self) {
        self.pending.clear();
        self.before.clear();
        self.after.clear();
    }

    // Merge the two input sources in reverse order. Only key-down and primary
    // mouse-down have matching positions in the AppKit monitor.
    fn enqueue(
        &mut self,
        raw: &mut egui::RawInput,
        pastes: impl Iterator<Item = (usize, Option<isize>)>,
    ) {
        let mut pastes = pastes.peekable();
        let mut trailing = 0;
        let mut batch = Vec::new();
        for event in raw.events.drain(..).rev() {
            while let Some((_, revision)) = pastes.next_if(|(n, _)| *n == trailing) {
                batch.push(Input::Paste(revision));
            }
            if is_press(&event) {
                trailing += 1;
            }
            batch.push(Input::Widget(event));
        }
        batch.extend(pastes.map(|(_, revision)| Input::Paste(revision)));
        self.pending.extend(batch.into_iter().rev());
    }

    // egui sees one contiguous run of widget edits per frame. Navigation and
    // paste on either side run in order, never as shared text/paste events.
    fn dispatch(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, managed: bool) {
        let mut editing = false;
        while let Some(input) = self.pending.pop_front() {
            let command = match input {
                Input::Paste(revision) => Command::Paste(revision),
                // A click can enter the grid from outside. Resolve all subsequent
                // Tabs against the clicked field, not the old frame's focus.
                Input::Widget(Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                }) if managed || editing => Command::Tab {
                    backwards: modifiers.shift,
                },
                Input::Widget(event) => {
                    let edits = matches!(
                        event,
                        Event::Key { pressed: true, .. }
                            | Event::Text(_)
                            | Event::Ime(_)
                            | Event::PointerButton { .. }
                    );
                    // A second click starts a new focus target. Let egui finish
                    // delivering the earlier input before it sees that click.
                    let click = matches!(
                        event,
                        Event::PointerButton {
                            pressed: true,
                            button: egui::PointerButton::Primary,
                            ..
                        }
                    );
                    if (edits && !self.after.is_empty()) || (editing && click) {
                        self.pending.push_front(Input::Widget(event));
                        ctx.request_repaint();
                        break;
                    }
                    editing |= edits;
                    raw.events.push(event);
                    continue;
                }
            };
            if editing {
                self.after.push(command);
            } else {
                self.before.push(command);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Field {
    Word(usize),
    Password(usize),
}

impl Field {
    fn all(count: usize) -> impl Iterator<Item = Self> {
        (0..count)
            .map(Self::Word)
            .chain((0..PASSPHRASE_IDS.len()).map(Self::Password))
    }

    fn id(self) -> Id {
        match self {
            Self::Word(i) => ImportPhrase::id(i),
            Self::Password(i) => Id::new(PASSPHRASE_IDS[i]),
        }
    }
}

impl WalletApp {
    fn focused_import_field(&self, ctx: &egui::Context) -> Option<Field> {
        let id = ctx.memory(egui::Memory::focused)?;
        Field::all(self.mnemonic.words.len()).find(|field| field.id() == id)
    }

    pub(super) fn order_import_events(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let managed = self.focused_import_field(ctx).is_some();
        let presses = raw.events.iter().filter(|event| is_press(event)).count();
        self.import_input
            .enqueue(raw, self.clipboard_gate.take_pastes(presses));
        self.import_input.dispatch(ctx, raw, managed);
    }

    pub(super) fn import_paste_blocked(&self) -> bool {
        self.setup == WalletSetup::Import
            && (self.mnemonic.paste_failed
                || self.import_input.failed_passphrases.contains(&true)
                || !self.import_input.before.is_empty()
                || !self.import_input.after.is_empty()
                || !self.import_input.pending.is_empty())
    }

    pub(super) fn apply_import_commands(&mut self, ctx: &egui::Context) {
        // Resolve focus only after egui's begin_pass. Clicks, selection, typing
        // and IME updates must commit before commands that follow them.
        let input = &mut self.import_input;
        let commands = std::mem::replace(&mut input.before, std::mem::take(&mut input.after));
        if !input.before.is_empty() {
            ctx.request_discard("commit import editor state before the next command");
            if !ctx.will_discard() {
                ctx.request_repaint();
            }
        }
        for command in commands {
            let Some(field) = self.focused_import_field(ctx) else {
                break;
            };
            match command {
                Command::Paste(revision) => self.paste_import(ctx, field, revision),
                Command::Tab { backwards } => {
                    let count = self.mnemonic.words.len();
                    let index = match field {
                        Field::Word(i) => i,
                        Field::Password(i) => count + i,
                    };
                    let target = index
                        .checked_add_signed(if backwards { -1 } else { 1 })
                        .and_then(|i| Field::all(count).nth(i));
                    if let Some(target) = target {
                        ctx.memory_mut(|m| m.request_focus(target.id()));
                    } else {
                        // Hand off to the adjacent non-secret widget.
                        ctx.memory_mut(|m| {
                            m.move_focus(if backwards {
                                egui::FocusDirection::Previous
                            } else {
                                egui::FocusDirection::Next
                            });
                        });
                        break;
                    }
                }
            }
        }
    }

    fn paste_import(&mut self, ctx: &egui::Context, field: Field, revision: Option<isize>) {
        self.message.clear();
        let text = revision
            .ok_or(WalletError::Input)
            .and_then(|revision| self.clipboard.paste_text_at(revision));
        match field {
            Field::Word(index) => {
                if text
                    .and_then(|value| self.mnemonic.paste(index, &value))
                    .is_err()
                {
                    self.mnemonic.paste_failed = true;
                    return;
                }
                // Replacing the entire phrase can remove the focused cell.
                let index = index.min(self.mnemonic.words.len() - 1);
                let id = ImportPhrase::id(index);
                set_cursor(ctx, id, self.mnemonic.words[index].chars().count());
                if id != field.id() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            Field::Password(index) => {
                let value = if index == 0 {
                    &mut self.passphrase
                } else {
                    &mut self.repeated_passphrase
                };
                self.import_input.failed_passphrases[index] = text
                    .and_then(|text| paste_passphrase(ctx, field.id(), value, &text))
                    .is_err();
            }
        }
    }
}
