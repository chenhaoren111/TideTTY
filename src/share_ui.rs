//! The configuration editor is separate from the one-click sidebar switch.
use super::*;

fn choices(s: &mut Scene, area: Rect, options: &[(&str, Action, bool)]) {
    s.block(area, 9., BASE);
    let edge = |i: usize| area.x + 3. + ((area.w - 6.) * i as f32 / options.len() as f32).round();
    for (i, &(label, action, selected)) in options.iter().enumerate() {
        let r = rect(edge(i), area.y + 3., edge(i + 1) - edge(i), area.h - 6.);
        if selected {
            s.block(r, 6., 0x223b40);
        }
        s.add(
            r,
            Shape::Label {
                value: label.into(),
                size: 13.,
                color: if selected { MINT } else { QUIET },
                mono: false,
                bold: selected,
                terminal: false,
                centered: true,
            },
        );
        s.hit(r, action);
    }
}

pub(super) fn draw(s: &mut Scene, x: f32, y: f32, bottom: f32, d: &Dialog<'_>) {
    let a = x + 28.;
    let state = d.detail.share;
    let online = d.detail.share_online;
    if online || state != ShareBadge::Off {
        s.text(
            rect(a, y + 61., 454., 22.),
            short(d.address, 53),
            14.,
            FG,
            true,
            false,
        );
    } else {
        s.ui(
            a,
            y + 61.,
            "配置仅用于当前标签，连接主机后再开启共享。",
            13.,
            QUIET,
            false,
        );
    }
    if state != ShareBadge::Off {
        s.block(rect(a, y + 104., 454., 36.), 8., BASE);
        s.ui(
            a + 12.,
            y + 111.,
            short(d.message, 58),
            13.,
            if state == ShareBadge::On { MINT } else { AMBER },
            true,
        );
        s.ui(
            a,
            y + 155.,
            "更换端口或协议前，请先关闭当前共享。",
            13.,
            QUIET,
            false,
        );
        s.ui(
            a,
            y + 180.,
            "在原 Bash 或 Zsh 提示符下关闭，可恢复原有环境变量。",
            13.,
            QUIET,
            false,
        );
        s.ui(
            a,
            y + 205.,
            "同一服务器的其他用户也可能访问回环端口。",
            13.,
            QUIET,
            false,
        );
        if state == ShareBadge::On {
            s.btn(a, bottom, 126., "关闭并配置", Action::EditShare, false);
        }
        s.btn(x + 250., bottom, 90., "返回", Action::Cancel, false);
        let label = match state {
            ShareBadge::Starting => "取消开启",
            ShareBadge::On => "关闭共享",
            ShareBadge::Recover => "重试恢复",
            ShareBadge::Stopping | ShareBadge::Off => return,
        };
        s.btn(x + 352., bottom, 130., label, Action::ToggleShare, true);
        return;
    }
    let form = d.detail.share_form;
    choices(
        s,
        rect(a, y + 95., 454., 38.),
        &[
            ("自动检测", Action::ManualShare(false), !form.manual),
            ("手动配置", Action::ManualShare(true), form.manual),
        ],
    );
    let left = a + 150.;
    for (dy, label) in [
        (150., "Mac 代理端口"),
        (199., "代理协议"),
        (248., "远端监听端口"),
    ] {
        s.ui(a, y + dy + 7., label, 14., FG, true);
    }
    if form.manual {
        s.add(rect(left, y + 150., 304., 36.), Shape::Field(10));
        choices(
            s,
            rect(left, y + 199., 304., 36.),
            &[
                (
                    "自动",
                    Action::ShareProtocol(ProxyProtocol::Auto),
                    form.protocol == ProxyProtocol::Auto,
                ),
                (
                    "HTTP",
                    Action::ShareProtocol(ProxyProtocol::Http),
                    form.protocol == ProxyProtocol::Http,
                ),
                (
                    "SOCKS5",
                    Action::ShareProtocol(ProxyProtocol::Socks5),
                    form.protocol == ProxyProtocol::Socks5,
                ),
            ],
        );
        s.add(rect(left, y + 248., 304., 36.), Shape::Field(11));
    } else {
        for (dy, hint) in [
            (150., "从系统代理、Clash 或 FlClash 检测"),
            (199., "优先 HTTP，兼容 SOCKS5"),
            (248., "由服务器分配空闲端口"),
        ] {
            s.ui(left, y + dy + 7., hint, 13., QUIET, false);
        }
    }
    s.ui(
        a,
        y + 296.,
        "远端仅请求监听 127.0.0.1，同一服务器的其他用户也可能访问。",
        13.,
        QUIET,
        false,
    );
    let (hint, tone) = if d.message.is_empty() {
        ("在 Bash 或 Zsh 中开启，等开关变绿再启动 Codex。", QUIET)
    } else {
        (d.message, AMBER)
    };
    s.ui(a, y + 321., short(hint, 60), 13., tone, false);
    if online {
        s.btn(x + 250., bottom, 90., "仅保存", Action::SaveShare, false);
        s.btn(
            x + 352.,
            bottom,
            130.,
            "保存并开启",
            Action::ToggleShare,
            true,
        );
    } else {
        s.btn(x + 250., bottom, 90., "取消", Action::Cancel, false);
        s.btn(x + 352., bottom, 130., "保存配置", Action::SaveShare, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_inputs_and_save_buttons_fit_offline_and_connected_windows() {
        for (w, h) in [(880., 580.), (1140., 710.), (3840., 2160.)] {
            for online in [false, true] {
                for manual in [false, true] {
                    let mut scene = Scene::default();
                    overlay(
                        &mut scene,
                        Layout::new(w, h, 1.),
                        Dialog {
                            detail: Detail {
                                share_online: online,
                                share_form: ShareForm {
                                    manual,
                                    protocol: ProxyProtocol::Auto,
                                },
                                ..Default::default()
                            },
                            panel: Panel::Share,
                            progress: 1.,
                            address: "guest@lab.example",
                            message: "",
                            algorithm: "",
                            fingerprint: "",
                        },
                    );
                    let has = |action| scene.hits.iter().any(|(_, a)| *a == action);
                    assert!(has(Action::ManualShare(true)) && has(Action::ManualShare(false)));
                    assert_eq!(has(Action::ShareProtocol(ProxyProtocol::Socks5)), manual);
                    assert_eq!(has(Action::ToggleShare), online);
                    assert!(has(Action::SaveShare));
                    let fields: Vec<_> = scene
                        .nodes
                        .iter()
                        .filter_map(|n| match n.shape {
                            Shape::Field(id) => Some(id),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(
                        fields.as_slice(),
                        if manual { &[10, 11][..] } else { &[][..] }
                    );
                    let areas: Vec<_> = scene
                        .hits
                        .iter()
                        .map(|(r, _)| *r)
                        .chain(
                            scene
                                .nodes
                                .iter()
                                .filter(|n| matches!(n.shape, Shape::Field(_)))
                                .map(|n| n.r),
                        )
                        .collect();
                    for (i, r) in areas.iter().enumerate() {
                        assert!(r.x >= 0. && r.x + r.w <= w && r.y >= HEAD && r.y + r.h <= h);
                        for other in &areas[i + 1..] {
                            assert!(
                                r.x + r.w <= other.x
                                    || other.x + other.w <= r.x
                                    || r.y + r.h <= other.y
                                    || other.y + other.h <= r.y,
                                "overlapping controls {r:?} and {other:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
