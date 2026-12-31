//! The user's choice survives a reconnect in this tab. Listener IDs, acks,
//! environment snapshots and queued terminal input never cross transports.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};

#[derive(Default, PartialEq)]
pub(super) enum InputLine {
    #[default]
    Clean,
    Editing,
    Submitted,
}

impl InputLine {
    pub(super) fn output(&mut self, data: &[u8], left_tui: bool) {
        if left_tui || (*self == Self::Submitted && data.contains(&b'\n')) {
            *self = Self::Clean;
        }
    }
}

#[derive(Default, PartialEq)]
enum Listener {
    #[default]
    Off,
    Opening,
    Bound(u16),
    Closing,
}

#[derive(Default, PartialEq)]
enum Environment {
    #[default]
    Original,
    Shared,
    Unknown,
}

// Suppress the echo of our fixed shell line only after a matching marker.
// Leave the whole stream visible on overflow/timeout. Never wait indefinitely
// or keep long-running remote output in a clipboard-like buffer.
const CAPTURE: usize = 64 * 1024;
struct Ack {
    enable: bool,
    ok: Vec<u8>,
    error: Vec<u8>,
    echo: Zeroizing<Vec<u8>>,
}

impl Ack {
    fn new(token: u64, enable: bool) -> Self {
        let marker = |s| format!("\x1b]777;TideProxy;{token};{s}\x07").into_bytes();
        Self {
            enable,
            ok: marker(if enable { "on" } else { "off" }),
            error: marker("error"),
            echo: Zeroizing::new(Vec::new()),
        }
    }

    fn push(&mut self, data: &[u8]) -> Option<(bool, usize)> {
        for (i, b) in data.iter().copied().enumerate() {
            if self.echo.len() == CAPTURE {
                return Some((false, i));
            }
            self.echo.push(b);
            if b == 7 {
                if self.echo.ends_with(&self.ok) {
                    return Some((true, i + 1));
                }
                if self.echo.ends_with(&self.error) {
                    return Some((false, i + 1));
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ManualProxy {
    local: u16,
    remote: Option<u16>,
    protocol: ProxyProtocol,
}

impl ManualProxy {
    fn parse(local: &str, remote: &str, protocol: ProxyProtocol) -> Result<Self, &'static str> {
        let port = |value: &str| {
            let value = value.trim();
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            value.parse::<u16>().ok().filter(|p| *p != 0)
        };
        let local = port(local).ok_or("Mac 代理端口请填写 1–65535 之间的整数")?;
        let remote = if remote.trim().is_empty() {
            None
        } else {
            Some(port(remote).ok_or("远端端口请填写 1–65535，或留空自动分配")?)
        };
        Ok(Self {
            local,
            remote,
            protocol,
        })
    }

    fn scheme(self) -> Option<&'static str> {
        match self.protocol {
            ProxyProtocol::Auto => None,
            ProxyProtocol::Http => Some("http"),
            ProxyProtocol::Socks5 => Some("socks5h"),
        }
    }
}

#[derive(Default)]
pub(super) struct Sharing {
    wanted: bool,
    manual: Option<ManualProxy>,
    pub(super) form: ShareForm,
    pub(super) form_error: &'static str,
    id: u64,
    token: u64,
    local: Option<(u16, &'static str)>,
    listener: Listener,
    env: Environment,
    ack: Option<Ack>,
    timer: Option<gpui::Task<()>>,
    status: String,
    warning: String,
}

impl Sharing {
    // A home-page edit belongs to the first login on this tab. Never
    // carry a listener, an enable request or shell state into a new login.
    pub(super) fn fresh_login(&mut self) {
        *self = Self {
            manual: self.manual,
            ..Default::default()
        };
    }

    fn requested_port(&self) -> u16 {
        self.manual.and_then(|cfg| cfg.remote).unwrap_or(0)
    }

    pub(super) fn detach(&mut self) {
        *self = Self {
            wanted: self.wanted,
            manual: self.manual,
            ..Default::default()
        };
        if self.wanted {
            self.status = "重新连接后恢复共享".into();
        }
    }

    pub(super) fn owns(&self, id: u64) -> bool {
        self.listener != Listener::Off && self.id == id
    }

    pub(super) fn remote_port(&self) -> Option<u16> {
        match self.listener {
            Listener::Bound(port) => Some(port),
            _ => None,
        }
    }

    pub(super) fn badge(&self) -> ShareBadge {
        if self.wanted {
            if self.env == Environment::Shared {
                ShareBadge::On
            } else {
                ShareBadge::Starting
            }
        } else if self.listener != Listener::Off
            || self.ack.is_some()
            || self.env == Environment::Shared
        {
            ShareBadge::Stopping
        } else if self.env == Environment::Unknown {
            ShareBadge::Recover
        } else {
            ShareBadge::Off
        }
    }

    pub(super) fn notice(&self) -> &str {
        if !self.warning.is_empty() {
            &self.warning
        } else {
            &self.status
        }
    }

    fn pending(&self) -> bool {
        if self.ack.is_some() {
            return false;
        }
        if self.wanted {
            self.local.is_some()
                && self.listener != Listener::Opening
                && self.env == Environment::Original
        } else {
            self.env == Environment::Shared
        }
    }
}

impl Tide {
    // Keep track of edits even when echo is delayed by the network. Terminal
    // query replies and resizes never count as user edits.
    pub(super) fn user_data(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) -> bool {
        if let Some(pipe) = self.pipe.as_mut() {
            pipe.input_line = if matches!(bytes.last(), Some(b'\r' | b'\n' | 3)) {
                InputLine::Submitted
            } else {
                InputLine::Editing
            };
        }
        self.send(Input::Data(bytes), cx)
    }

    pub(super) fn share_options(&mut self, cx: &mut Context<Self>) {
        if !self.live && self.pipe.is_some() {
            return;
        }
        // Open a draft. Closing without saving leaves the previous choice intact.
        let cfg = self.share.manual;
        self.share.form = ShareForm {
            manual: cfg.is_some(),
            protocol: cfg.map(|c| c.protocol).unwrap_or_default(),
        };
        self.share.form_error = "";
        for (index, port) in [(10, cfg.map(|c| c.local)), (11, cfg.and_then(|c| c.remote))] {
            let text = port.map(|p| p.to_string()).unwrap_or_default();
            self.fields[index].update(cx, |field, cx| field.set(text, cx));
        }
        self.show(Some(Panel::Share), cx);
    }

    pub(super) fn set_share_mode(&mut self, manual: bool) {
        self.share.form.manual = manual;
        self.share.form_error = "";
        self.focus_pending = true;
    }

    pub(super) fn save_share(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Share) || self.share.badge() != ShareBadge::Off {
            return;
        }
        let form = self.share.form;
        let manual = if form.manual {
            let local = self.fields[10].read(cx).value();
            let remote = self.fields[11].read(cx).value();
            match ManualProxy::parse(&local, &remote, form.protocol) {
                Ok(config) => Some(config),
                Err(msg) => {
                    self.share.form_error = msg;
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        self.share.manual = manual;
        self.share.form_error = "";
        self.share.warning.clear();
        self.show(None, cx);
        if enable && self.live {
            self.notice.clear();
            self.share.wanted = true;
            self.resume_proxy(cx);
        } else {
            self.notice = "代理配置已保存到当前标签，共享尚未开启".into();
        }
    }

    pub(super) fn edit_share(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Share) && self.share.badge() == ShareBadge::On {
            // Wait for both the listener shutdown and the shell restore before
            // exposing the editor. Do not restart sharing without a new click.
            self.disable_proxy(cx);
        }
    }

    pub(super) fn toggle_share(&mut self, cx: &mut Context<Self>) {
        if !self.front || (!self.live && !self.share.wanted) {
            return;
        }
        self.notice.clear();
        let panel = self.panel == Some(Panel::Share);
        match self.share.badge() {
            ShareBadge::Off => {
                if panel {
                    self.save_share(true, cx);
                    return;
                }
                self.share.wanted = true;
                self.resume_proxy(cx);
            }
            ShareBadge::Starting | ShareBadge::On => self.disable_proxy(cx),
            ShareBadge::Recover => {
                self.share.warning.clear();
                self.share.env = Environment::Shared;
                self.schedule_proxy(cx);
            }
            ShareBadge::Stopping => return,
        }
        if panel {
            self.show(None, cx);
        }
        cx.notify();
    }

    pub(super) fn resume_proxy(&mut self, cx: &mut Context<Self>) {
        if !self.live || !self.share.wanted {
            return;
        }
        self.forward_seq = self.forward_seq.wrapping_add(1);
        let id = self.forward_seq;
        let manual = self.share.manual;
        let local = manual.map(|cfg| cfg.local);
        let scheme = manual.and_then(ManualProxy::scheme);
        self.share = Sharing {
            wanted: true,
            manual,
            id,
            status: if manual.is_some() {
                "正在验证手动配置…"
            } else {
                "正在检测 Mac 本机代理…"
            }
            .into(),
            ..Default::default()
        };
        #[cfg(all(test, feature = "ui-tests"))]
        if let Some(probe) = cx.try_global::<TestProbe>() {
            let result = probe
                .0
                .map(|(port, detected)| (local.unwrap_or(port), scheme.unwrap_or(detected)));
            self.proxy_detected(id, result, cx);
            return;
        }
        let work = cx
            .background_executor()
            .spawn(async move { crate::local_proxy::detect(local, scheme) });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |t, cx| t.proxy_detected(id, result, cx));
        })
        .detach();
    }

    fn proxy_detected(
        &mut self,
        id: u64,
        result: Result<(u16, &'static str), &'static str>,
        cx: &mut Context<Self>,
    ) {
        if !self.live || !self.share.wanted || self.share.id != id {
            return;
        }
        match result {
            Err(e) => {
                self.share.wanted = false;
                self.share.warning = e.into();
                if self.front && self.panel.is_none() {
                    self.share_options(cx);
                    self.set_share_mode(true);
                }
            }
            Ok(local) => {
                self.share.local = Some(local);
                self.schedule_proxy(cx);
            }
        }
        cx.notify();
    }

    fn proxy_ready(&self, cx: &Context<Self>) -> bool {
        self.live
            && !self.files.pasting
            && !self.ime.read(cx).composing()
            && self.pipe.as_ref().is_some_and(|p| {
                p.input_line == InputLine::Clean
                    && p.pending_paste.is_none()
                    && p.terminal.shell_prompt()
            })
    }

    // Arm a single settling timer only for an empty prompt. No background
    // shell polling, process inspection or keystrokes sent to full-screen apps.
    pub(super) fn schedule_proxy(&mut self, cx: &mut Context<Self>) {
        if !self.share.pending() || !self.live {
            return;
        }
        self.share.timer = None;
        if !self.proxy_ready(cx) {
            if self.share.wanted && self.share.remote_port().is_some() {
                // The user started typing while the server allocated a port.
                // Do not leave a live listener waiting for another prompt.
                self.share.warning = "终端已开始输入，请在空白提示符下重新开启".into();
                self.disable_proxy(cx);
                return;
            }
            let text = if self.share.wanted {
                "等待空白 Bash / Zsh 提示符后共享"
            } else {
                "隧道已停，返回原 Shell 后恢复环境"
            };
            if self.share.status != text {
                self.share.status = text.into();
            }
            return;
        }
        let id = self.share.id;
        let timer = cx.background_executor().timer(Duration::from_millis(180));
        self.share.timer = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |t, cx| {
                if id == t.share.id && t.share.pending() {
                    if t.proxy_ready(cx) {
                        t.apply_proxy(cx);
                    } else {
                        t.schedule_proxy(cx);
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn apply_proxy(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.share;
        let id = state.id;
        let enable = state.wanted;
        let Some((local, scheme)) = state.local else {
            return;
        };
        if enable && state.listener == Listener::Off {
            let mut random = [0u8; 8];
            if SystemRandom::new().fill(&mut random).is_err() {
                state.wanted = false;
                state.warning = "无法初始化代理会话".into();
                return;
            }
            state.token = u64::from_le_bytes(random);
            if !self.pipe.as_ref().is_some_and(|p| {
                p.tx.try_send(Input::ShareProxy(id, local, state.requested_port()))
                    .is_ok()
            }) {
                state.wanted = false;
                state.warning = "连接忙，暂时无法开启代理".into();
                return;
            }
            state.listener = Listener::Opening;
            state.status = "正在申请远端回环端口…".into();
            return;
        }
        let target = if enable {
            let Some(port) = state.remote_port() else {
                return;
            };
            Some((port, scheme))
        } else {
            None
        };
        let cmd = crate::proxy_shell::command(state.token, target);
        if cmd.is_empty()
            || !self
                .pipe
                .as_ref()
                .is_some_and(|p| p.tx.try_send(Input::Data(cmd)).is_ok())
        {
            state.warning = "终端忙，无法更新代理环境".into();
            if enable {
                self.disable_proxy(cx);
            } else {
                self.share.env = Environment::Unknown;
            }
            return;
        }
        state.status = if enable {
            "正在设置代理环境…"
        } else {
            "正在恢复代理环境…"
        }
        .into();
        state.ack = Some(Ack::new(state.token, enable));
        let timer = cx.background_executor().timer(Duration::from_secs(8));
        state.timer = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |t, cx| {
                if t.share.id != id {
                    return;
                }
                if let Some(mut ack) = t.share.ack.take() {
                    if let Some(pipe) = &mut t.pipe {
                        for bytes in pipe.terminal.feed(&ack.echo) {
                            let _ = pipe.tx.try_send(Input::Data(bytes));
                        }
                        t.refresh_terminal_state(cx);
                    }
                    ack.echo.zeroize();
                    t.share.env = Environment::Unknown;
                    t.share.warning = "Shell 未确认，请返回原 Shell 重试恢复或断开重连".into();
                    t.disable_proxy(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn proxy_bound(&mut self, id: u64, port: u16, cx: &mut Context<Self>) {
        if self.share.id != id || self.share.listener != Listener::Opening {
            return;
        }
        self.share.listener = Listener::Bound(port);
        let requested = self.share.requested_port();
        if port == 0 || (requested != 0 && requested != port) {
            self.share.warning = "远端端口无效".into();
            self.disable_proxy(cx);
        }
    }

    fn disable_proxy(&mut self, cx: &mut Context<Self>) {
        self.share.wanted = false;
        if self.share.ack.is_none() {
            self.share.timer = None;
        }
        if matches!(self.share.listener, Listener::Opening | Listener::Bound(_)) {
            self.share.listener = Listener::Closing;
            self.share.status = "正在关闭本机代理共享…".into();
            if let Some(pipe) = &self.pipe {
                let cmd = Input::StopForward(self.share.id);
                if let Err(mpsc::error::TrySendError::Full(cmd)) = pipe.tx.try_send(cmd) {
                    // Keep the stop tied to this exact transport even under backpressure.
                    let tx = pipe.tx.clone();
                    cx.spawn(async move |_, _| {
                        let _ = tx.send(cmd).await;
                    })
                    .detach();
                }
            }
        } else if self.share.listener == Listener::Off {
            self.share.status.clear();
        }
        self.schedule_proxy(cx);
    }

    pub(super) fn proxy_stopped(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let fixed_port_failed = self.share.listener == Listener::Opening
            && self.share.requested_port() != 0
            && error.is_some();
        self.share.listener = Listener::Off;
        self.share.wanted = false;
        if let Some(error) = error {
            self.share.warning = error;
        }
        self.share.status.clear();
        self.schedule_proxy(cx);
        if fixed_port_failed && self.front && self.panel.is_none() && self.proxy_ready(cx) {
            self.share_options(cx);
        }
    }

    pub(super) fn proxy_output(
        &mut self,
        data: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Option<Vec<u8>> {
        let Some(ack) = self.share.ack.as_mut() else {
            return Some(data);
        };
        let (success, consumed) = ack.push(&data)?;
        self.share.timer = None;
        let mut ack = self.share.ack.take().unwrap();
        let rejected = ack.echo.ends_with(&ack.error);
        let mut visible = if success || rejected {
            // Preserve earlier lines arriving between the final prompt check
            // and the start of the shell echo (e.g. job completion notices).
            let prefix = format!("_tt{:x}_f()", self.share.token);
            let end = ack
                .echo
                .windows(prefix.len())
                .position(|w| w == prefix.as_bytes())
                .and_then(|i| ack.echo[..i].iter().rposition(|b| *b == b'\n'))
                .map_or(0, |i| i + 1);
            let mut bytes = ack.echo[..end].to_vec();
            bytes.extend_from_slice(b"\r\n");
            bytes
        } else {
            std::mem::take(&mut *ack.echo)
        };
        visible.extend_from_slice(&data[consumed..]);
        if success && ack.enable {
            self.share.env = Environment::Shared;
            if self.share.wanted
                && let (Some(port), Some((local, scheme))) =
                    (self.share.remote_port(), self.share.local)
            {
                self.share.status = format!(
                    "{} · 远端 127.0.0.1:{port} → Mac 127.0.0.1:{local}",
                    scheme.to_uppercase()
                );
            }
        } else if success {
            self.share.env = Environment::Original;
            self.share.status.clear();
        } else {
            self.share.env = if ack.enable && rejected {
                Environment::Original
            } else {
                Environment::Unknown
            };
            self.share.warning = "未能更新代理，请在原 Bash / Zsh 提示符重试".into();
            self.disable_proxy(cx);
        }
        Some(visible)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
pub(super) struct TestProbe(pub Result<(u16, &'static str), &'static str>);
#[cfg(all(test, feature = "ui-tests"))]
impl gpui::Global for TestProbe {}
