//! The file browser is a sibling of the terminal, never a terminal overlay.
use super::*;
use crate::files::{Browser, FileAction as F, Kind, bytes};

pub(super) const FOLDER: &str =
    "M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2ZM3 10h18";
const FILE: &str = "M6 3h8l5 5v13H6ZM14 3v6h5M9 13h7M9 17h5";
const DOWN: &str = "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5";
const UPLOAD: &str = "M12 15V3M7 8l5-5 5 5M4 15v5h16v-5";
const BACK: &str = "M5 11l7-7 7 7M12 4v16";
const HOME: &str = "M3 10l9-7 9 7M5 9v11h5v-6h4v6h5V9";
const REFRESH: &str = "M20 9a8 8 0 1 0 0 6M20 4v5h-5";
const PREV: &str = "M6 15l6-6 6 6";
const NEXT: &str = "M6 9l6 6 6-6";
const OPEN: &str = "M9 6l6 6-6 6";
const LINK: &str = "M7 17 17 7M8 7h9v9";
const ROW: f32 = 32.;

impl Layout {
    pub fn with_files(mut self, open: bool) -> Self {
        self.files_width = if open {
            (self.w * 0.31).round().clamp(316., 404.)
        } else {
            0.
        };
        self.configured(self.settings, self.cw)
    }
    pub fn files_bounds(self) -> Rect {
        rect(
            self.w - GAP - self.files_width,
            HEAD,
            self.files_width,
            self.h - HEAD - GAP,
        )
    }
    pub fn file_rows(self) -> usize {
        ((self.files_bounds().h - 207.) / ROW).floor().max(1.) as usize
    }
}

// Reserve all tab navigation controls at the minimum Mac window width.
pub(super) fn toolbar_start(w: f32) -> f32 {
    w - 96. - if w < 960. { 30. } else { 78. }
}

pub(super) fn toggle(s: &mut Scene, l: Layout, m: &Chrome) {
    let small = l.w < 960.;
    let width = if small { 30. } else { 78. };
    let x = toolbar_start(l.w);
    tab_bar(s, l.strip().x + 48., x, m, l.settings.motion);
    let active = l.files_width > 0.;
    let c = if active { MINT } else { QUIET };
    let r = rect(x, 12., width, 32.);
    if active {
        s.block(r, 9., 0x223b40);
    }
    s.icon(x + if small { 6. } else { 9. }, 19., 18., FOLDER, c);
    if !small {
        s.ui(x + 33., 17., "SFTP", 12., c, true);
    }
    s.hit(r, Action::Files(F::Toggle));
}

pub fn file_panel(s: &mut Scene, l: Layout, b: &Browser) {
    let area = l.files_bounds();
    let x = area.x + 16.;
    let right = area.x + area.w - 16.;
    let top = area.y;
    let bottom = area.y + area.h;
    let ready = !b.locked();
    s.surface(area, RADIUS, SIDE);
    s.icon(x, top + 17., 20., FOLDER, MINT);
    s.ui(x + 28., top + 16., "SFTP", 16., BRIGHT, true);
    let can_upload = ready && !b.path.is_empty();
    let upload = rect(right - 112., top + 12., 78., 30.);
    s.block(upload, 9., if can_upload { 0x223b40 } else { 0x242d3d });
    let c = if can_upload { MINT } else { DIM };
    s.icon(upload.x + 11., top + 19., 16., UPLOAD, c);
    s.ui(upload.x + 34., top + 16., "上传", 13., c, true);
    if can_upload {
        s.hit(upload, Action::Files(F::Upload));
    }
    s.icon(right - 20., top + 19., 16., CLOSE, QUIET);
    s.hit(
        rect(right - 28., top + 12., 30., 30.),
        Action::Files(F::Toggle),
    );

    let path = rect(x, top + 56., right - x, 34.);
    s.block(path, 8., BASE);
    let label = if b.path.is_empty() {
        "前往远程目录…"
    } else {
        &b.path
    };
    s.text(
        rect(x + 10., path.y + 6., path.w - 36., 22.),
        tab_caption(label, ((path.w - 40.) / 8.) as usize),
        13.,
        FG,
        true,
        false,
    );
    s.icon(right - 24., path.y + 10., 14., LINK, DIM);
    if ready {
        s.hit(path, Action::Files(F::EditPath));
    }
    for (i, (icon, action)) in [(BACK, F::Up), (HOME, F::Home), (REFRESH, F::Refresh)]
        .into_iter()
        .enumerate()
    {
        let xx = x - 3. + i as f32 * 34.;
        let enabled = match action {
            F::Up => b.parent_path().is_some(),
            F::Home => ready || b.reading(),
            _ => ready,
        };
        s.icon(
            xx + 6.,
            top + 104.,
            17.,
            icon,
            if enabled { QUIET } else { 0x647289 },
        );
        if enabled {
            s.hit(rect(xx, top + 97., 30., 30.), Action::Files(action));
        }
    }
    s.ui(
        right - 86.,
        top + 101.,
        if b.showing_hidden() {
            "收起隐藏文件"
        } else {
            "显示隐藏文件"
        },
        12.,
        if b.showing_hidden() { MINT } else { QUIET },
        false,
    );
    if ready {
        s.hit(
            rect(right - 94., top + 97., 94., 30.),
            Action::Files(F::Hidden),
        );
    }
    s.block(rect(x, top + 133., right - x, 1.), 0., RULE);
    let entries = b.visible();
    let n = l.file_rows();
    let first = b.offset.min(entries.len().saturating_sub(n));
    let end = (first + n).min(entries.len());
    if entries.is_empty() {
        let text = if b.busy.is_some() {
            "正在读取…"
        } else if b.path.is_empty() {
            "点路径栏或刷新重试"
        } else {
            "此目录没有可见文件"
        };
        s.ui(x + 4., top + 157., text, 13., DIM, false);
    }
    for (i, e) in entries[first..end].iter().enumerate() {
        let y = top + 140. + ROW * i as f32;
        let located = b.located.as_deref() == Some(e.name.as_str());
        if located {
            s.block(
                rect(x - 6., y + 1., right - x + 12., ROW - 2.),
                7.,
                0x223b40,
            );
        }
        let can_preview = e.kind == Kind::File && crate::files::previewable(&e.name);
        let (icon, c, tail) = match e.kind {
            Kind::Directory => (FOLDER, BLUE, DOWN),
            Kind::File if can_preview => (
                "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM3 17l6-6 4 4 3-3 5 5M16 8h.1",
                MINT,
                DOWN,
            ),
            Kind::File => (FILE, QUIET, DOWN),
            Kind::Link => (LINK, LILAC, OPEN),
            Kind::Other => (FILE, DIM, ""),
        };
        s.icon(x, y + 8., 16., icon, if located { MINT } else { c });
        let width = right
            - x
            - 24.
            - match e.kind {
                Kind::File => 98.,
                Kind::Directory => 60.,
                _ => 26.,
            };
        s.text(
            rect(x + 24., y + 5., width, 22.),
            tab_caption(&e.name, (width / 8.) as usize),
            13.,
            if located { MINT } else { FG },
            true,
            false,
        );
        if e.kind == Kind::File
            && let Some(n) = e.size
        {
            s.text(
                rect(right - 94., y + 5., 70., 22.),
                bytes(n),
                11.,
                DIM,
                true,
                false,
            );
        }
        // The folder name opens it. A separate download affordance saves
        // the whole tree without navigating into it.
        if can_preview && ready {
            s.hit(
                rect(right - 24., y, 29., ROW),
                Action::Files(F::SaveAs(first + i)),
            );
        }
        if e.kind == Kind::Directory {
            s.icon(
                right - 45.,
                y + 9.,
                14.,
                OPEN,
                if ready { QUIET } else { DIM },
            );
            if ready {
                s.hit(
                    rect(right - 24., y, 29., ROW),
                    Action::Files(F::SaveAs(first + i)),
                );
            }
        }
        if !tail.is_empty() {
            s.icon(
                right - 17.,
                y + 8.,
                16.,
                tail,
                if ready { QUIET } else { DIM },
            );
            if ready {
                if e.kind == Kind::Directory || can_preview {
                    s.hit(
                        rect(x - 5., y, right - x - 19., ROW),
                        Action::Files(F::Enter(first + i)),
                    );
                } else {
                    s.hit(
                        rect(x - 5., y, right - x + 10., ROW),
                        Action::Files(F::Enter(first + i)),
                    );
                }
            }
        }
    }
    s.block(rect(x, bottom - 64., right - x, 1.), 0., RULE);
    let mut text = b.message.clone();
    let busy = b.busy.is_some();
    if b.choosing {
        text = "请选择本机位置…".into();
    }
    if text.is_empty() && !b.path.is_empty() {
        text = "拖到此处存入「下载」或拖出到访达".into();
    }
    let usable = right - x - if busy { 58. } else { 0. };
    s.text(
        rect(x, bottom - 60., usable, 22.),
        tab_caption(&text, (usable / 8.) as usize),
        12.,
        if b.error {
            RED
        } else if busy {
            MINT
        } else {
            QUIET
        },
        true,
        false,
    );
    if busy {
        s.ui(right - 33., bottom - 60., "取消", 12., QUIET, true);
        s.hit(
            rect(right - 48., bottom - 62., 48., 26.),
            Action::Files(F::Cancel),
        );
    }
    if let Some((done, total)) = b.progress {
        let track = right - x - 105.;
        s.block(rect(x, bottom - 23., track, 4.), 2., RULE);
        let amount = if let Some(total) = total {
            let pct = (done as f64 / total.max(1) as f64).clamp(0., 1.) as f32;
            if pct > 0. {
                s.block(rect(x, bottom - 23., track * pct, 4.), 2., MINT);
            }
            format!("{} · {:.0}%", bytes(done), pct * 100.)
        } else {
            bytes(done)
        };
        s.ui(x + track + 8., bottom - 32., amount, 11., FG, false);
    } else {
        let count = if entries.is_empty() {
            "0 项".into()
        } else {
            format!("{}–{} / {} 项", first + 1, end, entries.len())
        };
        s.ui(x, bottom - 33., count, 12., DIM, false);
        if can_upload && !b.message.is_empty() {
            // Keep the drop destination discoverable after a transfer.
            s.ui(
                right - 153.,
                bottom - 33.,
                "拖到此处下载",
                12.,
                QUIET,
                false,
            );
        }
        for (xx, enabled, path, next) in [
            (right - 62., first > 0, PREV, false),
            (right - 28., end < entries.len(), NEXT, true),
        ] {
            s.icon(
                xx + 5.,
                bottom - 30.,
                16.,
                path,
                if enabled { FG } else { 0x647289 },
            );
            if enabled {
                s.hit(
                    rect(xx, bottom - 36., 28., 27.),
                    Action::Files(F::Page(next)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Entry;
    #[test]
    fn located_dotfile_is_visible_and_highlighted_until_leaving_the_folder() {
        use crate::files::{Operation, Update};
        let l = Layout::new(880., 580., 1.).with_files(true);
        let mut b = Browser {
            open: true,
            ..Browser::default()
        };
        let reveal = || {
            let mut entries: Vec<_> = (0..75)
                .map(|i| Entry {
                    name: format!("file-{i:03}"),
                    kind: Kind::File,
                    size: None,
                })
                .collect();
            entries.push(Entry {
                name: ".sample".into(),
                kind: Kind::File,
                size: Some(12),
            });
            Update::Located {
                path: "/work".into(),
                entries,
                name: ".sample".into(),
            }
        };
        b.start(Operation::Reveal("/work/.sample".into()));
        b.update(reveal());
        assert!(!b.hidden && b.showing_hidden());
        assert_eq!(b.visible()[b.offset].name, ".sample");
        let mut s = Scene::default();
        file_panel(&mut s, l, &b);
        assert!(s.nodes.iter().any(
            |n| matches!(&n.shape,Shape::Label{value,color,..} if value==".sample" && *color==MINT)
        ));
        b.toggle_hidden();
        assert!(b.located.is_none() && !b.showing_hidden());
        assert_eq!(b.visible().len(), 75);
        b.update(reveal());
        b.update(Update::Directory {
            path: "/data".into(),
            entries: vec![],
        });
        assert!(b.located.is_none() && !b.showing_hidden());
        b.update(reveal());
        b.release_listings();
        assert!(b.located.is_none() && !b.showing_hidden());
    }

    #[test]
    fn file_panel_fits_small_and_large_windows_without_overlapping_terminal() {
        let browser = Browser {
            open: true,
            path: "/work/".to_string() + &"test".repeat(60),
            entries: (0..300)
                .map(|i| Entry {
                    name: format!("第{i}号样本-很长的目录和文件名-abcdefghijklmnopqrstuvwxyz.fa"),
                    kind: Kind::File,
                    size: Some(62508213),
                })
                .collect(),
            ..Browser::default()
        };
        for (w, h) in [(880., 580.), (1140., 710.), (1920., 1080.), (3840., 2160.)] {
            for side in [0., 0.5, 1.] {
                let l = Layout::new(w, h, side).with_files(true);
                let area = l.files_bounds();
                let terminal = l.terminal_bounds();
                assert_eq!(terminal.x + terminal.w + GAP, area.x);
                assert!(l.ox + l.cols as f32 * l.cw <= area.x - GAP - PAD_X);
                let mut scene = Scene::default();
                file_panel(&mut scene, l, &browser);
                let mut rows = 0;
                for (r, action) in &scene.hits {
                    assert!(r.x >= area.x && r.x + r.w <= area.x + area.w);
                    assert!(r.y >= area.y && r.y + r.h <= area.y + area.h);
                    if matches!(action, Action::Files(F::Enter(_))) {
                        assert!(r.y + r.h <= area.y + area.h - 64.);
                        rows += 1;
                    }
                }
                assert_eq!(rows, l.file_rows());
            }
        }
    }
}
