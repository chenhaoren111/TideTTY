//! Per-PTY Codex activity. No input, conversation, or window titles are
//! recorded. Native status also inhibits shell updates inside Codex.
use super::{Line, Terminal, visible_glyph};
use std::cell::Cell;

// The VT processor ignores OSC 7501. Match only the small set of lifecycle
// records emitted by Codex's tui/src/terminal_program_status.rs. Matching a
// prefix and a bitset of alternatives lets us handle arbitrary SSH packet
// boundaries without a second VT parser or accumulating OSC payloads.
const PREFIX: &[u8] = b"\x1b]7501;state=";
#[derive(Clone, Copy)]
enum Signal {
    Working,
    Paused,
    Dialog,
    Dismiss,
    Clear,
}

const RECORDS: &[(&[u8], Signal)] = &[
    (b"working:app=codex", Signal::Working),
    (b"idle:app=codex", Signal::Paused),
    (b"done:app=codex", Signal::Paused),
    (b"error:app=codex", Signal::Paused),
    (b"blocked:app=codex", Signal::Paused),
    (b"blocked:app=codex:kind=permission", Signal::Paused),
    (b"blocked:app=codex:kind=question", Signal::Paused),
    (b"blocked:app=codex:kind=auth", Signal::Paused),
    (
        b"blocked:app=codex:kind=permission:id=startup/trust",
        Signal::Dialog,
    ),
    (
        b"blocked:app=codex:kind=permission:id=startup/hooks",
        Signal::Dialog,
    ),
    (
        b"blocked:app=codex:kind=question:id=startup/update",
        Signal::Dialog,
    ),
    (b"clear:id=startup/trust", Signal::Dismiss),
    (b"clear:id=startup/hooks", Signal::Dismiss),
    (b"clear:id=startup/update", Signal::Dismiss),
    (b"clear", Signal::Clear),
];
const _: () = assert!(RECORDS.len() <= u16::BITS as usize);

#[derive(Default)]
pub(super) struct Activity {
    pos: usize,
    candidates: u16,
    awaiting_st: Option<Signal>,
    native: Option<bool>,
    in_codex: bool,
    dialog: bool,
    fallback: Cell<Option<bool>>,
}

impl Activity {
    pub(super) fn in_codex(&self) -> bool {
        self.in_codex
    }
    pub(super) fn invalidate(&self) {
        self.fallback.set(None);
    }

    fn apply(&mut self, signal: Signal) {
        self.in_codex = !matches!(signal, Signal::Clear);
        match signal {
            Signal::Working => self.native = Some(true),
            Signal::Paused => self.native = Some(false),
            Signal::Dialog => self.dialog = true,
            Signal::Dismiss => self.dialog = false,
            Signal::Clear => {
                // Avoid relighting a stale footer during teardown.
                self.native = Some(false);
                self.dialog = false;
            }
        }
    }

    pub(super) fn feed(&mut self, mut bytes: &[u8]) {
        self.invalidate();
        while !bytes.is_empty() {
            if self.pos == 0 && self.awaiting_st.is_none() {
                let Some(start) = bytes.iter().position(|b| *b == 0x1b) else {
                    break;
                };
                bytes = &bytes[start..];
            }
            let b = bytes[0];
            bytes = &bytes[1..];
            if let Some(signal) = self.awaiting_st.take()
                && b == b'\\'
            {
                self.apply(signal);
                continue;
            }
            if let Some(expected) = PREFIX.get(self.pos) {
                if b == *expected {
                    self.pos += 1;
                    self.candidates = u16::MAX;
                } else {
                    if self.pos == 1 && b == b'c' {
                        *self = Self::default(); // RIS
                    }
                    self.pos = usize::from(b == 0x1b);
                }
                continue;
            }
            let index = self.pos - PREFIX.len();
            let mut remaining = 0;
            for (i, &(record, signal)) in RECORDS.iter().enumerate() {
                let bit = 1 << i;
                if self.candidates & bit == 0 {
                    continue;
                }
                if record.get(index) == Some(&b) {
                    remaining |= bit;
                } else if index == record.len() {
                    match b {
                        0x07 => self.apply(signal),
                        0x1b => self.awaiting_st = Some(signal),
                        _ => {}
                    }
                }
            }
            self.candidates = remaining;
            self.pos = if remaining != 0 {
                self.pos + 1
            } else {
                usize::from(b == 0x1b && self.awaiting_st.is_none())
            };
        }
    }
}

impl Terminal {
    pub fn codex_busy(&self) -> bool {
        if self.activity.dialog {
            return false;
        }
        if let Some(busy) = self.activity.native.or(self.activity.fallback.get()) {
            return busy;
        }
        let busy = self.legacy_codex_status();
        self.activity.fallback.set(Some(busy));
        busy
    }

    // Older releases and terminal multiplexers may omit the OSC. Only check
    // the live composer area, independent of the user's scrollback position.
    // Cache the result until VT data changes, even while animating the tab.
    fn legacy_codex_status(&self) -> bool {
        let grid = self.term.grid();
        let cursor = grid.cursor.point.line.0;
        // Keep the fallback allocation-free even when a log starts with a matching glyph.
        const LIMIT: usize = 256;
        let mut buffer = [0u8; LIMIT * 4];
        for line in ((cursor - 12).max(0)..=cursor).rev() {
            let cells = &grid[Line(line)][..];
            let mut chars = cells
                .iter()
                .take(LIMIT)
                .map(|c| visible_glyph(c).0)
                .skip_while(|c| *c == ' ');
            let Some(first) = chars.next() else { continue };
            if !matches!(first, 'W' | '•' | '◦' | '●' | '⠋'..='⠿' | 'P' | '─' | 'C') {
                continue;
            }
            let mut used = 0;
            for ch in std::iter::once(first).chain(chars) {
                used += ch.encode_utf8(&mut buffer[used..]).len();
            }
            let Ok(row) = std::str::from_utf8(&buffer[..used]) else {
                continue;
            };
            if row.starts_with("Would you like to ")
                || row.starts_with("Press enter to confirm")
                || row.starts_with("Conversation interrupted")
                || row.starts_with("─ Worked for ")
                || row.starts_with("Worked for ")
            {
                return false;
            }
            let Some((label, suffix)) = row.rsplit_once(" (") else {
                continue;
            };
            if label != "Working" && !matches!(first, '•' | '◦' | '●' | '⠋'..='⠿') {
                continue;
            }
            if suffix.starts_with("esc to stop)") || suffix.starts_with("esc: stop)") {
                return true;
            }
            if let Some((clock, hint)) = suffix.split_once(" • ")
                && clock.ends_with('s')
                && clock.starts_with(|c: char| c.is_ascii_digit())
                && clock
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b" hms".contains(&b))
                && (hint.starts_with("esc to interrupt)")
                    || hint.starts_with("esc twice to interrupt)"))
            {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Terminal;

    const START: &[u8] = b"\x1b]7501;state=working:app=codex\x1b\\";
    const STOP: &[u8] = b"\x1b]7501;state=done:app=codex\x07";
    const FOOTER: &str = "• Working (1m 02s • esc to interrupt)";

    #[test]
    fn native_status_accepts_fragmented_bel_and_st_without_writing_to_the_pty() {
        let mut tab = Terminal::new(80, 8);
        let mut other = Terminal::new(80, 8);
        for &b in &START[..START.len() - 1] {
            assert!(tab.feed(&[b]).is_empty());
            assert!(!tab.codex_busy());
        }
        assert!(tab.feed(b"\\").is_empty());
        assert!(tab.codex_busy());
        tab.feed(b"streaming...\r\n");
        other.feed(b"streaming...\r\n");
        assert!(tab.codex_busy());
        assert!(!other.codex_busy());
        for &b in STOP {
            assert!(tab.feed(&[b]).is_empty());
        }
        assert!(!tab.codex_busy());
        assert_eq!(tab.screen().cursor, other.screen().cursor);
    }

    #[test]
    fn native_state_wins_over_old_text_and_resumes_after_permission() {
        let mut tab = Terminal::new(80, 8);
        tab.feed(FOOTER.as_bytes());
        for state in [
            "blocked:app=codex:kind=permission",
            "blocked:app=codex:kind=question",
            "blocked:app=codex:kind=auth",
            "error:app=codex",
            "done:app=codex",
            "idle:app=codex",
            "clear",
        ] {
            tab.feed(START);
            assert!(tab.codex_busy());
            tab.feed(format!("\x1b]7501;state={state}\x1b\\").as_bytes());
            assert!(!tab.codex_busy(), "{state}");
        }
        tab.feed(START);
        tab.feed(b"\x1b]7501;state=blocked:app=codex:kind=permission:id=startup/hooks\x07");
        assert!(!tab.codex_busy());
        tab.feed(b"\x1b]7501;state=clear:id=startup/hooks\x07");
        assert!(tab.codex_busy());
        tab.feed(b"\x1bc");
        assert!(!tab.codex_busy());
        tab.feed(b"\x1b[?1049h");
        tab.feed(START);
        assert!(tab.codex_busy());
        tab.feed(b"\x1b[?1049l");
        assert!(!tab.codex_busy());
    }

    #[test]
    fn rejects_ordinary_output_other_apps_titles_and_malformed_status() {
        let mut tab = Terminal::new(80, 20);
        for s in [
            "Working...\r\n1 background terminal running\r\n",
            "codex\r\n› run tests\r\n",
            "log: • Working (0s • esc to interrupt)\r\n",
            "\x1b]2;Codex Working (1s • esc to interrupt)\x07",
            "\x1b]7501;state=working:app=other\x07",
            "\x1b]7501;state=working:app=codex-extra\x07",
            "\x1b]7501;state=working:app=codex\x1b[0m",
            "\x1b[8m• Working (1s • esc to interrupt)\x1b[0m",
        ] {
            tab.feed(s.as_bytes());
            assert!(!tab.codex_busy(), "{s:?}");
        }
        tab.feed(START);
        assert!(tab.codex_busy());
    }

    #[test]
    fn legacy_footer_tracks_live_grid_while_viewing_history_and_after_redraw() {
        let mut tab = Terminal::new(80, 5);
        tab.feed(&b"old\r\n".repeat(20));
        tab.scroll(10);
        tab.feed("• \x1b[32mWorking\x1b[0m (1m 0".as_bytes());
        assert!(!tab.codex_busy());
        tab.feed("2s • esc to interrupt)\r\n\r\n› ".as_bytes());
        assert!(tab.codex_busy());
        tab.feed(b"\x1b[2A\r\x1b[2K");
        assert!(!tab.codex_busy());
        tab.feed(b"Working (esc: stop)");
        assert!(tab.codex_busy());
        tab.feed(b"\r\nWould you like to run the following command?");
        assert!(!tab.codex_busy());
        tab.feed(b"\x1b[2J\x1b[HWorking (esc to stop)");
        assert!(tab.codex_busy());
        tab.feed(b"\x1b[2J\x1b[H");
        assert!(!tab.codex_busy());
        tab.feed("◦ Reviewing (2 files) (3s • esc to interrupt)".as_bytes());
        assert!(tab.codex_busy());
        tab.feed("\r\n─ Worked for 3s".as_bytes());
        assert!(!tab.codex_busy());
        tab.bottom();
        assert!(!tab.codex_busy());
    }
}
