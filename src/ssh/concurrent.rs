//! In-memory russh peers echo PTY bytes and serve synthetic directory listings.
//! Port forwarding and transport loss use sockets exclusively on IPv4 loopback.
use super::*;
use crate::{
    files::{Browser, Operation, Update},
    vault,
};
use russh::{ChannelId, Pty, keys::ssh_key::private::Ed25519Keypair, server};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

type Handled<T = ()> = std::result::Result<T, russh::Error>;

#[derive(Default)]
struct SftpCounts {
    opened: AtomicUsize,
    denied: AtomicUsize,
    reads: AtomicUsize,
}

#[path = "forward/live_test.rs"]
mod forwarding;

type Endpoint = Arc<std::sync::Mutex<Option<(u32, server::Handle)>>>;

#[derive(Default)]
struct Echo {
    remote: Endpoint,
    port_gate: Option<Arc<tokio::sync::Notify>>,
    pty: Option<ChannelId>,
    name: &'static str,
    counts: Arc<SftpCounts>,
    sftp: Option<ChannelId>,
    pending: Vec<u8>,
    pages: u8,
}

impl Echo {
    // SSH data chunks can split a single SFTP request or contain a whole batch.
    fn file_data(
        &mut self,
        bytes: &[u8],
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Handled {
        self.pending.extend_from_slice(bytes);
        while self.pending.len() >= 4 {
            let n = u32::from_be_bytes(self.pending[..4].try_into().unwrap()) as usize;
            if self.pending.len() < n + 4 {
                break;
            }
            let packet = &self.pending[4..4 + n];
            let id = &packet[1..5];
            let status = |code| [&[101][..], id, &[0, 0, 0, code], &[0; 8]].concat();
            let name = |s: &[u8]| {
                [
                    &[104][..],
                    id,
                    &1u32.to_be_bytes(),
                    &(s.len() as u32).to_be_bytes(),
                    s,
                    &[0; 8],
                ]
                .concat()
            };
            if packet[0] == 12 {
                self.counts.reads.fetch_add(1, Relaxed);
            }
            let body = match packet[0] {
                1 => vec![2, 0, 0, 0, 3],
                16 => name(if &packet[9..] == b"." {
                    b"/home"
                } else {
                    &packet[9..]
                }),
                11 if &packet[9..] == b"/offline" => return session.close(channel),
                11 if &packet[9..] == b"/denied" => {
                    self.counts.denied.fetch_add(1, Relaxed);
                    status(3)
                }
                11 => {
                    self.pages = if &packet[9..] == b"/many" { 7 } else { 0 };
                    [&[102][..], id, &[0, 0, 0, 1, 9]].concat()
                }
                12 if self.name == "serial" && self.counts.opened.load(Relaxed) == 1 => status(8),
                12 if self.pages > 0 => {
                    self.pages -= 1;
                    name(&[b'a' + self.pages])
                }
                12 => status(1),
                4 => status(0),
                op => panic!("unexpected SFTP operation {op}"),
            };
            self.pending.drain(..4 + n);
            session.data(
                channel,
                [(body.len() as u32).to_be_bytes().as_slice(), &body].concat(),
            )?;
        }
        Ok(())
    }
}

impl server::Handler for Echo {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Handled<server::Auth> {
        Ok(
            if user == self.name && password == format!("fixture-{}", self.name) {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Handled {
        if self.name == "ports" {
            self.pty = Some(channel.id());
        }
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<server::Msg>,
        host: &str,
        port: u32,
        origin: &str,
        _: u32,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Handled {
        if self.name == "ports" && host == "echo.example" && port == 9009 && origin == "127.0.0.1" {
            reply.accept().await;
            tokio::spawn(async move {
                let (mut reader, mut writer) = tokio::io::split(channel.into_stream());
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
        }
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut server::Session,
    ) -> Handled<bool> {
        if address == "127.0.0.1"
            && *port == 0
            && let Some(gate) = &self.port_gate
        {
            *port = 9902;
            *self.remote.lock().unwrap() = Some((*port, session.handle()));
            gate.notified().await;
            return Ok(true);
        }
        if self.name == "ports" && address == "127.0.0.1" && matches!(*port, 9900 | 9903 | 0) {
            // Deliberately return the same allocation even when a fixed
            // listener already exists, to exercise duplicate-reply handling.
            if *port == 0 {
                *port = 9900;
            }
            *self.remote.lock().unwrap() = Some((*port, session.handle()));
            return Ok(true);
        }
        if address == "127.0.0.1" && *port == 0 && self.name == "invalid-port" {
            *port = 65536;
            return Ok(true);
        }
        Ok(false)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        address: &str,
        port: u32,
        _: &mut server::Session,
    ) -> Handled<bool> {
        Ok(address == "127.0.0.1"
            && self
                .remote
                .lock()
                .unwrap()
                .take_if(|r| r.0 == port)
                .is_some())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut server::Session,
    ) -> Handled {
        assert_eq!((term, cols, rows), ("xterm-256color", 100, 40));
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Handled {
        session.channel_success(channel)
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut server::Session,
    ) -> Handled {
        assert_eq!(name, "sftp");
        if matches!(self.name, "files" | "serial") {
            self.counts.opened.fetch_add(1, Relaxed);
            self.sftp = Some(channel);
            self.pending.clear();
            session.channel_success(channel)
        } else {
            session.channel_failure(channel)
        }
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        bytes: &[u8],
        session: &mut server::Session,
    ) -> Handled {
        if self.name == "ports" && self.pty != Some(channel) {
            return Ok(());
        }
        if self.sftp == Some(channel) {
            return self.file_data(bytes, channel, session);
        }
        // The echo of this marker orders the channel close before the next list.
        if bytes == b"expire-sftp" {
            session.close(self.sftp.take().unwrap())?;
        }
        session.data(channel, [self.name.as_bytes(), b":", bytes].concat())
    }
}

struct Peer {
    remote: Endpoint,
    port_gate: Option<Arc<tokio::sync::Notify>>,
    counts: Arc<SftpCounts>,
    tx: mpsc::Sender<Input>,
    rx: mpsc::Receiver<Event>,
    fingerprint: String,
    task: tokio::task::JoinHandle<Result<String>>,
}

fn profile(name: &str) -> Profile {
    Profile::parse(&format!("{name}.invalid"), "22", name, "").unwrap()
}

fn remember(password: &str) -> Login {
    Login {
        password: Some(Zeroizing::new(password.to_owned())),
        remember: true,
    }
}

impl Peer {
    fn start(name: &'static str, test_seed: u8, prefilled: bool) -> Self {
        let password = prefilled.then(|| Zeroizing::new(format!("fixture-{name}")));
        Self::with_login(
            name,
            test_seed,
            None,
            Login {
                password,
                remember: false,
            },
        )
    }

    fn with_login(
        name: &'static str,
        test_seed: u8,
        pinned: Option<&str>,
        credentials: Login,
    ) -> Self {
        let pinned = pinned.map(str::to_owned);
        let key = keys::PrivateKey::from(Ed25519Keypair::from_seed(&[test_seed; 32]));
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let mut config = server::Config::default();
        config.keys.push(key);
        // Keep the fixture's rejection path deterministic and fast.
        config.auth_rejection_time = Duration::from_millis(1);
        let (events, rx) = mpsc::channel(8);
        let (tx, input) = mpsc::channel(8);
        let counts = Arc::new(SftpCounts::default());
        let remote = Endpoint::default();
        let port_gate = (name == "delayed-port").then(|| Arc::new(tokio::sync::Notify::new()));
        let echo = Echo {
            remote: remote.clone(),
            port_gate: port_gate.clone(),
            pty: None,
            name,
            counts: counts.clone(),
            sftp: None,
            pending: Vec::new(),
            pages: 0,
        };
        let task = tokio::spawn(async move {
            let mut ui = Ui {
                input,
                events: &events,
                size: (100, 40),
            };
            let (host_io, client_io) = tokio::io::duplex(65536);
            let (query, challenge) = oneshot::channel();
            let routes = forward::Routes::default();
            // Only replace the TCP dial. Keep TideTTY's actual trust,
            // password, PTY, shell acknowledgement and byte paths.
            let (host, connection, trust) = tokio::join!(
                server::run_stream(Arc::new(config), host_io, echo),
                client::connect_stream(
                    Arc::default(),
                    client_io,
                    Verifier {
                        challenge: Some(query),
                        routes: routes.clone()
                    }
                ),
                async {
                    ui.approve(pinned.as_deref(), challenge.await.unwrap())
                        .await
                },
            );
            let verified = trust?;
            let _host = host.unwrap();
            let mut session = connection.unwrap();
            login(profile(name), &mut session, &mut ui, credentials, verified).await?;
            let channel = open_terminal(&session, &mut ui).await?;
            ui.emit(Event::Connected).await?;
            let session = Arc::new(session);
            let result = interactive(&session, channel, &mut ui, routes).await;
            let _ = session.disconnect(Disconnect::ByApplication, "", "").await;
            result
        });
        Self {
            remote,
            port_gate,
            counts,
            tx,
            rx,
            fingerprint,
            task,
        }
    }

    async fn check_identity(&mut self) {
        let Some(Event::HostKey { fingerprint, .. }) = self.rx.recv().await else {
            panic!("expected fingerprint before password");
        };
        assert_eq!(fingerprint, self.fingerprint);
    }

    async fn approve_and_login(&mut self, password: Option<&str>) {
        self.send(Input::Trust(Trust::Once)).await;
        if let Some(password) = password {
            assert!(matches!(
                self.rx.recv().await,
                Some(Event::Password { key: false, .. })
            ));
            self.send(Input::Secret(password.to_owned(), false)).await;
        }
        self.expect_connected(false).await;
    }

    async fn next_event(&mut self) -> Event {
        loop {
            match self.rx.recv().await {
                Some(Event::Status(_)) => continue,
                Some(event) => return event,
                None => panic!("session closed before starting the terminal"),
            }
        }
    }

    async fn expect_connected(&mut self, saved: bool) {
        if saved {
            assert!(matches!(
                self.next_event().await,
                Event::Notice("密码已在本机加密保存")
            ));
        }
        // In particular, a saved password should not cause a second prompt.
        assert!(matches!(self.next_event().await, Event::Connected));
    }

    async fn send(&self, input: Input) {
        assert!(self.tx.send(input).await.is_ok());
    }

    async fn list(&mut self, path: &str) -> Update {
        let job = Browser::default().start(Operation::List(path.into()));
        self.send(Input::Files(Box::new(job))).await;
        let Event::Files(result) = self.next_event().await else {
            panic!("expected a directory response without authentication or PTY traffic");
        };
        result
    }

    async fn expect_directory(&mut self, target: &str, entries: &[&str]) {
        match self.list(target).await {
            Update::Directory {
                path,
                entries: actual,
            } => {
                assert_eq!(path, if target == "." { "/home" } else { target });
                let names: Vec<_> = actual.iter().map(|e| e.name.as_str()).collect();
                assert_eq!(names, entries);
            }
            other => panic!("expected directory {target}, got {other:?}"),
        }
    }

    async fn expect_data(&mut self, expected: &[u8]) {
        let mut received = Vec::new();
        while received.len() < expected.len() {
            let Some(Event::Data(bytes)) = self.rx.recv().await else {
                panic!("expected echo from this session");
            };
            received.extend(bytes);
        }
        assert_eq!(received, expected);
    }

    async fn close(self) {
        self.send(Input::Close).await;
        assert_eq!(self.task.await.unwrap().unwrap(), "会话已关闭");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn shared_proxy_routes_only_the_allocated_loopback_port_and_releases_it() {
    check_shared_proxy(0, 9900).await;
}

#[tokio::test(flavor = "current_thread")]
async fn shared_proxy_uses_the_requested_remote_port_without_falling_back() {
    check_shared_proxy(9903, 9903).await;
}

async fn check_shared_proxy(requested: u16, expected: u16) {
    use crate::protocol::{ForwardKind::Remote, ForwardSpec};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    const LOCAL: &str = "127.0.0.1";
    timeout(Duration::from_secs(5), async {
        let mut peer = Peer::start("ports", 72, true);
        peer.check_identity().await;
        peer.approve_and_login(None).await;
        let target = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let local = target.local_addr().unwrap().port();
        let manual = || {
            ForwardSpec::parse(Remote, &expected.to_string(), LOCAL, &local.to_string()).unwrap()
        };
        if requested != 0 {
            // This server denies 9901 but would accept an automatic allocation.
            peer.send(Input::ShareProxy(5, local, 9901)).await;
            assert!(matches!(
                peer.next_event().await,
                Event::ForwardStopped(5, Some(_))
            ));
            assert!(peer.remote.lock().unwrap().is_none());
        }
        peer.send(Input::ShareProxy(1, local, requested)).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ProxyForwarded(1, port) if port == expected
        ));
        let bound = u32::from(expected);
        let handle = peer.remote.lock().unwrap().as_ref().unwrap().1.clone();
        peer.send(Input::Forward(2, manual())).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(2, Some(_))
        ));
        for (address, port, origin) in [
            (LOCAL, 0, LOCAL),
            (LOCAL, bound, "192.0.2.1"),
            ("0.0.0.0", bound, LOCAL),
        ] {
            assert!(
                handle
                    .channel_open_forwarded_tcpip(address, port, origin, 1)
                    .await
                    .is_err()
            );
        }
        let mut client = handle
            .channel_open_forwarded_tcpip(LOCAL, bound, LOCAL, 1)
            .await
            .unwrap()
            .into_stream();
        let (mut proxy, _) = target.accept().await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0; 3];
        proxy.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        proxy.write_all(&[5, 0]).await.unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [5, 0]);
        peer.send(Input::StopForward(1)).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(1, None)
        ));
        assert!(peer.remote.lock().unwrap().is_none());
        assert_eq!(proxy.read(&mut reply).await.unwrap(), 0);
        assert!(
            handle
                .channel_open_forwarded_tcpip(LOCAL, bound, LOCAL, 1)
                .await
                .is_err()
        );

        // Neither a duplicate allocation nor a fixed request can displace
        // or cancel a manual rule that now owns the same server-side port.
        peer.send(Input::Forward(3, manual())).await;
        assert!(matches!(peer.next_event().await, Event::Forwarded(3)));
        peer.send(Input::ShareProxy(4, local, requested)).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(4, Some(_))
        ));
        assert!(peer.remote.lock().unwrap().is_some());
        peer.send(Input::StopForward(3)).await;
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(3, None)
        ));
        peer.send(Input::Data(b"pty".to_vec())).await;
        peer.expect_data(b"ports:pty").await;
        peer.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn shared_proxy_rejects_invalid_or_denied_allocations_and_early_stop() {
    timeout(Duration::from_secs(5), async {
        for name in ["invalid-port", "denied", "ports"] {
            let mut peer = Peer::start(name, 73, true);
            peer.check_identity().await;
            peer.approve_and_login(None).await;
            peer.send(Input::ShareProxy(1, 0, 0)).await;
            assert!(matches!(
                peer.next_event().await,
                Event::ForwardStopped(1, Some(_))
            ));
            peer.send(Input::ShareProxy(2, 7890, 0)).await;
            if name == "ports" {
                peer.send(Input::StopForward(2)).await;
                assert!(matches!(
                    peer.next_event().await,
                    Event::ForwardStopped(2, None)
                ));
            } else {
                assert!(matches!(
                    peer.next_event().await,
                    Event::ForwardStopped(2, Some(_))
                ));
            }
            assert!(peer.remote.lock().unwrap().is_none());
            peer.close().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn shared_proxy_stop_during_allocation_waits_for_the_actual_port() {
    timeout(Duration::from_secs(5), async {
        let mut peer = Peer::start("delayed-port", 74, true);
        peer.check_identity().await;
        peer.approve_and_login(None).await;
        peer.send(Input::ShareProxy(1, 7890, 0)).await;
        while peer.remote.lock().unwrap().is_none() {
            tokio::task::yield_now().await;
        }
        peer.send(Input::StopForward(1)).await;
        while peer.tx.capacity() != peer.tx.max_capacity() {
            tokio::task::yield_now().await;
        }
        peer.port_gate.as_ref().unwrap().notify_one();
        assert!(matches!(
            peer.next_event().await,
            Event::ForwardStopped(1, None)
        ));
        assert!(peer.remote.lock().unwrap().is_none());
        peer.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn lost_transport_ends_once_and_fresh_login_rejects_old_input() {
    use tokio::net::{TcpListener, TcpStream};

    timeout(Duration::from_secs(10), async {
        // Use the real network worker so the final event and queue shutdown
        // come from production code. Keep the endpoint and host key unchanged.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let target = Profile::parse("127.0.0.1", &addr.port().to_string(), "retry", "").unwrap();
        let key = keys::PrivateKey::from(Ed25519Keypair::from_seed(&[27; 32]));
        let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let mut config = server::Config::default();
        config.keys.push(key);
        let config = Arc::new(config);
        let mut previous: Option<mpsc::Sender<Input>> = None;

        for marker in ["first", "fresh"] {
            let (events, mut rx) = mpsc::channel(8);
            let (tx, input) = mpsc::channel(8);
            let login = Login {
                password: Some(Zeroizing::new("fixture-retry".into())),
                remember: false,
            };
            let worker = start(target.clone(), 100, 40, Some(pin.clone()), login, input, events);
            let (socket, _) = listener.accept().await.unwrap();
            let socket = socket.into_std().unwrap();
            let cutoff = socket.try_clone().unwrap();
            let echo = Echo { name: "retry", ..Default::default() };
            let _host = server::run_stream(config.clone(), TcpStream::from_std(socket).unwrap(), echo)
                .await.unwrap();
            loop {
                match rx.recv().await {
                    Some(Event::Status(_)) => continue,
                    Some(Event::Connected) => break,
                    _ => panic!("expected a new authenticated terminal"),
                }
            }
            if let Some(old) = previous.take() {
                assert!(old.send(Input::Data(b"stale".to_vec())).await.is_err());
            }
            assert!(tx.send(Input::Data(marker.as_bytes().to_vec())).await.is_ok());
            assert!(matches!(rx.recv().await, Some(Event::Data(data)) if data == format!("retry:{marker}").as_bytes()));
            if marker == "first" {
                // No SSH EOF, channel close or exit status precedes network loss.
                cutoff.shutdown(std::net::Shutdown::Both).unwrap();
            } else {
                assert!(tx.send(Input::Close).await.is_ok());
            }
            assert!(matches!(rx.recv().await, Some(Event::Disconnected(reason)) if !reason.is_empty()));
            assert!(tx.is_closed());
            assert!(rx.recv().await.is_none());
            worker.join().unwrap();
            previous = Some(tx);
        }
    })
    .await
    .expect("transport loss or fresh login stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn remembered_password_reconnects_silently_and_survives_failed_override() {
    timeout(Duration::from_secs(5), async {
        let p = profile("cedar");
        let mut first = Peer::with_login("cedar", 3, None, remember("fixture-cedar"));
        let pin = first.fingerprint.clone();
        first.check_identity().await;
        assert!(vault::read(&p, &pin).unwrap().is_none());
        first.send(Input::Trust(Trust::Save)).await;
        first.expect_connected(true).await;
        first.close().await;
        assert!(vault::read(&p, &pin).unwrap().unwrap().as_str() == "fixture-cedar");

        let mut second = Peer::with_login("cedar", 3, Some(&pin), Login::default());
        second.expect_connected(false).await;
        second.send(Input::Data(b"again".to_vec())).await;
        second.expect_data(b"cedar:again").await;
        second.close().await;

        // An explicit password supersedes the saved one for this attempt only.
        let wrong = Peer::with_login("cedar", 3, Some(&pin), remember("incorrect-fixture"));
        let failure = wrong.task.await.unwrap().unwrap_err();
        assert!(failure.contains("认证失败"));
        assert!(vault::read(&p, &pin).unwrap().unwrap().as_str() == "fixture-cedar");
        vault::delete(&p, &pin).unwrap();
    })
    .await
    .expect("remembered-password handshakes stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn first_prompt_saves_password_for_two_more_simultaneous_tabs() {
    timeout(Duration::from_secs(10), async {
        let p = profile("fir");
        let mut first = Peer::with_login("fir", 6, None, Login::default());
        let pin = first.fingerprint.clone();
        first.check_identity().await;
        first.send(Input::Trust(Trust::Save)).await;
        assert!(matches!(
            first.next_event().await,
            Event::Password {
                key: false,
                can_remember: true,
                ..
            }
        ));
        assert!(vault::read(&p, &pin).unwrap().is_none());
        first.send(Input::Secret("fixture-fir".into(), true)).await;
        first.expect_connected(true).await;

        // Both new tabs start with just a saved host and its trusted fingerprint.
        let mut second = Peer::with_login("fir", 6, Some(&pin), Login::default());
        let mut third = Peer::with_login("fir", 6, Some(&pin), Login::default());
        tokio::join!(
            second.expect_connected(false),
            third.expect_connected(false)
        );
        first.send(Input::Data(b"one".to_vec())).await;
        second.send(Input::Data(b"two".to_vec())).await;
        third.send(Input::Data(b"three".to_vec())).await;
        tokio::join!(
            first.expect_data(b"fir:one"),
            second.expect_data(b"fir:two"),
            third.expect_data(b"fir:three")
        );
        tokio::join!(second.close(), third.close());
        first.send(Input::Data(b"still-open".to_vec())).await;
        first.expect_data(b"fir:still-open").await;
        first.close().await;
        vault::delete(&p, &pin).unwrap();
    })
    .await
    .expect("simultaneous saved-host logins stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn stale_saved_password_prompts_then_updates_only_after_success() {
    timeout(Duration::from_secs(5), async {
        let p = profile("delta");
        let mut peer = Peer::start("delta", 4, false);
        let pin = peer.fingerprint.clone();
        peer.check_identity().await;
        vault::write(&p, &pin, "expired-fixture").unwrap();
        peer.send(Input::Trust(Trust::Save)).await;
        assert!(matches!(peer.next_event().await,
            Event::Password { key: false, can_remember: true, reason } if !reason.is_empty()));
        assert!(vault::read(&p, &pin).unwrap().unwrap().as_str() == "expired-fixture");
        peer.send(Input::Secret("fixture-delta".to_owned(), true))
            .await;
        peer.expect_connected(true).await;
        peer.close().await;
        assert!(vault::read(&p, &pin).unwrap().unwrap().as_str() == "fixture-delta");
        vault::delete(&p, &pin).unwrap();
    })
    .await
    .expect("expired-password retry stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn trust_once_never_reads_or_saves_passwords_even_if_requested() {
    timeout(Duration::from_secs(5), async {
        let p = profile("elm");
        let mut first = Peer::with_login("elm", 5, None, remember("fixture-elm"));
        let pin = first.fingerprint.clone();
        first.check_identity().await;
        first.approve_and_login(None).await;
        first.close().await;
        assert!(vault::read(&p, &pin).unwrap().is_none());

        // Even with a vault match, one-off trust must require manual entry.
        vault::write(&p, &pin, "fixture-elm").unwrap();
        let mut second = Peer::start("elm", 5, false);
        second.check_identity().await;
        second.send(Input::Trust(Trust::Once)).await;
        assert!(matches!(
            second.next_event().await,
            Event::Password {
                key: false,
                can_remember: false,
                reason: ""
            }
        ));
        vault::delete(&p, &pin).unwrap();
        second
            .send(Input::Secret("fixture-elm".to_owned(), true))
            .await;
        second.expect_connected(false).await;
        second.close().await;
        assert!(vault::read(&p, &pin).unwrap().is_none());
    })
    .await
    .expect("one-off trust handshake stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_password_sessions_keep_trust_input_output_and_close_independent() {
    timeout(Duration::from_secs(10), async {
        let mut a = Peer::start("atlas", 1, false);
        let mut b = Peer::start("bay", 2, true);
        tokio::join!(a.check_identity(), b.check_identity());
        assert_ne!(a.fingerprint, b.fingerprint);

        // B can finish login while A is still waiting for confirmation.
        b.approve_and_login(None).await;
        assert!(matches!(
            a.rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        a.approve_and_login(Some("fixture-atlas")).await;
        a.send(Input::Data(b"one".to_vec())).await;
        b.send(Input::Data(b"two".to_vec())).await;
        tokio::join!(a.expect_data(b"atlas:one"), b.expect_data(b"bay:two"));

        a.close().await;
        b.send(Input::Data(b"still-open".to_vec())).await;
        b.expect_data(b"bay:still-open").await;
        b.close().await;
    })
    .await
    .expect("in-memory SSH sessions stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn multiline_paste_crosses_ssh_packets_before_the_next_key() {
    use std::fmt::Write;

    timeout(Duration::from_secs(10), async {
        let mut peer = Peer::start("paste", 20, true);
        peer.check_identity().await;
        peer.approve_and_login(None).await;

        // Distinct 16-byte rows fill the paste limit. The opening bracket
        // shifts a Chinese character across the 32 KiB packet boundary.
        let mut text = String::new();
        for i in 0..4096 {
            write!(text, "\t {i:04}  中文\n\n").unwrap();
        }
        assert_eq!(text.len(), 64 * 1024);
        let data = crate::protocol::paste_bytes(&text, true).unwrap();
        peer.send(Input::Data(data)).await;
        peer.send(Input::Data(vec![b'x'])).await;

        // Echo prefixes each incoming SSH packet, not each UI input.
        let framed = format!("\x1b[200~{text}\x1b[201~");
        let packet = server::Config::default().maximum_packet_size as usize;
        assert!(framed.len() > packet);
        let mut expected = Vec::new();
        for chunk in framed.as_bytes().chunks(packet) {
            expected.extend_from_slice(b"paste:");
            expected.extend_from_slice(chunk);
        }
        expected.extend_from_slice(b"paste:x");
        peer.expect_data(&expected).await;
        peer.close().await;
    })
    .await
    .expect("in-memory multiline paste stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn persistent_trust_alone_never_opts_in_to_password_storage() {
    timeout(Duration::from_secs(5), async {
        let p = profile("willow");
        let mut first = Peer::start("willow", 7, false);
        let pin = first.fingerprint.clone();
        first.check_identity().await;
        first.send(Input::Trust(Trust::Save)).await;
        assert!(matches!(
            first.next_event().await,
            Event::Password {
                can_remember: true,
                ..
            }
        ));
        first
            .send(Input::Secret("fixture-willow".into(), false))
            .await;
        first.expect_connected(false).await;
        first.close().await;
        assert!(vault::read(&p, &pin).unwrap().is_none());

        let mut second = Peer::with_login("willow", 7, Some(&pin), Login::default());
        assert!(matches!(
            second.next_event().await,
            Event::Password {
                can_remember: true,
                ..
            }
        ));
        second
            .send(Input::Secret("fixture-willow".into(), true))
            .await;
        second.expect_connected(true).await;
        second.close().await;
        vault::delete(&p, &pin).unwrap();

        let mut after_forget = Peer::with_login("willow", 7, Some(&pin), Login::default());
        assert!(matches!(
            after_forget.next_event().await,
            Event::Password {
                can_remember: true,
                ..
            }
        ));
        after_forget.send(Input::Close).await;
        assert_eq!(after_forget.task.await.unwrap().unwrap_err(), CANCELLED);
    })
    .await
    .expect("password opt-in flow stalled");
}

#[tokio::test(flavor = "current_thread")]
async fn sftp_reuses_login_and_keeps_terminal_isolated_even_when_refused() {
    timeout(Duration::from_secs(5), async {
        for name in ["files", "no-files"] {
            let mut peer = Peer::start(name, 17, true);
            peer.check_identity().await;
            peer.approve_and_login(None).await;
            let job = Browser::default().start(Operation::List(".".into()));
            peer.send(Input::Files(Box::new(job))).await;
            peer.send(Input::Data(b"typing".to_vec())).await;
            let mut echoed = false;
            let mut listed = false;
            while !echoed || !listed {
                match peer.next_event().await {
                    Event::Files(Update::Directory { path, entries }) if name == "files" => {
                        assert_eq!(path, "/home");
                        assert!(entries.is_empty());
                        listed = true
                    }
                    Event::Files(Update::Failed(s)) if name == "no-files" => {
                        assert!(s.contains("SFTP"));
                        listed = true;
                    }
                    Event::Files(other) => panic!("unexpected file result {other:?}"),
                    Event::Data(data) => {
                        assert_eq!(data, format!("{name}:typing").as_bytes());
                        echoed = true
                    }
                    _ => panic!("file request must not trigger authentication or disconnect"),
                }
            }
            peer.send(Input::Data(b"shell".to_vec())).await;
            peer.expect_data(format!("{name}:shell").as_bytes()).await;
            peer.close().await;
        }
    })
    .await
    .expect("SFTP blocked the PTY");
}

#[tokio::test(flavor = "current_thread")]
async fn navigation_reuses_subsystem_and_recovers_only_dropped_channels() {
    timeout(Duration::from_secs(5), async {
        let mut peer = Peer::start("files", 18, true);
        peer.check_identity().await;
        peer.approve_and_login(None).await;
        peer.expect_directory(".", &[]).await;
        peer.expect_directory("/many", &["a", "b", "c", "d", "e", "f", "g"])
            .await;
        assert_eq!(peer.counts.opened.load(Relaxed), 1);

        let refused = peer.list("/denied").await;
        assert!(matches!(refused, Update::Failed(msg) if msg.contains("权限")));
        assert_eq!(peer.counts.denied.load(Relaxed), 1);
        peer.expect_directory("/next", &[]).await;
        assert_eq!(peer.counts.opened.load(Relaxed), 1);

        peer.send(Input::Data(b"expire-sftp".to_vec())).await;
        peer.expect_data(b"files:expire-sftp").await;
        peer.expect_directory(".", &[]).await;
        peer.expect_directory("/next", &[]).await;
        assert_eq!(peer.counts.opened.load(Relaxed), 2);

        // If the replacement also disconnects, stop after the single retry.
        assert!(matches!(peer.list("/offline").await, Update::Failed(_)));
        assert_eq!(peer.counts.opened.load(Relaxed), 3);
        peer.send(Input::Data(b"typing".to_vec())).await;
        peer.expect_data(b"files:typing").await;
        peer.close().await;
    })
    .await
    .expect("SFTP recovery blocked the PTY");
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_readdir_batch_retries_once_and_keeps_serial_mode() {
    timeout(Duration::from_secs(5), async {
        let mut peer = Peer::start("serial", 19, true);
        peer.check_identity().await;
        peer.approve_and_login(None).await;
        peer.expect_directory(".", &[]).await;
        assert_eq!(peer.counts.opened.load(Relaxed), 2);
        let reads = peer.counts.reads.load(Relaxed);
        peer.expect_directory("/empty", &[]).await;
        assert_eq!(peer.counts.reads.load(Relaxed) - reads, 1);
        assert_eq!(peer.counts.opened.load(Relaxed), 2);
        peer.close().await;
    })
    .await
    .expect("serial listing fallback stalled");
}
