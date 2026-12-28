//! Keyboard traversal and activation for single editors and public forms.
//! Only widget identities, hit rectangles and focus position survive a pass.
use super::{FieldEvents, PublicInput, Tab, TabField, press};
use crate::theme;
use eframe::egui::{self, Event, FocusDirection, Key, PointerButton, Ui};

// Keep the distance from the edge while Tab is outside this group.
// Only trust it while the actual recipient still holds focus.
#[derive(Clone, Copy)]
pub(super) struct Neighbor {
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

impl TabField {
    pub(super) fn draw(
        mut self,
        ui: &mut Ui,
        draw: impl FnOnce(&mut Ui, &[Tab]) -> egui::Response,
    ) -> (egui::Response, Option<Neighbor>) {
        let stops = [TabStop::Editor(self.id, self.rect)];
        let order = TabOrder::resolve(ui, &stops, &mut self.neighbor, 0);
        let response = order.draw(ui, &mut self.neighbor, draw);
        (response, self.neighbor)
    }

    // A guarded form must identify an incoming Tab before routing IME
    // commits. The previous control may have already forwarded focus.
    pub(super) fn returning_tab(self, ctx: &egui::Context, id: egui::Id) -> Option<usize> {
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

#[derive(Clone, Copy)]
enum TabStop {
    Editor(egui::Id, egui::Rect),
    Button(egui::Id, egui::Rect),
}

impl TabStop {
    fn id(self) -> egui::Id {
        match self {
            Self::Editor(id, _) | Self::Button(id, _) => id,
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
    fields: FieldEvents<'a>,
    presses: Option<&'a [Activation]>,
    choice: Option<usize>,
    early_submit: Option<egui::Id>,
}

impl<'a> TabControls<'a> {
    pub(crate) fn submit(&mut self, ui: &mut Ui, label: &str) -> bool {
        let clicks = theme::button_bar(ui, None, None, theme::Action::primary(label));
        let button = &clicks.default_button;
        self.button_clicked(button) || (button.enabled() && self.early_submit == Some(button.id))
    }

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
        self.stops
            .push(TabStop::Button(button.id, button.interact_rect));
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
            start: start.max(self.fields.start),
            ..self.fields
        }
    }

    pub(crate) fn text_field(&mut self, ui: &mut Ui, value: &mut PublicInput, width: f32) {
        self.editor(&theme::field_with_tabs(
            ui,
            value,
            width,
            self.events(value),
        ));
    }

    pub(crate) fn public_field(&mut self, ui: &mut Ui, title: &str, value: &mut PublicInput) {
        self.editor(&theme::labeled_field(ui, title, value, self.events(value)));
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
        mut draw: impl FnMut(&mut Ui, &mut TabControls<'_>),
    ) {
        let pass = ui.ctx().cumulative_pass_nr();
        let mut order = if self.pass.replace(pass).is_some_and(|prev| prev + 1 == pass) {
            TabOrder::resolve(ui, &self.stops, &mut self.neighbor, 0)
        } else {
            self.neighbor = None;
            TabOrder::default()
        };
        let builder = egui::UiBuilder::new().id(ui.next_auto_id());
        let mut start = 0;
        // Only split when the user leaves the submit button again. Run
        // the action once on the earlier state, then paint the correction
        // at the same widget ids. Never queue a redraw or retain input.
        if let Some(end) = order.submit_before_return {
            let (mut tail, pointer) =
                ui.input_mut(|i| (i.events.split_off(end), std::mem::take(&mut i.pointer)));
            ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            let mut hidden = ui.new_child(builder.clone());
            hidden.set_opacity(0.);
            self.render(&mut hidden, &order, 0, Some(&tail), &mut draw);
            start = ui.input_mut(|i| {
                i.pointer = pointer;
                let start = i.events.len();
                i.events.append(&mut tail);
                start
            });
            order = TabOrder::resolve(ui, &self.stops, &mut self.neighbor, start);
        }
        ui.scope_builder(builder, |ui| self.render(ui, &order, start, None, draw));
    }

    fn render(
        &mut self,
        ui: &mut Ui,
        order: &TabOrder,
        start: usize,
        after_submit: Option<&[Event]>,
        draw: impl FnOnce(&mut Ui, &mut TabControls<'_>),
    ) {
        let early_submit = order
            .submit_before_return
            .and_then(|_| self.stops.last().map(|s| s.id()));
        self.stops.clear();
        order.draw(ui, &mut self.neighbor, |ui, steps| {
            let mut controls = TabControls {
                stops: &mut self.stops,
                fields: FieldEvents {
                    steps,
                    start,
                    after_submit,
                },
                presses: order
                    .presses
                    .as_deref()
                    .filter(|_| !steps.is_empty() || start > 0),
                early_submit,
                choice: None,
            };
            draw(ui, &mut controls);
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

// Only the last click survives in egui's pointer snapshot. For an
// earlier Submit press, require a matching release on the same layer
// and reject drags even if they end back inside the button.
fn submit_click(ui: &Ui, rect: egui::Rect) -> Option<usize> {
    if !ui.input(|i| i.pointer.primary_pressed())
        || !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
    {
        return None;
    }
    let max_dist = ui.ctx().options(|o| o.input_options.max_click_dist);
    let (index, origin, pos) = ui.input(|input| {
        let mut down = None;
        for (index, event) in input.events.iter().enumerate() {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pos,
                    pressed,
                    ..
                } => {
                    if *pressed {
                        down = rect.contains(*pos).then_some(*pos);
                    } else if let Some(origin) = down.take()
                        && rect.contains(*pos)
                        && pos.distance(origin) <= max_dist
                    {
                        return Some((index, origin, *pos));
                    }
                }
                Event::PointerMoved(pos) if down.is_some_and(|p| pos.distance(p) > max_dist) => {
                    down = None;
                }
                Event::PointerGone => down = None,
                _ => {}
            }
        }
        None
    })?;
    [origin, pos]
        .iter()
        .all(|&p| ui.ctx().layer_id_at(p) == Some(ui.layer_id()))
        .then_some(index)
}

#[derive(Default)]
struct TabOrder {
    steps: Vec<Tab>,
    destination: Option<Destination>,
    presses: Option<Vec<Activation>>,
    submit_before_return: Option<usize>,
}

impl TabOrder {
    // egui normally resolves only one move per pass. Walk the events
    // without clamping to the group: outside controls never get edits
    // here, but reversing the same number of steps returns to the edge.
    fn resolve(ui: &Ui, stops: &[TabStop], neighbor: &mut Option<Neighbor>, start: usize) -> Self {
        let mut order = Self::default();
        let Some(last) = stops.len().checked_sub(1) else {
            return order;
        };
        let end = isize::try_from(last).expect("a slice fits in isize");
        *neighbor = neighbor
            .and_then(|n| n.focused(ui.ctx(), stops[if n.offset < 0 { 0 } else { last }].id()));
        let submit = match stops[last] {
            TabStop::Button(_, rect) => Some(rect),
            TabStop::Editor(..) => None,
        };
        if !ui.is_enabled()
            || !ui.input(|i| {
                i.key_pressed(Key::Tab) || (submit.is_some() && i.pointer.primary_pressed())
            })
        {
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
        let click = submit.and_then(|rect| submit_click(ui, rect));
        let mut submitted = None;
        if start > 0 {
            current = Some(end);
            order.presses = Some(vec![]);
        }
        ui.input(|input| {
            for (index, event) in input.events.iter().enumerate().skip(start) {
                let change = focus_change(event);
                if start == 0
                    && submitted.is_some()
                    && matches!(
                        change,
                        Some(FocusChange::Press(_) | FocusChange::Tab { .. })
                    )
                {
                    order.submit_before_return = submitted;
                    break;
                }
                if click == Some(index) {
                    submitted = Some(index + 1);
                }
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
                        && matches!(stops.get(slot), Some(TabStop::Button(..)))
                    {
                        presses.push(Activation { slot, index });
                        if slot == last {
                            submitted = Some(index + 1);
                        }
                    }
                }
                match change {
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
