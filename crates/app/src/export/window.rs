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
    Verify,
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
        if self.lock.is_some()
            || ![Action::Show, Action::Copy]
                .into_iter()
                .any(Action::available)
        {
            return Err(Error::Denied);
        }
        self.lock = Some(catalog::export_lock(&vault.group)?);
        self.native = Some(Native::start(self.id, ctx)?);
        let current = SignerCatalog::for_group(&vault.group)?.selection(&self.name)?;
        let reason = format!("Verify local signer / 核验本地签名条目 · {}", self.name);
        let checked = vault.read_signer(&self.name, &AuthContext::new(&reason, false))?;
        if let Some(previous) = self.cached.take()
            && previous.conflicts_with(&checked.record.summary(&self.name, None)?)
        {
            return Err(Error::Denied);
        }
        let target = Target::verify(&self.name, checked, current.as_ref())?;
        self.flow = Some(Flow::new(self.id, target, now()?));
        Ok(())
    }

    fn authorize(&mut self, action: Action) -> Result<()> {
        if !action.available() {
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
        let text = flow.take(action, guard()?, action.available(), |target, context| {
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
            Command::Verify => self.verify(ctx, vault),
            Command::Authorize(action) => self.authorize(action),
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
        let command = egui::CentralPanel::default()
            .show(ctx, |ui| {
                ui.add_space(28.);
                egui::ScrollArea::vertical()
                    .show(ui, |ui| self.draw(ui))
                    .inner
            })
            .inner;
        if let Some(cmd) = command
            && let Err(error) = self.command(cmd, ctx, vault, gate, input)
        {
            self.stop(error);
        }
        None
    }

    fn draw(&self, ui: &mut egui::Ui) -> Option<Command> {
        ui.heading("Private key backup / 私钥备份");
        if crate::lab::ENABLED {
            ui.label("SIGNER LAB • Unfunded tests only. Only use disposable keys. 仅限无资产的一次性测试密钥。");
        }
        ui.label(&self.name);
        ui.add_space(8.);
        if let Some(native) = &self.native {
            if let Some(lease) = native.lease.borrow().as_ref() {
                if lease.outcome == Err(Error::Unconfirmed) {
                    ui.label("Cleanup could not be verified. Replace the clipboard with harmless text and check history. 无法确认清除。请用无敏感内容替换剪贴板并检查历史。");
                    if ui.button("Retry cleanup / 重试清除").clicked() {
                        return Some(Command::Clear);
                    }
                    if ui.button("Accept risk and exit / 知悉风险并退出").clicked() {
                        return Some(Command::Acknowledge);
                    }
                } else {
                    remaining(ui, lease.deadline);
                    ui.label("Keep this window open and paste into a trusted app on this Mac. Copying does not verify a backup. Check the full public key. 保持窗口打开，粘贴到本机可信应用。已复制不代表已备份，请核对完整公钥。");
                    if ui.button("Clear now / 立即清除").clicked() {
                        return Some(Command::Clear);
                    }
                    if ui.button("Finish and clear / 完成并清除").clicked() {
                        return Some(Command::Finish);
                    }
                }
                return None;
            }
            if let Some((text, deadline)) = native.shown.borrow().as_ref() {
                remaining(ui, *deadline);
                if ui.button("Finish and hide / 完成并清屏").clicked() {
                    return Some(Command::Finish);
                }
                paint(ui, text.bytes());
                return None;
            }
        }
        if let Some(flow) = &self.flow {
            remaining(ui, flow.deadline);
            match flow.phase {
                Phase::Confirm => {
                    confirmation(ui, &flow.target);
                    for action in [Action::Show, Action::Copy] {
                        if ui
                            .add_enabled(action.available(), egui::Button::new(action.label()))
                            .clicked()
                        {
                            return Some(Command::Authorize(action));
                        }
                    }
                }
                Phase::Ready(action, _) => {
                    confirmation(ui, &flow.target);
                    if ui
                        .push_id(("deliver", self.id), |ui| ui.button(action.label()))
                        .inner
                        .clicked()
                    {
                        return Some(Command::Deliver(action));
                    }
                }
                _ => {
                    ui.label("Waiting for system authentication / 正在等待系统认证");
                }
            }
        } else {
            ui.label("Authenticate separately for each action. You may see two prompts. 每次显示或复制都需重新认证，可能出现两次提示。");
            if [Action::Show, Action::Copy]
                .into_iter()
                .any(Action::available)
            {
                if ui.button("Verify signer / 核验条目").clicked() {
                    return Some(Command::Verify);
                }
            } else {
                ui.label(
                    "Export unavailable pending device verification / 尚未通过设备验证，暂不可导出",
                );
                if ui.button("Close / 关闭").clicked() {
                    return Some(Command::Verify);
                }
                return None;
            }
        }
        ui.button("Cancel / 取消")
            .clicked()
            .then_some(Command::Cancel)
    }
}

fn confirmation(ui: &mut egui::Ui, target: &Target) {
    ui.label(format!(
        "{} · {:?} · {}",
        target.name, target.identity.source, target.curve
    ));
    ui.monospace(wallet_crypto::encode_hex(&target.public));
    match target.curve {
        Curve::Ed25519 => {
            ui.label("Base58(seed32 ‖ public key32)");
        }
        Curve::Secp256k1 => {
            ui.label("0x + 64 lowercase hex digits. A non-hardened child private key plus its parent extended public key may expose the entire subtree. 非硬化子私钥与对应父扩展公钥可能危及整棵子树。");
        }
    }
    ui.label("Show for up to 60 s. Losing focus hides the key. 最多显示 60 秒，失焦清屏。");
    ui.label("Copying replaces the clipboard even if it later fails. Paste within 30 s. Other apps may retain the key. Cleanup may fail after sleep or a crash. 复制会替换剪贴板，失败也可能丢失原内容。请在 30 秒内粘贴。其他应用可能留存私钥，睡眠或崩溃可导致清除失败。");
}

fn remaining(ui: &mut egui::Ui, deadline: Duration) {
    let seconds = deadline
        .saturating_sub(now().unwrap_or(Duration::MAX))
        .as_secs_f64()
        .ceil();
    ui.label(format!("Remaining / 剩余 {seconds:.0} s"));
}

// Only public one-character strings enter the font cache. No Label, TextEdit,
// selection, accesskit value or single Galley ever receives the key.
fn paint(ui: &mut egui::Ui, bytes: &[u8]) {
    let color = ui.visuals().text_color();
    let alphabet: Vec<_> = (b'0'..=b'z')
        .map(|c| {
            ui.painter().layout_no_wrap(
                char::from(c).to_string(),
                egui::FontId::monospace(20.),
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
    let app = Standalone {
        vault,
        controller: ExportController::new(name, None),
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
        "Keylet Signer Lab",
        options,
        Box::new(move |cc| {
            crate::theme::configure(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|_| Error::Gui)?;
    outcome.get().unwrap_or(Err(Error::Cancelled))
}
