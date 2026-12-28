use super::{
    ImportPhrase, Stage, WalletApp,
    editor_input::EditorInput,
    passphrase::{PASSPHRASE_IDS, PassphraseDraft},
    phrase::set_cursor,
};
use crate::editor_events::find_shortcut;
use crate::model::{Result, WalletError, WalletSetup};
use eframe::egui::{self, Event, Id, Key};
use std::collections::VecDeque;
use zeroize::Zeroizing;

struct WordRemoval {
    keep: usize,
    filled: usize,
}

/// All setup pages order Tab with edits. Only imports accept native pastes.
#[derive(Default)]
pub(super) struct ImportDraft {
    pub(super) mnemonic: ImportPhrase,
    input: WalletInputQueue,
    removal: Option<WordRemoval>,
    phrase_failed: bool,
    pub(super) passphrase: PassphraseDraft,
}

impl ImportDraft {
    #[cfg(test)]
    pub(super) fn has_pending_input(&self) -> bool {
        self.input.has_pending()
    }

    // The button and the submission path must agree even between egui passes.
    // Word validation and derivation happen only when submitting.
    pub(super) fn ready(&self) -> Result<()> {
        if self.input.has_pending() || self.removal.is_some() || self.passphrase.has_failed_paste()
        {
            return Err(WalletError::Input);
        }
        if self.phrase_failed {
            return Err(WalletError::Mnemonic);
        }
        Ok(())
    }

    pub(super) fn phrase(&self) -> Result<Zeroizing<String>> {
        self.ready()?;
        self.mnemonic.phrase()
    }

    pub(super) fn paste_phrase(&mut self, index: usize, text: Option<&str>) -> Result<()> {
        let result = text
            .ok_or(WalletError::Input)
            .and_then(|text| self.mnemonic.paste(index, text, self.phrase_failed));
        self.phrase_failed = result.is_err();
        result
    }

    pub(super) fn show_phrase(&mut self, ui: &mut egui::Ui, edits: &mut EditorInput) {
        let keep = self.mnemonic.header(ui);
        if keep != self.mnemonic.words.len() {
            // Only a manual change can discard part of a phrase. A complete
            // paste validates its replacement before changing any cells.
            let filled = self
                .mnemonic
                .words
                .iter()
                .skip(keep)
                .filter(|w| !w.is_empty())
                .count();
            if filled == 0 {
                self.mnemonic.words.resize_with(keep, Zeroizing::default);
            } else {
                self.input.clear_events(edits);
                self.mnemonic.visible_until = None;
                self.removal = Some(WordRemoval { keep, filled });
            }
        }
        if self.removal.is_some() {
            ui.disable();
        }
        self.mnemonic.show_words(ui, &mut self.phrase_failed, edits);
    }

    pub(super) fn removal_count(&self) -> Option<usize> {
        self.removal.as_ref().map(|removal| removal.filled)
    }

    pub(super) fn finish_removal(&mut self, confirmed: bool) {
        if let Some(removal) = self.removal.take()
            && confirmed
        {
            self.mnemonic.words.truncate(removal.keep);
        }
    }

    pub(super) fn lose_focus(&mut self, edits: &mut EditorInput) {
        self.removal = None;
        self.mnemonic.visible_until = None;
        self.input.clear_events(edits);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Paste(Option<isize>),
    Tab { backwards: bool },
}

enum Input {
    Widget(Event),
    Paste(Option<isize>),
}

#[derive(Default)]
struct WalletInputQueue {
    pending: VecDeque<Input>,
    before: Vec<Command>,
    after: Vec<Command>,
}

fn primary_press(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerButton {
            button: egui::PointerButton::Primary,
            pressed: true,
            ..
        }
    )
}

fn is_press(event: &Event) -> bool {
    matches!(event, Event::Key { pressed: true, .. }) || primary_press(event)
}

// A single click can usually share a pass with edits in other fields.
// Give egui a separate pass if the click repositions an existing selection
// or another focus change would obscure its caret.
fn needs_ordering(ctx: &egui::Context, events: &[Event]) -> bool {
    let mut clicked = false;
    for (index, event) in events.iter().enumerate() {
        if matches!(
            event,
            Event::Key {
                key: Key::Tab,
                pressed: true,
                ..
            }
        ) || clicked && find_shortcut(event)
        {
            return true;
        }
        if let Event::PointerButton { pos, .. } = event
            && primary_press(event)
        {
            if clicked
                || (events[..index].iter().any(is_edit)
                    && ctx
                        .memory(egui::Memory::focused)
                        .and_then(|id| ctx.read_response(id))
                        .is_some_and(|field| field.interact_rect.contains(*pos)))
            {
                return true;
            }
            clicked = true;
        }
    }
    false
}

fn is_edit(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::PointerButton { .. }
    )
}

impl WalletInputQueue {
    fn clear_events(&mut self, edits: &mut EditorInput) {
        if let Some(last) = self.pending.iter().rev().find_map(|input| match input {
            Input::Widget(Event::Ime(ime)) => Some(ime),
            _ => None,
        }) {
            edits.discard_ime(last);
        }
        self.pending.clear();
        self.before.clear();
        self.after.clear();
    }

    fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.before.is_empty() || !self.after.is_empty()
    }

    fn take_commands(&mut self) -> (Vec<Command>, bool) {
        let commands = std::mem::replace(&mut self.before, std::mem::take(&mut self.after));
        (commands, !self.before.is_empty())
    }

    // AppKit counts presses from the end and yields newest paste first.
    // Emit each paste immediately before its next press, after any intervening
    // text, IME or release events. Only the native positions need reversing.
    fn order_frame(
        &mut self,
        events: &mut Vec<Event>,
        mut remaining: usize,
        pastes: impl Iterator<Item = (usize, Option<isize>)>,
        managed: bool,
    ) -> bool {
        let mut pastes = pastes.collect::<Vec<_>>().into_iter().rev().peekable();
        for event in events.drain(..) {
            if is_press(&event) {
                while let Some((_, revision)) = pastes.next_if(|&(n, _)| n >= remaining) {
                    self.pending.push_back(Input::Paste(revision));
                }
                remaining -= 1;
            }
            self.pending.push_back(Input::Widget(event));
        }
        self.pending
            .extend(pastes.map(|(_, rev)| Input::Paste(rev)));
        self.dispatch(events, managed)
    }

    // egui sees one contiguous run of widget edits per frame. Navigation and
    // paste on either side run in order, never as shared text/paste events.
    fn dispatch(&mut self, events: &mut Vec<Event>, managed: bool) -> bool {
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
                    let edits = is_edit(&event);
                    let click = primary_press(&event);
                    let leave_click = find_shortcut(&event) && events.iter().any(primary_press);
                    if (edits && !self.after.is_empty()) || (editing && click) || leave_click {
                        self.pending.push_front(Input::Widget(event));
                        // egui hit-tests against the last pointer position in a
                        // pass. Keep the approach to a deferred click with it.
                        while click
                            && let Some(moved) =
                                events.pop_if(|e| matches!(e, Event::PointerMoved(_)))
                        {
                            self.pending.push_front(Input::Widget(moved));
                        }
                        return true;
                    }
                    editing |= edits;
                    events.push(event);
                    continue;
                }
            };
            if editing {
                self.after.push(command);
            } else {
                self.before.push(command);
            }
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Word(usize),
    Password(usize),
    Backup(usize),
}

impl Field {
    fn setup(count: usize) -> Vec<Self> {
        (0..count)
            .map(Self::Word)
            .chain((0..PASSPHRASE_IDS.len()).map(Self::Password))
            .collect()
    }

    fn id(self) -> Id {
        match self {
            Self::Word(i) => ImportPhrase::id(i),
            Self::Password(i) => Id::new(PASSPHRASE_IDS[i]),
            Self::Backup(i) => Id::new(super::BackupConfirmation::field_name(i)),
        }
    }
}

fn tab_target(field: Field, fields: &[Field], backwards: bool) -> Option<Field> {
    let index = fields.iter().position(|&item| item == field)?;
    let target = index.checked_add_signed(if backwards { -1 } else { 1 })?;
    fields.get(target).copied()
}

impl WalletApp {
    fn wallet_fields(&self) -> Vec<Field> {
        match self.stage {
            Stage::Confirm => self.backup_confirmation.order.map(Field::Backup).into(),
            Stage::Secrets => Field::setup(match self.setup {
                WalletSetup::Import => self.import.mnemonic.words.len(),
                WalletSetup::Create => 0,
            }),
            _ => Vec::new(),
        }
    }

    pub(super) fn order_wallet_events(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let on_form = matches!(self.stage, Stage::Secrets | Stage::Confirm);
        let confirming = self.import.removal.is_some();
        let editing = on_form && raw.focused && self.pending_navigation.is_none() && !confirming;
        if !editing {
            self.import.input.clear_events(&mut self.wallet_edits);
            self.clipboard_gate.clear_pastes();
            if on_form {
                // A focus change can arrive with the first candidate. Account
                // for it after queued edits, before any editor can register it.
                raw.events.retain(|event| match event {
                    Event::Ime(ime) => {
                        self.wallet_edits.discard_ime(ime);
                        false
                    }
                    Event::Text(_) => false,
                    Event::Key { modifiers, .. } if confirming => !modifiers.command,
                    _ => true,
                });
            }
        }
        self.wallet_edits.discard_stale_ime(raw, editing);
        if !editing {
            return;
        }
        let importing = self.stage == Stage::Secrets && self.setup == WalletSetup::Import;
        if !importing {
            self.clipboard_gate.clear_pastes();
            if !self.import.input.has_pending() && !needs_ordering(ctx, &raw.events) {
                return;
            }
        }
        let managed = ctx
            .memory(egui::Memory::focused)
            .is_some_and(|id| self.wallet_fields().iter().any(|field| field.id() == id));
        let presses = raw.events.iter().filter(|event| is_press(event)).count();
        let pastes = self.clipboard_gate.take_pastes(presses);
        if self
            .import
            .input
            .order_frame(&mut raw.events, presses, pastes, managed)
        {
            ctx.request_repaint();
        }
    }

    // Resolve queued paste and Tab commands before either the sidebar or the
    // form reads the pass. The command-line flow renders only the form.
    pub(super) fn prepare_wallet_editors(&mut self, ctx: &egui::Context) {
        if !matches!(self.stage, Stage::Secrets | Stage::Confirm) || self.wallet_edits.prepared(ctx)
        {
            return;
        }
        if self.pending_navigation.is_none() && ctx.input(|i| i.focused) {
            self.apply_wallet_commands(ctx);
        }
        let fields = self.wallet_fields();
        self.wallet_edits
            .prepare(ctx, fields.iter().map(|field| field.id()), None);
    }

    fn apply_wallet_commands(&mut self, ctx: &egui::Context) {
        if self.import.removal.is_some() {
            return;
        }
        // Resolve focus only after egui's begin_pass. Clicks, selection, typing
        // and IME updates must commit before commands that follow them.
        let (commands, needs_pass) = self.import.input.take_commands();
        if needs_pass {
            ctx.request_discard("commit wallet editor state before the next command");
            if !ctx.will_discard() {
                ctx.request_repaint();
            }
        }
        for command in commands {
            // A preceding paste may have resized the grid.
            let fields = self.wallet_fields();
            let focus = ctx.memory(egui::Memory::focused);
            let field = fields
                .iter()
                .find(|field| Some(field.id()) == focus)
                .copied();
            match command {
                Command::Paste(revision) => {
                    if let Some(field) = field {
                        self.paste_import(ctx, field, revision);
                    }
                }
                Command::Tab { backwards } => {
                    if let Some(target) =
                        field.and_then(|field| tab_target(field, &fields, backwards))
                    {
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
        if self.stage != Stage::Secrets || self.setup != WalletSetup::Import {
            return;
        }
        self.message.clear();
        let text = revision.and_then(|revision| self.clipboard.paste_text_at(revision).ok());
        let text = text.as_ref().map(|value| value.as_str());
        match field {
            Field::Word(index) => {
                if self.import.paste_phrase(index, text).is_err() {
                    return;
                }
                // Replacing the entire phrase can remove the focused cell.
                let index = index.min(self.import.mnemonic.words.len() - 1);
                let id = ImportPhrase::id(index);
                set_cursor(ctx, id, self.import.mnemonic.words[index].chars().count());
                if id != field.id() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            Field::Password(index) => self.import.passphrase.paste(ctx, index, text),
            Field::Backup(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Command::{Paste, Tab};
    use Field::{Password, Word};
    use egui::Modifiers;

    fn key(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn click() -> Event {
        Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn native_pastes_follow_text_ime_and_releases_between_presses() {
        let mut queue = WalletInputQueue::default();
        let mut events = vec![
            key(Key::A, Modifiers::COMMAND, true),
            Event::Text("x".into()),
            Event::Ime(egui::ImeEvent::Commit("字".into())),
            key(Key::A, Modifiers::COMMAND, false),
        ];
        let expected = events.clone();
        events.push(key(Key::Tab, Modifiers::SHIFT, true));
        let pastes = [(0, None), (1, Some(3)), (1, Some(2)), (2, Some(1))];
        assert!(!queue.order_frame(&mut events, 2, pastes.into_iter(), true));
        assert_eq!(events, expected);
        assert_eq!(queue.take_commands(), (vec![Paste(Some(1))], true));
        assert!(queue.has_pending());
        assert_eq!(
            queue.take_commands(),
            (
                vec![
                    Paste(Some(2)),
                    Paste(Some(3)),
                    Tab { backwards: true },
                    Paste(None)
                ],
                false
            )
        );
        assert!(!queue.has_pending());
    }

    #[test]
    fn edits_across_clicks_and_deferred_commands_need_separate_frames() {
        let mut queue = WalletInputQueue::default();
        let selection = key(Key::A, Modifiers::COMMAND, true);
        let ime = Event::Ime(egui::ImeEvent::Preedit("x".into()));
        let mut events = vec![
            click(),
            selection.clone(),
            key(Key::Tab, Modifiers::NONE, true),
            ime.clone(),
            click(),
        ];
        // The paste is between Cmd+A and Tab. The IME edit must wait for both.
        assert!(queue.order_frame(&mut events, 4, [(2, Some(7))].into_iter(), false));
        assert_eq!(events, [click(), selection]);
        assert_eq!(queue.take_commands(), (vec![], true));
        events.clear();
        assert!(queue.order_frame(&mut events, 0, std::iter::empty(), true));
        assert_eq!(events, [ime]);
        assert_eq!(
            queue.take_commands(),
            (vec![Paste(Some(7)), Tab { backwards: false }], false)
        );
        events.clear();
        assert!(!queue.order_frame(&mut events, 0, std::iter::empty(), true));
        assert_eq!(events, [click()]);
        assert!(!queue.has_pending());
    }

    #[test]
    fn repeated_tabs_cross_fields_and_stop_at_each_boundary() {
        let mut queue = WalletInputQueue::default();
        let mut events = [
            Modifiers::NONE,
            Modifiers::NONE,
            Modifiers::SHIFT,
            Modifiers::SHIFT,
        ]
        .map(|m| key(Key::Tab, m, true))
        .to_vec();
        assert!(!queue.order_frame(&mut events, 4, std::iter::empty(), true));
        assert_eq!(events, [] as [Event; 0]);
        let fields = Field::setup(12);
        let mut field = Word(11);
        let (commands, again) = queue.take_commands();
        assert!(!again);
        let targets: Vec<_> = commands
            .into_iter()
            .map(|command| {
                let Tab { backwards } = command else {
                    panic!("expected Tab")
                };
                field = tab_target(field, &fields, backwards).unwrap();
                field
            })
            .collect();
        assert_eq!(targets, [Password(0), Password(1), Password(0), Word(11)]);
        assert_eq!(tab_target(Word(0), &fields, true), None);
        assert_eq!(tab_target(Password(1), &fields, false), None);
    }

    #[test]
    fn clearing_input_drops_commands_on_both_sides_and_pending_clicks() {
        let mut queue = WalletInputQueue::default();
        let mut events = vec![click(), click()];
        assert!(queue.order_frame(&mut events, 2, [(1, None), (2, Some(1))].into_iter(), false));
        assert!(queue.has_pending());
        queue.clear_events(&mut EditorInput::default());
        assert!(!queue.has_pending());
        assert_eq!(queue.take_commands(), (vec![], false));
    }
}
