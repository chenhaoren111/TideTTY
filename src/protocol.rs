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

pub fn special_key(key: &str, ctrl: bool, alt: bool, app_cursor: bool) -> Option<Vec<u8>> {
    if ctrl {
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
    if alt && key.len() == 1 && key.is_ascii() {
        return Some(vec![27, key.as_bytes()[0]]);
    }
    let arrow = match key {
        "up" => "A",
        "down" => "B",
        "right" => "C",
        "left" => "D",
        "home" => "H",
        "end" => "F",
        _ => "",
    };
    if !arrow.is_empty() {
        return Some(format!("\x1b{}{}", if app_cursor { 'O' } else { '[' }, arrow).into_bytes());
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
pub fn paste_bytes(text: &str, bracketed: bool) -> Result<Vec<u8>, &'static str> {
    if text.len() > 65536
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err("已拦截控制字符或大于 64 KiB 的粘贴内容");
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    Ok(if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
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
        assert_eq!(special_key("c", true, false, false), Some(vec![3]));
        assert_eq!(special_key("up", false, false, true).unwrap(), b"\x1bOA");
        assert!(special_key("a", false, false, false).is_none());
    }
    #[test]
    fn pasted_control_characters() {
        assert!(paste_bytes("a\x1b[201~", true).is_err());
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
