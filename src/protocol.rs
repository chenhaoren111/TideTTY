//! No GUI types or OS processes cross the session boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_file: Option<String>,
}
pub(crate) fn normalize_host(host: &str) -> Option<String> {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() || host.len() > 253 || host.starts_with('-') {
        return None;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Some(ip.to_string());
    }
    let name = host.trim_end_matches('.');
    (!name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    .then(|| name.to_ascii_lowercase())
}
impl Profile {
    pub fn parse(host: &str, port: &str, user: &str, key: &str) -> Result<Self, &'static str> {
        let normal = normalize_host(host).ok_or("请填写主机名或 IP，用户名和端口请分开填写")?;
        let user = user.trim();
        let port = port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("端口范围为 1–65535")?;
        if user.is_empty()
            || user.len() > 128
            || user
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '@')
        {
            return Err("请填写有效的用户名");
        }
        let key = key.trim();
        if !key.is_empty()
            && (!(key.starts_with('/') || key.starts_with("~/"))
                || key.chars().any(char::is_control))
        {
            return Err("私钥文件请使用绝对路径或以 ~/ 开头");
        }
        Ok(Self {
            host: normal,
            port,
            user: user.to_owned(),
            key_file: (!key.is_empty()).then(|| key.to_owned()),
        })
    }
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("{}@[{}]:{}", self.user, self.host, self.port)
        } else {
            format!("{}@{}:{}", self.user, self.host, self.port)
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trust {
    Once,
    Save,
    Reject,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recent {
    pub profile: Profile,
    pub name: String,
}
/// Each rule belongs to one verified SSH session. The bind address is
/// deliberately absent: the listener always requests IPv4 loopback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
    Http,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardSpec {
    pub kind: ForwardKind,
    pub port: u16,
    pub host: String,
    pub target: u16,
}

impl ForwardSpec {
    pub fn parse(
        kind: ForwardKind,
        port: &str,
        host: &str,
        target: &str,
    ) -> Result<Self, &'static str> {
        let number = |s: &str| {
            let s = s.trim();
            s.parse::<u16>()
                .ok()
                .filter(|p| *p > 0 && s.bytes().all(|b| b.is_ascii_digit()))
        };
        let port = number(port).ok_or("监听端口范围为 1–65535")?;
        let (host, target) = if matches!(kind, ForwardKind::Dynamic | ForwardKind::Http) {
            (String::new(), 0)
        } else {
            let target = number(target).ok_or("目标端口范围为 1–65535")?;
            let host = normalize_host(host).ok_or("目标地址请填写主机名或 IP")?;
            (host, target)
        };
        Ok(Self {
            kind,
            port,
            host,
            target,
        })
    }
}
pub enum Input {
    /// Attempt ID, Mac loopback proxy port, remote loopback port (0 = automatic).
    ShareProxy(u64, u16, u16),
    Forward(u64, ForwardSpec),
    StopForward(u64),
    Files(Box<crate::files::Job>),
    Data(Vec<u8>),
    Resize(u16, u16),
    Trust(Trust),
    Secret(String, bool),
    Close,
}
pub enum Event {
    ProxyForwarded(u64, u16),
    Forwarded(u64),
    ForwardStopped(u64, Option<String>),
    Files(crate::files::Update),
    Status(String),
    HostKey {
        algorithm: String,
        fingerprint: String,
    },
    Password {
        key: bool,
        can_remember: bool,
        reason: &'static str,
    },
    Notice(&'static str),
    Connected,
    Data(Vec<u8>),
    Disconnected(String),
}

#[derive(Clone, Copy, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

pub fn special_key(key: &str, mods: KeyModifiers, app_cursor: bool) -> Option<Vec<u8>> {
    if mods.ctrl {
        if key.len() == 1 {
            let b = key.as_bytes()[0].to_ascii_uppercase();
            if (b'@'..=b'_').contains(&b) {
                return Some(vec![b & 31]);
            }
        }
        if key == "space" {
            return Some(vec![0]);
        }
    }
    if mods.alt && key.len() == 1 && key.is_ascii() {
        return Some(vec![27, key.as_bytes()[0]]);
    }
    let arrow = match key {
        "up" => Some(b'A'),
        "down" => Some(b'B'),
        "right" => Some(b'C'),
        "left" => Some(b'D'),
        "home" => Some(b'H'),
        "end" => Some(b'F'),
        _ => None,
    };
    if let Some(code) = arrow {
        // xterm modified cursor keys use CSI 1;M even in application cursor mode.
        let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
        return Some(if modifier == 1 {
            vec![0x1b, if app_cursor { b'O' } else { b'[' }, code]
        } else {
            vec![0x1b, b'[', b'1', b';', b'0' + modifier, code]
        });
    }
    Some(
        match key {
            "enter" | "return" => "\r",
            "escape" => "\x1b",
            "backspace" => "\x7f",
            "tab" => "\t",
            "delete" => "\x1b[3~",
            "pageup" => "\x1b[5~",
            "pagedown" => "\x1b[6~",
            "insert" => "\x1b[2~",
            "f1" => "\x1bOP",
            "f2" => "\x1bOQ",
            "f3" => "\x1bOR",
            "f4" => "\x1bOS",
            "f5" => "\x1b[15~",
            "f6" => "\x1b[17~",
            "f7" => "\x1b[18~",
            "f8" => "\x1b[19~",
            "f9" => "\x1b[20~",
            "f10" => "\x1b[21~",
            "f11" => "\x1b[23~",
            "f12" => "\x1b[24~",
            _ => return None,
        }
        .as_bytes()
        .to_vec(),
    )
}
pub fn normalized_paste(text: &str) -> Result<std::borrow::Cow<'_, str>, &'static str> {
    if text.len() > 64 * 1024 {
        return Err("粘贴内容超过 64 KiB，请分段粘贴");
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err("已拦截含控制字符的粘贴内容");
    }
    Ok(if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        text.into()
    })
}

pub fn paste_bytes(text: &str, bracketed: bool) -> Result<Vec<u8>, &'static str> {
    let text = normalized_paste(text)?;
    Ok(if bracketed {
        let mut bytes = Vec::with_capacity(text.len() + 12);
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        bytes
    } else {
        text.bytes()
            .map(|c| if c == b'\n' { b'\r' } else { c })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_validation() {
        for h in ["", ".", "a b", "-p", "s/host", "user@h", "server:22"] {
            assert!(Profile::parse(h, "22", "john", "").is_err())
        }
        for p in ["0", "65536", "x"] {
            assert!(Profile::parse("localhost", p, "john", "").is_err())
        }
        assert_eq!(
            Profile::parse("Example.Org.", "22", "a", "")
                .unwrap()
                .address(),
            "a@example.org:22"
        );
        assert_eq!(
            Profile::parse("[::1]", "2200", "a", "~/id")
                .unwrap()
                .address(),
            "a@[::1]:2200"
        );
    }
    #[test]
    fn terminal_keys() {
        let plain = KeyModifiers::default();
        let ctrl = KeyModifiers {
            ctrl: true,
            ..plain
        };
        let alt = KeyModifiers { alt: true, ..plain };
        let shift = KeyModifiers {
            shift: true,
            ..plain
        };
        assert_eq!(special_key("c", ctrl, false), Some(vec![3]));
        assert_eq!(special_key("b", alt, false).unwrap(), b"\x1bb");
        assert_eq!(special_key("up", plain, true).unwrap(), b"\x1bOA");
        assert!(special_key("a", plain, false).is_none());
        for app_cursor in [false, true] {
            assert_eq!(
                special_key("left", shift, app_cursor).unwrap(),
                b"\x1b[1;2D"
            );
            assert_eq!(special_key("up", alt, app_cursor).unwrap(), b"\x1b[1;3A");
            assert_eq!(special_key("home", ctrl, app_cursor).unwrap(), b"\x1b[1;5H");
        }
    }
    #[test]
    fn pasted_control_characters() {
        for bracketed in [true, false] {
            for blocked in ["a\n\x1b[201~", "a\n\x00b", "\u{9b}201~", "a\r\n\x7f"] {
                assert!(paste_bytes(blocked, bracketed).is_err());
            }
            assert!(paste_bytes(&"a".repeat(65537), bracketed).is_err());
        }
        assert_eq!(
            paste_bytes("a\r\n\tb\r\n\n  c\r", false).unwrap(),
            b"a\r\tb\r\r  c\r"
        );
        assert_eq!(
            paste_bytes("行1\r\n行2", true).unwrap(),
            "\x1b[200~行1\n行2\x1b[201~".as_bytes()
        );
    }
}

/// Durable metadata only. Credentials live in the requesting window until
/// the transport has verified the server and asks for authentication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedHost {
    pub id: i64,
    pub name: String,
    pub profile: Profile,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Auth {
    #[default]
    Password,
    Key,
}
impl Auth {
    pub fn of(p: &Profile) -> Self {
        if p.key_file.is_some() {
            Self::Key
        } else {
            Self::Password
        }
    }
    pub fn profile(
        self,
        host: &str,
        port: &str,
        user: &str,
        path: &str,
    ) -> Result<Profile, &'static str> {
        let key = match self {
            Self::Password => "",
            Self::Key if path.trim().is_empty() => return Err("请填写私钥路径，或切换为密码登录"),
            Self::Key => path,
        };
        Profile::parse(host, port, user, key)
    }
}

#[cfg(test)]
#[test]
fn authentication_is_explicit() {
    let p = Auth::default()
        .profile("server", "22", "user", "~/stale-key")
        .unwrap();
    assert_eq!(p.key_file, None);
    assert_eq!(Auth::of(&p), Auth::Password);
    assert!(Auth::Key.profile("server", "22", "user", "  ").is_err());
    let p = Auth::Key.profile("server", "22", "user", "~/key").unwrap();
    assert_eq!(Auth::of(&p), Auth::Key);
    assert_eq!(p.key_file.as_deref(), Some("~/key"));
}
