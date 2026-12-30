//! Store pixels outside the grid. Only short marker cells participate in
//! normal terminal scrolling, reflow, erasure and alternate-screen switching.
use super::{Column, Dimensions, INLINE_ROWS, LineLength, Responses, Term, Terminal};
use alacritty_terminal::{index::Line, term::cell::Hyperlink, vte::ansi::Handler};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

const QUEUED: usize = 3;
// Do not reuse a previous session's thumbnail ID after reconnecting.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
// VT excludes NUL from OSC 8 parameters. An ordinary remote hyperlink or
// matching printed text cannot attach one of our images to unrelated cells.
const TAG: &str = "\0tidetty";
fn label(offset: usize) -> &'static str {
    if offset == 0 { "[preview]" } else { "│" }
}

#[derive(Default)]
pub(super) struct Inline {
    pending: VecDeque<(u64, Vec<u8>)>,
}

impl Inline {
    pub(super) fn place(&mut self, term: &mut Term<Responses>, bytes: Vec<u8>) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        if self.pending.len() == QUEUED {
            self.pending.pop_front();
        }
        self.pending.push_back((id, bytes));

        let cursor = term.grid().cursor.point;
        if cursor.column != Column(0) || term.grid()[cursor.line].line_length().0 != 0 {
            term.carriage_return();
            term.linefeed();
        }
        for offset in 0..INLINE_ROWS {
            let y = term.grid().cursor.point.line;
            let row = &mut term.grid_mut()[y];
            // A full-screen TUI may have positioned its cursor amidst text.
            // A missing marker makes the renderer decline the whole overlay.
            if row.line_length().0 == 0 {
                for (cell, ch) in row[..].iter_mut().zip(label(offset).chars()) {
                    cell.c = ch;
                }
                row[Column(0)]
                    .set_hyperlink(Some(Hyperlink::new(Some(TAG), format!("{id}/{offset}"))));
            }
            // Leave a free line for a following prompt, even without CRLF.
            term.linefeed();
        }
    }
}

impl Terminal {
    pub fn take_inline(&mut self) -> Option<(u64, Vec<u8>)> {
        self.inline.pending.pop_front()
    }

    pub fn remote_cwd(&self) -> Option<&str> {
        self.media.cwd()
    }

    /// (first visible row, visible count, first visible offset within image).
    /// Recheck every visible marker and line on each paint. A partial redraw
    /// in the middle of a thumbnail must never obscure shell output.
    pub fn inline_rows(&self, id: u64) -> Option<(usize, usize, usize)> {
        let grid = self.term.grid();
        let top = Line(-(grid.display_offset() as i32));
        let marker = |y: usize| {
            let tag = grid[top + y][Column(0)].hyperlink()?;
            if tag.id() != TAG {
                return None;
            }
            let (number, offset) = tag.uri().split_once('/')?;
            if number.parse::<u64>().ok()? != id {
                return None;
            }
            offset.parse::<usize>().ok().filter(|&n| n < INLINE_ROWS)
        };
        let (start, offset) = (0..grid.screen_lines()).find_map(|y| Some((y, marker(y)?)))?;
        // Only viewport edges justify a clipped image.
        if offset > 0 && start > 0 {
            return None;
        }
        let visible = (INLINE_ROWS - offset).min(grid.screen_lines() - start);
        for i in 0..visible {
            let line = top + (start + i);
            let cells = &grid[line][..];
            if line == grid.cursor.point.line || marker(start + i) != Some(offset + i) {
                return None;
            }
            let expected = label(offset + i).chars().chain(std::iter::repeat(' '));
            if !cells.iter().zip(expected).all(|(cell, ch)| {
                cell.c == ch
                    && cell.flags.is_empty()
                    && cell.zerowidth().is_none_or(<[_]>::is_empty)
            }) {
                return None;
            }
        }
        Some((start, visible, offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const IMAGE: &[u8] = b"\x1b]1337;File=inline=1:YQ==\x07";
    #[test]
    fn split_inline_records_reserve_space_and_preserve_the_prompt() {
        let mut term = Terminal::new(40, 12);
        term.feed(b"\x1b]7;file://host.example/work\x07$ imgcat demo.png");
        for chunk in IMAGE.chunks(2) {
            term.feed(chunk);
        }
        let (id, bytes) = term.take_inline().unwrap();
        assert_eq!(bytes, b"a");
        assert_eq!(term.remote_cwd(), Some("/work"));
        assert_eq!(term.inline_rows(id), Some((1, INLINE_ROWS, 0)));
        term.feed(b"$ ");
        assert_eq!(term.screen().cursor, Some((2, 9)));
        assert_eq!(term.inline_rows(id), Some((1, INLINE_ROWS, 0)));
        assert_eq!(term.term.grid()[Line(9)][Column(0)].c, '$');
        term.feed(b"\x1b[3;12Hprompt\x1b[10;1H");
        assert_eq!(term.inline_rows(id), None);
    }

    #[test]
    fn scroll_and_resize_clip_only_at_viewport_edges() {
        let mut term = Terminal::new(40, 6);
        term.feed(IMAGE);
        let (id, _) = term.take_inline().unwrap();
        assert_eq!(term.inline_rows(id), Some((0, 5, 3)));
        term.scroll(2);
        assert_eq!(term.inline_rows(id), Some((0, 6, 1)));
        term.scroll(1);
        assert_eq!(term.inline_rows(id), Some((0, 6, 0)));
        term.bottom();
        term.resize(30, 12);
        assert_eq!(term.inline_rows(id), Some((0, INLINE_ROWS, 0)));
        term.feed(b"\x1b[?1049hTUI");
        assert_eq!(term.inline_rows(id), None);
        term.feed(b"\x1b[?1049l");
        assert_eq!(term.inline_rows(id), Some((0, INLINE_ROWS, 0)));
        term.feed(b"\x1b[2J");
        assert_eq!(term.inline_rows(id), None);
    }

    #[test]
    fn printed_markers_and_osc8_cannot_reattach_an_erased_thumbnail() {
        let mut term = Terminal::new(40, 12);
        term.feed(IMAGE);
        let (id, _) = term.take_inline().unwrap();
        term.feed(b"\x1b[2J\x1b[H");
        for offset in 0..INLINE_ROWS {
            let text = format!(
                "\x1b]8;id={TAG};{id}/{offset}\x07{}\x1b]8;;\x07\r\n",
                label(offset)
            );
            term.feed(text.as_bytes());
        }
        assert_eq!(term.inline_rows(id), None);
    }

    #[test]
    fn synchronized_text_precedes_thumbnail_and_following_crlf() {
        let mut term = Terminal::new(40, 12);
        term.feed(b"\x1b[?2026hbefore\r\n");
        term.feed(IMAGE);
        term.feed(b"\x1b[?2026l\r\n$ ");
        let (id, _) = term.take_inline().unwrap();
        assert_eq!(term.term.grid()[Line(0)][Column(0)].c, 'b');
        assert_eq!(term.inline_rows(id), Some((1, INLINE_ROWS, 0)));
        assert_eq!(term.screen().cursor, Some((2, 10)));
    }

    #[test]
    fn queue_evicts_oldest_payload_and_malformed_files_do_not_reach_vt() {
        let mut t = Terminal::new(60, 40);
        for _ in 0..4 {
            t.feed(IMAGE);
        }
        let ids: Vec<_> = std::iter::from_fn(|| t.take_inline().map(|p| p.0)).collect();
        assert_eq!(ids.len(), QUEUED);
        for (i, id) in ids.into_iter().enumerate() {
            assert_eq!(
                t.inline_rows(id),
                Some(((i + 1) * INLINE_ROWS, INLINE_ROWS, 0))
            );
        }
        t.feed(b"\x1b]1337;File=inline=1:garbage!\x07$ ");
        assert!(t.take_inline().is_none());
        assert_eq!(t.screen().cursor, Some((2, 34)));
        assert_eq!(t.term.grid()[Line(33)][Column(0)].c, '[');
    }
}
