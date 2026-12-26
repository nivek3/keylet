use super::{IMPORT_ID, Stage, WalletApp};
use crate::ui::wallets::{SEARCH_BACKGROUND, SEARCH_ID};
use eframe::egui::{self, Event, Id, ImeEvent, Key, TextBuffer, Ui};

struct Edit {
    index: usize,
    owner: Id,
    click: Option<egui::Vec2>,
}

#[derive(Default)]
enum Composition {
    #[default]
    Idle,
    Editing(Id),
    Discarded,
}

impl Composition {
    fn recipient(
        &mut self,
        ime: &ImeEvent,
        target: Option<Id>,
        next: Option<&Event>,
    ) -> Option<Id> {
        match ime {
            ImeEvent::Enabled => *self = Self::Idle,
            ImeEvent::Preedit(_) => {
                if let Self::Idle = self
                    && let Some(id) = target
                {
                    *self = Self::Editing(id);
                }
            }
            ImeEvent::Disabled => {
                // macOS can clear marked text immediately before Commit.
                if !matches!(next, Some(Event::Ime(ImeEvent::Commit(_)))) {
                    *self = Self::Idle;
                }
            }
            ImeEvent::Commit(_) => {
                return match std::mem::take(self) {
                    Self::Editing(id) => Some(id),
                    Self::Idle => target,
                    Self::Discarded => None,
                };
            }
        }
        None
    }
}

#[derive(Default)]
pub(super) struct SignerEdits {
    pub(super) name: Option<Id>,
    composing: Composition,
    search_candidate: bool,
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
        let key = Id::new(IMPORT_ID);
        if matches!(self.composing, Composition::Editing(id) if id == key) {
            self.composing = Composition::Discarded;
        }
        self.edits.retain(|edit| edit.owner != key);
        if self.tab == Some(key) {
            self.tab = None;
        }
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
        let mut click = None;
        ctx.input(|input| {
            for (index, event) in input.raw.events.iter().enumerate() {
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
                    Event::Ime(ime) => {
                        self.route = true;
                        self.composing
                            .recipient(ime, target, input.raw.events.get(index + 1))
                    }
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
    // A cancelled preedit and the Escape that dismissed it can be delivered
    // separately. Remember that search was composing until the user edits
    // again or leaves search, without keeping the provisional text.
    pub(in crate::ui) fn search_had_candidate(&mut self, search: &egui::Response) -> bool {
        let edits = &mut self.signer_view.edits;
        let previous = edits.search_candidate;
        edits.search_candidate = search.has_focus()
            && !search.changed()
            && (previous || matches!(edits.composing, Composition::Editing(id) if id == search.id));
        previous
    }

    pub(in crate::ui) fn end_search_composition(&mut self) -> bool {
        let edits = &mut self.signer_view.edits;
        edits.search_candidate = false;
        if matches!(edits.composing, Composition::Editing(id) if id == Id::new(SEARCH_ID)) {
            edits.composing = Composition::Idle;
            return true;
        }
        false
    }

    // Even after leaving Import Key, a commit from its old IME session
    // must not reach the new page. A new session belongs to that page.
    pub(in crate::ui) fn discard_stale_signer_ime(&mut self, raw: &mut egui::RawInput) {
        let composing = &mut self.signer_view.edits.composing;
        if self.stage != Stage::NewSigner && matches!(composing, Composition::Editing(_)) {
            *composing = Composition::Idle;
        }
        let mut events = raw.events.iter_mut().peekable();
        while matches!(composing, Composition::Discarded) {
            let Some(event) = events.next() else { break };
            if let Event::Ime(ime) = event {
                composing.recipient(ime, None, events.peek().map(|next| &**next));
                if !matches!(ime, ImeEvent::Enabled) {
                    *event = Event::Text(String::new());
                }
            }
        }
    }

    // egui's pointer snapshot only describes the last click. For a field
    // entered and left in this pass, use TextEdit's single-line layout to
    // recover the earlier cursor. Only masked glyphs go into the font cache.
    fn position_intermediate_click(&mut self, ui: &Ui, id: Id, offset: egui::Vec2) {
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
        if self.signer_view.edits.name == Some(id) {
            self.signer_view.name.set_cursor(cursor);
        } else {
            crate::ui::phrase::set_cursor(ui.ctx(), id, cursor.index);
        }
    }

    pub(in crate::ui) fn signer_editor<T>(
        &mut self,
        ui: &mut Ui,
        id: Option<Id>,
        draw: impl FnOnce(&mut Self, &mut Ui) -> T,
    ) -> T {
        let ctx = ui.ctx().clone();
        let edits = &self.signer_view.edits;
        // A public composition may outlive the selected signer source.
        // Finish it once, even if the first editor consumed its commit.
        if self.stage != Stage::NewSigner
            || (!self.importing_signer()
                && !matches!(edits.composing, Composition::Editing(_))
                && edits.pass != Some(ctx.cumulative_pass_nr()))
        {
            return draw(self, ui);
        }
        let edits = &mut self.signer_view.edits;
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
