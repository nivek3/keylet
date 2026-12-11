use eframe::egui::{self, CentralPanel, Context, Frame, FullOutput, Margin, RawInput, Ui};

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
