//! Only tunnel negotiation is parsed locally. The SSH server resolves target
//! names, and no proxy headers are forwarded to the service.
use crate::protocol::{ForwardKind, ForwardSpec, normalize_host};
use std::net::{Ipv4Addr, Ipv6Addr};
use tokio::io::{self, AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub(super) async fn target<S: AsyncBufRead + AsyncWrite + Unpin>(
    stream: &mut S,
    spec: &ForwardSpec,
) -> io::Result<(String, u16)> {
    match spec.kind {
        ForwardKind::Local => Ok((spec.host.clone(), spec.target)),
        ForwardKind::Dynamic => socks(stream).await,
        ForwardKind::Http => http(stream).await,
        ForwardKind::Remote => Err(invalid()),
    }
}

pub(super) async fn reply<S: AsyncWrite + Unpin>(
    stream: &mut S,
    kind: ForwardKind,
    ok: bool,
) -> io::Result<()> {
    match kind {
        ForwardKind::Dynamic => socks_reply(stream, if ok { 0 } else { 5 }).await,
        ForwardKind::Http if ok => {
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
        }
        ForwardKind::Http => {
            stream
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await
        }
        _ => Ok(()),
    }
}

async fn socks_reply<S: AsyncWrite + Unpin>(stream: &mut S, status: u8) -> io::Result<()> {
    // SSH direct-tcpip does not expose the server's outbound socket.
    stream.write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

async fn socks<S: AsyncBufRead + AsyncWrite + Unpin>(stream: &mut S) -> io::Result<(String, u16)> {
    if stream.read_u8().await? != 5 {
        return Err(invalid());
    }
    let mut buf = [0; 255];
    let count = usize::from(stream.read_u8().await?);
    stream.read_exact(&mut buf[..count]).await?;
    if !buf[..count].contains(&0) {
        stream.write_all(&[5, 255]).await?;
        return Err(invalid());
    }
    stream.write_all(&[5, 0]).await?;
    stream.read_exact(&mut buf[..4]).await?;
    if buf[..3] != [5, 1, 0] {
        socks_reply(stream, 7).await?;
        return Err(invalid());
    }
    let host = match buf[3] {
        1 => Ipv4Addr::from(stream.read_u32().await?).to_string(),
        4 => Ipv6Addr::from(stream.read_u128().await?).to_string(),
        3 => {
            let n = usize::from(stream.read_u8().await?);
            stream.read_exact(&mut buf[..n]).await?;
            let Some(domain) = std::str::from_utf8(&buf[..n])
                .ok()
                .filter(|host| {
                    !host
                        .bytes()
                        .any(|b| b.is_ascii_whitespace() || matches!(b, b'[' | b']' | b':'))
                })
                .and_then(normalize_host)
            else {
                socks_reply(stream, 8).await?;
                return Err(invalid());
            };
            domain
        }
        _ => {
            socks_reply(stream, 8).await?;
            return Err(invalid());
        }
    };
    let port = stream.read_u16().await?;
    if port == 0 {
        socks_reply(stream, 1).await?;
        return Err(invalid());
    }
    Ok((host, port))
}

fn authority(s: &str) -> Option<(String, u16)> {
    if s.bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    let (host, port) = s.rsplit_once(':')?;
    let host = if host.starts_with('[') {
        host.strip_prefix('[')?
            .strip_suffix(']')?
            .parse::<Ipv6Addr>()
            .ok()?
            .to_string()
    } else {
        if host.contains(':') {
            return None;
        }
        normalize_host(host)?
    };
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0 && port.bytes().all(|b| b.is_ascii_digit()))?;
    Some((host, port))
}

async fn http<S: AsyncBufRead + AsyncWrite + Unpin>(stream: &mut S) -> io::Result<(String, u16)> {
    const MAX_HEADER: usize = 8192;
    let mut bytes = Vec::with_capacity(512);
    // Keep prefetched bytes in the same reader for the tunnel. A CONNECT
    // header and part of the TLS handshake may arrive in one write.
    while bytes.len() < MAX_HEADER {
        let room = MAX_HEADER - bytes.len();
        let n = (&mut *stream)
            .take(room as u64)
            .read_until(b'\n', &mut bytes)
            .await?;
        if n == 0 {
            return Err(invalid());
        }
        if !bytes.ends_with(b"\r\n") {
            break;
        }
        if n == 2 {
            let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
            let mut lines = text.split("\r\n");
            let mut request = lines.next().unwrap_or_default().split(' ');
            if request.next() != Some("CONNECT") {
                stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nAllow: CONNECT\r\nConnection: close\r\n\r\n").await?;
                return Err(invalid());
            }
            let dest = request.next().and_then(authority);
            if matches!(request.next(), Some("HTTP/1.0" | "HTTP/1.1"))
                && request.next().is_none()
                && lines.take_while(|line| !line.is_empty()).all(|line| {
                    line.split_once(':').is_some_and(|(key, value)| {
                        !key.is_empty()
                            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            && !value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
                            && !key.eq_ignore_ascii_case("transfer-encoding")
                            && (!key.eq_ignore_ascii_case("content-length") || value.trim() == "0")
                    })
                })
                && let Some(dest) = dest
            {
                return Ok(dest);
            }
            break;
        }
    }
    stream
        .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
        .await?;
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::BufReader;

    #[test]
    fn rule_validation_and_http_authority() {
        use ForwardKind::*;
        for kind in [Local, Remote] {
            for invalid in ["0", "65536", "+45", "-5", "1 2", ""] {
                assert!(ForwardSpec::parse(kind, invalid, "localhost", "22").is_err());
                assert!(ForwardSpec::parse(kind, "1080", "localhost", invalid).is_err());
            }
            for invalid in [
                "",
                "login:443",
                "user@example",
                "https://service.example",
                "*",
            ] {
                assert!(ForwardSpec::parse(kind, "1080", invalid, "443").is_err());
            }
            let rule = ForwardSpec::parse(kind, " 1080 ", "[::1]", "443").unwrap();
            assert_eq!(
                (rule.host.as_str(), rule.port, rule.target),
                ("::1", 1080, 443)
            );
        }
        for kind in [Dynamic, Http] {
            let p = ForwardSpec::parse(kind, "1080", "discard.example", "9999").unwrap();
            assert!(p.host.is_empty() && p.target == 0);
        }
        assert_eq!(authority("[::1]:443"), Some(("::1".into(), 443)));
        for bad in [
            "::1:443",
            "a:0",
            "example:65536",
            "[::1]",
            "example\t:443",
            "host:443/path",
        ] {
            assert!(authority(bad).is_none());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn socks_reads_both_ip_families_and_rejects_unsupported_auth() {
        for (tag, addr, expected) in [
            (1, &Ipv4Addr::LOCALHOST.octets()[..], "127.0.0.1"),
            (4, &Ipv6Addr::LOCALHOST.octets()[..], "::1"),
        ] {
            let (mut client, server) = io::duplex(256);
            let mut server = BufReader::with_capacity(2, server);
            client.write_all(&[5, 1, 0, 5, 1, 0, tag]).await.unwrap();
            client.write_all(addr).await.unwrap();
            client.write_all(&443u16.to_be_bytes()).await.unwrap();
            assert_eq!(socks(&mut server).await.unwrap(), (expected.into(), 443));
        }
        let (mut client, server) = io::duplex(16);
        client.write_all(&[5, 1, 2]).await.unwrap();
        assert!(socks(&mut BufReader::new(server)).await.is_err());
        assert_eq!(client.read_u16().await.unwrap(), 0x05ff);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn http_requires_header_terminator_within_bound_and_no_body() {
        for invalid in [
            "CONNECT a.example:443 HTTP/1.1\r\nContent-Length: 1\r\n\r\nx".to_owned(),
            "CONNECT a.example:443 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n".to_owned(),
            format!(
                "CONNECT a.example:443 HTTP/1.1\r\nX: {}\r\n\r\n",
                "a".repeat(8192)
            ),
        ] {
            let (mut client, server) = io::duplex(9000);
            client.write_all(invalid.as_bytes()).await.unwrap();
            client.shutdown().await.unwrap();
            assert!(http(&mut BufReader::new(server)).await.is_err());
            let mut response = [0u8; 12];
            client.read_exact(&mut response).await.unwrap();
            assert_eq!(&response, b"HTTP/1.1 400");
        }
    }
}
