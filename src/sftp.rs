//! A tab reuses one SFTP subsystem while browsing, on its authenticated SSH
//! transport. Transfers are isolated and are never replayed after a failure.
use crate::{
    files::{Entry, Job, Kind, Operation, Update},
    protocol::Event,
};
use russh::{ChannelMsg, client};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, time::timeout};
mod images;
mod transfer;
mod wire;
pub(crate) use images::Pending as PendingImages;

#[derive(Debug)]
enum Error {
    Message(String),
    Exists,
    Missing,
    Cancelled,
}
type Result<T> = std::result::Result<T, Error>;
impl From<Error> for Update {
    fn from(e: Error) -> Self {
        Self::Failed(match e {
            Error::Message(m) => m,
            Error::Missing => "远端路径不存在".into(),
            Error::Exists => "目标已存在，未覆盖".into(),
            Error::Cancelled => return Self::Cancelled,
        })
    }
}

type SftpClient = wire::Client<russh::ChannelStream<client::Msg>>;

async fn open<H: client::Handler>(session: &client::Handle<H>) -> Result<SftpClient> {
    let unavailable = || Error::Message("服务器未开启 SFTP 或拒绝新通道".into());
    let channel = timeout(Duration::from_secs(15), async {
        let mut channel = session
            .channel_open_session()
            .await
            .map_err(|_| unavailable())?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| unavailable())?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(channel),
                Some(ChannelMsg::WindowAdjusted { .. }) => continue,
                _ => {
                    let _ = channel.close().await;
                    return Err(unavailable());
                }
            }
        }
    })
    .await
    .map_err(|_| Error::Message("打开 SFTP 通道超时".into()))??;
    wire::Client::new(channel.into_stream()).await
}

// REALPATH and OPENDIR remain the only initial requests, including for Cmd-click.
// SFTP v3 has no distinct "not a directory" status. Only a confirmed regular
// file can change the target to its parent. Never open the file for reading.
async fn read_target<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    client: &mut wire::Client<S>,
    requested: &str,
    reveal: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Update> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut path = client.realpath(requested).await?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut located = None;
    let mut entries = match client.list(&path, &cancelled).await {
        Ok(entries) => entries,
        Err(error) if reveal && path != "/" && client.is_ready() && !cancelled() => {
            let Ok(entry) = client.lstat(&path).await else {
                return Err(error);
            };
            if entry.kind != Kind::File {
                return Err(error);
            }
            if cancelled() {
                return Err(Error::Cancelled);
            }
            path.truncate(path.rfind('/').ok_or(Error::Missing)?.max(1));
            located = Some(entry.name);
            client.list(&path, &cancelled).await?
        }
        Err(error) => return Err(error),
    };
    if cancelled() {
        return Err(Error::Cancelled);
    }
    entries.sort_unstable_by(|a, b| {
        let key = |e: &Entry| (e.name.starts_with('.'), e.kind != Kind::Directory);
        key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ok(match located {
        Some(name) => Update::Located {
            path,
            entries,
            name,
        },
        None => Update::Directory { path, entries },
    })
}

// Owned by serve(), so a new connection, even to the same host, never inherits
// a channel or a server-specific fallback from a previous login.
#[derive(Default)]
struct Listings {
    idle: Option<SftpClient>,
    serial: bool,
}

impl Listings {
    async fn read<H: client::Handler>(
        &mut self,
        session: &client::Handle<H>,
        path: &str,
        reveal: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Update> {
        let mut retried = false;
        loop {
            let reused = self.idle.is_some();
            let mut client = match self.idle.take() {
                Some(client) => client,
                None => open(session).await?,
            };
            if self.serial {
                client.serial_lists();
            }
            let result = read_target(&mut client, path, reveal, &cancelled).await;
            if cancelled() {
                return Err(Error::Cancelled);
            }
            // At most one retry, and only for a read-only directory listing.
            // Never reuse a stream with an unanswered frame, including after
            // partial batch failure. Server errors like EACCES are final.
            let fallback = !self.serial && client.retry_serial();
            if result.is_err() && !retried && (fallback || (reused && client.disconnected())) {
                retried = true;
                self.serial |= fallback;
                continue;
            }
            if client.is_ready() {
                self.idle = Some(client);
            }
            return result;
        }
    }
}

async fn run<H: client::Handler>(
    session: &client::Handle<H>,
    job: Job,
    listings: &mut Listings,
    images: &mut PendingImages,
    events: &mpsc::Sender<Event>,
) -> Result<Update> {
    let cancelled = || job.cancelled.load(Ordering::Relaxed) || events.is_closed();
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if let Operation::List(path) | Operation::Reveal(path) = &job.op {
        return listings
            .read(
                session,
                path,
                matches!(job.op, Operation::Reveal(_)),
                cancelled,
            )
            .await;
    }
    // Free the browsing slot before requesting an isolated transfer channel.
    listings.idle = None;
    let mut client = open(session).await?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut last = None::<Instant>;
    let progress = |done, total| {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) {
            let _ = events.try_send(Event::Files(Update::Progress(done, total)));
            last = Some(Instant::now());
        }
        Ok(())
    };
    match job.op {
        Operation::List(_) | Operation::Reveal(_) => {
            unreachable!("handled before opening the transfer channel")
        }
        Operation::Preview(path) => transfer::preview(&mut client, &path, progress)
            .await
            .map(Update::PreviewReady),
        Operation::Upload { local, remote } => {
            // Resolve the selected item off the UI thread. The transfer
            // reopens with NOFOLLOW, even if a symlink replaces it meanwhile.
            let meta = tokio::fs::symlink_metadata(&local)
                .await
                .map_err(|_| Error::Message("无法读取本机文件或文件夹".into()))?;
            if meta.is_dir() {
                transfer::upload_folder(&mut client, &local, &remote, progress).await
            } else {
                transfer::upload(&mut client, &local, &remote, progress).await
            }
            .map(Update::Finished)
        }
        Operation::DownloadFolder { local, remote } => {
            transfer::download_folder(&mut client, &local, &remote, progress)
                .await
                .map(Update::Finished)
        }
        Operation::PasteImage(raw) => {
            let png = tokio::task::spawn_blocking(move || images::encode(raw))
                .await
                .map_err(|_| Error::Message("剪贴板图片转换中断".into()))??;
            images::upload(&mut client, images, png, progress)
                .await
                .map(Update::ImageReady)
        }
        Operation::FinderDownload {
            local,
            remote,
            is_dir,
        } => if is_dir {
            transfer::download_promised_folder(&mut client, &local, &remote, progress).await
        } else {
            transfer::download_promised(&mut client, &local, &remote, progress).await
        }
        .map(Update::Finished),
        Operation::Download { local, remote } => {
            transfer::download(&mut client, &local, &remote, progress)
                .await
                .map(Update::Finished)
        }
    }
}

pub async fn serve<H: client::Handler>(
    session: &client::Handle<H>,
    mut requests: mpsc::Receiver<Box<Job>>,
    events: &mpsc::Sender<Event>,
    images: &mut PendingImages,
) {
    let mut listings = Listings::default();
    loop {
        let job = tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(60)), if listings.idle.is_some() => {
                listings.idle = None;
                continue;
            }
            job = requests.recv() => match job { Some(job) => job, None => break },
            _ = images.expired() => {
                listings.idle = None;
                images.cleanup(session, false).await;
                continue;
            }
        };
        let preview = matches!(job.op, Operation::Preview(_)).then(|| job.cancelled.clone());
        let request = run(session, *job, &mut listings, images, events);
        let result = if let Some(flag) = preview {
            // Abandon even a stalled open/read promptly when the user dismisses the
            // preview. Its separate subsystem releases every outstanding handle.
            // Never drop a write this way: it may need to remove a staged file.
            tokio::select! {
                result = request => result,
                _ = async {
                    while !flag.load(Ordering::Relaxed) && !events.is_closed() {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                } => Err(Error::Cancelled),
            }
        } else {
            request.await
        };
        let response = result.unwrap_or_else(Into::into);
        if events.send(Event::Files(response)).await.is_err() {
            break;
        }
    }
}
#[cfg(test)]
mod roundtrip;

#[cfg(all(test, target_os = "macos"))]
mod live_test;
