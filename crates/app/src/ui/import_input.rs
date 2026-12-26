use super::{
    ImportPhrase, Stage, WalletApp,
    phrase::{PASSPHRASE_IDS, secret_field, set_cursor, track_secret_edit},
};
use crate::{
    model::{Result, WalletError, WalletSetup},
    theme,
};
use eframe::egui::{self, Event, Id, Key, TextBuffer, TextEdit};
use std::collections::VecDeque;
use zeroize::Zeroizing;

struct WordRemoval {
    keep: usize,
    filled: usize,
}

/// Uncommitted import edits. The two passphrase buffers are shared with wallet
/// creation, but their paste failures apply only to this import.
#[derive(Default)]
pub(super) struct ImportDraft {
    pub(super) mnemonic: ImportPhrase,
    input: ImportInputQueue,
    removal: Option<WordRemoval>,
    phrase_failed: bool,
    failed_passphrases: [bool; 2],
}

impl ImportDraft {
    #[cfg(test)]
    pub(super) fn failed_passphrases(&self) -> [bool; 2] {
        self.failed_passphrases
    }

    #[cfg(test)]
    pub(super) fn has_pending_input(&self) -> bool {
        self.input.has_pending()
    }

    // The button and the submission path must agree even between egui passes.
    // Word validation and derivation happen only when submitting.
    pub(super) fn ready(&self) -> Result<()> {
        if self.input.has_pending()
            || self.removal.is_some()
            || self.failed_passphrases.contains(&true)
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

    pub(super) fn show_phrase(&mut self, ui: &mut egui::Ui) {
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
                self.input.clear_events();
                self.mnemonic.visible_until = None;
                self.removal = Some(WordRemoval { keep, filled });
            }
        }
        if self.removal.is_some() {
            ui.disable();
        }
        self.mnemonic.show_words(ui, &mut self.phrase_failed);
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

    pub(super) fn lose_focus(&mut self) {
        self.removal = None;
        self.mnemonic.visible_until = None;
        self.input.clear_events();
    }

    pub(super) fn record_passphrase_paste(&mut self, index: usize, result: Result<()>) {
        self.failed_passphrases[index] = result.is_err();
    }

    pub(super) fn passphrase_field(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        label: &str,
        value: &mut Zeroizing<String>,
    ) {
        let failed = &mut self.failed_passphrases[index];
        let (_, before) = track_secret_edit(value, *failed, |buffer| {
            secret_field(ui, label, PASSPHRASE_IDS[index], buffer)
        });
        if before.is_some_and(|old| old != *value) {
            *failed = false;
        }
        if *failed {
            theme::footnote_tinted(
                ui,
                "Paste failed. Paste again or edit this field to continue.",
                theme::palette(ui).danger_ink,
            );
        }
    }

    pub(super) fn choose_no_passphrase(&mut self, first: &str, second: &str) {
        if first.is_empty() && second.is_empty() {
            self.failed_passphrases = [false; 2];
        }
    }
}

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
struct ImportInputQueue {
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

impl ImportInputQueue {
    fn clear_events(&mut self) {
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

fn tab_target(field: Field, count: usize, backwards: bool) -> Option<Field> {
    let index = match field {
        Field::Word(i) => i,
        Field::Password(i) => count + i,
    };
    let target = index.checked_add_signed(if backwards { -1 } else { 1 })?;
    Field::all(count).nth(target)
}

fn clamp_word_index(index: usize, count: usize) -> usize {
    index.min(count - 1)
}

impl WalletApp {
    fn focused_import_field(&self, ctx: &egui::Context) -> Option<Field> {
        let id = ctx.memory(egui::Memory::focused)?;
        Field::all(self.import.mnemonic.words.len()).find(|field| field.id() == id)
    }

    pub(super) fn order_import_events(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let confirming = self.import.removal.is_some();
        if confirming {
            // Keep modal keyboard navigation, but drop edits and app shortcuts.
            raw.events.retain(|event| match event {
                Event::Text(_) | Event::Ime(_) => false,
                Event::Key { modifiers, .. } => !modifiers.command,
                _ => true,
            });
        }
        if self.stage != Stage::Secrets
            || self.setup != WalletSetup::Import
            || !raw.focused
            || self.pending_navigation.is_some()
            || confirming
        {
            self.import.input.clear_events();
            self.clipboard_gate.clear_pastes();
            return;
        }
        let managed = self.focused_import_field(ctx).is_some();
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

    pub(super) fn apply_import_commands(&mut self, ctx: &egui::Context) {
        if self.import.removal.is_some() {
            return;
        }
        // Resolve focus only after egui's begin_pass. Clicks, selection, typing
        // and IME updates must commit before commands that follow them.
        let (commands, needs_pass) = self.import.input.take_commands();
        if needs_pass {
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
                    let count = self.import.mnemonic.words.len();
                    if let Some(target) = tab_target(field, count, backwards) {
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
                if self
                    .import
                    .paste_phrase(index, text.as_ref().ok().map(|s| s.as_str()))
                    .is_err()
                {
                    return;
                }
                // Replacing the entire phrase can remove the focused cell.
                let index = clamp_word_index(index, self.import.mnemonic.words.len());
                let id = ImportPhrase::id(index);
                set_cursor(ctx, id, self.import.mnemonic.words[index].chars().count());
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
                let result = text.and_then(|text| paste_passphrase(ctx, field.id(), value, &text));
                self.import.record_passphrase_paste(index, result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;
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
        let mut queue = ImportInputQueue::default();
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
        let mut queue = ImportInputQueue::default();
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
    fn shift_tab_select_all_and_paste_keep_order_across_frame_splits() {
        for split in 0..4 {
            let mut queue = ImportInputQueue::default();
            let mut events = vec![key(Key::Tab, Modifiers::SHIFT, true)];
            let mut commands = Vec::new();
            let mut selected = false;
            let select = key(Key::A, Modifiers::COMMAND, true);
            for step in 0..3 {
                if step == 1 {
                    events.push(select.clone());
                }
                if step < 2 && split & (1 << step) == 0 {
                    continue;
                }
                let presses = events.len();
                let pastes = (step == 2).then_some((0, Some(7)));
                assert!(!queue.order_frame(&mut events, presses, pastes.into_iter(), true));
                let (before, again) = queue.take_commands();
                commands.extend(before);
                if !events.is_empty() {
                    assert_eq!(events.as_slice(), std::slice::from_ref(&select));
                    assert!(!selected);
                    selected = true;
                    assert_eq!(commands, [Tab { backwards: true }]);
                    events.clear();
                }
                if again {
                    let (after, more) = queue.take_commands();
                    assert!(!more);
                    commands.extend(after);
                }
            }
            assert!(selected);
            assert_eq!(commands, [Tab { backwards: true }, Paste(Some(7))]);
            assert!(!queue.has_pending());
        }
    }

    #[test]
    fn repeated_tabs_cross_fields_and_stop_at_each_boundary() {
        let mut queue = ImportInputQueue::default();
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
        let mut field = Word(11);
        let (commands, again) = queue.take_commands();
        assert!(!again);
        let targets: Vec<_> = commands
            .into_iter()
            .map(|command| {
                let Tab { backwards } = command else {
                    panic!("expected Tab")
                };
                field = tab_target(field, 12, backwards).unwrap();
                field
            })
            .collect();
        assert_eq!(targets, [Password(0), Password(1), Password(0), Word(11)]);
        assert_eq!(tab_target(Word(0), 12, true), None);
        assert_eq!(tab_target(Password(1), 12, false), None);
        assert_eq!(clamp_word_index(23, 12), 11);
        assert_eq!(clamp_word_index(3, 12), 3);
    }

    #[test]
    fn clearing_input_drops_commands_on_both_sides_and_pending_clicks() {
        let mut queue = ImportInputQueue::default();
        let mut events = vec![click(), click()];
        assert!(queue.order_frame(&mut events, 2, [(1, None), (2, Some(1))].into_iter(), false));
        assert!(queue.has_pending());
        queue.clear_events();
        assert!(!queue.has_pending());
        assert_eq!(queue.take_commands(), (vec![], false));
    }

    #[test]
    fn only_a_net_edit_or_successful_paste_repairs_each_password() {
        let mut draft = ImportDraft::default();
        for i in 0..2 {
            draft.record_passphrase_paste(i, Err(WalletError::Input));
        }
        let mut value = Zeroizing::new("old".into());
        let ctx = test_ui::context();
        let screen = || test_ui::screen(460., 200.);
        let mut draw = |draft: &mut ImportDraft, input| {
            test_ui::panel(&ctx, input, |ui| {
                draft.passphrase_field(ui, 0, "Password", &mut value);
            });
        };
        draw(&mut draft, screen());
        ctx.memory_mut(|m| m.request_focus(Id::new(PASSPHRASE_IDS[0])));
        let mut replace = screen();
        replace.events.push(egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        replace.events.push(egui::Event::Text("old".into()));
        draw(&mut draft, replace);
        assert_eq!(draft.failed_passphrases, [true, true]);
        let mut edit = screen();
        edit.events.push(egui::Event::Text("x".into()));
        draw(&mut draft, edit);
        assert_eq!(draft.failed_passphrases, [false, true]);
        assert_eq!(draft.ready().err(), Some(WalletError::Input));
        draft.record_passphrase_paste(1, Ok(()));
        assert!(draft.ready().is_ok());
    }
}
