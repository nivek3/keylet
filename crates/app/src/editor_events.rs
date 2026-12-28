use eframe::egui::{self, Event, Id, ImeEvent, Key, Modifiers, PointerButton, Pos2};

// Decode one event at a time. A single pass can contain multiple focus changes.
pub(crate) fn key_press(event: &Event) -> Option<(Key, Modifiers)> {
    match *event {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => Some((key, modifiers)),
        _ => None,
    }
}

pub(crate) fn command_key(event: &Event) -> Option<Key> {
    let (key, modifiers) = key_press(event)?;
    modifiers
        .matches_logically(Modifiers::COMMAND)
        .then_some(key)
}

pub(crate) fn find_shortcut(event: &Event) -> bool {
    command_key(event) == Some(Key::F)
}

pub(crate) fn primary_press(event: &Event) -> Option<(Pos2, Modifiers)> {
    match *event {
        Event::PointerButton {
            button: PointerButton::Primary,
            pressed: true,
            pos,
            modifiers,
        } => Some((pos, modifiers)),
        _ => None,
    }
}

pub(crate) fn primary_release(event: &Event) -> Option<Pos2> {
    match *event {
        Event::PointerButton {
            button: PointerButton::Primary,
            pressed: false,
            pos,
            ..
        } => Some(pos),
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Composition {
    #[default]
    Idle,
    Editing(Id),
    Discarded,
}

// Every public editor sees the same composition at the start of a pass.
// Only an editor that is still rendered can carry it into the next one.
#[derive(Clone, Copy, Default)]
struct PublicIme {
    pass: u64,
    incoming: Composition,
    // A form may render once at Submit, then again on return to a field.
    // Only the final draw can carry a candidate into the next pass.
    submitted: Composition,
    outgoing: Composition,
}

impl Composition {
    pub(crate) fn for_public_editor(ctx: &egui::Context, draft: Option<Id>, resume: bool) -> Self {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<PublicIme>(Id::NULL);
            if state.pass != pass {
                state.pass = pass;
                state.incoming = state.outgoing;
                state.submitted = Self::Discarded;
                state.outgoing = Self::Discarded;
            }
            let incoming = if resume {
                state.submitted
            } else {
                state.incoming
            };
            match incoming {
                Self::Editing(owner) if Some(owner) != draft => Self::Discarded,
                other => other,
            }
        })
    }

    pub(crate) fn finish_public_editor(self, ctx: &egui::Context, before_submit: bool) {
        if !matches!(self, Self::Discarded) {
            ctx.data_mut(|data| {
                let state = data.get_temp_mut_or_default::<PublicIme>(Id::NULL);
                if before_submit {
                    state.submitted = self;
                } else {
                    state.outgoing = self;
                }
            });
        }
    }

    // Clearing a query ends its claim on the next commit, without
    // cancelling an unfinished edit in another field.
    pub(crate) fn end_public_editor(ctx: &egui::Context, id: Id) {
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<PublicIme>(Id::NULL);
            if matches!(state.outgoing, Self::Editing(owner) if owner == id) {
                state.outgoing = Self::Idle;
            }
        });
    }

    // On entry to a protected form, its router takes over. Search and
    // the signer name can survive this switch. Other drafts cannot.
    pub(crate) fn enter_form(&mut self, ctx: &egui::Context, mut fields: impl Iterator<Item = Id>) {
        if let Some(state) = ctx.data_mut(|data| data.remove_temp::<PublicIme>(Id::NULL))
            && matches!(self, Self::Idle)
        {
            // The sidebar may already have drawn this pass. The protected
            // router replays the whole pass, so start before those events.
            let incoming = if state.pass == ctx.cumulative_pass_nr() {
                state.incoming
            } else {
                state.outgoing
            };
            *self = match incoming {
                Self::Editing(owner) if !fields.any(|field| field == owner) => Self::Discarded,
                other => other,
            };
        }
    }

    pub(crate) fn recipient<'a>(
        &mut self,
        ime: &ImeEvent,
        target: Option<Id>,
        following: impl IntoIterator<Item = &'a Event>,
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
                // macOS can clear marked text before Commit. Shortcuts or
                // pointer events in between don't start a new text edit.
                let next = following.into_iter().find(|event| {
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
