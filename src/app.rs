//! Each tab owns its input, terminal, SSH transport and cancellation.
//! Other tabs share saved host settings and pins, never live input or transport state.
use crate::{
    demo::{Demo, MINT},
    design::{self, Action as Act, *},
    field::{Commit, Field, Ime},
    motion::Spring,
    palette::color,
    protocol::{self, Auth, Event, Input, Profile, Recent, SavedHost, Trust},
    ssh,
    storage::Store,
    terminal::{Screen, Terminal, WheelMode},
};
use gpui::{
    AnyElement, Bounds, ClipboardItem, Context, CursorStyle, Entity, Focusable, FontWeight,
    KeyDownEvent, MouseButton, Render, ScrollEvent, Window, canvas, div, point, prelude::*, px,
    rgb, rgba, size, svg,
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use zeroize::{Zeroize, Zeroizing};

#[path = "file_actions.rs"]
mod file_actions;
#[path = "forward_actions.rs"]
mod forward_actions;
#[path = "selection.rs"]
mod selection;
use crate::files::{Browser, FileAction, Operation};
#[path = "preferences.rs"]
mod preferences;
#[path = "proxy_share.rs"]
mod proxy_share;
use preferences::{Fonts, Preferences};
#[path = "tab_drag.rs"]
mod tab_drag;
#[path = "tab_glow.rs"]
mod tab_glow;
#[path = "tab_menu.rs"]
mod tab_menu;
#[path = "title_bar.rs"]
mod title_bar;
#[path = "viewer.rs"]
mod viewer;
#[path = "workspace.rs"]
mod workspace;
use workspace::Command;
pub use workspace::Workspace;

struct Pipe {
    input_line: proxy_share::InputLine,
    terminal: Terminal,
    tx: mpsc::Sender<Input>,
    // Only this transport can consume the clipboard snapshot after confirmation.
    pending_paste: Option<PendingPaste>,
    _reader: gpui::Task<()>,
    // Only the originating session may fulfill its outstanding Finder drop.
    finder_reply: Option<tokio::sync::oneshot::Sender<bool>>,
    generation: u64,
}
struct PendingPaste {
    bytes: Zeroizing<Vec<u8>>,
    alternate: bool,
}
#[derive(Clone, Copy)]
enum AfterClose {
    Demo,
    Tab,
}
#[derive(Clone)]
pub enum Start {
    Welcome,
    PickHost,
    PickForwardHost,
    Manual,
    Recent(Recent),
    Saved(SavedHost),
}

pub struct Tide {
    id: u64,
    front: bool,
    header: Vec<TabInfo>,
    tab_strip: tab_drag::Strip,
    tab_menu: Option<tab_menu::Menu>,
    tab_title: Option<String>,
    title_bar: std::rc::Rc<title_bar::TitleBar>,
    picking_host: bool,
    session_name: String,
    files: Browser,
    media: viewer::Media,
    forwards: ForwardList,
    share: proxy_share::Sharing,
    forward_seq: u64,
    forward_after_login: bool,
    busy: bool,
    glow: tab_glow::TabLights,
    remember: bool,
    can_remember: bool,
    forgetting: Option<(Profile, String)>,
    forgetting_busy: bool,
    hosts: Vec<SavedHost>,
    page: usize,
    kind: FormKind,
    auth: Auth,
    name: String,
    before_quit: Option<Panel>,
    title_dirty: bool,
    next_focus: usize,
    born: Instant,
    drawer: Spring,
    sheet: Spring,
    expanded: bool,
    prefs: Preferences,
    section: Section,
    font_menu: bool,
    settings_from_hosts: bool,
    panel: Option<Panel>,
    fading: Option<Panel>,
    message: String,
    notice: String,
    focus_pending: bool,
    fields: Vec<Entity<Field>>,
    ime: Entity<Ime>,
    root: gpui::FocusHandle,
    demo: Demo,
    grid: (u16, u16),
    scroll_px: f32,
    scroll_mode: WheelMode,
    selecting: Option<selection::CellHit>,
    path_link: selection::PathLink,
    demo_selection: DemoSelection,
    store: Option<std::rc::Rc<Store>>,
    recent: Vec<Recent>,
    selected: Option<Profile>,
    // Keep only the endpoint, title and last failure between attempts. The
    // transport, terminal and any unsubmitted input belong to the old pipe.
    disconnected: Option<String>,
    algorithm: String,
    fingerprint: String,
    pipe: Option<Pipe>,
    generation: u64,
    live: bool,
    after: AfterClose,
}
impl Tide {
    fn new(
        start: Start,
        id: u64,
        store: Option<std::rc::Rc<Store>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = cx.global::<Preferences>().clone();
        let expanded = prefs.settings.sidebar;
        cx.observe_global::<Preferences>(Self::sync_preferences)
            .detach();
        let ime = cx.new(Ime::new);
        cx.subscribe(&ime, |this, _, ev: &Commit, cx| {
            if this.front
                && this.panel.is_none()
                && this.tab_menu.is_none()
                && this.disconnected.is_none()
            {
                this.type_text(&ev.0, cx);
            }
        })
        .detach();
        cx.observe(&ime, |_, _, cx| cx.notify()).detach();
        let fields = HINTS
            .iter()
            .enumerate()
            .map(|(i, h)| cx.new(|cx| Field::new(h, i == 4, cx)))
            .collect();
        let recent = store
            .as_ref()
            .and_then(|db| db.recent().ok())
            .unwrap_or_default();
        let notice = if store.is_none() {
            "本地数据库不可用，连接已暂停".into()
        } else {
            String::new()
        };
        let mut this = Self {
            id,
            front: false,
            header: vec![],
            tab_strip: Default::default(),
            tab_menu: None,
            tab_title: None,
            title_bar: Default::default(),
            picking_host: false,
            session_name: String::new(),
            files: Browser::default(),
            media: viewer::Media::default(),
            forwards: ForwardList::default(),
            share: proxy_share::Sharing::default(),
            forward_seq: 0,
            forward_after_login: false,
            busy: false,
            glow: Default::default(),
            remember: false,
            can_remember: false,
            forgetting: None,
            forgetting_busy: false,
            hosts: vec![],
            page: 0,
            kind: FormKind::Quick,
            auth: Auth::Password,
            name: String::new(),
            before_quit: None,
            title_dirty: true,
            next_focus: 0,
            born: Instant::now(),
            drawer: Spring::new(if expanded { 1. } else { 0. }, 0.34),
            sheet: Spring::new(0., 0.29),
            expanded,
            prefs,
            section: Section::General,
            font_menu: false,
            settings_from_hosts: false,
            panel: None,
            fading: None,
            message: String::new(),
            notice,
            focus_pending: true,
            fields,
            ime,
            root: cx.focus_handle(),
            demo: Demo::new(),
            grid: (94, 24),
            scroll_px: 0.,
            scroll_mode: WheelMode::History,
            selecting: None,
            path_link: selection::PathLink::default(),
            demo_selection: DemoSelection::default(),
            store,
            recent,
            selected: None,
            disconnected: None,
            algorithm: String::new(),
            fingerprint: String::new(),
            pipe: None,
            generation: 0,
            live: false,
            after: AfterClose::Demo,
        };
        cx.on_release(|t, cx| t.media.clear(cx)).detach();
        this.apply_colors(cx);
        this.begin(start, cx);
        this
    }
    fn info(&self) -> TabInfo {
        let (title, state) = if self.pipe.is_some()
            || self.disconnected.is_some()
            || self.panel == Some(Panel::Error)
        {
            let state = if self.live {
                TabState::Live
            } else if matches!(
                self.panel,
                Some(Panel::Password | Panel::Verify | Panel::Passphrase)
            ) {
                TabState::Waiting
            } else if self.pipe.is_some() {
                TabState::Connecting
            } else if self.disconnected.is_some() {
                TabState::Disconnected
            } else {
                TabState::Failed
            };
            (
                if self.session_name.is_empty() {
                    self.selected
                        .as_ref()
                        .map_or("连接失败", |p| p.host.as_str())
                } else {
                    self.session_name.as_str()
                },
                state,
            )
        } else if self.panel == Some(Panel::New) && !self.kind.save_only() {
            ("新建连接", TabState::Draft)
        } else if self.picking_host {
            ("选择主机", TabState::Draft)
        } else {
            ("主页", TabState::Demo)
        };
        // The override is presentation-only. Host records and SSH still use session_name.
        let mut info = TabInfo::new(
            self.id,
            self.tab_title.as_deref().unwrap_or(title).into(),
            state,
        );
        info.busy = self.live && self.busy;
        info
    }
    fn refresh_local(&mut self) {
        if let Some(db) = &self.store
            && let Ok(recent) = db.recent()
        {
            self.recent = recent;
        }
        if self.panel == Some(Panel::Hosts) {
            self.refresh_hosts();
        }
    }
    fn confirm_all(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if !matches!(self.panel, Some(Panel::Quit | Panel::CloseWindow)) {
            self.before_quit = self.panel.filter(|p| !matches!(p, Panel::Paste { .. }));
            self.show(Some(panel), cx);
        }
    }
    fn now(&self) -> f64 {
        self.born.elapsed().as_secs_f64()
    }
    fn show(&mut self, p: Option<Panel>, cx: &mut Context<Self>) {
        if let Some(pipe) = &mut self.pipe {
            pipe.pending_paste = None;
        }
        if self.media.viewing()
            && !matches!(p, Some(Panel::Preview | Panel::Quit | Panel::CloseWindow))
        {
            if self.files.previewing {
                self.files.cancel();
            }
            self.media.close(cx);
        }
        self.title_bar.cancel();
        self.tab_strip.cancel();
        self.tab_menu = None;
        self.scroll_px = 0.;
        self.selecting = None;
        self.path_link.reset();
        let t = self.now();
        if p.is_none() {
            self.fading = self
                .panel
                .filter(|panel| self.prefs.settings.motion && *panel != Panel::Preview)
        } else {
            self.fading = None
        }
        if p != Some(Panel::Settings) {
            self.font_menu = false;
        }
        self.panel = p;
        cx.emit(Command::Changed);
        self.sheet.go(
            if p.is_some() { 1. } else { 0. },
            t,
            !self.prefs.settings.motion || p == Some(Panel::Preview),
        );
        self.ime.update(cx, |ime, cx| ime.clear(cx));
        self.fields[4].update(cx, |field, cx| field.set(String::new(), cx));
        if p.is_none() {
            self.schedule_proxy(cx);
        }
        self.focus_pending = true;
        cx.notify()
    }
    fn confirm(&mut self, after: AfterClose, cx: &mut Context<Self>) {
        self.after = after;
        self.show(Some(Panel::End), cx);
    }
    fn begin(&mut self, start: Start, cx: &mut Context<Self>) {
        match start {
            Start::Welcome => {}
            Start::PickHost => {
                self.picking_host = true;
                self.host_list("", cx);
            }
            Start::PickForwardHost => {
                self.forward_after_login = true;
                self.picking_host = true;
                self.page = 0;
                self.host_list("连接后将打开端口转发，规则需手动启动", cx);
            }
            Start::Manual => self.form(FormKind::Quick, String::new(), None, cx),
            Start::Recent(p) => self.direct(p.profile, p.name, cx),
            Start::Saved(h) => self.direct(h.profile, h.name, cx),
        }
    }
    // A saved row is a connection request, not a request for an editable
    // password form. Never borrow credentials or a remember flag from a draft.
    fn direct(&mut self, p: Profile, name: String, cx: &mut Context<Self>) {
        self.auth = Auth::of(&p);
        self.remember = false;
        self.can_remember = false;
        self.forgetting = None;
        let profile = self.auth.profile(
            &p.host,
            &p.port.to_string(),
            &p.user,
            p.key_file.as_deref().unwrap_or_default(),
        );
        match profile {
            Ok(p) => self.connect(p, name, ssh::Login::default(), cx),
            Err(msg) => self.host_list(msg, cx),
        }
    }
    fn launch(&mut self, start: Start, force: bool, cx: &mut Context<Self>) {
        if !force && self.pipe.is_none() && self.disconnected.is_none() {
            self.begin(start, cx);
            return;
        }
        if self.panel == Some(Panel::Hosts) {
            self.show(None, cx);
        }
        if !force {
            cx.emit(Command::Open(start));
            return;
        }
        let opened = crate::open_workspace(cx, start);
        cx.spawn(async move |view, cx| {
            if opened.await.is_err() {
                let _ = view.update(cx, |this, cx| {
                    this.notice = "无法新建窗口，当前连接仍保留".into();
                    cx.notify()
                });
            }
        })
        .detach();
    }
    fn refresh_hosts(&mut self) {
        if let Some(hosts) = self.store.as_ref().and_then(|db| db.hosts().ok()) {
            self.hosts = hosts;
            self.page = self
                .page
                .min(self.hosts.len().saturating_sub(1) / PAGE_SIZE);
        } else {
            self.hosts.clear();
            self.message = "无法读取主机列表，请检查本地数据库".into();
        }
    }
    fn host_list(&mut self, feedback: &str, cx: &mut Context<Self>) {
        if let Some(db) = &self.store
            && let Ok(recent) = db.recent()
        {
            self.recent = recent;
        }
        self.message = feedback.into();
        self.refresh_hosts();
        self.show(Some(Panel::Hosts), cx);
    }
    fn form(
        &mut self,
        kind: FormKind,
        name: String,
        profile: Option<Profile>,
        cx: &mut Context<Self>,
    ) {
        self.remember = false;
        self.forgetting = None;
        self.auth = profile.as_ref().map(Auth::of).unwrap_or_default();
        self.kind = kind;
        self.name = name;
        self.next_focus = match (kind, self.auth) {
            (FormKind::Create | FormKind::Edit(_), _) => 5,
            _ => 0,
        };
        let vals = match profile {
            Some(p) => [
                p.host,
                p.port.to_string(),
                p.user,
                p.key_file.unwrap_or_default(),
            ],
            None => [String::new(), "22".into(), String::new(), String::new()],
        };
        for (field, val) in self.fields.iter().zip(vals) {
            field.update(cx, |f, cx| f.set(val, cx));
        }
        self.fields[5].update(cx, |f, cx| f.set(self.name.clone(), cx));
        self.message.clear();
        self.show(Some(Panel::New), cx);
    }
    fn read_profile(&mut self, cx: &mut Context<Self>) -> Option<Profile> {
        let v = |i: usize| self.fields[i].read(cx).value();
        match self.auth.profile(&v(0), &v(1), &v(2), &v(3)) {
            Ok(p) => Some(p),
            Err(msg) => {
                self.message = msg.into();
                cx.notify();
                None
            }
        }
    }
    fn save_host(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.read_profile(cx) else {
            return;
        };
        let name = self.fields[5].read(cx).value();
        if name.trim().chars().count() > 128 && name.trim() != profile.address() {
            self.message = "主机名称请控制在 128 个字符以内".into();
            cx.notify();
            return;
        }
        let id = match self.kind {
            FormKind::Edit(id) => Some(id),
            _ => None,
        };
        if self
            .store
            .as_ref()
            .and_then(|db| db.save_host(id, &name, &profile).ok())
            .is_none()
        {
            self.message = "保存失败，请检查数据库或重新打开主机列表".into();
            cx.notify();
            return;
        }
        if id.is_none() {
            self.page = 0;
        }
        if self.kind == FormKind::Quick && self.remember && self.auth == Auth::Password {
            self.dial(cx);
        } else {
            self.host_list("已保存主机", cx);
        }
    }
    fn ask_forget(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.read_profile(cx) else {
            return;
        };
        let Some(Some(pin)) = self.store.as_ref().and_then(|s| s.pin(&p).ok()) else {
            self.message = "此主机尚无已信任的指纹，无法匹配密码".into();
            cx.notify();
            return;
        };
        self.forgetting = Some((p, pin));
        self.message.clear();
        self.show(Some(Panel::ForgetPassword), cx);
    }
    fn forget_password(&mut self, cx: &mut Context<Self>) {
        const REMOVING: &str = "正在删除本机保存的密码…";
        if self.forgetting_busy {
            return;
        }
        let Some((p, pin)) = self.forgetting.take() else {
            return;
        };
        self.forgetting_busy = true;
        self.remember = false;
        self.message = REMOVING.into();
        self.show(Some(Panel::New), cx);
        let work = cx
            .background_executor()
            .spawn(async move { crate::vault::delete(&p, &pin) });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |t, cx| {
                t.forgetting_busy = false;
                if t.panel == Some(Panel::New) && t.message == REMOVING {
                    t.message = match result {
                        Ok(()) => "已删除本机保存的密码",
                        Err(e) => e,
                    }
                    .into();
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn dial(&mut self, cx: &mut Context<Self>) {
        if self.forgetting_busy || self.pipe.is_some() {
            return;
        }
        let Some(p) = self.read_profile(cx) else {
            return;
        };
        let password = if self.auth == Auth::Password {
            Some(Zeroizing::new(
                self.fields[4].update(cx, |field, cx| field.take(cx)),
            ))
        } else {
            None
        };
        let login = ssh::Login {
            password,
            remember: self.auth == Auth::Password && self.remember,
        };
        let name = self.fields[5].read(cx).value();
        self.connect(p, name, login, cx);
    }
    fn connect(
        &mut self,
        p: Profile,
        name: String,
        credentials: ssh::Login,
        cx: &mut Context<Self>,
    ) {
        if self.pipe.is_some() || self.forgetting_busy {
            return;
        }
        let Some(pin) = self.store.as_ref().and_then(|db| db.pin(&p).ok()) else {
            self.fail("无法读取已保存的指纹，已阻止连接。".into(), cx);
            return;
        };
        if self.disconnected.is_none() {
            self.share.fresh_login();
        } else if self.selected.as_ref() != Some(&p) {
            self.share = Default::default();
        }
        let name = name.trim();
        self.session_name =
            if !name.is_empty() && name != p.address() && !name.chars().any(char::is_control) {
                name.to_owned()
            } else {
                self.store
                    .as_ref()
                    .and_then(|db| db.alias(&p).ok().flatten())
                    .unwrap_or_else(|| p.host.clone())
            };
        let (tx, input) = mpsc::channel(256);
        let (events, rx) = mpsc::channel(128);
        let (cols, rows) = self.grid;
        self.title_dirty = true;
        self.selected = Some(p.clone());
        self.fingerprint.clear();
        self.algorithm.clear();
        self.notice.clear();
        self.message = "正在建立 SSH 连接".into();
        self.show(Some(Panel::Connecting), cx);
        #[cfg(all(test, feature = "ui-tests"))]
        if let Some(mock) = cx.try_global::<window_tests::Dials>() {
            mock.record(p, pin, credentials, input, events);
            self.attach(tx, rx, cx);
            return;
        }
        drop(ssh::start(p, cols, rows, pin, credentials, input, events));
        self.attach(tx, rx, cx);
    }
    fn attach(
        &mut self,
        tx: mpsc::Sender<Input>,
        mut rx: mpsc::Receiver<Event>,
        cx: &mut Context<Self>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let timer = cx.background_executor().clone();
        // A silent session costs no periodic GUI polling. Arm a single timer
        // only when a terminal synchronized-output sequence is incomplete.
        let reader = cx.spawn(async move |view, cx| {
            let mut deadline: Option<Instant> = None;
            loop {
                let first = if let Some(at) = deadline {
                    tokio::select! {
                        first=rx.recv()=>Some(first),
                        _=timer.timer(at.saturating_duration_since(Instant::now()))=>None,
                    }
                } else {
                    Some(rx.recv().await)
                };
                let Ok(Some(next)) = view.update(cx, |this, cx| {
                    if this.pipe.as_ref().map(|p| p.generation) != Some(generation) {
                        return None;
                    }
                    match first {
                        Some(None) => this.fail("网络任务已退出".into(), cx),
                        first => this.pump(first.flatten(), &mut rx, cx),
                    }
                    this.pipe.as_ref().map(|p| p.terminal.sync_deadline())
                }) else {
                    break;
                };
                deadline = next;
                if !rx.is_empty() {
                    // Leave room for keyboard events and other windows under heavy output.
                    timer.timer(Duration::from_millis(2)).await;
                }
            }
        });
        self.clear_selection();
        let mut terminal = Terminal::new(self.grid.0, self.grid.1);
        terminal.set_theme(self.prefs.settings.theme);
        self.pipe = Some(Pipe {
            input_line: Default::default(),
            terminal,
            tx,
            pending_paste: None,
            _reader: reader,
            finder_reply: None,
            generation,
        });
    }
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.share.detach();
        self.clear_selection();
        self.files.cancel();
        self.media.clear(cx);
        self.files = Browser::default();
        self.forwards = ForwardList::default();
        self.busy = false;
        if let Some(pipe) = self.pipe.take() {
            if self.panel == Some(Panel::Verify) {
                let _ = pipe.tx.try_send(Input::Trust(Trust::Reject));
            }
            let _ = pipe.tx.try_send(Input::Close);
        }
        self.title_dirty = true;
        self.live = false;
        self.scroll_px = 0.;
        self.fields[4].update(cx, |f, cx| f.set(String::new(), cx));
    }
    fn fail(&mut self, msg: String, cx: &mut Context<Self>) {
        let retry = self.live || self.disconnected.is_some();
        self.stop(cx);
        if !retry || self.selected.is_none() {
            self.message = msg;
            self.show(Some(Panel::Error), cx);
            return;
        }
        self.notice.clear();
        self.disconnected = Some(msg);
        // Keep independent dialogs open. Do not restore a stale transport
        // prompt when a window-wide confirmation is cancelled.
        let panel = match self.panel {
            Some(Panel::Quit | Panel::CloseWindow) => {
                self.before_quit = None;
                self.panel
            }
            Some(
                Panel::Hosts
                | Panel::Help
                | Panel::Settings
                | Panel::Remove(_)
                | Panel::ForgetPassword,
            ) => self.panel,
            Some(Panel::New) if self.kind.save_only() => self.panel,
            _ => None,
        };
        self.show(panel, cx);
        self.fading = None;
    }
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.front
            && self.panel.is_none()
            && self.pipe.is_none()
            && self.disconnected.is_some()
            && let Some(profile) = self.selected.clone()
        {
            // Never re-read editable form fields or replay a one-time password.
            // direct() validates the profile and reads the current host pin.
            self.direct(profile, self.session_name.clone(), cx);
        }
    }
    fn send(&mut self, input: Input, cx: &mut Context<Self>) -> bool {
        let unsent = match &self.pipe {
            Some(p) => match p.tx.try_send(input) {
                Ok(()) => return true,
                Err(e) => e.into_inner(),
            },
            None => input,
        };
        match unsent {
            Input::Secret(mut s, _) => s.zeroize(),
            Input::Data(mut b) => b.zeroize(),
            _ => {}
        }
        self.fail("会话已关闭或发送队列已满，请重新连接。".into(), cx);
        false
    }
    fn pump(
        &mut self,
        mut first: Option<Event>,
        rx: &mut mpsc::Receiver<Event>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut terminal_changed = false;
        let mut proxy_bound = false;
        let start = Instant::now();
        let mut received = 0;
        for _ in 0..32 {
            if changed && (received >= 128 * 1024 || start.elapsed() >= Duration::from_millis(2)) {
                break;
            }
            let Some(event) = first.take().or_else(|| rx.try_recv().ok()) else {
                break;
            };
            changed = true;
            match event {
                Event::Files(result) => {
                    let pasting = self.files.pasting;
                    self.file_event(result, cx);
                    // Completing an image paste can scroll the terminal and
                    // changes whether the shell is safe to update.
                    terminal_changed |= pasting != self.files.pasting;
                }
                Event::Forwarded(attempt) => self.forward_started(attempt),
                Event::ProxyForwarded(id, port) => {
                    self.proxy_bound(id, port, cx);
                    proxy_bound = true;
                }
                Event::ForwardStopped(id, error) if self.share.owns(id) => {
                    self.proxy_stopped(error, cx)
                }
                Event::ForwardStopped(attempt, error) => self.forward_stopped(attempt, error),
                Event::Status(s) => self.message = s,
                Event::HostKey {
                    algorithm,
                    fingerprint,
                } => {
                    self.algorithm = algorithm;
                    self.fingerprint = fingerprint;
                    self.show(Some(Panel::Verify), cx);
                }
                Event::Notice(msg) => self.notice = msg.into(),
                Event::Password {
                    key,
                    can_remember,
                    reason,
                } => {
                    self.can_remember = can_remember;
                    self.message = reason.into();
                    self.show(
                        Some(if key {
                            Panel::Passphrase
                        } else {
                            Panel::Password
                        }),
                        cx,
                    )
                }
                Event::Connected => {
                    terminal_changed = true;
                    self.live = true;
                    self.disconnected = None;
                    self.resume_proxy(cx);
                    if self.files.open {
                        self.file_request(Operation::List(".".into()));
                    }
                    self.picking_host = false;
                    if let (Some(store), Some(p)) = (&self.store, &self.selected) {
                        if store.remember(p, &self.session_name).is_err() {
                            self.notice = "最近连接未能保存".into()
                        }
                        if let Ok(profiles) = store.recent() {
                            self.recent = profiles
                        }
                    }
                    if self.forward_after_login {
                        self.open_forwards(cx);
                    } else {
                        self.show(None, cx);
                    }
                }
                Event::Data(bytes) => {
                    received += bytes.len();
                    let Some(bytes) = self.proxy_output(bytes, cx) else {
                        continue;
                    };
                    terminal_changed = true;
                    let Some(pipe) = &mut self.pipe else { return };
                    let was_alternate = pipe.terminal.alternate();
                    let replies = pipe.terminal.feed(&bytes);
                    pipe.input_line
                        .output(&bytes, was_alternate && !pipe.terminal.alternate());
                    for reply in replies {
                        if !self.send(Input::Data(reply), cx) {
                            return;
                        }
                    }
                }
                Event::Disconnected(reason) => {
                    self.fail(reason, cx);
                    return;
                }
            }
        }
        if let Some(pipe) = &mut self.pipe {
            let (flushed, replies) = pipe.terminal.flush_expired();
            changed |= flushed;
            terminal_changed |= flushed;
            for reply in replies {
                if !self.send(Input::Data(reply), cx) {
                    return;
                }
            }
        }
        // File progress and notices still repaint, but must not restart the
        // prompt settling timer or trigger another scan of unchanged output.
        if self.live && (terminal_changed || proxy_bound) {
            self.schedule_proxy(cx);
        }
        if terminal_changed && self.live {
            self.refresh_terminal_state(cx);
        }
        if changed && self.front {
            cx.notify();
        }
    }
    fn refresh_terminal_state(&mut self, cx: &mut Context<Self>) {
        self.collect_inline(cx);
        if let Some(pipe) = &self.pipe {
            let busy = pipe.terminal.codex_busy();
            if busy != self.busy {
                self.busy = busy;
                cx.emit(Command::Changed);
            }
        }
        if self.front {
            self.path_link.invalidate();
        }
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.panel {
            Some(Panel::Share) if self.share.badge() == ShareBadge::Off => {
                self.save_share(self.live, cx)
            }
            Some(Panel::Paste { .. }) => self.confirm_paste(cx),
            Some(Panel::Forwards) if self.live => {
                self.forward_action(ForwardAction::Save(false), cx)
            }
            Some(Panel::Forwards) => self.forward_action(ForwardAction::PickHost, cx),
            Some(Panel::FilePath) => self.go_to_directory(cx),
            Some(Panel::New) if self.kind.save_only() => self.save_host(cx),
            Some(Panel::New) => self.dial(cx),
            Some(Panel::Password | Panel::Passphrase) => {
                let secret = self.fields[4].update(cx, |f, cx| f.take(cx));
                if self.send(
                    Input::Secret(secret, self.remember && self.can_remember),
                    cx,
                ) {
                    self.message = "正在验证身份".into();
                    self.show(Some(Panel::Connecting), cx)
                }
            }
            Some(Panel::Error) if self.picking_host => self.host_list("", cx),
            Some(Panel::Settings) => self.leave_settings(cx),
            Some(Panel::Error | Panel::Help) => self.show(None, cx),
            _ => {}
        }
    }
    fn act(&mut self, a: Act, w: &mut Window, cx: &mut Context<Self>) {
        match a {
            Act::ShareOptions if self.panel.is_none() => self.share_options(cx),
            Act::ShareHosts if self.panel.is_none() && self.pipe.is_none() => {
                self.page = 0;
                self.host_list(
                    "连接主机后，点击侧栏「共享本机代理」右侧的开关即可开启。",
                    cx,
                );
            }
            Act::ManualShare(manual) if self.panel == Some(Panel::Share) => {
                self.set_share_mode(manual)
            }
            Act::ShareProtocol(protocol)
                if self.panel == Some(Panel::Share) && self.share.form.manual =>
            {
                self.share.form.protocol = protocol;
                self.share.form_error = "";
            }
            Act::SaveShare => self.save_share(false, cx),
            Act::EditShare => self.edit_share(cx),
            Act::ToggleShare if matches!(self.panel, None | Some(Panel::Share)) => {
                self.toggle_share(cx)
            }
            Act::Files(action) => self.file_action(action, w, cx),
            Act::Forward(action) => self.forward_action(action, cx),
            Act::Focus => w.focus(&self.ime.focus_handle(cx), cx),
            Act::Settings if matches!(self.panel, None | Some(Panel::Hosts)) => {
                self.open_settings(cx)
            }
            Act::Section(section) if self.panel == Some(Panel::Settings) => {
                self.section = section;
                self.font_menu = false;
            }
            Act::FontMenu if self.panel == Some(Panel::Settings) => {
                Fonts::load(cx);
                self.font_menu = !self.font_menu;
            }
            Act::Change(setting) if self.panel == Some(Panel::Settings) => {
                self.change_setting(setting, cx)
            }
            Act::Drawer => {
                self.expanded = !self.expanded;
                self.drawer.go(
                    if self.expanded { 1. } else { 0. },
                    self.now(),
                    !self.prefs.settings.motion,
                )
            }
            Act::NewTab => cx.emit(Command::Open(Start::PickHost)),
            Act::SelectTab(id) => cx.emit(Command::Select(id)),
            Act::CloseTab(id) => cx.emit(Command::Close(id)),
            Act::Reconnect => self.reconnect(cx),
            Act::CloseDisconnected
                if self.disconnected.is_some() && self.pipe.is_none() && self.panel.is_none() =>
            {
                cx.emit(Command::Close(self.id))
            }
            Act::Remember if self.auth == Auth::Password => self.remember = !self.remember,
            Act::ForgetPassword if self.auth == Auth::Password => self.ask_forget(cx),
            Act::ConfirmForget if self.panel == Some(Panel::ForgetPassword) => {
                self.forget_password(cx)
            }
            Act::New => self.launch(Start::Manual, false, cx),
            Act::NewWindow => self.launch(Start::PickHost, true, cx),
            Act::Recent(i) => {
                if let Some(p) = self.recent.get(i).cloned() {
                    self.launch(Start::Recent(p), false, cx);
                }
            }
            Act::Demo | Act::Disconnect => {
                if self.live {
                    self.confirm(AfterClose::Demo, cx);
                } else if self.pipe.is_none() {
                    self.demo = Demo::new();
                    self.notice.clear();
                    self.focus_pending = true;
                }
            }
            Act::Hosts => {
                self.page = 0;
                self.host_list("", cx);
            }
            Act::Page(n) if self.panel == Some(Panel::Hosts) => {
                self.page = n.min(self.hosts.len().saturating_sub(1) / PAGE_SIZE);
            }
            Act::AddHost => self.form(FormKind::Create, String::new(), None, cx),
            Act::Choose(auth) if self.panel == Some(Panel::New) && self.auth != auth => {
                self.auth = auth;
                self.remember = false;
                self.fields[4].update(cx, |f, cx| f.set(String::new(), cx));
                self.message.clear();
                self.next_focus = *self.kind.inputs(auth).last().unwrap();
                self.focus_pending = true;
            }
            Act::ConnectHost(id) | Act::EditHost(id) | Act::RemoveHost(id)
                if self.panel == Some(Panel::Hosts) =>
            {
                let Some(h) = self.hosts.iter().find(|h| h.id == id).cloned() else {
                    self.host_list("主机记录已变化，请重新选择", cx);
                    return;
                };
                match a {
                    Act::ConnectHost(_) => self.launch(Start::Saved(h), false, cx),
                    Act::EditHost(_) => self.form(FormKind::Edit(id), h.name, Some(h.profile), cx),
                    _ => {
                        self.name = h.name;
                        self.message.clear();
                        self.show(Some(Panel::Remove(id)), cx);
                    }
                }
            }
            Act::ConfirmRemove => {
                if let Some(Panel::Remove(id)) = self.panel {
                    let ok = self
                        .store
                        .as_ref()
                        .and_then(|db| db.remove_host(id).ok())
                        .is_some();
                    self.host_list(
                        if ok {
                            "已删除主机，原有指纹与正在运行的会话均保留"
                        } else {
                            "删除失败，主机可能已在其他窗口移除"
                        },
                        cx,
                    );
                }
            }
            Act::SaveHost if self.panel == Some(Panel::New) => self.save_host(cx),
            Act::End if self.panel == Some(Panel::Quit) => cx.quit(),
            Act::End if self.panel == Some(Panel::CloseWindow) => w.remove_window(),
            Act::End if self.panel == Some(Panel::End) => match self.after {
                AfterClose::Tab => cx.emit(Command::Remove),
                AfterClose::Demo => {
                    self.stop(cx);
                    self.share = Default::default();
                    self.show(None, cx)
                }
            },
            Act::Forget(i) => {
                if let (Some(store), Some(p)) = (&self.store, self.recent.get(i)) {
                    if store.forget(&p.profile).is_ok() {
                        self.recent.remove(i);
                        self.notice = "已清除记录，保留主机指纹".into()
                    } else {
                        self.notice = "无法删除记录".into()
                    }
                }
            }
            Act::Help => self.show(Some(Panel::Help), cx),
            Act::Copy => {
                let mut content = if let Some(pipe) = self.pipe.as_ref().filter(|_| self.live) {
                    pipe.terminal.visible_text()
                } else {
                    self.demo
                        .buffer
                        .iter()
                        .chain(std::iter::once(&self.demo.prompt()))
                        .map(|line| line.0.iter().map(|(_, s)| s.as_str()).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                content.truncate(content.trim_end().len());
                cx.write_to_clipboard(ClipboardItem::new_string(content));
                self.notice = "已复制终端文本".into()
            }
            Act::Cancel => match self.panel {
                Some(Panel::Settings) if self.font_menu => self.font_menu = false,
                Some(Panel::Settings) => self.leave_settings(cx),
                Some(Panel::ForgetPassword) => {
                    self.forgetting = None;
                    self.show(Some(Panel::New), cx);
                }
                Some(Panel::Quit | Panel::CloseWindow) => {
                    let old = self.before_quit.take();
                    self.show(old, cx);
                }
                Some(Panel::Remove(_)) => self.host_list("", cx),
                Some(Panel::Hosts) if self.forward_after_login => {
                    self.picking_host = false;
                    self.open_forwards(cx);
                }
                Some(Panel::Hosts) if self.picking_host && self.header.len() > 1 => {
                    cx.emit(Command::Remove)
                }
                Some(Panel::Hosts) => {
                    if !self.live {
                        self.files.open = false;
                    }
                    self.picking_host = false;
                    self.show(None, cx);
                }
                Some(Panel::New) if self.picking_host || self.kind != FormKind::Quick => {
                    self.host_list("", cx)
                }
                Some(
                    Panel::Connecting
                    | Panel::Verify
                    | Panel::Password
                    | Panel::Passphrase
                    | Panel::Error,
                ) if self.picking_host => {
                    self.stop(cx);
                    self.host_list("", cx)
                }
                _ => {
                    if !self.live && self.pipe.is_some() {
                        self.stop(cx)
                    }
                    self.show(None, cx)
                }
            },
            Act::Submit => self.submit(cx),
            Act::Once | Act::Save if self.panel == Some(Panel::Verify) => {
                let trust = if a == Act::Save {
                    if !matches!((&self.store,&self.selected),(Some(s),Some(p)) if s.trust(p,&self.fingerprint).is_ok())
                    {
                        self.fail("无法保存指纹，已取消连接。".into(), cx);
                        return;
                    }
                    Trust::Save
                } else {
                    // Another window may have pinned this address since the prompt opened.
                    let pin = self
                        .store
                        .as_ref()
                        .zip(self.selected.as_ref())
                        .and_then(|(db, p)| db.pin(p).ok());
                    if !matches!(pin, Some(None))
                        && !matches!(pin,Some(Some(ref known)) if known==&self.fingerprint)
                    {
                        self.fail("主机指纹已变化或无法读取，已取消连接。".into(), cx);
                        return;
                    }
                    Trust::Once
                };
                if self.send(Input::Trust(trust), cx) {
                    self.message = "正在建立安全通道".into();
                    self.show(Some(Panel::Connecting), cx)
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn type_text(&mut self, s: &str, cx: &mut Context<Self>) {
        // Only committed text comes here. Control keys have a separate byte path.
        if s.is_empty() || s.chars().any(char::is_control) {
            return;
        }
        self.clear_selection();
        self.notice.clear();
        if let Some(pipe) = self.pipe.as_mut().filter(|_| self.live) {
            pipe.terminal.bottom();
            self.user_data(s.as_bytes().to_vec(), cx);
        } else {
            self.demo.write(s)
        }
        cx.notify();
    }
    fn paste(&mut self, allow_image: bool, cx: &mut Context<Self>) {
        let Some(mut item) = cx.read_from_clipboard() else {
            return;
        };
        // Only an explicit paste of raw image data in a terminal is an
        // upload. Never follow clipboard file URLs or upload in form fields.
        if matches!(item.entries.as_slice(), [gpui::ClipboardEntry::Image(_)]) {
            if !allow_image {
                self.notice = "粘贴截图请按 ⌘V".into();
            } else if let Some(gpui::ClipboardEntry::Image(image)) = item.entries.pop() {
                self.clear_selection();
                self.paste_image(image.bytes);
            }
            cx.notify();
            return;
        }
        let Some(text) = item.text().filter(|s| !s.is_empty()) else {
            return;
        };
        let text = Zeroizing::new(text);
        if !self.live {
            match protocol::normalized_paste(&text).and_then(|s| self.demo.paste(&s)) {
                Ok(()) => {
                    self.clear_selection();
                    self.notice.clear();
                }
                Err(msg) => self.notice = msg.into(),
            }
        } else if let Some(pipe) = &self.pipe {
            let bracketed = pipe.terminal.bracketed_paste();
            let alternate = pipe.terminal.alternate();
            match protocol::paste_bytes(&text, bracketed) {
                Err(msg) => self.notice = msg.into(),
                Ok(bytes) if !bracketed && bytes.contains(&b'\r') => {
                    // A plain PTY can treat each CR as Enter. Never send a
                    // prefix while waiting, or re-read a changed clipboard.
                    let trailing = bytes.ends_with(b"\r");
                    let lines =
                        bytes.iter().filter(|&&b| b == b'\r').count() + usize::from(!trailing);
                    self.show(Some(Panel::Paste { lines, trailing }), cx);
                    if let Some(pipe) = &mut self.pipe {
                        pipe.pending_paste = Some(PendingPaste {
                            bytes: Zeroizing::new(bytes),
                            alternate,
                        });
                    }
                }
                Ok(bytes) => self.send_paste(bytes, cx),
            }
        }
        cx.notify()
    }

    fn confirm_paste(&mut self, cx: &mut Context<Self>) {
        let pending = self.pipe.as_mut().and_then(|pipe| {
            pipe.pending_paste.take().filter(|p| {
                self.front
                    && self.live
                    && !pipe.terminal.bracketed_paste()
                    && pipe.terminal.alternate() == p.alternate
            })
        });
        self.show(None, cx);
        if let Some(mut pending) = pending {
            self.send_paste(std::mem::take(&mut *pending.bytes), cx);
        } else {
            self.notice = "终端状态已变化，请重新粘贴".into();
        }
    }

    fn send_paste(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.notice.clear();
        self.clear_selection();
        if let Some(pipe) = &mut self.pipe {
            pipe.terminal.bottom();
        }
        // A single queue entry keeps embedded newlines and subsequent keys ordered.
        self.user_data(bytes, cx);
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.tab_menu.is_some() {
            self.tab_menu_key(e, w, cx);
            return;
        }
        let k = e.keystroke.key.as_str();
        let m = &e.keystroke.modifiers;
        if self.ime.read(cx).composing()
            || self
                .fields
                .iter()
                .any(|f| f.focus_handle(cx).is_focused(w) && f.read(cx).composing())
        {
            return;
        }
        if !self.front {
            return;
        }
        let modal_lock = matches!(self.panel, Some(Panel::Quit | Panel::CloseWindow));
        if m.platform && !m.shift && matches!(k, "," | "comma") {
            if self.panel == Some(Panel::Settings) {
                self.leave_settings(cx);
            } else if self.panel.is_none() || self.panel == Some(Panel::Hosts) {
                self.open_settings(cx);
            }
        } else if !modal_lock && m.platform && k == "n" && m.shift {
            self.act(Act::NewWindow, w, cx);
        } else if !modal_lock && m.platform && k == "t" {
            self.act(Act::NewTab, w, cx);
        } else if !modal_lock && m.platform && k == "n" && self.panel.is_some() {
            if self.panel == Some(Panel::Hosts) {
                self.act(Act::New, w, cx);
            } else {
                cx.emit(Command::Open(Start::Manual));
            }
        } else if !modal_lock
            && m.platform
            && matches!(k, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        {
            let n = usize::from(k.as_bytes()[0] - b'1');
            let target = if n == 8 {
                self.header.last()
            } else {
                self.header.get(n)
            };
            if let Some(t) = target {
                cx.emit(Command::Select(t.id));
            }
        } else if !modal_lock
            && ((m.control && k == "tab")
                || (m.platform && m.shift && matches!(k, "[" | "]" | "{" | "}")))
        {
            let backwards = if k == "tab" {
                m.shift
            } else {
                matches!(k, "[" | "{")
            };
            let len = self.header.len();
            if let Some(index) = self.header.iter().position(|t| t.id == self.id) {
                let i = (index + if backwards { len - 1 } else { 1 }) % len;
                cx.emit(Command::Select(self.header[i].id));
            }
        } else if m.platform && k == "q" {
            if !modal_lock {
                if self.header.len() > 1 || cx.windows().len() > 1 {
                    self.confirm_all(Panel::Quit, cx);
                } else {
                    cx.emit(Command::Close(self.id));
                }
            }
        } else if self.panel == Some(Panel::Preview) {
            self.viewer_key(k, m.platform, cx);
        } else if !modal_lock && m.platform && k == "w" {
            cx.emit(Command::Close(self.id));
        } else if let Some(panel) = self.panel {
            match k {
                "k" if m.platform && panel == Panel::New && self.kind == FormKind::Quick => {
                    self.act(Act::Hosts, w, cx)
                }
                "escape" => self.act(Act::Cancel, w, cx),
                "tab" | "left" | "right" if panel == Panel::Settings => {
                    let appearance =
                        k == "right" || (k == "tab" && self.section == Section::General);
                    self.act(
                        Act::Section(if appearance {
                            Section::Appearance
                        } else {
                            Section::General
                        }),
                        w,
                        cx,
                    );
                }
                "enter" | "return" if panel == Panel::Settings && self.font_menu => {
                    self.act(Act::FontMenu, w, cx)
                }
                "enter" | "return" if matches!(panel, Panel::Paste { .. }) && !m.platform => {}
                "enter" | "return" => self.submit(cx),
                "tab"
                    if panel == Panel::Share
                        && self.share.badge() == ShareBadge::Off
                        && self.share.form.manual =>
                {
                    let next = if self.fields[10].focus_handle(cx).is_focused(w) {
                        11
                    } else {
                        10
                    };
                    w.focus(&self.fields[next].focus_handle(cx), cx);
                }
                "tab" if panel == Panel::Forwards && self.live => {
                    let order = if self.forwards.proxy() {
                        &[7usize][..]
                    } else {
                        &[7, 8, 9][..]
                    };
                    let index = order
                        .iter()
                        .position(|&n| self.fields[n].focus_handle(cx).is_focused(w))
                        .unwrap_or(0);
                    self.next_focus =
                        order[(index + if m.shift { order.len() - 1 } else { 1 }) % order.len()];
                    w.focus(&self.fields[self.next_focus].focus_handle(cx), cx);
                }
                "tab" if panel == Panel::New => {
                    let order = self.kind.inputs(self.auth);
                    let i = order
                        .iter()
                        .position(|&n| self.fields[n].focus_handle(cx).is_focused(w))
                        .unwrap_or(0);
                    let next = (i + if m.shift { order.len() - 1 } else { 1 }) % order.len();
                    w.focus(&self.fields[order[next]].focus_handle(cx), cx)
                }
                "left" if panel == Panel::Hosts && self.page > 0 => {
                    self.act(Act::Page(self.page - 1), w, cx)
                }
                "right" if panel == Panel::Hosts => self.act(Act::Page(self.page + 1), w, cx),
                _ => return,
            }
        } else if self.disconnected.is_some() && !m.platform {
            if matches!(k, "enter" | "return") && !e.is_held && !m.shift && !m.control && !m.alt {
                self.reconnect(cx);
            }
        } else if self.files.pasting && !m.platform && matches!(k, "enter" | "return" | "escape") {
            if k == "escape" {
                self.files.cancel();
                self.notice = "正在取消图片上传…".into();
            } else {
                self.notice = "请等图片粘贴完成后再发送".into();
            }
            cx.notify();
        } else if m.platform {
            match (k, m.shift) {
                ("o" | "f" | "c" | "v", _) if self.disconnected.is_some() => {}
                ("o", false) => self.open_preview_path(cx),
                ("n", _) => self.act(Act::New, w, cx),
                ("k", _) => self.act(Act::Hosts, w, cx),
                ("p", true) => self.act(Act::Forward(ForwardAction::Open), w, cx),
                ("b", _) => self.act(Act::Drawer, w, cx),
                ("f", true) => self.act(Act::Files(FileAction::Toggle), w, cx),
                ("/", _) => self.act(Act::Help, w, cx),
                ("c", true) => self.act(Act::Copy, w, cx),
                ("c", false) => self.copy_selection(cx),
                ("v", _) => self.paste(true, cx),
                _ => return,
            }
        } else if let Some(bytes) = protocol::special_key(
            k,
            protocol::KeyModifiers {
                shift: m.shift,
                alt: m.alt,
                ctrl: m.control,
            },
            self.pipe.as_ref().is_some_and(|p| p.terminal.app_cursor()),
        ) {
            self.clear_selection();
            self.notice.clear();
            if let Some(pipe) = self.pipe.as_mut().filter(|_| self.live) {
                pipe.terminal.bottom();
                self.user_data(bytes, cx);
            } else {
                self.demo.key(k, m.control)
            }
            cx.notify()
        } else {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
    }
    fn layout(&self, w: &Window, time: f64) -> Layout {
        let size = w.viewport_size();
        Layout::new(
            f32::from(size.width),
            f32::from(size.height),
            self.drawer.value(time),
        )
        .configured(self.prefs.settings, self.prefs.cw)
        .with_files(self.live && self.files.open)
    }
    fn scroll(&mut self, e: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_pointer(cx) {
            return;
        }
        let l = self.layout(w, self.now());
        if !l
            .terminal_bounds()
            .contains(e.position.x.into(), e.position.y.into())
        {
            return;
        }
        let local_only = e.modifiers.shift || self.selecting.is_some();
        let mode = self
            .pipe
            .as_ref()
            .filter(|_| self.live)
            .map_or(WheelMode::History, |p| p.terminal.wheel_mode(local_only));
        let delta = f32::from(e.delta.pixel_delta(px(l.lh)).y);
        if mode != self.scroll_mode
            || e.touch_phase == gpui::TouchPhase::Started
            || delta * self.scroll_px < 0.
        {
            self.scroll_mode = mode;
            self.scroll_px = 0.;
        }
        if e.touch_phase == gpui::TouchPhase::Cancelled || mode == WheelMode::Ignore {
            self.scroll_px = 0.;
            return;
        }
        self.scroll_px += delta;
        let count = (self.scroll_px / l.lh) as i32;
        if count == 0 {
            return;
        }
        self.scroll_px %= l.lh;
        if let Some(pipe) = self.pipe.as_mut().filter(|_| self.live) {
            if mode != WheelMode::History {
                // Coalesce a fling into one packet and leave space for typing,
                // resize and disconnect. Congestion may drop wheel input only.
                let hit = selection::CellHit::at(l, e.position);
                if pipe.tx.capacity() > (pipe.tx.max_capacity() / 8).max(1)
                    && let Some(bytes) = mode.encode(
                        count,
                        hit.col,
                        hit.row,
                        e.modifiers.alt,
                        e.modifiers.control,
                    )
                {
                    let _ = pipe.tx.try_send(Input::Data(bytes));
                }
                // The remote program decides whether a redraw is needed.
                return;
            }
            pipe.terminal.scroll(count);
            self.path_link.invalidate();
            if let Some(hit) = self.selecting {
                pipe.terminal.extend_selection(hit.col, hit.row, hit.right);
            }
        } else {
            self.clear_selection();
            self.demo.offset = (self.demo.offset as i32)
                .saturating_add(count)
                .clamp(0, design::demo_scroll_limit(l, &self.demo) as i32)
                as usize
        }
        cx.notify()
    }
    fn content(&self, s: &mut Scene, l: Layout) -> Option<Screen> {
        if let Some(reason) = &self.disconnected {
            if self.pipe.is_none()
                && let Some(profile) = &self.selected
            {
                let title = if self.session_name.is_empty() {
                    &profile.host
                } else {
                    &self.session_name
                };
                design::reconnect(s, l, title, &profile.address(), reason);
            }
            return None;
        }
        let Some(pipe) = self.pipe.as_ref().filter(|_| self.live) else {
            design::welcome_selected(s, l, &self.demo, &self.demo_selection);
            return None;
        };
        let screen = pipe.terminal.screen();
        self.path_link.paint(s, l);
        if let Some((col, row)) = screen.cursor {
            let r = rect(
                l.ox + col as f32 * l.cw,
                l.oy + row as f32 * l.lh + 2.,
                l.cw,
                l.lh - 4.,
            );
            s.block(rect(r.x, r.y, 2., r.h), 0., MINT);
            s.cursor = Some(r)
        }
        Some(screen)
    }

    // The terminal already has a fixed cell layout. Paint it in one clipped
    // layer instead of building a separate flex element for each glyph.
    // Cursor, path hover, IME and inline previews still sit above this layer.
    fn terminal_layer(&self, screen: Screen, l: Layout) -> impl IntoElement + use<> {
        let font = self.prefs.font.clone();
        let font_size = px(f32::from(l.settings.size));
        let base = color(l.settings.theme, BASE);
        canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                let height = w.pixel_snap(px(l.lh));
                // Wide and combining glyphs are positioned individually. Reuse
                // their shaped lines only within this paint (one font and size).
                // Keep long ASCII runs and large clusters out of the cache.
                let mut glyphs = std::collections::HashMap::<_, Box<gpui::ShapedLine>>::new();
                for (row, runs) in screen.lines.into_iter().enumerate() {
                    let y = bounds.top() + w.pixel_snap(px(row as f32 * l.lh));
                    if y >= bounds.bottom() {
                        break;
                    }
                    for run in runs {
                        let x = bounds.left() + w.pixel_snap(px(run.col as f32 * l.cw));
                        if x >= bounds.right() {
                            break;
                        }
                        let origin = point(x, y);
                        if run.bg != base {
                            let right = bounds.left()
                                + w.pixel_snap(px((run.col + run.cells) as f32 * l.cw));
                            w.paint_quad(gpui::fill(
                                Bounds::from_corners(origin, point(right, y + height)),
                                rgb(run.bg),
                            ));
                        }
                        if run.text.bytes().all(|b| b == b' ') {
                            continue;
                        }
                        let key = (run.text.len() != run.cells && run.text.len() <= 23)
                            .then(|| (run.text.clone(), run.fg, run.bold));
                        if let Some(line) = key.as_ref().and_then(|k| glyphs.get(k)) {
                            let _ = line.paint(origin, height, gpui::TextAlign::Left, None, w, cx);
                            continue;
                        }
                        let mut face = font.clone();
                        face.weight = if run.bold {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        };
                        let style = gpui::TextRun {
                            len: run.text.len(),
                            font: face,
                            color: rgb(run.fg).into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = w
                            .text_system()
                            .shape_line(run.text, font_size, &[style], None);
                        let _ = line.paint(origin, height, gpui::TextAlign::Left, None, w, cx);
                        if glyphs.len() < 64
                            && let Some(key) = key
                        {
                            glyphs.insert(key, Box::new(line));
                        }
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }
    fn element(&self, node: Node) -> AnyElement {
        let Node { r, shape, opacity } = node;
        let el = div()
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .opacity(opacity);
        match shape {
            Shape::Surface {
                radius,
                fill,
                border,
            } => el
                .bg(rgb(fill))
                .rounded(px(radius))
                .border_1()
                .border_color(rgb(border))
                .into_any_element(),
            Shape::Block { radius, color } => {
                el.bg(rgb(color)).rounded(px(radius)).into_any_element()
            }
            Shape::Label {
                value,
                size,
                color,
                mono,
                bold,
                terminal,
                centered,
            } => el
                .when(centered, |el| el.text_center())
                .when(terminal, |el| el.font(self.prefs.font.clone()))
                .when(!terminal, |el| {
                    el.font_family(if mono { "Menlo" } else { ".SystemUIFont" })
                })
                .font_weight(if bold {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_size(px(size))
                .text_color(rgb(color))
                .line_height(px(r.h))
                .whitespace_nowrap()
                .child(value)
                .into_any_element(),
            Shape::Vector {
                view,
                path,
                stroke,
                color,
            } => {
                let paint = if stroke > 0. {
                    format!(
                        r#"stroke="black" stroke-width="{stroke}" fill="none" stroke-linecap="round" stroke-linejoin="round""#
                    )
                } else {
                    "fill=\"black\"".into()
                };
                let src = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="{view}"><path d="{path}" {paint}/></svg>"#,
                    r.w, r.h
                );
                el.child(
                    svg()
                        .data(src.as_bytes())
                        .size_full()
                        .text_color(rgb(color)),
                )
                .into_any_element()
            }
            Shape::Field(i) => el.child(self.fields[i].clone()).into_any_element(),
        }
    }
}
impl Render for Tide {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let time = self.now();
        if self.title_dirty {
            let title = self
                .selected
                .as_ref()
                .filter(|_| self.pipe.is_some() || self.disconnected.is_some())
                .map(|p| format!("{} — TideTTY", p.address()));
            w.set_window_title(title.as_deref().unwrap_or("TideTTY"));
            self.title_dirty = false;
        }
        if self.drawer.running(time) || self.sheet.running(time) {
            w.request_animation_frame()
        }
        let l = self.layout(w, time);
        // Reflow a remote TUI only at the settled width of a sidebar animation.
        if !self.drawer.running(time) && self.grid != (l.cols, l.rows) {
            self.selecting = None;
            self.path_link.reset();
            self.demo_selection.clear();
            self.grid = (l.cols, l.rows);
            if let Some(pipe) = &mut self.pipe {
                pipe.terminal.resize(l.cols, l.rows);
                self.send(Input::Resize(l.cols, l.rows), cx);
            }
        }
        if !self.sheet.running(time) {
            self.fading = None;
            if self.panel.is_none() && !self.hosts.is_empty() {
                self.hosts = Vec::new();
            }
        }
        self.refresh_path_hover(l, w, cx);
        let modal = self.panel.or(self.fading);
        let ime_handle = self.ime.focus_handle(cx);
        if self.focus_pending {
            let target = match self.panel {
                Some(Panel::FilePath) => self.fields[6].focus_handle(cx),
                Some(Panel::Share)
                    if self.share.badge() == ShareBadge::Off && self.share.form.manual =>
                {
                    self.fields[10].focus_handle(cx)
                }
                Some(Panel::Forwards) if self.live => self.fields[self.next_focus].focus_handle(cx),
                Some(Panel::New) => self.fields[self.next_focus].focus_handle(cx),
                Some(Panel::Password | Panel::Passphrase) => self.fields[4].focus_handle(cx),
                Some(_) => self.root.clone(),
                None if self.disconnected.is_some() => self.root.clone(),
                None => ime_handle.clone(),
            };
            w.focus(&target, cx);
            self.focus_pending = false
        }
        let mut scene = design::frame(
            l,
            Chrome {
                first_tab: self.tab_strip.first,
                preview_phase: None,
                share: self.share.badge(),
                forwards: self.forwards.count(),
                tabs: &self.header,
                active_tab: self.id,
                recent: &self.recent,
                remote: self.selected.as_ref().filter(|_| self.live),
                notice: if self.notice.is_empty() {
                    self.share.notice()
                } else {
                    &self.notice
                },
            },
        );
        if self.live && self.files.open {
            design::file_panel(&mut scene, l, &self.files);
        }
        let frame_len = scene.nodes.len();
        let screen = if self.panel == Some(Panel::Preview) {
            None
        } else {
            self.content(&mut scene, l)
        };
        let content_len = scene.nodes.len() - frame_len;
        if modal == Some(Panel::Preview) {
            scene.hits.retain(|(_, action)| {
                matches!(
                    action,
                    Act::TitleBar
                        | Act::SelectTab(_)
                        | Act::CloseTab(_)
                        | Act::NewTab
                        | Act::Drawer
                )
            });
        } else if let Some(panel) = modal {
            design::overlay(
                &mut scene,
                l,
                Dialog {
                    detail: Detail {
                        share: self.share.badge(),
                        share_form: self.share.form,
                        share_online: self.live,
                        forwards: self.live.then_some(&self.forwards),
                        form: self.kind,
                        auth: self.auth,
                        hosts: &self.hosts,
                        page: self.page,
                        name: &self.name,
                        windows: cx.windows().len(),
                        tab_count: self.header.len(),
                        remember: self.remember,
                        can_remember: self.can_remember,
                        section: self.section,
                        font_menu: self.font_menu,
                        fonts: cx.try_global::<Fonts>().map_or(&[], |f| f.0.as_slice()),
                        save_failed: self.prefs.save_failed,
                        forget_address: self
                            .forgetting
                            .as_ref()
                            .map(|(p, _)| p.address())
                            .unwrap_or_default(),
                    },
                    panel,
                    progress: self.sheet.value(time),
                    address: &self
                        .selected
                        .as_ref()
                        .map(Profile::address)
                        .unwrap_or_default(),
                    message: if panel == Panel::Share && !self.share.form_error.is_empty() {
                        self.share.form_error
                    } else if panel == Panel::Share {
                        self.share.notice()
                    } else {
                        &self.message
                    },
                    algorithm: &self.algorithm,
                    fingerprint: &self.fingerprint,
                },
            );
            if self.panel.is_none() {
                scene.hits.retain(|(_, a)| {
                    matches!(a, Act::SelectTab(_) | Act::CloseTab(_) | Act::NewTab)
                })
            }
        }
        // A window-wide confirmation temporarily covers even the tab strip.
        // Use the final hit list, so overflow arrows never get an animation.
        scene
            .glows
            .retain(|g| self.front && scene.hits.iter().any(|(_, a)| *a == Act::CloseTab(g.id)));
        self.glow.sync(&scene.glows, w);
        self.tab_strip.prepare(&mut scene, self.header.len());
        let mut root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(
                if self.panel.is_none() && self.tab_menu.is_none() && self.disconnected.is_none() {
                    &ime_handle
                } else {
                    &self.root
                },
            )
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && this.tab_strip.cancel() {
                    cx.notify();
                    cx.stop_propagation();
                    w.prevent_default();
                }
            }))
            .on_key_down(cx.listener(Self::key));
        let mut nodes = scene.nodes.into_iter();
        for node in nodes.by_ref().take(frame_len) {
            root = root.child(self.element(node));
        }
        // Keep the old PTY grid while the sidebar slides. Clip it to the
        // moving viewport so long ANSI backgrounds never paint into a gutter.
        let bounds = l.content_bounds();
        let mut viewport = div()
            .absolute()
            .left(px(bounds.x))
            .top(px(bounds.y))
            .w(px(bounds.w))
            .h(px(bounds.h))
            .overflow_hidden();
        if let Some(screen) = screen {
            viewport = viewport.child(self.terminal_layer(screen, l));
        }
        for mut node in nodes.by_ref().take(content_len) {
            node.r.x -= bounds.x;
            node.r.y -= bounds.y;
            viewport = viewport.child(self.element(node));
        }
        if self.panel.is_none() && self.disconnected.is_none() {
            let ime = self.ime.clone();
            let r = scene.cursor.unwrap_or(rect(l.ox, l.oy, l.cw, l.lh));
            viewport = viewport.child(
                canvas(
                    |_, _, _| (),
                    move |viewport, _, w, cx| {
                        Ime::attach(
                            &ime,
                            Bounds::new(point(px(r.x), px(r.y)), size(px(r.w), px(r.h))),
                            viewport,
                            w,
                            cx,
                        )
                    },
                )
                .absolute()
                .size_full(),
            )
        }
        root = root.child(viewport);
        for node in nodes {
            root = root.child(self.element(node));
        }
        let hover = if l.settings.theme == crate::settings::Theme::Daylight {
            0x1027420c
        } else {
            0xffffff0c
        };
        for (i, (r, action)) in scene.hits.into_iter().enumerate() {
            let hit = div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h));
            if action == Act::TitleBar {
                root = root.child(hit.child(self.title_bar.element(l.strip())));
            } else {
                // Keep the gesture bound to the same entry when the list
                // scrolls between the initial press and the drag threshold.
                let id = match action {
                    Act::Files(FileAction::Enter(index)) => ("sftp-row", index),
                    Act::Files(FileAction::SaveAs(index)) => ("sftp-save", index),
                    _ => ("hit", i),
                };
                let mut button = hit.id(id).occlude();
                if matches!(action, Act::SelectTab(_) | Act::CloseTab(_)) {
                    button =
                        button.on_mouse_down(MouseButton::Right, cx.listener(Self::open_tab_menu));
                }
                if let Act::SelectTab(tab_id) = action
                    && self.header.len() > 1
                    && self.tab_strip.is_title(tab_id)
                {
                    root = root.child(
                        button
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgba(hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                    this.title_bar.cancel();
                                    this.tab_strip.press(tab_id, e.position);
                                    cx.notify();
                                }),
                            ),
                    );
                    continue;
                }
                if let Act::Files(FileAction::Enter(index) | FileAction::SaveAs(index)) = action {
                    button = button.on_scroll(cx.listener(Self::file_scroll));
                    button = self.download_row(button, index, l.files_bounds(), cx);
                }
                if action == Act::FontMenu && self.font_menu {
                    button = button.cursor(CursorStyle::Arrow)
                } else if action == Act::Focus {
                    // The focus hitbox occludes its parent, including wheel events.
                    button = button
                        .cursor(if self.path_link.hovered.is_some() {
                            CursorStyle::PointingHand
                        } else {
                            CursorStyle::IBeam
                        })
                        .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                        .on_hover(cx.listener(Self::terminal_hover))
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::selection_start))
                        .on_mouse_move(cx.listener(Self::selection_drag))
                        .on_mouse_up(MouseButton::Left, cx.listener(Self::selection_end))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(Self::selection_end))
                        .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
                        .on_scroll(cx.listener(Self::scroll));
                    root = root.child(button);
                    continue;
                } else {
                    button = button
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |style| style.bg(rgba(hover)))
                }
                root = root.child(
                    button.on_click(cx.listener(move |this, _, w, cx| this.act(action, w, cx))),
                );
            }
        }
        if self.header.len() > 1 {
            root = root.child(self.tab_events(cx));
            if self.tab_strip.dragging() {
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(HEAD))
                        .occlude()
                        .cursor(CursorStyle::ClosedHand),
                );
            }
        }
        if modal == Some(Panel::Preview) {
            root = root.child(self.viewer_element(l, cx));
        } else if modal.is_none() {
            root = self.paint_inline(root, l, cx);
        }
        // This non-occluding hitbox gets first refusal on a Finder drop,
        // while normal clicks, scrolling and outbound drags reach the rows.
        if self.tab_menu.is_some() {
            root = self.paint_tab_menu(root, l, cx);
        } else if self.file_drag_ready() {
            root = root
                .child(self.upload_target(l, cx))
                .child(self.download_target(l, cx));
        }
        root
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "window_tests.rs"]
mod window_tests;
