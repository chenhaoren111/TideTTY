//! File pickers and all pending requests belong to the originating SSH tab.
use super::*;
use crate::files::{self, FileAction as F, Kind, Operation as Op, Update};

// An immutable reference to the source item. Keep paths out of the
// drag preview and never resolve a new index after scrolling, switching
// directories, closing a tab, or reconnecting.
#[derive(Clone)]
struct RemoteDrag {
    tab: gpui::WeakEntity<Tide>,
    generation: u64,
    remote: String,
    is_dir: bool,
    origin: std::cell::Cell<gpui::Point<gpui::Pixels>>,
}
impl RemoteDrag {
    // A downward gesture inside the list can still reach the in-app
    // Downloads target. All other exits belong to AppKit, including a
    // horizontal drag within a maximized window or a change of Spaces.
    fn external(&self, area: Rect, p: gpui::Point<gpui::Pixels>) -> bool {
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        if !area.contains(x, y) {
            return true;
        }
        if y >= area.y + area.h - 64. {
            return false;
        }
        let delta = p - self.origin.get();
        let dx = f32::from(delta.x).abs();
        let dy = f32::from(delta.y);
        dy < -8. || (dx > 12. && dx > dy * 1.5)
    }

    fn handoff(&self, w: &mut Window, cx: &mut gpui::App) {
        if cx.stop_active_drag(w) {
            let _ = self
                .tab
                .update(cx, |tab, cx| tab.drag_download(self, w, cx));
        }
    }

    fn name(&self) -> &str {
        // The SFTP listing validates each basename before it reaches a row.
        self.remote.rsplit('/').next().unwrap_or_default()
    }
}
struct DragLabel(String);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(0x233044))
            .rounded(px(8.))
            .px(px(12.))
            .py(px(6.))
            .text_size(px(13.))
            .text_color(rgb(MINT))
            .child(self.0.clone())
    }
}

impl Tide {
    pub(super) fn file_request(&mut self, op: Op) {
        if !self.live || self.files.locked() {
            return;
        }
        let job = self.files.start(op);
        if !self
            .pipe
            .as_ref()
            .is_some_and(|p| p.tx.try_send(Input::Files(Box::new(job))).is_ok())
        {
            self.files
                .update(Update::Failed("暂时无法发送文件请求，请重试".into()));
        }
    }
    pub(super) fn paste_image(&mut self, bytes: Vec<u8>) {
        if !self.live || !self.front || self.panel.is_some() {
            self.notice = "请在远程 Codex 输入框粘贴截图".into();
        } else if !self
            .pipe
            .as_ref()
            .is_some_and(|p| p.terminal.bracketed_paste())
        {
            self.notice = "请先打开支持粘贴的远程 Codex，图片未上传".into();
        } else if self.files.locked() {
            self.notice = "文件操作进行中，请稍后粘贴图片".into();
        } else {
            self.file_request(Op::PasteImage(bytes));
            self.notice = self.files.message.clone();
        }
    }

    pub(super) fn file_event(&mut self, mut event: Update, cx: &mut Context<Self>) {
        let Some(cancelled) = &self.files.busy else {
            return;
        };
        if self.files.previewing {
            let stopped = cancelled.load(std::sync::atomic::Ordering::Relaxed);
            let data = match &mut event {
                Update::PreviewReady(bytes) if !stopped => Some(std::mem::take(bytes)),
                _ => None,
            };
            if stopped && !matches!(event, Update::Progress(..)) {
                event = Update::Cancelled;
            }
            self.files.update(event);
            if !self.files.previewing && self.media.waiting_for_file() {
                if let Some(data) = data {
                    self.preview_received(data, cx);
                } else {
                    self.media.fail(self.files.message.clone());
                }
            }
            return;
        }
        let pasting = self.files.pasting;
        if let Update::ImageReady(path) = &event {
            // No path or paste sequence reaches any other tab or a new
            // connection. A cancelled job may already have completed on wire.
            if !pasting {
                return;
            }
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                event = Update::Cancelled;
            } else if !self.live
                || self.panel.is_some()
                || !self
                    .pipe
                    .as_ref()
                    .is_some_and(|p| p.terminal.bracketed_paste())
            {
                event = Update::Failed("终端状态已变化，未粘贴图片".into());
            } else if let Ok(bytes) = protocol::paste_bytes(path, true) {
                if let Some(p) = &mut self.pipe {
                    p.terminal.bottom();
                }
                if !self.send(Input::Data(bytes), cx) {
                    return;
                }
            } else {
                event = Update::Failed("图片路径无效，未粘贴".into());
            }
        }
        let uploaded = self.files.uploading && matches!(event, Update::Finished(_));
        if !matches!(event, Update::Progress(..))
            && let Some(reply) = self.pipe.as_mut().and_then(|p| p.finder_reply.take())
        {
            let _ = reply.send(matches!(event, Update::Finished(_)));
        }
        let jump = self.files.take_jump();
        self.files.update(event);
        if uploaded || ((pasting || !self.files.open) && self.files.busy.is_none()) {
            self.notice = self.files.message.clone();
        }
        if !self.files.open {
            self.files.release_listings();
        } else if let Some(op) = jump {
            self.navigate(op);
        } else if uploaded {
            self.file_request(Op::List(self.files.path.clone()));
        }
    }
    pub(super) fn file_scroll(&mut self, e: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        let layout = self.layout(w, self.now());
        if self.panel.is_some()
            || !self.files.open
            || !layout
                .files_bounds()
                .contains(e.position.x.into(), e.position.y.into())
        {
            return;
        }
        self.files.scrolling += f32::from(e.delta.pixel_delta(px(32.)).y);
        let rows = (self.files.scrolling / 32.) as isize;
        if rows != 0 {
            self.files.scrolling -= rows as f32 * 32.;
            self.move_files(rows.saturating_neg(), layout.file_rows());
            cx.notify();
        }
    }
    fn move_files(&mut self, delta: isize, page: usize) {
        let max = self.files.visible().len().saturating_sub(page);
        self.files.offset = self
            .files
            .offset
            .min(max)
            .saturating_add_signed(delta)
            .min(max);
    }
    fn navigate(&mut self, op: Op) {
        if !self.live || !self.files.open {
            return;
        }
        match op {
            Op::List(path) if self.files.locked() => self.files.queue_jump(path),
            Op::Reveal(path) if self.files.locked() => self.files.queue_reveal(path),
            Op::List(ref path) | Op::Reveal(ref path) if !self.files.restore(path) => {
                self.file_request(op);
            }
            _ => {}
        }
    }

    pub(super) fn reveal_terminal_path(&mut self, path: String) {
        if !self.live || !self.front || self.panel.is_some() {
            return;
        }
        if self.files.locked() && !self.files.reading() {
            self.notice = "文件操作进行中，请稍后再打开路径".into();
            return;
        }
        // Never send text to the shell or open the local filesystem. Directly
        // request this destination, skipping the panel's default home lookup.
        let path = if let Some(rest) = path.strip_prefix("~/") {
            format!("./{rest}")
        } else if path.starts_with('/') {
            path
        } else {
            return;
        };
        self.notice.clear();
        if !self.files.open {
            // No previous directory should appear to be the requested target
            // if the first lookup after reopening the panel fails.
            self.files.path.clear();
            self.files.offset = 0;
            self.files.open = true;
        }
        self.navigate(Op::Reveal(path));
    }
    pub(super) fn go_to_directory(&mut self, cx: &mut Context<Self>) {
        let path = self.fields[6].read(cx).value();
        if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
            self.message = "请输入有效的远程路径".into();
            cx.notify();
            return;
        }
        let base = self.media.path_base.as_deref().unwrap_or(&self.files.path);
        let path = if path == "~" {
            ".".to_string()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("./{rest}")
        } else if path.starts_with('/') || base.is_empty() {
            path
        } else {
            files::join(
                if base == "~" { "." } else { base },
                path.strip_prefix("./").unwrap_or(&path),
            )
        };
        if files::previewable(&path) {
            self.preview_file(path, cx);
            return;
        }
        self.show(None, cx);
        self.files.open = true;
        self.navigate(Op::List(path));
    }
    pub(super) fn file_action(&mut self, action: F, w: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
        if action == F::Toggle {
            if !self.live {
                if self.pipe.is_none() {
                    self.files.open = true;
                    self.host_list("选择主机，登录后自动打开 SFTP", cx);
                }
                return;
            }
            self.files.open = !self.files.open;
            if self.files.open && !self.files.locked() {
                self.file_action(F::Refresh, w, cx);
            } else if !self.files.open {
                self.files.release_listings();
            }
            return;
        }
        if !self.live || !self.files.open {
            return;
        }
        match action {
            F::Cancel => {
                self.files.cancel();
                self.files.message = "正在取消…".into();
            }
            F::Page(next) => {
                let n = self.layout(w, self.now()).file_rows();
                self.move_files(if next { n as isize } else { -(n as isize) }, n);
            }
            F::Up => {
                if let Some(parent) = self.files.parent_path() {
                    self.navigate(Op::List(parent.into()));
                }
            }
            F::Home => self.navigate(Op::List(".".into())),
            _ if self.files.locked() => {}
            F::Refresh => {
                self.files.invalidate_listings();
                let path = if self.files.path.is_empty() {
                    ".".into()
                } else {
                    self.files.path.clone()
                };
                self.file_request(Op::List(path));
            }
            F::Hidden => self.files.toggle_hidden(),
            F::Enter(index) => {
                let Some(entry) = self.files.visible().get(index) else {
                    return;
                };
                match entry.kind {
                    Kind::Directory | Kind::Link => {
                        self.navigate(Op::List(files::join(&self.files.path, &entry.name)))
                    }
                    Kind::File if files::previewable(&entry.name) => {
                        self.preview_file(files::join(&self.files.path, &entry.name), cx)
                    }
                    Kind::File => self.pick_file(Some((entry.name.clone(), false)), cx),
                    Kind::Other => {}
                }
            }
            F::SaveAs(index) => {
                if let Some(e) = self
                    .files
                    .visible()
                    .get(index)
                    .filter(|e| matches!(e.kind, Kind::Directory | Kind::File))
                {
                    self.pick_file(Some((e.name.clone(), e.kind == Kind::Directory)), cx);
                }
            }
            F::Upload if !self.files.path.is_empty() => self.pick_file(None, cx),
            F::EditPath => {
                self.media.path_base = None;
                self.message.clear();
                self.fields[6].update(cx, |f, cx| f.set(self.files.path.clone(), cx));
                self.show(Some(Panel::FilePath), cx)
            }
            _ => {}
        }
    }

    fn upload_file(&mut self, local: std::path::PathBuf, dir: &str) {
        let Some(name) = local
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.contains('\\') && !s.chars().any(char::is_control))
        else {
            self.files
                .update(Update::Failed("本机文件名无法用于 SFTP".into()));
            return;
        };
        let remote = files::join(dir, name);
        self.file_request(Op::Upload { local, remote });
    }

    pub(super) fn file_drag_ready(&self) -> bool {
        self.front
            && self.live
            && self.panel.is_none()
            && self.fading.is_none()
            && self.files.open
            && !self.files.locked()
            && !self.files.path.is_empty()
    }

    pub(super) fn upload_target(&self, l: Layout, cx: &mut Context<Self>) -> gpui::Div {
        let area = l.files_bounds();
        let target = div()
            .absolute()
            .left(px(area.x))
            .top(px(area.y))
            .w(px(area.w))
            .h(px(area.h))
            // GPUI 0.3 translates FileDrop to a move *after* it decides the
            // input modality. After a shortcut or typing in the terminal,
            // replay that first motion once or GPUI suppresses hover and drop.
            .on_drag_move::<gpui::ExternalPaths>(|drag, w, cx| {
                if w.last_input_was_keyboard() {
                    let event = drag.event.clone();
                    w.defer(cx, move |w, cx| {
                        if w.last_input_was_keyboard() && cx.has_active_drag() {
                            w.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                        }
                    });
                }
            })
            .on_drag_move::<RemoteDrag>(move |event, w, cx| {
                if event.event.pressed_button == Some(MouseButton::Left)
                    && let Some(drag) = event.dragged_item().downcast_ref::<RemoteDrag>()
                    && drag.external(area, event.event.position)
                {
                    drag.handoff(w, cx);
                }
            })
            .on_drop(cx.listener(Self::upload_drop));
        // Install the drop listener unconditionally so even a quick drop
        // works before the next frame. Construct the hint only during a drag.
        if !cx.has_active_drag() {
            return target;
        }
        let theme = l.settings.theme;
        let accent = color(theme, MINT);
        let warning = color(theme, crate::demo::RED);
        let label = |single: bool, text: &'static str, tint| {
            div()
                .absolute()
                .size_full()
                .rounded(px(19.))
                .border_2()
                .border_color(rgb(tint))
                .bg(rgba((tint << 8) | 0x12))
                .opacity(0.)
                .drag_over::<gpui::ExternalPaths>(move |style, paths, _, _| {
                    if (paths.paths().len() == 1) == single {
                        style.opacity(1.)
                    } else {
                        style
                    }
                })
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .right(px(8.))
                        .bottom(px(6.))
                        .py(px(5.))
                        .px(px(10.))
                        .rounded(px(11.))
                        .bg(rgb(color(theme, BASE)))
                        .text_center()
                        .text_size(px(13.))
                        .line_height(px(21.))
                        .text_color(rgb(tint))
                        .child(text)
                        .child(
                            div()
                                .font_family("Menlo")
                                .text_size(px(12.))
                                .text_color(rgb(color(theme, crate::demo::FG)))
                                .truncate()
                                .text_ellipsis_middle()
                                .child(self.files.path.clone()),
                        ),
                )
        };
        target
            .child(label(true, "松开以上传文件或文件夹", accent))
            .child(label(false, "每次请拖入一个文件或文件夹", warning))
    }

    // Dropping on a row always targets the directory displayed in the path
    // bar. Entering a subdirectory still requires a deliberate click.
    pub(super) fn upload_drop(
        &mut self,
        paths: &gpui::ExternalPaths,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.file_drag_ready() {
            return;
        }
        if let [path] = paths.paths() {
            self.upload_file(path.clone(), &self.files.path.clone());
        } else {
            self.files
                .update(Update::Failed("每次请拖入一个文件或文件夹".into()));
        }
        cx.notify();
    }

    pub(super) fn download_row(
        &self,
        button: gpui::Stateful<gpui::Div>,
        index: usize,
        area: Rect,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(entry) = self
            .files
            .visible()
            .get(index)
            .filter(|e| matches!(e.kind, Kind::File | Kind::Directory))
        else {
            return button;
        };
        let Some(pipe) = self.pipe.as_ref() else {
            return button;
        };
        let drag = RemoteDrag {
            tab: cx.weak_entity(),
            generation: pipe.generation,
            remote: files::join(&self.files.path, &entry.name),
            is_dir: entry.kind == Kind::Directory,
            origin: Default::default(),
        };
        button
            .on_mouse_down(MouseButton::Left, |_, w, _| {
                crate::file_promise::remember_press(w)
            })
            .on_drag(drag, move |item, _, w, cx| {
                let p = w.mouse_position();
                item.origin.set(p);
                // A fast first pointer move may clear the entire panel.
                // GPUI installs active_drag only after this callback returns.
                if !area.contains(p.x.into(), p.y.into()) {
                    let drag = item.clone();
                    w.defer(cx, move |w, cx| drag.handoff(w, cx));
                }
                cx.new(|_| DragLabel(item.name().to_owned()))
            })
            .external_drag_payload(|drag: &RemoteDrag, w, cx| {
                // GPUI may observe a jump beyond the entire window before defer.
                // The promise is the only pasteboard writer.
                drag.handoff(w, cx);
                None
            })
    }

    fn owns_drag(&self, drag: &RemoteDrag, cx: &Context<Self>) -> bool {
        self.file_drag_ready()
            && drag.tab.entity_id() == cx.entity_id()
            && self
                .pipe
                .as_ref()
                .is_some_and(|p| p.generation == drag.generation)
    }

    // A GPUI drop zone works in fullscreen even without a visible Finder
    // window. Only the originating tab can accept the item.
    pub(super) fn download_target(&self, l: Layout, cx: &mut Context<Self>) -> gpui::Div {
        let area = l.files_bounds();
        let accent = color(l.settings.theme, MINT);
        let target = div()
            .absolute()
            .left(px(area.x + 8.))
            .top(px(area.y + area.h - 64.))
            .w(px(area.w - 16.))
            .h(px(58.))
            .on_drop(cx.listener(|tab, drag: &RemoteDrag, _, cx| {
                if !tab.owns_drag(drag, cx) {
                    return;
                }
                let Some(home) = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.is_absolute())
                else {
                    tab.files.update(Update::Failed(
                        "无法定位下载目录，请点下载按钮选择位置".into(),
                    ));
                    cx.notify();
                    return;
                };
                let local = home.join("Downloads").join(drag.name());
                tab.file_request(Op::download(local, drag.remote.clone(), drag.is_dir));
                cx.notify();
            }));
        if !cx.has_active_drag() {
            return target;
        }
        target.child(
            div()
                .size_full()
                .rounded(px(10.))
                .opacity(0.)
                .drag_over::<RemoteDrag>(|style, _, _, _| style.opacity(1.))
                .border_1()
                .border_color(rgb(accent))
                .bg(rgb(color(l.settings.theme, BASE)))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(accent))
                .text_size(px(13.))
                .child("松开以保存到 Mac「下载」文件夹"),
        )
    }

    fn drag_download(&mut self, drag: &RemoteDrag, w: &mut Window, cx: &mut Context<Self>) {
        if !self.owns_drag(drag, cx) {
            return;
        }
        let generation = drag.generation;
        let remote = drag.remote.clone();
        let is_dir = drag.is_dir;
        let (offer, dropped) = tokio::sync::oneshot::channel();
        if !begin_drag(w, drag.name(), is_dir, offer, cx) {
            self.files
                .update(Update::Failed("无法开始拖动，请点右侧下载按钮".into()));
            cx.notify();
            return;
        }
        const DRAG_HINT: &str = "拖到访达或桌面，松开后下载";
        self.files.message = DRAG_HINT.into();
        self.files.error = false;
        cx.notify();
        cx.spawn(async move |tab, cx| {
            let Ok(target) = dropped.await else {
                let _ = tab.update(cx, |t, cx| {
                    if t.pipe.as_ref().is_some_and(|p| p.generation == generation)
                        && !t.files.locked()
                        && t.files.message == DRAG_HINT
                    {
                        t.files.message = "未下载 · 拖动已取消或目标未接收".into();
                        cx.notify();
                    }
                });
                return;
            };
            let Ok(Some(done)) = tab.update(cx, |t, cx| {
                if !t.live || t.pipe.as_ref()?.generation != generation {
                    return None;
                }
                if t.files.locked() {
                    t.notice = "文件操作进行中，请稍后再拖出下载".into();
                    cx.notify();
                    return None;
                }
                let local = target.local.clone();
                t.file_request(Op::FinderDownload {
                    local,
                    remote,
                    is_dir,
                });
                cx.notify();
                t.files.busy.as_ref()?;
                let (reply, done) = tokio::sync::oneshot::channel();
                t.pipe.as_mut()?.finder_reply = Some(reply);
                Some(done)
            }) else {
                return;
            };
            // Success means the worker published the completed file. A closed
            // pipe also drops its sender, resolving Finder with an error.
            target.finish(done.await.unwrap_or(false));
        })
        .detach();
    }

    fn pick_file(&mut self, download: Option<(String, bool)>, cx: &mut Context<Self>) {
        let Some(generation) = self.pipe.as_ref().map(|p| p.generation) else {
            return;
        };
        let dir = self.files.path.clone();
        let save = download
            .as_ref()
            .filter(|(_, folder)| !folder)
            .map(|(name, _)| {
                let folder = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                    .join("Downloads");
                cx.prompt_for_new_path(&folder, Some(name))
            });
        // Download a folder into a chosen parent. Never merge with that
        // parent or let a Save panel append a filename extension to it.
        let choose = save.is_none().then(|| {
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: download.is_none(),
                directories: true,
                multiple: false,
                prompt: Some(
                    if download.is_some() {
                        "下载到此处"
                    } else {
                        "上传"
                    }
                    .into(),
                ),
            })
        });
        self.files.choosing = true;
        self.files.error = false;
        cx.spawn(async move |view, cx| {
            let selection = match (save, choose) {
                (Some(picker), _) => picker.await.ok().and_then(|r| r.ok()),
                (_, Some(picker)) => picker
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .map(|v| v.and_then(|mut a| a.pop())),
                _ => None,
            };
            let _ = view.update(cx, |t, cx| {
                if !t.live || t.pipe.as_ref().map(|p| p.generation) != Some(generation) {
                    return;
                }
                t.files.choosing = false;
                cx.notify();
                match selection {
                    None => t.files.update(Update::Failed("无法打开文件选择器".into())),
                    Some(None) => {}
                    Some(Some(local)) => {
                        if let Some((name, is_dir)) = download {
                            let local = if is_dir { local.join(&name) } else { local };
                            t.file_request(Op::download(local, files::join(&dir, &name), is_dir));
                        } else {
                            t.upload_file(local, &dir);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

fn begin_drag(
    w: &Window,
    name: &str,
    is_dir: bool,
    offer: crate::file_promise::Offer,
    _cx: &gpui::App,
) -> bool {
    #[cfg(all(test, feature = "ui-tests"))]
    if let Some(finder) = _cx.try_global::<window_tests::Finder>() {
        finder.record(name, is_dir, offer);
        return true;
    }
    crate::file_promise::begin(w, name, is_dir, offer)
}
