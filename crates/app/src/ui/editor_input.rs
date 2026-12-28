use super::wallets::{FOCUS_SEARCH, SEARCH_BACKGROUND, SEARCH_ID};
use eframe::egui::{self, Event, Id, ImeEvent, Key, Ui};

pub(super) fn find_shortcut(event: &Event) -> bool {
    matches!(event, Event::Key { key: Key::F, pressed: true, modifiers, .. }
        if modifiers.matches_logically(egui::Modifiers::COMMAND))
}

struct Edit {
    index: usize,
    owner: Id,
    click: Option<egui::Vec2>,
    returning_tab: bool,
}

#[derive(Default)]
enum Composition {
    #[default]
    Idle,
    Editing(Id),
    Discarded,
}

impl Composition {
    fn recipient(&mut self, ime: &ImeEvent, target: Option<Id>, following: &[Event]) -> Option<Id> {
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
                // macOS can clear marked text before Commit. Shortcuts or
                // pointer events in between don't start a new text edit.
                let next = following.iter().find(|event| {
                    matches!(event, Event::Ime(_) | Event::Text(_) | Event::Paste(_))
                });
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

/// The current pass records indices into egui's raw events, never field
/// contents. Only the editor owning a composition can receive its commit.
#[derive(Default)]
pub(super) struct EditorInput {
    composing: Composition,
    search_candidate: bool,
    search_escape: bool,
    pass: Option<u64>,
    edits: Vec<Edit>,
    target: Option<Id>,
    route: bool,
    tab: Option<Id>,
}

impl EditorInput {
    pub(super) fn discard(&mut self, key: Id) {
        // A late commit still belongs to the discarded draft, never to
        // whichever public editor takes focus after the window returns.
        if matches!(self.composing, Composition::Editing(id) if id == key) {
            self.composing = Composition::Discarded;
        }
        self.edits.retain(|edit| edit.owner != key);
        if self.tab == Some(key) {
            self.tab = None;
        }
    }

    // egui resolves focus before giving a TextEdit the entire pass. Track the
    // recipient of each edit once, before search or any form field runs.
    pub(super) fn prepare(
        &mut self,
        ctx: &egui::Context,
        private: impl Iterator<Item = Id> + Clone,
        public: Option<(Id, &crate::theme::PublicInput)>,
    ) {
        let pass = ctx.cumulative_pass_nr();
        if self.pass.replace(pass) == Some(pass) {
            return;
        }
        self.edits.clear();
        self.tab = None;
        let search = Id::new(SEARCH_ID);
        let incoming = public
            .and_then(|(id, field)| field.returning_tab(ctx, id).map(|index| (index, id)))
            .or_else(|| {
                crate::theme::search_returning_tab(ctx, search).map(|index| (index, search))
            });
        let public = public.map(|(id, _)| id);
        let fields = private.chain(public).chain([search]);
        let mut target = ctx
            .memory(egui::Memory::focused)
            .filter(|id| fields.clone().any(|field| field == *id));
        // Escape can surrender focus at begin_pass. Edits delivered before
        // that key still belong to the editor focused on the previous pass.
        let escaped = target.is_none() && ctx.input(|i| i.key_pressed(Key::Escape));
        if escaped {
            target = ctx.memory(|m| fields.clone().find(|id| m.had_focus_last_frame(*id)));
        }
        let background = ctx.read_response(Id::new(SEARCH_BACKGROUND));
        let mut rects = Vec::new();
        if ctx.input(|i| i.pointer.primary_pressed()) {
            for id in fields {
                if let Some(field) = ctx.read_response(id) {
                    rects.push((id, field.interact_rect));
                }
            }
        }
        // A click response describes the whole pass. Match the release
        // over the search frame, never an earlier release in a private field.
        let search_frame = background.as_ref().map(|bg| bg.interact_rect);
        let search_release = background.filter(egui::Response::clicked).and_then(|bg| {
            ctx.input(|input| {
                input.raw.events.iter().rposition(|event| match event {
                    Event::PointerButton {
                        pressed: false,
                        button: egui::PointerButton::Primary,
                        pos,
                        ..
                    } => bg.interact_rect.contains(*pos),
                    _ => false,
                })
            })
        });
        // Only the browser consumes Cmd+F. Standalone import has no sidebar.
        let find = ctx
            .data(|data| data.get_temp::<bool>(Id::new(FOCUS_SEARCH)))
            .unwrap_or(false);
        self.route = false;
        self.search_escape = false;
        ctx.input(|input| {
            let mut public_tab = None;
            for (index, event) in input.raw.events.iter().enumerate() {
                let mut click = None;
                let entry = incoming.filter(|(at, _)| *at == index && target.is_none());
                let returning_tab = entry.is_some();
                if let Some((_, id)) = entry {
                    target = Some(id);
                }
                let owner = match event {
                    Event::PointerButton {
                        pressed: true,
                        button: egui::PointerButton::Primary,
                        pos,
                        ..
                    } => {
                        self.route = true;
                        let hit = rects.iter().find(|(_, rect)| rect.contains(*pos));
                        // The search frame focuses the editor without moving its caret.
                        let field = hit.map(|&(id, _)| id);
                        target = field.or_else(|| {
                            search_frame
                                .filter(|rect| rect.contains(*pos))
                                .map(|_| search)
                        });
                        // The later press cancels a pending focus move. Give
                        // the outgoing editor that boundary, never the new text.
                        if let Some(owner) = public_tab.take().filter(|owner| Some(*owner) != field)
                        {
                            self.edits.push(Edit {
                                index,
                                owner,
                                click: None,
                                returning_tab: false,
                            });
                        }
                        click = hit.map(|&(_, rect)| *pos - rect.min);
                        field
                    }
                    Event::Ime(ime) => {
                        self.route = true;
                        self.composing
                            .recipient(ime, target, &input.raw.events[index + 1..])
                    }
                    event if search_release == Some(index) || (find && find_shortcut(event)) => {
                        self.route = true;
                        target = Some(search);
                        None
                    }
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        ..
                    } => {
                        if target == Some(search) {
                            self.search_escape = true;
                            self.edits.retain(|edit| edit.owner != search);
                            if matches!(self.composing, Composition::Editing(id) if id == search) {
                                self.composing = Composition::Idle;
                                self.search_candidate = true;
                            }
                        }
                        target = None;
                        None
                    }
                    // PublicInput resolves both directions and same-pass
                    // returns. Leave its Tabs in the original event sequence.
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        ..
                    } if target == Some(search) || (target == public && public.is_some()) => {
                        public_tab = target.filter(|_| !returning_tab);
                        target
                    }
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.shift && self.edits.iter().any(|edit| edit.click.is_none()) => {
                        self.route = true;
                        self.tab = target;
                        None
                    }
                    Event::Text(_)
                    | Event::Paste(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::Key { pressed: true, .. } => target,
                    _ => None,
                };
                if let Some(owner) = owner {
                    self.edits.push(Edit {
                        index,
                        owner,
                        click,
                        returning_tab,
                    });
                }
            }
        });
        self.target = target;
    }
}

fn committed_text(event: &mut Event) -> Option<&mut String> {
    match event {
        Event::Text(text) | Event::Paste(text) | Event::Ime(ImeEvent::Commit(text)) => Some(text),
        _ => None,
    }
}

impl EditorInput {
    // A cancelled preedit and the Escape that dismissed it can be delivered
    // separately. Remember that search was composing until the user edits
    // again or leaves search, without keeping the provisional text.
    pub(super) fn search_had_candidate(&mut self, search: &egui::Response) -> bool {
        let previous = self.search_candidate;
        self.search_candidate = search.has_focus()
            && !search.changed()
            && (previous || matches!(self.composing, Composition::Editing(id) if id == search.id));
        previous
    }

    pub(super) fn search_pending(&self) -> bool {
        match self.composing {
            Composition::Editing(id) => id == Id::new(SEARCH_ID),
            Composition::Idle => self.search_candidate,
            Composition::Discarded => false,
        }
    }

    pub(super) fn clear_before_search(&mut self, ctx: &egui::Context, has_query: bool) -> bool {
        if self.prepared(ctx) && self.search_escape {
            return std::mem::take(&mut self.search_candidate) || has_query;
        }
        false
    }

    // Only search survives navigation. Finish its composition from raw events
    // and leave other edits for the new page, even if focus moved passes ago.
    pub(super) fn finish_search(&mut self, ctx: &egui::Context) {
        if self.prepared(ctx) || !self.search_pending() {
            return;
        }
        self.prepare(ctx, std::iter::empty(), None);
        if !self.route {
            return;
        }
        ctx.input_mut(|input| {
            // The browser consumes shortcuts, but IME events stay in order.
            let mut ime = input
                .raw
                .events
                .iter()
                .enumerate()
                .filter(|(_, event)| matches!(event, Event::Ime(_)));
            input.events.retain(|event| {
                !matches!(event, Event::Ime(_))
                    || ime.next().is_none_or(|(index, _)| {
                        self.edits
                            .binary_search_by_key(&index, |edit| edit.index)
                            .is_err()
                    })
            });
        });
    }

    pub(super) fn end_search_composition(&mut self) -> bool {
        self.search_candidate = false;
        if matches!(self.composing, Composition::Editing(id) if id == Id::new(SEARCH_ID)) {
            self.composing = Composition::Idle;
            return true;
        }
        false
    }

    // An undispatched candidate has no editor left to receive its commit.
    // A completed or cancelled composition needs no guard for the next edit.
    pub(super) fn discard_ime(&mut self, last: &ImeEvent) {
        self.composing = if matches!(last, ImeEvent::Preedit(_)) {
            Composition::Discarded
        } else {
            Composition::Idle
        };
    }

    pub(super) fn discard_form(&mut self) {
        self.end_search_composition();
        if let Composition::Editing(id) = self.composing {
            self.discard(id);
        }
    }

    // A late commit from a discarded draft must not reach a public editor.
    // A new IME session belongs to the new page.
    pub(super) fn discard_stale_ime(&mut self, raw: &mut egui::RawInput, active: bool) {
        if !active {
            self.discard_form();
        }
        let composing = &mut self.composing;
        let mut events = raw.events.as_mut_slice();
        while matches!(composing, Composition::Discarded)
            && let Some((event, following)) = events.split_first_mut()
        {
            events = following;
            if let Event::Ime(ime) = event {
                composing.recipient(ime, None, events);
                if !matches!(ime, ImeEvent::Enabled) {
                    *event = Event::Text(String::new());
                }
            }
        }
    }

    pub(super) fn prepared(&self, ctx: &egui::Context) -> bool {
        self.pass == Some(ctx.cumulative_pass_nr())
    }

    pub(super) fn composing(&self) -> bool {
        matches!(self.composing, Composition::Editing(_))
    }

    pub(super) fn intermediate_click(&self, id: Id) -> Option<egui::Vec2> {
        if self.target == Some(id) {
            return None;
        }
        self.edits
            .iter()
            .filter(|edit| edit.owner == id)
            .map_while(|edit| edit.click)
            .last()
    }

    pub(super) fn show<T>(&self, ui: &mut Ui, id: Id, draw: impl FnOnce(&mut Ui) -> T) -> T {
        let ctx = ui.ctx().clone();
        if !self.route || !self.prepared(&ctx) {
            return draw(ui);
        }
        let focused = ctx.memory(egui::Memory::focused);
        let first = self.edits.iter().find(|edit| edit.owner == id);
        let finish_previous = self.target != Some(id) && first.is_some();
        // A shortcut, background click, or delayed commit can assign an
        // edit before the first caret click, even from another editor.
        let starts_with_edit = first.is_some_and(|edit| edit.click.is_none());
        let tab = self.tab == Some(id);
        let focus_search = id == Id::new(SEARCH_ID)
            && self.target == Some(id)
            && (!ctx.input(|i| i.pointer.primary_pressed())
                || ctx
                    .read_response(Id::new(SEARCH_BACKGROUND))
                    .is_some_and(|bg| bg.clicked()));

        // Move only this editor's commits into its input. Keep the original
        // event list intact even if a widget consumes a key while editing.
        let mut slots = Vec::new();
        let (original, pointer) = ctx.input_mut(|input| {
            let original = std::mem::take(&mut input.events);
            for edit in self.edits.iter().filter(|edit| edit.owner == id) {
                let event = &mut input.raw.events[edit.index];
                let paste = matches!(event, Event::Paste(_));
                if let Some(text) = committed_text(event) {
                    slots.push(edit.index);
                    let text = std::mem::take(text);
                    input.events.push(if paste {
                        Event::Paste(text)
                    } else {
                        Event::Text(text)
                    });
                } else if matches!(
                    event,
                    Event::Key { .. } | Event::PointerButton { .. } | Event::Copy | Event::Cut
                ) {
                    input.events.push(event.clone());
                }
            }
            (
                original,
                (finish_previous || focus_search).then(|| std::mem::take(&mut input.pointer)),
            )
        });
        // A returning Tab must still see its source control focused.
        // Other routed edits use the editor's previous selection.
        if !first.is_some_and(|edit| edit.returning_tab)
            && (finish_previous || focus_search || tab || starts_with_edit)
        {
            ctx.memory_mut(|m| {
                if tab {
                    m.move_focus(egui::FocusDirection::None);
                }
                m.request_focus(id);
            });
        }
        let result = draw(ui);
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
