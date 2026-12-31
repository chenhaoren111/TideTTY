//! Build with rustc alone. The SVG includes simulated window controls and field hints.
#![allow(dead_code)]
#[path = "../src/demo.rs"]
mod demo;
#[path = "../src/files.rs"]
mod files;
#[path = "../src/design.rs"]
mod design;
#[path = "../src/motion.rs"]
mod motion;
#[path = "../src/palette.rs"]
mod palette;
#[path = "../src/protocol.rs"]
mod protocol;
#[path = "../src/settings.rs"]
mod settings;
use design::*;
use motion::Spring;
use std::{fmt::Write, path::Path};
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn render(open: f32, modal: f32) -> String {
    view(open, modal, Panel::New, protocol::Auth::Password)
}
fn view(open: f32, modal: f32, panel: Panel, auth: protocol::Auth) -> String {
    scene_preview(
        open,
        modal,
        panel,
        auth,
        Section::General,
        settings::Settings::default(),
    )
}
fn scene_preview(
    open: f32,
    modal: f32,
    panel: Panel,
    auth: protocol::Auth,
    section: Section,
    options: settings::Settings,
) -> String {
    let l = Layout::new(1140., 710., open).configured(options, CW * f32::from(options.size) / 15.);
    let mut tabs = Vec::new();
    if modal > 0. && panel == Panel::Hosts && open == 0. {
        for id in 1..=3 {
            tabs.push(TabInfo::new(id, "dev".into(), TabState::Live));
        }
    }
    let (title, state) = if modal > 0. && panel != Panel::Settings {
        (
            if panel == Panel::Hosts {
                "选择主机"
            } else {
                "新建连接"
            },
            TabState::Draft,
        )
    } else {
        ("主页", TabState::Demo)
    };
    let active_tab = tabs.len() as u64 + 1;
    tabs.push(TabInfo::new(active_tab, title.into(), state));
    number_tabs(&mut tabs);
    let mut scene = frame(
        l,
        Chrome {
            first_tab: None,
            preview_phase: Some(0.),
                share: ShareBadge::Off,
            forwards: 0,
            tabs: &tabs,
            active_tab,
            recent: &[],
            remote: None,
            notice: "",
        },
    );
    welcome(&mut scene, l, &demo::Demo::new());
    if modal > 0. {
        let hosts = [
            (
                if open == 0. { "dev" } else { "实验室集群" },
                "login.example.org",
                "guest",
                "",
            ),
            ("分析服务器", "compute.example.org", "research", "~/key"),
            ("文件服务器", "storage.example.org", "guest", ""),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (name, address, user, key))| protocol::SavedHost {
            id: id as i64,
            name: name.into(),
            profile: protocol::Profile::parse(address, "22", user, key).unwrap(),
        })
        .collect::<Vec<_>>();
        overlay(
            &mut scene,
            l,
            Dialog {
                panel,
                detail: Detail {
                    auth,
                    section,
                    remember: auth == protocol::Auth::Password && open == 0.,
                    hosts: &hosts,
                    ..Default::default()
                },
                progress: modal,
                address: "",
                message: "",
                algorithm: "",
                fingerprint: "",
            },
        )
    }
    svg(scene)
}

enum WorkspaceView {
    Terminal,
    Disconnected,
    Share,
    ShareManual,
    Files,
    Forwards,
    Glow(f32),
}

fn example_forwards() -> ForwardList {
    use protocol::{ForwardKind, ForwardSpec};
    let rows = [
        (
            ForwardKind::Local,
            "18888",
            "lab.example",
            "8888",
            ForwardStatus::On,
        ),
        (
            ForwardKind::Remote,
            "13000",
            "127.0.0.1",
            "3000",
            ForwardStatus::Off,
        ),
        (ForwardKind::Dynamic, "1080", "", "", ForwardStatus::On),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (kind, port, host, target, status))| ForwardRow {
        id: i as i64 + 1,
        spec: ForwardSpec::parse(kind, port, host, target).unwrap(),
        status,
        attempt: i as u64 + 1,
    })
    .collect();
    ForwardList {
        rows,
        ..Default::default()
    }
}

fn workspace_preview(theme: settings::Theme, view: WorkspaceView) -> String {
    let show_files = matches!(view, WorkspaceView::Files);
    let sharing = matches!(view, WorkspaceView::Share);
    let manual = matches!(view, WorkspaceView::ShareManual);
    let share = if sharing { ShareBadge::On } else { ShareBadge::Off };
    let status = if sharing { "HTTP · 远端 127.0.0.1:41001 → Mac 127.0.0.1:7890" } else { "" };
    let forwards = match view {
        WorkspaceView::Terminal | WorkspaceView::Disconnected | WorkspaceView::Share | WorkspaceView::ShareManual => ForwardList::default(),
        _ => example_forwards(),
    };
    let phase = match view {
        WorkspaceView::Glow(phase) => phase,
        _ => 0.16,
    };
    let options = settings::Settings {
        theme,
        ..Default::default()
    };
    let layout = Layout::new(1140., 710., 1.)
        .configured(options, CW)
        .with_files(show_files);
    let mut tabs = [
        TabInfo::new(1, "计算集群".into(), TabState::Live),
        TabInfo::new(2, "计算集群".into(), TabState::Live),
        TabInfo::new(3, "文件服务器".into(), TabState::Live),
    ];
    number_tabs(&mut tabs);
    let offline = matches!(view, WorkspaceView::Disconnected);
    if offline {
        tabs[1].state = TabState::Disconnected;
    }
    tabs[0].busy = matches!(view, WorkspaceView::Files | WorkspaceView::Glow(_));
    let recent = ["tide.example", "files.example", "gpu04.example"]
        .into_iter()
        .zip(["计算集群", "文件服务器", "GPU 04"])
        .map(|(host, name)| protocol::Recent {
            name: name.into(),
            profile: protocol::Profile::parse(host, "22", "guest", "").unwrap(),
        })
        .collect::<Vec<_>>();
    let mut scene = frame(
        layout,
        Chrome {
            first_tab: None,
            preview_phase:Some(phase),
            share,
            forwards: forwards.count(),
            tabs: &tabs,
            active_tab: 2,
            recent: &recent,
            remote: (!offline).then_some(&recent[0].profile),
            notice: status,
        },
    );
    if offline {
        reconnect(&mut scene, layout, &recent[0].name, &recent[0].profile.address(), "连接已中断，请检查网络或服务器状态。");
        return svg(scene);
    }
    if matches!(view, WorkspaceView::Glow(_)) {
        // Use the actual workspace strip, excluding the title bar's left margin.
        scene.nodes.retain(|n| n.r.y < HEAD);
        return svg_region(scene, 244, 896, 56);
    }
    let mut terminal = demo::Demo::new();
    terminal.art = false;
    if show_files {
        use files::{Browser, Entry, Kind};
        let b = Browser {
            open: true,
            path: "/home/guest/work".into(),
            entries: [
                ("demo-app", None),
                ("docs", None),
                ("notebooks", None),
                ("results", None),
                ("config.toml", Some(721)),
                ("samples.tsv", Some(34215)),
                ("train.py", Some(15890)),
            ]
            .into_iter()
            .map(|(name, size)| Entry {
                name: name.into(),
                kind: if size.is_none() {
                    Kind::Directory
                } else {
                    Kind::File
                },
                size,
            })
            .collect(),
            ..Browser::default()
        };
        file_panel(&mut scene, layout, &b);
        terminal.key("l", true);
        for cmd in ["whoami", "pwd"] {
            terminal.write(cmd);
            terminal.key("enter", false);
        }
    }
    for cmd in ["cd demo-app", "ls", "pwd"] {
        terminal.write(cmd);
        terminal.key("enter", false);
    }
    welcome(&mut scene, layout, &terminal);
    if sharing || manual || matches!(view, WorkspaceView::Forwards) {
        overlay(
            &mut scene,
            layout,
            Dialog {
                panel: if sharing || manual { Panel::Share } else { Panel::Forwards },
                detail: Detail {
                    share,
                    share_online: true,
                    share_form: ShareForm {manual, protocol: ProxyProtocol::Http},
                    forwards: Some(&forwards),
                    ..Default::default()
                },
                progress: 1.,
                address: &recent[0].profile.address(),
                message: status,
                algorithm: "",
                fingerprint: "",
            },
        );
    }
    svg(scene)
}

fn svg(scene: Scene) -> String {
    svg_region(scene, 0, 1140, 710)
}

fn svg_region(scene: Scene, x0: usize, width: usize, height: usize) -> String {
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{x0} 0 {width} {height}"><defs><clipPath id="window"><rect width="1140" height="710" rx="15"/></clipPath></defs><g clip-path="url(#window)">"#,
    );
    for Node {
        r: Rect { x, y, w, h },
        shape,
        opacity,
    } in scene.nodes
    {
        write!(
            out,
            r#"<g transform="translate({x} {y})" opacity="{opacity}">"#
        )
        .unwrap();
        match shape{
            Shape::Surface{radius,fill,border}=>write!(out,r##"<rect x="0.5" y="0.5" width="{}" height="{}" rx="{}" fill="#{fill:06x}" stroke="#{border:06x}"/>"##,w-1.,h-1.,radius-0.5),
            Shape::Block{radius,color}=>write!(out,r##"<rect width="{w}" height="{h}" rx="{radius}" fill="#{color:06x}"/>"##),
            Shape::Vector{view,path,stroke,color}=>{
                let paint=if stroke==0.{format!(r##"fill="#{color:06x}""##)}else{format!(r##"stroke="#{color:06x}" stroke-width="{stroke}" fill="none" stroke-linecap="round" stroke-linejoin="round""##)};
                let scale=if view=="0 0 24 24"{w/24.}else{w/210.};
                write!(out,r#"<path transform="scale({scale})" d="{path}" {paint}/>"#)
            }
            Shape::Label{value,size,color,mono,bold,centered,..}=>{
                let font=if mono{"Menlo, PingFang SC, monospace"}else{"Helvetica Neue, PingFang SC, sans-serif"};
                let weight=if bold{600}else{400};let base=h/2.+size*0.36;let value=escape(&value);
                let align=if centered{format!(r#" x="{}" text-anchor="middle""#,w/2.)}else{String::new()};
                write!(out,r##"<text xml:space="preserve"{align} y="{base}" font-size="{size}" font-family="{font}" font-weight="{weight}" fill="#{color:06x}">{value}</text>"##)
            }
            Shape::Field(i)=>{
                let border=if i==0{"63d4c0"}else{"313949"};
                let color=if i==1{"dce4f2"}else{"8291a8"};
                let value=HINTS[i];
                write!(out,r##"<rect width="{w}" height="{h}" rx="6" fill="#141925" stroke="#{border}"/><text y="23" x="11" font-size="14" font-family="PingFang SC" fill="#{color}">{value}</text>"##)
            }
        }.unwrap();
        out.push_str("</g>");
    }
    for (x, c) in [(23, "ff5f57"), (43, "febc2e"), (63, "28c840")] {
        write!(out, r##"<circle cx="{x}" cy="27" r="6" fill="#{c}"/>"##).unwrap()
    }
    out.push_str("</g></svg>");
    out
}
fn main() -> std::io::Result<()> {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "previews".into());
    let root = Path::new(&dir);
    std::fs::create_dir_all(root)?;
    for (file, view) in [
        ("TideTTY-Reconnect.svg", WorkspaceView::Disconnected),
        ("TideTTY-Proxy.svg", WorkspaceView::Share),
        ("TideTTY-Proxy-Manual.svg", WorkspaceView::ShareManual),
        ("TideTTY-SFTP.svg", WorkspaceView::Files),
        ("TideTTY-Forwards.svg", WorkspaceView::Forwards),
    ] {
        std::fs::write(root.join(file), workspace_preview(settings::Theme::Tide, view))?;
    }
    std::fs::write(root.join("TideTTY.svg"), render(1., 0.))?;
    std::fs::write(root.join("TideTTY-Connect.svg"), render(1., 1.))?;
    std::fs::write(
        root.join("TideTTY-Tabs.svg"),
        view(0., 1., Panel::Hosts, protocol::Auth::Password),
    )?;
    std::fs::write(
        root.join("TideTTY-Hosts.svg"),
        view(1., 1., Panel::Hosts, protocol::Auth::Password),
    )?;
    std::fs::write(
        root.join("TideTTY-Key.svg"),
        view(1., 1., Panel::New, protocol::Auth::Key),
    )?;
    for (name, section, theme) in [
        ("General", Section::General, settings::Theme::Tide),
        ("Appearance", Section::Appearance, settings::Theme::Tide),
        ("Graphite", Section::Appearance, settings::Theme::Graphite),
        ("Daylight", Section::Appearance, settings::Theme::Daylight),
    ] {
        let options = settings::Settings {
            theme,
            ..Default::default()
        };
        std::fs::write(
            root.join(format!("TideTTY-{name}.svg")),
            scene_preview(
                1.,
                1.,
                Panel::Settings,
                protocol::Auth::Password,
                section,
                options,
            ),
        )?;
    }
    for (name, theme) in [
        ("Graphite", settings::Theme::Graphite),
        ("Daylight", settings::Theme::Daylight),
    ] {
        std::fs::write(
            root.join(format!("TideTTY-{name}-Workspace.svg")),
            workspace_preview(theme, WorkspaceView::Terminal),
        )?;
    }
    if std::env::args().any(|v| v == "--glow") {
        // Exclude phase 1 so the first frame does not repeat at the loop point.
        for i in 0..48 {
            let view = WorkspaceView::Glow(i as f32 / 48.);
            std::fs::write(
                root.join(format!("glow{i:03}.svg")),
                workspace_preview(settings::Theme::Tide, view),
            )?;
        }
    }
    if std::env::args().any(|v| v == "--motion") {
        let mut side = Spring::new(1., 0.34);
        let mut modal = Spring::new(0., 0.29);
        for i in 0..144 {
            let t = i as f64 / 30.;
            match i {
                18 => side.go(0., t, false),
                45 => side.go(1., t, false),
                72 => modal.go(1., t, false),
                122 => modal.go(0., t, false),
                _ => {}
            }
            std::fs::write(
                root.join(format!("frame{i:03}.svg")),
                render(side.value(t), modal.value(t)),
            )?;
        }
    }
    Ok(())
}
