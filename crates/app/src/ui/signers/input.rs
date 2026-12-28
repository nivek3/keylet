use super::{IMPORT_ID, Stage, WalletApp};
use eframe::egui::{self, Id, TextBuffer, Ui};

impl WalletApp {
    // egui's pointer snapshot only describes the last click. For a field
    // entered and left in this pass, use TextEdit's single-line layout to
    // recover the earlier cursor. Only masked glyphs go into the font cache.
    pub(super) fn position_intermediate_click(&self, ui: &Ui, id: Id) {
        let edits = &self.signer_view.edits;
        if !self.importing_signer() || !edits.prepared(ui.ctx()) {
            return;
        }
        let Some(offset) = edits.intermediate_click(id) else {
            return;
        };
        let text = std::iter::repeat_n(
            egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,
            self.signer_view.private_key.as_str().chars().count(),
        )
        .collect();
        let font = egui::FontSelection::Default.resolve(ui.style());
        let job = egui::text::LayoutJob::simple_singleline(
            text,
            font,
            ui.visuals().widgets.inactive.text_color(),
        );
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let cursor = galley.cursor_from_pos(offset);
        crate::ui::secret_input::set_cursor(ui.ctx(), id, cursor.index);
    }

    pub(in crate::ui) fn prepare_signer_editor(&mut self, ctx: &egui::Context) {
        // A public composition may outlive the selected signer source.
        if self.importing_signer()
            || (self.stage == Stage::NewSigner && self.signer_view.edits.composing())
        {
            let view = &mut self.signer_view;
            view.edits.prepare(
                ctx,
                std::iter::once(Id::new(IMPORT_ID)),
                view.name_id.map(|id| (id, &view.name)),
            );
        }
    }
}
