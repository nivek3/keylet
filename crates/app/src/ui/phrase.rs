use super::WalletApp;
use crate::{
    macos::Clipboard,
    model::{Result, WalletError},
    theme,
};
use eframe::egui::{
    self, Id, TextBuffer, TextEdit,
    text::{CCursor, CCursorRange},
};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

pub(super) const SEED_COPY_ERROR: &str = "Unable to copy the seed phrase.";
pub(super) const PREVIEW_BACKUP_NOTICE: &str = "You can’t copy seed phrases in this preview. Write the words down in order and keep them offline.";
pub(super) const SEED_CLIPBOARD_NOTICE: &str =
    "Clears after 60s while open. Other apps may keep a copy.";
/// Setup cards grow with their contents.
pub(super) const MIN_RECOVERY_CARD_HEIGHT: f32 = 0.0;
/// Height the word grid's rows are sized against.
const WORD_GRID_HEIGHT: f32 = 156.0;

pub(super) struct BackupConfirmation {
    pub(super) words: [Zeroizing<String>; 12],
    pub(super) order: [usize; 12],
}

impl Default for BackupConfirmation {
    fn default() -> Self {
        Self {
            words: std::array::from_fn(|_| Zeroizing::new(String::new())),
            order: std::array::from_fn(|index| index),
        }
    }
}

impl BackupConfirmation {
    pub(super) fn clear(&mut self) {
        for word in &mut self.words {
            word.zeroize();
        }
    }

    pub(super) fn shuffle(&mut self) {
        self.clear();
        self.order = std::array::from_fn(|index| index);
        for index in (1..self.order.len()).rev() {
            // SAFETY: arc4random_uniform has no preconditions; the bound is at most 12.
            let other = unsafe { libc::arc4random_uniform((index + 1) as u32) } as usize;
            self.order.swap(index, other);
        }
        if self.order.iter().copied().eq(0..12) {
            self.order.swap(0, 1);
        }
    }

    pub(super) fn phrase(&self) -> Result<Zeroizing<String>> {
        let mut phrase = Zeroizing::new(String::new());
        for word in &self.words {
            let word = word.trim();
            if word.is_empty() || word.len() > 8 || !word.bytes().all(|c| c.is_ascii_alphabetic()) {
                return Err(WalletError::Input);
            }
            if !phrase.is_empty() {
                phrase.push(' ');
            }
            phrase.push_str(word);
        }
        Ok(phrase)
    }
}

pub(super) fn backup_fields(ui: &mut egui::Ui, confirmation: &mut BackupConfirmation) {
    let width = ((ui.available_width() - 16.0) / 3.0).floor();
    egui::Grid::new("backup-confirmation")
        .num_columns(3)
        .min_col_width(0.0)
        .spacing([8.0, 10.0])
        .show(ui, |ui| {
            for (position, index) in confirmation.order.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_width(width);
                    secret_field(
                        ui,
                        &format!("{:02}", index + 1),
                        &format!("backup-word-{index}"),
                        &mut confirmation.words[index],
                    );
                });
                if position % 3 == 2 {
                    ui.end_row();
                }
            }
        });
}

#[derive(Default)]
pub(super) struct PhraseReveal {
    pub(super) phrase: Zeroizing<String>,
    pub(super) deadline: Option<Instant>,
}

impl PhraseReveal {
    pub(super) fn show(&mut self, phrase: String, now: Instant) {
        self.clear();
        self.phrase = Zeroizing::new(phrase);
        self.deadline = Some(now + Duration::from_secs(60));
    }

    pub(super) fn clear(&mut self) {
        self.phrase.zeroize();
        self.deadline = None;
    }

    pub(super) fn visible(&mut self, now: Instant, focused: bool) -> Option<&str> {
        if !focused || self.deadline.is_none_or(|deadline| now >= deadline) {
            self.clear();
            return None;
        }
        Some(&self.phrase)
    }

    pub(super) fn remaining(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }
}

const WORD_COUNTS: [usize; 5] = [12, 15, 18, 21, 24];

pub(super) struct ImportPhrase {
    pub(super) words: Vec<Zeroizing<String>>,
    pub(super) visible_until: Option<Instant>,
    pub(super) paste_failed: bool,
}

#[derive(Default)]
pub(super) struct ImportInput {
    pub(super) failed_passphrases: [bool; 2],
    deferred: Vec<egui::Event>,
    pub(super) pastes_after_edit: usize,
    pub(super) pastes_next_pass: usize,
}

impl ImportInput {
    pub(super) fn clear_events(&mut self) {
        self.deferred.clear();
        self.pastes_after_edit = 0;
        self.pastes_next_pass = 0;
    }
}

pub(super) const PASSPHRASE_IDS: [&str; 2] = ["passphrase", "repeat-passphrase"];

fn set_cursor(ctx: &egui::Context, id: Id, index: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(index))));
    state.store(ctx, id);
}

impl Default for ImportPhrase {
    fn default() -> Self {
        Self {
            words: vec![Zeroizing::default(); 12],
            visible_until: None,
            paste_failed: false,
        }
    }
}

impl ImportPhrase {
    pub(super) fn id(index: usize) -> Id {
        Id::new(("import-word", index))
    }

    pub(super) fn paste(&mut self, index: usize, text: &str) -> Result<()> {
        // Keep the existing grid on failure, but never submit it as the replacement.
        let previous_failure = std::mem::replace(&mut self.paste_failed, true);
        let words: Vec<_> = text.split_whitespace().collect();
        if words
            .iter()
            .any(|w| w.len() > 8 || !w.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return Err(WalletError::Mnemonic);
        }
        if let [word] = words.as_slice() {
            if previous_failure && self.words[index].as_str() == *word {
                return Err(WalletError::Mnemonic);
            }
            self.words[index] = Zeroizing::new((*word).into());
        } else if WORD_COUNTS.contains(&words.len()) {
            self.words = words
                .into_iter()
                .map(|w| Zeroizing::new(w.into()))
                .collect();
        } else {
            return Err(WalletError::Mnemonic);
        }
        self.paste_failed = false;
        Ok(())
    }

    pub(super) fn phrase(&self) -> Result<Zeroizing<String>> {
        if self.paste_failed {
            return Err(WalletError::Mnemonic);
        }
        let mut phrase = Zeroizing::new(String::with_capacity(self.words.len() * 9));
        for word in &self.words {
            if word.is_empty() || word.len() > 8 || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(WalletError::Mnemonic);
            }
            if !phrase.is_empty() {
                phrase.push(' ');
            }
            phrase.push_str(word);
        }
        Ok(phrase)
    }

    // A redraw can batch the space and the beginning of the next word.
    // Never overwrite a populated neighbor or silently drop excess input.
    fn split_typed_words(&mut self, index: usize) -> Option<usize> {
        let (current, rest) = self.words[index..].split_first_mut()?;
        let advance = current.ends_with(' ');
        let mut parts = current.split_ascii_whitespace();
        let Some(first) = parts.next() else {
            current.zeroize();
            return None;
        };
        let extra = parts.clone().count();
        if rest.get(..extra)?.iter().any(|word| !word.is_empty()) {
            return None;
        }
        for (dest, part) in rest.iter_mut().zip(parts) {
            dest.push_str(part);
        }
        *current = Zeroizing::new(first.to_owned());
        let next = index + extra + usize::from(advance);
        (next > index && next < self.words.len()).then_some(next)
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        let now = Instant::now();
        if self.visible_until.is_some_and(|deadline| now >= deadline) {
            self.visible_until = None;
        }
        let mut count = self.words.len();
        ui.horizontal(|ui| {
            theme::label(ui, "English seed phrase");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("import-word-count")
                    .width(96.0)
                    .selected_text(format!("{count} words"))
                    .show_ui(ui, |ui| {
                        for n in WORD_COUNTS {
                            ui.selectable_value(&mut count, n, format!("{n} words"));
                        }
                    });
                let shown = self.visible_until.is_some();
                let label = egui::RichText::new(if shown { "Hide" } else { "Show" })
                    .size(12.0)
                    .color(theme::palette(ui).accent_text);
                if ui
                    .add(
                        egui::Button::new(label)
                            .frame(false)
                            .min_size(egui::vec2(48.0, 24.0)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.visible_until = (!shown).then(|| now + Duration::from_secs(60));
                }
            });
        });
        self.words.resize_with(count, Zeroizing::default);
        let mut next = None;
        word_grid(ui, count, 0.0, |ui, i, label| {
            let word = &mut self.words[i];
            let before = (self.paste_failed && ui.memory(|m| m.has_focus(Self::id(i))))
                .then(|| word.clone());
            let field =
                secret_edit(ui, Self::id(i), word, self.visible_until.is_some()).labelled_by(label);
            if field.changed() {
                if word.contains(' ') {
                    next = self.split_typed_words(i);
                }
                if before.is_some_and(|old| old != self.words[i]) {
                    self.paste_failed = false;
                }
            }
            Some(field)
        });
        // Move focus after drawing all cells so the next one cannot replay this frame's text.
        if let Some(index) = next {
            let id = Self::id(index);
            set_cursor(ui.ctx(), id, self.words[index].chars().count());
            ui.memory_mut(|m| m.request_focus(id));
        }
        if self.paste_failed {
            theme::footnote_tinted(
                ui,
                "Paste failed. Paste the full phrase again or edit a word to continue.",
                theme::palette(ui).danger_ink,
            );
        }
        if let Some(deadline) = self.visible_until {
            let secs = (deadline - now).as_secs_f32().ceil();
            theme::hint(
                ui,
                &format!("Words hide in {secs}s or when this window loses focus."),
            );
        } else {
            theme::hint(ui, "Press ⌘V in any cell to paste the full phrase.");
        }
    }
}

pub(super) fn recovery_words(
    ui: &mut egui::Ui,
    phrase: &str,
    min_height: f32,
    color: egui::Color32,
) {
    let words: Vec<_> = phrase.split_whitespace().collect();
    word_grid(ui, words.len(), min_height, |ui, i, _| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(words[i])
                    .monospace()
                    .size(13.0)
                    .color(color),
            )
            .selectable(false),
        );
        None
    });
}

fn word_grid(
    ui: &mut egui::Ui,
    count: usize,
    min_height: f32,
    mut draw: impl FnMut(&mut egui::Ui, usize, Id) -> Option<egui::Response>,
) {
    let width = ui.available_width();
    let columns = if width < 340.0 {
        2
    } else if width < 520.0 {
        3
    } else {
        4
    };
    let cell_width = ((width - 8.0 * (columns - 1) as f32) / columns as f32).floor();
    let cell_padding = egui::Margin::symmetric(8, 4);
    let word_width = (cell_width - cell_padding.sum().x).max(60.0);
    let rows = count.div_ceil(columns).max(1) as f32;
    let row_gap = 6.0;
    let gaps = (rows - 1.0) * row_gap;
    let row_height = if min_height > 0.0 {
        let height = ((min_height - gaps) / rows).floor().clamp(24.0, 44.0);
        ui.add_space(((min_height - rows * height - gaps) / 2.0).max(0.0));
        height
    } else {
        // Creation and backup use compact, content-sized rows.
        ((WORD_GRID_HEIGHT - gaps) / rows).clamp(24.0, 32.0)
    };
    let p = theme::palette(ui);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, row_gap);
        // Controls inside a cell fill the row minus the cell's padding.
        ui.spacing_mut().interact_size.y = row_height - cell_padding.sum().y;
        for first in (0..count).step_by(columns) {
            ui.horizontal(|ui| {
                for i in first..(first + columns).min(count) {
                    let cell = egui::Frame::new()
                        .fill(p.soft)
                        .corner_radius(6)
                        .inner_margin(cell_padding)
                        .show(ui, |ui| {
                            ui.set_width(word_width);
                            ui.set_min_height(row_height - cell_padding.sum().y);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let number = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{:02}", i + 1))
                                            .monospace()
                                            .size(11.0)
                                            .color(p.muted),
                                    )
                                    .selectable(false),
                                );
                                draw(ui, i, number.id)
                            })
                            .inner
                        });
                    if let Some(field) = cell.inner {
                        if cell.response.interact(egui::Sense::CLICK).clicked() {
                            field.request_focus();
                        }
                        theme::focus_ring(ui, cell.response.rect, field.has_focus());
                    }
                }
            });
        }
    });
}

/// The seed phrase card body: the words once revealed, otherwise numbered
/// placeholders that reveal the phrase when clicked. `height` keeps the card the
/// same size across reveal and hide.
pub(super) fn phrase_card(ui: &mut egui::Ui, phrase: Option<&str>, height: f32) -> egui::Response {
    let p = theme::palette(ui);
    let padding = egui::Margin::same(14);
    let inset = padding.sum();
    let width = ui.available_width();
    let mask = ["••••••"; 12].join(" ");
    let (words, color) = match phrase {
        Some(phrase) => (phrase, p.ink),
        None => (mask.as_str(), p.muted),
    };
    let body = egui::Frame::new()
        .inner_margin(padding)
        .show(ui, |ui| {
            ui.set_width((width - inset.x).max(0.0));
            let grid_height = (height - inset.y).max(0.0);
            ui.set_min_height(grid_height);
            recovery_words(ui, words, grid_height, color);
        })
        .response;
    if phrase.is_some() {
        return body;
    }
    let response = ui.interact(body.rect, Id::new("seed-phrase-mask"), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(body.rect.shrink(3.0), 8, p.hover);
    }
    theme::focus_ring(ui, body.rect.shrink(1.0), response.has_focus());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            "Show seed phrase",
        )
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PhraseAction {
    Show,
    Copy,
    Hide,
    ClearClipboard,
}

/// Keep the visibility toggle at the trailing edge so a second click hides
/// the phrase instead of copying it.
pub(super) fn phrase_actions(ui: &mut egui::Ui, shown: bool, copied: bool) -> Option<PhraseAction> {
    use theme::Action;
    let clear =
        (Clipboard::CAN_COPY_PHRASE && copied).then(|| Action::secondary("Clear clipboard"));
    let copy =
        (Clipboard::CAN_COPY_PHRASE && shown).then_some(if copied { "Copied" } else { "Copy" });
    let toggle = Action::primary(if shown { "Hide" } else { "Show" });
    let clicks = theme::button_bar(ui, clear, copy, toggle);
    if clicks.leading {
        Some(PhraseAction::ClearClipboard)
    } else if clicks.secondary {
        Some(PhraseAction::Copy)
    } else if clicks.default {
        Some(if shown {
            PhraseAction::Hide
        } else {
            PhraseAction::Show
        })
    } else {
        None
    }
}

pub(super) fn secret_field(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    value: &mut String,
) -> egui::Response {
    let label = theme::label(ui, label);
    let field = theme::input_frame_ui(ui).show(ui, |ui| secret_edit(ui, Id::new(id), value, false));
    theme::focus_ring(ui, field.response.rect, field.inner.has_focus());
    field.inner.labelled_by(label.id)
}

fn secret_edit(ui: &mut egui::Ui, id: Id, value: &mut String, reveal: bool) -> egui::Response {
    let mut editor = TextEdit::singleline(value)
        .id(id)
        .password(true)
        .frame(false)
        .margin(egui::Margin::ZERO)
        .desired_width(f32::INFINITY)
        .char_limit(4096);
    // Only change the painted text. Keep password mode for clipboard and widget events.
    let mut show_word = |ui: &egui::Ui, text: &dyn TextBuffer, _: f32| {
        ui.painter().layout_no_wrap(
            text.as_str().to_owned(),
            egui::FontId::monospace(13.0),
            theme::palette(ui).ink,
        )
    };
    if reveal {
        editor = editor.layouter(&mut show_word);
    }
    let mut output = editor.show(ui);
    // Undo history would otherwise retain additional plaintext copies of secrets.
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
    output.response
}

fn paste_passphrase(
    ctx: &egui::Context,
    id: Id,
    value: &mut Zeroizing<String>,
    clipboard: &Clipboard,
) -> Result<()> {
    let text = clipboard.paste_text()?;
    if text.is_empty() || text.contains(['\n', '\r']) {
        return Err(WalletError::Input);
    }
    // Keep the plaintext out of egui's shared input events and undo history.
    let state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = value.chars().count();
    let selection = state
        .cursor
        .char_range()
        .map_or(end..end, |r| r.as_sorted_char_range());
    let start = value.byte_index_from_char_index(selection.start);
    let stop = value.byte_index_from_char_index(selection.end);
    let len = value.len() - (stop - start) + text.len();
    if len > 4096 {
        return Err(WalletError::Input);
    }
    let mut updated = Zeroizing::new(String::with_capacity(len));
    updated.push_str(&value[..start]);
    updated.push_str(&text);
    updated.push_str(&value[stop..]);
    *value = updated;
    set_cursor(ctx, id, selection.start.min(end) + text.chars().count());
    Ok(())
}

impl WalletApp {
    // The native monitor consumes ⌘V. Keep it between the surrounding edits:
    // paste before a following Tab, but after a preceding click or Select All.
    pub(super) fn order_import_events(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Only empty markers created here are allowed. filter_input has
        // already removed system paste events. No marker reaches a widget.
        let mut index = raw.events.len();
        let mut count = 0;
        for trailing in self.clipboard_gate.take_pastes() {
            while count < trailing && index > 0 {
                index -= 1;
                if matches!(
                    raw.events[index],
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::PointerButton {
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        }
                ) {
                    count += 1;
                }
            }
            raw.events.insert(index, egui::Event::Paste(String::new()));
        }
        if !self.import_input.deferred.is_empty() {
            self.import_input.deferred.append(&mut raw.events);
            raw.events = std::mem::take(&mut self.import_input.deferred);
        }
        let marker = |event: &egui::Event| matches!(event, egui::Event::Paste(_));
        let leading = raw.events.iter().take_while(|e| marker(e)).count();
        // Shift+Tab from the previous frame takes effect in egui's begin_pass.
        // Resolve the target after that, before drawing this frame's editors.
        self.import_input.pastes_next_pass += leading;
        raw.events.drain(..leading);
        if let Some(index) = raw.events.iter().position(marker) {
            // Commit selection/focus first, paste on the next layout pass,
            // then handle any remaining events on the next frame.
            let pastes = raw.events[index..].iter().take_while(|e| marker(e)).count();
            self.import_input.pastes_after_edit = pastes;
            self.import_input.deferred = raw.events.split_off(index + pastes);
            raw.events.truncate(index);
            if !self.import_input.deferred.is_empty() {
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn import_paste_blocked(&self) -> bool {
        self.setup == super::WalletSetup::Import
            && (self.import_input.pastes_next_pass > 0
                || self.mnemonic.paste_failed
                || self.import_input.failed_passphrases.contains(&true))
    }

    pub(super) fn paste_import(&mut self, ctx: &egui::Context) {
        let Some(id) = ctx.memory(egui::Memory::focused) else {
            return;
        };
        if let Some(index) = (0..self.mnemonic.words.len()).find(|&i| id == ImportPhrase::id(i)) {
            self.message.clear();
            match self.clipboard.paste_text() {
                Ok(text) => {
                    if self.mnemonic.paste(index, &text).is_ok()
                        && let Some(word) = self.mnemonic.words.get(index)
                    {
                        set_cursor(ctx, id, word.chars().count());
                    }
                }
                Err(_) => self.mnemonic.paste_failed = true,
            }
        } else if let Some(index) = PASSPHRASE_IDS.iter().position(|name| id == Id::new(name)) {
            let value = if index == 0 {
                &mut self.passphrase
            } else {
                &mut self.repeated_passphrase
            };
            self.import_input.failed_passphrases[index] =
                paste_passphrase(ctx, id, value, &self.clipboard).is_err();
            self.message.clear();
        }
    }

    pub(super) fn show_view_phrase(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        focused: bool,
    ) {
        let name = self.name.clone();
        let now = Instant::now();
        let remaining = self.revealed.remaining(now);
        let phrase = self.revealed.visible(now, focused);
        let shown = phrase.is_some();
        let remaining = remaining.filter(|_| shown);
        let subtitle = match remaining {
            Some(rem) => format!(
                "Seed Phrase · {} words · Hides in {}s",
                phrase.unwrap_or_default().split_whitespace().count(),
                rem.as_secs()
            ),
            None => "Seed Phrase".into(),
        };
        theme::detail_header(ui, &name, &subtitle);
        ui.add_space(14.0);
        let card_clicked = theme::group(ui, |ui| {
            // Leave room for the progress line, actions and a two-line notice.
            // Only the words scroll, even on the first reveal of a 24-word phrase.
            let height = (ui.available_height() - 118.0).clamp(100.0, 222.0);
            let mut words = egui::ScrollArea::vertical()
                .id_salt("phrase-words")
                .max_height(height)
                .auto_shrink([false, false]);
            if !shown {
                words = words.vertical_scroll_offset(0.0);
            }
            let card = words.show(ui, |ui| phrase_card(ui, phrase, height)).inner;
            // Always reserve the progress hairline space so buttons stay stationary on reveal/hide.
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 14,
                    top: 6,
                    bottom: 10,
                })
                .show(ui, |ui| {
                    theme::progress_hairline(ui, remaining.map(|rem| rem.as_secs()), 60);
                });
            !shown && card.clicked()
        })
        .inner;
        ui.add_space(14.0);
        let clipboard = self
            .clipboard
            .remaining(now)
            .filter(|_| self.copied == Some("Seed phrase"));
        let action = phrase_actions(ui, shown, clipboard.is_some());
        if !self.message.is_empty() {
            theme::footnote_tinted(ui, &self.message, theme::palette(ui).danger_ink);
        } else if shown && !Clipboard::CAN_COPY_PHRASE {
            theme::footnote(ui, PREVIEW_BACKUP_NOTICE);
        } else if let Some(time) = clipboard {
            theme::footnote(
                ui,
                &format!(
                    "Clipboard clears in {}s while open. Other apps may keep a copy.",
                    time.as_secs()
                ),
            );
        } else {
            theme::footnote(
                ui,
                "Anyone with these words can take your funds. Hides automatically when inactive.",
            );
        }
        let (show, copy, hide, clear) = (
            card_clicked || action == Some(PhraseAction::Show),
            action == Some(PhraseAction::Copy),
            action == Some(PhraseAction::Hide),
            action == Some(PhraseAction::ClearClipboard),
        );
        if show
            && focused
            && let Err(error) = self.reveal_wallet(&name)
        {
            self.message = format!("Seed phrase not shown ({error}).");
        }
        if clear {
            self.clipboard.clear();
        }
        if copy && let Some(phrase) = self.revealed.visible(Instant::now(), focused) {
            match self.clipboard.copy_phrase(phrase) {
                Ok(()) => {
                    self.copied = Some("Seed phrase");
                    self.message.clear();
                    ctx.request_repaint();
                }
                Err(_) => self.message = SEED_COPY_ERROR.into(),
            }
        }
        if hide {
            self.revealed.clear();
            ctx.request_repaint();
        }
    }
}
