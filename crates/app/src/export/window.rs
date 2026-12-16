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
    terminal: Option<Result<()>>,
    lock: Option<File>,
}

#[derive(Clone, Copy)]
enum Command {
    Authorize(Action),
    Deliver(Action),
    Cancel,
    Finish,
    Clear,
    Acknowledge,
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
            terminal: None,
            lock: None,
        }
    }

    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    fn verify(&mut self, ctx: &egui::Context, vault: &Vault) -> Result<()> {
        if self.lock.is_some() || !crate::lab::ENABLED {
            return Err(Error::Denied);
        }
        self.lock = Some(catalog::export_lock(&vault.group)?);
        self.native = Some(Native::start(self.id, ctx)?);
        let current = SignerCatalog::for_group(&vault.group)?.selection(&self.name)?;
        let reason = format!("Verify local signer · {}", self.name);
        let checked = vault.read_signer(&self.name, &AuthContext::new(&reason, false))?;
        let summary = checked.record.summary(&self.name, None)?;
        if let Some(previous) = &self.cached
            && previous.conflicts_with(&summary)
        {
            return Err(Error::Denied);
        }
        let target = Target::verify(&self.name, checked, current.as_ref())?;
        self.cached = Some(summary);
        self.flow = Some(Flow::new(self.id, target, now()?));
        Ok(())
    }

    fn authorize(&mut self, action: Action) -> Result<()> {
        if !crate::lab::ENABLED {
            return Err(Error::Denied);
        }
        let flow = self.flow.as_mut().ok_or(Error::Denied)?;
        let reason = flow.target.reason(action);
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

    fn advance(&mut self, input: &mut SecureInput, gate: &ClipboardGate) -> Result<()> {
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
            return Ok(());
        }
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
                input.set(true)?;
                self.epoch = native.epoch.get();
                flow.arm(native.guard(self.epoch, gate, input)?, true)?;
            }
            Phase::Ready(..) => {
                native.guard(self.epoch, gate, input)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn command(
        &mut self,
        cmd: Command,
        ctx: &egui::Context,
        vault: &Vault,
        gate: &ClipboardGate,
        input: &mut SecureInput,
    ) -> Result<()> {
        match cmd {
            Command::Authorize(action) => {
                self.verify(ctx, vault)?;
                self.authorize(action)
            }
            Command::Deliver(action) => self.deliver(action, vault, gate, input),
            Command::Cancel => Err(Error::Cancelled),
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
        if let Some(result) = self.terminal {
            // The previous pass painted a blank frame under the native cover.
            self.receiver = None;
            self.flow = None;
            self.native = None;
            self.lock = None;
            return Some(result);
        }
        if let Err(error) = self.advance(input, gate) {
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
            ctx.request_repaint();
            return None;
        }
        egui::CentralPanel::default().show(ctx, |_| {});
        let command = self.modal(ctx);
        if let Some(cmd) = command
            && let Err(error) = self.command(cmd, ctx, vault, gate, input)
        {
            self.stop(error);
        }
        None
    }

    fn modal(&self, ctx: &egui::Context) -> Option<Command> {
        let area = ctx.content_rect();
        let frame = egui::Frame::window(&ctx.style())
            .inner_margin(22)
            .corner_radius(16);
        let id = egui::Id::new(("export", self.id));
        egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_size(area.size()))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(55))
            .show(ctx, |ui| {
                ui.set_width((area.width() - 76.).clamp(280., 480.));
                ui.set_max_height((area.height() - 88.).max(160.));
                egui::ScrollArea::vertical()
                    .max_height((area.height() - 88.).max(160.))
                    .show(ui, |ui| self.draw(ui))
                    .inner
            })
            .inner
    }

    fn draw(&self, ui: &mut egui::Ui) -> Option<Command> {
        use crate::theme::{self, RowValue};
        let p = theme::palette(ui);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Export Private Key")
                    .font(theme::medium_font(20.))
                    .color(p.ink),
            );
        });
        ui.add_space(12.);
        theme::group(ui, |ui| {
            theme::field_row(ui, "Signer", RowValue::Text(&self.name), None);
            if let Some(info) = &self.cached {
                if let Some(curve) = info.curve {
                    theme::group_separator(ui);
                    theme::field_row(
                        ui,
                        "Curve",
                        RowValue::Text(match curve {
                            Curve::Ed25519 => "Ed25519",
                            Curve::Secp256k1 => "secp256k1",
                        }),
                        None,
                    );
                }
                if let Some(value) = info.address.as_ref().or(info.public_key.as_ref()) {
                    theme::group_separator(ui);
                    let label = if info.address.is_some() {
                        "Address"
                    } else {
                        "Public key"
                    };
                    theme::field_row(ui, label, RowValue::Mono(value), None);
                }
            }
        });
        ui.add_space(10.);
        if let Some(native) = &self.native {
            if let Some(lease) = native.lease.borrow().as_ref() {
                if lease.outcome == Err(Error::Unconfirmed) {
                    ui.colored_label(p.amber, "Clipboard cleanup failed. Copy harmless text and check your clipboard history.");
                    ui.add_space(12.);
                    let buttons = theme::button_bar(
                        ui,
                        None,
                        Some("Accept Risk and Exit"),
                        theme::Action::primary("Retry Cleanup"),
                    );
                    return if buttons.default {
                        Some(Command::Clear)
                    } else {
                        buttons.secondary.then_some(Command::Acknowledge)
                    };
                }
                ui.colored_label(p.emerald, "Private key copied");
                theme::hint(
                    ui,
                    "Paste into a trusted app on this Mac. Keep this window open until the clipboard clears.",
                );
                remaining(ui, lease.deadline, "Clearing clipboard in");
                return theme::button_bar(
                    ui,
                    None,
                    None,
                    theme::Action::primary("Finish and Clear"),
                )
                .default
                .then_some(Command::Finish);
            }
            if let Some((text, deadline)) = native.shown.borrow().as_ref() {
                theme::hint(ui, "Switching windows hides your private key.");
                egui::Frame::new()
                    .fill(p.soft)
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        paint(ui, text.bytes());
                    });
                remaining(ui, *deadline, "Hiding key in");
                return theme::button_bar(
                    ui,
                    None,
                    None,
                    theme::Action::primary("Finish and Hide"),
                )
                .default
                .then_some(Command::Finish);
            }
        }
        if !crate::lab::ENABLED {
            theme::hint(ui, "Private key export is unavailable in this build.");
            return theme::primary(ui, "Close")
                .clicked()
                .then_some(Command::Cancel);
        }
        ui.label(egui::RichText::new("Anyone with this key can access your funds.").color(p.amber));
        theme::hint(
            ui,
            "Use test keys only. Authenticate each time you show or copy the key.",
        );
        ui.add_space(8.);
        let pending = self.flow.as_ref();
        let mut show = false;
        egui::Frame::new()
            .fill(p.soft)
            .stroke(egui::Stroke::new(1.0_f32, p.field_border))
            .corner_radius(8)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("••••  ••••  ••••  ••••")
                            .size(17.)
                            .color(p.muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        show = ui.add_enabled_ui(pending.is_none(), eye).inner;
                    });
                });
            });
        ui.add_space(6.);
        if let Some(flow) = pending {
            if let Phase::Ready(action, _) = flow.phase {
                let format = match flow.target.curve {
                    Curve::Ed25519 => "Base58 · 32-byte seed and 32-byte public key",
                    Curve::Secp256k1 => "Hex · 32-byte private key with 0x prefix",
                };
                theme::hint(ui, format);
                if flow.target.curve == Curve::Secp256k1 {
                    theme::hint(
                        ui,
                        "A non-hardened child key and its parent extended public key can expose the entire subtree.",
                    );
                }
                remaining(ui, flow.deadline, "Confirm within");
                let buttons = ui
                    .push_id(("deliver", self.id), |ui| {
                        theme::backup_buttons(ui, None, action.label())
                    })
                    .inner;
                return if buttons.secondary {
                    Some(Command::Cancel)
                } else {
                    buttons.default.then_some(Command::Deliver(action))
                };
            }
            ui.spinner();
            theme::hint(ui, "Waiting for authentication…");
            return theme::secondary_compact(ui, "Cancel")
                .clicked()
                .then_some(Command::Cancel);
        }
        theme::hint(
            ui,
            "Hidden after 60 seconds. Copies replace the clipboard and clear after 30 seconds. Other apps may retain copies.",
        );
        ui.add_space(12.);
        let buttons = theme::backup_buttons(ui, None, Action::Copy.label());
        if buttons.secondary {
            Some(Command::Cancel)
        } else if show {
            Some(Command::Authorize(Action::Show))
        } else {
            buttons.default.then_some(Command::Authorize(Action::Copy))
        }
    }
}

fn eye(ui: &mut egui::Ui) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(32., 26.), egui::Sense::click());
    let label = Action::Show.label();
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
    crate::theme::focus_ring(ui, rect, response.has_focus());
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn remaining(ui: &mut egui::Ui, deadline: Duration, label: &str) {
    let left = deadline.saturating_sub(now().unwrap_or(Duration::MAX));
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() != 0);
    crate::theme::hint(ui, &format!("{label} {seconds} s"));
    ui.add_space(8.);
}

// Only public one-character strings enter the font cache. No Label, TextEdit,
// selection, accesskit value or single Galley ever receives the key.
fn paint(ui: &mut egui::Ui, bytes: &[u8]) {
    let color = ui.visuals().text_color();
    let alphabet: Vec<_> = (b'0'..=b'z')
        .map(|c| {
            ui.painter().layout_no_wrap(
                char::from(c).to_string(),
                egui::FontId::monospace((ui.available_width() / 22.).clamp(12., 18.)),
                color,
            )
        })
        .collect();
    let width = alphabet.iter().map(|g| g.size().x).fold(0., f32::max) + 1.;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width * 32., 4. * 30.), egui::Sense::hover());
    for (row, chunk) in bytes.chunks(32).enumerate() {
        for (col, &c) in chunk.iter().enumerate() {
            let pos = rect.min + egui::vec2(col as f32 * width, row as f32 * 30.);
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
                let copy = test_ui::text_rect(&out, "Copy Private Key");
                let cancel = test_ui::text_rect(&out, "Cancel");
                let mask = test_ui::text_rect(&out, "••••  ••••  ••••  ••••");
                for shape in &out.shapes {
                    if let egui::Shape::Text(t) = &shape.shape {
                        assert_ne!(t.galley.text(), "Verify Signer");
                        if matches!(t.galley.text(), "Copy Private Key" | "Cancel") {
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
                    Some(Action::Show) => egui::pos2(w / 2. + 216., mask.center().y),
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
