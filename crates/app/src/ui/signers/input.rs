use super::{IMPORT_ID, WalletApp};
use crate::ui::wallets::SEARCH_ID;
use eframe::egui::{self, Event, Id, ImeEvent, Key, Ui};

#[derive(Default)]
pub(super) struct SignerEdits {
    pub(super) name: Option<Id>,
    pub(super) composing: Option<Id>,
    pass: Option<u64>,
    edits: Vec<(usize, Id)>,
    target: Option<Id>,
    tab: Option<Id>,
}

impl SignerEdits {
    // egui resolves focus before giving a TextEdit the entire pass. Track the
    // recipient of each edit once, before search or either form field runs.
    fn prepare(&mut self, ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        if self.pass.replace(pass) == Some(pass) {
            return;
        }
        self.edits.clear();
        self.tab = None;
        let fields = [
            Some(Id::new(IMPORT_ID)),
            self.name,
            Some(Id::new(SEARCH_ID)),
        ];
        let mut target = ctx
            .memory(egui::Memory::focused)
            .filter(|id| fields.contains(&Some(*id)));
        let mut rects = Vec::new();
        if ctx.input(|i| i.pointer.primary_pressed()) {
            for id in fields.into_iter().flatten() {
                if let Some(field) = ctx.read_response(id) {
                    rects.push((id, field.interact_rect));
                }
            }
        }
        let mut disabled = None;
        ctx.input(|input| {
            for (index, event) in input.events.iter().enumerate() {
                let prior = disabled.take();
                let owner = match event {
                    Event::PointerButton {
                        pressed: true,
                        button: egui::PointerButton::Primary,
                        pos,
                        ..
                    } => {
                        target = rects
                            .iter()
                            .find(|(_, rect)| rect.contains(*pos))
                            .map(|&(id, _)| id);
                        None
                    }
                    Event::Ime(ImeEvent::Enabled) => {
                        self.composing = None;
                        None
                    }
                    Event::Ime(ImeEvent::Preedit(_)) => {
                        self.composing = self.composing.or(target);
                        None
                    }
                    Event::Ime(ImeEvent::Disabled) => {
                        // On macOS, clearing marked text can immediately precede Commit.
                        disabled = self.composing.take();
                        None
                    }
                    Event::Ime(ImeEvent::Commit(_)) => self.composing.take().or(prior).or(target),
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.shift && !self.edits.is_empty() => {
                        self.tab = target;
                        None
                    }
                    Event::Text(_) | Event::Key { pressed: true, .. } => target,
                    _ => None,
                };
                if let Some(id) = owner {
                    self.edits.push((index, id));
                }
            }
        });
        self.target = target;
    }
}

fn committed_text(event: &mut Event) -> Option<&mut String> {
    match event {
        Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => Some(text),
        _ => None,
    }
}

impl WalletApp {
    pub(in crate::ui) fn signer_editor<T>(
        &mut self,
        ui: &mut Ui,
        id: Option<Id>,
        draw: impl FnOnce(&mut Self, &mut Ui) -> T,
    ) -> T {
        if !self.importing_signer() {
            return draw(self, ui);
        }
        let edits = &mut self.signer_view.edits;
        let ctx = ui.ctx().clone();
        edits.prepare(&ctx);
        let Some(id) = id else { return draw(self, ui) };
        let focused = ctx.memory(egui::Memory::focused);
        if edits.tab.is_none()
            && focused == edits.target
            && !ctx.input(|i| {
                i.pointer.primary_pressed() || i.events.iter().any(|e| matches!(e, Event::Ime(_)))
            })
        {
            return draw(self, ui);
        }
        // A shortcut (e.g. Cmd+F) may already have moved focus during this pass.
        let moved = edits.target != Some(id)
            || (focused != Some(id) && !ctx.input(|i| i.pointer.primary_pressed()));
        let finish_previous = moved && edits.edits.iter().any(|&(_, owner)| owner == id);
        let tab = edits.tab == Some(id);

        // Move only this editor's commits into its input. Keep the original
        // event list intact even if a widget consumes a key while editing.
        let mut slots = Vec::new();
        let (mut original, pointer) = ctx.input_mut(|input| {
            let mut original = std::mem::take(&mut input.events);
            for &(index, owner) in &edits.edits {
                if owner != id {
                    continue;
                }
                let event = &mut original[index];
                if let Some(text) = committed_text(event) {
                    slots.push(index);
                    input.events.push(Event::Text(std::mem::take(text)));
                } else if matches!(event, Event::Key { .. }) {
                    input.events.push(event.clone());
                }
            }
            (
                original,
                finish_previous.then(|| std::mem::take(&mut input.pointer)),
            )
        });
        // Keep the previous selection while finishing that editor. For a
        // trailing Tab, let egui advance focus only after the edit.
        if finish_previous || tab {
            ctx.memory_mut(|m| {
                if tab {
                    m.move_focus(egui::FocusDirection::None);
                }
                m.request_focus(id);
            });
        }
        let result = draw(self, ui);
        ctx.memory_mut(|m| {
            if finish_previous {
                m.surrender_focus(id);
                if let Some(restore) = focused.filter(|old| *old != id) {
                    m.request_focus(restore);
                }
            }
            if tab {
                m.move_focus(egui::FocusDirection::Next);
                m.interested_in_focus(id, ui.layer_id());
            }
        });
        ctx.input_mut(|input| {
            if let Some(pointer) = pointer {
                input.pointer = pointer;
            }
            for (slot, text) in slots
                .into_iter()
                .zip(input.events.iter_mut().filter_map(committed_text))
            {
                if let Some(original) = committed_text(&mut original[slot]) {
                    *original = std::mem::take(text);
                }
            }
            input.events = original;
        });
        result
    }
}
