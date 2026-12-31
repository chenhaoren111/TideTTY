//! Tab gestures stay inside one window. They never become GPUI file drags
//! and only the final mouse-up changes the workspace's session order.
use super::*;
use gpui::{MouseMoveEvent, MouseUpEvent, Pixels, Point};

const THRESHOLD: f64 = 4.;

#[derive(Clone, Copy)]
struct Slot {
    id: u64,
    title: Rect,
    right: f32,
}

#[derive(Clone, Copy)]
struct Press {
    id: u64,
    start: Point<Pixels>,
    pos: Point<Pixels>,
    dragging: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Target {
    anchor: u64,
    after: bool,
    mark: f32,
    edge: isize,
}

#[derive(Default)]
pub(super) struct Strip {
    slots: Vec<Slot>,
    press: Option<Press>,
    // Set only while hovering an overflow arrow. Dropping the task cancels it.
    scroll: Option<gpui::Task<()>>,
    pub(super) first: Option<usize>,
    overflow: bool,
}

impl Strip {
    pub(super) fn cancel(&mut self) -> bool {
        self.scroll = None;
        self.first = None;
        self.press.take().is_some()
    }

    pub(super) fn dragging(&self) -> bool {
        self.press.is_some_and(|p| p.dragging)
    }

    pub(super) fn is_title(&self, id: u64) -> bool {
        self.slots.iter().any(|slot| slot.id == id)
    }

    pub(super) fn tab_at(&self, pos: Point<Pixels>) -> Option<u64> {
        self.slots
            .iter()
            .find(|s| {
                rect(s.title.x, s.title.y, s.right - s.title.x, s.title.h)
                    .contains(pos.x.into(), pos.y.into())
            })
            .map(|s| s.id)
    }

    pub(super) fn prepare(&mut self, scene: &mut Scene, count: usize) {
        self.slots.clear();
        // Only real, enabled titles have a matching close button. Overflow
        // arrows also select a tab but never initiate a drag.
        if count > 0 {
            for pair in scene.hits.windows(2) {
                if let [(title, Act::SelectTab(id)), (close, Act::CloseTab(other))] = pair
                    && id == other
                {
                    self.slots.push(Slot {
                        id: *id,
                        title: *title,
                        right: close.x + close.w,
                    });
                }
            }
        }
        if self.slots.is_empty() {
            self.cancel();
            return;
        }
        self.overflow = count > self.slots.len();
        let Some(press) = self.press.filter(|p| p.dragging) else {
            return;
        };
        if let Some(s) = self.slots.iter().find(|s| s.id == press.id) {
            scene.block(
                rect(s.title.x + 8., 41., s.right - s.title.x - 16., 2.),
                1.,
                MINT,
            );
        }
        if let Some(target) = self.target(press.pos) {
            scene.block(rect(target.mark - 1., 13., 2., 30.), 1., MINT);
        }
    }

    fn target(&self, pos: Point<Pixels>) -> Option<Target> {
        let (x, y) = (f32::from(pos.x), f32::from(pos.y));
        let first = self.slots.first()?;
        let last = self.slots.last()?;
        let arrow = if self.overflow { TAB_ARROW } else { 0. };
        if !(8.0..48.0).contains(&y)
            || x < first.title.x - arrow - TAB_GAP / 2.
            || x > last.right + TAB_GAP + arrow
        {
            return None;
        }
        let edge = if self.overflow && x < first.title.x {
            -1
        } else if self.overflow && x >= last.right + TAB_GAP {
            1
        } else {
            0
        };
        // Use the full visible width (including the close area) as the
        // destination. Every gap has one unambiguous insertion position.
        let next = self.slots.iter().find(|s| x < (s.title.x + s.right) / 2.);
        let (anchor, after, mark) = match next {
            Some(s) => (s.id, false, s.title.x - TAB_GAP / 2.),
            None => (last.id, true, last.right + TAB_GAP / 2.),
        };
        Some(Target {
            anchor,
            after,
            mark,
            edge,
        })
    }

    pub(super) fn press(&mut self, id: u64, pos: Point<Pixels>) {
        self.cancel();
        self.press = Some(Press {
            id,
            start: pos,
            pos,
            dragging: false,
        });
    }

    fn step(&mut self, header: &[TabInfo], direction: isize) -> bool {
        let Some(first) = self.slots.first() else {
            return false;
        };
        let Some(index) = header.iter().position(|tab| tab.id == first.id) else {
            return false;
        };
        let next = index.saturating_add_signed(direction);
        if index == next || next + self.slots.len() > header.len() {
            return false;
        }
        self.first = Some(next);
        true
    }
}

impl Tide {
    fn tab_motion(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bar = &mut self.tab_strip;
        let Some(mut press) = bar.press else { return };
        if e.pressed_button != Some(MouseButton::Left) || !self.front {
            bar.cancel();
            cx.notify();
            return;
        }
        let starting = !press.dragging;
        if starting && (e.position - press.start).magnitude() < THRESHOLD {
            return;
        }
        let old = bar.target(press.pos);
        press.pos = e.position;
        press.dragging = true;
        bar.press = Some(press);
        let new = bar.target(press.pos);
        if starting || old != new {
            cx.notify();
        }
        let edge = new.map_or(0, |t| t.edge);
        if edge != old.map_or(0, |t| t.edge) {
            bar.scroll = None;
            if edge != 0 {
                let timer = cx.background_executor().clone();
                bar.scroll = Some(cx.spawn(async move |view, cx| {
                    timer.timer(Duration::from_millis(350)).await;
                    while view
                        .update(cx, |this, cx| {
                            let strip = &mut this.tab_strip;
                            if strip
                                .press
                                .and_then(|p| strip.target(p.pos))
                                .is_none_or(|t| t.edge != edge)
                                || !strip.step(&this.header, edge)
                            {
                                return false;
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false)
                    {
                        timer.timer(Duration::from_millis(220)).await;
                    }
                }));
            }
        }
    }

    fn tab_release(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = self.tab_strip.press else {
            return;
        };
        self.tab_strip.cancel();
        cx.notify();
        if !self.front {
            return;
        }
        // Coalesced fast drags can arrive without any intermediate moves.
        if press.dragging || (e.position - press.start).magnitude() >= THRESHOLD {
            if let Some(target) = self.tab_strip.target(e.position) {
                cx.emit(Command::Reorder {
                    source: press.id,
                    anchor: target.anchor,
                    after: target.after,
                });
            }
        } else if self
            .tab_strip
            .slots
            .iter()
            .any(|s| s.id == press.id && s.title.contains(e.position.x.into(), e.position.y.into()))
        {
            cx.emit(Command::Select(press.id));
        }
    }

    pub(super) fn tab_events(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let motion = cx.listener(Self::tab_motion);
        let release = cx.listener(Self::tab_release);
        let held = self.tab_strip.press.is_some();
        // Capture is window-local and survives crossing occluding hitboxes.
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                    if phase.capture() && (held || e.pressed_button == Some(MouseButton::Left)) {
                        motion(e, w, cx);
                    }
                });
                w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        release(e, w, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
impl Strip {
    pub(super) fn bounds(&self) -> Vec<Rect> {
        self.slots
            .iter()
            .map(|s| Rect {
                w: s.right - s.title.x,
                ..s.title
            })
            .collect()
    }
}
