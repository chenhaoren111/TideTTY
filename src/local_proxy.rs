//! One-shot local discovery on a background worker. Never read proxy config
//! files, process arguments or credentials, and never contact an Internet host.
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const TIMEOUT: Duration = Duration::from_millis(300);
const MAX_PORTS: usize = 8;
type Proxy = (u16, &'static str);

pub fn detect(manual: Option<u16>, scheme: Option<&'static str>) -> Result<Proxy, &'static str> {
    // Explicit settings must never silently choose a different local service.
    match (manual, scheme) {
        (Some(0), _) => Err("本机端口范围为 1–65535"),
        (Some(port), Some("http")) => probe_http(port).ok_or("此端口未通过免认证 HTTP 代理验证"),
        (Some(port), Some("socks5h")) => {
            probe_socks(port).ok_or("此端口未通过免认证 SOCKS5 代理验证")
        }
        (Some(_), Some(_)) => Err("不支持此代理协议"),
        (Some(port), None) => probe(port).ok_or("此端口未检测到免认证代理"),
        (None, Some(_)) => Err("指定协议时请填写本机端口"),
        (None, None) => discover(),
    }
}

fn discover() -> Result<Proxy, &'static str> {
    let mut ports = Vec::new();
    let settings = metadata("/usr/sbin/scutil", &["--proxy"]);
    system_ports(&settings, &mut ports);
    if let Some(proxy) = ports.iter().copied().find_map(probe) {
        return Ok(proxy);
    }
    // TUN mode need not change System Settings. Ask only for TCP listeners
    // of known proxy processes. A control API can also appear in this list.
    let tried = ports.len();
    let listeners = metadata(
        "/usr/sbin/lsof",
        &[
            "-nP",
            "-a",
            "-c",
            "/(clash|mihomo)/i",
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fn",
        ],
    );
    listener_ports(&listeners, &mut ports);
    ports[tried..]
        .iter()
        .copied()
        .find_map(probe)
        .ok_or("未检测到本机代理，请启动 Clash 或手动指定代理端口")
}

// Only called on demand. Bound the lifetime of the helper even if macOS
// cannot enumerate a process. An unusually large output may fill the pipe;
// in that case discard it and use the fallback rather than blocking.
fn metadata(program: &str, args: &[&str]) -> String {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return String::new();
    };
    let deadline = Instant::now() + Duration::from_millis(750);
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(Some(_)) => {
                let mut output = String::new();
                if let Some(pipe) = child.stdout.take() {
                    let _ = pipe.take(64 * 1024).read_to_string(&mut output);
                }
                return output;
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
        }
    }
}

fn add(ports: &mut Vec<u16>, value: &str) {
    if ports.len() < MAX_PORTS
        && let Ok(port) = value.parse::<u16>()
        && port != 0
        && !ports.contains(&port)
    {
        ports.push(port);
    }
}

fn system_ports(settings: &str, ports: &mut Vec<u16>) {
    // Ignore nested per-interface dictionaries instead of accidentally mixing
    // enabled flags, hosts and ports from different interfaces.
    let get = |key: &str| {
        settings
            .lines()
            .filter_map(|line| line.strip_prefix("  ")?.split_once(" : "))
            .find_map(|(k, v)| (k == key).then_some(v.trim()))
            .unwrap_or("")
    };
    for kind in ["HTTP", "HTTPS", "SOCKS"] {
        let host = get(&format!("{kind}Proxy"));
        if get(&format!("{kind}Enable")) == "1"
            && (host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost"))
        {
            add(ports, get(&format!("{kind}Port")));
        }
    }
}

fn listener_ports(listeners: &str, ports: &mut Vec<u16>) {
    for line in listeners.lines() {
        if let Some(port) = line
            .strip_prefix("n127.0.0.1:")
            .or_else(|| line.strip_prefix("n*:"))
        {
            add(ports, port);
        }
    }
}

fn connect(port: u16) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&(LOCAL, port).into(), TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

fn accept_local(listener: &TcpListener, timeout: Duration) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(TIMEOUT))?;
                return Ok(stream);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

fn probe(port: u16) -> Option<Proxy> {
    probe_http(port).or_else(|| probe_socks(port))
}

fn probe_http(port: u16) -> Option<Proxy> {
    http_tunnel(port).ok()?.then_some((port, "http"))
}

fn probe_socks(port: u16) -> Option<Proxy> {
    // No SOCKS CONNECT request; only negotiate the no-auth method.
    let mut stream = connect(port).ok()?;
    stream.write_all(&[5, 1, 0]).ok()?;
    let mut method = [0; 2];
    stream.read_exact(&mut method).ok()?;
    (method == [5, 0]).then_some((port, "socks5h"))
}

fn http_tunnel(port: u16) -> io::Result<bool> {
    // An HTTP 200 alone is not a proxy. Confirm tunneled bytes actually arrive
    // at our private ephemeral loopback listener, then drop both endpoints.
    let peer = TcpListener::bind((LOCAL, 0))?;
    let address = peer.local_addr()?;
    let mut stream = connect(port)?;
    write!(
        stream,
        "CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n\r\n"
    )?;
    let mut status = [0; 12];
    stream.read_exact(&mut status)?;
    if !matches!(&status, b"HTTP/1.1 200" | b"HTTP/1.0 200") {
        return Ok(false);
    }
    const CHECK: &[u8] = b"TideTTY";
    stream.write_all(CHECK)?;
    let mut data = [0; CHECK.len()];
    accept_local(&peer, TIMEOUT)?.read_exact(&mut data)?;
    Ok(data == CHECK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn discovery_is_ordered_local_and_excludes_scoped_or_disabled_entries() {
        let mut ports = Vec::new();
        system_ports(
            r#"<dictionary> {
  HTTPEnable : 1
  HTTPProxy : localhost
  HTTPPort : 7211
  HTTPSEnable : 1
  HTTPSProxy : gateway.example
  HTTPSPort : 7212
  SOCKSEnable : 0
  SOCKSProxy : 127.0.0.1
  SOCKSPort : 7213
  __SCOPED__ : <dictionary> {
    HTTPPort : 7214
  }
}"#,
            &mut ports,
        );
        listener_ports(
            "p12\nf2\nn*:7211\nn127.0.0.1:7215\nn[::1]:7216\nn127.0.0.1:0\nn*:99999\nn*:7217\n",
            &mut ports,
        );
        assert_eq!(ports, [7211, 7215, 7217]);
    }

    #[test]
    fn invalid_settings_do_not_start_discovery() {
        for scheme in [Some("http"), Some("socks5h"), Some("unknown")] {
            assert!(detect(None, scheme).is_err());
            assert!(detect(Some(0), scheme).is_err());
        }
        assert!(detect(Some(0), None).is_err());
        fixture(Some("https"), |_| {}, None);
    }

    fn fixture(
        scheme: Option<&'static str>,
        server: impl FnOnce(TcpListener) + Send,
        expected: Option<&str>,
    ) {
        let listener = TcpListener::bind((LOCAL, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::scope(|s| {
            let peer = listener.try_clone().unwrap();
            s.spawn(move || server(peer));
            assert_eq!(
                detect(Some(port), scheme).ok(),
                expected.map(|scheme| (port, scheme))
            );
        });
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    fn http(listener: &TcpListener) -> (TcpStream, u16) {
        let mut stream = accept_local(listener, Duration::from_secs(2)).unwrap();
        let mut buf = BufReader::new(&mut stream);
        let mut line = String::new();
        buf.read_line(&mut line).unwrap();
        let port = line
            .strip_prefix("CONNECT 127.0.0.1:")
            .unwrap()
            .strip_suffix(" HTTP/1.1\r\n")
            .unwrap()
            .parse()
            .unwrap();
        for expected in [format!("Host: 127.0.0.1:{port}\r\n"), "\r\n".into()] {
            line.clear();
            buf.read_line(&mut line).unwrap();
            assert_eq!(line, expected);
        }
        (stream, port)
    }

    #[test]
    fn http_probe_requires_data_to_reach_its_own_loopback_listener() {
        for scheme in [None, Some("http")] {
            fixture(
                scheme,
                |listener| {
                    let (mut stream, target) = http(&listener);
                    stream
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .unwrap();
                    let mut data = [0; 7];
                    stream.read_exact(&mut data).unwrap();
                    connect(target).unwrap().write_all(&data).unwrap();
                },
                Some("http"),
            );
        }
    }

    #[test]
    fn explicit_http_does_not_retry_socks_after_rejection() {
        fixture(
            Some("http"),
            |listener| {
                let (mut stream, _) = http(&listener);
                stream
                    .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                    .unwrap();
            },
            None,
        );
    }

    #[test]
    fn ordinary_http_control_page_is_not_a_proxy() {
        fixture(
            None,
            |listener| {
                let (mut stream, _) = http(&listener);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                    .unwrap();
                drop(stream);
                let mut stream = accept_local(&listener, Duration::from_secs(2)).unwrap();
                stream
                    .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
                    .unwrap();
            },
            None,
        );
    }

    #[test]
    fn socks_requires_an_unauthenticated_greeting() {
        for method in [0, 2, 255] {
            for scheme in [None, Some("socks5h")] {
                fixture(
                    scheme,
                    |listener| {
                        if scheme.is_none() {
                            drop(http(&listener));
                        }
                        let mut stream = accept_local(&listener, Duration::from_secs(2)).unwrap();
                        let mut greeting = [0; 3];
                        stream.read_exact(&mut greeting).unwrap();
                        assert_eq!(greeting, [5, 1, 0]);
                        stream.write_all(&[5, method]).unwrap();
                    },
                    (method == 0).then_some("socks5h"),
                );
            }
        }
    }
}
