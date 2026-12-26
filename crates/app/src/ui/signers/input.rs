use super::{IMPORT_ID, Stage, WalletApp};
use crate::ui::wallets::SEARCH_ID;
use eframe::egui::{self, Id, TextBuffer, Ui};

impl WalletApp {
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
        if self.signer_view.name_id == Some(id) {
            self.signer_view.name.set_cursor(cursor);
        } else {
            crate::ui::phrase::set_cursor(ui.ctx(), id, cursor.index);
        }
    }

    pub(in crate::ui) fn prepare_signer_editor(&mut self, ui: &Ui, id: Option<Id>) {
        let ctx = ui.ctx();
        let name = self.signer_view.name_id;
        // A public composition may outlive the selected signer source.
        if self.stage != Stage::NewSigner
            || (!self.importing_signer()
                && !self.signer_view.edits.composing()
                && !self.signer_view.edits.prepared(ctx))
        {
            return;
        }
        let edits = &mut self.signer_view.edits;
        edits.prepare(ctx, [Some(Id::new(IMPORT_ID)), name].into_iter().flatten());
        if let Some(id) = id
            && let Some(offset) = edits.intermediate_click(id)
        {
            self.position_intermediate_click(ui, id, offset);
        }
    }
}
