//! Local, per-tab preview. A terminal escape sequence can supply bytes but
//! cannot initiate a file read. Only explicit user actions start SFTP.
use super::*;
use crate::{files, preview_render, terminal::INLINE_ROWS};
use gpui::{App, Pixels, Point, RenderImage};
use std::{collections::VecDeque, sync::Arc};

const THUMB_CAP: usize = 3;
const THUMB_BYTES: usize = 12 * 1024 * 1024;
const PAGE_EDGE: u32 = 2048;
const ZOOM_EDGE: u32 = 3072;

struct Picture {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
    pages: usize,
}
impl Picture {
    async fn decode(bytes: &Arc<Vec<u8>>, page: usize, edge: u32) -> Result<Self, String> {
        // Quartz work already in progress cannot be interrupted. Bound the
        // number of concurrent decodes across tabs and leave queued work cancellable.
        static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let _permit = DECODERS.acquire().await.map_err(|_| "预览已关闭")?;
        let frame = preview_render::render_shared(bytes, page, edge)?;
        let pix = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra)
            .ok_or_else(|| "无法读取图像像素".to_string())?;
        Ok(Self {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(pix)])),
            width: frame.width as f32,
            height: frame.height as f32,
            pages: frame.pages,
        })
    }
    fn release(self, cx: &mut App) {
        cx.drop_image(self.image, None);
    }
    fn draw(
        &self,
        zoom: f32,
        pan: (f32, f32),
        offset: f32,
        height: f32,
    ) -> impl IntoElement + use<> {
        let (width0, height0) = (self.width, self.height);
        let image = self.image.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let (width, clip_h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let h = if height > 0. { height } else { clip_h };
                let scale = (width / width0).min(h / height0) * zoom;
                let (iw, ih) = (width0 * scale, height0 * scale);
                let pos = |space: f32, len: f32, delta: f32| {
                    let edge = ((len - space) * 0.5).max(0.);
                    (space - len) * 0.5 + delta.clamp(-edge, edge)
                };
                let origin = bounds.origin
                    + point(px(pos(width, iw, pan.0)), px(pos(h, ih, pan.1) - offset));
                let dest = Bounds::new(origin, size(px(iw), px(ih)));
                let _ = w.paint_image(bounds, dest, Default::default(), image, 0, false);
            },
        )
        .absolute()
        .size_full()
    }
}

struct Viewer {
    name: String,
    pdf: bool,
    source_size: Option<u64>,
    bytes: Option<Arc<Vec<u8>>>,
    image: Option<Picture>,
    page: usize,
    pages: usize,
    zoom: f32,
    pan: (f32, f32),
    dragging: Option<Point<Pixels>>,
    error: Option<String>,
    task: Option<gpui::Task<()>>,
    edge: u32,
}
impl Viewer {
    fn new(name: String) -> Self {
        Self {
            pdf: name.to_ascii_lowercase().ends_with(".pdf"),
            name,
            source_size: None,
            bytes: None,
            image: None,
            page: 0,
            pages: 1,
            zoom: 1.,
            pan: (0., 0.),
            dragging: None,
            error: None,
            task: None,
            edge: PAGE_EDGE,
        }
    }
    fn set_source(&mut self, bytes: Arc<Vec<u8>>) {
        self.pdf = bytes.starts_with(b"%PDF-");
        self.source_size = Some(bytes.len() as u64);
        self.bytes = Some(bytes);
    }
    fn decoded(&mut self, result: Result<Picture, String>) {
        match result {
            Ok(pic) => {
                self.pages = pic.pages;
                self.image = Some(pic);
                // Further zoom and fit only scale this bitmap. Keep the source
                // for page changes, a sharper decode, or retrying a failure.
                if self.pages == 1 && self.edge == ZOOM_EDGE {
                    self.bytes = None;
                }
            }
            Err(reason) => self.error = Some(reason),
        }
    }
    fn move_by(&mut self, x: f32, y: f32, area: Rect) {
        let Some(pic) = &self.image else {
            return;
        };
        let scale = (area.w / pic.width).min(area.h / pic.height) * self.zoom;
        let horizontal = ((pic.width * scale - area.w) * 0.5).max(0.);
        let vertical = ((pic.height * scale - area.h) * 0.5).max(0.);
        self.pan.0 = (self.pan.0 + x).clamp(-horizontal, horizontal);
        self.pan.1 = (self.pan.1 + y).clamp(-vertical, vertical);
    }
}
struct Thumb {
    id: u64,
    bytes: Arc<Vec<u8>>,
    image: Option<Picture>,
    error: bool,
    task: Option<gpui::Task<()>>,
}
#[derive(Default)]
pub(super) struct Media {
    pub(super) path_base: Option<String>,
    view: Option<Viewer>,
    thumbs: VecDeque<Thumb>,
}
impl Media {
    pub(super) fn viewing(&self) -> bool {
        self.view.is_some()
    }
    pub(super) fn waiting_for_file(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|v| v.source_size.is_none() && v.error.is_none())
    }
    pub(super) fn fail(&mut self, reason: String) {
        if let Some(v) = &mut self.view {
            v.error = Some(reason);
        }
    }
    pub(super) fn close(&mut self, cx: &mut App) {
        if let Some(v) = self.view.take()
            && let Some(pic) = v.image
        {
            pic.release(cx);
        }
    }
    fn evict(&mut self, cx: &mut App) {
        if let Some(t) = self.thumbs.pop_front()
            && let Some(pic) = t.image
        {
            pic.release(cx);
        }
    }
    pub(super) fn clear(&mut self, cx: &mut App) {
        self.close(cx);
        while !self.thumbs.is_empty() {
            self.evict(cx);
        }
    }
}

#[derive(Clone, Copy)]
enum Control {
    Previous,
    Next,
    Smaller,
    Larger,
    Fit,
    Close,
}

impl Tide {
    pub(super) fn preview_file(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.live || !self.front || !matches!(self.panel, None | Some(Panel::FilePath)) {
            return;
        }
        if self.files.locked() {
            self.notice = "文件操作进行中，请稍后再预览".into();
            self.message = self.notice.clone();
            cx.notify();
            return;
        }
        let remote = if let Some(rest) = path.strip_prefix("~/") {
            format!("./{rest}")
        } else if path.starts_with('/') || path.starts_with("./") {
            path
        } else {
            format!("./{path}")
        };
        let name = remote.rsplit('/').next().unwrap_or_default().to_string();
        self.media.view = Some(Viewer::new(name));
        self.notice.clear();
        self.show(Some(Panel::Preview), cx);
        self.file_request(Operation::Preview(remote));
        if !self.files.previewing {
            self.media.fail(self.files.message.clone());
        }
    }
    pub(super) fn open_preview_path(&mut self, cx: &mut Context<Self>) {
        if !self.live || !self.front || self.panel.is_some() {
            return;
        }
        let Some(pipe) = &self.pipe else {
            return;
        };
        let cwd = pipe.terminal.remote_cwd();
        let dir = cwd.unwrap_or("~");
        let selected = pipe.terminal.selected_text().unwrap_or_default();
        let selected = selected.trim().trim_matches(['\'', '"']);
        let valid = !selected.is_empty()
            && selected.len() <= 4096
            && !selected.chars().any(char::is_control);
        let path = if valid && (selected.starts_with('/') || selected.starts_with("~/")) {
            selected.to_owned()
        } else if valid {
            files::join(dir, selected.strip_prefix("./").unwrap_or(selected))
        } else {
            files::join(dir, "")
        };
        if valid
            && files::previewable(&path)
            && (cwd.is_some() || selected.starts_with('/') || selected.starts_with("~/"))
        {
            self.preview_file(path, cx);
            return;
        }
        self.message.clear();
        self.media.path_base = Some(dir.to_owned());
        self.fields[6].update(cx, |f, cx| f.set_selected(path, cx));
        self.show(Some(Panel::FilePath), cx);
    }
    pub(super) fn preview_received(&mut self, data: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.media.view {
            v.set_source(Arc::new(data));
            self.render_page(cx);
        }
    }
    fn render_page(&mut self, cx: &mut Context<Self>) {
        let Some(v) = &mut self.media.view else {
            return;
        };
        let Some(data) = v.bytes.clone() else {
            return;
        };
        let page = v.page;
        let edge = v.edge;
        v.error = None;
        let worker = cx.background_executor().clone();
        v.task = Some(cx.spawn(async move |tab, cx| {
            let source = data.clone();
            let result = worker
                .spawn(async move { Picture::decode(&source, page, edge).await })
                .await;
            let _ = tab.update(cx, |t, cx| {
                let Some(v) = &mut t.media.view else {
                    return;
                };
                if v.page != page
                    || v.edge != edge
                    || !v.bytes.as_ref().is_some_and(|doc| Arc::ptr_eq(doc, &data))
                {
                    return;
                }
                v.task = None;
                if let Some(pic) = v.image.take() {
                    pic.release(cx);
                }
                v.decoded(result);
                cx.notify();
            });
        }));
    }
    fn viewer_action(&mut self, action: Control, cx: &mut Context<Self>) {
        use Control::*;
        if self.panel != Some(Panel::Preview) {
            return;
        }
        let Some(v) = &mut self.media.view else {
            return;
        };
        let mut redraw = false;
        match action {
            Close => {
                self.show(None, cx);
                return;
            }
            Previous | Next => {
                let page = if matches!(action, Previous) {
                    v.page.saturating_sub(1)
                } else {
                    (v.page + 1).min(v.pages - 1)
                };
                if page == v.page {
                    return;
                }
                v.page = page;
                if let Some(old) = v.image.take() {
                    old.release(cx);
                }
                v.edge = if v.zoom > 1. { ZOOM_EDGE } else { PAGE_EDGE };
                redraw = true;
            }
            Fit => v.zoom = 1.,
            Smaller => v.zoom = (v.zoom / 1.25).max(0.25),
            Larger => v.zoom = (v.zoom * 1.25).min(6.),
        }
        v.dragging = None;
        v.pan = (0., 0.);
        if v.zoom > 1. && v.edge < ZOOM_EDGE && v.bytes.is_some() {
            v.edge = ZOOM_EDGE;
            redraw = true;
        }
        if redraw {
            self.render_page(cx);
        }
        cx.notify()
    }
    pub(super) fn viewer_key(&mut self, key: &str, cmd: bool, cx: &mut Context<Self>) {
        use Control::*;
        let action = match key {
            "escape" | "q" => Close,
            "w" if cmd => Close,
            "left" | "pageup" | "up" => Previous,
            "right" | "pagedown" | "down" | "space" => Next,
            "-" | "minus" => Smaller,
            "=" | "+" | "equal" | "plus" => Larger,
            "0" => Fit,
            _ => return,
        };
        self.viewer_action(action, cx);
    }

    pub(super) fn collect_inline(&mut self, cx: &mut Context<Self>) {
        let Some(pipe) = &mut self.pipe else {
            return;
        };
        while let Some((id, data)) = pipe.terminal.take_inline() {
            while self.media.thumbs.len() >= THUMB_CAP
                || self
                    .media
                    .thumbs
                    .iter()
                    .map(|t| t.bytes.len())
                    .sum::<usize>()
                    + data.len()
                    > THUMB_BYTES
            {
                if self.media.thumbs.is_empty() {
                    break;
                }
                self.media.evict(cx);
            }
            let bytes = Arc::new(data);
            let source = bytes.clone();
            let worker = cx.background_executor().clone();
            let task = cx.spawn(async move |tab, cx| {
                let raw = source.clone();
                let result = worker
                    .spawn(async move { Picture::decode(&raw, 0, 640).await })
                    .await;
                let _ = tab.update(cx, |t, cx| {
                    if let Some(th) = t
                        .media
                        .thumbs
                        .iter_mut()
                        .find(|th| th.id == id && Arc::ptr_eq(&source, &th.bytes))
                    {
                        th.task = None;
                        th.error = result.is_err();
                        if th.error {
                            th.bytes = Arc::default();
                        }
                        th.image = result.ok();
                        cx.notify();
                    }
                });
            });
            self.media.thumbs.push_back(Thumb {
                id,
                bytes,
                image: None,
                error: false,
                task: Some(task),
            });
        }
    }

    pub(super) fn paint_inline(
        &self,
        mut root: gpui::Div,
        l: Layout,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let Some(pipe) = self.pipe.as_ref().filter(|_| self.live) else {
            return root;
        };
        for th in &self.media.thumbs {
            let Some((row, count, offset)) = pipe.terminal.inline_rows(th.id) else {
                continue;
            };
            let id = th.id;
            let width = (l.cw * 42.).min(l.content_bounds().w);
            let mut area = div()
                .id(("inline-image", id as usize))
                .absolute()
                .occlude()
                .left(px(l.ox))
                .top(px(l.oy + l.lh * row as f32))
                .w(px(width))
                .h(px(count as f32 * l.lh))
                .overflow_hidden()
                .rounded(px(7.))
                .bg(rgb(color(l.settings.theme, BASE)))
                .when(!th.error, |e| e.cursor_pointer())
                .on_scroll(cx.listener(Self::scroll))
                .on_click(cx.listener(move |t, _, _, cx| {
                    if t.panel.is_some() || !t.live || !t.front {
                        return;
                    }
                    let Some(th) = t.media.thumbs.iter().find(|th| th.id == id && !th.error) else {
                        return;
                    };
                    let name = if th.bytes.starts_with(b"%PDF-") {
                        "内嵌 PDF"
                    } else {
                        "内嵌图片"
                    };
                    let mut v = Viewer::new(name.into());
                    v.set_source(th.bytes.clone());
                    t.media.view = Some(v);
                    t.show(Some(Panel::Preview), cx);
                    t.render_page(cx);
                }));
            if let Some(pic) = &th.image {
                area = area.child(pic.draw(
                    1.,
                    (0., 0.),
                    offset as f32 * l.lh,
                    INLINE_ROWS as f32 * l.lh,
                ));
            } else {
                area = area
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(rgb(color(l.settings.theme, crate::demo::DIM)))
                    .child(if th.error {
                        "无法显示此图片或 PDF"
                    } else {
                        "正在显示…"
                    });
            }
            root = root.child(area);
        }
        root
    }
}

impl Tide {
    pub(super) fn viewer_element(
        &self,
        l: Layout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use crate::demo::{DIM, FG, RED};
        use Control::*;
        let theme = l.settings.theme;
        let ink = move |n| rgb(color(theme, n));
        let area = rect(8., HEAD, l.w - 16., l.h - HEAD - 8.);
        let body = rect(16., 66., area.w - 32., area.h - 126.);
        let mut root = div()
            .id("document-view")
            .occlude()
            .absolute()
            .left(px(area.x))
            .top(px(area.y))
            .w(px(area.w))
            .h(px(area.h))
            .rounded(px(18.))
            .overflow_hidden()
            .bg(ink(BASE))
            .border_1()
            .border_color(ink(0x2a3242))
            .text_size(px(13.))
            .text_color(ink(FG));
        let Some(v) = &self.media.view else {
            return root;
        };
        let btn = |id: &'static str, label: &'static str, action: Control, enabled: bool| {
            let b = div()
                .id(id)
                .h(px(30.))
                .min_w(px(32.))
                .px(px(8.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(if matches!(action, Fit) { 13. } else { 20. }))
                .child(label);
            if enabled {
                b.cursor_pointer()
                    .hover(move |s| s.bg(ink(0x2b3547)))
                    .on_click(cx.listener(move |t, _, _, cx| t.viewer_action(action, cx)))
            } else {
                b.text_color(ink(DIM)).opacity(0.45)
            }
        };
        let bar = || {
            div()
                .absolute()
                .left_0()
                .w_full()
                .flex()
                .items_center()
                .px(px(16.))
                .gap(px(6.))
                .bg(ink(0x181e2a))
                .border_color(ink(0x293141))
        };
        let ready = v.image.is_some();
        let header = bar()
            .rounded_t(px(17.))
            .top_0()
            .h(px(52.))
            .border_b_1()
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(ink(0x223b40))
                    .text_color(ink(MINT))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if v.pdf { "PDF" } else { "图片" }),
            )
            .child(
                div()
                    .ml(px(5.))
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tab_caption(&v.name, ((l.w - 400.) / 9.).max(12.) as usize)),
            )
            .child(btn("shrink", "−", Smaller, ready && v.zoom > 0.25))
            .child(
                div()
                    .w(px(50.))
                    .text_center()
                    .child(format!("{:.0}%", v.zoom * 100.)),
            )
            .child(btn("enlarge", "＋", Larger, ready && v.zoom < 6.))
            .child(btn("fit", "适应窗口", Fit, ready))
            .child(div().mx(px(6.)).w(px(1.)).h(px(16.)).bg(ink(0x394457)))
            .child(btn("close-view", "×", Close, true));
        let size = v.source_size.map_or_else(
            || "远程预览".into(),
            |n| format!("远程预览  ·  {}", files::bytes(n)),
        );
        let mut footer = bar()
            .rounded_b(px(17.))
            .bottom_0()
            .h(px(44.))
            .border_t_1()
            .child(div().flex_1().text_color(ink(DIM)).child(size));
        if v.pages > 1 {
            footer = footer
                .child(btn("prev-page", "‹", Previous, v.page > 0))
                .child(div().min_w(px(70.)).text_center().child(format!(
                    "{}  /  {}",
                    v.page + 1,
                    v.pages
                )))
                .child(btn("next-page", "›", Next, v.page + 1 < v.pages));
        }
        footer = footer.child(div().flex_1().text_right().text_color(ink(DIM)).child(
            if v.zoom > 1. {
                "拖动平移    ·    Esc 关闭"
            } else if v.pages > 1 {
                "← → 翻页    ·    Esc 关闭"
            } else {
                "Esc 关闭"
            },
        ));
        let mut page = div()
            .id("preview-page")
            .absolute()
            .left(px(body.x))
            .top(px(body.y))
            .w(px(body.w))
            .h(px(body.h))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        if let Some(pic) = &v.image {
            page = page.child(pic.draw(v.zoom, v.pan, 0., 0.));
            if v.zoom > 1. {
                page = page
                    .cursor(if v.dragging.is_some() {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|t, e: &gpui::MouseDownEvent, _, cx| {
                            if let Some(v) = &mut t.media.view {
                                v.dragging = Some(e.position);
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |t, e: &gpui::MouseMoveEvent, _, cx| {
                        if let Some(v) = &mut t.media.view
                            && let Some(start) = v.dragging
                        {
                            if e.pressed_button != Some(MouseButton::Left) {
                                v.dragging = None;
                                cx.notify();
                                return;
                            }
                            v.dragging = Some(e.position);
                            let delta = e.position - start;
                            v.move_by(delta.x.into(), delta.y.into(), body);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::stop_pan))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::stop_pan))
                    .on_scroll(cx.listener(move |t, e: &ScrollEvent, _, cx| {
                        if let Some(v) = &mut t.media.view {
                            let delta = e.delta.pixel_delta(px(40.));
                            v.move_by(delta.x.into(), delta.y.into(), body);
                            cx.notify();
                        }
                    }));
            }
        } else if let Some(msg) = &v.error {
            page = page.text_color(ink(RED)).child(if msg.is_empty() {
                "无法预览此文件".into()
            } else {
                msg.clone()
            });
        } else {
            let label = if v.bytes.is_some() {
                "正在渲染…".to_string()
            } else if let Some((n, Some(total))) = self.files.progress {
                format!("正在读取  {} / {}", files::bytes(n), files::bytes(total))
            } else {
                "正在读取远程文件…".into()
            };
            page = page.text_color(ink(DIM)).child(label);
        }
        root = root.child(header).child(page).child(footer);
        root
    }

    fn stop_pan(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.media.view
            && v.dragging.take().is_some()
        {
            cx.notify();
        }
    }
}

#[cfg(all(test, feature = "ui-tests", target_os = "macos"))]
impl Media {
    pub(super) fn displayed(&self) -> Option<(usize, usize, u32)> {
        let v = self.view.as_ref()?;
        v.image.as_ref()?;
        Some((v.page + 1, v.pages, (v.zoom * 100.).round() as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(pages: usize) -> Picture {
        let frame = image::Frame::new(image::RgbaImage::new(2, 2));
        Picture {
            image: Arc::new(RenderImage::new(vec![frame])),
            width: 2.,
            height: 2.,
            pages,
        }
    }

    #[test]
    fn zoomed_single_page_releases_source_but_keeps_metadata_and_bitmap() {
        let mut media = Media {
            view: Some(Viewer::new("scan.png".into())),
            ..Media::default()
        };
        assert!(media.waiting_for_file());
        let v = media.view.as_mut().unwrap();
        let bytes = Arc::new(b"%PDF-1.7".to_vec());
        let source = Arc::downgrade(&bytes);
        v.set_source(bytes);
        v.decoded(Ok(picture(1)));
        assert!(source.upgrade().is_some());
        v.edge = ZOOM_EDGE;
        v.decoded(Ok(picture(1)));
        assert!(source.upgrade().is_none());
        assert!(v.image.is_some() && v.pdf);
        assert_eq!(v.source_size, Some(8));
        assert!(!media.waiting_for_file());
    }

    #[test]
    fn zoom_preserves_source_for_page_changes_and_decode_failures() {
        for result in [Ok(picture(2)), Err("decode failed".into())] {
            let mut v = Viewer::new("pages.pdf".into());
            let bytes = Arc::new(b"%PDF-1.7".to_vec());
            v.set_source(bytes.clone());
            v.edge = ZOOM_EDGE;
            v.decoded(result);
            assert!(Arc::ptr_eq(v.bytes.as_ref().unwrap(), &bytes));
        }
    }

    #[test]
    fn zoom_does_not_discard_a_thumbnail_source() {
        let bytes = Arc::new(b"image".to_vec());
        let mut v = Viewer::new("inline.pdf".into());
        v.set_source(bytes.clone());
        v.edge = ZOOM_EDGE;
        v.decoded(Ok(picture(1)));
        assert!(!v.pdf);
        assert_eq!(Arc::strong_count(&bytes), 1);
        assert_eq!(bytes.as_slice(), b"image");
    }
}
