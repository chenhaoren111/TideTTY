//! Settings share the same draw list, hit testing and animation as the SSH sheets.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    General,
    Appearance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Motion,
    StartHosts,
    Sidebar,
    Recent,
    CopyOnSelect,
    RightClickPaste,
    Theme(Theme),
    Font(FontChoice),
    Size(i8),
    Reset(Section),
}

impl Setting {
    pub fn apply(self, mut value: Settings) -> Settings {
        let defaults = Settings::default();
        match self {
            Self::Motion => value.motion = !value.motion,
            Self::StartHosts => value.start_hosts = !value.start_hosts,
            Self::Sidebar => value.sidebar = !value.sidebar,
            Self::Recent => value.show_recent = !value.show_recent,
            Self::CopyOnSelect => value.copy_on_select = !value.copy_on_select,
            Self::RightClickPaste => value.right_click_paste = !value.right_click_paste,
            Self::Theme(theme) => value.theme = theme,
            Self::Font(font) => value.font = font,
            Self::Size(delta) => {
                value.size = value
                    .size
                    .saturating_add_signed(delta)
                    .clamp(Settings::MIN_SIZE, Settings::MAX_SIZE)
            }
            Self::Reset(Section::General) => {
                value = Settings {
                    theme: value.theme,
                    font: value.font,
                    size: value.size,
                    ..defaults
                }
            }
            Self::Reset(Section::Appearance) => {
                value = Settings {
                    theme: defaults.theme,
                    font: defaults.font,
                    size: defaults.size,
                    ..value
                }
            }
        }
        value
    }
}

const SLIDERS: &str =
    "M3 7h5m4 0h9M3 17h10m4 0h4M12 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M17 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0";
const APPEARANCE: &str = "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 3v18M16 5v14M19 7v10";
const CHECK: &str = "M5 12l4 4 10-10";
const CHEVRON: &str = "M6 9l6 6 6-6";
const MINUS: &str = "M5 12h14";

pub(super) fn draw(s: &mut Scene, l: Layout, x: f32, y: f32, d: &Detail<'_>) {
    let a = x + 198.;
    // The navigation column is 170 points wide, and the content column is 442.
    s.block(rect(x, y, 170., 474.), 15., SIDE);
    s.block(rect(x + 150., y, 20., 474.), 0., SIDE);
    s.block(rect(x + 169., y, 1., 474.), 0., RULE);
    s.icon(x + 23., y + 24., 22., GEAR, MINT);
    s.ui(x + 55., y + 24., "设置", 18., BRIGHT, true);
    for (i, (section, label, path)) in [
        (Section::General, "通用", SLIDERS),
        (Section::Appearance, "外观", APPEARANCE),
    ]
    .into_iter()
    .enumerate()
    {
        let top = y + 76. + i as f32 * 44.;
        let active = d.section == section;
        let r = rect(x + 13., top, 144., 38.);
        if active {
            s.block(r, 8., 0x223b40);
        }
        let c = if active { MINT } else { QUIET };
        s.icon(x + 26., top + 10., 18., path, c);
        s.ui(x + 56., top + 8., label, 14., c, true);
        s.hit(r, Action::Section(section));
        if active {
            s.ui(a, y + 24., label, 18., BRIGHT, true);
        }
    }
    s.icon(x + 25., y + 430., 18., LOGO, DIM);
    s.ui(x + 51., y + 428., "TideTTY", 13., DIM, true);
    s.icon(x + 622., y + 25., 18., CLOSE, QUIET);
    s.hit(rect(x + 613., y + 16., 36., 36.), Action::Cancel);
    s.block(rect(a, y + 64., 442., 1.), 0., RULE);

    match d.section {
        Section::General => general(s, l.settings, a, y),
        Section::Appearance => appearance(s, l, a, y),
    }
    s.block(rect(a, y + 405., 442., 1.), 0., RULE);
    s.icon(a, y + 431., 16., REWIND, QUIET);
    s.ui(a + 24., y + 428., "恢复本页默认", 13., QUIET, false);
    s.hit(
        rect(a - 6., y + 421., 120., 36.),
        Action::Change(Setting::Reset(d.section)),
    );
    if d.save_failed {
        s.ui(a + 148., y + 428., "保存失败，仅本次生效", 12., RED, false);
    } else {
        s.ui(a + 245., y + 428., "自动保存", 12., DIM, false);
    }
    s.btn(a + 334., y + 421., 108., "完成", Action::Cancel, true);
    if d.font_menu && d.section == Section::Appearance {
        font_menu(s, l, a, y, d.fonts);
    }
}

fn general(s: &mut Scene, p: Settings, x: f32, y: f32) {
    let rows = [
        (
            "启动时打开主机列表",
            "启动后直接选主机，不会自动连接。",
            p.start_hosts,
            Setting::StartHosts,
        ),
        (
            "默认展开侧栏",
            "新窗口生效。当前窗口可用 ⌘B 切换。",
            p.sidebar,
            Setting::Sidebar,
        ),
        (
            "显示最近连接",
            "隐藏列表后仍保留最近 5 条记录。",
            p.show_recent,
            Setting::Recent,
        ),
        (
            "界面动效",
            "为侧栏和弹窗启用过渡动画。",
            p.motion,
            Setting::Motion,
        ),
        (
            "选中即复制",
            "选中终端文字后，松开鼠标自动复制。",
            p.copy_on_select,
            Setting::CopyOnSelect,
        ),
        (
            "右键即粘贴",
            "右键粘贴文字，粘贴截图请按 ⌘V。",
            p.right_click_paste,
            Setting::RightClickPaste,
        ),
    ];
    // Round each boundary rather than accumulating fractional pixels.
    let row_height = 340. / rows.len() as f32;
    let edge = |i: usize| y + 65. + (i as f32 * row_height).round();
    for (i, (title, description, on, setting)) in rows.into_iter().enumerate() {
        let top = edge(i);
        let height = edge(i + 1) - top;
        if i > 0 {
            s.block(rect(x, top, 442., 1.), 0., RULE);
        }
        s.text(
            rect(x, top + 6., 380., 22.),
            title,
            14.,
            BRIGHT,
            false,
            true,
        );
        s.text(
            rect(x, top + 28., 380., 22.),
            description,
            12.,
            QUIET,
            false,
            false,
        );
        let switch_y = top + ((height - 23.) / 2.).round();
        s.block(
            rect(x + 400., switch_y, 40., 23.),
            11.5,
            if on { MINT } else { 0x647289 },
        );
        s.dot(
            x + if on { 420. } else { 403. },
            switch_y + 3.,
            17.,
            if on { INK } else { 0xffffff },
        );
        s.hit(
            rect(x - 5., top + 2., 452., height - 4.),
            Action::Change(setting),
        );
    }
}

fn appearance(s: &mut Scene, l: Layout, x: f32, y: f32) {
    let p = l.settings;
    s.ui(x, y + 78., "主题", 14., FG, true);
    for (index, theme) in Theme::ALL.into_iter().enumerate() {
        let xx = x + index as f32 * 151.;
        let yy = y + 108.;
        let selected = theme == p.theme;
        let tint = |c| color(theme, c);
        let r = rect(xx, yy, 140., 80.);
        s.block(r, 10., if selected { MINT } else { 0x394457 });
        let inset = if selected { 2. } else { 1. };
        s.raw_block(
            rect(xx + inset, yy + inset, 140. - inset * 2., 80. - inset * 2.),
            9. - inset,
            tint(BASE),
        );
        // A miniature terminal for each theme remains legible in all three palettes.
        for (dx, dy, w, c) in [
            (14., 14., 25., MINT),
            (44., 14., 43., FG),
            (92., 14., 13., BLUE),
            (14., 24., 38., DIM),
            (57., 24., 17., LILAC),
            (79., 24., 15., AMBER),
            (14., 34., 20., MINT),
            (39., 34., 32., BLUE),
        ] {
            s.raw_block(rect(xx + dx, yy + dy, w, 4.), 2., tint(c));
        }
        s.raw(
            rect(xx + 13., yy + 48., 85., 22.),
            Shape::Label {
                value: theme.name().into(),
                size: 13.,
                color: tint(FG),
                mono: false,
                bold: true,
                terminal: false,
                centered: false,
            },
        );
        if selected {
            s.raw_block(rect(xx + 108., yy + 51., 16., 16.), 8., tint(MINT));
            s.raw(
                rect(xx + 109., yy + 52., 14., 14.),
                Shape::Vector {
                    view: "0 0 24 24",
                    path: CHECK,
                    stroke: 2.6,
                    color: tint(INK),
                },
            );
        }
        s.hit(r, Action::Change(Setting::Theme(theme)));
    }
    s.ui(x, y + 216., "终端字体", 14., FG, true);
    let field = rect(x + 132., y + 209., 310., 36.);
    s.block(field, 8., 0x141925);
    s.ui(x + 145., y + 216., p.font.name(), 14., BRIGHT, false);
    s.icon(x + 411., y + 218., 18., CHEVRON, QUIET);
    s.hit(field, Action::FontMenu);
    s.ui(x, y + 268., "字号", 14., FG, true);
    s.block(rect(x + 305., y + 261., 137., 36.), 8., 0x141925);
    s.ui(
        x + 355.,
        y + 268.,
        format!("{} pt", p.size),
        14.,
        BRIGHT,
        true,
    );
    for (left, icon, delta, enabled) in [
        (x + 305., MINUS, -1, p.size > Settings::MIN_SIZE),
        (x + 406., PLUS, 1, p.size < Settings::MAX_SIZE),
    ] {
        s.icon(
            left + 9.,
            y + 270.,
            18.,
            icon,
            if enabled { FG } else { 0x647289 },
        );
        if enabled {
            s.hit(
                rect(left, y + 261., 36., 36.),
                Action::Change(Setting::Size(delta)),
            );
        }
    }
    s.block(rect(x, y + 317., 442., 68.), 9., BASE);
    let size = f32::from(p.size);
    let y = y + 351. - l.lh / 2.;
    let mut left = x + 16.;
    for (sample, c) in [
        ("guest@tide", MINT),
        (" ~ ", BLUE),
        ("$ ", LILAC),
        ("ls -la", FG),
    ] {
        let width = sample.len() as f32 * l.cw;
        s.terminal_text(
            rect(left, y, width, l.lh),
            sample,
            size,
            color(p.theme, c),
            false,
        );
        left += width;
    }
    s.block(rect(left + 2., y + 2., 2., l.lh - 4.), 1., MINT);
}

fn font_menu(s: &mut Scene, l: Layout, x: f32, y: f32, fonts: &[FontChoice]) {
    // Outside clicks dismiss the list without changing the control underneath.
    s.hits.clear();
    s.hit(rect(0., 0., l.w, l.h), Action::FontMenu);
    let x = x + 132.;
    let h = fonts.len() as f32 * 32. + 12.;
    let top = y + (249_f32).min(459. - h);
    s.block(rect(x - 1., top - 1., 312., h + 2.), 10., 0x394457);
    s.block(rect(x, top, 310., h), 9., 0x141925);
    for (i, &font) in fonts.iter().enumerate() {
        let y = top + 6. + i as f32 * 32.;
        let r = rect(x + 5., y, 300., 32.);
        let selected = font == l.settings.font;
        if selected {
            s.block(r, 6., 0x223b40);
            s.icon(x + 274., y + 7., 18., CHECK, MINT);
        }
        s.ui(
            x + 15.,
            y + 5.,
            font.name(),
            14.,
            if selected { MINT } else { FG },
            selected,
        );
        s.hit(r, Action::Change(Setting::Font(font)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: [(f32, f32); 4] = [(880., 580.), (1140., 710.), (1920., 1080.), (3840., 2160.)];

    fn settings_sheet(l: Layout, section: Section, font_menu: bool) -> Scene {
        let mut scene = Scene {
            theme: l.settings.theme,
            ..Scene::default()
        };
        overlay(
            &mut scene,
            l,
            Dialog {
                detail: Detail {
                    section,
                    fonts: &FontChoice::ALL,
                    font_menu,
                    ..Detail::default()
                },
                panel: Panel::Settings,
                progress: 1.,
                address: "",
                message: "",
                algorithm: "",
                fingerprint: "",
            },
        );
        scene
    }

    fn hit(s: &Scene, action: Action) -> Rect {
        s.hits
            .iter()
            .find(|(_, a)| *a == action)
            .unwrap_or_else(|| panic!("missing {action:?}"))
            .0
    }

    fn inside(r: Rect, area: Rect) -> bool {
        r.x >= area.x
            && r.y >= area.y
            && r.x + r.w <= area.x + area.w
            && r.y + r.h <= area.y + area.h
    }

    fn check_hits(s: &Scene, l: Layout) {
        let area = rect(0., HEAD, l.w, l.h - HEAD);
        for (i, &(r, action)) in s.hits.iter().enumerate() {
            assert!(r.w > 0. && r.h > 0. && inside(r, area), "{action:?} {r:?}");
            for &(other, next) in &s.hits[i + 1..] {
                assert!(
                    r.x + r.w <= other.x
                        || other.x + other.w <= r.x
                        || r.y + r.h <= other.y
                        || other.y + other.h <= r.y,
                    "{action:?} overlaps {next:?}"
                );
            }
        }
    }

    #[test]
    fn general_and_appearance_controls_fit_and_size_limits_disable_the_right_hits() {
        for (w, h) in WINDOWS {
            let l = Layout::new(w, h, 1.);
            let general = settings_sheet(l, Section::General, false);
            check_hits(&general, l);
            let motion = hit(&general, Action::Change(Setting::Motion));
            assert!(general.nodes.iter().any(|n| inside(n.r, motion)
                && matches!(&n.shape, Shape::Label { value, .. } if value == "界面动效")));
            for field in [
                Setting::Sidebar,
                Setting::StartHosts,
                Setting::Recent,
                Setting::CopyOnSelect,
                Setting::RightClickPaste,
                Setting::Reset(Section::General),
            ] {
                hit(&general, Action::Change(field));
            }
            hit(&general, Action::Section(Section::Appearance));
            hit(&general, Action::Cancel);
            for size in [Settings::MIN_SIZE, 15, Settings::MAX_SIZE] {
                let l = l.configured(
                    Settings {
                        size,
                        ..Settings::default()
                    },
                    f32::from(size) * 0.65,
                );
                let s = settings_sheet(l, Section::Appearance, false);
                check_hits(&s, l);
                hit(&s, Action::Section(Section::General));
                hit(&s, Action::FontMenu);
                hit(&s, Action::Cancel);
                hit(&s, Action::Change(Setting::Reset(Section::Appearance)));
                let enabled = |delta| {
                    s.hits
                        .iter()
                        .any(|(_, a)| *a == Action::Change(Setting::Size(delta)))
                };
                assert_eq!(enabled(-1), size > Settings::MIN_SIZE);
                assert_eq!(enabled(1), size < Settings::MAX_SIZE);
                let preview = s
                    .nodes
                    .iter()
                    .find(|n| matches!(n.shape, Shape::Block { color: BASE, .. }) && n.r.w == 442.)
                    .unwrap()
                    .r;
                let mut sample = String::new();
                for n in &s.nodes {
                    if let Shape::Label {
                        terminal: true,
                        size: pt,
                        value,
                        ..
                    } = &n.shape
                    {
                        assert!(inside(n.r, preview));
                        assert_eq!(*pt, f32::from(size));
                        sample.push_str(value);
                    }
                }
                assert_eq!(sample, "guest@tide ~ $ ls -la");
            }
        }
    }

    #[test]
    fn theme_samples_keep_their_own_palette_and_only_the_active_one_is_checked() {
        for (w, h) in WINDOWS {
            for theme in Theme::ALL {
                let l = Layout::new(w, h, 1.).configured(
                    Settings {
                        theme,
                        ..Settings::default()
                    },
                    CW,
                );
                let s = settings_sheet(l, Section::Appearance, false);
                for choice in Theme::ALL {
                    let card = hit(&s, Action::Change(Setting::Theme(choice)));
                    let mut nodes = s.nodes.iter().filter(|n| inside(n.r, card));
                    assert!(
                        nodes
                            .clone()
                            .any(|n| matches!(&n.shape, Shape::Label {value, color: c, ..}
                        if value == choice.name() && *c == color(choice, FG)))
                    );
                    assert!(nodes.clone().any(|n| n.r.w > card.w * 0.9
                        && matches!(n.shape, Shape::Block {color: c, ..}
                        if c == color(choice, BASE))));
                    assert_eq!(
                        nodes.any(|n| matches!(n.shape, Shape::Vector { path: CHECK, .. })),
                        choice == theme
                    );
                }
            }
        }
    }

    #[test]
    fn font_dropdown_intercepts_the_sheet_and_reaches_every_font() {
        for (w, h) in WINDOWS {
            let l = Layout::new(w, h, 1.).configured(
                Settings {
                    font: FontChoice::JetBrainsNerd,
                    size: Settings::MAX_SIZE,
                    ..Settings::default()
                },
                16.,
            );
            let mut s = settings_sheet(l, Section::Appearance, true);
            // The outside-click catcher must sit behind all menu choices.
            let (catcher, action) = s.hits.remove(0);
            assert_eq!(action, Action::FontMenu);
            assert!(inside(rect(0., 0., w, h), catcher));
            check_hits(&s, l);
            assert_eq!(s.hits.len(), FontChoice::ALL.len());
            for font in FontChoice::ALL {
                let row = hit(&s, Action::Change(Setting::Font(font)));
                assert!(
                    s.nodes
                        .iter()
                        .any(|n| inside(rect(n.r.x, n.r.y, 1., n.r.h), row)
                            && matches!(&n.shape, Shape::Label { value, bold, .. }
                        if value == font.name() && *bold == (font == l.settings.font)))
                );
            }
        }
    }

    #[test]
    fn reset_only_changes_its_page_and_sizes_are_saturated() {
        let defaults = Settings::default();
        let general = [
            Setting::Motion,
            Setting::StartHosts,
            Setting::Sidebar,
            Setting::Recent,
            Setting::CopyOnSelect,
            Setting::RightClickPaste,
        ]
        .into_iter()
        .fold(defaults, |p, setting| setting.apply(p));
        assert!(!general.motion && general.start_hosts && !general.sidebar && !general.show_recent);
        assert!(!general.copy_on_select && !general.right_click_paste);
        let appearance = |p| {
            Setting::Size(i8::MAX).apply(
                Setting::Font(FontChoice::JetBrainsNerd)
                    .apply(Setting::Theme(Theme::Graphite).apply(p)),
            )
        };
        let all = appearance(general);
        assert_eq!(all.size, Settings::MAX_SIZE);
        assert_eq!(Setting::Size(i8::MIN).apply(all).size, Settings::MIN_SIZE);
        assert_eq!(
            Setting::Reset(Section::General).apply(all),
            appearance(defaults)
        );
        assert_eq!(Setting::Reset(Section::Appearance).apply(all), general);
    }

    #[test]
    fn mouse_preferences_default_on_and_toggle_independently() {
        let defaults = Settings::default();
        assert!(defaults.copy_on_select && defaults.right_click_paste);
        let manual_copy = Setting::CopyOnSelect.apply(defaults);
        assert!(!manual_copy.copy_on_select && manual_copy.right_click_paste);
        let manual_paste = Setting::RightClickPaste.apply(defaults);
        assert!(manual_paste.copy_on_select && !manual_paste.right_click_paste);
        assert_eq!(Setting::CopyOnSelect.apply(manual_copy), defaults);
        assert_eq!(Setting::RightClickPaste.apply(manual_paste), defaults);
    }

    #[test]
    fn sidebar_settings_follow_shortcuts_without_covering_recent_hosts() {
        let recent = vec![
            Recent {
                name: "实验室".into(),
                profile: Profile::parse("lab.example", "22", "guest", "").unwrap()
            };
            5
        ];
        for (w, h) in WINDOWS {
            for show_recent in [true, false] {
                let l = Layout::new(w, h, 1.).configured(
                    Settings {
                        show_recent,
                        ..Settings::default()
                    },
                    CW,
                );
                let mut s = frame(
                    l,
                    Chrome {
                        first_tab: None,
                        preview_phase: Some(0.),
                        share: ShareBadge::Off,
                        forwards: 0,
                        tabs: &[],
                        active_tab: 0,
                        recent: &recent,
                        remote: None,
                        notice: "",
                    },
                );
                assert!(inside(hit(&s, Action::NewTab), l.strip()));
                let sidebar = l.sidebar();
                assert!(!s.nodes.iter().any(|n| sidebar.contains(n.r.x, n.r.y)
                    && matches!(&n.shape, Shape::Label { value, .. }
                        if matches!(value.as_str(), "体验终端" | "新建连接" | "⌘N" | "界面动效"))));
                s.hits.retain(|(r, _)| inside(*r, sidebar));
                check_hits(&s, l);
                assert!(!s.hits.iter().any(|(_, action)| matches!(
                    action,
                    Action::New | Action::Change(Setting::Motion)
                )));
                let hosts = hit(&s, Action::Hosts);
                let forwards = hit(&s, Action::Forward(ForwardAction::Open));
                assert!(hosts.y + hosts.h <= forwards.y);
                let help = hit(&s, Action::Help);
                let settings = hit(&s, Action::Settings);
                assert!(hosts.y + hosts.h <= help.y && help.y + help.h <= settings.y);
                if show_recent {
                    for i in 0..recent.len() {
                        for action in [Action::Recent(i), Action::Forget(i)] {
                            let r = hit(&s, action);
                            assert!(r.y >= forwards.y + forwards.h && r.y + r.h <= help.y);
                        }
                    }
                } else {
                    assert!(!s.hits.iter().any(|(_, action)| matches!(
                        action,
                        Action::Recent(_) | Action::Forget(_)
                    )));
                }
            }
        }
    }
}
