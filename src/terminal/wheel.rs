//! Wheel routing follows the modes negotiated by the running program.
//! Mouse reporting and alternate scroll are independent DEC private modes.
use super::{TermMode, Terminal};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum WheelMode {
    #[default]
    History,
    Ignore,
    Sgr,
    Legacy {
        utf8: bool,
    },
    Arrows {
        application: bool,
    },
}

impl Terminal {
    pub(crate) fn wheel_mode(&self, local_only: bool) -> WheelMode {
        let mode = self.term.mode();
        if !local_only && self.term.grid().display_offset() == 0 {
            // 1000, 1002 and 1003 are mutually exclusive. 1006 only changes
            // the encoding. Codex enables tracking but disables mode 1007.
            if mode.intersects(TermMode::MOUSE_MODE) {
                return if mode.contains(TermMode::SGR_MOUSE) {
                    WheelMode::Sgr
                } else {
                    WheelMode::Legacy {
                        utf8: mode.contains(TermMode::UTF8_MOUSE),
                    }
                };
            }
            if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                return WheelMode::Arrows {
                    application: self.app_cursor(),
                };
            }
        }
        if self.alternate() {
            WheelMode::Ignore
        } else {
            WheelMode::History
        }
    }
}

impl WheelMode {
    /// Wheel buttons have no corresponding release. Coordinates are relative
    /// to the visible grid and are one-based on the wire.
    pub(crate) fn encode(
        self,
        lines: i32,
        col: usize,
        row: usize,
        alt: bool,
        ctrl: bool,
    ) -> Option<Vec<u8>> {
        if lines == 0 {
            return None;
        }
        let button = 64 + u8::from(lines < 0) + 8 * u8::from(alt) + 16 * u8::from(ctrl);
        let bytes = match self {
            Self::Ignore | Self::History => return None,
            Self::Arrows { application } => crate::protocol::special_key(
                if lines > 0 { "up" } else { "down" },
                Default::default(),
                application,
            )?,
            Self::Sgr => format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes(),
            Self::Legacy { utf8 } => {
                // Drop out-of-range coordinates instead of wrapping onto another cell.
                let limit = if utf8 { 2015 } else { 223 };
                if col >= limit || row >= limit {
                    return None;
                }
                let mut buf = Vec::with_capacity(8);
                buf.extend_from_slice(&[0x1b, b'[', b'M', button + 32]);
                for n in [col + 33, row + 33] {
                    if utf8 {
                        let mut encoded = [0; 4];
                        buf.extend_from_slice(
                            char::from_u32(n as u32)?
                                .encode_utf8(&mut encoded)
                                .as_bytes(),
                        );
                    } else {
                        buf.push(n as u8);
                    }
                }
                buf
            }
        };
        // A fast fling must not generate an unbounded SSH input or hundreds
        // of separate messages. The common one-notch case needs no copy.
        let count = lines.unsigned_abs().min(32) as usize;
        Some(if count == 1 {
            bytes
        } else {
            bytes.repeat(count)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_tracking_has_priority_on_either_screen_and_yields_to_local_history() {
        let mut t = Terminal::new(300, 26);
        t.feed(b"\x1b[?1006h");
        assert!(matches!(t.wheel_mode(false), WheelMode::History));
        for tracking in [1000, 1002, 1003] {
            t.feed(format!("\x1b[?{tracking}h").as_bytes());
            assert_eq!(
                t.wheel_mode(false).encode(-1, 250, 25, true, true).unwrap(),
                b"\x1b[<89;251;26M"
            );
            assert!(matches!(t.wheel_mode(true), WheelMode::History));
        }
        t.feed(&b"row\r\n".repeat(32));
        t.scroll(2);
        assert!(matches!(t.wheel_mode(false), WheelMode::History));
        t.bottom();
        assert!(matches!(t.wheel_mode(false), WheelMode::Sgr));
        t.feed(b"\x1b[?1049h\x1b[?1007h");
        assert!(matches!(t.wheel_mode(false), WheelMode::Sgr));
        assert!(matches!(t.wheel_mode(true), WheelMode::Ignore));
        t.feed(b"\x1b[?1003l\x1b[?1049l");
        assert!(matches!(t.wheel_mode(false), WheelMode::History));
    }

    #[test]
    fn alternate_scroll_honors_opt_out_and_application_cursor_keys() {
        let mut t = Terminal::new(80, 24);
        let up = |t: &Terminal| t.wheel_mode(false).encode(1, 0, 0, false, false);
        t.feed(b"\x1b[?1049h");
        assert_eq!(up(&t).unwrap(), b"\x1b[A");
        t.feed(b"\x1b[?1h");
        assert_eq!(
            t.wheel_mode(false).encode(-2, 0, 0, false, false).unwrap(),
            b"\x1bOB\x1bOB"
        );
        t.feed(b"\x1b[?1007l");
        assert!(up(&t).is_none());
        t.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(up(&t).unwrap(), b"\x1b[<64;1;1M");
        t.feed(b"\x1b[?1000l\x1b[?1007h\x1b[?1049l");
        assert!(up(&t).is_none());
    }

    #[test]
    fn classic_and_utf8_mouse_coordinates_never_wrap() {
        let mut t = Terminal::new(300, 26);
        t.feed(b"\x1b[?1002h");
        let classic = t.wheel_mode(false);
        assert_eq!(
            classic.encode(1, 222, 0, false, false).unwrap(),
            b"\x1b[M\x60\xff\x21"
        );
        assert!(classic.encode(1, 223, 0, false, false).is_none());
        t.feed(b"\x1b[?1005h");
        let utf8 = t.wheel_mode(false);
        assert_eq!(
            utf8.encode(-1, 223, 1, false, false).unwrap(),
            b"\x1b[M\x61\xc4\x80\x22"
        );
        assert!(utf8.encode(1, 0, 2015, false, false).is_none());
        assert!(utf8.encode(0, 2, 2, false, false).is_none());
    }
}
