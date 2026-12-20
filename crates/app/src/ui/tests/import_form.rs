use super::*;

pub(super) const WORDS: &str = "test test test test test test test test test test test junk";

pub(super) fn import_frame(
    app: &mut WalletApp,
    ctx: &egui::Context,
    mut input: egui::RawInput,
) -> egui::FullOutput {
    eframe::App::raw_input_hook(app, ctx, &mut input);
    test_ui::padded_panel(ctx, input, 16, |ui| {
        app.show_secrets(ui, ctx, ctx.input(|i| i.focused));
    })
}

pub(super) fn select_all_input() -> egui::RawInput {
    let mut input = test_ui::screen(460.0, 670.0);
    input.events.push(Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    input
}
