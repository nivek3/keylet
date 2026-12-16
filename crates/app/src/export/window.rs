//! Shared controller. Neither the surrounding wallet UI nor CLI runs other
//! commands, authentication, or generic clipboard timers during an export.
use super::{
    Action, Error, Result, authorization,
    clipboard::{self, PrivateKeyClipboard, Publication},
    flow::{Flow, Phase, Target},
    native::{Native, now},
};
use crate::{
    catalog::{self, SignerCatalog},
    macos::{self, AuthContext, ClipboardGate, SecureInput, Vault},
    model::{Curve, SignerSummary},
};
use eframe::egui::{self, ViewportCommand};
use std::{
    cell::Cell,
    fs::File,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(1);
type Reply = (u64, Action, Result<()>, Result<Duration>);

pub(crate) struct ExportController {
    id: u64,
    name: String,
    cached: Option<SignerSummary>,
    flow: Option<Flow<AuthContext>>,
    receiver: Option<Receiver<Reply>>,
    native: Option<Rc<Native>>,
    epoch: u64,
    quit: bool,
    after_hide: Option<AfterHide>,
    terminal: Option<Result<()>>,
    lock: Option<File>,
}

#[derive(Clone, Copy)]
enum AfterHide {
    Mask,
    AuthenticateCopy,
}

#[derive(Clone, Copy)]
enum Command {
    Authorize(Action),
    Cancel,
    Hide,
    Finish,
    Clear,
    Acknowledge,
}

#[derive(Clone, Copy)]
enum KeyView<'a> {
    Masked,
    Waiting,
    Revealed(&'a [u8], Duration),
    Copied(Duration),
    CleanupFailed,
}

impl ExportController {
    pub fn new(name: String, cached: Option<SignerSummary>) -> Self {
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name,
            cached,
            flow: None,
            receiver: None,
            native: None,
            epoch: 0,
            quit: false,
            after_hide: None,
            terminal: None,
            lock: None,
        }
    }

    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    fn authorize(&mut self, action: Action, ctx: &egui::Context, vault: &Vault) -> Result<()> {
        if self.lock.is_some() || !crate::lab::ENABLED {
            return Err(Error::Denied);
        }
        self.lock = Some(catalog::export_lock(&vault.group)?);
        self.native = Some(Native::start(self.id, ctx)?);
        let mut reason = format!("{} · {}", action.label(), self.name);
        if let Some(public) = self.cached.as_ref().and_then(|s| s.public_key.as_deref()) {
            use sha3::{Digest, Sha3_256};
            if let Ok(bytes) = base16ct::mixed::decode_vec(public.trim_start_matches("0x")) {
                let fingerprint = wallet_crypto::encode_hex(&Sha3_256::digest(bytes)[..8]);
                reason.push_str(" · SHA3-256 ");
                reason.push_str(&fingerprint);
            }
        }
        let flow = self.flow.insert(Flow::new(self.id, now()?));
        flow.start(action, now()?, AuthContext::new(&reason, false))?;
        let Phase::Authenticating(_, context) = &flow.phase else {
            return Err(Error::Denied);
        };
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        let id = self.id;
        context.evaluate_owner(&reason, move |success, empty, code| {
            let _ = tx.send((id, action, authorization(success, empty, code), now()));
        });
        Ok(())
    }

    fn deliver(
        &mut self,
        action: Action,
        vault: &Vault,
        gate: &ClipboardGate,
        input: &mut SecureInput,
    ) -> Result<()> {
        let native = self.native.as_ref().ok_or(Error::Denied)?;
        let flow = self.flow.as_mut().ok_or(Error::Denied)?;
        let guard = || native.guard(self.epoch, gate, input);
        let text = flow.take(action, guard()?, crate::lab::ENABLED, |target, context| {
            Ok(vault.read_export(&target.name, &target.reference, context)?)
        })?;
        if guard()? >= flow.deadline {
            return Err(Error::Timeout);
        }
        match action {
            Action::Show => {
                let deadline = now()? + Duration::from_secs(60);
                native.arm(deadline)?;
                if guard()? >= flow.deadline {
                    return Err(Error::Timeout);
                }
                native.shown.replace(Some((text, deadline)));
            }
            Action::Copy => {
                let publication = objc2::rc::autoreleasepool(|_| {
                    let board = PrivateKeyClipboard::open()?;
                    clipboard::publish(&board, self.id, text.bytes(), flow.deadline, guard, |d| {
                        native.arm(d)
                    })
                })?;
                drop(text);
                match publication {
                    Publication::Live(lease) | Publication::Warning(lease) => {
                        native.lease.replace(Some(lease));
                    }
                    Publication::Finished(result) => native.outcome.set(Some(result)),
                }
                input.set(false)?;
            }
        }
        self.flow = None;
        Ok(())
    }

    fn check_display(&mut self, input: &SecureInput, gate: &ClipboardGate) -> Result<()> {
        let Some(native) = &self.native else {
            return Ok(());
        };
        native.check_deadlines();
        self.quit |= native.quit.get();
        if native.lease.borrow().is_some() || native.outcome.get().is_some() {
            return Ok(());
        }
        if let Some(e) = native.interrupted.get() {
            return Err(e);
        }
        if native.shown.borrow().is_some() {
            native.guard(self.epoch, gate, input)?;
        }
        Ok(())
    }

    fn advance(
        &mut self,
        vault: &Vault,
        input: &mut SecureInput,
        gate: &ClipboardGate,
    ) -> Result<()> {
        let native = self.native.as_ref().ok_or(Error::Denied)?;
        let flow = self.flow.as_mut().ok_or(Error::Denied)?;
        let time = now()?;
        if time >= flow.deadline {
            return Err(Error::Timeout);
        }
        match flow.phase {
            Phase::Authenticating(..) => {
                if let Some((id, action, outcome, when)) =
                    self.receiver.as_ref().and_then(|rx| rx.try_recv().ok())
                {
                    flow.reply(id, action, outcome, when?)?;
                    self.receiver = None;
                }
            }
            Phase::Approved(..) => {
                if !native.focus_restored()? {
                    return Ok(());
                }
                input.set(true)?;
                self.epoch = native.epoch.get();
                let action = flow.arm(native.guard(self.epoch, gate, input)?, |context| {
                    let current = SignerCatalog::for_group(&vault.group)?.selection(&self.name)?;
                    let checked = vault.verify_export(&self.name, context)?;
                    let summary = checked.record.summary(&self.name, None)?;
                    if self
                        .cached
                        .as_ref()
                        .is_some_and(|previous| previous.conflicts_with(&summary))
                    {
                        return Err(Error::Denied);
                    }
                    let target = Target::verify(&self.name, checked, current.as_ref())?;
                    self.cached = Some(summary);
                    Ok(target)
                })?;
                self.deliver(action, vault, gate, input)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn command(&mut self, cmd: Command, ctx: &egui::Context, vault: &Vault) -> Result<()> {
        match cmd {
            Command::Cancel => Err(Error::Cancelled),
            Command::Hide | Command::Authorize(Action::Copy) if self.native.is_some() => {
                let native = self.native.as_ref().ok_or(Error::Denied)?;
                if native.shown.borrow().is_none() {
                    return Err(Error::Denied);
                }
                native.conceal(Ok(()));
                if native.outcome.get() == Some(Ok(())) {
                    self.after_hide = Some(match cmd {
                        Command::Hide => AfterHide::Mask,
                        _ => AfterHide::AuthenticateCopy,
                    });
                }
                Ok(())
            }
            Command::Hide => Err(Error::Denied),
            Command::Authorize(action) => self.authorize(action, ctx, vault),
            Command::Finish => {
                let native = self.native.as_ref().ok_or(Error::Denied)?;
                native.conceal(Ok(()));
                native.clean(Ok(()));
                Ok(())
            }
            Command::Clear => {
                self.native.as_ref().ok_or(Error::Denied)?.clean(Ok(()));
                Ok(())
            }
            Command::Acknowledge => {
                let native = self.native.as_ref().ok_or(Error::Denied)?;
                native.lease.take();
                Err(Error::Unconfirmed)
            }
        }
    }

    fn stop(&mut self, reason: Error) {
        self.after_hide = None;
        self.receiver = None;
        self.flow = None;
        if let Some(native) = &self.native {
            if native
                .lease
                .borrow()
                .as_ref()
                .is_some_and(|l| l.outcome == Err(Error::Unconfirmed))
            {
                return;
            }
            native.interrupt(reason);
            if native.lease.borrow().is_some() {
                return;
            }
            if let Some(result) = native.outcome.get() {
                self.terminal = Some(result);
                return;
            }
        }
        self.terminal = Some(Err(reason));
    }

    pub fn fallback(&mut self) -> Result<()> {
        if self.terminal.is_none() {
            self.stop(Error::Interrupted);
        }
        self.terminal.unwrap_or(Err(Error::Unconfirmed))
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        vault: &Vault,
        gate: &ClipboardGate,
        input: &mut SecureInput,
    ) -> Option<Result<()>> {
        let close = ctx.input(|i| i.viewport().close_requested());
        if close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.quit = true;
        }
        ctx.request_repaint_after(Duration::from_millis(80));
        let mut request_copy = false;
        if let Some(result) = self.terminal {
            // The previous pass painted a blank or masked frame under the native cover.
            self.receiver = None;
            self.flow = None;
            self.native = None;
            self.lock = None;
            // Never reuse the reveal's approval or plaintext for a copy.
            match self.after_hide.take() {
                Some(next) if result.is_ok() && !self.quit => {
                    self.terminal = None;
                    request_copy = matches!(next, AfterHide::AuthenticateCopy);
                }
                _ => return Some(result),
            }
        }
        if let Err(error) = self.check_display(input, gate) {
            self.stop(error);
        }
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.stop(Error::Cancelled);
        }
        if let Some(outcome) = self.native.as_ref().and_then(|n| n.outcome.get()) {
            self.terminal = Some(outcome);
        }
        if self.terminal.is_some() {
            let _ = input.set(false);
            egui::CentralPanel::default().show(ctx, |_| {});
            if let Some(next) = self.after_hide {
                let view = match next {
                    AfterHide::Mask => KeyView::Masked,
                    AfterHide::AuthenticateCopy => KeyView::Waiting,
                };
                if matches!(self.modal_view(ctx, view), Some(Command::Cancel)) {
                    self.after_hide = None;
                    self.terminal = Some(Err(Error::Cancelled));
                }
            }
            ctx.request_repaint();
            return None;
        }
        egui::CentralPanel::default().show(ctx, |_| {});
        let command = if request_copy {
            self.modal_view(ctx, KeyView::Waiting)
                .or(Some(Command::Authorize(Action::Copy)))
        } else {
            self.modal(ctx)
        };
        // Process Cancel, Escape and window close before consuming an approval.
        let result = match command {
            Some(cmd) => self.command(cmd, ctx, vault),
            None if self.flow.is_some() => self.advance(vault, input, gate),
            None => Ok(()),
        };
        if let Err(error) = result {
            self.stop(error);
        }
        if self.terminal.is_some() {
            let _ = input.set(false);
        }
        None
    }

    fn modal(&self, ctx: &egui::Context) -> Option<Command> {
        if let Some(native) = &self.native {
            if let Some(lease) = native.lease.borrow().as_ref() {
                let view = if lease.outcome == Err(Error::Unconfirmed) {
                    KeyView::CleanupFailed
                } else {
                    KeyView::Copied(lease.deadline)
                };
                return self.modal_view(ctx, view);
            }
            if let Some((text, deadline)) = native.shown.borrow().as_ref() {
                return self.modal_view(ctx, KeyView::Revealed(text.bytes(), *deadline));
            }
        }
        self.modal_view(
            ctx,
            if self.flow.is_some() {
                KeyView::Waiting
            } else {
                KeyView::Masked
            },
        )
    }

    fn modal_view(&self, ctx: &egui::Context, view: KeyView<'_>) -> Option<Command> {
        let area = ctx.content_rect();
        let compact = area.height() < 540.;
        let height = (area.height() - if compact { 40. } else { 88. }).max(160.);
        let frame = egui::Frame::window(&ctx.style())
            .inner_margin(if compact { 14 } else { 22 })
            .corner_radius(16);
        let id = egui::Id::new(("export", self.id));
        egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_size(area.size()))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(55))
            .show(ctx, |ui| {
                ui.set_width((area.width() - 76.).clamp(280., 400.));
                ui.set_max_height(height);
                if compact {
                    ui.spacing_mut().item_spacing.y = 2.;
                }
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| self.draw(ui, view))
                    .inner
            })
            .inner
    }

    fn draw(&self, ui: &mut egui::Ui, view: KeyView<'_>) -> Option<Command> {
        use crate::theme;
        let p = theme::palette(ui);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Export Private Key")
                    .font(theme::medium_font(20.))
                    .color(p.ink),
            );
        });
        let curve = self.cached.as_ref().and_then(|s| s.curve);
        ui.add_space(10.);
        ui.vertical_centered(|ui| {
            theme::signer_tile(ui, 38.);
            ui.add_space(3.);
            ui.label(
                egui::RichText::new(&self.name)
                    .font(theme::medium_font(15.))
                    .color(p.ink),
            );
            theme::hint(
                ui,
                match curve {
                    Some(Curve::Ed25519) => "Ed25519",
                    Some(Curve::Secp256k1) => "secp256k1",
                    None => "Local Signer",
                },
            );
        });
        ui.add_space(12.);
        if !crate::lab::ENABLED {
            theme::hint(ui, "Private key export is unavailable in this build.");
            return theme::primary(ui, "Close")
                .clicked()
                .then_some(Command::Cancel);
        }
        let mut toggle = false;
        egui::Frame::new()
            .fill(p.soft)
            .stroke(egui::Stroke::new(1.0_f32, p.field_border))
            .corner_radius(11)
            .inner_margin(egui::Margin::symmetric(10, 9))
            .show(ui, |ui| {
                // Reserve room for the longest encoding, including the eye control.
                let text_width = ui.available_width() - 32. - ui.spacing().item_spacing.x;
                let columns = if text_width >= 330. { 44 } else { 30 };
                let rows = 88_usize.div_ceil(columns);
                let size = egui::vec2(ui.available_width(), rows as f32 * LINE_HEIGHT);
                ui.allocate_ui_with_layout(
                    size,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(size);
                        match view {
                            KeyView::Revealed(bytes, _) => {
                                paint(ui, bytes, text_width, columns);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| toggle = eye(ui, true),
                                );
                            }
                            KeyView::Masked => {
                                ui.label(
                                    egui::RichText::new("••••  ••••  ••••  ••••")
                                        .size(17.)
                                        .color(p.muted),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| toggle = eye(ui, false),
                                );
                            }
                            KeyView::Waiting => {
                                ui.spinner();
                                ui.label("Waiting for authentication…");
                            }
                            KeyView::Copied(_) => {
                                ui.colored_label(p.emerald, "Private key copied");
                            }
                            KeyView::CleanupFailed => {
                                ui.colored_label(p.amber, "Clipboard cleanup failed");
                            }
                        }
                    },
                );
            });
        ui.add_space(10.);
        let (hint, primary, secondary) = match view {
            KeyView::Masked | KeyView::Waiting => (
                "Never share your private key.".to_owned(),
                "Copy Key",
                Some("Cancel"),
            ),
            KeyView::Revealed(_, deadline) => (
                format!("Hides in {}s", remaining(deadline)),
                "Copy Key",
                Some("Done"),
            ),
            KeyView::Copied(deadline) => (
                format!("Clipboard clears in {}s", remaining(deadline)),
                "Clear Now",
                None,
            ),
            KeyView::CleanupFailed => (
                "Replace clipboard contents and check clipboard history.".to_owned(),
                "Retry Cleanup",
                Some("Accept Risk and Exit"),
            ),
        };
        ui.horizontal(|ui| {
            if matches!(view, KeyView::Masked | KeyView::Waiting) {
                ui.label(egui::RichText::new(&hint).size(12.).color(p.amber));
            } else {
                theme::hint(ui, &hint);
            }
        });
        if curve == Some(Curve::Secp256k1) {
            theme::hint(
                ui,
                "A non-hardened child key and its parent extended public key can expose the entire subtree.",
            );
        }
        ui.add_space(12.);
        let buttons = theme::button_bar(
            ui,
            None,
            secondary,
            theme::Action::primary(primary).enabled(!matches!(view, KeyView::Waiting)),
        );
        if buttons.secondary {
            return Some(match view {
                KeyView::CleanupFailed => Command::Acknowledge,
                KeyView::Revealed(..) => Command::Finish,
                _ => Command::Cancel,
            });
        }
        match view {
            KeyView::Revealed(..) if toggle => Some(Command::Hide),
            KeyView::Masked if toggle => Some(Command::Authorize(Action::Show)),
            KeyView::Masked | KeyView::Revealed(..) => {
                buttons.default.then_some(Command::Authorize(Action::Copy))
            }
            KeyView::Waiting => None,
            KeyView::Copied(_) => buttons.default.then_some(Command::Finish),
            KeyView::CleanupFailed => buttons.default.then_some(Command::Clear),
        }
    }
}

fn eye(ui: &mut egui::Ui, visible: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(32., 26.), egui::Sense::click());
    let label = if visible {
        "Hide Private Key"
    } else {
        Action::Show.label()
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let c = rect.center();
    let color = ui.style().interact(&response).fg_stroke.color;
    let stroke = egui::Stroke::new(1.5_f32, color);
    for sign in [-1., 1.] {
        ui.painter()
            .add(egui::epaint::CubicBezierShape::from_points_stroke(
                [
                    c + egui::vec2(-10., 0.),
                    c + egui::vec2(-5., sign * 9.),
                    c + egui::vec2(5., sign * 9.),
                    c + egui::vec2(10., 0.),
                ],
                false,
                egui::Color32::TRANSPARENT,
                stroke,
            ));
    }
    ui.painter().circle_filled(c, 3., color);
    if visible {
        let d = egui::vec2(9., 9.);
        ui.painter().line_segment(
            [c - d, c + d],
            egui::Stroke::new(4.0_f32, crate::theme::palette(ui).soft),
        );
        ui.painter().line_segment([c - d, c + d], stroke);
    }
    crate::theme::focus_ring(ui, rect, response.has_focus());
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

const LINE_HEIGHT: f32 = 18.;

fn remaining(deadline: Duration) -> u64 {
    let left = deadline.saturating_sub(now().unwrap_or(Duration::MAX));
    left.as_secs() + u64::from(left.subsec_nanos() != 0)
}

// Only public one-character strings enter the font cache. No Label, TextEdit,
// selection, accesskit value or single Galley ever receives the key.
fn paint(ui: &mut egui::Ui, bytes: &[u8], text_width: f32, columns: usize) {
    let columns = bytes.len().div_ceil(2).clamp(1, columns);
    let cell = text_width / columns as f32;
    let color = ui.visuals().text_color();
    let alphabet: Vec<_> = (b'0'..=b'z')
        .map(|c| {
            ui.painter().layout_no_wrap(
                char::from(c).to_string(),
                egui::FontId::monospace((cell * 1.58).min(14.)),
                color,
            )
        })
        .collect();
    let width = alphabet.iter().map(|g| g.size().x).fold(0., f32::max) + 1.;
    let width = width.min(cell);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(
            text_width,
            bytes.len().div_ceil(columns) as f32 * LINE_HEIGHT,
        ),
        egui::Sense::hover(),
    );
    for (row, chunk) in bytes.chunks(columns).enumerate() {
        for (col, &c) in chunk.iter().enumerate() {
            let pos = rect.min + egui::vec2(col as f32 * width, row as f32 * LINE_HEIGHT);
            ui.painter().galley(
                pos,
                std::sync::Arc::clone(&alphabet[usize::from(c - b'0')]),
                color,
            );
        }
    }
}

struct Standalone {
    vault: Vault,
    controller: ExportController,
    gate: ClipboardGate,
    input: SecureInput,
    result: Rc<Cell<Option<Result<()>>>>,
}

impl eframe::App for Standalone {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        crate::ui::filter_input(raw, true);
    }
    fn persist_egui_memory(&self) -> bool {
        false
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.result.get().is_some() {
            return;
        }
        if let Some(result) = self
            .controller
            .update(ctx, &self.vault, &self.gate, &mut self.input)
        {
            self.result.set(Some(result));
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if self.result.get().is_none() {
            self.result.set(Some(self.controller.fallback()));
        }
    }
}

pub(crate) fn run(vault: Vault, name: String) -> Result<()> {
    macos::require_graphics().map_err(|_| Error::Gui)?;
    super::install_exit_guard()?;
    let outcome = Rc::new(Cell::new(None));
    let cached = SignerCatalog::for_group(&vault.group)?.selection(&name)?;
    let app = Standalone {
        vault,
        controller: ExportController::new(name, cached),
        gate: ClipboardGate::new()?,
        input: SecureInput::new(),
        result: Rc::clone(&outcome),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_drag_and_drop(false)
            .with_inner_size([720., 540.])
            .with_min_inner_size([600., 440.]),
        ..Default::default()
    };
    eframe::run_native(
        "Keylet",
        options,
        Box::new(move |cc| {
            crate::theme::configure(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|_| Error::Gui)?;
    outcome.get().unwrap_or(Err(Error::Cancelled))
}

#[cfg(all(test, feature = "signer-lab"))]
mod tests {
    use super::*;
    use crate::test_ui;

    #[test]
    fn export_modal_holds_position_through_authentication_reveal_and_copy() {
        for (w, h) in [(920., 640.), (600., 440.)] {
            for curve in [Curve::Ed25519, Curve::Secp256k1] {
                let ctx = test_ui::context();
                let info = SignerSummary {
                    name: "demo".into(),
                    curve: Some(curve),
                    address: (curve == Curve::Ed25519).then(|| "1".repeat(44)),
                    public_key: Some("a".repeat(66)),
                    ..Default::default()
                };
                let controller = ExportController::new(info.name.clone(), Some(info));
                let frame = |view| {
                    ctx.run(test_ui::screen(w, h), |ctx| {
                        assert!(controller.modal_view(ctx, view).is_none());
                    })
                };
                for _ in 0..4 {
                    frame(KeyView::Masked);
                }
                let base = frame(KeyView::Masked);
                let title = test_ui::text_rect(&base, "Export Private Key");
                let copy = test_ui::text_rect(&base, "Copy Key");
                let deadline = now().unwrap() + Duration::from_secs(60);
                let sample = vec![b'Z'; if curve == Curve::Ed25519 { 88 } else { 66 }];
                for (view, button) in [
                    (KeyView::Waiting, "Copy Key"),
                    (KeyView::Revealed(&sample, deadline), "Done"),
                    (KeyView::Copied(deadline), "Clear Now"),
                    (KeyView::Masked, "Copy Key"),
                ] {
                    for _ in 0..2 {
                        let out = frame(view);
                        assert_eq!(title, test_ui::text_rect(&out, "Export Private Key"));
                        let action = test_ui::text_rect(&out, button);
                        assert_eq!(copy.center().y, action.center().y, "{button} at {w}x{h}");
                        let mut glyphs = 0;
                        for shape in &out.shapes {
                            if let egui::Shape::Text(t) = &shape.shape {
                                let label = t.galley.text();
                                if label == "Z" {
                                    glyphs += 1;
                                }
                                if label == button || label == "Z" {
                                    assert!(
                                        shape.clip_rect.contains_rect(t.visual_bounding_rect()),
                                        "clipped {label} at {w}x{h} {curve:?}"
                                    );
                                }
                            }
                        }
                        assert_eq!(
                            glyphs,
                            if matches!(view, KeyView::Revealed(..)) {
                                sample.len()
                            } else {
                                0
                            }
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn export_modal_revealed_keeps_copy_and_done_separate() {
        for (w, h) in [(600., 440.), (920., 640.)] {
            let ctx = test_ui::context();
            let controller = ExportController::new("demo".into(), None);
            let view = KeyView::Revealed(&[b'Z'; 88], now().unwrap() + Duration::from_secs(60));
            let frame = |click| {
                let mut raw = test_ui::screen(w, h);
                if let Some(pos) = click {
                    test_ui::click(&mut raw, pos);
                }
                let mut cmd = None;
                let out = ctx.run(raw, |ctx| cmd = controller.modal_view(ctx, view));
                (out, cmd)
            };
            for _ in 0..4 {
                frame(None);
            }
            let out = frame(None).0;
            let copy = test_ui::text_rect(&out, "Copy Key");
            let done = test_ui::text_rect(&out, "Done");
            assert!(matches!(
                frame(Some(copy.center())).1,
                Some(Command::Authorize(Action::Copy))
            ));
            assert!(matches!(
                frame(Some(done.center())).1,
                Some(Command::Finish)
            ));
        }
    }

    #[test]
    fn export_modal_eye_hides_in_place_then_requests_fresh_authorization() {
        let ctx = test_ui::context();
        let controller = ExportController::new("demo".into(), None);
        let deadline = now().unwrap() + Duration::from_secs(60);
        for view in [KeyView::Revealed(&[b'Z'; 88], deadline), KeyView::Masked] {
            let frame = |pos: Option<egui::Pos2>| {
                let mut raw = test_ui::screen(600., 440.);
                if let Some(pos) = pos {
                    test_ui::click(&mut raw, pos);
                }
                let mut cmd = None;
                let out = ctx.run(raw, |ctx| cmd = controller.modal_view(ctx, view));
                (out, cmd)
            };
            for _ in 0..4 {
                frame(None);
            }
            let out = frame(None).0;
            let y = match view {
                KeyView::Revealed(..) => {
                    test_ui::text_rect(&out, "Z").center().y + LINE_HEIGHT / 2.
                }
                _ => {
                    test_ui::text_rect(&out, "••••  ••••  ••••  ••••")
                        .center()
                        .y
                }
            };
            let cmd = frame(Some(egui::pos2(473., y))).1;
            assert!(matches!(
                (view, cmd),
                (KeyView::Revealed(..), Some(Command::Hide))
                    | (KeyView::Masked, Some(Command::Authorize(Action::Show)))
            ));
        }
    }

    #[test]
    fn export_modal_keeps_actions_visible_and_routes_clicks_to_authentication() {
        for (w, h) in [(920., 640.), (600., 440.)] {
            for action in [Some(Action::Show), Some(Action::Copy), None] {
                let ctx = test_ui::context();
                let info = SignerSummary {
                    name: "demo".into(),
                    curve: Some(Curve::Ed25519),
                    address: Some("1".repeat(44)),
                    ..Default::default()
                };
                let controller = ExportController::new(info.name.clone(), Some(info));
                let frame = |click| {
                    let mut raw = test_ui::screen(w, h);
                    if let Some(pos) = click {
                        test_ui::click(&mut raw, pos);
                    }
                    let mut cmd = None;
                    let out = ctx.run(raw, |ctx| {
                        cmd = controller.modal(ctx);
                    });
                    (out, cmd)
                };
                for _ in 0..4 {
                    assert!(frame(None).1.is_none());
                }
                let (out, _) = frame(None);
                let title = out
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) if t.galley.text() == "Export Private Key" => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    (title.center().x - w / 2.).abs() < 3.,
                    "title {title:?} at {w}x{h}"
                );
                let copy = test_ui::text_rect(&out, "Copy Key");
                let cancel = test_ui::text_rect(&out, "Cancel");
                let mask = test_ui::text_rect(&out, "••••  ••••  ••••  ••••");
                for shape in &out.shapes {
                    if let egui::Shape::Text(t) = &shape.shape {
                        assert_ne!(t.galley.text(), "Verify Signer");
                        if matches!(t.galley.text(), "Copy Key" | "Cancel") {
                            assert!(
                                shape.clip_rect.contains_rect(egui::Rect::from_min_size(
                                    t.pos,
                                    t.galley.size()
                                )),
                                "clipped at {w}x{h}"
                            );
                        }
                    }
                }
                let pos = match action {
                    Some(Action::Show) => egui::pos2(w / 2. + 173., mask.center().y),
                    Some(Action::Copy) => copy.center(),
                    None => cancel.center(),
                };
                match (action, frame(Some(pos)).1) {
                    (None, Some(Command::Cancel)) => {}
                    (Some(expected), Some(Command::Authorize(actual))) => {
                        assert_eq!(expected, actual);
                    }
                    _ => panic!("wrong button at {w}x{h} for {action:?}"),
                }
            }
        }
    }
}
