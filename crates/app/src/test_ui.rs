use eframe::egui::{
    self, CentralPanel, Context, Event, Frame, FullOutput, ImeEvent, Margin, RawInput, Ui,
};

pub(crate) fn context() -> Context {
    let ctx = Context::default();
    crate::theme::configure(&ctx);
    ctx
}

pub(crate) fn screen(width: f32, height: f32) -> RawInput {
    RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, height),
        )),
        ..Default::default()
    }
}

pub(crate) fn panel(ctx: &Context, input: RawInput, mut draw: impl FnMut(&mut Ui)) -> FullOutput {
    ctx.run(input, |ctx| {
        CentralPanel::default().show(ctx, &mut draw);
    })
}

pub(crate) fn padded_panel(
    ctx: &Context,
    input: RawInput,
    margin: impl Into<Margin>,
    mut draw: impl FnMut(&mut Ui),
) -> FullOutput {
    let frame = Frame::new().inner_margin(margin);
    ctx.run(input, |ctx| {
        CentralPanel::default().frame(frame).show(ctx, &mut draw);
    })
}

fn primary_button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

pub(crate) fn pointer_down(input: &mut RawInput, pos: egui::Pos2) {
    input.events.push(Event::PointerMoved(pos));
    input.events.push(primary_button(pos, true));
}

pub(crate) fn pointer_up(input: &mut RawInput, pos: egui::Pos2) {
    input.events.push(primary_button(pos, false));
}

pub(crate) fn click(input: &mut RawInput, pos: egui::Pos2) {
    pointer_down(input, pos);
    pointer_up(input, pos);
}

pub(crate) fn press(input: &mut RawInput, key: egui::Key) {
    input.events.push(key_event(key, egui::Modifiers::NONE));
}

pub(crate) fn shortcut(key: egui::Key) -> Event {
    key_event(key, egui::Modifiers::COMMAND)
}

pub(crate) fn ime_preedit(text: impl Into<String>) -> [Event; 2] {
    [
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit(text.into())),
    ]
}

pub(crate) fn delayed_commit(text: impl Into<String>) -> [Event; 3] {
    [
        Event::Ime(ImeEvent::Disabled),
        Event::Ime(ImeEvent::Commit(text.into())),
        Event::Ime(ImeEvent::Disabled),
    ]
}

pub(crate) fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

pub(crate) fn labels(out: &FullOutput) -> impl Iterator<Item = &str> {
    out.shapes.iter().filter_map(|shape| match &shape.shape {
        egui::Shape::Text(text) => Some(text.galley.text()),
        _ => None,
    })
}

pub(crate) fn text_rect(output: &FullOutput, label: &str) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing label {label}"))
}
