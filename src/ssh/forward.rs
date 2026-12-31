//! Port forwarding is scoped to a single authenticated transport.
//! No DNS lookups, socket connects or unbounded waits in the PTY/SSH callbacks.
use super::{CANCELLED, Event, Input, NETWORK, Output, Result, Session, Shell};
use crate::protocol::{ForwardKind, ForwardSpec};
use russh::client;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io,
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, oneshot},
    task::{Id, JoinSet},
    time::timeout,
};

mod proxy;
const LOOPBACK: &str = "127.0.0.1";
const RULE_LIMIT: usize = 16;
const STREAM_LIMIT: usize = 32;
const CANCEL_WAIT: Duration = Duration::from_secs(3);

struct Incoming {
    channel: Shell,
    reply: client::ChannelOpenHandle,
}

#[derive(Clone, Default)]
pub(super) struct Routes(Arc<Mutex<HashMap<u16, mpsc::Sender<Incoming>>>>);

impl Routes {
    // russh rejects an unaccepted ChannelOpenHandle on drop. Only *active*
    // requests for this exact loopback endpoint can reach a local service.
    pub(super) fn dispatch(
        &self,
        address: &str,
        port: u32,
        origin: &str,
        channel: Shell,
        reply: client::ChannelOpenHandle,
    ) {
        if address == LOOPBACK
            && origin.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            && let Ok(port) = u16::try_from(port)
            && let Ok(map) = self.0.lock()
            && let Some(tx) = map.get(&port)
        {
            let _ = tx.try_send(Incoming { channel, reply });
        }
    }
}

#[derive(Clone)]
struct Context {
    session: Arc<Session>,
    events: Output,
    routes: Routes,
    // A server-assigned port is unknown until the bind acknowledgement.
    // Serialize remote rule changes only, never the PTY or relayed streams.
    remote_change: Arc<tokio::sync::Mutex<()>>,
    slots: Arc<Semaphore>,
}

struct Rule {
    id: u64,
    remote: bool,
    port: u16,
    share_proxy: bool,
    stop: Option<oneshot::Sender<()>>,
}

pub(super) struct Forwards {
    context: Context,
    rules: HashMap<Id, Rule>,
    tasks: JoinSet<Result<()>>,
}

impl Forwards {
    pub(super) fn new(session: Arc<Session>, events: Output, routes: Routes) -> Self {
        Self {
            context: Context {
                session,
                events,
                routes,
                remote_change: Default::default(),
                slots: Arc::new(Semaphore::new(STREAM_LIMIT)),
            },
            rules: HashMap::new(),
            tasks: JoinSet::new(),
        }
    }

    fn start(&mut self, id: u64, spec: ForwardSpec, share_proxy: bool) -> Option<Event> {
        let remote = spec.kind == ForwardKind::Remote;
        let port = spec.port;
        if self.rules.values().any(|r| r.id == id) {
            return Some(Event::Notice("转发编号重复"));
        }
        let failure = if self.rules.len() >= RULE_LIMIT {
            Some("每个连接最多可启用 16 条转发")
        } else if share_proxy && self.rules.values().any(|r| r.share_proxy) {
            Some("当前会话已在共享本机代理")
        } else if self
            .rules
            .values()
            .any(|r| r.remote == remote && r.port == port)
        {
            Some("该监听端口已被当前会话占用")
        } else if (port == 0 && !share_proxy)
            || matches!(spec.kind, ForwardKind::Local | ForwardKind::Remote)
                && (spec.target == 0 || spec.host.is_empty())
        {
            Some("请检查端口转发配置")
        } else {
            None
        };
        if let Some(msg) = failure {
            return Some(Event::ForwardStopped(id, Some(msg.into())));
        }
        let (stop, cancel) = oneshot::channel();
        let task = self
            .tasks
            .spawn(self.context.clone().run(id, spec, share_proxy, cancel));
        self.rules.insert(
            task.id(),
            Rule {
                id,
                remote,
                port,
                share_proxy,
                stop: Some(stop),
            },
        );
        None
    }

    // Reap finished listeners even when no terminal keys are being pressed.
    pub(super) async fn next(
        &mut self,
        input: &mut mpsc::Receiver<Input>,
    ) -> Result<Option<Input>> {
        loop {
            let event = tokio::select! {
                biased;
                Some(result) = self.tasks.join_next_with_id(), if !self.tasks.is_empty() => {
                    let (task_id, reason) = match result {
                        Ok((task_id, result)) => (task_id, result.err()),
                        Err(e) => (e.id(), Some("转发任务意外结束".into())),
                    };
                    let rule = self.rules.remove(&task_id).expect("registered listener");
                    Some(Event::ForwardStopped(rule.id, reason))
                }
                msg = input.recv() => match msg {
                    Some(Input::Forward(id, spec)) => self.start(id, spec, false),
                    Some(Input::ShareProxy(id, target, port)) => self.start(id, ForwardSpec {
                        kind: ForwardKind::Remote,
                        port,
                        host: LOOPBACK.into(),
                        target,
                    }, true),
                    Some(Input::StopForward(id)) => {
                        if let Some(rule) = self.rules.values_mut().find(|r| r.id == id)
                            && let Some(stop) = rule.stop.take()
                        {
                            let _ = stop.send(());
                        }
                        None
                    }
                    other => return Ok(other),
                }
            };
            if let Some(event) = event {
                self.context
                    .events
                    .send(event)
                    .await
                    .map_err(|_| CANCELLED.to_owned())?;
            }
        }
    }

    pub(super) async fn shutdown(&mut self) {
        // The enclosing SSH disconnect releases all server listeners. Stop
        // routing immediately, before any potentially slow file cleanup.
        self.context.routes.0.lock().unwrap().clear();
        self.tasks.shutdown().await;
    }
}

enum Listener {
    Local(TcpListener),
    Remote(mpsc::Receiver<Incoming>),
}

enum Connection {
    Local(TcpStream, SocketAddr),
    Remote(Incoming),
}

impl Listener {
    async fn accept(&mut self) -> Result<Connection> {
        match self {
            Self::Local(listener) => listener
                .accept()
                .await
                .map(|(socket, addr)| Connection::Local(socket, addr))
                .map_err(|_| "本机监听已中断".to_string()),
            Self::Remote(rx) => rx
                .recv()
                .await
                .map(Connection::Remote)
                .ok_or_else(|| "远程监听已中断".to_string()),
        }
    }
}

impl Context {
    async fn cancel_remote(&self, port: u32) -> Result<()> {
        match timeout(
            CANCEL_WAIT,
            self.session.cancel_tcpip_forward(LOOPBACK, port),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            _ => Err("远端未确认停止监听，请断开 SSH 以释放端口".into()),
        }
    }

    async fn run(
        self,
        id: u64,
        spec: ForwardSpec,
        share_proxy: bool,
        mut stop: oneshot::Receiver<()>,
    ) -> Result<()> {
        let remote = spec.kind == ForwardKind::Remote;
        let mut port = spec.port;
        let listener = if remote {
            let _change = tokio::select! {
                biased;
                _ = &mut stop => return Ok(()),
                guard = self.remote_change.lock() => guard,
            };
            if self.routes.0.lock().unwrap().contains_key(&port) {
                return Err("该远程监听端口已被当前会话占用".into());
            }
            // A stop racing an allocation must await the bounded reply.
            // Cancelling port zero would not release the assigned listener.
            let requested = u32::from(port);
            match timeout(NETWORK, self.session.tcpip_forward(LOOPBACK, requested)).await {
                Ok(Ok(assigned)) if requested == 0 => {
                    port = u16::try_from(assigned)
                        .ok()
                        .filter(|p| *p != 0)
                        .ok_or("服务器未返回有效的代理端口，请断开 SSH 以释放监听")?;
                }
                // A fixed-port success normally has no payload (reported as 0).
                // Never redirect the shell to a different or unconfirmed port.
                Ok(Ok(assigned)) if share_proxy && assigned != 0 && assigned != requested => {
                    self.cancel_remote(requested).await?;
                    return Err("服务器确认的监听端口与指定端口不符".into());
                }
                Ok(Ok(_)) => (),
                Ok(Err(_)) => return Err("远程端口被占用或服务器禁止转发".into()),
                Err(_) if requested == 0 => {
                    return Err("分配远程代理端口超时，请断开 SSH 以释放可能的监听".into());
                }
                Err(_) => {
                    self.cancel_remote(requested).await?;
                    return Err("请求远程转发超时".into());
                }
            }
            let (tx, rx) = mpsc::channel(4);
            // Never replace or cancel another live rule on a duplicate reply.
            let mut routes = self.routes.0.lock().unwrap();
            let std::collections::hash_map::Entry::Vacant(slot) = routes.entry(port) else {
                return Err("服务器分配的代理端口与已有转发冲突".into());
            };
            slot.insert(tx);
            Listener::Remote(rx)
        } else {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, spec.port))
                .await
                .map_err(|e| {
                    match e.kind() {
                        io::ErrorKind::AddrInUse => "本机端口已被占用，请更换监听端口",
                        io::ErrorKind::PermissionDenied => "没有权限监听该本机端口",
                        _ => "无法在本机监听此端口",
                    }
                    .to_string()
                })?;
            Listener::Local(socket)
        };
        let ready = if share_proxy {
            Event::ProxyForwarded(id, port)
        } else {
            Event::Forwarded(id)
        };
        let result = self.listen(ready, &spec, listener, stop).await;
        if remote {
            let _change = self.remote_change.lock().await;
            self.routes.0.lock().unwrap().remove(&port);
            self.cancel_remote(u32::from(port)).await?;
        }
        result
    }

    async fn listen(
        &self,
        ready: Event,
        spec: &ForwardSpec,
        mut listener: Listener,
        mut stop: oneshot::Receiver<()>,
    ) -> Result<()> {
        tokio::select! {
            biased;
            _ = &mut stop => return Ok(()),
            sent = self.events.send(ready) => sent.map_err(|_| CANCELLED.to_owned())?,
        }
        let mut streams = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                Some(_) = streams.join_next(), if !streams.is_empty() => (),
                incoming = listener.accept() => {
                    let incoming = incoming?;
                    let Ok(slot) = self.slots.clone().try_acquire_owned() else {
                        let _ = self.events.try_send(Event::Notice("端口转发已达 32 条并发连接上限"));
                        continue;
                    };
                    let context = self.clone();
                    let spec = spec.clone();
                    streams.spawn(async move {
                        let _slot = slot;
                        if context.relay(&spec, incoming).await.is_err() {
                            let _ = context.events.try_send(Event::Notice(
                                "转发连接失败，请检查目标服务及 SSH 转发权限"
                            ));
                        }
                    });
                }
            }
        }
        drop(listener);
        streams.shutdown().await;
        Ok(())
    }

    async fn relay(&self, spec: &ForwardSpec, connection: Connection) -> Result<()> {
        let (mut socket, mut tunnel) = match connection {
            Connection::Remote(Incoming { channel, reply }) => {
                let socket = timeout(
                    NETWORK,
                    TcpStream::connect((spec.host.as_str(), spec.target)),
                )
                .await
                .map_err(|_| "连接目标超时")?
                .map_err(|_| "无法连接目标")?;
                reply.accept().await;
                (
                    io::BufReader::with_capacity(1024, socket),
                    channel.into_stream(),
                )
            }
            Connection::Local(socket, peer) => {
                let mut socket = io::BufReader::with_capacity(1024, socket);
                let Some((host, port)) = timeout(NETWORK, proxy::target(&mut socket, spec))
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                else {
                    return Ok(());
                };
                let opened = timeout(
                    NETWORK,
                    self.session.channel_open_direct_tcpip(
                        host,
                        u32::from(port),
                        peer.ip().to_string(),
                        u32::from(peer.port()),
                    ),
                )
                .await;
                let Ok(Ok(channel)) = opened else {
                    let _ = timeout(CANCEL_WAIT, proxy::reply(&mut socket, spec.kind, false)).await;
                    return Err("无法建立 SSH 转发通道".into());
                };
                let tunnel = channel.into_stream();
                if !matches!(
                    timeout(CANCEL_WAIT, proxy::reply(&mut socket, spec.kind, true)).await,
                    Ok(Ok(()))
                ) {
                    return Ok(());
                }
                (socket, tunnel)
            }
        };
        // Preserve TCP half-closes and let the SSH channel window provide
        // backpressure. Long-lived idle services need no periodic wakeups.
        let _ = socket.get_ref().set_nodelay(true);
        let _ = io::copy_bidirectional(&mut socket, &mut tunnel).await;
        Ok(())
    }
}
