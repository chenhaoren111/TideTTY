//! The GPUI renderer and the dependency-free preview share these measurements,
//! paths, styles, button targets and line-wrapping rules. Coordinates are points.
use crate::{
    demo::{self, *},
    palette::color,
    protocol::{Auth, Profile, Recent, SavedHost},
    settings::{FontChoice, Settings, Theme},
};
#[path = "file_panel.rs"]
mod file_panel;
#[path = "forward_view.rs"]
mod forward_view;
pub use forward_view::{ForwardAction, ForwardList, ForwardRow, ForwardStatus};
#[path = "preferences_ui.rs"]
mod preferences_ui;
#[path = "share_ui.rs"]
mod share_ui;
pub use file_panel::file_panel;
pub use preferences_ui::{Section, Setting};
pub const BASE: u32 = 0x11151f;
const SIDE: u32 = 0x181e2a;
const RULE: u32 = 0x293141;
const QUIET: u32 = 0xa0aec2;
const BRIGHT: u32 = 0xeef4fc;
const INK: u32 = 0x102927;
pub const CW: f32 = 9.031;
pub const LH: f32 = 24.;
// Window geometry in logical points. The traffic lights stay at the native
// position. Keep the margins independent of DPI and terminal font size.
const CANVAS: u32 = 0x0a0d14;
const RIM: u32 = 0x2a3242;
const GAP: f32 = 8.;
const SIDEBAR: f32 = 236.;
const TRAVEL: f32 = SIDEBAR + GAP;
const RADIUS: f32 = 19.;
const PAD_X: f32 = 15.;
const STRIP_HEIGHT: f32 = 40.;
pub const HEAD: f32 = GAP * 2. + STRIP_HEIGHT;
pub const FOOT: f32 = GAP + 32.;
pub const HINTS: [&str; 12] = [
    "主机名或 IP 地址",
    "22",
    "登录用户名",
    "例如 ~/.ssh/id_ed25519",
    "输入密码或口令",
    "可选，例如 实验室集群",
    "输入远程目录、图片或 PDF 路径",
    "例如 8888",
    "目标主机或 IP",
    "例如 8888",
    "例如 7890",
    "留空自动分配",
];
const LINK: &str = "M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareBadge {
    #[default]
    Off,
    Starting,
    On,
    Stopping,
    Recover,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyProtocol {
    #[default]
    Auto,
    Http,
    Socks5,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShareForm {
    pub manual: bool,
    pub protocol: ProxyProtocol,
}
const SHELL: &str = "M5 6l6 6-6 6M13 18h7";
const PLUS: &str = "M12 5v14M5 12h14";
const CLOSE: &str = "M6 6l12 12M18 6L6 18";
const DRAWER: &str =
    "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 4v16";
const POWER: &str = "M12 2v9M6.6 5.7a8.6 8.6 0 1 0 10.8 0";
const GEAR: &str = "M9.5 3l.5-1h4l.5 2.3 2.1 1.2 2.3-.7 2 3.5-1.7 1.7v3.7l1.7 1.7-2 3.5-2.3-.7-2.1 1.2L14 22h-4l-.5-2.6-2.1-1.2-2.3.7-2-3.5L4.8 14v-4L3.1 8.3l2-3.5 2.3.7 2.1-1.2zM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0z";
const KEYS: &str = "M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2ZM6 9h.3M10 9h.3M14 9h.3M18 9h.3M6 12h.3M10 12h.3M14 12h.3M18 12h.3M8 15h8";
const REWIND: &str = "M4 4v6h6M4.5 9a8.5 8.5 0 1 1 .6 7";
const COPY: &str =
    "M10 9h9q2 0 2 2v8q0 2-2 2h-9q-2 0-2-2v-8q0-2 2-2ZM15 5q0-2-2-2H5q-2 0-2 2v9q0 2 2 2";
pub const LOGO: &str = "M2 10c3 0 4-6 7-6s4 6 7 6 4-4 6-4M2 18c3 0 4-6 7-6s4 6 7 6 4-4 6-4";
const FORWARD: &str = "M3 7h17m-4-4 4 4-4 4M21 17H4m4-4-4 4 4 4";
const SERVER: &str = "M4 4h16v6H4zM4 14h16v6H4zM8 7h.1M8 17h.1";
const SHIELD: &str = "M12 2L4 5v6c0 5 4 9 8 11 4-2 8-6 8-11V5zM8 12l3 3 5-6";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ShareOptions,
    ShareHosts,
    ManualShare(bool),
    ShareProtocol(ProxyProtocol),
    SaveShare,
    EditShare,
    ToggleShare,
    Forward(ForwardAction),
    Files(crate::files::FileAction),
    TitleBar,
    Drawer,
    New,
    NewWindow,
    NewTab,
    SelectTab(u64),
    CloseTab(u64),
    CloseDisconnected,
    Reconnect,
    Hosts,
    AddHost,
    EditHost(i64),
    ConnectHost(i64),
    RemoveHost(i64),
    ConfirmRemove,
    SaveHost,
    Remember,
    ForgetPassword,
    ConfirmForget,
    Choose(Auth),
    Page(usize),
    Demo,
    Recent(usize),
    Forget(usize),
    Settings,
    Section(Section),
    FontMenu,
    Change(Setting),
    Help,
    Copy,
    Focus,
    Cancel,
    Submit,
    Save,
    Once,
    Disconnect,
    End,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Share,
    Preview,
    Paste { lines: usize, trailing: bool },
    Forwards,
    FilePath,
    New,
    Hosts,
    Remove(i64),
    Quit,
    CloseWindow,
    ForgetPassword,
    Connecting,
    Verify,
    Password,
    Passphrase,
    Settings,
    Help,
    End,
    Error,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
pub enum Shape {
    Surface {
        radius: f32,
        fill: u32,
        border: u32,
    },
    Block {
        radius: f32,
        color: u32,
    },
    Label {
        value: String,
        size: f32,
        color: u32,
        mono: bool,
        bold: bool,
        terminal: bool,
        centered: bool,
    },
    Vector {
        view: &'static str,
        path: &'static str,
        stroke: f32,
        color: u32,
    },
    Field(usize),
}
pub struct Node {
    pub r: Rect,
    pub shape: Shape,
    pub opacity: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabGlow {
    pub id: u64,
    pub bounds: Rect,
    pub accent: u32,
}

#[derive(Default)]
pub struct Scene {
    pub glows: Vec<TabGlow>,
    theme: Theme,
    pub nodes: Vec<Node>,
    pub hits: Vec<(Rect, Action)>,
    pub cursor: Option<Rect>,
}
impl Scene {
    fn add(&mut self, r: Rect, mut shape: Shape) {
        match &mut shape {
            Shape::Block { color: c, .. }
            | Shape::Label { color: c, .. }
            | Shape::Vector { color: c, .. } => *c = color(self.theme, *c),
            Shape::Surface { fill, border, .. } => {
                *fill = color(self.theme, *fill);
                *border = color(self.theme, *border);
            }
            Shape::Field(_) => {}
        }
        self.raw(r, shape)
    }
    // Already-resolved remote RGB and theme thumbnails must bypass UI tinting.
    fn raw(&mut self, r: Rect, shape: Shape) {
        self.nodes.push(Node {
            r,
            shape,
            opacity: 1.,
        });
    }
    fn surface(&mut self, r: Rect, radius: f32, fill: u32) {
        self.add(
            r,
            Shape::Surface {
                radius,
                fill,
                border: RIM,
            },
        )
    }
    pub fn block(&mut self, r: Rect, radius: f32, color: u32) {
        self.add(r, Shape::Block { radius, color })
    }
    pub fn text(
        &mut self,
        r: Rect,
        value: impl Into<String>,
        size: f32,
        color: u32,
        mono: bool,
        bold: bool,
    ) {
        self.add(
            r,
            Shape::Label {
                value: value.into(),
                size,
                color,
                mono,
                bold,
                terminal: false,
                centered: false,
            },
        );
    }
    pub fn terminal_text(
        &mut self,
        r: Rect,
        value: impl Into<String>,
        size: f32,
        color: u32,
        bold: bool,
    ) {
        self.raw(
            r,
            Shape::Label {
                value: value.into(),
                size,
                color,
                mono: true,
                bold,
                terminal: true,
                centered: false,
            },
        )
    }
    pub fn raw_block(&mut self, r: Rect, radius: f32, color: u32) {
        self.raw(r, Shape::Block { radius, color })
    }
    fn ui(&mut self, x: f32, y: f32, t: impl Into<String>, size: f32, color: u32, bold: bool) {
        self.text(rect(x, y, 470., 22.), t, size, color, false, bold);
    }
    fn mono(&mut self, x: f32, y: f32, t: impl Into<String>, c: u32) {
        self.text(rect(x, y, 1000., LH), t, 15., c, true, false)
    }
    fn icon(&mut self, x: f32, y: f32, s: f32, path: &'static str, color: u32) {
        self.add(
            rect(x, y, s, s),
            Shape::Vector {
                view: "0 0 24 24",
                path,
                stroke: if path == LOGO { 2.65 } else { 1.8 },
                color,
            },
        );
    }
    fn hit(&mut self, r: Rect, a: Action) {
        self.hits.push((r, a))
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: u32) {
        self.block(rect(x, y, r, r), r / 2., c)
    }
    fn btn(&mut self, x: f32, y: f32, w: f32, label: &str, action: Action, accent: bool) {
        let r = rect(x, y, w, 36.);
        self.block(
            r,
            8.,
            if accent {
                if matches!(
                    action,
                    Action::End | Action::ConfirmRemove | Action::ConfirmForget
                ) {
                    RED
                } else {
                    MINT
                }
            } else {
                0x2b3547
            },
        );
        self.ui(
            x + (w - label.chars().count() as f32 * 14.) / 2.,
            y + 7.,
            label,
            14.,
            if accent { INK } else { FG },
            true,
        );
        self.hit(r, action)
    }
}
#[derive(Clone, Copy)]
pub struct Layout {
    pub w: f32,
    pub h: f32,
    pub side: f32,
    pub files_width: f32,
    pub cols: u16,
    pub rows: u16,
    pub ox: f32,
    pub oy: f32,
    pub settings: Settings,
    pub cw: f32,
    pub lh: f32,
}
impl Layout {
    pub fn new(w: f32, h: f32, open: f32) -> Self {
        let side = TRAVEL * open.clamp(0., 1.);
        Self {
            w,
            h,
            side,
            files_width: 0.,
            cols: 0,
            rows: 0,
            ox: side + GAP + PAD_X,
            oy: HEAD + 16.,
            settings: Settings::default(),
            cw: CW,
            lh: LH,
        }
        .configured(Settings::default(), CW)
    }
    pub fn configured(mut self, settings: Settings, cw: f32) -> Self {
        self.settings = settings;
        self.cw = cw;
        self.lh = line_height(settings.size);
        let bounds = self.content_bounds();
        self.cols = (bounds.w / cw).clamp(1., 600.) as u16;
        self.rows = (bounds.h / self.lh).clamp(1., 300.) as u16;
        self
    }
    fn sidebar(self) -> Rect {
        rect(self.side - SIDEBAR, HEAD, SIDEBAR, self.h - HEAD - GAP)
    }
    pub fn strip(self) -> Rect {
        // When collapsed, leave the macOS traffic lights an independent drag area.
        let x = self.side + (TRAVEL - self.side) * 0.37 + GAP;
        rect(x, GAP, self.w - GAP - x, STRIP_HEIGHT)
    }
    fn file_space(self) -> f32 {
        if self.files_width > 0. {
            self.files_width + GAP
        } else {
            0.
        }
    }
    fn workspace(self) -> Rect {
        rect(
            self.side + GAP,
            HEAD,
            self.w - self.side - GAP * 2. - self.file_space(),
            self.h - HEAD - GAP,
        )
    }
    pub fn terminal_bounds(self) -> Rect {
        let panel = self.workspace();
        rect(panel.x, panel.y, panel.w, self.h - FOOT - panel.y)
    }
    pub fn content_bounds(self) -> Rect {
        rect(
            self.ox,
            self.oy,
            self.w - GAP - PAD_X - self.ox - self.file_space(),
            self.h - FOOT - 12. - self.oy,
        )
    }
}
pub fn line_height(size: u8) -> f32 {
    (f32::from(size) * 1.6).round()
}
fn short(s: &str, n: usize) -> String {
    if width(s) <= n {
        return s.to_owned();
    }
    let mut t = String::new();
    for c in s.chars() {
        if width(&t) + width(&c.to_string()) + 1 > n {
            break;
        }
        t.push(c)
    }
    t.push('…');
    t
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabState {
    Demo,
    Draft,
    Waiting,
    Connecting,
    Live,
    Disconnected,
    Failed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub id: u64,
    pub title: String,
    pub state: TabState,
    pub ordinal: usize,
    pub busy: bool,
}
impl TabInfo {
    pub fn new(id: u64, title: String, state: TabState) -> Self {
        Self {
            id,
            title,
            state,
            ordinal: 0,
            busy: false,
        }
    }
}

// Called when the strip changes, never per frame or per block of output.
// Number duplicates by creation id, so swapping identical titles does not
// silently swap their identities. The separate shortcut index follows position.
pub fn number_tabs(tabs: &mut [TabInfo]) {
    use std::collections::{HashMap, hash_map::Entry};
    let mut ordered: Vec<_> = tabs.iter_mut().collect();
    ordered.sort_unstable_by_key(|tab| tab.id);
    let mut groups = HashMap::new();
    for TabInfo { title, ordinal, .. } in ordered {
        *ordinal = 0;
        match groups.entry(title.as_str()) {
            Entry::Vacant(group) => {
                group.insert((ordinal, 1));
            }
            Entry::Occupied(mut group) => {
                let (first, count) = group.get_mut();
                **first = 1;
                *count += 1;
                *ordinal = *count;
            }
        }
    }
}
pub struct Chrome<'a> {
    pub share: ShareBadge,
    /// Only the standalone SVG exporter samples the moving glint in software.
    /// A window hands the path to its compositor once.
    pub preview_phase: Option<f32>,
    pub forwards: usize,
    pub tabs: &'a [TabInfo],
    pub active_tab: u64,
    /// A drag may temporarily scroll away from the active tab.
    pub first_tab: Option<usize>,
    pub recent: &'a [Recent],
    pub remote: Option<&'a Profile>,
    pub notice: &'a str,
}

// Reserve a full pair of character cells for fallback glyphs, including the ellipsis.
// Keep the host suffix visible when multiple machines share a long login prefix.
pub fn tab_caption(title: &str, cells: usize) -> String {
    let cost = |c: char| if c.is_ascii() { 1usize } else { 2 };
    if title.chars().map(cost).sum::<usize>() <= cells {
        return title.to_owned();
    }
    let mut remaining = cells.saturating_sub(2);
    let mut end = title.len();
    for (i, c) in title.char_indices().rev() {
        if cost(c) > remaining || remaining - cost(c) < cells / 2 {
            break;
        }
        remaining -= cost(c);
        end = i;
    }
    let mut text = String::new();
    for c in title[..end].chars() {
        if cost(c) > remaining {
            break;
        }
        remaining -= cost(c);
        text.push(c);
    }
    text.push('…');
    text.push_str(&title[end..]);
    text
}

fn tab_label(title: &str, ordinal: usize, cells: usize) -> String {
    if ordinal == 0 {
        return tab_caption(title, cells);
    }
    let suffix = format!("({ordinal})");
    let budget = cells.saturating_sub(suffix.len());
    if budget < 2 {
        return suffix;
    }
    let mut label = tab_caption(title, budget);
    label.push_str(&suffix);
    label
}

pub const TAB_RADIUS: f32 = 7.;
pub const TAB_GAP: f32 = 5.;
pub const TAB_ARROW: f32 = 30.;
const TAB_RIGHT: f32 = 38.; // Status, close button and their padding.

fn tab_mix(from: u32, to: u32, amount: f32) -> u32 {
    let channel = |n: u32| {
        let a = ((from >> n) & 255) as f32;
        let b = ((to >> n) & 255) as f32;
        ((a + (b - a) * amount).round() as u32) << n
    };
    channel(16) | channel(8) | channel(0)
}

// Move a short highlight at constant speed along the rounded border. Emit only
// the lit portion as simple quads, independent of the title and window width.
fn tab_glint(s: &mut Scene, r: Rect, phase: f32, border: u32, accent: u32) {
    use std::f32::consts::FRAC_PI_2;
    let radius = TAB_RADIUS - 0.75;
    let arc = radius * FRAC_PI_2;
    let run = r.w - 2. * TAB_RADIUS;
    let side = r.h - 2. * TAB_RADIUS;
    let half = run + 2. * arc + side;
    let point = |d: f32| {
        // Top and right edges, then reflect through the centre for the return.
        let t = d.rem_euclid(2. * half);
        let a = t % half;
        let (x, y) = if a <= run {
            (TAB_RADIUS + a, 0.75)
        } else if a < run + arc {
            let (sin, cos) = ((a - run) / radius).sin_cos();
            (r.w - TAB_RADIUS + radius * sin, TAB_RADIUS - radius * cos)
        } else if a <= run + arc + side {
            (r.w - 0.75, TAB_RADIUS + a - run - arc)
        } else {
            let (sin, cos) = ((half - a) / radius).sin_cos();
            (
                r.w - TAB_RADIUS + radius * sin,
                r.h - TAB_RADIUS + radius * cos,
            )
        };
        if t < half {
            (r.x + x, r.y + y)
        } else {
            (r.x + r.w - x, r.y + r.h - y)
        }
    };
    let centre = phase * 2. * half;
    let mut start = point(centre - 22.);
    for i in 1..=16 {
        let end = point(centre - 22. + 2. * i as f32);
        let weight = if i <= 11 {
            i as f32 / 11.
        } else {
            (17 - i) as f32 / 6.
        };
        let segment = rect(
            start.0.min(end.0) - 0.75,
            start.1.min(end.1) - 0.75,
            (start.0 - end.0).abs() + 1.5,
            (start.1 - end.1).abs() + 1.5,
        );
        s.raw_block(segment, 0.75, tab_mix(border, accent, weight));
        start = end;
    }
}

fn tab_bar(s: &mut Scene, mut x: f32, right: f32, m: &Chrome<'_>, motion: bool) {
    const MIN_STEP: f32 = 112.;
    const MAX_STEP: f32 = 192.;
    const ARROW: f32 = TAB_ARROW;
    let tabs = m.tabs;
    if tabs.is_empty() {
        // Standalone previews can render a title without a live tab entity.
        let title = m
            .remote
            .map_or_else(|| "主页".into(), |p| tab_caption(&p.host, 15));
        let w = (60. + 8. * width(&title) as f32).max(96.);
        s.surface(rect(x, 13., w, 30.), TAB_RADIUS, 0x242d3d);
        s.icon(x + 10., 19., 18., SHELL, MINT);
        s.text(
            rect(x + 35., 17., w - 43., 22.),
            title,
            13.,
            BRIGHT,
            true,
            true,
        );
        x += w + TAB_GAP;
    } else {
        let active = tabs.iter().position(|t| t.id == m.active_tab).unwrap_or(0);
        // Always reserve space for + and both navigation arrows during overflow.
        // At the minimum window size this still leaves three full tabs.
        let room = right - x - 42.;
        let overflow = tabs.len() as f32 * MIN_STEP > room;
        let space = room - if overflow { 2. * ARROW } else { 0. };
        let count = tabs.len().min(((space / MIN_STEP) as usize).max(1));
        let first = m
            .first_tab
            .unwrap_or_else(|| active.saturating_sub(count / 2))
            .min(tabs.len() - count);
        let last = first + count;
        let limit = (space / count as f32).floor().min(MAX_STEP);
        let arrow = |s: &mut Scene, x, path, target: Option<&TabInfo>| {
            s.icon(
                x + 7.,
                20.,
                16.,
                path,
                if target.is_some() { QUIET } else { RULE },
            );
            if let Some(t) = target {
                s.hit(rect(x, 12., ARROW, 32.), Action::SelectTab(t.id));
            }
        };
        if overflow {
            arrow(s, x, "M15 6l-6 6 6 6", tabs[..first].last());
            x += ARROW;
        }
        for (i, tab) in tabs[first..last].iter().enumerate() {
            let index = first + i + 1;
            let selected = index == active + 1;
            let number = tabs.len() > 1;
            let digits = (index.ilog10() + 1) as f32;
            let suffix = if tab.ordinal == 0 {
                0
            } else {
                tab.ordinal.ilog10() as usize + 3
            };
            let cells = tab
                .title
                .chars()
                .take(24)
                .map(|c| if c.is_ascii() { 1 } else { 2 })
                .sum::<usize>()
                + suffix;
            // Under pressure sacrifice decoration before truncating a short host.
            let prefix = if number { 32. + 7. * digits } else { 30. };
            let ideal = prefix + cells as f32 * 8. + TAB_RIGHT + TAB_GAP;
            let step = ideal.max(MIN_STEP).min(limit);
            let w = step - TAB_GAP;
            let icon = !number || limit >= 136. || ideal <= limit;
            let mut left = if icon { prefix } else { prefix - 20. };
            let show_number = number && w - left - TAB_RIGHT >= (suffix + 2) as f32 * 8.;
            if number && !show_number {
                left = if icon { 30. } else { 8. };
            }
            let label_width = w - left - TAB_RIGHT;
            let r = rect(x, 13., w, 30.);
            let busy = tab.busy && tab.state == TabState::Live;
            let accent = color(s.theme, MINT);
            let edge = color(s.theme, if selected { 0x647289 } else { 0x394457 });
            let border = if busy {
                tab_mix(edge, accent, if motion { 0.30 } else { 1. })
            } else {
                edge
            };
            let fill = color(s.theme, if selected { 0x2b3547 } else { 0x1b2230 });
            s.raw(
                r,
                Shape::Surface {
                    radius: TAB_RADIUS,
                    fill,
                    border,
                },
            );
            if busy && motion {
                if let Some(phase) = m.preview_phase {
                    tab_glint(s, r, phase, border, accent);
                } else {
                    s.glows.push(TabGlow {
                        id: tab.id,
                        bounds: r,
                        accent,
                    });
                }
            }
            if icon {
                let symbol = if tab.state == TabState::Demo {
                    SHELL
                } else {
                    SERVER
                };
                s.icon(x + 8., 20., 16., symbol, if selected { FG } else { QUIET });
            }
            if show_number {
                let offset = if icon { 28. } else { 8. };
                s.text(
                    rect(x + offset, 17., 7. * digits, 22.),
                    index.to_string(),
                    11.,
                    QUIET,
                    true,
                    false,
                );
            }
            let base = color(
                s.theme,
                if selected {
                    BRIGHT
                } else if tab.state == TabState::Live {
                    BLUE
                } else {
                    FG
                },
            );
            let tint = if busy && motion {
                tab_mix(base, accent, 0.35)
            } else if busy {
                accent
            } else {
                base
            };
            s.text(
                rect(x + left, 17., label_width, 22.),
                tab_label(&tab.title, tab.ordinal, (label_width / 8.) as usize),
                13.,
                tint,
                true,
                selected,
            );
            let dot = match tab.state {
                TabState::Demo | TabState::Waiting | TabState::Disconnected => AMBER,
                TabState::Draft => DIM,
                TabState::Connecting => BLUE,
                TabState::Live => MINT,
                TabState::Failed => RED,
            };
            s.dot(x + w - 34., 25., 6., dot);
            if tab.state == TabState::Disconnected {
                s.raw_block(rect(x + w - 32.5, 26.5, 3., 3.), 1.5, fill);
            }
            s.icon(
                x + w - 21.,
                20.,
                16.,
                CLOSE,
                if selected { QUIET } else { DIM },
            );
            s.hit(rect(x, 12., w - 26., 32.), Action::SelectTab(tab.id));
            s.hit(rect(x + w - 26., 12., 26., 32.), Action::CloseTab(tab.id));
            x += step;
        }
        if overflow {
            arrow(s, x, "M9 6l6 6-6 6", tabs.get(last));
            x += ARROW;
        }
    }
    s.icon(x + 9., 19., 18., PLUS, QUIET);
    s.hit(rect(x, 12., 36., 32.), Action::NewTab);
}
pub fn frame(l: Layout, m: Chrome<'_>) -> Scene {
    let Layout { w, h, side, .. } = l;
    let mut s = Scene {
        theme: l.settings.theme,
        ..Scene::default()
    };
    let active = m.remote.is_none();
    let strip = l.strip();
    let t = strip.x - GAP;
    s.block(rect(0., 0., w, h), 0., CANVAS);
    s.hit(rect(0., 0., w, HEAD), Action::TitleBar);
    if side > 0. {
        sidebar(&mut s, l, &m);
    }
    s.surface(l.workspace(), RADIUS, BASE);
    s.surface(strip, 14., 0x161b27);
    s.icon(t + 18., 18., 20., DRAWER, QUIET);
    s.hit(rect(t + 12., 12., 32., 32.), Action::Drawer);
    // Use the same space for tab titles across a disconnect and a retry.
    if active
        && let Some(tab) = m.tabs.iter().find(|tab| tab.id == m.active_tab)
        && let Some((label, tint)) = match tab.state {
            TabState::Disconnected => Some(("已断开", AMBER)),
            TabState::Connecting => Some(("连接中", BLUE)),
            TabState::Waiting => Some(("等待认证", AMBER)),
            _ => None,
        }
    {
        tab_bar(
            &mut s,
            strip.x + 48.,
            file_panel::toolbar_start(w),
            &m,
            l.settings.motion,
        );
        s.dot(w - 87., 25., 6., tint);
        s.text(
            rect(w - 73., 17., 60., 22.),
            label,
            13.,
            QUIET,
            false,
            false,
        );
        return s;
    }
    file_panel::toggle(&mut s, l, &m);
    s.icon(w - 87., 19., 18., COPY, QUIET);
    s.hit(rect(w - 96., 12., 36., 32.), Action::Copy);
    s.icon(
        w - 44.,
        19.,
        18.,
        if active { REWIND } else { POWER },
        if active { QUIET } else { RED },
    );
    s.hit(
        rect(w - 53., 12., 36., 32.),
        if active {
            Action::Demo
        } else {
            Action::Disconnect
        },
    );
    // The status line belongs to the terminal. Its divider stops at the text inset.
    let bottom = h - FOOT;
    let left = l.ox;
    let right = w - GAP - PAD_X - l.file_space();
    s.block(rect(left, bottom, right - left, 1.), 0., RULE);
    s.dot(left, bottom + 13., 7., if active { AMBER } else { MINT });
    s.ui(
        left + 16.,
        bottom + 5.,
        if active {
            "离线演示"
        } else {
            "SSH 已连接"
        },
        12.,
        QUIET,
        false,
    );
    let full = right - left >= 410.;
    let room = right - left - if full { 304. } else { 205. };
    if !m.notice.is_empty() {
        s.ui(
            left + 112.,
            bottom + 5.,
            short(m.notice, (room / 7.5) as usize),
            12.,
            AMBER,
            false,
        )
    } else if full && let Some(profile) = m.remote {
        s.text(
            rect(left + 112., bottom + 5., room, 22.),
            tab_caption(&profile.address(), (room / 7.5) as usize),
            12.,
            DIM,
            true,
            false,
        );
    }
    if full {
        s.ui(right - 158., bottom + 5., "UTF-8", 12., DIM, false);
        s.block(rect(right - 101., bottom + 10., 1., 12.), 0., RULE);
    }
    s.text(
        rect(right - 80., bottom + 5., 80., 22.),
        format!("{} × {}", l.cols, l.rows),
        12.,
        QUIET,
        true,
        false,
    );
    s.hit(l.terminal_bounds(), Action::Focus);
    s
}

/// A tab-local landing page. No terminal input hitbox or modal scrim.
pub fn reconnect(s: &mut Scene, l: Layout, name: &str, address: &str, reason: &str) {
    let bounds = l.content_bounds();
    let center = (bounds.x + bounds.w * 0.5).round();
    let name = tab_caption(name, 38);
    let address = tab_caption(address, 54);
    let label_width = (width(&name) as f32 * 10.).max(width(&address) as f32 * 8.);
    let left = (center - (label_width + 68.) * 0.5).round();
    // Keep both fingerprints visible when a retry fails host verification.
    let chars: Vec<_> = reason.chars().take(32 * 7).collect();
    let rows = chars.len().div_ceil(32).clamp(1, 7);
    let extra = (rows - 1) as f32 * 21.;
    let y = (bounds.y + (bounds.h - 227. - extra) * 0.5).round();
    s.surface(rect(left, y, 52., 52.), 14., SIDE);
    s.icon(left + 11., y + 11., 30., SERVER, QUIET);
    s.text(
        rect(left + 68., y + 1., label_width, 25.),
        name,
        18.,
        BRIGHT,
        false,
        true,
    );
    s.text(
        rect(left + 68., y + 28., label_width, 21.),
        address,
        13.,
        QUIET,
        true,
        false,
    );

    let centered = |s: &mut Scene, r, value: String, size, color, bold| {
        s.add(
            r,
            Shape::Label {
                value,
                size,
                color,
                mono: false,
                bold,
                terminal: false,
                centered: true,
            },
        );
    };
    let line = |dy, h| rect(center - 235., y + dy, 470., h);
    centered(
        s,
        line(81., 24.),
        "SSH 连接已断开".into(),
        16.,
        BRIGHT,
        true,
    );
    for (i, chunk) in chars.chunks(32).take(rows).enumerate() {
        centered(
            s,
            line(110. + i as f32 * 21., 21.),
            chunk.iter().collect(),
            13.,
            QUIET,
            false,
        );
    }
    for (dx, label, action, key, key_width) in [
        (-63., "关闭标签", Action::CloseDisconnected, "⌘ W", 42.),
        (63., "重新连接", Action::Reconnect, "↵", 25.),
    ] {
        let x = center + dx;
        s.btn(
            x - 56.,
            y + 157. + extra,
            112.,
            label,
            action,
            action == Action::Reconnect,
        );
        let r = rect(x - key_width * 0.5, y + 204. + extra, key_width, 22.);
        s.surface(r, 5., SIDE);
        centered(s, r, key.into(), 12., QUIET, true);
    }
}

fn sidebar(s: &mut Scene, l: Layout, m: &Chrome<'_>) {
    let panel = l.sidebar();
    let x = panel.x - GAP * 0.5;
    let h = l.h;
    s.surface(panel, RADIUS, SIDE);
    s.icon(x + 21., 69., 31., LOGO, MINT);
    s.ui(x + 63., 74., "TideTTY", 23., BRIGHT, true);
    let hosts_y = 147.;
    let forward_y = hosts_y + 42.;
    let share_y = forward_y + 42.;
    let recent_y = share_y + 54.;
    let footer_y = h - 111.;
    s.ui(x + 24., hosts_y - 30., "工作区", 12., DIM, true);
    s.icon(x + 26., hosts_y + 10., 19., SERVER, QUIET);
    s.ui(x + 55., hosts_y + 8., "主机", 14., FG, true);
    s.ui(x + 188., hosts_y + 8., "⌘K", 12., DIM, false);
    s.hit(rect(x + 14., hosts_y, 214., 38.), Action::Hosts);
    let tone = if m.forwards > 0 { MINT } else { QUIET };
    s.icon(x + 25., forward_y + 9., 20., FORWARD, tone);
    s.ui(x + 55., forward_y + 8., "端口转发", 14., FG, true);
    if m.forwards > 0 {
        s.dot(x + 184., forward_y + 16., 6., MINT);
        s.ui(
            x + 196.,
            forward_y + 8.,
            m.forwards.to_string(),
            12.,
            MINT,
            true,
        );
    } else {
        s.ui(x + 181., forward_y + 8., "⌘⇧P", 12., DIM, false);
    }
    s.hit(
        rect(x + 14., forward_y, 214., 38.),
        Action::Forward(ForwardAction::Open),
    );
    let y = share_y;
    let tone = match m.share {
        ShareBadge::Off => QUIET,
        ShareBadge::On => MINT,
        _ => AMBER,
    };
    s.icon(x + 26., y + 9., 20., LINK, tone);
    s.ui(x + 55., y + 8., "共享本机代理", 14., FG, true);
    s.ui(x + 146., y + 8., "配置", 12., MINT, false);
    s.hit(rect(x + 14., y, 161., 38.), Action::ShareOptions);
    if m.remote.is_none() && m.share == ShareBadge::Off {
        s.ui(x + 181., y + 8., "选主机", 12., QUIET, false);
        s.hit(rect(x + 176., y, 52., 38.), Action::ShareHosts);
    } else {
        let on = matches!(m.share, ShareBadge::On | ShareBadge::Starting);
        s.block(
            rect(x + 179., y + 9., 38., 21.),
            10.5,
            if m.share == ShareBadge::Off {
                0x647289
            } else {
                tone
            },
        );
        s.dot(
            x + if on { 199. } else { 182. },
            y + 12.,
            15.,
            if on { INK } else { 0xffffff },
        );
        s.hit(rect(x + 176., y, 52., 38.), Action::ToggleShare);
    }
    if l.settings.show_recent {
        s.block(rect(x + 22., recent_y, 198., 1.), 0., RULE);
        s.ui(x + 24., recent_y + 15., "最近连接", 12., DIM, true);
        if m.recent.is_empty() {
            s.ui(
                x + 24.,
                recent_y + 49.,
                "成功连接后，主机会显示在这里",
                12.,
                DIM,
                false,
            );
        }
        let spacing = ((footer_y - recent_y - 45.) / 5.).clamp(27., 36.).floor();
        for (i, p) in m.recent.iter().enumerate() {
            let y = recent_y + 42. + i as f32 * spacing;
            if y + spacing > footer_y - 2. {
                break;
            }
            let c = if Some(&p.profile) == m.remote {
                MINT
            } else {
                QUIET
            };
            s.icon(x + 24., y + 8., 17., SERVER, c);
            s.text(
                rect(x + 50., y + 6., 144., 22.),
                tab_caption(&p.name, 18),
                13.,
                c,
                true,
                false,
            );
            s.hit(rect(x + 18., y, 178., spacing.min(34.)), Action::Recent(i));
            s.icon(x + 203., y + 10., 14., CLOSE, DIM);
            s.hit(rect(x + 196., y, 28., spacing.min(34.)), Action::Forget(i));
        }
    }
    s.block(rect(x + 22., footer_y, 198., 1.), 0., RULE);
    s.icon(x + 25., h - 88., 18., KEYS, QUIET);
    s.ui(x + 55., h - 90., "快捷键", 13., FG, false);
    s.ui(x + 189., h - 90., "⌘/", 13., DIM, false);
    s.hit(rect(x + 16., h - 98., 211., 38.), Action::Help);
    s.icon(x + 25., h - 49., 18., GEAR, QUIET);
    s.ui(x + 55., h - 51., "设置", 13., FG, false);
    s.ui(x + 189., h - 51., "⌘,", 13., DIM, false);
    s.hit(rect(x + 16., h - 59., 211., 38.), Action::Settings);
}

// A pixel seascape. Each row is a separate vector so GPUI can tint it as a mask.
fn seascape(s: &mut Scene, x: f32, y: f32) {
    let r = rect(x, y, 210., 144.);
    for (path, color) in [
        (
            "M28 39h4v4h-4zM65 18h4v4h-4zM176 33h4v4h-4zM152 9h3v3h-3zM92 35h3v3h-3zM195 56h3v3h-3zM51 55h3v3h-3z",
            0xb1c5ef,
        ),
        (
            "M117 21h28v4h8v6h6v8h4v18h-4v8h-6v6h-44v-6h-6v-8h-4V39h4v-8h6v-6h8z",
            0xffcc89,
        ),
        ("M95 49h70v3H95zM95 57h70v3H95zM95 65h70v3H95z", BASE),
        (
            "M8 91h10v-7h9v-6h9v-5h12v-6h13v-6h27v5h12v6h10v7h24v-5h12v-5h12v-4h21v6h8v6h9v6h8v23H8z",
            0x4263a0,
        ),
        (
            "M0 96h12v-5h11v-7h10v-6h11v-7h10v-7h12v-6h16v-5h18v6H85v6H75v7H65v7H55v7h-8v9H36v8H0z",
            0x92efd3,
        ),
        (
            "M0 100h19v-5h15v-7h14v-6h11v-6h16v-5h11v5h-9v7H66v7H55v6H42v8H29v5H0z",
            0x3fb9b2,
        ),
        (
            "M1 109h28v-5h18v-5h19v-5h15v-6h18v-5h27v5h13v7h14v5h14v4h15v-6h14v-6h12v17H1z",
            0x2d829c,
        ),
        (
            "M37 110h20v-6h16v-5h18v-5h11v-5h20v-4h14v5h-13v5h-9v6h-11v5H92v5h-55zM155 94h10v-5h11v-5h13v-4h15v5h-11v5h-11v6h-10v4h-17z",
            MINT,
        ),
        (
            "M3 113h49v4H3zM58 113h99v4H58zM162 113h46v4h-46zM25 122h57v4H25zM92 122h49v4H92zM153 122h31v4h-31zM57 131h30v4H57zM99 131h64v4H99zM79 140h48v3H79z",
            0x4d7eba,
        ),
        (
            "M13 113h19v4H13zM70 113h48v4H70zM91 122h30v4H91zM41 122h10v4H41zM135 131h16v4h-16zM95 140h27v3H95zM172 113h25v4h-25z",
            0x6bdcc8,
        ),
    ] {
        s.add(
            r,
            Shape::Vector {
                view: "0 0 210 144",
                path,
                stroke: 0.,
                color,
            },
        );
    }
}
#[path = "demo_selection.rs"]
mod demo_selection;
pub use demo_selection::DemoSelection;

pub fn welcome_selected(s: &mut Scene, l: Layout, d: &Demo, selection: &DemoSelection) {
    welcome(s, l, d);
    selection.paint(s, l);
}

struct DemoRows {
    // Retain each source line number so a visual wrap never becomes a copied newline.
    lines: Vec<(usize, Line)>,
    art_rows: usize,
    start: usize,
}

// A scroll query follows exactly the same wrap rules without allocating spans.
fn wrapped(
    mut source: usize,
    line: &Line,
    cols: usize,
    mut out: Option<&mut Vec<(usize, Line)>>,
    prompt: bool,
) -> usize {
    let mut n = 0;
    let mut height = 1;
    let mut row = Line(vec![]);
    for (color, text) in &line.0 {
        for c in text.chars() {
            let glyph = &mut [0; 4];
            let text = if c == '\t' {
                "    "
            } else {
                c.encode_utf8(glyph)
            };
            let dw = demo::width(text);
            if c == '\n' || (n > 0 && n + dw > cols) {
                if let Some(lines) = &mut out {
                    lines.push((source, row));
                    row = Line(vec![]);
                }
                height += 1;
                n = 0;
                if c == '\n' {
                    source += 1;
                    continue;
                }
            }
            if out.is_some() {
                if row.0.last().map(|r| r.0) != Some(*color) {
                    row.0.push((*color, String::new()));
                }
                row.0.last_mut().unwrap().1.push_str(text);
            }
            n += dw;
        }
    }
    // A full prompt wraps its cursor, never into the gutter or a new logical line.
    let extra = prompt && n == cols;
    if let Some(lines) = out {
        lines.push((source, row));
        if extra {
            lines.push((source, Line(Vec::new())));
        }
    }
    height + usize::from(extra)
}
fn demo_extent(l: Layout, d: &Demo, mut out: Option<&mut Vec<(usize, Line)>>) -> (usize, usize) {
    let mut height = 0;
    for (source, line) in d
        .buffer
        .iter()
        .chain(std::iter::once(&d.prompt()))
        .enumerate()
    {
        height += wrapped(
            source,
            line,
            l.cols as usize,
            out.as_deref_mut(),
            source == d.buffer.len(),
        );
    }
    let rows = l.rows as usize;
    // Keep the pixel artwork at a fixed size even with a small font.
    let art_height = (210. / l.lh).ceil() as usize;
    let art_rows = if d.art && rows >= art_height + 9 {
        art_height
    } else {
        0
    };
    (art_rows, (art_rows + height).saturating_sub(rows))
}

pub fn demo_scroll_limit(l: Layout, d: &Demo) -> usize {
    let (_, limit) = demo_extent(l, d, None);
    // Preserve the original wheel offset behavior on an unscrolled welcome screen.
    if limit == 0 {
        d.buffer.len() + 9
    } else {
        limit
    }
}

fn demo_rows(l: Layout, d: &Demo) -> DemoRows {
    let mut lines = vec![];
    let (art_rows, limit) = demo_extent(l, d, Some(&mut lines));
    let start = limit.saturating_sub(d.offset);
    DemoRows {
        lines,
        art_rows,
        start,
    }
}
pub fn welcome(s: &mut Scene, l: Layout, d: &Demo) {
    let x = l.ox;
    let y = l.oy;
    let rows = l.rows as usize;
    let DemoRows {
        lines,
        art_rows,
        start,
    } = demo_rows(l, d);
    if art_rows > 0 && start == 0 {
        seascape(s, x + 4., y + 27.);
        let tx = x + 253.;
        s.text(
            rect(tx, y + 20., 280., 29.),
            "TideTTY",
            21.,
            MINT,
            true,
            true,
        );
        s.mono(tx + 102., y + 24., "v0.1.31", DIM);
        s.mono(tx, y + 63., "guest@tide", FG);
        s.ui(
            tx,
            y + 96.,
            "离线体验  ·  输入 help 查看示例命令",
            14.,
            QUIET,
            false,
        );
        for (i, c) in [0x38455f, RED, AMBER, 0xdedc94, MINT, BLUE, LILAC, FG]
            .into_iter()
            .enumerate()
        {
            s.block(rect(tx + 27. * i as f32, y + 138., 24., 16.), 3., c);
        }
    }
    let lead = art_rows.saturating_sub(start);
    for (i, (_, line)) in lines
        .iter()
        .enumerate()
        .skip(start.saturating_sub(art_rows))
        .take(rows.saturating_sub(lead))
    {
        let yy = y + (art_rows + i - start) as f32 * l.lh;
        let mut col = 0;
        for (c, text) in &line.0 {
            let cells = width(text);
            s.terminal_text(
                rect(x + col as f32 * l.cw, yy, cells as f32 * l.cw, l.lh),
                text,
                l.settings.size as f32,
                color(l.settings.theme, *c),
                false,
            );
            col += cells;
        }
        if i + 1 == lines.len() {
            let r = rect(x + col as f32 * l.cw, yy + 2., l.cw, l.lh - 4.);
            s.block(r, 1., MINT);
            s.cursor = Some(r);
        }
    }
}

pub const PAGE_SIZE: usize = 5;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub enum FormKind {
    #[default]
    Quick,
    Create,
    Edit(i64),
}
impl FormKind {
    pub fn save_only(self) -> bool {
        matches!(self, Self::Create | Self::Edit(_))
    }
    // One source of truth for visible fields and keyboard navigation.
    pub fn inputs(self, auth: Auth) -> &'static [usize] {
        match (self, auth) {
            (_, Auth::Key) => &[5, 0, 1, 2, 3],
            (Self::Quick, Auth::Password) => &[5, 0, 1, 2, 4],
            (_, Auth::Password) => &[5, 0, 1, 2],
        }
    }
}

#[derive(Default)]
pub struct Detail<'a> {
    pub share: ShareBadge,
    pub share_form: ShareForm,
    pub share_online: bool,
    pub forwards: Option<&'a ForwardList>,
    pub form: FormKind,
    pub auth: Auth,
    pub hosts: &'a [SavedHost],
    pub page: usize,
    pub name: &'a str,
    pub windows: usize,
    pub tab_count: usize,
    pub remember: bool,
    pub can_remember: bool,
    pub forget_address: String,
    pub section: Section,
    pub fonts: &'a [FontChoice],
    pub font_menu: bool,
    pub save_failed: bool,
}

pub struct Dialog<'a> {
    pub detail: Detail<'a>,
    pub panel: Panel,
    pub progress: f32,
    pub address: &'a str,
    pub message: &'a str,
    pub algorithm: &'a str,
    pub fingerprint: &'a str,
}
const REMEMBER_HINT: &str = "登录后加密保存。同一用户下的其他程序可能读取密码。";

fn remember_box(s: &mut Scene, x: f32, y: f32, on: bool) {
    s.block(
        rect(x, y + 3., 16., 16.),
        4.,
        if on { MINT } else { 0x647289 },
    );
    if on {
        s.icon(x + 1., y + 4., 14., "M4 12l5 5 11-11", INK);
    } else {
        s.block(rect(x + 1., y + 4., 14., 14.), 3., 0x141925);
    }
    s.ui(
        x + 23.,
        y,
        "记住密码",
        13.,
        if on { MINT } else { FG },
        true,
    );
    s.hit(rect(x - 6., y - 5., 103., 32.), Action::Remember);
}

pub fn overlay(s: &mut Scene, l: Layout, d: Dialog<'_>) {
    use Panel::*;
    let (title, ht, icon) = match d.panel {
        New => (
            match d.detail.form {
                FormKind::Create => "添加主机",
                FormKind::Edit(_) => "编辑主机",
                FormKind::Quick => "新建 SSH 连接",
            },
            502.,
            SERVER,
        ),
        Hosts => ("主机", 490., SERVER),
        Share => (
            "共享本机代理",
            if d.detail.share == ShareBadge::Off {
                432.
            } else {
                338.
            },
            LINK,
        ),
        Forwards => (
            "端口转发",
            if d.detail.forwards.is_some() {
                502.
            } else {
                288.
            },
            FORWARD,
        ),
        Remove(_) => ("删除主机？", 212., SERVER),
        Quit => ("退出 TideTTY？", 212., POWER),
        CloseWindow => ("关闭这个窗口？", 212., POWER),
        ForgetPassword => ("忘记已保存的密码？", 212., SHIELD),
        Settings => ("设置", 474., GEAR),
        Preview => unreachable!("drawn by the native document viewer"),
        FilePath => ("打开远程路径", 202., file_panel::FOLDER),
        Paste { .. } => ("确认粘贴", 224., COPY),
        Help => ("快捷键", 504., KEYS),
        Verify => ("核对服务器指纹", 286., SHIELD),
        Connecting => ("正在连接", 195., SERVER),
        Password => ("密码认证", 278., SHIELD),
        Passphrase => ("私钥口令", 240., SHIELD),
        Error => ("会话已停止", 336., POWER),
        End => ("断开当前会话？", 203., POWER),
    };
    let width = match d.panel {
        Hosts => 624.,
        Forwards => 680.,
        Settings => 668.,
        _ => 510.,
    };
    let x = (l.w - width) * 0.5;
    let top = ((l.h - ht) * 0.5).max(HEAD + 4.);
    let slide = (l.h - top - ht - GAP).clamp(0., 18.);
    let y = top + slide * (1. - d.progress);
    let a = x + 28.;
    let bottom = y + ht - 61.;
    // Sheets belong to a single tab. Only window-wide confirmations lock the strip.
    s.hits.retain(|(_, a)| {
        !matches!(d.panel, Quit | CloseWindow)
            && matches!(
                a,
                Action::NewTab | Action::SelectTab(_) | Action::CloseTab(_)
            )
    });
    s.cursor = None;
    // Dim only the inactive panels. Keep the gutters clean and the enabled
    // tab strip at its normal contrast when a sheet is open.
    let locked = matches!(d.panel, Quit | CloseWindow);
    for (area, radius, visible) in [
        (l.workspace(), RADIUS, true),
        (l.files_bounds(), RADIUS, l.files_width > 0.),
        (l.sidebar(), RADIUS, l.side > 0.),
        (l.strip(), 14., locked),
    ] {
        if visible {
            s.block(
                area,
                radius,
                if l.settings.theme == Theme::Daylight {
                    0xb8c6d4
                } else {
                    0x060910
                },
            );
            s.nodes.last_mut().unwrap().opacity = 0.61 * d.progress;
        }
    }
    let base = s.nodes.len();
    s.block(rect(x - 1., y - 1., width + 2., ht + 2.), 16., 0x394457);
    s.block(rect(x, y, width, ht), 15., 0x1b2230);
    if d.panel == Settings {
        preferences_ui::draw(s, l, x, y, &d.detail);
        for item in &mut s.nodes[base..] {
            item.opacity = d.progress
        }
        return;
    }
    s.icon(
        a,
        y + 25.,
        22.,
        icon,
        if matches!(
            d.panel,
            Error | End | Remove(_) | Quit | CloseWindow | ForgetPassword
        ) {
            RED
        } else {
            MINT
        },
    );
    s.ui(a + 34., y + 25., title, 18., BRIGHT, true);
    s.icon(x + width - 46., y + 26., 18., CLOSE, QUIET);
    s.hit(rect(x + width - 55., y + 17., 36., 36.), Action::Cancel);
    if !matches!(
        d.panel,
        New | Help
            | Forwards
            | FilePath
            | Hosts
            | Quit
            | CloseWindow
            | ForgetPassword
            | Remove(_)
            | Share
    ) {
        s.text(
            rect(a, y + 66., 455., 21.),
            short(d.address, 53),
            14.,
            FG,
            true,
            false,
        );
    }
    match d.panel {
        Settings | Preview => unreachable!(),
        Share => share_ui::draw(s, x, y, bottom, &d),
        Paste { lines, trailing } => {
            s.ui(
                a,
                y + 96.,
                format!("共 {lines} 行。此终端可能把换行当作回车，立即执行命令。"),
                14.,
                FG,
                false,
            );
            s.ui(
                a,
                y + 121.,
                if trailing {
                    "原文末尾有换行，最后一行也可能执行。修改后请重新粘贴。"
                } else {
                    "将发送最初粘贴的内容。如有修改，请取消后重新粘贴。"
                },
                13.,
                if trailing { AMBER } else { QUIET },
                false,
            );
            s.btn(x + 254., bottom, 83., "取消", Action::Cancel, false);
            s.btn(x + 349., bottom, 133., "粘贴  ⌘↵", Action::Submit, true);
        }
        Forwards => forward_view::draw(s, x, y, &d),
        FilePath => {
            s.add(rect(a, y + 68., 454., 36.), Shape::Field(6));
            if !d.message.is_empty() {
                s.ui(a, y + 108., short(d.message, 48), 12., RED, false)
            }
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(x + 380., bottom, 102., "前往", Action::Submit, true);
        }
        Hosts => {
            let page = d
                .detail
                .page
                .min(d.detail.hosts.len().saturating_sub(1) / PAGE_SIZE);
            let count = d.detail.hosts.len();
            s.ui(a + 82., y + 26., format!("{} 台", count), 13., DIM, false);
            s.btn(
                x + width - 299.,
                y + 18.,
                102.,
                "手动连接",
                Action::New,
                false,
            );
            s.btn(
                x + width - 185.,
                y + 18.,
                104.,
                "添加主机",
                Action::AddHost,
                true,
            );
            s.ui(
                a,
                y + 64.,
                if d.message.is_empty() {
                    "点击主机即可连接。核对指纹后自动使用已保存的密码。"
                } else {
                    d.message
                },
                13.,
                if d.message.is_empty() { QUIET } else { AMBER },
                false,
            );
            s.block(rect(a, y + 96., width - 56., 1.), 0., RULE);
            if count == 0 {
                s.icon(x + width / 2. - 18., y + 179., 36., SERVER, MINT);
                s.ui(
                    x + width / 2. - 48.,
                    y + 232.,
                    "还没有主机",
                    18.,
                    BRIGHT,
                    true,
                );
                s.ui(
                    x + width / 2. - 119.,
                    y + 267.,
                    "点击右上角的「添加主机」保存常用连接",
                    13.,
                    QUIET,
                    false,
                );
            }
            for (i, h) in d
                .detail
                .hosts
                .iter()
                .skip(page * PAGE_SIZE)
                .take(PAGE_SIZE)
                .enumerate()
            {
                let yy = y + 101. + i as f32 * 62.;
                let is_key = h.profile.key_file.is_some();
                s.block(rect(a, yy + 12., 34., 34.), 8., 0x253744);
                s.icon(a + 8., yy + 20., 18., SERVER, MINT);
                s.ui(a + 47., yy + 6., short(&h.name, 31), 14., BRIGHT, true);
                s.text(
                    rect(a + 47., yy + 30., 267., 20.),
                    short(&h.profile.address(), 34),
                    12.,
                    QUIET,
                    true,
                    false,
                );
                s.ui(
                    a + 311.,
                    yy + 18.,
                    if is_key { "私钥" } else { "密码" },
                    12.,
                    DIM,
                    false,
                );
                s.hit(rect(a, yy, 348., 58.), Action::ConnectHost(h.id));
                s.ui(a + 361., yy + 18., "编辑", 13., QUIET, false);
                s.hit(rect(a + 350., yy + 11., 48., 36.), Action::EditHost(h.id));
                s.ui(a + 416., yy + 18., "删除", 13., QUIET, false);
                s.hit(rect(a + 405., yy + 11., 48., 36.), Action::RemoveHost(h.id));
                s.btn(
                    a + 476.,
                    yy + 11.,
                    92.,
                    "连接",
                    Action::ConnectHost(h.id),
                    false,
                );
                s.block(rect(a, yy + 59., width - 56., 1.), 0., RULE);
            }
            if count > PAGE_SIZE {
                if page > 0 {
                    s.btn(a, bottom, 80., "上一页", Action::Page(page - 1), false)
                }
                s.ui(
                    a + 98.,
                    bottom + 7.,
                    format!("{} / {}", page + 1, count.div_ceil(PAGE_SIZE)),
                    13.,
                    QUIET,
                    false,
                );
                if (page + 1) * PAGE_SIZE < count {
                    s.btn(
                        a + 162.,
                        bottom,
                        80.,
                        "下一页",
                        Action::Page(page + 1),
                        false,
                    )
                }
            }
            s.btn(x + width - 110., bottom, 82., "完成", Action::Cancel, false);
        }
        Remove(_) => {
            s.ui(a, y + 66., short(d.detail.name, 46), 14., BRIGHT, true);
            s.ui(
                a,
                y + 98.,
                if d.message.is_empty() {
                    "仅删除主机设置，保留指纹、本机保存的密码和已打开的会话。"
                } else {
                    d.message
                },
                13.,
                QUIET,
                false,
            );
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(x + 380., bottom, 102., "删除", Action::ConfirmRemove, true);
        }
        ForgetPassword => {
            s.ui(
                a,
                y + 66.,
                short(&d.detail.forget_address, 50),
                14.,
                BRIGHT,
                true,
            );
            s.ui(
                a,
                y + 98.,
                "将删除 TideTTY 在本机保存的该账号密码，当前会话不受影响。",
                13.,
                QUIET,
                false,
            );
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(
                x + 380.,
                bottom,
                102.,
                "忘记密码",
                Action::ConfirmForget,
                true,
            );
        }
        Quit | CloseWindow => {
            let (msg, label) = if d.panel == Quit {
                (
                    format!(
                        "将关闭全部 {} 个窗口，并断开所有 SSH 会话。",
                        d.detail.windows
                    ),
                    "全部退出",
                )
            } else {
                (
                    format!(
                        "将关闭此窗口的 {} 个标签页，断开其中的 SSH 会话。",
                        d.detail.tab_count
                    ),
                    "关闭窗口",
                )
            };
            s.ui(a, y + 67., msg, 14., FG, true);
            s.ui(
                a,
                y + 99.,
                "请先保存远程工作。只关闭当前标签页可使用 ⌘W。",
                13.,
                QUIET,
                false,
            );
            s.btn(x + 260., bottom, 86., "取消", Action::Cancel, false);
            s.btn(x + 356., bottom, 126., label, Action::End, true);
        }
        New => {
            let form = d.detail.form;
            let auth = d.detail.auth;
            if form == FormKind::Quick {
                s.icon(x + 330., y + 27., 16., SERVER, MINT);
                s.ui(x + 352., y + 24., "选择主机", 13., MINT, true);
                s.hit(rect(x + 320., y + 16., 101., 38.), Action::Hosts);
            }
            let start = y + 136.;
            for &i in form.inputs(auth) {
                let (label, dx, dy, w) = match i {
                    5 => ("名称", 0., y + 64., 454.),
                    0 => ("主机地址", 0., start, 338.),
                    1 => ("端口", 354., start, 100.),
                    2 => ("用户名", 0., start + 72., 454.),
                    3 => ("私钥路径", 0., start + 194., 454.),
                    4 => ("密码", 0., start + 194., 454.),
                    _ => unreachable!(),
                };
                s.ui(a + dx, dy, label, 13., FG, true);
                s.add(rect(a + dx, dy + 25., w, 36.), Shape::Field(i));
            }
            let ty = start + 145.;
            s.ui(a, ty + 7., "认证方式", 13., FG, true);
            s.block(rect(a + 84., ty, 192., 36.), 8., 0x111824);
            for (i, (kind, label)) in [(Auth::Password, "密码"), (Auth::Key, "私钥")]
                .into_iter()
                .enumerate()
            {
                let dx = a + 87. + i as f32 * 93.;
                let r = rect(dx, ty + 3., 93., 30.);
                if auth == kind {
                    s.block(r, 6., 0x254340)
                }
                s.ui(
                    dx + 33.,
                    ty + 7.,
                    label,
                    13.,
                    if auth == kind { MINT } else { QUIET },
                    true,
                );
                s.hit(r, Action::Choose(kind));
            }
            if !form.save_only() && auth == Auth::Password {
                remember_box(s, a + 306., ty + 7., d.detail.remember);
                s.ui(a + 397., start + 194., "忘记密码", 13., QUIET, false);
                s.hit(
                    rect(a + 391., start + 189., 68., 29.),
                    Action::ForgetPassword,
                );
            }
            if matches!(form, FormKind::Edit(_)) && auth == Auth::Password {
                s.ui(a + 397., start + 205., "忘记密码", 13., QUIET, false);
                s.hit(
                    rect(a + 391., start + 200., 68., 30.),
                    Action::ForgetPassword,
                );
            }
            if form.save_only() && auth == Auth::Password {
                s.icon(a, start + 207., 18., SHIELD, MINT);
                s.ui(
                    a + 26.,
                    start + 205.,
                    "连接时勾选「记住密码」，TideTTY 会在本机加密保存。",
                    13.,
                    QUIET,
                    false,
                );
            }
            let hint = match (auth, form.save_only()) {
                (Auth::Key, _) => "只记录所选私钥的路径。核对主机后可输入私钥口令。",
                (Auth::Password, true) => "名称留空时将使用用户名和主机地址。",
                (Auth::Password, false) if d.detail.remember => REMEMBER_HINT,
                (Auth::Password, false) => "保存过密码可留空，核对指纹后会自动登录。",
            };
            s.ui(
                a,
                bottom - 36.,
                if d.message.is_empty() {
                    hint.to_string()
                } else {
                    short(d.message, 60)
                },
                13.,
                if d.message.is_empty() { QUIET } else { RED },
                false,
            );
            if form == FormKind::Quick {
                s.btn(
                    a,
                    bottom,
                    108.,
                    if auth == Auth::Password && d.detail.remember {
                        "保存并连接"
                    } else {
                        "保存主机"
                    },
                    Action::SaveHost,
                    false,
                );
            }
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(
                x + 380.,
                bottom,
                102.,
                if form.save_only() { "保存" } else { "连接" },
                Action::Submit,
                true,
            );
        }
        Verify => {
            s.ui(
                a,
                y + 98.,
                format!("主机密钥  ·  {}", short(d.algorithm, 38)),
                13.,
                QUIET,
                false,
            );
            s.text(
                rect(a, y + 126., 454., 26.),
                d.fingerprint,
                13.,
                MINT,
                true,
                true,
            );
            s.ui(
                a,
                y + 166.,
                "请通过可信渠道核对完整指纹。无法确认时，请取消连接。",
                13.,
                FG,
                false,
            );
            if d.detail.remember {
                s.ui(
                    a,
                    y + 190.,
                    "选择「仅本次」时不会保存密码。",
                    13.,
                    QUIET,
                    false,
                );
            }
            s.btn(a, bottom, 80., "取消", Action::Cancel, false);
            s.btn(x + 237., bottom, 97., "仅本次", Action::Once, false);
            s.btn(x + 345., bottom, 137., "信任并保存", Action::Save, true);
        }
        Password | Passphrase => {
            s.add(rect(a, y + 97., 454., 36.), Shape::Field(4));
            if d.panel == Password && d.detail.can_remember {
                remember_box(s, a, y + 175., d.detail.remember);
                s.ui(a + 102., y + 175., REMEMBER_HINT, 13., QUIET, false);
            }
            s.ui(
                a,
                y + 141.,
                if d.panel == Passphrase {
                    "仅用于本次解锁私钥，未加密的私钥可以留空。"
                } else if !d.message.is_empty() {
                    d.message
                } else if d.detail.can_remember {
                    "请输入此账号的登录密码。"
                } else {
                    "仅本次信任，不会读取或保存密码。"
                },
                13.,
                QUIET,
                false,
            );
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(x + 380., bottom, 102., "继续", Action::Submit, true);
        }
        Help => {
            for (i, (key, label)) in [
                ("⌘ T", "新建标签并选择主机"),
                ("⌘ N", "手动连接，保留当前会话"),
                ("⌘ 1 – 9", "切换到指定标签页，9 为最后一个"),
                ("Ctrl Tab", "下一个标签页，按住 ⇧ 则向前切换"),
                ("⌘ ⇧ N", "打开独立窗口"),
                ("⌘ K", "主机列表"),
                ("⌘ ⇧ P", "端口转发"),
                ("⌘ ⇧ F", "打开或收起 SFTP 文件面板"),
                ("⌘ 点击", "预览图片或 PDF，其他路径打开 SFTP"),
                ("⌘ B", "显示或收起侧边栏"),
                ("⌘ C  /  ⌘ ⇧ C", "复制选区 / 复制当前屏幕"),
                ("⌘ V", "粘贴多行文本或截图"),
                ("⌘ W", "关闭当前标签页"),
                ("⌘ /", "快捷键"),
                ("⌘ ,", "设置"),
                ("⌘ O", "打开远程路径或预览选中的文件"),
                ("Esc", "关闭对话框或取消连接"),
            ]
            .into_iter()
            .enumerate()
            {
                let dy = y + 59. + 22. * i as f32;
                s.ui(a, dy, label, 14., FG, false);
                s.ui(a + 304., dy, key, 14., MINT, true)
            }
            s.btn(x + 380., bottom, 102., "完成", Action::Cancel, true);
        }
        Connecting => {
            s.ui(a, y + 95., short(d.message, 60), 13., QUIET, false);
            s.btn(x + 380., bottom, 102., "取消", Action::Cancel, false)
        }
        End => {
            s.ui(
                a,
                y + 96.,
                "当前终端会关闭，未保存的远程工作可能丢失。",
                13.,
                QUIET,
                false,
            );
            s.btn(x + 285., bottom, 83., "取消", Action::Cancel, false);
            s.btn(x + 380., bottom, 102., "断开", Action::End, true);
        }
        Error => {
            for (i, chunk) in d
                .message
                .chars()
                .collect::<Vec<_>>()
                .chunks(32)
                .take(7)
                .enumerate()
            {
                s.ui(
                    a,
                    y + 96. + 22. * i as f32,
                    chunk.iter().collect::<String>(),
                    13.,
                    RED,
                    false,
                )
            }
            s.btn(x + 380., bottom, 102., "关闭", Action::Cancel, true);
        }
    }
    for item in &mut s.nodes[base..] {
        item.opacity = d.progress
    }
}
#[cfg(test)]
mod tab_tests {
    use super::*;

    #[test]
    fn duplicate_host_numbers_follow_names_across_overflow_and_close() {
        let labels = |names: &[&str], active_tab| {
            let mut tabs: Vec<_> = names
                .iter()
                .enumerate()
                .map(|(id, name)| TabInfo::new(id as u64, (*name).into(), TabState::Live))
                .collect();
            number_tabs(&mut tabs);
            let mut scene = Scene::default();
            tab_bar(
                &mut scene,
                300.,
                784.,
                &Chrome {
                    first_tab: None,
                    preview_phase: None,
                    share: ShareBadge::Off,
                    forwards: 0,
                    tabs: &tabs,
                    active_tab,
                    recent: &[],
                    remote: None,
                    notice: "",
                },
                true,
            );
            scene
                .nodes
                .into_iter()
                .filter_map(|n| match n.shape {
                    Shape::Label {
                        value, size: 13., ..
                    } => Some(value),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let names = ["dev", "GPU", "dev", "DB", "dev"];
        assert_eq!(labels(&names, 0), ["dev(1)", "GPU", "dev(2)"]);
        assert_eq!(labels(&names, 4), ["dev(2)", "DB", "dev(3)"]);
        assert_eq!(labels(&names[..2], 0), ["dev", "GPU"]);
        assert_eq!(labels(&names[..1], 0), ["dev"]);
        assert_eq!(labels(&["dev"; 12], 11), ["dev(10)", "dev(11)", "dev(12)"]);
        assert!(tab_label("实验室工作站", 12, 7).ends_with("(12)"));
    }

    #[test]
    fn selected_tab_and_its_neighbours_remain_reachable_without_colliding() {
        let tabs: Vec<_> = (0..25)
            .map(|i| {
                TabInfo::new(
                    100 + i,
                    format!("login@very-long-host-name-{i:02}"),
                    TabState::Live,
                )
            })
            .collect();
        let host = Profile::parse("example.invalid", "22", "guest", "").unwrap();
        for (width, height) in [(880., 580.), (1140., 710.), (1920., 1080.), (3840., 2160.)] {
            for drawer in [0., 0.5, 1.] {
                let l = Layout::new(width, height, drawer);
                for count in [1, 3, 5, tabs.len()] {
                    for active in &tabs[..count] {
                        let s = frame(
                            l,
                            Chrome {
                                first_tab: None,
                                preview_phase: None,
                                share: ShareBadge::Off,
                                forwards: 0,
                                tabs: &tabs[..count],
                                active_tab: active.id,
                                recent: &[],
                                remote: Some(&host),
                                notice: "",
                            },
                        );
                        let mut right = l.side.max(80.);
                        let mut visible = Vec::new();
                        for &(r, action) in &s.hits {
                            if r.y >= HEAD || action == Action::TitleBar {
                                continue;
                            }
                            assert!(r.x >= right - 0.01 && r.x + r.w <= width, "{action:?}");
                            assert!(r.y >= 0. && r.y + r.h <= HEAD && r.w > 0.);
                            right = r.x + r.w;
                            if let Action::CloseTab(id) = action {
                                visible.push(id);
                            }
                        }
                        assert!(visible.contains(&active.id));
                        let hit = |action| s.hits.iter().any(|(_, a)| *a == action);
                        assert!(
                            hit(Action::NewTab) && hit(Action::Copy) && hit(Action::Disconnect)
                        );
                        assert!(visible.iter().all(|&id| hit(Action::SelectTab(id))));
                        if visible[0] > tabs[0].id {
                            assert!(hit(Action::SelectTab(visible[0] - 1)));
                        }
                        let last = *visible.last().unwrap();
                        if last < tabs[count - 1].id {
                            assert!(hit(Action::SelectTab(last + 1)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn duplicate_names_and_wide_titles_fit_between_status_and_close() {
        let mut tabs: Vec<_> = (1..=3)
            .map(|id| {
                TabInfo::new(
                    id,
                    "实验室终端@development.example.invalid".into(),
                    TabState::Live,
                )
            })
            .collect();
        number_tabs(&mut tabs);
        let mut s = Scene::default();
        tab_bar(
            &mut s,
            300.,
            784.,
            &Chrome {
                first_tab: None,
                preview_phase: None,
                share: ShareBadge::Off,
                forwards: 0,
                tabs: &tabs,
                active_tab: 2,
                recent: &[],
                remote: None,
                notice: "",
            },
            true,
        );
        let mut titles = std::collections::HashSet::new();
        for n in &s.nodes {
            if let Shape::Label {
                value, size: 13., ..
            } = &n.shape
            {
                assert!(value.contains('…'));
                assert!(width(value) as f32 * 8. <= n.r.w);
                assert!(titles.insert(value));
            }
        }
        assert_eq!(titles.len(), 3);
        assert_eq!(tab_caption("开发机", 6), "开发机");
        assert!(tab_caption("username@worker-07", 10).ends_with("-07"));
    }

    #[test]
    fn short_tabs_hug_their_titles_and_keep_independent_edges() {
        let tabs = [
            TabInfo::new(1, "lab".into(), TabState::Live),
            TabInfo::new(2, "研发组".into(), TabState::Live),
            TabInfo::new(3, "long-name-with-a-unique-ending".into(), TabState::Live),
        ];
        let mut s = Scene::default();
        tab_bar(
            &mut s,
            300.,
            966.,
            &Chrome {
                tabs: &tabs,
                active_tab: 2,
                recent: &[],
                remote: None,
                notice: "",
                first_tab: None,
                preview_phase: None,
                share: ShareBadge::Off,
                forwards: 0,
            },
            true,
        );
        let cards = s
            .nodes
            .iter()
            .filter_map(|n| {
                if let Shape::Surface { fill, border, .. } = n.shape {
                    Some((n.r, fill, border))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), 3);
        assert!(cards[0].0.w < cards[1].0.w && cards[1].0.w < cards[2].0.w && cards[2].0.w < 200.);
        assert!(
            cards
                .windows(2)
                .all(|c| c[0].0.x + c[0].0.w + TAB_GAP <= c[1].0.x)
        );
        assert_ne!(cards[0].1, cards[1].1);
        assert_ne!(cards[0].2, cards[1].2);
        let numbers = s
            .nodes
            .iter()
            .filter_map(|n| match &n.shape {
                Shape::Label {
                    value, size: 11., ..
                } => Some(value.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(numbers, ["1", "2", "3"]);
    }

    #[test]
    fn codex_glint_moves_only_on_running_tabs_and_respects_motion() {
        let mut tabs = [
            TabInfo::new(1, "local".into(), TabState::Live),
            TabInfo::new(2, "worker".into(), TabState::Live),
        ];
        tabs[0].busy = true;
        for theme in Theme::ALL {
            let draw = |phase, motion| {
                let mut s = Scene {
                    theme,
                    ..Scene::default()
                };
                tab_bar(
                    &mut s,
                    300.,
                    966.,
                    &Chrome {
                        tabs: &tabs,
                        active_tab: 2,
                        recent: &[],
                        remote: None,
                        notice: "",
                        first_tab: None,
                        preview_phase: Some(phase),
                        share: ShareBadge::Off,
                        forwards: 0,
                    },
                    motion,
                );
                let mut trail = Vec::new();
                let mut titles = Vec::new();
                for n in &s.nodes {
                    match n.shape {
                        Shape::Block { .. } if n.r.h < 5. => {
                            let p = n.r;
                            assert!(p.x >= 299.99 && p.x + p.w <= 417.01);
                            assert!(p.y >= 12.99 && p.y + p.h <= 43.01);
                            trail.push((p.x, p.y));
                        }
                        Shape::Label {
                            color, size: 13., ..
                        } => titles.push(color),
                        _ => (),
                    }
                }
                (trail, titles)
            };
            let (start, first) = draw(0., true);
            let (next, second) = draw(0.25, true);
            assert!(!start.is_empty() && start != next);
            assert_eq!(first[0], second[0]);
            assert_eq!(first[1], second[1]);
            assert_eq!(draw(0., false), draw(0.3, false));
            assert!(draw(0., false).0.is_empty());
            assert_eq!(draw(0., false).1[0], color(theme, MINT));
            for i in 0..=64 {
                draw(i as f32 / 64., true);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_proxy_action_has_its_own_row_and_dialog_at_all_window_sizes() {
        let host = Profile::parse("example.invalid", "22", "guest", "").unwrap();
        let recent = [Recent {
            name: "示例".into(),
            profile: host.clone(),
        }];
        let tabs = [TabInfo::new(1, "计算集群".into(), TabState::Live)];
        for (w, h) in [(880., 580.), (1140., 710.), (3840., 2160.)] {
            let layout = Layout::new(w, h, 1.);
            for (remote, share) in [
                (None, ShareBadge::Off),
                (Some(&host), ShareBadge::Off),
                (Some(&host), ShareBadge::On),
                (Some(&host), ShareBadge::Recover),
            ] {
                let mut scene = frame(
                    layout,
                    Chrome {
                        first_tab: None,
                        preview_phase: None,
                        share,
                        forwards: 1,
                        tabs: &tabs,
                        active_tab: 1,
                        recent: &recent,
                        remote,
                        notice: "",
                    },
                );
                let area = |action| scene.hits.iter().find(|(_, a)| *a == action).unwrap().0;
                let options = area(Action::ShareOptions);
                let label = |text: &str| {
                    scene.nodes.iter().any(
                        |node| matches!(&node.shape, Shape::Label { value, .. } if value == text),
                    )
                };
                assert!(label("共享本机代理"));
                assert_eq!(label("选主机"), remote.is_none());
                assert!(options.y >= area(Action::Forward(ForwardAction::Open)).y + options.h);
                assert!(options.y + options.h <= area(Action::Recent(0)).y);
                if remote.is_none() {
                    assert!(!scene.hits.iter().any(|(_, a)| *a == Action::ToggleShare));
                    continue;
                }
                let toggle = area(Action::ToggleShare);
                assert!(options.x + options.w <= toggle.x && toggle.x + toggle.w <= layout.side);
                overlay(
                    &mut scene,
                    layout,
                    Dialog {
                        panel: Panel::Share,
                        detail: Detail {
                            share,
                            share_online: true,
                            ..Default::default()
                        },
                        progress: 1.,
                        address: &host.address(),
                        message: "",
                        algorithm: "",
                        fingerprint: "",
                    },
                );
                let mut hits = scene.hits.iter().filter(|(_, a)| *a == Action::ToggleShare);
                let (button, _) = hits.next().unwrap();
                assert!(
                    hits.next().is_none()
                        && button.x > layout.side
                        && button.x + button.w < w
                        && button.y + button.h < h
                );
            }
        }
    }
    #[test]
    fn workspace_surfaces_keep_their_gutters_and_grid_at_all_widths() {
        let l = Layout::new(1140., 710., 1.);
        assert_eq!((l.cols, l.rows), (94, 24));
        for (w, h) in [(880., 580.), (1140., 710.), (1920., 1080.), (3840., 2160.)] {
            for open in [0., 0.125, 0.5, 0.875, 1.] {
                let l = Layout::new(w, h, open);
                let side = l.sidebar();
                let strip = l.strip();
                let body = l.workspace();
                assert_eq!(side.x + side.w + GAP, body.x);
                assert_eq!((side.y, side.h), (body.y, body.h));
                assert_eq!(strip.y + strip.h + GAP, body.y);
                assert!(strip.x >= 80. && strip.x >= body.x);
                assert!((strip.x + strip.w - body.x - body.w).abs() < 0.01);
                assert_eq!(body.x + body.w + GAP, w);
                assert_eq!(body.y + body.h + GAP, h);
                for size in [11, 15, 22, 24] {
                    let l = l.configured(
                        Settings {
                            size,
                            ..Settings::default()
                        },
                        size as f32 * 0.61,
                    );
                    let clip = l.content_bounds();
                    let focus = l.terminal_bounds();
                    assert!(clip.x >= body.x + 15. && clip.y >= body.y + 15.);
                    assert!(l.ox + l.cols as f32 * l.cw <= w - GAP - 15. + 0.01);
                    assert!(l.oy + l.rows as f32 * l.lh <= h - FOOT - 12.);
                    assert!(!focus.contains(body.x - 1., body.y + 50.));
                    assert!(!focus.contains(body.x + 24., h - FOOT));
                    assert!(focus.contains(clip.x, clip.y));
                }
            }
        }
    }

    #[test]
    fn full_prompt_wraps_the_cursor_inside_the_terminal() {
        let l = Layout::new(880., 580., 1.);
        let mut d = Demo::new();
        let used = d
            .prompt()
            .0
            .iter()
            .map(|(_, text)| width(text))
            .sum::<usize>();
        d.write(&"a".repeat(l.cols as usize - used));
        let mut scene = Scene::default();
        welcome(&mut scene, l, &d);
        let cursor = scene.cursor.unwrap();
        assert_eq!(cursor.x, l.ox);
        assert!(cursor.y + cursor.h <= l.h - FOOT - 12.);
    }

    #[test]
    fn modal_excludes_background_hits() {
        let l = Layout::new(880., 580., 1.);
        let mut s = frame(
            l,
            Chrome {
                first_tab: None,
                preview_phase: None,
                share: ShareBadge::Off,
                forwards: 0,
                tabs: &[],
                active_tab: 0,
                recent: &[],
                remote: None,
                notice: "",
            },
        );
        overlay(
            &mut s,
            l,
            Dialog {
                detail: Detail::default(),
                panel: Panel::Verify,
                progress: 1.,
                address: "test",
                message: "",
                algorithm: "ed25519",
                fingerprint: "abc",
            },
        );
        assert!(s.hits.iter().all(|(_, a)| matches!(
            a,
            Action::Once
                | Action::Save
                | Action::Cancel
                | Action::NewTab
                | Action::SelectTab(_)
                | Action::CloseTab(_)
        )));
    }
    #[test]
    fn demo_scroll_limits() {
        for h in [580., 640., 740., 1024.] {
            let l = Layout::new(880., h, 1.);
            let mut s = Scene::default();
            let mut d = Demo::new();
            d.write(&"字".repeat(99));
            welcome(&mut s, l, &d);
            assert!(s.cursor.unwrap().y + 20. <= h - FOOT);
            d.offset = usize::MAX;
            welcome(&mut s, l, &d);
        }
    }

    #[test]
    fn reconnect_fits_the_workspace_and_keeps_verification_errors_visible() {
        let reason = format!(
            "主机密钥已变化，已阻止连接。已保存 SHA256:{}，收到 SHA256:{}。请向管理员核实。",
            "x".repeat(43),
            "y".repeat(43)
        );
        for (w, h) in [(880., 580.), (1140., 710.), (3840., 2160.)] {
            for open in [0., 1.] {
                let l = Layout::new(w, h, open);
                let area = l.content_bounds();
                let mut s = Scene::default();
                let address = format!("guest@{}.example:2222", "a".repeat(60));
                reconnect(&mut s, l, &"开发".repeat(50), &address, &reason);
                assert!(s.cursor.is_none());
                assert_eq!(s.hits.len(), 2);
                for (r, action) in &s.hits {
                    assert!(matches!(
                        action,
                        Action::CloseDisconnected | Action::Reconnect
                    ));
                    assert!(area.contains(r.x, r.y) && area.contains(r.x + r.w, r.y + r.h));
                }
                let labels: String = s
                    .nodes
                    .iter()
                    .filter_map(|n| match &n.shape {
                        Shape::Label { value, .. } => Some(value.as_str()),
                        _ => None,
                    })
                    .collect();
                assert!(labels.contains(&reason) && labels.contains(".example:2222"));
                assert!(labels.contains("关闭标签") && labels.contains("重新连接"));
            }
        }
    }
    #[test]
    fn long_identity_changes_are_not_elided() {
        let mut scene = Scene::default();
        let message = format!(
            "主机密钥已变化，已阻止连接。已保存 SHA256:{}，收到 SHA256:{}。请向管理员核实。",
            "a".repeat(43),
            "b".repeat(43)
        );
        overlay(
            &mut scene,
            Layout::new(880., 580., 1.),
            Dialog {
                detail: Detail::default(),
                panel: Panel::Error,
                progress: 1.,
                address: "user@host",
                message: &message,
                algorithm: "",
                fingerprint: "",
            },
        );
        let visible: String = scene
            .nodes
            .into_iter()
            .filter_map(|n| match n.shape {
                Shape::Label {
                    color: RED, value, ..
                } => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(visible, message)
    }
    #[test]
    fn button_bounds_fit() {
        for panel in [
            Panel::Share,
            Panel::Paste {
                lines: 65536,
                trailing: true,
            },
            Panel::Hosts,
            Panel::Settings,
            Panel::Quit,
            Panel::CloseWindow,
            Panel::ForgetPassword,
            Panel::Remove(1),
            Panel::New,
            Panel::Verify,
            Panel::Connecting,
            Panel::Help,
            Panel::End,
            Panel::Password,
            Panel::Passphrase,
            Panel::Error,
        ] {
            let l = Layout::new(880., 580., 1.);
            let mut scene = Scene::default();
            overlay(
                &mut scene,
                l,
                Dialog {
                    detail: Detail::default(),
                    panel,
                    progress: 1.,
                    address: "guest",
                    message: "",
                    algorithm: "",
                    fingerprint: "",
                },
            );
            assert!(
                scene
                    .hits
                    .iter()
                    .all(|(r, _)| r.x >= 0. && r.y >= 0. && r.x + r.w <= l.w && r.y + r.h <= l.h)
            );
        }
    }
}
