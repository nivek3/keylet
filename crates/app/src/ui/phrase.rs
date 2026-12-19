use super::WalletApp;
use crate::{
    macos::Clipboard,
    model::{Result, WalletError},
    theme,
};
use eframe::egui::{self, Id, TextEdit};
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

pub(super) fn recovery_words(
    ui: &mut egui::Ui,
    phrase: &str,
    min_height: f32,
    color: egui::Color32,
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
    let rows = phrase.split_whitespace().count().div_ceil(columns).max(1) as f32;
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
        let mut words = phrase.split_whitespace().enumerate().peekable();
        while words.peek().is_some() {
            ui.horizontal(|ui| {
                for (i, word) in words.by_ref().take(columns) {
                    egui::Frame::new()
                        .fill(p.soft)
                        .corner_radius(6)
                        .inner_margin(cell_padding)
                        .show(ui, |ui| {
                            ui.set_width(word_width);
                            ui.set_min_height(row_height - cell_padding.sum().y);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{:02}", i + 1))
                                            .monospace()
                                            .size(11.0)
                                            .color(p.muted),
                                    )
                                    .selectable(false),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(word)
                                            .monospace()
                                            .size(13.0)
                                            .color(color),
                                    )
                                    .selectable(false),
                                );
                            });
                        });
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
    let field = theme::input_frame_ui(ui).show(ui, |ui| {
        TextEdit::singleline(value)
            .id(Id::new(id))
            .password(true)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_width(f32::INFINITY)
            .char_limit(4096)
            .show(ui)
    });
    theme::focus_ring(ui, field.response.rect, field.inner.response.has_focus());
    let mut output = field.inner;
    // Undo history would otherwise retain additional plaintext copies of secrets.
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
    output.response.labelled_by(label.id)
}

impl WalletApp {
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
