//! In-memory SSH, a strictly synthetic SSH target and OS-assigned loopback ports.
use super::*;
use crate::protocol::{ForwardKind::*, ForwardSpec};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn connect() -> Peer {
    let mut peer = Peer::start("ports", 71, true);
    peer.check_identity().await;
    peer.approve_and_login(None).await;
    peer
}

const LOCAL: &str = "127.0.0.1";

async fn unused() -> u16 {
    TcpListener::bind((LOCAL, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn start(peer: &mut Peer, id: u64, spec: ForwardSpec) {
    peer.send(Input::Forward(id, spec)).await;
    match peer.next_event().await {
        Event::Forwarded(got) => assert_eq!(id, got),
        Event::ForwardStopped(_, msg) => panic!("failed to start {id}: {msg:?}"),
        _ => panic!("expected ready notification"),
    }
}

async fn stop(peer: &mut Peer, id: u64) {
    peer.send(Input::StopForward(id)).await;
    assert!(matches!(peer.next_event().await, Event::ForwardStopped(got, None) if got == id));
}

async fn expect(stream: &mut (impl AsyncRead + Unpin), expected: &[u8]) {
    let mut bytes = vec![0; expected.len()];
    stream.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, expected);
}

#[tokio::test(flavor = "current_thread")]
async fn simultaneous_local_proxies_preserve_pty_and_initial_payload() {
    timeout(Duration::from_secs(6), async {
        let mut peer = connect().await;
        let mut clients = Vec::new();
        for (id, kind) in [(1, Local), (2, Dynamic), (3, Http)] {
            let port = unused().await;
            let spec = ForwardSpec::parse(kind, &port.to_string(), "echo.example", "9009").unwrap();
            start(&mut peer, id, spec).await;
            let mut client = TcpStream::connect((LOCAL, port)).await.unwrap();
            // Send proxy negotiation and initial payload in a single write.
            match kind {
                Local => client.write_all(b"bytes").await.unwrap(),
                Dynamic => {
                    client.write_all(b"\x05\x01\x00\x05\x01\x00\x03\x0cecho.example\x23\x31bytes").await.unwrap();
                    expect(&mut client, &[5,0,5,0,0,1,0,0,0,0,0,0]).await;
                }
                Http => {
                    client.write_all(b"CONNECT echo.example:9009 HTTP/1.1\r\nHost: echo.example:9009\r\n\r\nbytes").await.unwrap();
                    expect(&mut client,b"HTTP/1.1 200 Connection Established\r\n\r\n").await;
                }
                _ => unreachable!(),
            }
            expect(&mut client, b"bytes").await;
            clients.push((port, client));
        }
        peer.send(Input::Data(b"pty".to_vec())).await;
        peer.expect_data(b"ports:pty").await;
        let spec = ForwardSpec::parse(Http, &clients[0].0.to_string(), "", "").unwrap();
        peer.send(Input::Forward(4, spec)).await;
        assert!(matches!(peer.next_event().await, Event::ForwardStopped(4, Some(_))));
        stop(&mut peer, 1).await;
        assert_eq!(clients[0].1.read(&mut [0; 1]).await.unwrap(), 0);
        assert!(TcpStream::connect((LOCAL,clients[0].0)).await.is_err());
        for (_, stream) in &mut clients[1..] {
            stream.write_all(b"still active").await.unwrap();
            expect(stream, b"still active").await;
        }
        peer.close().await;
        for (port, stream) in &mut clients[1..] {
            assert_eq!(stream.read(&mut [0; 1]).await.unwrap(), 0);
            assert!(TcpStream::connect((LOCAL,*port)).await.is_err());
        }
    }).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn remote_checks_exact_rule_loopback_origin_and_cancellation() {
    timeout(Duration::from_secs(6), async {
        let mut peer = connect().await;
        let target = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port().to_string();
        let denied = ForwardSpec::parse(Remote, "9901", LOCAL, &port).unwrap();
        peer.send(Input::Forward(1, denied)).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(1, Some(_))
        ));
        start(
            &mut peer,
            2,
            ForwardSpec::parse(Remote, "9900", LOCAL, &port).unwrap(),
        )
        .await;
        let handle = peer.remote.lock().unwrap().as_ref().unwrap().1.clone();
        for (addr, port, origin) in [
            (LOCAL, 9901, LOCAL),
            (LOCAL, 9900, "192.0.2.1"),
            ("0.0.0.0", 9900, LOCAL),
        ] {
            assert!(
                handle
                    .channel_open_forwarded_tcpip(addr, port, origin, 1)
                    .await
                    .is_err()
            );
        }
        let channel = handle
            .channel_open_forwarded_tcpip(LOCAL, 9900, LOCAL, 1)
            .await
            .unwrap();
        let (mut local, _) = target.accept().await.unwrap();
        let mut remote = channel.into_stream();
        remote.write_all(b"request").await.unwrap();
        expect(&mut local, b"request").await;
        local.write_all(b"response").await.unwrap();
        expect(&mut remote, b"response").await;
        stop(&mut peer, 2).await;
        assert!(peer.remote.lock().unwrap().is_none());
        assert_eq!(local.read(&mut [0; 1]).await.unwrap(), 0);
        assert!(
            handle
                .channel_open_forwarded_tcpip(LOCAL, 9900, LOCAL, 1)
                .await
                .is_err()
        );
        peer.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn port_in_use_refused_target_and_unsupported_proxy_operations() {
    timeout(Duration::from_secs(6), async {
        let mut peer = connect().await;
        let held = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let port = held.local_addr().unwrap().port();
        let spec = ForwardSpec::parse(Dynamic, &port.to_string(), "", "").unwrap();
        peer.send(Input::Forward(1, spec.clone())).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(1, Some(_))
        ));
        drop(held);
        start(&mut peer, 2, spec).await;
        let mut socks = TcpStream::connect((LOCAL, port)).await.unwrap();
        socks.write_all(&[5, 1, 0, 5, 3, 0, 1]).await.unwrap();
        expect(&mut socks, &[5, 0, 5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
        stop(&mut peer, 2).await;
        let spec = ForwardSpec::parse(Http, &port.to_string(), "", "").unwrap();
        start(&mut peer, 3, spec).await;
        let mut bad = TcpStream::connect((LOCAL, port)).await.unwrap();
        bad.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        expect(&mut bad, b"HTTP/1.1 405").await;
        let mut refused = TcpStream::connect((LOCAL, port)).await.unwrap();
        refused
            .write_all(b"CONNECT denied.example:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        expect(&mut refused, b"HTTP/1.1 502").await;
        assert!(matches!(peer.next_event().await, Event::Notice(_)));
        peer.close().await;
    })
    .await
    .unwrap();
}
