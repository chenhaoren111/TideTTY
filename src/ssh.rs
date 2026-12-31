//! One isolated transport per connection. No subprocesses or system SSH config.
//! Closing the UI receiver also cancels a pending dial or interactive prompt.
use crate::protocol::{Event, Input, Profile, Trust};
use russh::{
    Channel, ChannelMsg, Disconnect, client,
    keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{future::Future, io::Read, path::PathBuf, sync::Arc, thread, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, timeout},
};
use zeroize::{Zeroize, Zeroizing};

mod forward;

const NETWORK: Duration = Duration::from_secs(15);
const HUMAN: Duration = Duration::from_secs(180);
const CANCELLED: &str = "连接已取消";
type Result<T> = std::result::Result<T, String>;
type Session = client::Handle<Verifier>;
type Shell = Channel<client::Msg>;
type Output = mpsc::Sender<Event>;

#[derive(Default)]
pub struct Login {
    pub password: Option<Zeroizing<String>>,
    pub remember: bool,
}

pub fn start(
    profile: Profile,
    cols: u16,
    rows: u16,
    pinned: Option<String>,
    credentials: Login,
    input: mpsc::Receiver<Input>,
    events: Output,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = events.try_send(Event::Disconnected("无法初始化网络运行时".into()));
            return;
        };
        rt.block_on(async {
            let mut ui = Ui {
                input,
                events: &events,
                size: dimensions(cols, rows),
            };
            let end = match connect(profile, pinned.as_deref(), credentials, &mut ui).await {
                Ok(message) | Err(message) => message,
            };
            // Stop accepting input before publishing the final, ordered event.
            ui.input.close();
            while let Ok(msg) = ui.input.try_recv() {
                discard(msg);
            }
            let _ = events.send(Event::Disconnected(end)).await;
        });
        rt.shutdown_timeout(Duration::from_secs(1));
    })
}

fn dimensions(cols: u16, rows: u16) -> (u32, u32) {
    (u32::from(cols.max(1)), u32::from(rows.max(1)))
}

fn discard(message: Input) {
    match message {
        Input::Secret(mut secret, _) => secret.zeroize(),
        Input::Data(mut bytes) => bytes.zeroize(),
        _ => {}
    }
}

struct Ui<'a> {
    input: mpsc::Receiver<Input>,
    events: &'a Output,
    size: (u32, u32),
}

impl Ui<'_> {
    async fn emit(&self, event: Event) -> Result<()> {
        self.events
            .send(event)
            .await
            .map_err(|_| CANCELLED.to_owned())
    }

    // While not connected only the current challenge or a resize has meaning.
    // Never retain typed input for a future shell.
    async fn next(&mut self) -> Result<Input> {
        loop {
            match self.input.recv().await {
                None | Some(Input::Close) => return Err(CANCELLED.into()),
                Some(Input::Resize(c, r)) => self.size = dimensions(c, r),
                Some(msg) => return Ok(msg),
            }
        }
    }

    async fn wait_for<T>(
        &mut self,
        stage: &str,
        task: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let waiting = timeout(NETWORK, task);
        tokio::pin!(waiting);
        loop {
            tokio::select! {
                result = &mut waiting => return result.map_err(|_| format!("{stage}超时"))?,
                message = self.next() => discard(message?),
            }
        }
    }

    async fn approve(&mut self, pinned: Option<&str>, host: Challenge) -> Result<Option<String>> {
        match host {
            Challenge::Certificate => Err("暂不支持主机证书，已阻止连接".into()),
            Challenge::Plain {
                algorithm,
                fingerprint,
                reply,
            } => {
                let persistent = if let Some(known) = pinned {
                    if known != fingerprint {
                        return Err(format!(
                            "主机密钥已变化，已阻止连接。已保存 {known}，收到 {fingerprint}。请向管理员核实。"
                        ));
                    }
                    true
                } else {
                    self.emit(Event::HostKey {
                        algorithm,
                        fingerprint: fingerprint.clone(),
                    })
                    .await?;
                    timeout(HUMAN, async {
                        loop {
                            match self.next().await? {
                                Input::Trust(choice @ (Trust::Once | Trust::Save)) => {
                                    return Ok::<bool, String>(choice == Trust::Save);
                                }
                                Input::Trust(Trust::Reject) => return Err("已拒绝主机密钥".into()),
                                msg => discard(msg),
                            }
                        }
                    })
                    .await
                    .map_err(|_| "核对主机指纹超时".to_string())??
                };
                reply
                    .send(())
                    .map_err(|_| "核对主机时连接中断".to_string())?;
                Ok(persistent.then_some(fingerprint))
            }
        }
    }

    async fn prompt(
        &mut self,
        key: bool,
        can_remember: bool,
        reason: &'static str,
    ) -> Result<(Zeroizing<String>, bool)> {
        self.emit(Event::Password {
            key,
            can_remember,
            reason,
        })
        .await?;
        timeout(HUMAN, async {
            loop {
                match self.next().await? {
                    Input::Secret(value, save) => {
                        return Ok((Zeroizing::new(value), save && can_remember));
                    }
                    msg => discard(msg),
                }
            }
        })
        .await
        .map_err(|_| "等待输入凭据超时".to_string())?
    }
}

// The library checks signatures. The application must still decide whether it
// trusts that identity. A dropped decision never grants trust. For rekeys use
// russh 0.67.1's default strict equality check against the accepted identity.
enum Challenge {
    Certificate,
    Plain {
        algorithm: String,
        fingerprint: String,
        reply: oneshot::Sender<()>,
    },
}

struct Verifier {
    challenge: Option<oneshot::Sender<Challenge>>,
    routes: forward::Routes,
}
impl client::Handler for Verifier {
    type Error = russh::Error;
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Shell,
        address: &str,
        port: u32,
        origin: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        self.routes.dispatch(address, port, origin, channel, reply);
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let Some(query) = self.challenge.take() else {
            return Ok(false);
        };
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            let _ = query.send(Challenge::Certificate);
            return Ok(false);
        };
        let (reply, answer) = oneshot::channel();
        let sent = query.send(Challenge::Plain {
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            reply,
        });
        Ok(sent.is_ok() && answer.await.is_ok())
    }
}

async fn dial(
    routes: forward::Routes,
    profile: &Profile,
    pinned: Option<&str>,
    ui: &mut Ui<'_>,
) -> Result<(Session, Option<String>)> {
    // Config is non-exhaustive in russh 0.67.1.
    let mut config = client::Config::default();
    config.nodelay = true;
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    let config = Arc::new(config);
    let (tx, rx) = oneshot::channel();
    let address = (profile.host.as_str(), profile.port);
    let connecting = client::connect(
        config,
        address,
        Verifier {
            challenge: Some(tx),
            routes,
        },
    );
    tokio::pin!(connecting);
    let host = ui.wait_for("连接主机", async {
        tokio::select! {
            biased;
            challenge = rx => challenge.map_err(|_| "连接失败，请检查主机、端口和 SSH 服务".to_string()),
            _ = &mut connecting => Err("SSH 握手未完成，未验证主机身份".to_string()),
        }
    }).await?;
    let verified = ui.approve(pinned, host).await?;
    ui.wait_for("交换密钥", async {
        connecting
            .await
            .map_err(|_| "SSH 握手失败，连接已关闭".into())
    })
    .await
    .map(|session| (session, verified))
}

fn read_key(file: String, pass: Zeroizing<String>) -> Result<keys::PrivateKey> {
    let path = if let Some(relative) = file.strip_prefix("~/") {
        let home = std::env::var_os("HOME").ok_or("找不到用户目录")?;
        PathBuf::from(home).join(relative)
    } else {
        PathBuf::from(file)
    };
    const LIMIT: u64 = 1024 * 1024;
    let meta = path.metadata().map_err(|_| "无法访问指定的私钥文件")?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err("请选择不超过 1 MiB 的普通私钥文件".into());
    }
    let mut material = Zeroizing::new(String::with_capacity(meta.len() as usize));
    let count = std::fs::File::open(path)
        .map_err(|_| "无法打开指定的私钥文件")?
        .take(LIMIT + 1)
        .read_to_string(&mut material)
        .map_err(|_| "无法读取私钥")?;
    if count as u64 > LIMIT {
        return Err("私钥文件过大".into());
    }
    let passphrase = (!pass.is_empty()).then_some(pass.as_str());
    keys::decode_secret_key(&material, passphrase)
        .map_err(|_| "私钥格式不支持或私钥口令不正确".into())
}

// Only a verified, persistently trusted identity can unlock credentials.
// Explicit input takes priority. A stale saved password gets one manual retry.
async fn login(
    profile: Profile,
    session: &mut Session,
    ui: &mut Ui<'_>,
    credentials: Login,
    verified: Option<String>,
) -> Result<()> {
    let Login {
        password,
        mut remember,
    } = credentials;
    let key = profile.key_file.is_some();
    let mut manual = password.filter(|s| !key && !s.is_empty());
    let mut from_vault = false;
    let mut reason = "";
    if !key
        && manual.is_none()
        && let Some(pin) = verified.clone()
    {
        let p = profile.clone();
        match tokio::task::spawn_blocking(move || crate::vault::read(&p, &pin)).await {
            Ok(Ok(Some(value))) => {
                manual = Some(value);
                from_vault = true;
            }
            Ok(Ok(None)) => reason = "TideTTY 尚未在本机保存此账号的密码。",
            Ok(Err(msg)) => reason = msg,
            Err(_) => reason = "无法读取本机保存的密码，请手动输入。",
        }
    }
    loop {
        let secret = match manual.take() {
            Some(value) => value,
            None => {
                let (value, save) = ui.prompt(key, !key && verified.is_some(), reason).await?;
                remember = save;
                value
            }
        };
        ui.emit(Event::Status("正在验证身份".into())).await?;
        let result = if let Some(path) = profile.key_file.clone() {
            ui.wait_for("用户认证", async {
                let key = tokio::task::spawn_blocking(move || read_key(path, secret))
                    .await
                    .map_err(|_| "私钥读取任务终止")??;
                let hash = if key.algorithm().is_rsa() {
                    Some(
                        session
                            .best_supported_rsa_hash()
                            .await
                            .map_err(|_| "无法协商 RSA 签名算法")?
                            .flatten()
                            .ok_or("服务端未提供兼容的 RSA SHA-2 签名算法")?,
                    )
                } else {
                    None
                };
                session
                    .authenticate_publickey(
                        profile.user.clone(),
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await
                    .map_err(|_| "认证连接中断".into())
            })
            .await?
        } else {
            let result = ui
                .wait_for("用户认证", async {
                    session
                        .authenticate_password(profile.user.clone(), secret.as_str())
                        .await
                        .map_err(|_| "认证连接中断".into())
                })
                .await?;
            if result.success()
                && remember
                && !from_vault
                && let Some(pin) = verified.clone()
            {
                let p = profile.clone();
                let status = match tokio::task::spawn_blocking(move || {
                    crate::vault::write(&p, &pin, &secret)
                })
                .await
                {
                    Ok(Ok(())) => "密码已在本机加密保存",
                    Ok(Err(reason)) => reason,
                    Err(_) => "登录成功，但未能在本机保存密码",
                };
                ui.emit(Event::Notice(status)).await?;
            }
            result
        };
        match result {
            client::AuthResult::Success => return Ok(()),
            client::AuthResult::Failure {
                partial_success: true,
                ..
            } => return Err("需要后续多因素认证，此预览版暂不支持".into()),
            client::AuthResult::Failure { .. } if from_vault => {
                from_vault = false;
                reason = "已保存的密码未通过验证，请重新输入";
            }
            client::AuthResult::Failure { .. } => {
                return Err("认证失败，请检查账户、认证方式或凭据".into());
            }
        }
    }
}

async fn output(events: &Output, bytes: impl AsRef<[u8]> + Into<Vec<u8>>) -> Result<()> {
    const CHUNK: usize = 32 * 1024;
    if bytes.as_ref().is_empty() {
        return Ok(());
    }
    if bytes.as_ref().len() <= CHUNK {
        // russh delivers Bytes. Reclaim an exclusively owned packet and
        // discard spare capacity so a small slice cannot pin a large buffer.
        let packet = bytes.into().into_boxed_slice().into_vec();
        return events
            .send(Event::Data(packet))
            .await
            .map_err(|_| CANCELLED.to_string());
    }
    // Never convert a shared oversized packet into a second full-sized Vec.
    for part in bytes.as_ref().chunks(CHUNK) {
        events
            .reserve()
            .await
            .map_err(|_| CANCELLED.to_string())?
            .send(Event::Data(part.to_vec()));
    }
    Ok(())
}

// Requests are issued one at a time. A successful write is not the server's ACK.
async fn confirmed(channel: &mut Shell, events: &Output, operation: &str) -> Result<()> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure | ChannelMsg::OpenFailure(_)) => {
                return Err(format!("服务器拒绝了{operation}"));
            }
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                output(events, data).await?
            }
            Some(
                ChannelMsg::Eof
                | ChannelMsg::Close
                | ChannelMsg::ExitStatus { .. }
                | ChannelMsg::ExitSignal { .. },
            )
            | None => return Err(format!("{operation}期间通道已关闭")),
            _ => {}
        }
    }
}

async fn open_terminal(session: &Session, ui: &mut Ui<'_>) -> Result<Shell> {
    let (cols, rows) = ui.size;
    let events = ui.events;
    let channel = ui
        .wait_for("启动终端", async {
            let mut channel = session
                .channel_open_session()
                .await
                .map_err(|_| "无法建立 SSH 会话通道")?;
            channel
                .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
                .await
                .map_err(|_| "无法请求 PTY")?;
            confirmed(&mut channel, events, "分配 PTY").await?;
            channel
                .request_shell(true)
                .await
                .map_err(|_| "无法请求 Shell")?;
            confirmed(&mut channel, events, "启动 Shell").await?;
            Ok(channel)
        })
        .await?;
    if ui.size != (cols, rows) {
        timeout(NETWORK, channel.window_change(ui.size.0, ui.size.1, 0, 0))
            .await
            .map_err(|_| "窗口同步超时")?
            .map_err(|_| "窗口同步失败")?;
    }
    Ok(channel)
}

async fn interactive(
    session: &Arc<Session>,
    channel: Shell,
    ui: &mut Ui<'_>,
    routes: forward::Routes,
) -> Result<String> {
    let (mut reader, writer) = channel.split();
    let events = ui.events;
    let receive = async {
        let mut exit = None;
        let mut eof = None;
        loop {
            let message = if let Some(deadline) = eof {
                tokio::time::timeout_at(deadline, reader.wait())
                    .await
                    .unwrap_or(None)
            } else {
                reader.wait().await
            };
            match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    output(events, data).await?
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exit = Some(format!("远端已退出，状态码 {exit_status}"))
                }
                Some(ChannelMsg::ExitSignal { .. }) => exit = Some("远端进程被信号终止".into()),
                Some(ChannelMsg::Eof) => {
                    eof = Some(Instant::now() + Duration::from_secs(2));
                }
                Some(ChannelMsg::Close) | None => {
                    return Ok(
                        exit.unwrap_or_else(|| "连接已中断，请检查网络或服务器状态。".into())
                    );
                }
                _ => {}
            }
        }
    };
    // Separate future: waiting on filesystem I/O must not stall the PTY.
    let (files_tx, files_rx) = mpsc::channel(1);
    let mut images = crate::sftp::PendingImages::default();
    let mut forwards = forward::Forwards::new(session.clone(), events.clone(), routes);
    let send = async {
        loop {
            match forwards.next(&mut ui.input).await? {
                Some(Input::Files(job)) => {
                    if files_tx.try_send(job).is_err() {
                        ui.emit(Event::Files(crate::files::Update::Failed(
                            "文件通道繁忙".into(),
                        )))
                        .await?;
                    }
                }
                Some(Input::Data(data)) if !data.is_empty() => {
                    timeout(NETWORK, writer.data_bytes(data))
                        .await
                        .map_err(|_| "发送超时")?
                        .map_err(|_| "发送中断")?;
                }
                Some(Input::Resize(c, r)) => {
                    let next = dimensions(c, r);
                    if next != ui.size {
                        timeout(NETWORK, writer.window_change(next.0, next.1, 0, 0))
                            .await
                            .map_err(|_| "窗口同步超时")?
                            .map_err(|_| "窗口同步失败")?;
                        ui.size = next;
                    }
                }
                None | Some(Input::Close) => return Ok("会话已关闭".to_string()),
                Some(msg) => discard(msg),
            }
        }
    };
    let end = tokio::select! {
        result=receive => result,
        result=send => result,
        _=events.closed() => Err(CANCELLED.into()),
        _=crate::sftp::serve(session, files_rx, events, &mut images) => Err(CANCELLED.into()),
    };
    forwards.shutdown().await;
    // Give temporary clipboard images a bounded cleanup window before
    // dropping the last authenticated transport. No reconnect or shell.
    images.cleanup(session, true).await;
    let _ = timeout(Duration::from_millis(300), writer.close()).await;
    end
}

async fn connect(
    profile: Profile,
    pinned: Option<&str>,
    credentials: Login,
    ui: &mut Ui<'_>,
) -> Result<String> {
    let events = ui.events;
    let routes = forward::Routes::default();
    let (session, channel) = tokio::select! {
        _ = events.closed() => return Err(CANCELLED.into()),
        result = async {
            ui.emit(Event::Status("正在建立 SSH 连接".into())).await?;
            let (mut session, verified) = dial(routes.clone(), &profile, pinned, ui).await?;
            login(profile, &mut session, ui, credentials, verified).await?;
            ui.emit(Event::Status("正在启动终端".into())).await?;
            let channel = open_terminal(&session, ui).await?;
            ui.emit(Event::Connected).await?;
            Ok::<_, String>((session, channel))
        } => result?,
    };
    let session = Arc::new(session);
    let end = interactive(&session, channel, ui, routes).await;
    let _ = timeout(
        Duration::from_millis(500),
        session.disconnect(Disconnect::ByApplication, "", ""),
    )
    .await;
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn challenge() -> (Challenge, oneshot::Receiver<()>) {
        let (reply, response) = oneshot::channel();
        (
            Challenge::Plain {
                algorithm: "ssh-ed25519".into(),
                fingerprint: "SHA256:example".into(),
                reply,
            },
            response,
        )
    }

    #[tokio::test(flavor = "current_thread")]
    async fn changed_pin_and_unverified_certificates_fail_closed() {
        let (events, mut received) = mpsc::channel(2);
        let (_tx, input) = mpsc::channel(1);
        let mut ui = Ui {
            input,
            events: &events,
            size: (80, 24),
        };
        let (key, approved) = challenge();
        assert!(ui.approve(Some("SHA256:other"), key).await.is_err());
        assert!(approved.await.is_err());
        assert!(ui.approve(None, Challenge::Certificate).await.is_err());
        assert!(received.try_recv().is_err());
        let (key, approved) = challenge();
        assert!(ui.approve(Some("SHA256:example"), key).await.is_ok());
        assert!(approved.await.is_ok());
        assert!(received.try_recv().is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn first_use_requires_a_positive_decision() {
        for (choice, accepted) in [
            (Trust::Reject, false),
            (Trust::Once, true),
            (Trust::Save, true),
        ] {
            let (events, mut received) = mpsc::channel(1);
            let (tx, input) = mpsc::channel(1);
            let mut ui = Ui {
                input,
                events: &events,
                size: (80, 24),
            };
            let (key, mut approved) = challenge();
            let respond = async {
                assert!(matches!(received.recv().await, Some(Event::HostKey { .. })));
                assert!(matches!(
                    approved.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
                assert!(tx.send(Input::Trust(choice)).await.is_ok());
            };
            let (result, ()) = tokio::join!(ui.approve(None, key), respond);
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(result.ok().flatten().is_some(), choice == Trust::Save);
            assert_eq!(approved.await.is_ok(), accepted);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelling_secret_prompt_discards_early_text_but_tracks_window() {
        let (events, mut received) = mpsc::channel(1);
        let (tx, input) = mpsc::channel(3);
        let mut ui = Ui {
            input,
            events: &events,
            size: (80, 24),
        };
        assert!(tx.send(Input::Data(vec![b'a'])).await.is_ok());
        assert!(tx.send(Input::Resize(0, 42)).await.is_ok());
        assert!(tx.send(Input::Close).await.is_ok());
        assert!(ui.prompt(false, false, "").await.is_err());
        assert!(matches!(
            received.recv().await,
            Some(Event::Password { key: false, .. })
        ));
        assert_eq!(ui.size, (1, 42));
        assert!(ui.input.try_recv().is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ordinary_output_reuses_the_russh_packet_when_unique() {
        let (events, mut received) = mpsc::channel(1);
        output(&events, Vec::new()).await.unwrap();
        assert!(received.try_recv().is_err());
        for len in [1, 32768] {
            let message = ChannelMsg::Data {
                data: vec![b'x'; len].into(),
            };
            let ChannelMsg::Data { data } = message else {
                unreachable!()
            };
            // russh clones a handle into the channel, then drops its own.
            let packet = data.clone();
            drop(data);
            let ptr = packet.as_ptr();
            output(&events, packet).await.unwrap();
            let Ok(Event::Data(chunk)) = received.try_recv() else {
                panic!("expected bytes")
            };
            assert_eq!(chunk.as_ptr(), ptr);
            assert_eq!(chunk.len(), len);
            assert!(chunk.iter().all(|&b| b == b'x'));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sliced_output_does_not_retain_the_original_allocation() {
        let (events, mut received) = mpsc::channel(1);
        let message = ChannelMsg::ExtendedData {
            data: vec![b'y'; 65536].into(),
            ext: 1,
        };
        let ChannelMsg::ExtendedData { data, .. } = message else {
            unreachable!()
        };
        let slice = data.slice(200..210);
        drop(data);
        output(&events, slice).await.unwrap();
        let Ok(Event::Data(chunk)) = received.try_recv() else {
            panic!("expected bytes")
        };
        assert_eq!(chunk, [b'y'; 10]);
        assert_eq!(chunk.capacity(), chunk.len());
        drop(received);
        assert_eq!(output(&events, vec![0]).await.unwrap_err(), CANCELLED);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn output_obeys_backpressure_without_reordering() {
        let (events, mut received) = mpsc::channel(1);
        let bytes: Vec<u8> = (0..=255).cycle().take(70001).collect();
        let message = ChannelMsg::Data { data: bytes.into() };
        let ChannelMsg::Data { data } = message else {
            unreachable!()
        };
        let gather = async {
            let mut rebuilt = Vec::new();
            while rebuilt.len() < data.len() {
                let Some(Event::Data(chunk)) = received.recv().await else {
                    panic!("expected bytes")
                };
                assert!(chunk.len() <= 32768);
                rebuilt.extend(chunk);
            }
            assert_eq!(data.as_ref(), rebuilt.as_slice());
        };
        let (sent, ()) = tokio::join!(output(&events, data.clone()), gather);
        assert!(sent.is_ok());
    }
}

#[cfg(test)]
mod concurrent;
