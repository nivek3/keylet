use super::{
    WalletApp,
    editor_input::EditorInput,
    secret_input::{SecretInput, secret_input_field},
};
use crate::{
    macos::Clipboard,
    model::{MAX_SECRET_BYTES, Result, WalletError},
    theme,
};
use eframe::egui::{
    self, Id, TextBuffer, TextEdit,
    text::{CCursor, CCursorRange},
};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

pub(super) const REVEAL_DURATION: Duration = Duration::from_secs(60);
const SEED_COPY_ERROR: &str = "Unable to copy the seed phrase.";
pub(super) const PREVIEW_BACKUP_NOTICE: &str = "You can’t copy seed phrases in this preview. Write the words down in order and keep them offline.";
pub(super) const SEED_CLIPBOARD_NOTICE: &str =
    "Clears after 60s while open. Other apps may keep a copy.";
/// Setup cards grow with their contents.
pub(super) const MIN_RECOVERY_CARD_HEIGHT: f32 = 0.0;
/// Height the word grid's rows are sized against.
const WORD_GRID_HEIGHT: f32 = 156.0;
const WORD_INPUT_LIMIT: usize = 4096;
const CELL_PADDING: egui::Margin = egui::Margin::symmetric(8, 4);

pub(super) struct BackupConfirmation {
    pub(super) words: [Zeroizing<SecretInput>; 12],
    pub(super) order: [usize; 12],
}

impl Default for BackupConfirmation {
    fn default() -> Self {
        Self {
            words: Default::default(),
            order: std::array::from_fn(|index| index),
        }
    }
}

impl BackupConfirmation {
    pub(super) fn field_name(index: usize) -> String {
        format!("backup-word-{index}")
    }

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
        // SecretInput reserves extra bytes for corrections. Check for a
        // lost suffix and enforce the byte limit before trimming spaces.
        if self
            .words
            .iter()
            .any(|word| word.complete().is_err() || word.as_str().len() > MAX_SECRET_BYTES)
        {
            return Err(WalletError::Input);
        }
        assemble_phrase(
            self.words.iter().map(|word| word.as_str().trim()),
            WalletError::Input,
        )
    }
}

pub(super) fn backup_fields(
    ui: &mut egui::Ui,
    confirmation: &mut BackupConfirmation,
    edits: &EditorInput,
) {
    let width = ((ui.available_width() - 16.0) / 3.0).floor();
    egui::Grid::new("backup-confirmation")
        .num_columns(3)
        .min_col_width(0.0)
        .spacing([8.0, 10.0])
        .show(ui, |ui| {
            for (position, index) in confirmation.order.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_width(width);
                    let id = BackupConfirmation::field_name(index);
                    edits.show(ui, Id::new(&id), |ui| {
                        secret_input_field(
                            ui,
                            &format!("{:02}", index + 1),
                            &id,
                            &mut *confirmation.words[index],
                        )
                    });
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
        self.deadline = Some(now + REVEAL_DURATION);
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
    words: Vec<Zeroizing<String>>,
    visible_until: Option<Instant>,
    paste_failed: bool,
}

pub(super) struct WordRemoval {
    keep: usize,
    pub(super) filled: usize,
}

pub(super) fn set_cursor(ctx: &egui::Context, id: Id, index: usize) {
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

const MAX_WORD_BYTES: usize = 8;
const WORD_SEPARATOR: char = ' ';

fn is_valid_word_shape(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= MAX_WORD_BYTES
        && word.bytes().all(|b| b.is_ascii_alphabetic())
}

fn assemble_phrase<'a>(
    words: impl ExactSizeIterator<Item = &'a str>,
    error: WalletError,
) -> Result<Zeroizing<String>> {
    // Reserve a separator per word to avoid reallocating a partial phrase.
    let mut phrase = Zeroizing::new(String::with_capacity(
        words.len() * (MAX_WORD_BYTES + WORD_SEPARATOR.len_utf8()),
    ));
    for word in words {
        if !is_valid_word_shape(word) {
            return Err(error);
        }
        if !phrase.is_empty() {
            phrase.push(WORD_SEPARATOR);
        }
        phrase.push_str(word);
    }
    Ok(phrase)
}

impl ImportPhrase {
    pub(super) fn id(index: usize) -> Id {
        Id::new(("import-word", index))
    }

    pub(super) fn word_count(&self) -> usize {
        self.words.len()
    }

    pub(super) fn has_failed_paste(&self) -> bool {
        self.paste_failed
    }

    pub(super) fn paste(&mut self, index: usize, text: Option<&str>) -> Result<()> {
        let result = text
            .ok_or(WalletError::Input)
            .and_then(|text| self.replace(index, text));
        self.paste_failed = result.is_err();
        result
    }

    fn replace(&mut self, index: usize, text: &str) -> Result<()> {
        let words: Vec<_> = text.split_whitespace().collect();
        if words.iter().any(|w| !is_valid_word_shape(w)) {
            return Err(WalletError::Mnemonic);
        }
        if let [word] = words.as_slice() {
            if self.paste_failed && self.words[index].as_str() == *word {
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
        Ok(())
    }

    pub(super) fn phrase(&self) -> Result<Zeroizing<String>> {
        assemble_phrase(
            self.words.iter().map(|word| word.as_str()),
            WalletError::Mnemonic,
        )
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

    pub(super) fn focus_word(&self, ctx: &egui::Context, index: usize) {
        // A full paste can remove the previously focused cell.
        let index = index.min(self.words.len() - 1);
        let id = Self::id(index);
        set_cursor(ctx, id, self.words[index].chars().count());
        if !ctx.memory(|m| m.has_focus(id)) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub(super) fn hide(&mut self) {
        self.visible_until = None;
    }

    pub(super) fn header(&mut self, ui: &mut egui::Ui) -> Option<WordRemoval> {
        let now = Instant::now();
        if self.visible_until.is_some_and(|deadline| now >= deadline) {
            self.hide();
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
                    self.visible_until = (!shown).then(|| now + REVEAL_DURATION);
                }
            });
        });
        // Only a manual change can discard part of a phrase. A complete
        // paste validates its replacement before changing any cells.
        if count == self.words.len() {
            return None;
        }
        let filled = self
            .words
            .iter()
            .skip(count)
            .filter(|w| !w.is_empty())
            .count();
        if filled == 0 {
            self.words.resize_with(count, Zeroizing::default);
            None
        } else {
            self.hide();
            Some(WordRemoval {
                keep: count,
                filled,
            })
        }
    }

    pub(super) fn remove_words(&mut self, removal: &WordRemoval) {
        self.words.truncate(removal.keep);
    }

    pub(super) fn show_words(&mut self, ui: &mut egui::Ui, edits: &EditorInput) {
        let mut next = None;
        word_grid(ui, self.words.len(), 0.0, |ui, i, label, rect| {
            let word = &mut self.words[i];
            // One TextEdit owns the whole cell. The number sits in its left
            // margin, so clicks there also set focus before keyboard input.
            let mut editor = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let margin = egui::Margin {
                left: (ui.next_widget_position().x - rect.left()).round() as i8,
                ..CELL_PADDING
            };
            let (field, before) = track_secret_edit(word, self.paste_failed, |buffer| {
                edits.show(&mut editor, Self::id(i), |ui| {
                    secret_edit(
                        ui,
                        Self::id(i),
                        buffer,
                        WORD_INPUT_LIMIT,
                        self.visible_until.is_some(),
                        margin,
                    )
                    .labelled_by(label)
                })
            });
            if field.changed() {
                // A late commit can finish a different word in the same pass.
                // Split both, but let only the focused word choose the next cell.
                if self.words[i].contains(' ')
                    && let Some(index) = self.split_typed_words(i)
                    && field.has_focus()
                {
                    next = Some(index);
                }
                if before.is_some_and(|old| old != self.words[i]) {
                    self.paste_failed = false;
                }
            }
            Some(field)
        });
        // Move focus after drawing all cells so the next one cannot replay this frame's text.
        if let Some(index) = next {
            self.focus_word(ui.ctx(), index);
        }
        if self.paste_failed {
            theme::footnote_tinted(
                ui,
                "Paste failed. Paste the full phrase again or edit a word to continue.",
                theme::palette(ui).danger_ink,
            );
        }
        if let Some(deadline) = self.visible_until {
            let secs = deadline
                .saturating_duration_since(Instant::now())
                .as_secs_f32()
                .ceil();
            theme::hint(
                ui,
                &format!("Words hide in {secs}s or when this window loses focus."),
            );
        } else {
            theme::hint(ui, "Press ⌘V in any cell to paste the full phrase.");
        }
    }
}

#[cfg(test)]
impl ImportPhrase {
    pub(super) fn words(&self) -> &[Zeroizing<String>] {
        &self.words
    }

    pub(super) fn visible_until(&self) -> Option<Instant> {
        self.visible_until
    }

    pub(super) fn reveal_until(&mut self, deadline: Instant) {
        self.visible_until = Some(deadline);
    }
}

pub(super) fn recovery_words(
    ui: &mut egui::Ui,
    phrase: &str,
    min_height: f32,
    color: egui::Color32,
) {
    let words: Vec<_> = phrase.split_whitespace().collect();
    word_grid(ui, words.len(), min_height, |ui, i, _, _| {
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
    mut draw: impl FnMut(&mut egui::Ui, usize, Id, egui::Rect) -> Option<egui::Response>,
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
    let cell_padding = CELL_PADDING;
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
                            let rect = egui::Rect::from_min_size(
                                ui.max_rect().min,
                                egui::vec2(word_width, row_height - cell_padding.sum().y),
                            ) + cell_padding;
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
                                draw(ui, i, number.id, rect)
                            })
                            .inner
                        });
                    if let Some(field) = cell.inner {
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

// egui can report a change on a no-op Backspace or a replacement with the
// original value. Snapshot only on the first mutation of a failed field and
// compare after the entire edit, including any word splitting.
struct TrackedSecretBuffer<T: Zeroize> {
    value: Zeroizing<T>,
    before: Option<Zeroizing<String>>,
}

impl<T: TextBuffer + Zeroize + 'static> TextBuffer for TrackedSecretBuffer<T> {
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }

    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.value.as_str()
    }

    fn insert_text(&mut self, text: &str, char_index: usize) -> usize {
        if !text.is_empty() {
            self.before
                .get_or_insert_with(|| Zeroizing::new(self.value.as_str().to_owned()));
        }
        self.value.insert_text(text, char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        if !range.is_empty() && range.start < self.value.as_str().chars().count() {
            self.before
                .get_or_insert_with(|| Zeroizing::new(self.value.as_str().to_owned()));
        }
        self.value.delete_char_range(range);
    }
}

pub(super) fn track_secret_edit<T: TextBuffer + Zeroize + Default + 'static>(
    value: &mut Zeroizing<T>,
    failed: bool,
    edit: impl FnOnce(&mut dyn TextBuffer) -> egui::Response,
) -> (egui::Response, Option<Zeroizing<String>>) {
    if !failed {
        return (edit(&mut **value), None);
    }
    let mut buffer = TrackedSecretBuffer {
        value: std::mem::take(value),
        before: None,
    };
    let response = edit(&mut buffer);
    *value = buffer.value;
    (response, buffer.before)
}

pub(super) fn secret_field(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    value: &mut dyn TextBuffer,
    char_limit: usize,
) -> egui::Response {
    let label = theme::label(ui, label);
    let field = theme::input_frame_ui(ui).show(ui, |ui| {
        secret_edit(
            ui,
            Id::new(id),
            value,
            char_limit,
            false,
            egui::Margin::ZERO,
        )
    });
    theme::focus_ring(ui, field.response.rect, field.inner.has_focus());
    field.inner.labelled_by(label.id)
}

fn secret_edit(
    ui: &mut egui::Ui,
    id: Id,
    value: &mut dyn TextBuffer,
    char_limit: usize,
    reveal: bool,
    margin: egui::Margin,
) -> egui::Response {
    let mut editor = TextEdit::singleline(value)
        .id(id)
        .password(true)
        .frame(false)
        .margin(margin)
        .desired_width(f32::INFINITY)
        .char_limit(char_limit);
    if margin != egui::Margin::ZERO {
        editor = editor
            .min_size(ui.max_rect().size())
            .vertical_align(egui::Align::Center);
    }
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

impl WalletApp {
    pub(super) fn finish_phrase_copy(&mut self, result: Result<()>, ctx: &egui::Context) {
        match result {
            Ok(()) => {
                self.copied = Some("Seed phrase");
                self.message.clear();
                ctx.request_repaint();
            }
            Err(_) => self.message = SEED_COPY_ERROR.into(),
        }
    }

    pub(super) fn show_view_phrase(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        focused: bool,
    ) {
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
        theme::detail_header(
            ui,
            theme::ListItem::Wallet(self.name.complete().unwrap_or_default()),
            &subtitle,
        );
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
            && let Err(error) = self.reveal_wallet()
        {
            self.message = format!("Seed phrase not shown ({error}).");
        }
        if clear {
            self.clipboard.clear();
        }
        if copy && let Some(phrase) = self.revealed.visible(Instant::now(), focused) {
            let result = self.clipboard.copy_phrase(phrase);
            self.finish_phrase_copy(result, ctx);
        }
        if hide {
            self.revealed.clear();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;

    #[test]
    fn assembly_separates_full_width_placeholders_without_trailing_space() {
        let words = ["xxxxxxxx"; 24];
        let phrase = assemble_phrase(words.into_iter(), WalletError::Input).unwrap();
        assert_eq!(phrase.len(), 215);
        assert_eq!(phrase.as_str(), words.join(" "));
    }

    #[test]
    fn paste_and_assembly_share_word_shape_limits() {
        let mut phrase = ImportPhrase::default();
        phrase.paste(0, Some(&"test ".repeat(12))).unwrap();
        for (word, valid) in [
            ("", false),
            ("a", true),
            ("Abcdefgh", true),
            ("abcdefghi", false),
            ("é", false),
            ("t3st", false),
            ("a-b", false),
        ] {
            let expected = if valid {
                Ok(())
            } else {
                Err(WalletError::Mnemonic)
            };
            assert_eq!(phrase.paste(0, Some(word)), expected);
            // Typed words reach assembly without passing through paste.
            *phrase.words[0] = word.into();
            assert_eq!(phrase.phrase().map(drop), expected);
        }
    }

    #[test]
    fn failed_field_snapshots_only_the_first_real_mutation() {
        let mut buffer = TrackedSecretBuffer {
            value: Zeroizing::new(String::from("字a")),
            before: None,
        };
        buffer.delete_previous_char(CCursor::new(0));
        buffer.delete_char_range(1..1);
        buffer.delete_next_char(CCursor::new(2));
        buffer.insert_text("", 0);
        assert!(buffer.before.is_none());
        buffer.delete_char_range(0..1);
        assert_eq!(buffer.as_str(), "a");
        buffer.insert_text("字", 0);
        assert_eq!(buffer.before.as_ref(), Some(&buffer.value));
        buffer.insert_text("x", 2);
        assert_ne!(buffer.before.as_ref(), Some(&buffer.value));
    }

    #[test]
    fn unchanged_word_after_editing_or_splitting_keeps_paste_failure() {
        for original in ["", "junk"] {
            let ctx = test_ui::context();
            let mut phrase = ImportPhrase::default();
            if !original.is_empty() {
                phrase.paste(11, Some(original)).unwrap();
            }
            assert_eq!(phrase.paste(11, None), Err(WalletError::Input));
            let edits = EditorInput::default();
            let id = ImportPhrase::id(11);
            let screen = || test_ui::screen(460., 670.);
            test_ui::panel(&ctx, screen(), |ui| {
                phrase.show_words(ui, &edits);
            });
            ctx.memory_mut(|m| m.request_focus(id));
            set_cursor(&ctx, id, original.len());
            let mut space = screen();
            space.events.push(egui::Event::Text(" ".into()));
            test_ui::panel(&ctx, space, |ui| phrase.show_words(ui, &edits));
            assert_eq!(phrase.words[11].as_str(), original);
            assert!(phrase.has_failed_paste());

            let mut undo = screen();
            undo.events.push(egui::Event::Text("x".into()));
            test_ui::press(&mut undo, egui::Key::Backspace);
            test_ui::panel(&ctx, undo, |ui| phrase.show_words(ui, &edits));
            assert_eq!(phrase.words[11].as_str(), original);
            assert!(phrase.has_failed_paste());
            let mut edit = screen();
            edit.events.push(egui::Event::Text("x".into()));
            test_ui::panel(&ctx, edit, |ui| phrase.show_words(ui, &edits));
            assert!(!phrase.has_failed_paste());
        }
    }
}
