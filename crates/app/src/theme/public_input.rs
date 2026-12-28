mod tab_order;

use crate::editor_events::{Composition, find_shortcut, key_press, primary_press, primary_release};
use crate::model::{Result, WalletError};
use eframe::egui::{
    self, Event, FocusDirection, Id, ImeEvent, Key, TextBuffer, TextEdit, Ui,
    text_edit::TextEditState,
};
use tab_order::Neighbor;
pub(crate) use tab_order::{TabControls, TabGroup};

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
    tab: TabField,
    galley: std::sync::Arc<egui::Galley>,
    origin: egui::Pos2,
}

#[derive(Clone, Copy)]
struct TabField {
    pass: u64,
    id: egui::Id,
    rect: egui::Rect,
    neighbor: Option<Neighbor>,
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
    pub(crate) fn returning_tab(&self, ctx: &egui::Context, id: egui::Id) -> Option<usize> {
        self.last_shown.as_ref()?.tab.returning_tab(ctx, id)
    }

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

    pub(super) fn show(&mut self, ui: &mut Ui, tabs: FieldEvents<'_>) -> egui::Response {
        let id = ui.next_auto_id();
        let pass = ui.ctx().cumulative_pass_nr();
        // Only continue a draft seen in the preceding pass, or earlier
        // in this pass after a button activation. Presets and reloads replace drafts.
        let Some(last) = self
            .last_shown
            .as_ref()
            .map(|shown| shown.tab)
            .filter(|last| {
                let continuous = if tabs.resume.is_some() {
                    last.pass == pass
                } else {
                    last.pass + 1 == pass
                };
                continuous && last.id == id
            })
        else {
            return self.ordered(ui, id, tabs, EditorKind::Replacement);
        };
        if tabs.resume.is_some() || !tabs.steps.is_empty() {
            return self.ordered(ui, id, tabs, EditorKind::Draft);
        }
        let (response, neighbor) = last.draw(ui, |ui, steps| {
            self.ordered(ui, id, FieldEvents { steps, ..tabs }, EditorKind::Draft)
        });
        if let Some(last) = self.last_shown.as_mut() {
            last.tab.neighbor = neighbor;
        }
        response
    }

    fn ordered(
        &mut self,
        ui: &mut Ui,
        id: Id,
        tabs: FieldEvents<'_>,
        kind: EditorKind,
    ) -> egui::Response {
        ordered_editor(ui, id, tabs, kind, |ui, click| {
            if let Some(click) = click {
                if let Some(last) = &self.last_shown {
                    click.apply(&mut self.editor, &last.galley, last.origin);
                } else {
                    // A preset can replace the draft before its first draw.
                    // Hit-test the replacement at the new single-line origin.
                    let galley = ui.painter().layout_no_wrap(
                        self.text.clone(),
                        egui::FontSelection::Default.resolve(ui.style()),
                        ui.visuals().widgets.inactive.text_color(),
                    );
                    click.apply(
                        &mut self.editor,
                        &galley,
                        ui.available_rect_before_wrap().min,
                    );
                }
            }
            self.edit(ui, id)
        })
    }

    fn edit(&mut self, ui: &mut Ui, id: egui::Id) -> egui::Response {
        // Keep the cursor and history with this draft, even when another field
        // (e.g. the custom path instead of the index) occupies the same row.
        self.editor.clone().store(ui.ctx(), id);
        let output = TextEdit::singleline(self)
            .id(id)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_width(f32::INFINITY)
            .show(ui);
        self.editor = output.state;
        self.last_shown = Some(Presentation {
            tab: TabField {
                pass: ui.ctx().cumulative_pass_nr(),
                id,
                rect: output.response.interact_rect,
                neighbor: None,
            },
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

#[derive(Default, Clone, Copy)]
pub(super) struct FieldEvents<'a> {
    steps: &'a [Tab],
    grouped: bool,
    resume: Option<Composition>,
    following: &'a [Event],
    next: Option<&'a std::cell::Cell<Composition>>,
}

struct Tab {
    index: usize,
    target: Option<egui::Id>,
}

#[derive(Clone, Copy)]
enum Departure {
    Restore,
    Tab,
    Backtab,
}

#[derive(Clone, Copy)]
struct Click {
    pos: egui::Pos2,
    shift: bool,
    double: bool,
}

impl Click {
    fn apply(self, state: &mut TextEditState, galley: &egui::Galley, origin: egui::Pos2) {
        use egui::text::CCursorRange;
        use egui::text_selection::text_cursor_state::{
            ccursor_next_word, ccursor_previous_word, is_word_char,
        };

        let cursor = galley.cursor_from_pos(self.pos - origin);
        let selection = if self.double {
            // Match TextEdit's word selection at either side of a boundary.
            let text = galley.text();
            let mut chars = text.chars().skip(cursor.index.saturating_sub(1));
            let left = cursor.index > 0 && chars.next().is_some_and(is_word_char);
            let right = chars.next().is_some_and(is_word_char);
            let start = if !left && right {
                cursor
            } else {
                ccursor_previous_word(text, cursor)
            };
            let end = ccursor_next_word(text, if left { start } else { cursor });
            CCursorRange::two(start, end)
        } else {
            let mut range = CCursorRange::one(cursor);
            if self.shift
                && let Some(previous) = state.cursor.range(galley)
            {
                range.secondary = previous.secondary;
            }
            range
        };
        state.cursor.set_char_range(Some(selection));
    }
}

fn is_edit(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Copy
            | Event::Key { pressed: true, .. }
    )
}

#[derive(Clone, Copy, PartialEq)]
enum EditorKind {
    Search(egui::Rect),
    Draft,
    Replacement,
}

// egui counts clicks by time alone, across all controls. Remember the
// target and position of the last click even across idle passes.
#[derive(Default)]
struct EditorClicks {
    last: Option<(Id, egui::Pos2, f64)>,
    repeated: bool,
    correction: Option<Click>,
}

impl egui::Plugin for EditorClicks {
    fn debug_name(&self) -> &'static str {
        "Public input clicks"
    }

    fn on_begin_pass(&mut self, ctx: &egui::Context) {
        self.correction = None;
        if !ctx.input(|i| i.pointer.any_click()) {
            return;
        }
        let Some(id) = ctx
            .interaction_snapshot(|i| i.clicked)
            .filter(|_| ctx.input(|i| i.pointer.primary_clicked()))
        else {
            self.last = None;
            return;
        };
        let options = ctx.options(|o| o.input_options);
        ctx.input(|i| {
            for pos in i.raw.events.iter().filter_map(primary_release) {
                let repeated = self.last.is_some_and(|(target, last, time)| {
                    id == target
                        && pos.distance(last) <= options.max_click_dist
                        && i.time - time < options.max_double_click_delay
                });
                // After a click elsewhere, two clicks here should select one word.
                let triple = self.repeated && repeated;
                self.correction = (!triple).then_some(Click {
                    pos,
                    shift: false,
                    double: repeated,
                });
                self.last = Some((id, pos, i.time));
                self.repeated = repeated;
            }
        });
    }
}

struct Editor {
    id: Id,
    kind: EditorKind,
    rect: egui::Rect,
    max_click_dist: f32,
    correction: Option<Click>,
    composition: Composition,
    accepted: Vec<usize>,
}

impl Editor {
    fn new(ui: &Ui, id: Id, kind: EditorKind, resume: Option<Composition>) -> Self {
        let draft = (kind != EditorKind::Replacement).then_some(id);
        let composition = Composition::for_public_editor(ui.ctx(), draft, resume);
        let response = ui.ctx().read_response(id);
        let clicks = ui.ctx().plugin_or_default::<EditorClicks>();
        Self {
            id,
            kind,
            correction: response.as_ref().and_then(|r| {
                clicks
                    .lock()
                    .correction
                    .filter(|c| r.triple_clicked() || (!c.double && r.double_clicked()))
            }),
            rect: response.map_or(egui::Rect::NOTHING, |r| r.interact_rect),
            max_click_dist: ui.ctx().options(|o| o.input_options.max_click_dist),
            composition,
            accepted: vec![],
        }
    }

    fn recipient<'a>(
        &mut self,
        index: usize,
        ime: &ImeEvent,
        focused: bool,
        following: impl Iterator<Item = &'a Event>,
    ) -> bool {
        if matches!(ime, ImeEvent::Preedit(_))
            && !focused
            && matches!(self.composition, Composition::Idle)
        {
            self.composition = Composition::Discarded;
        }
        let owner = self
            .composition
            .recipient(ime, focused.then_some(self.id), following);
        // Search previews marked text. Leave the selection intact on blur:
        // egui collapses it on focus changes if it also receives Enabled.
        let preview = matches!(self.kind, EditorKind::Search(_))
            && focused
            && matches!(ime, ImeEvent::Preedit(_))
            && matches!(self.composition, Composition::Editing(_));
        if owner.is_some() || preview {
            self.accepted.push(index);
        }
        owner.is_some()
    }

    fn show(
        self,
        ui: &mut Ui,
        next: Option<&std::cell::Cell<Composition>>,
        render: impl FnOnce(&mut Ui) -> egui::Response,
    ) -> egui::Response {
        self.composition.finish_public_editor(ui.ctx(), next);
        let mut accepted = self.accepted.into_iter().peekable();
        super::route_ime(ui, |index, _| accepted.next_if_eq(&index).is_some(), render)
    }
}

struct Segment {
    events: std::ops::Range<usize>,
    click: Option<Click>,
    keep_cursor: bool,
    leave: Option<Departure>,
}

// Split at every focus change. A field may be both entered and left
// before egui takes its pointer snapshot (e.g. click, paste, Save).
fn segments(
    input: &egui::InputState,
    editor: &mut Editor,
    mut focused: bool,
    tab_target: bool,
    tabs: FieldEvents<'_>,
) -> Vec<Segment> {
    let events = &input.events;
    // Disabled and Commit can straddle an action in a single macOS batch.
    let following = |index: usize| events[index + 1..].iter().chain(tabs.following);
    // Only guarded forms filter clicks. On a split public form the
    // current slice is complete, so never rescan earlier actions.
    let raw = if tabs.grouped {
        events
    } else {
        &input.raw.events
    };
    let mut presses = raw.iter().filter_map(primary_press);
    let multiple_presses = tabs.resume.is_some() || presses.clone().nth(1).is_some();
    // Multiple presses in this pass already have ordered hit tests below.
    if multiple_presses {
        editor.correction = None;
    }
    // Guarded forms replay the press only. When the press came in an
    // earlier pass, a corrected double click selects the word on release.
    let word = editor.correction.filter(|click| click.double);
    let mut start = 0;
    let mut tabs = tabs.steps.iter().peekable();
    let mut edits = Vec::new();
    let release_only = editor.correction.is_some() && !input.pointer.primary_pressed();
    let mut click = word.filter(|_| release_only);
    let mut editing = false;
    let mut pending = false;
    // A previous control may have reclaimed focus in the pass with our press.
    let mut keep_cursor = release_only && click.is_none();

    for (index, event) in events.iter().enumerate() {
        let press = primary_press(event);
        let find = find_shortcut(event);
        let (leave, hit) = match event {
            _ if let Some((pos, modifiers)) = press => {
                // Match this press to its raw copy. Guarded forms omit
                // clicks on other fields, which break a double click.
                let adjacent = presses.position(|(raw, _)| raw == pos) == Some(0);
                let shift = modifiers.shift;
                let double = adjacent
                    && !editing
                    && !shift
                    && click.is_some_and(|previous| {
                        !previous.shift && pos.distance(previous.pos) <= editor.max_click_dist
                    });
                let hit = word.unwrap_or(Click { pos, shift, double });
                (Departure::Restore, editor.rect.contains(pos).then_some(hit))
            }
            _ if let Some((Key::Tab, modifiers)) = key_press(event) => (
                if modifiers.shift {
                    Departure::Backtab
                } else {
                    Departure::Tab
                },
                None,
            ),
            _ if find => (Departure::Restore, None),
            // Without a marked range a commit follows ordinary text. A
            // forward Tab can still grant focus as the TextEdit renders.
            Event::Ime(ImeEvent::Commit(_)) if matches!(editor.composition, Composition::Idle) => {
                editor.accepted.push(index);
                editing = true;
                continue;
            }
            Event::Ime(ime) => {
                let owner = editor.recipient(index, ime, focused, following(index));
                if owner && !focused {
                    edits.push(Segment {
                        events: index..index + 1,
                        click: None,
                        keep_cursor: false,
                        leave: Some(Departure::Restore),
                    });
                    start = index + 1;
                }
                editing |= focused && (owner || matches!(ime, ImeEvent::Preedit(_)));
                continue;
            }
            event if is_edit(event) => {
                editing = true;
                continue;
            }
            _ => continue,
        };
        let resolved = tabs.next_if(|tab| tab.index == index);
        // Even a click without text can anchor a later Shift selection
        // or a return by Tab. A plain click in the same field supersedes it.
        let preserve_click = click.is_some() && hit.is_none_or(|next| next.shift);
        if focused && (editing || preserve_click) {
            edits.push(Segment {
                events: start..index,
                click,
                keep_cursor,
                leave: Some(if resolved.is_some() {
                    Departure::Restore
                } else {
                    leave
                }),
            });
        }
        pending |= editing || preserve_click || resolved.is_some();
        start = index;
        // Find and the search frame only transfer focus. Returning to the
        // composing editor must also preserve its marked selection.
        keep_cursor = match editor.kind {
            EditorKind::Search(frame) if hit.is_none() => {
                find || press.is_some_and(|(pos, _)| frame.contains(pos))
            }
            _ => hit.is_some() && matches!(editor.composition, Composition::Editing(_)),
        };
        focused = resolved.map_or(
            keep_cursor || hit.is_some() || (matches!(leave, Departure::Tab) && tab_target),
            |tab| tab.target == Some(editor.id),
        );
        click = hit.filter(|_| !keep_cursor);
        editing = false;
    }
    // egui counts all releases in the pass. A distant click or a
    // return from another editor must still place a single caret.
    let position = click.filter(|click| {
        !input.pointer.primary_pressed()
            || !edits.is_empty()
            || (multiple_presses && !click.double)
            || editor.correction.is_some()
            // The snapshot may still report the previous widget's release.
            || (input.pointer.primary_released() && input.pointer.primary_down())
    });
    if (pending && (edits.is_empty() || focused)) || position.is_some() || keep_cursor {
        edits.push(Segment {
            events: start..events.len(),
            click: position,
            keep_cursor,
            leave: None,
        });
    }
    edits
}

const MAX_SEARCH_CHARS: usize = 128;

pub(crate) fn search_returning_tab(ctx: &egui::Context, id: egui::Id) -> Option<usize> {
    ctx.data(|data| data.get_temp::<TabField>(id))?
        .returning_tab(ctx, id)
}

pub(crate) fn reset_search(ctx: &egui::Context, id: egui::Id) {
    Composition::end_public_editor(ctx, id);
    ctx.data_mut(|data| {
        data.remove::<TabField>(id);
        data.remove::<egui::Pos2>(id);
    });
    TextEditState::default().store(ctx, id);
}

pub(crate) fn search_editor(
    ui: &mut Ui,
    id: egui::Id,
    frame: egui::Rect,
    search: &mut String,
) -> egui::Response {
    let pass = ui.ctx().cumulative_pass_nr();
    let mut field = TabField {
        pass,
        id,
        rect: frame,
        neighbor: None,
    };
    let last = ui
        .data(|data| data.get_temp::<TabField>(id))
        .filter(|last| last.pass + 1 == pass)
        .unwrap_or(field);
    let (response, neighbor) = last.draw(ui, |ui, tabs| {
        ordered_editor(
            ui,
            id,
            FieldEvents {
                steps: tabs,
                ..FieldEvents::default()
            },
            EditorKind::Search(frame),
            |ui, click| edit_search(ui, id, search, click),
        )
    });
    field.neighbor = neighbor;
    ui.data_mut(|data| data.insert_temp(id, field));
    response
}

fn edit_search(
    ui: &mut Ui,
    id: egui::Id,
    search: &mut String,
    click: Option<Click>,
) -> egui::Response {
    if let Some(click) = click {
        let origin = ui
            .data(|data| data.get_temp::<egui::Pos2>(id))
            .unwrap_or(ui.available_rect_before_wrap().min);
        let galley = ui.painter().layout_no_wrap(
            search.clone(),
            egui::FontSelection::Default.resolve(ui.style()),
            ui.visuals().widgets.inactive.text_color(),
        );
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        click.apply(&mut state, &galley, origin);
        state.store(ui.ctx(), id);
    }
    let output = TextEdit::singleline(search)
        .id(id)
        .hint_text("Search")
        .char_limit(MAX_SEARCH_CHARS)
        .frame(false)
        .margin(egui::Margin::ZERO)
        .desired_width(f32::INFINITY)
        .show(ui);
    ui.data_mut(|data| data.insert_temp(id, output.galley_pos));
    output.response
}

fn ordered_editor(
    ui: &mut Ui,
    id: egui::Id,
    tabs: FieldEvents<'_>,
    kind: EditorKind,
    mut draw: impl FnMut(&mut Ui, Option<Click>) -> egui::Response,
) -> egui::Response {
    if !ui.is_enabled() {
        return draw(ui, None);
    }
    let (outgoing, focus) = ui.memory(|m| {
        (
            tabs.resume.is_none()
                && (m.had_focus_last_frame(id) || (tabs.steps.is_empty() && m.has_focus(id))),
            m.focused(),
        )
    });
    // A button can hand focus to this editor on its first Tab. Resolve
    // that handoff before routing preedit or reading a later click.
    let tab_target = tabs.steps.is_empty()
        && ui.input(|i| i.key_pressed(Key::Tab))
        && ui.memory_mut(|m| {
            m.interested_in_focus(id, ui.layer_id());
            m.has_focus(id)
        });
    let same_draft = kind != EditorKind::Replacement;
    let mut editor = Editor::new(ui, id, kind, tabs.resume);
    let edits = ui.input(|i| segments(i, &mut editor, outgoing && same_draft, tab_target, tabs));
    // A later press may have moved focus away. Suppress the incorrect
    // release even if there is no edit left to replay in this field.
    let pointer = editor
        .correction
        .map(|_| ui.input_mut(|i| std::mem::take(&mut i.pointer)));
    let response = editor.show(ui, tabs.next, |ui| {
        if !same_draft && !tabs.grouped {
            return draw(ui, None);
        }
        apply_segments(ui, id, &edits, focus, draw)
    });
    if let Some(pointer) = pointer {
        ui.input_mut(|i| i.pointer = pointer);
    }
    response
}

fn apply_segments(
    ui: &mut Ui,
    id: Id,
    edits: &[Segment],
    focus: Option<Id>,
    mut draw: impl FnMut(&mut Ui, Option<Click>) -> egui::Response,
) -> egui::Response {
    let Some((last, prefix)) = edits.split_last() else {
        return draw(ui, None);
    };

    // The ranges refer to the original input. Consumed keys may shorten
    // the restored list, so advance the source independently.
    let mut source = ui.input_mut(|i| std::mem::take(&mut i.events)).into_iter();
    let mut restored = Vec::with_capacity(source.len());
    let mut consumed = 0;
    let mut apply = |ui: &mut Ui, edit: &Segment| {
        restored.extend(source.by_ref().take(edit.events.start - consumed));
        consumed = edit.events.end;
        let pointer = ui.input_mut(|input| {
            input.events.extend(source.by_ref().take(edit.events.len()));
            (edit.leave.is_some() || edit.click.is_some() || edit.keep_cursor)
                .then(|| std::mem::take(&mut input.pointer))
        });
        if pointer.is_some() {
            ui.memory_mut(|m| {
                if matches!(edit.leave, Some(Departure::Tab)) {
                    m.move_focus(FocusDirection::None);
                }
                m.request_focus(id);
            });
        }
        let response = draw(ui, edit.click);
        ui.input_mut(|input| {
            restored.append(&mut input.events);
            if let Some(pointer) = pointer {
                input.pointer = pointer;
            }
        });
        match edit.leave {
            Some(Departure::Restore) => ui.memory_mut(|m| {
                m.surrender_focus(id);
                if let Some(restore) =
                    focus.filter(|old| *old != id || edit.events.start < last.events.start)
                {
                    m.request_focus(restore);
                }
            }),
            Some(Departure::Tab) => ui.memory_mut(|m| {
                m.move_focus(FocusDirection::Next);
                m.interested_in_focus(id, ui.layer_id());
            }),
            Some(Departure::Backtab) | None => {}
        }
        response
    };
    // Only the final edit may advance the parent or paint. Keep
    // earlier TextEdits interactive so egui owns selection and undo.
    let mut changed = false;
    for edit in prefix {
        let mut hidden = Ui::new(
            ui.ctx().clone(),
            id.with(edit.events.start),
            egui::UiBuilder::new()
                .layer_id(ui.layer_id())
                .max_rect(ui.available_rect_before_wrap())
                .layout(*ui.layout())
                .style(std::sync::Arc::clone(ui.style())),
        );
        hidden.set_clip_rect(egui::Rect::NOTHING);
        changed |= apply(&mut hidden, edit).changed();
    }
    let mut response = apply(ui, last);
    restored.extend(source);
    ui.input_mut(|input| input.events = restored);
    if changed {
        response.mark_changed();
    }
    response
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

    #[test]
    fn double_click_selects_only_the_word_even_after_clicking_another_control() {
        use crate::test_ui;

        for previous in [false, true] {
            let ctx = test_ui::context();
            let mut draft = PublicInput::from("alpha beta");
            let mut draw = |events| {
                let mut raw = test_ui::screen(480., 320.);
                raw.events = events;
                test_ui::panel(&ctx, raw, |ui| {
                    let _ = ui.button("Before");
                    crate::theme::public_field(ui, "Name", &mut draft);
                })
            };
            let out = draw(vec![]);
            let mut click = |pos| {
                let mut raw = egui::RawInput::default();
                test_ui::click(&mut raw, pos);
                draw(raw.events);
            };
            if previous {
                click(test_ui::text_rect(&out, "Before").center());
            }
            let word = test_ui::text_rect(&out, "alpha beta").left_center() + egui::vec2(4., 0.);
            click(word);
            click(word);
            draw(vec![Event::Text("x".into())]);
            assert_eq!(draft.complete(), Ok("x beta"), "previous click: {previous}");
        }
    }

    #[test]
    fn first_tab_into_a_field_can_start_a_composition() {
        use crate::test_ui;
        for split in [false, true] {
            let ctx = test_ui::context();
            let mut draft = PublicInput::from("x");
            let mut draw = |events| {
                let mut raw = test_ui::screen(480., 320.);
                raw.events = events;
                let mut ids = None;
                test_ui::panel(&ctx, raw, |ui| {
                    ids = Some((
                        ui.button("Before").id,
                        crate::theme::public_field(ui, "Name", &mut draft),
                    ));
                });
                ids.unwrap()
            };
            let (before, name) = draw(vec![]);
            ctx.memory_mut(|m| m.request_focus(before));
            let mut events = vec![
                test_ui::key_event(Key::Tab, egui::Modifiers::NONE),
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("wen".into())),
            ];
            if split {
                draw(std::mem::take(&mut events));
            }
            events.push(Event::Ime(ImeEvent::Commit("文".into())));
            draw(events);
            assert!(ctx.memory(|m| m.has_focus(name)));
            assert_eq!(draft.complete(), Ok("x文"));
        }
    }

    #[test]
    fn shift_tab_returns_only_from_the_control_that_received_focus() {
        use crate::test_ui;
        for (switched, replaced, expected) in [
            (false, false, "basex"),
            (true, false, "base"),
            (false, true, "new"),
        ] {
            let ctx = test_ui::context();
            let mut draft = PublicInput::from("base");
            let screen = || test_ui::screen(480., 320.);
            let draw = |raw, draft: &mut PublicInput| {
                let mut ids = None;
                test_ui::panel(&ctx, raw, |ui| {
                    ids = Some((
                        crate::theme::public_field(ui, "Name", draft),
                        ui.button("Next").id,
                        ui.button("Other").id,
                    ));
                });
                ids.unwrap()
            };
            let (source, next, other) = draw(screen(), &mut draft);
            ctx.memory_mut(|m| m.request_focus(source));
            let mut raw = screen();
            test_ui::press(&mut raw, Key::Tab);
            draw(raw, &mut draft);
            assert_eq!(ctx.memory(egui::Memory::focused), Some(next));
            if switched {
                ctx.memory_mut(|m| m.request_focus(other));
            }
            if replaced {
                draft = "new".into();
            }
            let mut raw = screen();
            raw.events
                .push(test_ui::key_event(Key::Tab, egui::Modifiers::SHIFT));
            raw.events.push(Event::Text("x".into()));
            draw(raw, &mut draft);
            assert_eq!(draft.complete(), Ok(expected));
        }
    }
}
