//! Pointer interaction belongs to each tab. Use the renderer's cell metrics, including
//! the current font, sidebar animation and SFTP panel, for both hit tests and dragging.
use super::*;
use crate::terminal::PathHit;
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point};

const COPIED: &str = "已复制选区";

#[derive(Clone, Copy, PartialEq)]
pub(super) struct CellHit {
    pub col: usize,
    pub row: usize,
    pub right: bool,
}

impl CellHit {
    pub(super) fn at(l: Layout, pos: Point<Pixels>) -> Self {
        let x = (f32::from(pos.x) - l.ox) / l.cw;
        let y = (f32::from(pos.y) - l.oy) / l.lh;
        let col = (x as usize).min(l.cols as usize - 1);
        Self {
            col,
            row: (y as usize).min(l.rows as usize - 1),
            right: x >= col as f32 + 0.5,
        }
    }
}

// Pointer state belongs to a single SSH tab. A hover is a local hit test,
// never a stat request. The click is verified again on release because
// terminal output may have changed underneath a stationary pointer.
#[derive(Default)]
pub(super) struct PathLink {
    pub(super) hovered: Option<PathHit>,
    cell: Option<(usize, usize)>,
    pressed: Option<(Point<Pixels>, PathHit)>,
    dirty: bool,
}

impl PathLink {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = self.cell.is_some();
    }

    pub(super) fn paint(&self, scene: &mut Scene, l: Layout) {
        if let Some(link) = &self.hovered {
            for &(row, start, end) in &link.spans {
                let x = l.ox + start as f32 * l.cw;
                let y = l.oy + (row + 1) as f32 * l.lh - 2.;
                scene.block(
                    rect(x, y, (end - start) as f32 * l.cw, 1.),
                    0.,
                    crate::demo::FG,
                );
            }
        }
    }

    fn cell_at(pos: Point<Pixels>, l: Layout) -> Option<(usize, usize)> {
        // Unlike text selection, links must not clamp a gutter to a nearby cell.
        let x = (f32::from(pos.x) - l.ox) / l.cw;
        let y = (f32::from(pos.y) - l.oy) / l.lh;
        ((0.0..f32::from(l.cols)).contains(&x) && (0.0..f32::from(l.rows)).contains(&y))
            .then_some((x as usize, y as usize))
    }

    fn moved(from: Point<Pixels>, to: Point<Pixels>) -> bool {
        f32::from(from.x - to.x).abs() > 4. || f32::from(from.y - to.y).abs() > 4.
    }
}

impl Tide {
    fn path_at_point(&self, pos: Point<Pixels>, l: Layout) -> Option<PathHit> {
        let (col, row) = PathLink::cell_at(pos, l)?;
        self.pipe.as_ref()?.terminal.path_at(col, row)
    }

    fn update_path_hover(&mut self, pos: Point<Pixels>, l: Layout) -> bool {
        let cell = PathLink::cell_at(pos, l);
        let link = &mut self.path_link;
        if !link.dirty {
            if link.cell == cell {
                return false;
            }
            // Traversing the same link needs neither another scan nor a redraw.
            if let (Some((col, row)), Some(hit)) = (cell, &link.hovered)
                && hit
                    .spans
                    .iter()
                    .any(|&(r, start, end)| row == r && (start..end).contains(&col))
            {
                link.cell = cell;
                return false;
            }
        }
        link.dirty = false;
        link.cell = cell;
        let next = cell.and_then(|(col, row)| self.pipe.as_ref()?.terminal.path_at(col, row));
        if next == link.hovered {
            return false;
        }
        link.hovered = next;
        true
    }

    pub(super) fn refresh_path_hover(&mut self, l: Layout, w: &Window, cx: &Context<Self>) {
        if !self.live || self.drawer.running(self.now()) || !self.accepts_pointer(cx) {
            self.path_link.reset();
        } else if self.path_link.dirty {
            self.update_path_hover(w.mouse_position(), l);
        }
    }

    pub(super) fn terminal_hover(&mut self, inside: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if !inside {
            let redraw = self.path_link.hovered.is_some();
            self.path_link.reset();
            if redraw {
                cx.notify();
            }
        }
    }

    pub(super) fn clear_selection(&mut self) {
        self.path_link.reset();
        self.selecting = None;
        if self.notice == COPIED {
            self.notice.clear();
        }
        self.demo_selection.clear();
        if let Some(pipe) = &mut self.pipe {
            pipe.terminal.clear_selection();
        }
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let text = match self.pipe.as_ref().filter(|_| self.live) {
            Some(p) if p.terminal.has_selection() => p.terminal.selected_text(),
            Some(_) => None,
            None => self.demo_selection.selected_text(),
        };
        if let Some(text) = text.filter(|s| !s.trim().is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.notice = COPIED.into();
            cx.notify();
        }
    }

    pub(super) fn accepts_pointer(&self, cx: &Context<Self>) -> bool {
        self.front
            && self.disconnected.is_none()
            && self.tab_menu.is_none()
            && self.panel.is_none()
            && self.fading.is_none()
            && !self.ime.read(cx).composing()
            && !cx.has_active_drag()
    }

    pub(super) fn selection_start(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_pointer(cx) {
            return;
        }
        w.focus(&self.ime.focus_handle(cx), cx);
        let l = self.layout(w, self.now());
        if self.live
            && e.modifiers.platform
            && !self.drawer.running(self.now())
            && let Some(hit) = self.path_at_point(e.position, l)
        {
            self.selecting = None;
            self.path_link.pressed = Some((e.position, hit));
            return;
        }
        self.path_link.reset();
        let hit = CellHit::at(l, e.position);
        // Padding is a valid place to start dragging, but double-clicking it
        // should never copy the adjacent word.
        let x = f32::from(e.position.x) - l.ox;
        let y = f32::from(e.position.y) - l.oy;
        let clicks = if (0.0..l.cw * f32::from(l.cols)).contains(&x)
            && (0.0..l.lh * f32::from(l.rows)).contains(&y)
        {
            e.click_count.max(1)
        } else {
            1
        };
        if self.notice == COPIED {
            self.notice.clear();
        }
        self.selecting = Some(hit);
        if let Some(pipe) = self.pipe.as_mut().filter(|_| self.live) {
            pipe.terminal
                .begin_selection(hit.col, hit.row, hit.right, clicks);
        } else {
            self.demo_selection
                .begin(l, &self.demo, hit.col, hit.row, hit.right, clicks);
        }
        cx.notify();
    }

    fn move_selection(&mut self, pos: Point<Pixels>, w: &Window, cx: &mut Context<Self>) {
        let hit = CellHit::at(self.layout(w, self.now()), pos);
        if self.selecting == Some(hit) {
            return;
        }
        self.selecting = Some(hit);
        if let Some(pipe) = self.pipe.as_mut().filter(|_| self.live) {
            pipe.terminal.extend_selection(hit.col, hit.row, hit.right);
        } else {
            self.demo_selection.extend(hit.col, hit.row, hit.right);
        }
        cx.notify();
    }

    pub(super) fn selection_drag(
        &mut self,
        e: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting.is_none() {
            if self
                .path_link
                .pressed
                .as_ref()
                .is_some_and(|(start, _)| PathLink::moved(*start, e.position))
            {
                self.path_link.reset();
                cx.notify();
            }
            if self.live
                && e.pressed_button.is_none()
                && self.accepts_pointer(cx)
                && !self.drawer.running(self.now())
                && self.update_path_hover(e.position, self.layout(w, self.now()))
            {
                cx.notify();
            }
            return;
        }
        if e.pressed_button == Some(MouseButton::Left) && self.accepts_pointer(cx) {
            self.move_selection(e.position, w, cx);
        } else {
            self.selecting = None;
        }
    }

    pub(super) fn selection_end(
        &mut self,
        e: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((start, pressed)) = self.path_link.pressed.take() {
            self.path_link.reset();
            if self.live
                && self.accepts_pointer(cx)
                && e.modifiers.platform
                && !PathLink::moved(start, e.position)
                && self
                    .path_at_point(e.position, self.layout(w, self.now()))
                    .as_ref()
                    == Some(&pressed)
            {
                if !e.modifiers.alt && crate::files::previewable(&pressed.path) {
                    self.preview_file(pressed.path, cx);
                } else {
                    self.reveal_terminal_path(pressed.path);
                }
            }
            cx.notify();
            return;
        }
        if self.selecting.is_none() {
            return;
        }
        if !self.accepts_pointer(cx) {
            self.selecting = None;
            return;
        }
        // Include the release point even if GPUI coalesced a fast drag, or the
        // button was released outside the terminal. Only publish on mouse-up.
        self.move_selection(e.position, w, cx);
        self.selecting = None;
        if self.prefs.settings.copy_on_select {
            self.copy_selection(cx);
        }
    }

    pub(super) fn right_click(
        &mut self,
        _: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prefs.settings.right_click_paste
            && self.selecting.is_none()
            && self.accepts_pointer(cx)
        {
            w.focus(&self.ime.focus_handle(cx), cx);
            // An incidental secondary click must not upload an image over SSH.
            self.paste(false, cx);
        }
    }
}
