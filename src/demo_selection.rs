//! Selection in the inert local terminal. Row ranges are UTF-8 byte boundaries in
//! the original text, independent of span colors and visual line wrapping.
use super::{Demo, FG, Layout, Scene, color, demo_rows, rect, width};
use crate::palette::SELECTION_DELIMITERS;
use std::ops::Range;

#[derive(Default)]
pub struct DemoSelection {
    text: String,
    rows: Vec<Range<usize>>,
    anchor: Range<usize>,
    selected: Range<usize>,
    clicks: usize,
}

impl DemoSelection {
    pub fn begin(
        &mut self,
        l: Layout,
        d: &Demo,
        col: usize,
        row: usize,
        right_half: bool,
        clicks: usize,
    ) {
        self.clear();
        let grid = demo_rows(l, d);
        let first = grid.start.saturating_sub(grid.art_rows);
        let end = (grid.start + l.rows as usize - grid.art_rows).min(grid.lines.len());
        self.rows
            .resize(grid.art_rows.saturating_sub(grid.start), 0..0);
        // Keep whole logical lines at the viewport edges for word and line selection.
        let mut last = grid.lines[first].0;
        for (i, (source, line)) in grid.lines.iter().enumerate() {
            if *source < grid.lines[first].0 {
                continue;
            }
            if *source > grid.lines[end - 1].0 {
                break;
            }
            if last != *source {
                self.text.push('\n');
                last = *source;
            }
            let start = self.text.len();
            for (_, text) in &line.0 {
                self.text.push_str(text);
            }
            if (first..end).contains(&i) {
                self.rows.push(start..self.text.len());
            }
        }
        self.clicks = clicks;
        self.anchor = self.unit(col, row, right_half);
        self.selected = self.anchor.clone();
    }

    pub fn extend(&mut self, col: usize, row: usize, right_half: bool) {
        let head = self.unit(col, row, right_half);
        self.selected = self.anchor.start.min(head.start)..self.anchor.end.max(head.end);
    }

    fn unit(&self, col: usize, row: usize, right_half: bool) -> Range<usize> {
        let Some(line) = self.rows.get(row) else {
            let end = self.rows.last().map_or(0, |r| r.end);
            return end..end;
        };
        if line.is_empty() {
            return line.clone();
        }
        if self.clicks >= 3 {
            let start = self.text[..line.start].rfind('\n').map_or(0, |i| i + 1);
            let end = self.text[line.end..]
                .find('\n')
                .map_or(self.text.len(), |i| line.end + i);
            return start..end;
        }
        let mut x = 0;
        for (offset, ch) in self.text[line.clone()].char_indices() {
            let cells = width(ch.encode_utf8(&mut [0; 4]));
            if col < x + cells {
                let i = line.start + offset;
                if self.clicks == 2 {
                    let boundary = |c: char| c == '\n' || SELECTION_DELIMITERS.contains(c);
                    if boundary(ch) {
                        return i..i + ch.len_utf8();
                    }
                    let start = self.text[..i]
                        .rmatch_indices(boundary)
                        .next()
                        .map_or(0, |(p, c)| p + c.len());
                    let end = self.text[i..]
                        .find(boundary)
                        .map_or(self.text.len(), |p| i + p);
                    return start..end;
                }
                let after = (col - x) * 2 + usize::from(right_half) >= cells;
                let edge = if after { i + ch.len_utf8() } else { i };
                return edge..edge;
            }
            x += cells;
        }
        line.end..line.end
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    pub fn selected_text(&self) -> Option<String> {
        self.has_selection()
            .then(|| self.text[self.selected.clone()].to_owned())
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn paint(&self, s: &mut Scene, l: Layout) {
        if !self.has_selection() {
            return;
        }
        for (row, line) in self.rows.iter().enumerate() {
            let start = self.selected.start.max(line.start);
            let end = self.selected.end.min(line.end);
            if start >= end {
                continue;
            }
            let x = l.ox + width(&self.text[line.start..start]) as f32 * l.cw;
            let text = &self.text[start..end];
            let r = rect(x, l.oy + row as f32 * l.lh, width(text) as f32 * l.cw, l.lh);
            s.raw_block(r, 0., color(l.settings.theme, 0x285061));
            s.terminal_text(
                r,
                text,
                l.settings.size as f32,
                color(l.settings.theme, FG),
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{Line, MINT};
    use crate::design::{Shape, demo_scroll_limit, welcome_selected};

    fn demo(output: &[&str]) -> (Layout, Demo, DemoSelection) {
        let l = Layout::new(1100., 760., 1.);
        let mut d = Demo::new();
        d.art = false;
        d.buffer = output
            .iter()
            .map(|t| Line(vec![(FG, (*t).into())]))
            .collect();
        (l, d, DemoSelection::default())
    }

    #[test]
    fn double_click_in_a_color_span_selects_the_complete_wrapped_path() {
        let (mut l, mut d, mut sel) = demo(&[]);
        l.cols = 10;
        d.buffer.push(Line(vec![
            (MINT, "dir=/tmp/".into()),
            (FG, "app-1.2/示例_a，end".into()),
        ]));
        sel.begin(l, &d, 1, 1, true, 2);
        assert_eq!(sel.selected_text().as_deref(), Some("/tmp/app-1.2/示例_a"));
        let mut s = Scene::default();
        welcome_selected(&mut s, l, &d, &sel);
        let marks: Vec<_> = s
            .nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.shape,
                    Shape::Block {
                        color: 0x285061,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(marks.len(), 3);
        assert_eq!(marks[0].r.x, l.ox + 4. * l.cw);
        assert_eq!(marks[0].r.w, 6. * l.cw);
        sel.clear();
        assert!(!sel.has_selection());
        assert_eq!(sel.selected_text(), None);
    }

    #[test]
    fn dragging_both_ways_preserves_wide_characters_and_hard_breaks_only() {
        let (mut l, d, mut sel) = demo(&["a文XYZ", "", "2b"]);
        l.cols = 4;
        sel.begin(l, &d, 1, 0, true, 1);
        assert_eq!(sel.selected_text(), None);
        sel.extend(0, 3, true);
        assert_eq!(sel.selected_text().as_deref(), Some("文XYZ\n\n2"));
        sel.begin(l, &d, 0, 3, true, 1);
        sel.extend(1, 0, false);
        assert_eq!(sel.selected_text().as_deref(), Some("文XYZ\n\n2"));
        sel.extend(2, 0, false);
        assert_eq!(sel.selected_text().as_deref(), Some("XYZ\n\n2"));
    }

    #[test]
    fn triple_click_uses_logical_line_and_scroll_position() {
        let (mut l, mut d, mut sel) = demo(&["first", "two words, here", "third"]);
        l.rows = 2;
        l.cols = 7;
        d.offset = 3;
        sel.begin(l, &d, 2, 0, false, 3);
        assert_eq!(sel.selected_text().as_deref(), Some("two words, here"));
        sel.extend(1, 1, false);
        assert_eq!(
            sel.selected_text().as_deref(),
            Some("two words, here\nthird")
        );
    }

    #[test]
    fn artwork_does_not_shift_the_selection_into_other_rows() {
        let (l, mut d, mut sel) = demo(&["one two"]);
        d.art = true;
        let first = (210. / l.lh).ceil() as usize;
        sel.begin(l, &d, 0, 0, false, 2);
        assert!(!sel.has_selection());
        sel.begin(l, &d, 4, first, false, 2);
        sel.extend(0, first, false);
        assert_eq!(sel.selected_text().as_deref(), Some("one two"));
    }

    #[test]
    fn pasted_demo_input_keeps_hard_breaks_across_wraps_and_scroll() {
        let (mut l, mut d, mut sel) = demo(&[]);
        l.cols = 10;
        l.rows = 3;
        d.paste("echo ok\n\n  示例abcde\n").unwrap();
        let grid = demo_rows(l, &d);
        assert_eq!(grid.lines.len(), 7);
        assert_eq!(grid.start, 4);
        assert_eq!(demo_scroll_limit(l, &d), grid.start);
        // Last three displayed rows are the wrapped indented line and a blank.
        sel.begin(l, &d, 0, 0, false, 1);
        sel.extend(0, 2, false);
        assert_eq!(sel.selected_text().as_deref(), Some("  示例abcde\n"));
        d.offset = grid.start;
        assert_eq!(demo_rows(l, &d).start, 0);
        sel.begin(l, &d, 2, 2, false, 3);
        assert!(sel.selected_text().unwrap().ends_with("echo ok"));
    }
}
