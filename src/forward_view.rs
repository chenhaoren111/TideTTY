//! Port forwarding is an explicit action in the selected SSH session.
use super::*;
use crate::protocol::{ForwardKind, ForwardSpec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardAction {
    Open,
    PickHost,
    Mode(ForwardKind),
    Save(bool),
    Edit(i64),
    Reset,
    Start(i64),
    Stop(i64),
    Delete(i64),
    Page(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ForwardStatus {
    Off,
    Starting,
    On,
    Stopping,
}

pub struct ForwardRow {
    pub id: i64,
    pub spec: ForwardSpec,
    pub status: ForwardStatus,
    pub attempt: u64,
}

pub struct ForwardList {
    pub kind: ForwardKind,
    pub rows: Vec<ForwardRow>,
    pub editing: Option<i64>,
    pub page: usize,
    pub error: String,
}

impl Default for ForwardList {
    fn default() -> Self {
        Self {
            kind: ForwardKind::Local,
            rows: Vec::new(),
            editing: None,
            page: 0,
            error: String::new(),
        }
    }
}
impl ForwardList {
    pub const PAGE: usize = 3;
    pub fn last_page(&self) -> usize {
        self.rows.len().saturating_sub(1) / Self::PAGE
    }
    pub fn proxy(&self) -> bool {
        matches!(self.kind, ForwardKind::Dynamic | ForwardKind::Http)
    }
    pub fn count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| matches!(r.status, ForwardStatus::On | ForwardStatus::Stopping))
            .count()
    }
}

const MODES: [(ForwardKind, &str); 4] = [
    (ForwardKind::Local, "本地转发"),
    (ForwardKind::Remote, "远程转发"),
    (ForwardKind::Dynamic, "SOCKS5"),
    (ForwardKind::Http, "HTTP CONNECT"),
];

fn route(spec: &ForwardSpec) -> String {
    let host = if spec.host.contains(':') {
        format!("[{}]", spec.host)
    } else {
        spec.host.clone()
    };
    let port = spec.port;
    match spec.kind {
        ForwardKind::Local => format!("本机 :{port}  →  {host}:{}", spec.target),
        ForwardKind::Remote => format!("远端 :{port}  →  {host}:{}", spec.target),
        ForwardKind::Dynamic => format!("SOCKS5  ·  127.0.0.1:{port}"),
        ForwardKind::Http => format!("HTTP CONNECT  ·  127.0.0.1:{port}"),
    }
}

pub(super) fn draw(s: &mut Scene, x: f32, y: f32, d: &Dialog<'_>) {
    use ForwardAction as F;
    let left = x + 28.;
    let Some(f) = d.detail.forwards else {
        s.ui(
            left,
            y + 68.,
            "选择一台 SSH 主机后，即可为该连接配置转发。",
            14.,
            FG,
            false,
        );
        for (i, (title, description)) in [
            ("本地转发", "从这台 Mac 访问远端服务"),
            ("远程转发", "从远端访问本机服务"),
            ("SOCKS5", "通过 SSH 使用动态代理"),
            ("HTTP CONNECT", "为支持 CONNECT 的应用建立隧道"),
        ]
        .iter()
        .enumerate()
        {
            let col = left + (i % 2) as f32 * 318.;
            let row = y + 106. + (i / 2) as f32 * 55.;
            s.ui(col, row, *title, 13., MINT, true);
            s.ui(col, row + 21., *description, 12., QUIET, false);
        }
        s.btn(
            x + 532.,
            y + 226.,
            120.,
            "选择主机",
            Action::Forward(F::PickHost),
            true,
        );
        return;
    };
    s.text(
        rect(x + 176., y + 25., 420., 22.),
        short(d.address, 49),
        13.,
        QUIET,
        true,
        false,
    );
    s.block(rect(left, y + 66., 624., 38.), 10., BASE);
    for (i, (kind, label)) in MODES.into_iter().enumerate() {
        let x0 = left + 3. + 155. * i as f32;
        let r = rect(x0, y + 69., 153., 32.);
        let selected = kind == f.kind;
        if selected {
            s.block(r, 8., 0x254340);
        }
        let width = if label.is_ascii() { 7.6 } else { 13. };
        s.ui(
            x0 + (153. - label.chars().count() as f32 * width) * 0.5,
            y + 74.,
            label,
            13.,
            if selected { MINT } else { QUIET },
            true,
        );
        s.hit(r, Action::Forward(F::Mode(kind)));
    }
    let reverse = f.kind == ForwardKind::Remote;
    s.ui(
        left,
        y + 115.,
        if reverse {
            "远端监听端口"
        } else {
            "本机监听端口"
        },
        12.,
        QUIET,
        true,
    );
    s.add(rect(left, y + 139., 130., 36.), Shape::Field(7));
    if !f.proxy() {
        s.ui(
            x + 174.,
            y + 115.,
            if reverse {
                "本机侧目标地址"
            } else {
                "远端侧目标地址"
            },
            12.,
            QUIET,
            true,
        );
        s.ui(x + 411., y + 115., "目标端口", 12., QUIET, true);
        s.add(rect(x + 174., y + 139., 223., 36.), Shape::Field(8));
        s.add(rect(x + 411., y + 139., 106., 36.), Shape::Field(9));
    } else {
        s.ui(
            x + 182.,
            y + 119.,
            "由使用代理的应用指定目标地址和端口。",
            13.,
            FG,
            false,
        );
        s.ui(
            x + 182.,
            y + 145.,
            "代理地址为 127.0.0.1，使用 TCP 连接。",
            12.,
            QUIET,
            false,
        );
    }
    s.btn(
        x + 532.,
        y + 139.,
        120.,
        if f.editing.is_some() {
            "更新并启动"
        } else {
            "保存并启动"
        },
        Action::Forward(F::Save(true)),
        true,
    );
    let help = if reverse {
        "请求远端监听 127.0.0.1，实际绑定由 SSH 服务器决定。"
    } else {
        "仅监听本机 127.0.0.1。断开连接后自动停止。"
    };
    if f.error.is_empty() {
        s.ui(left, y + 190., help, 12., DIM, false);
    } else {
        s.text(
            rect(left, y + 190., 399., 22.),
            short(&f.error, 50),
            12.,
            RED,
            false,
            false,
        );
    }
    if f.editing.is_some() {
        s.ui(x + 465., y + 190., "取消编辑", 13., QUIET, false);
        s.hit(
            rect(x + 452., y + 182., 77., 36.),
            Action::Forward(F::Reset),
        );
    }
    s.ui(
        x + 553.,
        y + 190.,
        if f.editing.is_some() {
            "更新规则"
        } else {
            "仅保存规则"
        },
        13.,
        MINT,
        true,
    );
    s.hit(
        rect(x + 532., y + 182., 120., 36.),
        Action::Forward(F::Save(false)),
    );
    s.block(rect(left, y + 226., 624., 1.), 0., RULE);
    s.ui(left, y + 237., "已保存的规则", 14., BRIGHT, true);
    s.ui(
        left + 112.,
        y + 237.,
        format!("{} 条运行中", f.count()),
        12.,
        if f.count() > 0 { MINT } else { DIM },
        false,
    );
    if f.rows.is_empty() {
        s.ui(left, y + 301., "还没有转发规则", 15., FG, true);
        s.ui(
            left,
            y + 330.,
            "填写上方端口并保存。下次连接这台主机时，可以直接启动。",
            13.,
            QUIET,
            false,
        );
    }
    let page = f.page.min(f.last_page());
    for (i, row) in f
        .rows
        .iter()
        .skip(page * ForwardList::PAGE)
        .take(ForwardList::PAGE)
        .enumerate()
    {
        let top = y + 266. + 52. * i as f32;
        let (status, tone) = match row.status {
            ForwardStatus::Off => ("已停止", DIM),
            ForwardStatus::On => ("运行中", MINT),
            ForwardStatus::Starting => ("启动中", AMBER),
            ForwardStatus::Stopping => ("停止中", AMBER),
        };
        if f.editing == Some(row.id) {
            s.block(rect(left, top, 624., 46.), 9., 0x223b40);
        }
        s.dot(left + 5., top + 20., 6., tone);
        s.text(
            rect(left + 22., top + 12., 325., 22.),
            tab_caption(&route(&row.spec), 40),
            13.,
            FG,
            true,
            false,
        );
        s.ui(x + 379., top + 12., status, 12., tone, false);
        if row.status == ForwardStatus::Off {
            for (offset, label, act) in [
                (440., "编辑", F::Edit(row.id)),
                (494., "删除", F::Delete(row.id)),
            ] {
                s.ui(x + offset + 8., top + 12., label, 13., QUIET, false);
                s.hit(rect(x + offset, top + 5., 50., 36.), Action::Forward(act));
            }
            s.btn(
                x + 560.,
                top + 5.,
                92.,
                "启动",
                Action::Forward(F::Start(row.id)),
                false,
            );
        } else if row.status == ForwardStatus::On {
            s.btn(
                x + 560.,
                top + 5.,
                92.,
                "停止",
                Action::Forward(F::Stop(row.id)),
                false,
            );
        }
    }
    s.block(rect(left, y + 426., 624., 1.), 0., RULE);
    if f.last_page() > 0 {
        if page > 0 {
            s.btn(
                left,
                y + 441.,
                78.,
                "上一页",
                Action::Forward(F::Page(page - 1)),
                false,
            );
        }
        s.ui(
            left + 96.,
            y + 448.,
            format!("{} / {}", page + 1, f.last_page() + 1),
            13.,
            QUIET,
            false,
        );
        if page < f.last_page() {
            s.btn(
                left + 150.,
                y + 441.,
                78.,
                "下一页",
                Action::Forward(F::Page(page + 1)),
                false,
            );
        }
    } else {
        s.ui(
            left,
            y + 448.,
            "关闭面板后，转发会继续运行。",
            12.,
            DIM,
            false,
        );
    }
    s.btn(x + 547., y + 441., 105., "完成", Action::Cancel, false);
}
