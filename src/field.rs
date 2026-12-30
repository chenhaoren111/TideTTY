//! Native single-line editing, terminal input-method composition and caret geometry.
//! GPUI 0.3.0 contract: https://github.com/zed-industries/gpui/blob/v0.3.0/crates/gpui/src/input.rs
use crate::{palette::color, settings::Theme};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, TextAlign,
    TextInputConfiguration, TextRun, UTF16Selection, Window, actions, canvas, div, fill, point,
    prelude::*, px, rgb, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

actions!(
    tidetty_field,
    [
        EraseBefore,
        EraseAfter,
        MoveLeft,
        MoveRight,
        MarkLeft,
        MarkRight,
        SelectAll,
        Start,
        End,
        CopyText,
        PasteText,
        CutText,
    ]
);

pub fn init(cx: &mut App) {
    let scope = Some("TideField");
    cx.bind_keys([
        KeyBinding::new("left", MoveLeft, scope),
        KeyBinding::new("right", MoveRight, scope),
        KeyBinding::new("shift-left", MarkLeft, scope),
        KeyBinding::new("shift-right", MarkRight, scope),
        KeyBinding::new("backspace", EraseBefore, scope),
        KeyBinding::new("delete", EraseAfter, scope),
        KeyBinding::new("cmd-a", SelectAll, scope),
        KeyBinding::new("cmd-c", CopyText, scope),
        KeyBinding::new("cmd-v", PasteText, scope),
        KeyBinding::new("cmd-x", CutText, scope),
        KeyBinding::new("cmd-left", Start, scope),
        KeyBinding::new("home", Start, scope),
        KeyBinding::new("cmd-right", End, scope),
        KeyBinding::new("end", End, scope),
    ]);
}

// GPUI/macOS ranges count UTF-16 code units. Local edits use UTF-8 byte offsets.
// Clamp stale positions and never place a caret inside a surrogate pair.
fn byte_at(s: &str, units: usize) -> usize {
    let mut pos = 0;
    for (i, ch) in s.char_indices() {
        pos += ch.len_utf16();
        if units < pos {
            return i;
        }
    }
    s.len()
}
fn bytes(s: &str, r: Range<usize>) -> Range<usize> {
    byte_at(s, r.start)..byte_at(s, r.end.max(r.start))
}
fn utf16(s: &str, r: Range<usize>) -> Range<usize> {
    let start = s[..r.start].encode_utf16().count();
    start..start + s[r].encode_utf16().count()
}

#[derive(Default)]
struct Edit {
    text: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
}
impl Drop for Edit {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}
impl Edit {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn select(&mut self, r: Range<usize>) {
        self.anchor = r.start;
        self.caret = r.end;
    }

    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        input: &str,
        marking: bool,
        ime_selection: Option<Range<usize>>,
    ) {
        let r = range
            .map(|v| bytes(&self.text, v))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        // A field paste never submits the form or concatenates multiple lines.
        if input.chars().any(char::is_control) || self.text.len() - r.len() + input.len() > 16_384 {
            return;
        }
        let mut next = String::with_capacity(self.text.len() - r.len() + input.len());
        next.push_str(&self.text[..r.start]);
        next.push_str(input);
        next.push_str(&self.text[r.end..]);
        self.text.zeroize();
        self.text = next;
        self.marked = (marking && !input.is_empty()).then_some(r.start..r.start + input.len());
        let caret = ime_selection
            .map(|v| bytes(input, v))
            .unwrap_or(input.len()..input.len());
        self.select(r.start + caret.start..r.start + caret.end);
    }

    fn step(&self, forward: bool) -> usize {
        if forward {
            self.text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .find(|i| *i > self.caret)
                .unwrap_or(self.text.len())
        } else {
            self.text
                .grapheme_indices(true)
                .rev()
                .map(|(i, _)| i)
                .find(|i| *i < self.caret)
                .unwrap_or(0)
        }
    }
    fn shown(&self, secret: bool) -> String {
        if secret {
            "•".repeat(self.text.encode_utf16().count())
        } else {
            self.text.clone()
        }
    }
    fn display_index(&self, secret: bool, byte: usize) -> usize {
        if secret {
            self.text[..byte].encode_utf16().count() * '•'.len_utf8()
        } else {
            byte
        }
    }
}

fn line_for(text: String, color: u32, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.into(), px(14.), &[run], None)
}

pub struct Field {
    focus: FocusHandle,
    theme: Theme,
    edit: Edit,
    placeholder: String,
    secret: bool,
    drag: bool,
    layout: Option<(ShapedLine, Pixels)>,
    scroll: Pixels,
}
impl Field {
    pub fn new(placeholder: &str, secret: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            theme: Theme::default(),
            edit: Edit::default(),
            placeholder: placeholder.to_owned(),
            secret,
            drag: false,
            layout: None,
            scroll: px(0.),
        }
    }
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            self.theme = theme;
            cx.notify();
        }
    }
    pub fn value(&self) -> String {
        self.edit.text.clone()
    }
    pub fn composing(&self) -> bool {
        self.edit.marked.is_some()
    }
    pub fn set(&mut self, value: String, cx: &mut Context<Self>) {
        self.edit = Edit::default();
        let mut value = value;
        self.edit.replace(None, &value, false, None);
        if self.secret {
            value.zeroize();
        }
        self.scroll = px(0.);
        self.layout = None;
        self.drag = false;
        cx.notify();
    }
    pub fn set_selected(&mut self, value: String, cx: &mut Context<Self>) {
        self.set(value, cx);
        self.edit.select(0..self.edit.text.len());
    }
    pub fn take(&mut self, cx: &mut Context<Self>) -> String {
        let text = std::mem::take(&mut self.edit.text);
        self.set(String::new(), cx);
        text
    }

    fn select(&mut self, r: Range<usize>, window: &Window, cx: &mut Context<Self>) {
        self.edit.select(r);
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn step(&mut self, forward: bool, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let range = self.edit.selection();
        let next = if extend || range.is_empty() {
            self.edit.step(forward)
        } else if forward {
            range.end
        } else {
            range.start
        };
        let anchor = if extend { self.edit.anchor } else { next };
        self.select(anchor..next, window, cx);
    }
    fn erase(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.selection().is_empty() {
            self.edit.anchor = self.edit.step(forward);
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn copy_selected(&self, cx: &mut Context<Self>) {
        if !self.secret && self.edit.caret != self.edit.anchor {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.edit.text[self.edit.selection()].into(),
            ));
        }
    }
    fn hit(&self, x: Pixels) -> usize {
        let Some((line, origin)) = &self.layout else {
            return self.edit.caret;
        };
        let offset = line.closest_index_for_x(x - *origin);
        if self.secret {
            byte_at(&self.edit.text, offset / '•'.len_utf8())
        } else {
            offset.min(self.edit.text.len())
        }
    }
    fn mouse_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        let hit = self.hit(e.position.x);
        let anchor = if e.modifiers.shift {
            self.edit.anchor
        } else {
            hit
        };
        self.drag = true;
        self.select(anchor..hit, w, cx);
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = false;
    }
    fn motion(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.drag {
            self.select(self.edit.anchor..self.hit(e.position.x), w, cx);
        }
    }
    fn paint(&mut self, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let empty = self.edit.text.is_empty();
        let line = if empty {
            line_for(self.placeholder.clone(), color(self.theme, 0x78879f), w)
        } else {
            line_for(self.edit.shown(self.secret), color(self.theme, 0xe4ebf7), w)
        };
        let offset = |idx| line.x_for_index(self.edit.display_index(self.secret, idx));
        let caret = offset(self.edit.caret);
        self.scroll = self
            .scroll
            .min(caret)
            .max(caret - b.size.width + px(2.))
            .max(px(0.));
        let x = b.left() - self.scroll;
        let y = b.top() + (b.size.height - px(20.)) * 0.5;
        let focused = self.focus.is_focused(w);
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            if focused && self.edit.caret != self.edit.anchor {
                let sel = self.edit.selection();
                w.paint_quad(fill(
                    Bounds::from_corners(
                        point(x + offset(sel.start), y),
                        point(x + offset(sel.end), y + px(20.)),
                    ),
                    rgb(color(self.theme, 0x285061)),
                ));
            }
            let _ = line.paint(point(x, y), px(20.), TextAlign::Left, None, w, cx);
            if focused && let Some(r) = &self.edit.marked {
                w.paint_quad(fill(
                    Bounds::new(
                        point(x + offset(r.start), y + px(19.)),
                        size(offset(r.end) - offset(r.start), px(1.)),
                    ),
                    rgb(color(self.theme, 0x63d4c0)),
                ));
            }
            if focused && self.edit.caret == self.edit.anchor {
                w.paint_quad(fill(
                    Bounds::new(point(x + caret, y + px(1.)), size(px(1.5), px(18.))),
                    rgb(color(self.theme, 0x63d4c0)),
                ));
            }
        });
        self.layout = Some((line, x));
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = bytes(&self.edit.text, r);
        let valid = utf16(&self.edit.text, range.clone());
        let result = if self.secret {
            "•".repeat(valid.len())
        } else {
            self.edit.text[range].to_owned()
        };
        *actual = Some(valid);
        Some(result)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: utf16(&self.edit.text, self.edit.selection()),
            reversed: self.edit.caret < self.edit.anchor,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.select(bytes(&self.edit.text, r), w, cx);
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit.marked.clone().map(|r| utf16(&self.edit.text, r))
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.edit.text.encode_utf16().count())
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.marked = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit.replace(r, s, false, None);
        self.layout = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit.replace(r, s, true, selected);
        self.layout = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        b: Bounds<Pixels>,
        w: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let valid = bytes(&self.edit.text, r);
        let line = line_for(self.edit.shown(self.secret), color(self.theme, 0xe4ebf7), w);
        let x = |idx| {
            (b.left() + line.x_for_index(self.edit.display_index(self.secret, idx)) - self.scroll)
                .clamp(b.left(), b.right())
        };
        Some(Bounds::from_corners(
            point(x(valid.start), b.top()),
            point(x(valid.end), b.bottom()),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.edit.text[..self.hit(p.x)].encode_utf16().count())
    }
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> TextInputConfiguration {
        TextInputConfiguration {
            autocorrect: false,
            suggestions: false,
            ..Default::default()
        }
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = self.focus.clone();
        let input = cx.entity();
        let border = if handle.is_focused(window) {
            0x63d4c0
        } else {
            0x313949
        };
        div()
            .w_full()
            .h(px(36.))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .rounded_md()
            .bg(rgb(color(self.theme, 0x141925)))
            .border_1()
            .border_color(rgb(color(self.theme, border)))
            .key_context("TideField")
            .track_focus(&handle)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::motion))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_action(cx.listener(|f, _: &MoveLeft, w, cx| f.step(false, false, w, cx)))
            .on_action(cx.listener(|f, _: &MoveRight, w, cx| f.step(true, false, w, cx)))
            .on_action(cx.listener(|f, _: &MarkLeft, w, cx| f.step(false, true, w, cx)))
            .on_action(cx.listener(|f, _: &MarkRight, w, cx| f.step(true, true, w, cx)))
            .on_action(cx.listener(|f, _: &EraseBefore, w, cx| f.erase(false, w, cx)))
            .on_action(cx.listener(|f, _: &EraseAfter, w, cx| f.erase(true, w, cx)))
            .on_action(cx.listener(|f, _: &SelectAll, w, cx| f.select(0..f.edit.text.len(), w, cx)))
            .on_action(cx.listener(|f, _: &Start, w, cx| f.select(0..0, w, cx)))
            .on_action(cx.listener(|f, _: &End, w, cx| {
                let n = f.edit.text.len();
                f.select(n..n, w, cx)
            }))
            .on_action(cx.listener(|f, _: &CopyText, _, cx| f.copy_selected(cx)))
            .on_action(cx.listener(|f, _: &CutText, w, cx| {
                if !f.secret && f.edit.caret != f.edit.anchor {
                    f.copy_selected(cx);
                    f.replace_text_in_range(None, "", w, cx);
                }
            }))
            .on_action(cx.listener(|f, _: &PasteText, w, cx| {
                if let Some(mut s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    f.replace_text_in_range(None, &s, w, cx);
                    if f.secret {
                        s.zeroize();
                    }
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), w, cx| {
                        w.handle_input(
                            &handle,
                            ElementInputHandler::new(bounds, input.clone()),
                            cx,
                        );
                        input.update(cx, |f, cx| f.paint(bounds, w, cx));
                    },
                )
                .w_full()
                .h(px(24.)),
            )
    }
}

/// Only committed text crosses this boundary. Physical keys like Ctrl+C and
/// arrows go through the terminal's key encoder, never through this buffer.
pub struct Commit(pub String);
pub struct Ime {
    focus: FocusHandle,
    theme: Theme,
    preedit: Edit,
}
impl EventEmitter<Commit> for Ime {}
impl Focusable for Ime {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Ime {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            theme: Theme::default(),
            preedit: Edit::default(),
        }
    }
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            self.theme = theme;
            cx.notify();
        }
    }
    pub fn composing(&self) -> bool {
        self.preedit.marked.is_some()
    }
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.preedit = Edit::default();
        cx.notify();
    }
    /// Call during canvas paint, after the terminal grid. The anchor is the
    /// absolute screen-space cursor cell, in logical pixels.
    pub fn attach(
        entity: &Entity<Self>,
        mut anchor: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut App,
    ) {
        let this = entity.read(cx);
        if !this.focus.is_focused(w) {
            return;
        }
        let theme = this.theme;
        let composition = (!this.preedit.text.is_empty())
            .then(|| line_for(this.preedit.text.clone(), color(theme, 0xe4ebf7), w));
        // An active composition may be wider than the final cell. Move the
        // preedit and its candidate anchor together, inside the terminal.
        let width = composition
            .as_ref()
            .map_or(anchor.size.width, |line| line.width() + px(4.));
        anchor.origin.x = anchor
            .left()
            .min(viewport.right() - width)
            .max(viewport.left());
        anchor.origin.y = anchor
            .top()
            .min(viewport.bottom() - anchor.size.height)
            .max(viewport.top());
        w.handle_input(
            &this.focus,
            ElementInputHandler::new(anchor, entity.clone()),
            cx,
        );
        if let Some(line) = composition {
            let h = anchor.size.height;
            w.paint_quad(fill(
                Bounds::new(anchor.origin, size(width, h)),
                rgb(color(theme, 0x212d3b)),
            ));
            let _ = line.paint(
                point(anchor.left() + px(2.), anchor.top()),
                h,
                TextAlign::Left,
                None,
                w,
                cx,
            );
            w.paint_quad(fill(
                Bounds::new(
                    point(anchor.left(), anchor.bottom() - px(1.)),
                    size(width, px(1.)),
                ),
                rgb(color(theme, 0x63d4c0)),
            ));
        }
    }
}
impl EntityInputHandler for Ime {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: utf16(&self.preedit.text, self.preedit.selection()),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.preedit
            .marked
            .clone()
            .map(|r| utf16(&self.preedit.text, r))
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.preedit.text.encode_utf16().count())
    }
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let valid = bytes(&self.preedit.text, r);
        *actual = Some(utf16(&self.preedit.text, valid.clone()));
        Some(self.preedit.text[valid].to_owned())
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.clear(cx);
        w.notify_text_input_changed(&self.focus);
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear(cx);
        if !s.is_empty() && !s.chars().any(char::is_control) && self.focus.is_focused(w) {
            cx.emit(Commit(s.to_owned()));
        }
        w.notify_text_input_changed(&self.focus);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit.replace(r, s, true, selected);
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(b)
    }
    fn paste(&mut self, _: ClipboardItem, _: &mut Window, _: &mut Context<Self>) {
        // Native paste is intentionally disabled. The host must confirm
        // multi-line or control-byte pastes before writing to the PTY.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_surrogate_is_safe() {
        let s = "A🦀鱼";
        assert_eq!(bytes(s, 2..4), 1..8);
        assert_eq!(utf16(s, 1..5), 1..3);
        assert_eq!(bytes(s, usize::MAX..usize::MAX), 8..8);
    }
    #[test]
    fn compose_and_commit() {
        let mut b = Edit::default();
        b.replace(None, "AZ", false, None);
        b.replace(Some(1..1), "sh", true, Some(2..2));
        b.replace(None, "shang", true, Some(5..5));
        b.replace(None, "上", false, None);
        assert_eq!(b.text, "A上Z");
        assert!(b.marked.is_none());
        assert_eq!(b.selection(), 4..4);
        assert_eq!(b.step(false), 1);
    }
    #[test]
    fn secrets_are_masked_and_multiline_is_rejected() {
        let mut b = Edit::default();
        b.replace(None, "名🦀", false, None);
        assert_eq!(b.shown(true), "•••");
        assert_eq!(b.display_index(true, b.caret), 9);
        b.replace(None, "\nmore", false, None);
        assert_eq!(b.text, "名🦀");
    }
}
