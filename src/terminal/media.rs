//! Filter only iTerm2 inline files and OSC 7 directory reports before the VT
//! parser buffers their contents. Neither record is a request to open a path.
use base64::{Engine, engine::general_purpose::STANDARD};

const FILE: &[u8] = b"\x1b]1337;File=";
const CWD: &[u8] = b"\x1b]7;";
const LIMIT: usize = 8 * 1024 * 1024;
const BLOCK: usize = 16 * 1024;
const ESC: u8 = 0x1b;

pub(super) enum Part<'a> {
    Text(&'a [u8]),
    Inline(Vec<u8>),
    Rejected,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Text,
    Prefix,
    Directory,
    Header,
    Body,
    Discard,
    Invalid,
}

#[derive(Default)]
pub(super) struct Media {
    state: State,
    escaped: bool,
    buf: Vec<u8>,
    decoded: Vec<u8>,
    cwd: Option<String>,
}

impl Media {
    pub(super) fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub(super) fn feed(&mut self, mut data: &[u8], mut output: impl FnMut(Part<'_>)) {
        while !data.is_empty() {
            if self.state == State::Text {
                // Ordinary ANSI and UTF-8 run together with no copying.
                let Some(i) = prefix_offset(data) else {
                    output(Part::Text(data));
                    return;
                };
                if i != 0 {
                    output(Part::Text(&data[..i]));
                }
                self.state = State::Prefix;
                self.buf.push(ESC);
                data = &data[i + 1..];
                continue;
            }

            let b = data[0];
            if self.escaped {
                // ST may straddle packets. An unrelated escape cancels this
                // record and begins a new VT sequence; replay the ESC too.
                self.escaped = false;
                self.finish(b == b'\\', &mut output);
                if b != b'\\' {
                    self.state = State::Prefix;
                    self.buf.push(ESC);
                    continue;
                }
            } else if self.state == State::Prefix {
                let prefix = if self.buf.get(2).copied().unwrap_or(b) == b'7' {
                    CWD
                } else {
                    FILE
                };
                if prefix[self.buf.len()] != b {
                    output(Part::Text(&self.buf));
                    self.buf.clear();
                    self.state = State::Text;
                    continue;
                }
                self.buf.push(b);
                if self.buf.len() == prefix.len() {
                    self.buf.clear();
                    self.state = if prefix == CWD {
                        self.cwd = None;
                        State::Directory
                    } else {
                        State::Header
                    };
                }
            } else {
                match b {
                    ESC => self.escaped = true,
                    0x07 | 0x18 | 0x1a => self.finish(b == 0x07, &mut output),
                    _ => self.accept(b),
                }
            }
            data = &data[1..];
        }
    }

    fn accept(&mut self, b: u8) {
        match self.state {
            State::Header if b == b':' => {
                let mut flags = self
                    .buf
                    .split(|&c| c == b';')
                    .filter_map(|v| v.strip_prefix(b"inline="));
                self.state = if flags.next() == Some(b"1") && flags.next().is_none() {
                    State::Body
                } else {
                    State::Discard
                };
                self.buf.clear();
            }
            State::Header if self.buf.len() < 4096 => self.buf.push(b),
            State::Directory if self.buf.len() < 3 * 4096 + 300 => self.buf.push(b),
            State::Header | State::Directory => self.state = State::Discard,
            State::Body if !b.is_ascii_whitespace() => {
                // Keep the final quartet for padding validation. A failed
                // transfer relinquishes its allocation before the terminator.
                if self.buf.len() == BLOCK && !self.decode(false) {
                    self.decoded = Vec::new();
                    self.state = State::Invalid;
                } else {
                    self.buf.push(b);
                }
            }
            _ => {}
        }
    }

    fn decode(&mut self, last: bool) -> bool {
        if !last && self.buf.contains(&b'=') {
            return false;
        }
        let n = self.buf.len().div_ceil(4) * 3;
        // Two bytes of slack cover the base64 decoder's final padding estimate.
        if self.decoded.len() + n > LIMIT + 2 {
            return false;
        }
        if self.decoded.capacity() * 2 > LIMIT && self.decoded.len() + n > self.decoded.capacity() {
            self.decoded.reserve_exact(LIMIT + 2 - self.decoded.len());
        }
        let ok = STANDARD.decode_vec(&self.buf, &mut self.decoded).is_ok();
        self.buf.clear();
        ok && self.decoded.len() <= LIMIT
    }

    fn finish(&mut self, complete: bool, output: &mut impl FnMut(Part<'_>)) {
        match std::mem::take(&mut self.state) {
            State::Directory if complete => self.cwd = directory(&self.buf),
            State::Body if complete && self.decode(true) && !self.decoded.is_empty() => {
                output(Part::Inline(std::mem::take(&mut self.decoded)));
            }
            State::Body | State::Invalid => output(Part::Rejected),
            _ => {}
        }
        self.buf.clear();
        self.decoded = Vec::new();
    }
}

// Search for the next OSC, including a possible split ESC at the very end.
// Everything else, including the frequent color and cursor commands, stays in
// the original input slice.
fn prefix_offset(data: &[u8]) -> Option<usize> {
    let mut pos = 0;
    while let Some(i) = data[pos..].iter().position(|&b| b == ESC) {
        pos += i;
        if data.get(pos + 1).is_none_or(|&b| b == b']') {
            return Some(pos);
        }
        pos += 1;
    }
    None
}

// Only the remote POSIX path is retained. Never interpret the host as a new
// connection, use a file URL locally, or expand shell or environment syntax.
fn directory(raw: &[u8]) -> Option<String> {
    let uri = raw.strip_prefix(b"file://")?;
    let (host, path) = uri.split_at(uri.iter().position(|&b| b == b'/')?);
    if host.len() > 255
        || !host
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b".-_[]:".contains(b))
    {
        return None;
    }
    let mut decoded = Vec::with_capacity(path.len().min(4096));
    let mut iter = path.iter().copied();
    while let Some(b) = iter.next() {
        if decoded.len() == 4096 {
            return None;
        }
        decoded.push(match b {
            b'%' => {
                let hi = char::from(iter.next()?).to_digit(16)?;
                let lo = char::from(iter.next()?).to_digit(16)?;
                (hi * 16 + lo) as u8
            }
            b'?' | b'#' => return None,
            _ => b,
        });
    }
    let path = String::from_utf8(decoded).ok()?;
    if path.contains("//")
        || path.split('/').any(|s| matches!(s, "." | ".."))
        || path.chars().any(super::path::unsafe_char)
    {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Output {
        media: Media,
        text: Vec<u8>,
        frames: Vec<(usize, Vec<u8>)>,
        rejected: usize,
    }
    impl Output {
        fn push(&mut self, data: &[u8]) {
            self.media.feed(data, |p| match p {
                Part::Text(v) => self.text.extend(v),
                Part::Inline(v) => self.frames.push((self.text.len(), v)),
                Part::Rejected => self.rejected += 1,
            })
        }
    }

    #[test]
    fn split_prefixes_and_st_preserve_ansi_and_codex_status() {
        let data = b"\x1b[0m\x1b]7501;state=working:app=codex\x07X\x1b]1337;File=size=2;inline=1:QUI=\x1b\\Y\x1b]1337;File=inline=1;name=Zg==:YQ==\x07Z\x1b[2K";
        let plain = b"\x1b[0m\x1b]7501;state=working:app=codex\x07XYZ\x1b[2K";
        for n in 1..=data.len() {
            let mut o = Output::default();
            for chunk in data.chunks(n) {
                o.push(chunk);
            }
            assert_eq!(o.text, plain, "chunk = {n}");
            let at = plain.len() - 6;
            assert_eq!(o.frames, [(at, b"AB".to_vec()), (at + 1, b"a".to_vec())]);
            assert_eq!(o.rejected, 0);
        }
    }

    #[test]
    fn discards_downloads_and_rejects_malformed_inline_without_replaying_them() {
        let mut o = Output::default();
        o.push(b"\x1b]1337;File=inline=0:YWJj\x07\x1b]1337;File=name=abc:YWJj\x07");
        o.push(b"\x1b]1337;File=notinline=1:abc\x07\x1b]1337;File=inline=1;inline=0:abc\x07");
        o.push(b"before\x1b]1337;File=inline=1:!\x07\x1b]1337;File=inline=1:\x07");
        o.push(b"\x1b]1337;File=inline=1:YQ==\x1b[32mafter\x1b[0m");
        assert_eq!(o.text, b"before\x1b[32mafter\x1b[0m");
        assert_eq!(o.rejected, 3);
        assert!(o.frames.is_empty());
    }

    #[test]
    fn decodes_directory_without_trusting_other_uri_schemes_or_unsafe_segments() {
        let mut o = Output::default();
        for &b in b"A\x1b]7;file://host.example/work/%E5%9B%BE%20A\x1b\\B" {
            o.push(&[b]);
        }
        assert_eq!(o.media.cwd(), Some("/work/图 A"));
        assert_eq!(o.text, b"AB");
        for bad in [
            "https://host.example/path",
            "file://name@host.example/path",
            "file://host.example",
            "file:////hidden",
            "file:///bad%0Apath",
            "file:///bad%00",
            "file:///bad%zz",
            "file:///bad%A",
            "file:///bad%ff",
            "file:///bad%5cfile",
            "file:///bad%E2%80%AEfile",
            "file:///bad/%2e./path",
        ] {
            o.push(b"\x1b]7;file:///good\x07");
            assert_eq!(o.media.cwd(), Some("/good"));
            o.push(format!("\x1b]7;{bad}\x07").as_bytes());
            assert_eq!(o.media.cwd(), None, "{bad}");
        }
        assert_eq!(o.text, b"AB");
    }

    #[test]
    fn bounds_headers_and_decoded_bytes_and_recovers_after_discard() {
        let mut o = Output::default();
        o.push(FILE);
        o.push(&[b'a'; 8192]);
        o.push(b":data\x07");
        o.push(CWD);
        o.push(&[b'b'; BLOCK]);
        o.push(b"\x07");
        assert_eq!(o.media.cwd(), None);
        for n in [LIMIT, LIMIT + 1] {
            o.push(FILE);
            o.push(b"inline=1:");
            let block = [b'A'; BLOCK];
            for _ in 0..(n / (BLOCK / 4 * 3)) {
                o.push(&block);
            }
            o.push(STANDARD.encode(vec![0; n % (BLOCK / 4 * 3)]).as_bytes());
            o.push(b"\x07");
            assert_eq!(o.media.decoded.capacity(), 0);
        }
        o.push(b"OK\x1b]1337;File=inline=1:YW\r\nJj\x07");
        assert_eq!(o.frames.len(), 2);
        assert_eq!(o.frames[0].1.len(), LIMIT);
        assert_eq!(o.frames[1], (2, b"abc".to_vec()));
        assert_eq!(o.rejected, 1);
        assert_eq!(o.text, b"OK");
    }
}
