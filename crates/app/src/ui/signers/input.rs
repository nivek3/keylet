use super::{IMPORT_ID, WalletApp};
use crate::ui::wallets::{SEARCH_BACKGROUND, SEARCH_ID};
use eframe::egui::{self, Event, Id, ImeEvent, Key, TextBuffer, Ui};

struct Edit {
    index: usize,
    owner: Id,
    click: Option<egui::Vec2>,
}

#[derive(Default)]
pub(super) struct SignerEdits {
    pub(super) name: Option<Id>,
    composing: Option<Id>,
    pass: Option<u64>,
    edits: Vec<Edit>,
    target: Option<Id>,
    route: bool,
    tab: Option<Id>,
}

impl SignerEdits {
    pub(super) fn clear_import(&mut self) {
        // A late commit still belongs to the discarded draft, never to
        // whichever public editor takes focus after the window returns.
        self.composing = self.composing.map(|_| Id::NULL);
        self.edits.clear();
        self.tab = None;
    }

    // egui resolves focus before giving a TextEdit the entire pass. Track the
    // recipient of each edit once, before search or either form field runs.
    fn prepare(&mut self, ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        if self.pass.replace(pass) == Some(pass) {
            return;
        }
        self.edits.clear();
        self.tab = None;
        let search = Id::new(SEARCH_ID);
        let fields = [Some(Id::new(IMPORT_ID)), self.name, Some(search)];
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
            if let Some(background) = ctx.read_response(Id::new(SEARCH_BACKGROUND)) {
                rects.push((search, background.interact_rect));
            }
        }
        self.route = false;
        let mut disabled = None;
        let mut click = None;
        ctx.input(|input| {
            for (index, event) in input.raw.events.iter().enumerate() {
                self.route |= matches!(event, Event::Ime(_));
                let prior = disabled.take();
                let owner = match event {
                    Event::PointerButton {
                        pressed: true,
                        button: egui::PointerButton::Primary,
                        pos,
                        ..
                    } => {
                        self.route = true;
                        let hit = rects.iter().find(|(_, rect)| rect.contains(*pos));
                        target = hit.map(|&(id, _)| id);
                        click = hit.map(|&(_, rect)| *pos - rect.min);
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
                        key: Key::F,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.matches_logically(egui::Modifiers::COMMAND) => {
                        self.route = true;
                        target = Some(search);
                        click = None;
                        None
                    }
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.shift && !self.edits.is_empty() => {
                        self.route = true;
                        self.tab = target;
                        None
                    }
                    Event::Text(_) | Event::Key { pressed: true, .. } => target,
                    _ => None,
                };
                if let Some(owner) = owner {
                    self.edits.push(Edit {
                        index,
                        owner,
                        click: click.filter(|_| target == Some(owner)),
                    });
                }
            }
        });
        // Escape surrenders focus before widgets run. Let search consume
        // it even if IME cancellation occurred in the same pass.
        if target.is_none() && self.edits.is_empty() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.route = false;
        }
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
    // egui's pointer snapshot only describes the last click. For a field
    // entered and left in this pass, use TextEdit's single-line layout to
    // recover the earlier cursor. Only masked glyphs go into the font cache.
    fn position_intermediate_click(&self, ui: &Ui, id: Id, offset: egui::Vec2) {
        let text = if id == Id::new(IMPORT_ID) {
            std::iter::repeat_n(
                egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,
                self.signer_view.private_key.as_str().chars().count(),
            )
            .collect()
        } else if id == Id::new(SEARCH_ID) {
            self.search.clone()
        } else {
            self.signer_view.name.as_str().to_owned()
        };
        let font = egui::FontSelection::Default.resolve(ui.style());
        let job = egui::text::LayoutJob::simple_singleline(
            text,
            font,
            ui.visuals().widgets.inactive.text_color(),
        );
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let cursor = galley.cursor_from_pos(offset);
        crate::ui::phrase::set_cursor(ui.ctx(), id, cursor.index);
    }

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
        if !edits.route {
            return draw(self, ui);
        }
        let focused = ctx.memory(egui::Memory::focused);
        let first = edits.edits.iter().find(|edit| edit.owner == id);
        let finish_previous = edits.target != Some(id) && first.is_some();
        let click = first.and_then(|edit| edit.click);
        let tab = edits.tab == Some(id);
        let focus_search = id == Id::new(SEARCH_ID)
            && edits.target == Some(id)
            && (!ctx.input(|i| i.pointer.primary_pressed())
                || ctx
                    .read_response(Id::new(SEARCH_BACKGROUND))
                    .is_some_and(|bg| bg.clicked()));

        // Move only this editor's commits into its input. Keep the original
        // event list intact even if a widget consumes a key while editing.
        let mut slots = Vec::new();
        let (original, pointer) = ctx.input_mut(|input| {
            let original = std::mem::take(&mut input.events);
            for edit in edits.edits.iter().filter(|edit| edit.owner == id) {
                let event = &mut input.raw.events[edit.index];
                if let Some(text) = committed_text(event) {
                    slots.push(edit.index);
                    input.events.push(Event::Text(std::mem::take(text)));
                } else if matches!(event, Event::Key { .. }) {
                    input.events.push(event.clone());
                }
            }
            (
                original,
                (finish_previous || focus_search).then(|| std::mem::take(&mut input.pointer)),
            )
        });
        if finish_previous && let Some(offset) = click {
            self.position_intermediate_click(ui, id, offset);
        }
        // Keep the previous selection while finishing that editor. For a
        // trailing Tab, let egui advance focus only after the edit.
        if finish_previous || focus_search || tab {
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
                if let Some(original) = committed_text(&mut input.raw.events[slot]) {
                    *original = std::mem::take(text);
                }
            }
            input.events = original;
        });
        result
    }
}
