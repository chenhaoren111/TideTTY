//! The terminal owns the VT parser and screen, but never the connection or the clipboard.
//! Each SSH session needs a fresh Terminal so partially received sequences cannot leak.
use gpui::SharedString;
use std::{sync::mpsc, time::Instant};

use crate::{
    palette::{SELECTION_DELIMITERS, color},
    settings::Theme,
};
use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Indexed, Row, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{
        Config, MIN_COLUMNS, MIN_SCREEN_LINES, Osc52, TermMode,
        cell::{Cell, Flags, LineLength},
        color::Colors,
        point_to_viewport, viewport_to_point,
    },
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb},
};

mod activity;
mod inline;
mod media;
mod path;
mod wheel;
pub use path::PathHit;
pub(crate) use wheel::WheelMode;
pub const INLINE_ROWS: usize = 8;

struct Palette {
    fg: u32,
    bg: u32,
    cursor: u32,
    ansi: [u32; 16],
}

const TIDE: Palette = Palette {
    fg: 0xdce4f2,
    bg: 0x11151f,
    cursor: 0x6de0c0,
    ansi: [
        0x222737, 0xf38191, 0x76dba9, 0xf1c887, 0x82aeff, 0xc6a3f7, 0x72d5df, 0xdce4f2, 0x8493ab,
        0xff9aa7, 0x92efb8, 0xffda96, 0x9fc6ff, 0xdeb7ff, 0x8cebf1, 0xf8fbff,
    ],
};

const GRAPHITE: Palette = Palette {
    fg: 0xe9e7e4,
    bg: 0x191a1e,
    cursor: 0xbba4f9,
    ansi: [
        0x333238, 0xf28e91, 0xa4d6a0, 0xeac17a, 0x91b5ec, 0xc4aff6, 0x80cec9, 0xe9e7e4, 0xa09ca7,
        0xffada8, 0xbfe5b1, 0xfad59c, 0xb1cfff, 0xdec9ff, 0xa5e6dd, 0xfffcf9,
    ],
};

const DAYLIGHT: Palette = Palette {
    fg: 0x263347,
    bg: 0xf8fafc,
    cursor: 0x08766d,
    ansi: [
        0x172033, 0xb52b40, 0x176944, 0x895817, 0x235baa, 0x7542a0, 0x006973, 0x657186, 0x5b697e,
        0xcd2444, 0x087953, 0x9a5d00, 0x225fca, 0x8945ba, 0x00776f, 0x4c596b,
    ],
};

#[derive(Clone, Debug)]
pub struct Run {
    /// Zero-based column and width in terminal cells, not bytes or glyphs.
    pub col: usize,
    pub cells: usize,
    pub text: SharedString,
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
}

#[derive(Clone, Debug)]
pub struct Screen {
    pub lines: Vec<Vec<Run>>,
    pub cursor: Option<(usize, usize)>,
}

struct Size {
    columns: usize,
    rows: usize,
}

impl Size {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            columns: usize::from(cols).max(MIN_COLUMNS),
            rows: usize::from(rows).max(MIN_SCREEN_LINES),
        }
    }
}

impl Dimensions for Size {
    fn columns(&self) -> usize {
        self.columns
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn total_lines(&self) -> usize {
        self.rows
    }
}

struct Responses(mpsc::Sender<Event>);

impl EventListener for Responses {
    fn send_event(&self, event: Event) {
        // Explicit allowlist. In particular, never forward title, clipboard or link actions.
        if matches!(event, Event::PtyWrite(_) | Event::ColorRequest(..)) {
            let _ = self.0.send(event);
        }
    }
}

pub struct Terminal {
    parser: Processor,
    activity: activity::Activity,
    media: media::Media,
    inline: inline::Inline,
    term: Term<Responses>,
    responses: mpsc::Receiver<Event>,
    palette: &'static Palette,
    selection_bg: u32,
}

impl Terminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        let (tx, rx) = mpsc::channel();
        let config = Config {
            scrolling_history: 10_000,
            osc52: Osc52::Disabled,
            semantic_escape_chars: SELECTION_DELIMITERS.into(),
            ..Config::default()
        };
        Self {
            parser: Processor::new(),
            activity: activity::Activity::default(),
            media: media::Media::default(),
            inline: inline::Inline::default(),
            term: Term::new(config, &Size::new(cols, rows), Responses(tx)),
            responses: rx,
            palette: &TIDE,
            selection_bg: color(Theme::Tide, 0x285061),
        }
    }

    /// Existing cells retain their original color specifiers, including in scrollback.
    pub fn set_theme(&mut self, theme: Theme) {
        self.selection_bg = color(theme, 0x285061);
        self.palette = match theme {
            Theme::Tide => &TIDE,
            Theme::Graphite => &GRAPHITE,
            Theme::Daylight => &DAYLIGHT,
        };
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = Size::new(cols, rows);
        self.reserve_history_width(size.columns);
        self.term.resize(size);
        self.activity.invalidate();
        self.clear_evicted_selection();
    }

    // Alacritty grows each row with Vec::resize_with. Even a single extra
    // column can double all 10,000 allocations. Give long histories smaller
    // growth steps while leaving actual reflow (and the cursor) to Alacritty.
    fn reserve_history_width(&mut self, columns: usize) {
        let grid = self.term.grid_mut();
        if columns <= grid.columns() || grid.history_size() <= grid.screen_lines() {
            return;
        }

        for line in grid.topmost_line().0..0 {
            let row = &mut grid[Line(line)];
            let len = row.len();
            // Taking the entire prefix moves the original Vec without cloning
            // cells. Keep its length unchanged so wrapped lines reflow normally.
            let mut cells = row.front_split_off(len);
            if columns > cells.capacity() {
                let target = columns.max(len + len / 4);
                cells.reserve_exact(target - len);
            }
            // Row's occupied count is an upper bound used on the next reset.
            *row = Row::from_vec(cells, len);
        }
    }

    /// Use the same parser across packets. It buffers partial UTF-8, CSI, and OSC input.
    pub fn feed(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.finish_timed_out_update();
        let was_alternate = self.alternate();
        self.media.feed(data, |part| {
            if let media::Part::Text(bytes) = part {
                self.activity.feed(bytes);
                self.parser.advance(&mut self.term, bytes);
                return;
            }
            // Flush any pending DEC synchronized output before reserving grid
            // cells, so the marker follows all preceding text and cursor moves.
            if self.parser.sync_timeout().sync_timeout().is_some() {
                self.parser.stop_sync(&mut self.term);
            }
            self.activity.invalidate();
            if let media::Part::Inline(bytes) = part {
                self.inline.place(&mut self.term, bytes);
            } else {
                self.parser
                    .advance(&mut self.term, b"\r\n[Preview unavailable]\r\n");
            }
        });
        if was_alternate && !self.alternate() {
            self.activity = activity::Activity::default();
        }
        self.clear_evicted_selection();
        self.replies()
    }

    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// A missing synchronized-output terminator (DEC 2026)
    /// must not leave a full-screen application permanently frozen.
    pub fn flush_expired(&mut self) -> (bool, Vec<Vec<u8>>) {
        let changed = self.finish_timed_out_update();
        (changed, self.replies())
    }

    fn finish_timed_out_update(&mut self) -> bool {
        if self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|end| end <= Instant::now())
        {
            self.parser.stop_sync(&mut self.term);
            self.activity.invalidate();
            self.clear_evicted_selection();
            true
        } else {
            false
        }
    }

    fn replies(&self) -> Vec<Vec<u8>> {
        self.responses
            .try_iter()
            .filter_map(|event| {
                let reply = match event {
                    Event::PtyWrite(message) => message,
                    Event::ColorRequest(index, format)
                        if index < alacritty_terminal::term::color::COUNT =>
                    {
                        let color = indexed(index, self.term.colors(), self.palette);
                        format(Rgb {
                            r: (color >> 16) as u8,
                            g: (color >> 8) as u8,
                            b: color as u8,
                        })
                    }
                    _ => return None,
                };
                Some(reply.into_bytes())
            })
            .collect()
    }

    /// Positive deltas look back into history. Incoming bytes do not force the user to the bottom.
    pub fn scroll(&mut self, lines: i32) {
        self.term
            .scroll_display(Scroll::Delta(lines.clamp(-10_000, 10_000)));
    }

    pub fn bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }
    pub fn app_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }
    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }
    pub fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Examine only the live cursor row, never the scrollback viewport. Do not
    /// submit shell commands to full-screen programs, a password prompt or an
    /// unfinished command. Unsupported prompt formats fail closed.
    pub fn shell_prompt(&self) -> bool {
        let mode = self.term.mode();
        if mode.intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE)
            || !mode.contains(TermMode::SHOW_CURSOR)
            || self.activity.in_codex()
            || self.codex_busy()
            || self.sync_deadline().is_some()
        {
            return false;
        }
        let grid = self.term.grid();
        let p = grid.cursor.point;
        let row = &grid[p.line][..];
        let (before, after) = row.split_at(p.column.0);
        if after.iter().any(|cell| cell.c != ' ') || !before.last().is_some_and(|c| c.c == ' ') {
            return false;
        }
        let mut chars = before
            .iter()
            .rev()
            .map(|cell| visible_glyph(cell).0)
            .skip_while(|c| *c == ' ');
        let suffix = chars.next();
        match suffix {
            Some('❯') => mode.contains(TermMode::BRACKETED_PASTE),
            Some('$' | '#' | '%') => match chars.next() {
                None => true,
                Some(c) if c.is_whitespace() => mode.contains(TermMode::BRACKETED_PASTE),
                Some(c) if c.is_ascii_digit() && suffix == Some('%') => false,
                Some(c) => {
                    matches!(c, ']' | ')' | '~' | '/')
                        || before.iter().any(|cell| cell.c == '@')
                        || mode.contains(TermMode::BRACKETED_PASTE)
                        || ["bash-", "sh-", "zsh-"].iter().any(|prefix| {
                            before
                                .iter()
                                .take(prefix.len())
                                .map(|cell| cell.c)
                                .eq(prefix.chars())
                        })
                }
            },
            _ => false,
        }
    }

    /// Convert the mouse position into scrollback coordinates. A double-width
    /// glyph has a single left and right edge, even though it spans two cells.
    fn selection_anchor(&self, col: usize, row: usize, right_half: bool) -> (Point, Side) {
        let grid = self.term.grid();
        let point = viewport_to_point(
            grid.display_offset(),
            Point::new(
                row.min(grid.screen_lines() - 1),
                Column(col.min(grid.columns() - 1)),
            ),
        );
        let flags = grid[point].flags;
        let side = if flags.contains(Flags::WIDE_CHAR_SPACER)
            || (right_half && !flags.contains(Flags::WIDE_CHAR))
        {
            Side::Right
        } else {
            Side::Left
        };
        (point, side)
    }

    pub fn begin_selection(&mut self, col: usize, row: usize, right_half: bool, clicks: usize) {
        let (mut point, side) = self.selection_anchor(col, row, right_half);
        let grid = self.term.grid();
        if clicks == 2 && point.column.0 > 0 && grid[point].flags.contains(Flags::WIDE_CHAR_SPACER)
        {
            point.column -= 1;
        }
        let ch = grid[point].c;
        let ty = match clicks {
            0 | 1 => SelectionType::Simple,
            // Selecting a separator must not capture the words on both sides.
            2 if SELECTION_DELIMITERS.contains(ch) => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        let mut selection = Selection::new(ty, point, side);
        if clicks == 2 && ty == SelectionType::Simple && !ch.is_whitespace() {
            selection.include_all();
        }
        self.term.selection = Some(selection);
    }

    pub fn extend_selection(&mut self, col: usize, row: usize, right_half: bool) {
        let (point, side) = self.selection_anchor(col, row, right_half);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    // A still-held drag can outlive its anchor in the bounded scrollback. Drop
    // it before the next mouse event can select unrelated rows from the new top.
    fn clear_evicted_selection(&mut self) {
        if self
            .term
            .selection
            .as_ref()
            .is_some_and(|s| s.intersects_range(..self.term.topmost_line()))
        {
            self.clear_selection();
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .is_some_and(|selection| !selection.is_empty())
    }

    /// Alacritty's raw string extraction includes SGR-concealed characters. Use
    /// its native range, but copy the same visible glyphs we draw on screen.
    pub fn selected_text(&self) -> Option<String> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        let text = self.text_between(range.start, range.end);
        (!text.trim().is_empty()).then_some(text)
    }

    pub fn visible_text(&self) -> String {
        let grid = self.term.grid();
        let offset = grid.display_offset();
        let first = viewport_to_point(offset, Point::new(0, Column(0)));
        let last = viewport_to_point(
            offset,
            Point::new(grid.screen_lines() - 1, grid.last_column()),
        );
        let mut text = self.text_between(first, last);
        // Only whole-screen copies discard unused rows below the prompt.
        text.truncate(text.trim_end().len());
        text
    }

    fn text_between(&self, start: Point, finish: Point) -> String {
        let grid = self.term.grid();
        let mut text = String::new();
        for line in (start.line.0..=finish.line.0).map(Line) {
            let row = &grid[line];
            let mut first = if line == start.line {
                start.column.0
            } else {
                0
            };
            if first > 0 && row[Column(first)].flags.contains(Flags::WIDE_CHAR_SPACER) {
                first -= 1;
            }
            let end = if line == finish.line {
                finish.column.0 + 1
            } else {
                grid.columns()
            };
            for col in first..end.min(row.line_length().0) {
                let cell = &row[Column(col)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let (ch, combining) = visible_glyph(cell);
                text.push(ch);
                text.extend(combining.iter().copied());
                if ch == ' ' && cell.flags.contains(Flags::WIDE_CHAR) {
                    text.push(' ');
                }
            }
            if line != finish.line && !row[grid.last_column()].flags.contains(Flags::WRAPLINE) {
                text.push('\n');
            }
        }
        text
    }

    /// Build just the visible rows. Fixed-width ASCII can be shaped as a single run.
    /// Isolate wide/combined glyphs so a fallback font cannot shift subsequent columns.
    pub fn screen(&self) -> Screen {
        let view = self.term.renderable_content();
        let rows = self.term.screen_lines();
        let cursor = point_to_viewport(view.display_offset, view.cursor.point)
            .filter(|p| view.cursor.shape != CursorShape::Hidden && p.line < rows)
            .map(|p| (p.column.0, p.line));
        let mut lines: Vec<Vec<Run>> = vec![Vec::new(); rows];
        // Keep one scratch buffer for the entire frame. Short runs (including
        // individual wide glyphs) fit inline in the text shaper's SharedString.
        let mut text = String::new();
        let trim_padding =
            view.selection.is_none() && view.colors[NamedColor::Background as usize].is_none();
        for (y, row) in lines.iter_mut().enumerate() {
            let line = Line(y as i32 - view.display_offset as i32);
            let mut cells = &self.term.grid()[line][..];
            // Most log lines end in untouched cells. Don't build and then
            // discard their strings. Selection and OSC 11 can color blanks.
            if trim_padding {
                while let Some((last, rest)) = cells.split_last() {
                    if last.c != ' '
                        || !last.flags.is_empty()
                        || last.extra.is_some()
                        || last.bg != Color::Named(NamedColor::Background)
                    {
                        break;
                    }
                    cells = rest;
                }
            }
            let mut previous_ascii = false;
            for (col, cell) in cells.iter().enumerate() {
                let flags = cell.flags;
                if flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let width = if flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
                let mut fg = resolve(cell.fg, view.colors, self.palette);
                let mut bg = resolve(cell.bg, view.colors, self.palette);
                if flags.contains(Flags::DIM) {
                    fg = dim(fg, self.palette);
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if view.selection.is_some_and(|range| {
                    let entry = Indexed {
                        point: Point::new(line, Column(col)),
                        cell,
                    };
                    range.contains_cell(&entry, view.cursor.point, CursorShape::Beam)
                }) {
                    fg = self.palette.fg;
                    bg = self.selection_bg;
                }
                let bold = flags.contains(Flags::BOLD);
                let (ch, combining) = visible_glyph(cell);
                let ascii = width == 1 && ch.is_ascii() && combining.is_empty();
                if previous_ascii
                    && ascii
                    && let Some(last) = row.last_mut()
                    && last.col + last.cells == col
                    && (last.fg, last.bg, last.bold) == (fg, bg, bold)
                {
                    last.cells += 1;
                    text.push(ch);
                } else {
                    if let Some(last) = row.last_mut() {
                        last.text = SharedString::from(text.as_str());
                        text.clear();
                    }
                    text.push(ch);
                    text.extend(combining.iter().copied());
                    if ch == ' ' && width == 2 {
                        text.push(' ');
                    }
                    row.push(Run {
                        col,
                        cells: width,
                        text: SharedString::default(),
                        fg,
                        bg,
                        bold,
                    });
                }
                previous_ascii = ascii;
            }
            if let Some(last) = row.last_mut() {
                last.text = SharedString::from(text.as_str());
                text.clear();
            }
        }
        // Trim only invisible trailing padding. Spaces with a background still paint cells.
        for line in &mut lines {
            while let Some(last) = line.last_mut() {
                if last.bg != self.palette.bg {
                    break;
                }
                let len = last.text.trim_end_matches(' ').len();
                if len != last.text.len() {
                    last.cells -= last.text.len() - len;
                    last.text = SharedString::from(&last.text[..len]);
                }
                if len != 0 {
                    break;
                }
                line.pop();
            }
        }
        Screen { lines, cursor }
    }
}

// The grid already accounts for tab stops. Never expand tabs again in the text shaper.
fn visible_glyph(cell: &Cell) -> (char, &[char]) {
    if cell.c.is_control()
        || cell
            .flags
            .intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
    {
        (' ', &[])
    } else {
        (cell.c, cell.zerowidth().unwrap_or_default())
    }
}

fn rgb(color: Rgb) -> u32 {
    u32::from_be_bytes([0, color.r, color.g, color.b])
}

fn dim(color: u32, defaults: &Palette) -> u32 {
    let [_, r, g, b] = color.to_be_bytes();
    // Faint text should lose contrast on a light background too.
    let target = if defaults.bg == DAYLIGHT.bg { 255 } else { 0 };
    let fade = |v: u8| ((u16::from(v) * 2 + target) / 3) as u8;
    u32::from_be_bytes([0, fade(r), fade(g), fade(b)])
}

fn resolve(color: Color, palette: &Colors, defaults: &Palette) -> u32 {
    match color {
        Color::Spec(value) => rgb(value),
        Color::Named(named) => indexed(named as usize, palette, defaults),
        Color::Indexed(i) => indexed(usize::from(i), palette, defaults),
    }
}

fn indexed(i: usize, palette: &Colors, defaults: &Palette) -> u32 {
    if let Some(override_color) = palette[i] {
        return rgb(override_color);
    }
    match i {
        0..=15 => defaults.ansi[i],
        16..=231 => {
            let levels = [0, 95, 135, 175, 215, 255];
            let index = i - 16;
            u32::from_be_bytes([
                0,
                levels[index / 36],
                levels[(index / 6) % 6],
                levels[index % 6],
            ])
        }
        232..=255 => 0x010101 * (8 + 10 * (i as u32 - 232)),
        257 => defaults.bg,
        258 => defaults.cursor,
        259..=266 => dim(defaults.ansi[i - 259], defaults),
        267 => defaults.ansi[15],
        268 => dim(defaults.fg, defaults),
        _ => defaults.fg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(screen: &Screen, y: usize) -> String {
        screen.lines[y].iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn split_utf8_and_combining_characters_preserve_columns() {
        let mut term = Terminal::new(20, 3);
        for b in "A中e\u{301}Z".bytes() {
            assert!(term.feed(&[b]).is_empty());
        }
        let s = term.screen();
        assert_eq!(line(&s, 0), "A中e\u{301}Z");
        assert_eq!(s.lines[0][1].cells, 2);
        assert_eq!(s.lines[0].last().unwrap().col, 4);
        assert_eq!(s.cursor, Some((5, 0)));
    }

    #[test]
    fn ansi_color_inverse_and_hidden_text() {
        let mut term = Terminal::new(30, 5);
        term.feed(b"\x1b[1;38;2;1;2;3;48;5;196mX\x1b[7mY\x1b[0;8msecret");
        let screen = term.screen();
        let x = &screen.lines[0][0];
        let y = &screen.lines[0][1];
        assert!(x.bold);
        assert_eq!((x.fg, x.bg), (0x010203, 0xff0000));
        assert_eq!((y.fg, y.bg), (0xff0000, 0x010203));
        assert_eq!(line(&screen, 0), "XY");
    }

    #[test]
    fn changing_theme_recolors_existing_cells_but_keeps_truecolor_and_cube() {
        let mut term = Terminal::new(24, 3);
        term.feed(b"A\x1b[31mB\x1b[38;5;12mC\x1b[38;2;1;2;3;48;5;196mD\x1b[0m");
        for (theme, palette) in [
            (Theme::Graphite, &GRAPHITE),
            (Theme::Daylight, &DAYLIGHT),
            (Theme::Tide, &TIDE),
        ] {
            term.set_theme(theme);
            let screen = term.screen();
            let row = &screen.lines[0];
            assert_eq!(line(&screen, 0), "ABCD");
            assert!(screen.lines[1].is_empty());
            assert_eq!(screen.cursor, Some((4, 0)));
            assert_eq!((row[0].fg, row[0].bg), (palette.fg, palette.bg));
            assert_eq!(row[1].fg, palette.ansi[1]);
            assert_eq!(row[2].fg, palette.ansi[12]);
            assert_eq!((row[3].fg, row[3].bg), (0x010203, 0xff0000));
        }
    }

    #[test]
    fn theme_queries_respect_osc_overrides_and_resets() {
        let mut term = Terminal::new(12, 3);
        term.feed(b"\x1b]4;1;rgb:12/34/56\x07\x1b[31mR");
        term.set_theme(Theme::Daylight);
        assert_eq!(term.screen().lines[0][0].fg, 0x123456);
        assert_eq!(
            term.feed(b"\x1b]4;1;?\x07\x1b]10;?;?;?\x07"),
            vec![
                b"\x1b]4;1;rgb:1212/3434/5656\x07".to_vec(),
                b"\x1b]10;rgb:2626/3333/4747\x07".to_vec(),
                b"\x1b]11;rgb:f8f8/fafa/fcfc\x07".to_vec(),
                b"\x1b]12;rgb:0808/7676/6d6d\x07".to_vec(),
            ]
        );
        term.feed(b"\x1b]104;1\x07");
        assert_eq!(term.screen().lines[0][0].fg, DAYLIGHT.ansi[1]);
    }

    #[test]
    fn switching_theme_preserves_scrollback_and_partial_escape_sequences() {
        let mut term = Terminal::new(12, 2);
        term.feed(b"first\r\nsecond\r\nthird\x1b[3");
        term.scroll(1);
        term.set_theme(Theme::Graphite);
        let scrolled = term.screen();
        assert_eq!(scrolled.cursor, None);
        assert_eq!(line(&scrolled, 0), "first");
        assert_eq!(scrolled.lines[0][0].fg, GRAPHITE.fg);
        term.bottom();
        term.feed(b"2m!");
        let screen = term.screen();
        assert_eq!(line(&screen, 1), "third!");
        assert_eq!(screen.lines[1][1].fg, GRAPHITE.ansi[2]);
    }

    #[test]
    fn alternate_screen_resize_and_modes() {
        let mut term = Terminal::new(12, 4);
        term.feed(b"shell\x1b[?1049h\x1b[Hvim\x1b[?25l\x1b[?1h\x1b[?2004h");
        assert!(term.alternate() && term.app_cursor() && term.bracketed_paste());
        assert_eq!(term.screen().cursor, None);
        assert_eq!(line(&term.screen(), 0), "vim");
        term.resize(30, 6);
        assert_eq!(term.screen().lines.len(), 6);
        term.feed(b"\x1b[?1049l\x1b[?25h\x1b[?1l\x1b[?2004l");
        assert!(!term.alternate() && !term.app_cursor() && !term.bracketed_paste());
        assert_eq!(line(&term.screen(), 0), "shell");
        assert_eq!(term.feed(b"\x1b[18t"), vec![b"\x1b[8;6;30t".to_vec()]);
    }

    #[test]
    fn history_and_replies_are_independent() {
        let mut term = Terminal::new(10, 2);
        term.feed(b"first\r\nsecond\r\nthird");
        term.scroll(1);
        assert_eq!(line(&term.screen(), 0), "first");
        assert_eq!(term.screen().cursor, None);
        term.bottom();
        assert_eq!(line(&term.screen(), 1), "third");
        assert_eq!(term.feed(b"\x1b[6n"), vec![b"\x1b[2;6R".to_vec()]);
    }

    #[test]
    fn blank_padding_preserves_background_overrides_and_selection() {
        let mut term = Terminal::new(12, 3);
        term.feed(b"x\x1b[48;2;1;2;3m  \x1b[0m");
        let screen = term.screen();
        assert_eq!(line(&screen, 0), "x  ");
        assert_eq!(screen.lines[0][1].bg, 0x010203);
        assert!(screen.lines[1].is_empty());
        term.begin_selection(4, 1, false, 1);
        term.extend_selection(8, 1, true);
        let screen = term.screen();
        let marked = screen.lines[1].last().unwrap();
        assert_eq!(
            (marked.col, marked.cells, marked.bg),
            (4, 5, term.selection_bg)
        );
        term.clear_selection();
        term.feed(b"\x1b]11;rgb:12/34/56\x07");
        let screen = term.screen();
        assert_eq!(screen.lines[1][0].bg, 0x123456);
        assert_eq!(screen.lines[1][0].cells, 12);
        term.feed(b"\x1b]111\x07");
        assert!(term.screen().lines[1].is_empty());
    }

    #[test]
    fn growing_full_scrollback_retains_all_lines_without_doubling_each_row() {
        let mut term = Terminal::new(24, 4);
        for n in 0..10_004 {
            term.feed(format!("{n:05}\r\n").as_bytes());
        }
        term.resize(25, 4);
        assert_eq!(term.term.grid().history_size(), 10_000);
        term.scroll(10_000);
        assert_eq!(line(&term.screen(), 0), "00001");
        term.bottom();
        assert_eq!(line(&term.screen(), 2), "10003");
        let row = &mut term.term.grid_mut()[Line(-1)];
        let cells = row.front_split_off(row.len());
        assert!((25..48).contains(&cells.capacity()));
    }

    #[test]
    fn history_growth_matches_native_reflow_and_recycled_rows() {
        let mut term = Terminal::new(16, 4);
        let mut reference = Terminal::new(16, 4);
        let data = "\x1b[32mtest中e\u{301}\x1b[0m 1234567890中文\r\n".repeat(100);
        for (cols, rows) in [(19, 6), (20, 5), (12, 4), (27, 7), (29, 4)] {
            for t in [&mut term, &mut reference] {
                t.feed(data.as_bytes());
                t.scroll(25);
            }
            term.resize(cols, rows);
            reference.term.resize(Size::new(cols, rows));
            let (a, b) = (term.term.grid(), reference.term.grid());
            assert_eq!(a.cursor.point, b.cursor.point);
            assert_eq!(a.display_offset(), b.display_offset());
            assert_eq!(a.history_size(), b.history_size());
            for y in a.topmost_line().0..=a.bottommost_line().0 {
                assert_eq!(a[Line(y)], b[Line(y)]);
            }
        }
        for t in [&mut term, &mut reference] {
            t.bottom();
            t.feed("a\r\n".repeat(10_100).as_bytes());
            t.scroll(10_000);
            assert_eq!(line(&t.screen(), 0), "a");
        }
    }

    #[test]
    fn mixed_runs_preserve_styles_combining_marks_and_row_boundaries() {
        let mut term = Terminal::new(76, 4);
        let message = "123456789012345678901234567890";
        term.feed(
            format!("{message}中\x1b[1;31m中\x1b[0me\u{301}  \r\n\r\n中{message}").as_bytes(),
        );
        let screen = term.screen();
        assert_eq!(line(&screen, 0), format!("{message}中中e\u{301}"));
        assert!(screen.lines[1].is_empty());
        assert_eq!(line(&screen, 2), format!("中{message}"));
        let runs = &screen.lines[0];
        assert_eq!(runs.len(), 4);
        assert!(!runs[1].bold && runs[2].bold);
        assert_ne!(runs[1].fg, runs[2].fg);
        assert_eq!((runs[3].col, runs[3].cells), (34, 1));
        assert_eq!(screen.lines[2][1].col, 2);
    }

    #[test]
    fn tabs_use_grid_stops_not_font_layout() {
        let mut term = Terminal::new(20, 3);
        term.feed(b"a\tb");
        assert_eq!(line(&term.screen(), 0), "a       b");
        assert_eq!(term.screen().cursor, Some((9, 0)));
    }

    #[test]
    fn clipboard_queries_and_writes_are_ignored() {
        let mut term = Terminal::new(12, 2);
        assert!(term.feed(b"\x1b]52;c;?\x07\x1b]52;c;QQ==\x07").is_empty());
        assert!(term.flush_expired().1.is_empty());
        assert_eq!(term.screen().cursor, Some((0, 0)));
    }

    #[test]
    fn double_click_selects_entire_path_even_when_wrapped() {
        let mut term = Terminal::new(10, 5);
        let path = "/work/demo-team/a_1.tsv";
        term.feed(format!("$ pwd\r\n{path}\r\n$ ").as_bytes());
        for i in 0..path.len() {
            term.begin_selection(i % 10, 1 + i / 10, true, 2);
            assert_eq!(term.selected_text().as_deref(), Some(path), "byte {i}");
        }
        term.begin_selection(1, 0, false, 2);
        assert!(!term.has_selection());
        term.begin_selection(4, 0, false, 3);
        assert_eq!(term.selected_text().as_deref(), Some("$ pwd"));
        term.extend_selection(3, 2, false);
        assert_eq!(term.selected_text().unwrap(), format!("$ pwd\n{path}"));
    }

    #[test]
    fn double_click_respects_punctuation_on_both_halves_of_a_wide_cell() {
        let mut term = Terminal::new(30, 2);
        term.feed("path：/tmp/示例；next".as_bytes());
        for col in [4, 5] {
            term.begin_selection(col, 0, false, 2);
            assert_eq!(term.selected_text().as_deref(), Some("："));
        }
        for col in 6..15 {
            term.begin_selection(col, 0, false, 2);
            assert_eq!(term.selected_text().as_deref(), Some("/tmp/示例"));
        }
    }

    #[test]
    fn drag_uses_cell_edges_in_both_directions_and_preserves_hard_breaks() {
        let mut term = Terminal::new(10, 3);
        term.feed(b"abc def\r\nghi");
        term.begin_selection(1, 0, true, 1);
        assert!(!term.has_selection());
        assert!(term.selected_text().is_none());
        term.extend_selection(2, 1, false);
        assert_eq!(term.selected_text().as_deref(), Some("c def\ngh"));
        term.begin_selection(2, 1, false, 1);
        term.extend_selection(1, 0, true);
        assert_eq!(term.selected_text().as_deref(), Some("c def\ngh"));
        term.clear_selection();
        assert!(!term.has_selection());
        term.extend_selection(1, 0, false);
        assert!(term.selected_text().is_none());
    }

    #[test]
    fn multiline_copy_distinguishes_soft_wraps_selected_blanks_and_unused_rows() {
        let mut term = Terminal::new(5, 6);
        term.feed(b"abcdef\r\n\r\n  XY\r\n");
        for (start, end) in [((0, 0), (1, 4)), ((1, 4), (0, 0))] {
            term.begin_selection(start.0, start.1, false, 1);
            term.extend_selection(end.0, end.1, false);
            assert_eq!(term.selected_text().as_deref(), Some("abcdef\n\n  XY\n"));
            assert_eq!(term.visible_text(), "abcdef\n\n  XY");
        }
    }

    #[test]
    fn whole_screen_copy_follows_viewport_and_masks_hidden_text() {
        let mut term = Terminal::new(20, 3);
        term.feed(b"one\r\na\x1b[8msecret\x1b[0mz\r\nthree\r\nfour");
        assert_eq!(term.visible_text(), "a      z\nthree\nfour");
        term.scroll(1);
        assert_eq!(term.visible_text(), "one\na      z\nthree");
    }

    #[test]
    fn wide_glyphs_and_combining_marks_copy_once_with_correct_cell_widths() {
        let mut term = Terminal::new(10, 3);
        term.feed("A中e\u{301}Z".as_bytes());
        term.begin_selection(1, 0, true, 1);
        term.extend_selection(2, 0, false);
        assert_eq!(term.selected_text().as_deref(), Some("中"));
        term.extend_selection(3, 0, true);
        assert_eq!(term.selected_text().as_deref(), Some("中e\u{301}"));
        term.begin_selection(2, 0, false, 2);
        assert_eq!(term.selected_text().as_deref(), Some("A中e\u{301}Z"));
        let mut wrapped = Terminal::new(5, 3);
        wrapped.feed("demo测试".as_bytes());
        wrapped.begin_selection(1, 1, true, 2);
        assert_eq!(wrapped.selected_text().as_deref(), Some("demo测试"));
    }

    #[test]
    fn selection_never_copies_concealed_text_or_its_combining_marks() {
        let mut term = Terminal::new(20, 2);
        term.feed("a\x1b[8m中e\u{301}\x1b[0mb".as_bytes());
        term.begin_selection(0, 0, false, 3);
        assert_eq!(term.selected_text().as_deref(), Some("a   b"));
        term.begin_selection(1, 0, false, 1);
        term.extend_selection(3, 0, true);
        assert!(term.selected_text().is_none());
    }

    #[test]
    fn selection_follows_history_but_not_other_screens_or_sessions() {
        let mut term = Terminal::new(10, 2);
        term.feed(b"first\r\nsecond\r\nthird");
        term.scroll(1);
        term.begin_selection(3, 0, true, 2);
        assert_eq!(term.selected_text().as_deref(), Some("first"));
        term.feed(b"\r\nfourth");
        term.bottom();
        assert_eq!(term.selected_text().as_deref(), Some("first"));
        assert!(!Terminal::new(10, 2).has_selection());
        term.feed(b"\x1b[?1049h");
        assert!(!term.has_selection());
    }

    #[test]
    fn pending_drag_cannot_revive_evicted_scrollback() {
        let mut term = Terminal::new(6, 2);
        term.feed(b"first\r\nsecond");
        term.begin_selection(2, 0, false, 1);
        term.feed(&b"\r\nnew".repeat(10_002));
        term.scroll(i32::MAX);
        term.extend_selection(usize::MAX, usize::MAX, true);
        assert!(!term.has_selection());
        assert!(term.selected_text().is_none());
        assert_eq!(line(&term.screen(), 0), "new");
        term.begin_selection(0, 0, false, 1);
        term.extend_selection(2, 1, true);
        assert_eq!(term.selected_text().as_deref(), Some("new\nnew"));
        // Even one expired endpoint must not silently select unrelated content.
        term.feed(b"\r\nmore");
        assert!(!term.has_selection());
        assert!(term.selected_text().is_none());
    }

    #[test]
    fn pending_drag_survives_scrolling_but_stops_at_grid_changes() {
        let mut term = Terminal::new(8, 2);
        term.feed(b"first\r\nsecond");
        term.begin_selection(0, 0, false, 1);
        term.feed(b"\r\nthird\r\nfourth");
        term.scroll(1);
        term.extend_selection(1, 1, true);
        assert_eq!(term.selected_text().as_deref(), Some("first\nsecond\nth"));
        term.resize(4, 1);
        term.extend_selection(usize::MAX, usize::MAX, true);
        assert!(term.selected_text().is_none());
        term.begin_selection(0, 0, false, 1);
        term.feed(b"\x1b[?1049h\x1b[Htest");
        term.extend_selection(2, 0, true);
        assert!(term.selected_text().is_none());
        term.begin_selection(1, 0, false, 2);
        assert_eq!(term.selected_text().as_deref(), Some("test"));
        term.feed(b"\x1b[?1049l");
        term.extend_selection(3, 0, true);
        assert!(term.selected_text().is_none());
    }

    #[test]
    fn selection_highlight_respects_theme_and_does_not_rewrite_ansi() {
        let mut term = Terminal::new(20, 2);
        term.feed(b"a \x1b[7;31mtest\x1b[0m z");
        term.begin_selection(4, 0, true, 2);
        for theme in [Theme::Tide, Theme::Graphite, Theme::Daylight] {
            term.set_theme(theme);
            let s = term.screen();
            let run = &s.lines[0][1];
            assert_eq!((run.col, run.cells, run.text.as_str()), (2, 4, "test"));
            assert_eq!(run.bg, color(theme, 0x285061));
            assert_eq!(run.fg, term.palette.fg);
            assert_eq!(s.lines[0][2].bg, term.palette.bg);
        }
        term.clear_selection();
        assert_eq!(term.screen().lines[0][1].bg, DAYLIGHT.ansi[1]);
    }
}
