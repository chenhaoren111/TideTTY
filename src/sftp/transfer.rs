//! Stream one bounded chunk at a time. Never overwrite an existing destination.
//! Normal saves use a sibling temporary file. AppKit coordinates promised
//! files and expects the writer to create the exact supplied URL.
use super::{Error, Kind, Result, wire::Client};
use ring::rand::{SecureRandom, SystemRandom};
use rustix::fs::{Mode, OFlags};
use std::{
    fs::Metadata,
    io::ErrorKind,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tempfile::TempPath;
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    task::spawn_blocking,
};

mod folder;
pub(super) use folder::{download_folder, download_promised_folder, upload_folder};

const CHUNK: usize = 32 * 1024;

fn message(text: &str) -> Error {
    Error::Message(text.to_owned())
}

fn next_offset(offset: u64, bytes: usize, total: Option<u64>) -> Result<u64> {
    offset
        .checked_add(bytes as u64)
        .filter(|&n| n > offset && bytes <= CHUNK && total.is_none_or(|limit| n <= limit))
        .ok_or_else(|| message("文件长度异常，已停止传输"))
}

fn complete(offset: u64, total: Option<u64>) -> Result<u64> {
    if total.is_some_and(|size| size != offset) {
        return Err(message("文件大小已变化，未保存不完整的文件"));
    }
    Ok(offset)
}

fn check_remote(path: &str) -> Result<()> {
    if path.len() > 4096
        || !path
            .strip_prefix('/')
            .is_some_and(|rest| rest.split('/').all(super::wire::filename))
    {
        return Err(message("远端目标路径无效"));
    }
    Ok(())
}

fn remote_temp(destination: &str) -> Result<String> {
    check_remote(destination)?;
    let (directory, _) = destination
        .rsplit_once('/')
        .ok_or_else(|| message("远端文件名无效"))?;
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| message("未能生成远端临时文件名"))?;
    let id = u128::from_be_bytes(bytes);
    // Do not append a suffix to an already long destination name.
    Ok(format!("{directory}/.tidetty-{id:032x}.part"))
}

async fn require_missing<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    remote: &str,
) -> Result<()> {
    match client.lstat(remote).await {
        Err(Error::Missing) => Ok(()),
        Ok(_) => Err(Error::Exists),
        Err(err) => Err(err),
    }
}

async fn source(path: &Path) -> Result<(File, Metadata)> {
    let path = path.to_owned();
    spawn_blocking(move || {
        let fd = rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| message("无法打开本机文件，请检查权限或选择原始文件"))?;
        let file = std::fs::File::from(fd);
        let info = file
            .metadata()
            .map_err(|_| message("无法读取本机文件信息"))?;
        if !info.is_file() {
            return Err(message("只能上传普通文件"));
        }
        Ok((File::from_std(file), info))
    })
    .await
    .map_err(|_| message("读取本机文件的任务已中断"))?
}

pub(super) async fn upload<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    let temporary = remote_temp(remote)?;
    let (input, initial) = source(local).await?;
    let total = Some(initial.len());
    progress(0, total)?;
    require_missing(client, remote).await?;
    let handle = client.create_exclusive(&temporary).await?;
    let written = send_contents(client, input, initial, &handle, &mut progress).await;
    let result = async {
        let count = written?;
        require_missing(client, remote).await?;
        progress(count, total)?;
        // Standard SFTP v3 rename, never an overwriting POSIX extension.
        client.rename(&temporary, remote).await?;
        Ok(count)
    }
    .await;
    if result.is_err() && client.remove(&temporary).await.is_err() {
        return Err(message(
            "上传未能确认，远端目录可能留有 .tidetty-*.part 临时文件",
        ));
    }
    result
}

async fn send_contents<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    mut input: File,
    initial: Metadata,
    handle: &[u8],
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    let total = Some(initial.len());
    let written = async {
        let mut offset = 0;
        let mut chunk = vec![0; CHUNK];
        loop {
            let n = input
                .read(&mut chunk)
                .await
                .map_err(|_| message("读取本机文件失败"))?;
            if n == 0 {
                break;
            }
            let next = next_offset(offset, n, total)?;
            client.write(handle, offset, &chunk[..n]).await?;
            offset = next;
            progress(offset, total)?;
        }
        let end = input
            .metadata()
            .await
            .map_err(|_| message("无法复核本机文件信息"))?;
        if initial.len() != end.len() || initial.modified().ok() != end.modified().ok() {
            return Err(message("上传期间本机文件已修改，请重试"));
        }
        complete(offset, total)
    }
    .await;
    // Even cancellation or a local read error must release the remote handle.
    let closed = client.close(handle).await;
    let count = written?;
    closed?;
    Ok(count)
}

fn local_parent(path: &Path) -> Result<&Path> {
    let parent = path
        .parent()
        .filter(|_| path.is_absolute() && path.file_name().is_some())
        .ok_or_else(|| message("请选择有效的本机文件路径"))?;
    match path.symlink_metadata() {
        Ok(_) => return Err(Error::Exists),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(message("无法检查本机目标文件")),
    }
    Ok(parent)
}

async fn stage(path: &Path) -> Result<(File, TempPath)> {
    let path = path.to_owned();
    spawn_blocking(move || {
        let parent = local_parent(&path)?;
        let (file, guard) = tempfile::Builder::new()
            .prefix(".tidetty-")
            .suffix(".part")
            .tempfile_in(parent)
            .map_err(|_| message("无法在本机目标目录创建临时文件"))?
            .into_parts();
        Ok((File::from_std(file), guard))
    })
    .await
    .map_err(|_| message("创建本机临时文件的任务已中断"))?
}

async fn publish(temporary: TempPath, target: &Path) -> Result<()> {
    let target = target.to_owned();
    spawn_blocking(move || {
        temporary.persist_noclobber(target).map_err(|err| {
            if err.error.kind() == ErrorKind::AlreadyExists {
                Error::Exists
            } else {
                message("本机文件保存失败")
            }
        })
    })
    .await
    .map_err(|_| message("保存本机文件的任务已中断"))?
}

// macOS may allow creating the promised URL yet refuse to rename a
// temporary sibling into it. O_EXCL claims only that destination. Keep the
// original file open so cancellation cannot delete a replacement by name.
struct DirectFile {
    path: PathBuf,
    original: std::fs::File,
    complete: bool,
}
impl DirectFile {
    fn create(path: &Path) -> Result<(File, Self)> {
        local_parent(path)?;
        let original = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| match e.kind() {
                ErrorKind::AlreadyExists => Error::Exists,
                ErrorKind::PermissionDenied => message("无法写入目标，请检查 Mac 文件夹权限"),
                _ => Error::Message(format!(
                    "无法创建本机文件（系统错误 {}）",
                    e.raw_os_error().unwrap_or_default()
                )),
            })?;
        let guard = Self {
            path: path.to_owned(),
            original,
            complete: false,
        };
        let file = guard
            .original
            .try_clone()
            .map_err(|_| message("无法打开本机下载文件"))?;
        Ok((File::from_std(file), guard))
    }
    fn same_file(&self) -> bool {
        let (Ok(a), Ok(b)) = (self.original.metadata(), self.path.symlink_metadata()) else {
            return false;
        };
        a.dev() == b.dev() && a.ino() == b.ino() && b.is_file()
    }
    fn finish(mut self) -> Result<()> {
        if !self.same_file() {
            return Err(message("传输时本机目标被移动或替换"));
        }
        self.complete = true;
        Ok(())
    }
}
impl Drop for DirectFile {
    fn drop(&mut self) {
        if !self.complete && self.same_file() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Previews use a read-only SFTP handle and never create a local file. Resolve
/// only the login directory, so LSTAT still rejects a symlink at the last step.
pub(super) async fn preview<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    remote: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<Vec<u8>> {
    use crate::files::PREVIEW_LIMIT;
    let resolved;
    let remote = if let Some(name) = remote.strip_prefix("./") {
        resolved = crate::files::join(&client.realpath(".").await?, name);
        &resolved
    } else {
        remote
    };
    check_remote(remote)?;
    let info = client.lstat(remote).await?;
    if info.kind != Kind::File {
        return Err(message("只能预览普通文件"));
    }
    let oversized = || {
        Error::Message(format!(
            "预览文件不能超过 {} MiB",
            PREVIEW_LIMIT / 1024 / 1024
        ))
    };
    let total = info.size;
    if total.is_some_and(|n| n > PREVIEW_LIMIT as u64) {
        return Err(oversized());
    }
    progress(0, total)?;
    let handle = client.open_read(remote).await?;
    let result = async {
        // A power-of-two starting capacity keeps geometric growth within
        // the cap even when the server only returns small fragments.
        let mut data = Vec::with_capacity(total.map_or(CHUNK, |n| n as usize));
        loop {
            // Read one byte past the cap only to distinguish exact length from
            // overflow. Even a server omitting SIZE cannot grow the UI buffer.
            let offset = data.len();
            let len = CHUNK.min(PREVIEW_LIMIT - offset + 1);
            let Some(part) = client.read(&handle, offset as u64, len as u32).await? else {
                complete(offset as u64, total)?;
                if data.is_empty() {
                    return Err(message("文件为空，无法预览"));
                }
                return Ok(data);
            };
            if part.len() > PREVIEW_LIMIT - offset {
                return Err(oversized());
            }
            let done = next_offset(offset as u64, part.len(), total)?;
            data.extend_from_slice(&part);
            progress(done, total)?;
        }
    }
    .await;
    let closed = client.close(&handle).await;
    let data = result?;
    closed?;
    progress(data.len() as u64, total)?;
    Ok(data)
}

pub(super) async fn download<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    receive_file(client, local, remote, false, progress).await
}

pub(super) async fn download_promised<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    receive_file(client, local, remote, true, progress).await
}

async fn receive_file<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    direct: bool,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    check_remote(remote)?;
    let info = client.lstat(remote).await?;
    if info.kind != Kind::File {
        return Err(message("只能下载普通文件"));
    }
    let total = info.size;
    progress(0, total)?;
    enum Target {
        Staged(TempPath),
        Direct(DirectFile),
    }
    let (mut output, target) = if direct {
        let path = local.to_owned();
        let (file, guard) = spawn_blocking(move || DirectFile::create(&path))
            .await
            .map_err(|_| message("创建下载文件的任务已中断"))??;
        (file, Target::Direct(guard))
    } else {
        let (file, guard) = stage(local).await?;
        (file, Target::Staged(guard))
    };
    let handle = client.open_read(remote).await?;
    let copied = async {
        let mut offset = 0;
        while let Some(data) = client.read(&handle, offset, CHUNK as u32).await? {
            let next = next_offset(offset, data.len(), total)?;
            output
                .write_all(&data)
                .await
                .map_err(|_| message("写入本机文件失败，请检查可用空间"))?;
            offset = next;
            progress(offset, total)?;
        }
        complete(offset, total)
    }
    .await;
    let closed = client.close(&handle).await;
    let count = copied?;
    closed?;
    output
        .flush()
        .await
        .map_err(|_| message("写入本机文件失败"))?;
    output
        .sync_all()
        .await
        .map_err(|_| message("同步本机文件失败"))?;
    drop(output);
    progress(count, total)?;
    match target {
        Target::Staged(path) => publish(path, local).await?,
        Target::Direct(guard) => spawn_blocking(move || guard.finish())
            .await
            .map_err(|_| message("本机下载确认任务已中断"))??,
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_staging_is_unique_and_stays_in_the_selected_directory() {
        for prefix in ["/", "/项目 目录/"] {
            let destination = format!("{prefix}sample.txt");
            let Ok(a) = remote_temp(&destination) else {
                panic!()
            };
            let Ok(b) = remote_temp(&destination) else {
                panic!()
            };
            assert_ne!(a, b);
            assert!(a.starts_with(&format!("{prefix}.tidetty-")) && a.ends_with(".part"));
            assert_eq!(Path::new(&a).parent(), Path::new(&destination).parent());
        }
        for invalid in ["name", "/tmp/", "/tmp/..", "/tmp/../file", "/x\ny"] {
            assert!(remote_temp(invalid).is_err());
        }
    }

    #[test]
    fn handles_short_reads_empty_files_and_changed_lengths() {
        assert!(matches!(complete(0, Some(0)), Ok(0)));
        assert!(matches!(next_offset(4, 9, Some(16)), Ok(13)));
        assert!(matches!(complete(13, None), Ok(13)));
        assert!(complete(13, Some(16)).is_err());
        assert!(next_offset(13, 0, None).is_err());
        assert!(next_offset(13, 4, Some(16)).is_err());
        assert!(next_offset(u64::MAX, 1, None).is_err());
        assert!(next_offset(0, CHUNK + 1, None).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn local_staging_cleans_up_and_never_replaces_a_racing_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("文件 A.txt");
        let Ok((file, temp)) = stage(&dest).await else {
            panic!()
        };
        drop(file);
        drop(temp);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let Ok((file, temp)) = stage(&dest).await else {
            panic!()
        };
        drop(file);
        std::fs::write(&dest, b"other").unwrap();
        assert!(matches!(publish(temp, &dest).await, Err(Error::Exists)));
        assert_eq!(std::fs::read(&dest).unwrap(), b"other");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert!(matches!(stage(&dest).await, Err(Error::Exists)));
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&dest, &link).unwrap();
        assert!(source(&link).await.is_err());
        assert!(source(dir.path()).await.is_err());
        assert!(source(&dest).await.is_ok());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn finder_writes_only_the_promised_name_and_preserves_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("选定的文件.svg");
        let (output, guard) = DirectFile::create(&dest).unwrap();
        assert!(dest.exists());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert!(matches!(DirectFile::create(&dest), Err(Error::Exists)));
        drop(output);
        drop(guard);
        assert!(
            !dest.exists(),
            "cancelled transfer should remove its own incomplete file"
        );
        let (output, guard) = DirectFile::create(&dest).unwrap();
        std::fs::rename(&dest, dir.path().join("moved")).unwrap();
        std::fs::write(&dest, b"keep").unwrap();
        drop(output);
        assert!(guard.finish().is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&dest, &link).unwrap();
        assert!(matches!(DirectFile::create(&link), Err(Error::Exists)));
    }
}
