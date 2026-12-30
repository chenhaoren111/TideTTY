//! Recognize printed paths only. OSC 8 targets are untrusted metadata and never
//! become the destination of a terminal click.
use super::{Cell, Column, Dimensions, Flags, Line, Point, Terminal, viewport_to_point};

const MAX_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHit {
    /// Absolute remote path or literal home shorthand. Resolve a relative
    /// media filename against the current session's reported directory.
    pub path: String,
    /// Visible (row, first column, exclusive last column), in terminal cells.
    pub spans: Vec<(usize, usize, usize)>,
}

fn quote_end(ch: char) -> Option<char> {
    match ch {
        '"' | '\'' => Some(ch),
        '“' => Some('”'),
        '‘' => Some('’'),
        _ => None,
    }
}

fn boundary(ch: char) -> bool {
    ch.is_whitespace() || ",;|<>()[]{}\"'，；。：、（）【】“”‘’".contains(ch)
}

pub(super) fn unsafe_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\\' | '\u{061c}' | '\u{200b}'..='\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

// A relative hit must be one complete, literal media filename. Do not expand
// variables, options, editor locations, host prefixes or parent components.
fn relative_preview(cwd: &str, word: &str) -> Option<String> {
    let name = word.strip_prefix("./").unwrap_or(word);
    if !crate::files::previewable(name)
        || name.starts_with(['-', '~'])
        || name.contains([':', '@', '=', '$', '?', '#', '*', '|', '`'])
        || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        || cwd.trim_end_matches('/').len() + 1 + name.len() > MAX_BYTES
    {
        return None;
    }
    Some(crate::files::join(cwd, name))
}

impl Terminal {
    pub fn path_at(&self, col: usize, row: usize) -> Option<PathHit> {
        let grid = self.term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        if col >= cols || row >= rows {
            return None;
        }
        let top = viewport_to_point(grid.display_offset(), Point::new(0, Column(0))).line;
        let cell = |i: usize| -> &Cell { &grid[top + i / cols][Column(i % cols)] };
        let target = row * cols + col;
        if cell(target)
            .flags
            .intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            return None;
        }

        // Only follow soft wraps of this logical line. Bound even an unbroken
        // stream of text. A wide glyph may also have a padding cell at the edge.
        let wrapped = |line: Line| {
            grid[line][grid.last_column()]
                .flags
                .contains(Flags::WRAPLINE)
        };
        let mut first = row;
        let mut last = row;
        while first > 0 && (row - first) * cols <= 2 * MAX_BYTES && wrapped(top + (first - 1)) {
            first -= 1;
        }
        while last + 1 < rows && (last - row) * cols <= 2 * MAX_BYTES && wrapped(top + last) {
            last += 1;
        }
        let limit = (last + 1) * cols;
        // A viewport edge within a wrapped word is not a token boundary.
        let clipped = top + first > grid.topmost_line() && wrapped((top + first) - 1usize);
        let mut prev = if clipped { 'x' } else { ' ' };
        let mut uri = false;
        let mut user_host = false;
        let mut prompt = false;
        let cwd = self.media.cwd();
        let mut relative = false;
        let mut word_quote = None;
        let mut opening = None;
        let mut candidate: Option<(usize, Option<char>)> = None;
        let mut end = limit;
        for i in first * cols..limit {
            let c = cell(i);
            if c.flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            // A concealed separator cannot end a token or start a new path.
            // If it falls inside a candidate, extraction below rejects it.
            let ch = if c.flags.contains(Flags::HIDDEN) {
                '\0'
            } else {
                c.c
            };
            if let Some((_, quote)) = candidate
                && quote.map_or_else(
                    || {
                        if relative {
                            ch.is_whitespace()
                        } else {
                            boundary(ch)
                        }
                    },
                    |q| ch == q,
                )
            {
                if i > target {
                    if relative
                        && quote.is_some()
                        && i + 1 < limit
                        && (cell(i + 1).flags.contains(Flags::HIDDEN)
                            || !cell(i + 1).c.is_whitespace())
                    {
                        return None;
                    }
                    end = i;
                    break;
                }
                candidate = None;
            }
            if ch.is_whitespace() {
                uri = false;
                user_host = false;
            } else if ch == '@' {
                user_host = true;
            } else if ch == '/' && prev == ':' && !user_host {
                uri = true;
            }
            if candidate.is_none() && i > target {
                return None;
            }
            // Absolute paths retain priority inside prompts and assignments.
            // A quoted filename, by contrast, can contain an embedded slash
            // after a space and must be taken as a whole.
            let after_host = prev == ':' && user_host;
            if !uri
                && (after_host || boundary(prev) || prev == '=')
                && matches!(ch, '/' | '~')
                && (candidate.is_none() || relative && candidate.is_some_and(|(_, q)| q.is_none()))
            {
                candidate = Some((i, quote_end(prev)));
                prompt = after_host;
                relative = false;
            } else if candidate.is_none()
                && cwd.is_some()
                && (opening.is_some() || prev.is_whitespace() && word_quote.is_none())
                && (ch.is_alphanumeric() || matches!(ch, '.' | '_'))
            {
                candidate = Some((i, opening));
                prompt = false;
                relative = true;
            }
            // Do not recognize the tail of an embedded string as a filename,
            // e.g. --output="plot one.png" or host:'fig 1.pdf'.
            if cwd.is_some() {
                opening = None;
                if let Some(q) = word_quote {
                    if ch == q {
                        word_quote = None;
                    }
                } else if let Some(q) = quote_end(ch) {
                    word_quote = Some(q);
                    if prev.is_whitespace() {
                        opening = Some(q);
                    }
                }
            }
            prev = ch;
        }
        let (start, quote) = candidate?;
        if end == limit && (quote.is_some() || wrapped(top + last)) {
            return None;
        }
        if prompt {
            // Only recognize user@host:/path in a shell prompt. An scp operand
            // can refer to an entirely different host from the current one.
            let marker = cell(end - 1);
            if !matches!(marker.c, '$' | '#') || marker.flags.contains(Flags::HIDDEN) {
                return None;
            }
            end -= 1;
        }
        if end <= target || start > target {
            return None;
        }

        // Allocate only for a hit. Never expand a glyph into multiple copies
        // when the pointer lands on the second half of a double-width cell.
        let mut path = String::with_capacity((end - start).min(MAX_BYTES));
        let mut spans = Vec::new();
        for y in start / cols..=(end - 1) / cols {
            let left = start.saturating_sub(y * cols);
            let mut right = (end - y * cols).min(cols);
            if cell(y * cols + right - 1)
                .flags
                .contains(Flags::LEADING_WIDE_CHAR_SPACER)
            {
                right -= 1;
            }
            if left < right {
                spans.push((y, left, right));
            }
            for x in left..right {
                let c = cell(y * cols + x);
                if c.flags.contains(Flags::HIDDEN) {
                    return None;
                }
                if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                for &ch in std::slice::from_ref(&c.c)
                    .iter()
                    .chain(c.zerowidth().unwrap_or_default())
                {
                    if unsafe_char(ch) || path.len() + ch.len_utf8() > MAX_BYTES {
                        return None;
                    }
                    path.push(ch);
                }
            }
        }
        if relative {
            path = relative_preview(cwd?, &path)?;
        } else if path.starts_with("//") || !(path.starts_with('/') || path.starts_with("~/")) {
            return None;
        }
        Some(PathHit { path, spans })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn render(cols: u16, rows: u16, s: &str) -> Terminal {
        let mut term = Terminal::new(cols, rows);
        term.feed(s.as_bytes());
        term
    }

    #[test]
    fn colored_pwd_has_one_span_and_never_mutates_selection_or_cursor() {
        let path = "/work/demo-a_2.0/tmp";
        let mut t = render(48, 4, "$ pwd\r\n/work/\x1b[32mdemo-a_2.0\x1b[0m/tmp\r\n$ ");
        t.begin_selection(3, 0, false, 2);
        let before = t.screen().cursor;
        for col in 0..path.len() {
            let hit = t.path_at(col, 1).unwrap();
            assert_eq!(hit.path, path);
            assert_eq!(hit.spans, [(1, 0, path.len())]);
        }
        assert_eq!(t.path_at(path.len(), 1), None);
        assert_eq!(t.path_at(usize::MAX, usize::MAX), None);
        assert_eq!(t.selected_text().as_deref(), Some("pwd"));
        assert_eq!(t.screen().cursor, before);
    }

    #[test]
    fn spaces_in_quotes_wide_and_combining_glyphs_follow_the_grid() {
        let mut t = render(32, 3, "cd \"~/新 目/e\u{301}\"   (/tmp/ok)");
        for x in 4..13 {
            let hit = t.path_at(x, 0).unwrap();
            assert_eq!(hit.path, "~/新 目/e\u{301}");
            assert_eq!(hit.spans, [(0, 4, 13)]);
        }
        for x in [2, 3, 13, 14, 17, 25] {
            assert_eq!(t.path_at(x, 0), None, "{x}");
        }
        assert_eq!(t.path_at(19, 0).unwrap().path, "/tmp/ok");
        t.feed("\r\n路径：/tmp/资料；下一项".as_bytes());
        assert_eq!(t.path_at(14, 1).unwrap().spans, [(1, 6, 15)]);
    }

    #[test]
    fn soft_wrap_skips_wide_padding_and_history_reuses_viewport_rows() {
        let t = render(5, 4, "/abc中文/Z");
        for (x, y) in [
            (0, 0),
            (2, 0),
            (0, 1),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 1),
            (0, 2),
        ] {
            let h = t.path_at(x, y).unwrap();
            assert_eq!(h.path, "/abc中文/Z");
            assert_eq!(h.spans, [(0, 0, 4), (1, 0, 5), (2, 0, 1)]);
        }
        assert_eq!(t.path_at(4, 0), None);
        let mut t = render(7, 3, "/demo/a/b/c/d/e\r\nword\r\nline");
        // Hovering only a clipped suffix must never open a different path.
        assert_eq!(t.path_at(0, 0), None);
        t.scroll(2);
        let hit = t.path_at(4, 1).unwrap();
        assert_eq!(hit.path, "/demo/a/b/c/d/e");
        assert_eq!(hit.spans, [(0, 0, 7), (1, 0, 7), (2, 0, 1)]);
        t.bottom();
        assert_eq!(t.path_at(4, 1), None);
        let mut t = render(6, 2, "log\r\n/tmp/folder");
        t.scroll(1);
        assert_eq!(t.path_at(0, 1), None);
    }

    #[test]
    fn never_opens_metadata_urls_invisible_bytes_or_relative_paths() {
        for s in [
            "http://example.org/data?folder=/tmp/remote",
            "file:///var/tmp",
            "//example.org/work",
            "dir/sub",
            "./a/b",
            "../dir",
            "$TMPDIR/work",
            "~/bad\\ dir",
            "'/tmp/unclosed quote",
            "/tmp/\x1b[8msecret\x1b[0m/tail",
            "/tmp/a\u{202e}b",
            "/work/\u{200b}a",
            "\x1b]8;;file:///test\x07ordinary\x1b]8;;\x07",
        ] {
            let t = render(52, 3, s);
            for col in 0..52 {
                assert_eq!(t.path_at(col, 0), None, "{s} at {col}");
            }
        }
        let t = render(
            64,
            3,
            "\x1b]8;;file:///not-the-target\x07/tmp/show\x1b]8;;\x07",
        );
        assert_eq!(t.path_at(2, 0).unwrap().path, "/tmp/show");
    }

    #[test]
    fn root_home_and_shell_prompts_exclude_prompt_and_remote_operands() {
        let t = render(
            64,
            5,
            "/\r\n~/\r\nguest@host:/work/demo$ ls\r\nadmin@host:~/dir# \r\nscp guest@host:/remote ./",
        );
        assert_eq!(t.path_at(0, 0).unwrap().path, "/");
        assert_eq!(t.path_at(1, 1).unwrap().path, "~/");
        let hit = t.path_at(13, 2).unwrap();
        assert_eq!(hit.path, "/work/demo");
        assert_eq!(hit.spans, [(2, 11, 21)]);
        assert_eq!(t.path_at(21, 2), None);
        assert_eq!(t.path_at(14, 3).unwrap().path, "~/dir");
        assert_eq!(t.path_at(16, 3), None);
        assert_eq!(t.path_at(16, 4), None);
    }

    #[test]
    fn relative_previews_need_osc7_and_only_underline_the_printed_filename() {
        let mut t = render(64, 5, "figure.png  notes.pdf");
        assert!(t.path_at(2, 0).is_none() && t.path_at(16, 0).is_none());
        t.feed(b"\r\n\x1b]7;file://demo.example/dir\x07");
        t.feed("figure.png  ./plots/chr1.PDF  '图 表.jpg'  notes.txt".as_bytes());
        let first = t.path_at(0, 1).unwrap();
        assert_eq!(first.path, "/dir/figure.png");
        assert_eq!(first.spans, [(1, 0, 10)]);
        assert!(t.path_at(10, 1).is_none());
        assert_eq!(t.path_at(19, 1).unwrap().path, "/dir/plots/chr1.PDF");
        assert_eq!(t.path_at(32, 1).unwrap().path, "/dir/图 表.jpg");
        assert!(t.path_at(45, 1).is_none());
        t.feed(b"\r\nguest@host:/work$ cat ~/demo.png /usr/doc.pdf");
        assert_eq!(t.path_at(14, 2).unwrap().path, "/work");
        assert_eq!(t.path_at(25, 2).unwrap().path, "~/demo.png");
        assert_eq!(t.path_at(41, 2).unwrap().path, "/usr/doc.pdf");
        t.feed(b"\r\n\x1b]7;file://demo.example/\x07\x1b[32m\"./chart one.webp\"\x1b[0m");
        assert_eq!(t.path_at(7, 3).unwrap().path, "/chart one.webp");
    }

    #[test]
    fn osc7_does_not_turn_remote_operands_urls_or_options_into_local_names() {
        for word in [
            "https://example.org/demo.png",
            "file:///dir/report.pdf",
            "scp guest@host:folder/image.jpg",
            "guest@host:/elsewhere/a.pdf",
            "host:plot.pdf",
            "host:'fig 1.pdf'",
            "--output=report.pdf",
            "--output=\"plot one.png\"",
            "-f.png",
            "./../wrong.pdf",
            "$HOME/plot.png",
            "a.png.tmp",
            "prefix'foo.pdf'",
            "'document.pdf'extra",
            "x=graph.gif",
            "foo\u{200b}bar.pdf",
        ] {
            let mut t = render(64, 3, "\x1b]7;file://demo.example/dir\x07");
            t.feed(word.as_bytes());
            for col in 0..64 {
                assert!(t.path_at(col, 0).is_none(), "{word} at {col}");
            }
        }
    }

    #[test]
    fn byte_limit_rejects_a_whole_overlong_token_instead_of_opening_a_prefix() {
        let path = "/".to_owned() + &"a".repeat(MAX_BYTES - 1);
        let mut t = render(100, 44, &path);
        assert_eq!(t.path_at(9, 40).unwrap().path, path);
        t.feed("测".as_bytes());
        assert!(t.path_at(0, 0).is_none() && t.path_at(1, 40).is_none());
        t.feed(b" /ok");
        assert_eq!(t.path_at(1, 41).unwrap().path, "/ok");
    }
}
