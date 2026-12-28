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

// Keep the distance from the edge while Tab is outside this group.
// Only trust it while the actual recipient still holds focus.
#[derive(Clone, Copy)]
struct Neighbor {
    offset: isize,
    id: Option<egui::Id>,
}

impl Neighbor {
    fn target(self, ctx: &egui::Context) -> Option<egui::Id> {
        self.id.or_else(|| {
            ctx.with_plugin(|target: &mut TabTarget| target.focused)
                .flatten()
        })
    }

    fn focused(self, ctx: &egui::Context, source: egui::Id) -> Option<Self> {
        let id = self.target(ctx)?;
        // Earlier widgets may already have forwarded focus on Tab.
        // A newly inserted button may have taken the final step. Honor
        // that actual recipient instead of routing its edit to the field.
        let forwarded = self.offset < 0
            && (self.offset < -1 || ctx.memory(|m| m.focused().is_none()))
            && ctx.input(|i| i.key_pressed(Key::Tab))
            && ctx
                .with_plugin(|target: &mut TabTarget| target.initial)
                .flatten()
                == Some(id);
        (id != source && (forwarded || ctx.memory(|m| m.has_focus(id)))).then_some(Self {
            id: Some(id),
            ..self
        })
    }
}

// egui resolves forward Tab as later widgets render. Shift+Tab takes
// effect at the start of the following pass, before any widgets render.
#[derive(Default)]
struct TabTarget {
    initial: Option<egui::Id>,
    pending: Option<FocusDirection>,
    surrender: Option<egui::SurrenderFocusOn>,
    focused: Option<egui::Id>,
}

impl TabTarget {
    fn observe(ui: &Ui, offset: isize) -> Neighbor {
        let direction = if offset < 0 {
            FocusDirection::Previous
        } else {
            FocusDirection::Next
        };
        let observer = ui.ctx().plugin_or_default::<Self>();
        let mut observer = observer.lock();
        observer.pending = Some(direction);
        // A click before Tab must not surrender focus again when the next
        // control renders. The original option is restored at end of pass.
        if direction == FocusDirection::Next
            && ui.input(|i| i.pointer.primary_pressed())
            && observer.surrender.is_none()
        {
            observer.surrender = Some(ui.ctx().options_mut(|o| {
                std::mem::replace(
                    &mut o.input_options.surrender_focus_on,
                    egui::SurrenderFocusOn::Never,
                )
            }));
        }
        Neighbor { offset, id: None }
    }
}

impl egui::Plugin for TabTarget {
    fn debug_name(&self) -> &'static str {
        "Public input Tab target"
    }

    fn on_begin_pass(&mut self, ctx: &egui::Context) {
        self.initial = ctx.memory(egui::Memory::focused);
        if self.pending.take() == Some(FocusDirection::Previous) {
            self.focused = self.initial;
        }
    }

    fn on_end_pass(&mut self, ctx: &egui::Context) {
        if let Some(saved) = self.surrender.take() {
            ctx.options_mut(|o| o.input_options.surrender_focus_on = saved);
        }
        self.focused = if self.pending == Some(FocusDirection::Next) {
            ctx.memory(egui::Memory::focused)
        } else {
            None
        };
    }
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

impl TabField {
    fn draw(
        mut self,
        ui: &mut Ui,
        draw: impl FnOnce(&mut Ui, &[Tab]) -> egui::Response,
    ) -> (egui::Response, Option<Neighbor>) {
        let stops = [TabStop::Editor(self.id, self.rect)];
        let order = TabOrder::resolve(ui, &stops, &mut self.neighbor);
        let response = order.draw(ui, &mut self.neighbor, draw);
        (response, self.neighbor)
    }

    // A guarded form must identify an incoming Tab before routing IME
    // commits. The previous control may have already forwarded focus.
    fn returning_tab(self, ctx: &egui::Context, id: egui::Id) -> Option<usize> {
        if self.id != id || self.pass + 1 != ctx.cumulative_pass_nr() {
            return None;
        }
        let neighbor = self.neighbor?.focused(ctx, id)?;
        ctx.input(|input| {
            let mut offset = neighbor.offset;
            // Pass all the intervening Tabs to the editor. Sending only
            // the last one would leave its local position outside the field.
            let mut first = None;
            for (index, event) in input.raw.events.iter().enumerate() {
                match focus_change(event) {
                    Some(FocusChange::Tab { shift }) => {
                        first.get_or_insert(index);
                        offset += if shift { -1 } else { 1 };
                        if offset == 0 {
                            return first;
                        }
                    }
                    Some(_) => break,
                    None => {}
                }
            }
            None
        })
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
        // A preset or mode change can replace the draft before this row
        // renders. Only finish earlier edits on the draft that received them.
        let id = ui.next_auto_id();
        if tabs.start > 0 {
            return self.ordered(ui, id, tabs);
        }
        let Some(last) = self
            .last_shown
            .as_ref()
            .map(|shown| shown.tab)
            .filter(|last| last.pass + 1 == ui.ctx().cumulative_pass_nr() && last.id == id)
        else {
            return super::with_ime_commits(ui, |ui| self.edit(ui, id));
        };
        if !tabs.steps.is_empty() {
            return self.ordered(ui, id, tabs);
        }
        let (response, neighbor) = last.draw(ui, |ui, steps| {
            self.ordered(ui, id, FieldEvents { steps, start: 0 })
        });
        if let Some(last) = self.last_shown.as_mut() {
            last.tab.neighbor = neighbor;
        }
        response
    }

    fn ordered(&mut self, ui: &mut Ui, id: egui::Id, tabs: FieldEvents<'_>) -> egui::Response {
        ordered_editor(ui, id, egui::Rect::NOTHING, tabs, |ui, click| {
            if let (Some(click), Some(last)) = (click, &self.last_shown) {
                click.apply(&mut self.editor, &last.galley, last.origin);
            }
            super::with_ime_commits(ui, |ui| self.edit(ui, id))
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

// Typing and editing keys on an adjacent button leave keyboard focus
// there. Both the guarded route and the editor follow the same moves.
enum FocusChange {
    Press(egui::Pos2),
    Tab { shift: bool },
    Leave,
}

fn focus_change(event: &Event) -> Option<FocusChange> {
    if let Some(click) = press(event) {
        return Some(FocusChange::Press(click.pos));
    }
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    match key {
        Key::Tab => Some(FocusChange::Tab {
            shift: modifiers.shift,
        }),
        Key::Escape => Some(FocusChange::Leave),
        Key::F | Key::N | Key::Comma if modifiers.matches_logically(egui::Modifiers::COMMAND) => {
            Some(FocusChange::Leave)
        }
        _ => None,
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct FieldEvents<'a> {
    steps: &'a [Tab],
    start: usize,
}

struct Tab {
    index: usize,
    target: Option<egui::Id>,
}

#[derive(Clone, Copy)]
enum TabStop {
    Editor(egui::Id, egui::Rect),
    Button(egui::Id),
}

impl TabStop {
    fn id(self) -> egui::Id {
        match self {
            Self::Editor(id, _) | Self::Button(id) => id,
        }
    }
}

// Keep one pass of widget identities and editor hit areas. The controls
// themselves define the keyboard order, including any intervening buttons.
#[derive(Default)]
pub(crate) struct TabGroup {
    pass: Option<u64>,
    stops: Vec<TabStop>,
    neighbor: Option<Neighbor>,
}

pub(crate) struct TabControls<'a> {
    stops: &'a mut Vec<TabStop>,
    steps: &'a [Tab],
    presses: Option<&'a [Activation]>,
    choice: Option<usize>,
}

impl<'a> TabControls<'a> {
    pub(crate) fn button_clicked(&mut self, button: &egui::Response) -> bool {
        let slot = self.stops.len();
        self.register_button(button)
            || button.enabled()
                && self
                    .presses
                    .is_some_and(|presses| presses.iter().any(|press| press.slot == slot))
    }

    // egui synthesizes a click on whichever button has final focus.
    // With Tab and Enter/Space together, handle the keys separately.
    fn register_button(&mut self, button: &egui::Response) -> bool {
        if !button.enabled() {
            return false;
        }
        self.stops.push(TabStop::Button(button.id));
        if self.presses.is_some() {
            button.clicked_by(PointerButton::Primary)
        } else {
            button.clicked()
        }
    }

    // Apply the next row's keyboard choices in event order, not visual
    // order. A true result starts a new draft for the dependent fields.
    pub(crate) fn choices(&mut self, count: usize, mut choose: impl FnMut(usize) -> bool) {
        self.choice = None;
        let first = self.stops.len();
        let range = first..first + count;
        for press in self.presses.unwrap_or_default() {
            if range.contains(&press.slot) && choose(press.slot - first) {
                self.choice = Some(press.index);
            }
        }
    }

    pub(crate) fn choice_clicked(&mut self, button: &egui::Response) -> bool {
        let clicked = self.register_button(button);
        if clicked && self.presses.is_some() {
            self.choice = button.ctx.input(|i| {
                i.events.iter().rposition(|e| {
                    matches!(
                        e,
                        Event::PointerButton {
                            button: PointerButton::Primary,
                            pressed: false,
                            ..
                        }
                    )
                })
            });
        }
        clicked
    }

    fn events(&self, value: &PublicInput) -> FieldEvents<'a> {
        // Presets and curves replace only the dependent drafts. Surviving
        // fields (e.g. the name) still receive their entire edit sequence.
        let start = if value.last_shown.is_none() && self.presses.is_some() {
            self.choice.map_or(0, |index| index + 1)
        } else {
            0
        };
        FieldEvents {
            steps: self.steps,
            start,
        }
    }

    pub(crate) fn text_field(&mut self, ui: &mut Ui, value: &mut PublicInput, width: f32) {
        self.editor(&super::field_with_tabs(
            ui,
            value,
            width,
            self.events(value),
        ));
    }

    pub(crate) fn public_field(&mut self, ui: &mut Ui, title: &str, value: &mut PublicInput) {
        self.editor(&super::labeled_field(ui, title, value, self.events(value)));
    }

    fn editor(&mut self, response: &egui::Response) {
        if response.enabled() {
            self.stops
                .push(TabStop::Editor(response.id, response.interact_rect));
        }
    }
}

impl TabGroup {
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        draw: impl FnOnce(&mut Ui, &mut TabControls<'_>) -> super::ButtonClicks,
    ) -> super::ButtonClicks {
        let pass = ui.ctx().cumulative_pass_nr();
        let order = if self.pass.replace(pass).is_some_and(|prev| prev + 1 == pass) {
            TabOrder::resolve(ui, &self.stops, &mut self.neighbor)
        } else {
            self.neighbor = None;
            TabOrder::default()
        };
        self.stops.clear();
        let clicks = order.draw(ui, &mut self.neighbor, |ui, steps| {
            let mut controls = TabControls {
                stops: &mut self.stops,
                steps,
                presses: order.presses.as_deref().filter(|_| !steps.is_empty()),
                choice: None,
            };
            let mut clicks = draw(ui, &mut controls);
            clicks.default = controls.button_clicked(&clicks.default_button);
            clicks
        });
        // A keyboard activation can expand or collapse this form.
        if order.presses.is_some()
            && let Some(Destination {
                slot, offset: 0, ..
            }) = order.destination
            && let Some(stop) = self.stops.get(slot)
        {
            ui.memory_mut(|m| m.request_focus(stop.id()));
        }
        clicks
    }
}

#[derive(Clone, Copy)]
struct Destination {
    id: egui::Id,
    slot: usize,
    // Zero on a known control, otherwise the signed distance from the edge.
    offset: isize,
}

struct Activation {
    slot: usize,
    index: usize,
}

#[derive(Default)]
struct TabOrder {
    steps: Vec<Tab>,
    destination: Option<Destination>,
    presses: Option<Vec<Activation>>,
}

impl TabOrder {
    // egui normally resolves only one move per pass. Walk the events
    // without clamping to the group: outside controls never get edits
    // here, but reversing the same number of steps returns to the edge.
    fn resolve(ui: &Ui, stops: &[TabStop], neighbor: &mut Option<Neighbor>) -> Self {
        let mut order = Self::default();
        let Some(last) = stops.len().checked_sub(1) else {
            return order;
        };
        let end = isize::try_from(last).expect("a slice fits in isize");
        *neighbor = neighbor
            .and_then(|n| n.focused(ui.ctx(), stops[if n.offset < 0 { 0 } else { last }].id()));
        if !ui.is_enabled() || !ui.input(|i| i.key_pressed(Key::Tab)) {
            return order;
        }
        let mut current = neighbor
            .map(|n| {
                if n.offset < 0 {
                    n.offset
                } else {
                    end + n.offset
                }
            })
            .or_else(|| {
                ui.memory(|m| stops.iter().position(|s| m.has_focus(s.id())))
                    .and_then(|i| isize::try_from(i).ok())
            });
        ui.input(|input| {
            for (index, event) in input.events.iter().enumerate() {
                if matches!(
                    event,
                    Event::Key {
                        key: Key::Space | Key::Enter,
                        pressed: true,
                        ..
                    }
                ) {
                    let presses = order.presses.get_or_insert_default();
                    if let Some(slot) = current.and_then(|i| usize::try_from(i).ok())
                        && matches!(stops.get(slot), Some(TabStop::Button(_)))
                    {
                        presses.push(Activation { slot, index });
                    }
                }
                match focus_change(event) {
                    Some(FocusChange::Press(pos)) => {
                        current = stops
                            .iter()
                            .position(
                                |s| matches!(s, TabStop::Editor(_,rect) if rect.contains(pos)),
                            )
                            .and_then(|i| isize::try_from(i).ok());
                        order.destination = None;
                    }
                    Some(FocusChange::Leave) => {
                        current = None;
                        order.destination = None;
                    }
                    Some(FocusChange::Tab { shift }) => {
                        let Some(position) = current.as_mut() else {
                            continue;
                        };
                        *position += if shift { -1 } else { 1 };
                        let slot = (*position).clamp(0, end);
                        let offset = *position - slot;
                        let slot = usize::try_from(slot).expect("clamped to the group");
                        let target = match stops[slot] {
                            TabStop::Editor(id, _) if offset == 0 => Some(id),
                            _ => None,
                        };
                        order.steps.push(Tab { index, target });
                        order.destination = Some(Destination {
                            id: stops[slot].id(),
                            slot,
                            offset,
                        });
                    }
                    None => {}
                }
            }
        });
        order
    }

    // Hand Tab back to egui at each edge. Keep the pointer snapshot out
    // of the following control if a later Tab won focus.
    fn draw<T>(
        &self,
        ui: &mut Ui,
        neighbor: &mut Option<Neighbor>,
        fields: impl FnOnce(&mut Ui, &[Tab]) -> T,
    ) -> T {
        if !self.steps.is_empty() {
            ui.memory_mut(|m| {
                m.move_focus(FocusDirection::None);
                if let Some(Destination { id, offset, .. }) = self.destination {
                    if offset < 0
                        && let Some(previous) = neighbor.filter(|n| n.offset < 0).and_then(|n| n.id)
                    {
                        if m.focused().is_none() {
                            // A batched outward move can leave the actual focus
                            // one step away. Consume egui's early handoff until
                            // the matching number of Tabs has returned.
                            m.interested_in_focus(id, ui.layer_id());
                            m.request_focus(previous);
                        }
                        return;
                    }
                    m.request_focus(id);
                    if offset < 0 {
                        m.move_focus(FocusDirection::Previous);
                        m.interested_in_focus(id, ui.layer_id());
                    }
                    if offset != 0 {
                        m.surrender_focus(id);
                    }
                }
            });
        }
        let pointer = self
            .destination
            .map(|_| ui.input_mut(|input| std::mem::take(&mut input.pointer)));
        let result = fields(ui, &self.steps);
        if let Some(Destination { id, offset, .. }) = self.destination
            && offset > 0
        {
            ui.memory_mut(|m| {
                m.request_focus(id);
                m.move_focus(FocusDirection::Next);
                m.interested_in_focus(id, ui.layer_id());
            });
        }
        if let Some(pointer) = pointer {
            ui.input_mut(|input| input.pointer = pointer);
        }
        if let Some(Destination { offset, .. }) = self.destination
            && offset != 0
        {
            *neighbor = Some(TabTarget::observe(ui, offset));
        }
        result
    }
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

fn press(event: &Event) -> Option<Click> {
    match event {
        Event::PointerButton {
            pressed: true,
            button: PointerButton::Primary,
            pos,
            modifiers,
        } => Some(Click {
            pos: *pos,
            shift: modifiers.shift,
            double: false,
        }),
        _ => None,
    }
}

fn is_edit(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Copy
            | Event::Ime(egui::ImeEvent::Commit(_))
            | Event::Key { pressed: true, .. }
    )
}

struct Segment {
    events: std::ops::Range<usize>,
    click: Option<Click>,
    focus_frame: bool,
    leave: Option<Departure>,
}

#[derive(Clone, Copy)]
struct Editor {
    id: egui::Id,
    rect: egui::Rect,
    frame: egui::Rect,
    max_click_dist: f32,
}

// Split at every focus change. A field may be both entered and left
// before egui takes its pointer snapshot (e.g. click, paste, Save).
fn segments(
    input: &egui::InputState,
    editor: Editor,
    mut focused: bool,
    tab_target: bool,
    tabs: FieldEvents<'_>,
) -> Vec<Segment> {
    let Editor {
        id,
        rect,
        frame,
        max_click_dist,
    } = editor;
    let events = &input.events;
    let mut presses = input.raw.events.iter().filter_map(press);
    let multiple_presses = presses.clone().nth(1).is_some();
    let mut start = tabs.start.min(events.len());
    let mut tabs = tabs
        .steps
        .iter()
        .skip_while(|tab| tab.index < tabs.start)
        .peekable();
    let mut edits = Vec::new();
    let mut click: Option<Click> = None;
    let mut editing = false;
    let mut pending = start > 0;
    let mut focus_frame = false;

    for (index, event) in events.iter().enumerate().skip(start) {
        let (leave, hit) = match event {
            Event::PointerButton { .. } => {
                let Some(mut next) = press(event) else {
                    continue;
                };
                // Match this press to its raw copy. Guarded forms omit
                // clicks on other fields, which break a double click.
                let adjacent = presses.position(|raw| raw.pos == next.pos) == Some(0);
                next.double = adjacent
                    && !editing
                    && !next.shift
                    && click.is_some_and(|previous| {
                        !previous.shift && next.pos.distance(previous.pos) <= max_click_dist
                    });
                (Departure::Restore, rect.contains(next.pos).then_some(next))
            }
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
                focus_frame,
                leave: Some(if resolved.is_some() {
                    Departure::Restore
                } else {
                    leave
                }),
            });
        }
        pending |= editing || preserve_click || resolved.is_some();
        start = index;
        focus_frame = hit.is_none() && press(event).is_some_and(|click| frame.contains(click.pos));
        focused = resolved.map_or(
            focus_frame || hit.is_some() || (matches!(leave, Departure::Tab) && tab_target),
            |tab| tab.target == Some(id),
        );
        click = hit;
        editing = false;
    }
    // egui counts all releases in the pass. A distant click or a
    // return from another editor must still place a single caret.
    let position = click.filter(|click| {
        !input.pointer.primary_pressed() || !edits.is_empty() || (multiple_presses && !click.double)
    });
    if (pending && (edits.is_empty() || focused)) || position.is_some() || focus_frame {
        edits.push(Segment {
            events: start..events.len(),
            click: position,
            focus_frame,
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
            frame,
            FieldEvents {
                steps: tabs,
                start: 0,
            },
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
    let mut edit = |ui: &mut Ui| {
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
    };
    // A commit without a marked range can follow a focus change.
    // egui otherwise drops it if the caret moved during the Tab.
    let direct = ui.input(|i| {
        i.events
            .iter()
            .any(|e| matches!(e, Event::Ime(egui::ImeEvent::Commit(_))))
            && !i
                .events
                .iter()
                .any(|e| matches!(e, Event::Ime(egui::ImeEvent::Preedit(_))))
    });
    if direct {
        super::with_ime_commits(ui, edit)
    } else {
        edit(ui)
    }
}

fn ordered_editor(
    ui: &mut Ui,
    id: egui::Id,
    frame: egui::Rect,
    tabs: FieldEvents<'_>,
    mut draw: impl FnMut(&mut Ui, Option<Click>) -> egui::Response,
) -> egui::Response {
    if !ui.is_enabled() {
        return draw(ui, None);
    }
    let (outgoing, focus) = ui.memory(|m| {
        (
            tabs.start == 0
                && (m.had_focus_last_frame(id) || (tabs.steps.is_empty() && m.has_focus(id))),
            m.focused(),
        )
    });
    // Even reading a previous response can surrender focus on a later
    // click. Let egui resolve the preceding Tab first on both fields.
    let tab_target = tabs.steps.is_empty()
        && ui.input(|i| i.key_pressed(Key::Tab) && i.pointer.primary_pressed())
        && ui.memory_mut(|m| {
            m.interested_in_focus(id, ui.layer_id());
            m.has_focus(id)
        });
    let rect = ui
        .ctx()
        .read_response(id)
        .map_or(egui::Rect::NOTHING, |r| r.interact_rect);
    let editor = Editor {
        id,
        rect,
        frame,
        max_click_dist: ui.ctx().options(|o| o.input_options.max_click_dist),
    };
    let edits = ui.input(|i| segments(i, editor, outgoing, tab_target, tabs));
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
            (edit.leave.is_some() || edit.click.is_some() || edit.focus_frame)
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
