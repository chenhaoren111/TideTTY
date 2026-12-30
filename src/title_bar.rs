//! The tab strip is part of the content view, not a native AppKit title bar.
use crate::design::Rect;
use gpui::{
    DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Window, canvas, prelude::*,
};
use std::{cell::Cell, rc::Rc};

const DRAG_DISTANCE: f64 = 3.0;

#[derive(Default)]
pub(super) struct TitleBar {
    press: Cell<Option<(Point<Pixels>, bool)>>,
    // The GPUI test platform has no implementation of zoom or window dragging.
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) actions: std::cell::RefCell<Vec<WindowAction>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowAction {
    Move,
    Zoom,
}

impl TitleBar {
    pub(super) fn cancel(&self) {
        self.press.set(None);
    }

    fn perform(&self, window: &Window, action: WindowAction) {
        if window.is_fullscreen() {
            return;
        }
        #[cfg(all(test, feature = "ui-tests"))]
        self.actions.borrow_mut().push(action);
        #[cfg(not(all(test, feature = "ui-tests")))]
        match action {
            WindowAction::Move => window.start_window_move(),
            WindowAction::Zoom => window.zoom_window(),
        }
    }

    pub(super) fn element(self: &Rc<Self>, strip: Rect) -> impl IntoElement + use<> {
        let bar = self.clone();
        let in_strip = move |p: Point<Pixels>| strip.contains(p.x.into(), p.y.into());
        canvas(
            |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal).id,
            move |_, hit, w, _| {
                // The tab, +, and toolbar hitboxes above this one occlude it.
                let down = bar.clone();
                w.on_mouse_event(move |e: &MouseDownEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        // Use the system double-click interval. A third click must not toggle back.
                        down.press.set(
                            hit.is_hovered(w).then_some((
                                e.position,
                                e.click_count == 2 && in_strip(e.position),
                            )),
                        );
                    }
                });
                // Capture moves even if a fast drag has already crossed a button
                // or the edge of the strip. AppKit can consume the final mouse-up.
                let drag = bar.clone();
                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, _| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if let Some((start, _)) = drag.press.get() {
                        if e.pressed_button != Some(MouseButton::Left) {
                            drag.cancel();
                        } else if (e.position - start).magnitude() >= DRAG_DISTANCE {
                            drag.cancel();
                            drag.perform(w, WindowAction::Move);
                        }
                    }
                });
                w.on_mouse_event(move |e: &MouseUpEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture
                        && e.button == MouseButton::Left
                        && let Some((start, true)) = bar.press.take()
                        && hit.is_hovered(w)
                        && in_strip(e.position)
                        && (e.position - start).magnitude() < DRAG_DISTANCE
                    {
                        bar.perform(w, WindowAction::Zoom);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}
