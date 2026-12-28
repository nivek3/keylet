//! Keyboard traversal and activation for single editors and public forms.
//! Only widget identities, hit geometry and focus survive a pass.
use super::{FieldEvents, PublicInput, Tab, TabField, is_edit};
use crate::editor_events::{Composition, key_press, primary_press};
use crate::theme;
use eframe::egui::{self, Event, FocusDirection, Key, PointerButton, Ui};
use std::{cell::Cell, ops::ControlFlow};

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
        let mut order = TabOrder::default();
        let current = initial_position(ui, &stops, &mut self.neighbor);
        if ui.is_enabled() && ui.input(|i| i.key_pressed(Key::Tab)) {
            ui.input(|i| order.walk(&stops, current, &i.events, |_| None));
        }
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
    if let Some((pos, _)) = primary_press(event) {
        return Some(FocusChange::Press(pos));
    }
    let (key, modifiers) = key_press(event)?;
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
    held: Option<HeldButton>,
}

struct HeldButton {
    id: egui::Id,
    origin: egui::Pos2,
    expires: f64,
}

pub(crate) struct TabControls<'a> {
    stops: &'a mut Vec<TabStop>,
    fields: FieldEvents<'a>,
    activation: Option<egui::Id>,
}

impl TabControls<'_> {
    pub(crate) fn submit(&mut self, ui: &mut Ui, label: &str) -> bool {
        let clicks = theme::button_bar(ui, None, None, theme::Action::primary(label));
        self.button_clicked(&clicks.default_button)
    }

    pub(crate) fn button_clicked(&mut self, button: &egui::Response) -> bool {
        if !button.enabled() {
            return false;
        }
        self.stops
            .push(TabStop::Button(button.id, button.interact_rect));
        // egui synthesizes a click on the button with final focus and
        // retains only the last pointer click. Neither is a second action.
        let clicked = match self.activation {
            Some(id) => id == button.id,
            None => {
                self.fields.resume.is_none()
                    && self.fields.next.is_none()
                    && self.fields.steps.is_empty()
                    && button.clicked()
                    && !button.clicked_by(PointerButton::Primary)
            }
        };
        if clicked {
            // Intermediate draws hide egui's pointer snapshot. A click
            // must still blur the previous field before replacing it.
            button.ctx.memory_mut(|m| {
                if let Some(focused) = m.focused()
                    && focused != button.id
                {
                    m.surrender_focus(focused);
                }
            });
        }
        clicked
    }

    pub(crate) fn text_field(&mut self, ui: &mut Ui, value: &mut PublicInput, width: f32) {
        self.editor(&theme::field_with_tabs(ui, value, width, self.fields));
    }

    pub(crate) fn public_field(&mut self, ui: &mut Ui, title: &str, value: &mut PublicInput) {
        self.editor(&theme::labeled_field(ui, title, value, self.fields));
    }

    fn editor(&mut self, response: &egui::Response) {
        if response.enabled() {
            self.stops
                .push(TabStop::Editor(response.id, response.interact_rect));
        }
    }
}

impl TabGroup {
    fn click(
        &self,
        ui: &Ui,
        clicks: &mut theme::PrimaryClicks<egui::Id>,
        event: &Event,
    ) -> Option<egui::Id> {
        let (id, origin, pos) = clicks.release(event, |pos| {
            // Respect the native hit target in egui's interaction margin.
            // Earlier clicks only have the painted hit rectangles.
            self.stops.iter().find_map(|stop| {
                let TabStop::Button(id, rect) = *stop else {
                    return None;
                };
                let nearby = || {
                    rect.distance_to_pos(pos) <= ui.style().interaction.interact_radius
                        && ui.ctx().interaction_snapshot(|i| i.hovered.contains(&id))
                };
                (rect.contains(pos) || nearby()).then_some(id)
            })
        })?;
        theme::on_layer(ui, origin, pos).then_some(id)
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        mut draw: impl FnMut(&mut Ui, &mut TabControls<'_>) -> ControlFlow<()>,
    ) {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.pass.replace(pass).is_none_or(|prev| prev + 1 != pass) {
            self.stops.clear();
            self.neighbor = None;
            self.held = None;
        }
        let builder = egui::UiBuilder::new().id(ui.next_auto_id());
        let mut current = initial_position(ui, &self.stops, &mut self.neighbor);
        let held = self
            .held
            .take()
            .filter(|press| ui.input(|i| i.focused && i.time <= press.expires))
            .map(|press| (press.id, press.origin));
        let mut clicks = theme::PrimaryClicks::new(ui, held);
        let mut remaining = ui.input_mut(|i| std::mem::take(&mut i.events)).into_iter();
        let mut restored = Vec::new();
        let mut fields = FieldEvents {
            grouped: true,
            ..FieldEvents::default()
        };
        let mut pending = None;

        // An action can hide a field or replace its draft. Apply pending
        // edits to the old layout first. Only the activating event remains
        // for the button, and later input sees the new order of controls.
        loop {
            let mut order = TabOrder::default();
            let end = if let Some(id) = pending.take() {
                order.activation = Some(id);
                1
            } else if self.stops.is_empty() || !ui.is_enabled() {
                remaining.len()
            } else {
                let (end, next) = order.walk(&self.stops, current, remaining.as_slice(), |event| {
                    self.click(ui, &mut clicks, event)
                });
                pending = next;
                end
            };
            if end == remaining.len() {
                // No split on ordinary input. Return the original vector to egui.
                ui.input_mut(|i| i.events = remaining.collect());
                let _ = ui.scope_builder(builder, |ui| self.render(ui, &order, fields, draw));
                break;
            }

            // Only the final draw paints and advances the parent. The
            // pointer snapshot belongs to the last click in the batch.
            let pointer = ui.input_mut(|i| {
                i.events.extend(remaining.by_ref().take(end));
                std::mem::take(&mut i.pointer)
            });
            ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            let mut hidden = ui.new_child(builder.clone());
            hidden.set_opacity(0.);
            let next = Cell::new(Composition::Discarded);
            let flow = self.render(
                &mut hidden,
                &order,
                FieldEvents {
                    following: remaining.as_slice(),
                    next: Some(&next),
                    ..fields
                },
                &mut draw,
            );
            ui.input_mut(|i| {
                i.pointer = pointer;
                restored.append(&mut i.events);
            });
            if flow.is_break() {
                restored.extend(remaining);
                break;
            }
            fields.resume = Some(next.get());
            current = initial_position(ui, &self.stops, &mut self.neighbor);
        }
        if let Some((id, origin)) = clicks.down
            && theme::on_layer(ui, origin, origin)
            && let Some(start) = ui.input(|i| {
                let pointer = &i.pointer;
                (i.focused && pointer.primary_down() && pointer.could_any_button_be_click())
                    .then(|| pointer.press_start_time())
                    .flatten()
            })
        {
            self.held = Some(HeldButton {
                id,
                origin,
                expires: start + ui.ctx().options(|o| o.input_options.max_click_duration),
            });
        }
        if !restored.is_empty() {
            ui.input_mut(|i| {
                restored.append(&mut i.events);
                i.events = restored;
            });
        }
    }

    fn render(
        &mut self,
        ui: &mut Ui,
        order: &TabOrder,
        fields: FieldEvents<'_>,
        draw: impl FnOnce(&mut Ui, &mut TabControls<'_>) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        self.stops.clear();
        order.draw(ui, &mut self.neighbor, |ui, steps| {
            draw(
                ui,
                &mut TabControls {
                    stops: &mut self.stops,
                    fields: FieldEvents { steps, ..fields },
                    activation: order.activation,
                },
            )
        })
    }
}

#[derive(Clone, Copy)]
struct Destination {
    id: egui::Id,
    // Zero on a known control, otherwise the signed distance from the edge.
    offset: isize,
}

#[derive(Default)]
struct TabOrder {
    steps: Vec<Tab>,
    destination: Option<Destination>,
    activation: Option<egui::Id>,
}

fn initial_position(ui: &Ui, stops: &[TabStop], neighbor: &mut Option<Neighbor>) -> Option<isize> {
    let last = stops.len().checked_sub(1)?;
    *neighbor =
        neighbor.and_then(|n| n.focused(ui.ctx(), stops[if n.offset < 0 { 0 } else { last }].id()));
    neighbor
        .map(|n| {
            if n.offset < 0 {
                n.offset
            } else {
                isize::try_from(last).expect("a slice fits in isize") + n.offset
            }
        })
        .or_else(|| {
            ui.memory(|m| stops.iter().position(|s| m.has_focus(s.id())))
                .and_then(|i| isize::try_from(i).ok())
        })
}

impl TabOrder {
    // egui normally resolves only one move per pass. Walk the events
    // without clamping to the group: outside controls never get edits
    // here, but reversing the same number of steps returns to the edge.
    fn walk(
        &mut self,
        stops: &[TabStop],
        mut current: Option<isize>,
        events: &[Event],
        mut click: impl FnMut(&Event) -> Option<egui::Id>,
    ) -> (usize, Option<egui::Id>) {
        let mut editing = false;
        let end = isize::try_from(stops.len() - 1).expect("a slice fits in isize");
        for (index, event) in events.iter().enumerate() {
            let button = if matches!(key_press(event), Some((Key::Space | Key::Enter, _))) {
                match current.and_then(|i| stops.get(usize::try_from(i).ok()?)) {
                    Some(TabStop::Button(id, _)) => Some(*id),
                    _ => None,
                }
            } else {
                click(event)
            };
            if let Some(id) = button {
                if editing {
                    return (index, Some(id));
                }
                self.activation = Some(id);
                return (index + 1, None);
            }
            match focus_change(event) {
                Some(FocusChange::Press(pos)) => {
                    current = stops
                        .iter()
                        .position(|s| matches!(s, TabStop::Editor(_,rect) if rect.contains(pos)))
                        .and_then(|i| isize::try_from(i).ok());
                    editing |= current.is_some();
                    // Clicking the button that Tab just focused keeps its focus.
                    self.destination = self.destination.filter(|d| {
                        stops.iter().any(|stop| match *stop {
                            TabStop::Button(id, rect) => id == d.id && rect.contains(pos),
                            TabStop::Editor(..) => false,
                        })
                    });
                }
                Some(FocusChange::Leave) => {
                    current = None;
                    self.destination = None;
                }
                Some(FocusChange::Tab { shift }) => {
                    let Some(position) = current.as_mut() else {
                        // With no known target, Tab belongs to the window.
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
                    self.steps.push(Tab { index, target });
                    self.destination = Some(Destination {
                        id: stops[slot].id(),
                        offset,
                    });
                }
                None => editing |= is_edit(event) || matches!(event, Event::Ime(_)),
            }
        }
        (events.len(), None)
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
