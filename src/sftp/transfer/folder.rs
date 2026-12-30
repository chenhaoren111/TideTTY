//! Use a private sibling for normal transfers. For Finder, create the exact
//! promised directory exclusively and record only items created by this job.
//! Never merge with an existing tree. File data is streamed one chunk at a time.
use super::{
    Client, Error, Kind, Result, check_remote, download_promised, local_parent, message,
    remote_temp, require_missing, send_contents,
};
use crate::{files::join, sftp::wire::filename};
use rustix::fs::{self, AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags};
use std::{
    fs::{Metadata, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncWrite},
    task::spawn_blocking,
};

// Limit open directory descriptors and tracking metadata, never file sizes.
const MAX_DEPTH: usize = 64;
const PATH_BUDGET: usize = 8 * 1024 * 1024;
const SPECIAL: &str = "文件夹包含符号链接或特殊文件，已停止传输";
const TOO_LARGE: &str = "目录层级过深或文件名总量过大，请分子目录传输";

fn add_bytes(base: u64, n: u64) -> Result<u64> {
    base.checked_add(n)
        .ok_or_else(|| message("文件夹总大小异常"))
}

enum Item {
    Folder(Dir),
    Regular(std::fs::File, Metadata),
}

fn read_flags() -> OFlags {
    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK
}

// Use the open parent descriptor, never a second traversal of the path.
// Replacing a previously visited directory with a link must not redirect a read.
fn next_child(dir: &mut Dir) -> Result<Option<(String, Item)>> {
    let cannot_read = |_| message("无法读取本机文件夹，请检查访问权限");
    loop {
        let Some(entry) = dir.next() else {
            return Ok(None);
        };
        let entry = entry.map_err(cannot_read)?;
        let name = entry
            .file_name()
            .to_str()
            .map_err(|_| message("文件名不是 UTF-8，已停止上传"))?;
        if matches!(name, "." | "..") {
            continue;
        }
        if !filename(name) {
            return Err(message("文件夹包含不支持的本机文件名，已停止上传"));
        }
        let parent = dir.fd().map_err(cannot_read)?;
        let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(cannot_read)?;
        let item = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                let fd = fs::openat(
                    parent,
                    name,
                    read_flags() | OFlags::DIRECTORY,
                    Mode::empty(),
                )
                .map_err(cannot_read)?;
                Item::Folder(Dir::new(fd).map_err(cannot_read)?)
            }
            FileType::RegularFile => {
                let fd =
                    fs::openat(parent, name, read_flags(), Mode::empty()).map_err(cannot_read)?;
                let file = std::fs::File::from(fd);
                let info = file
                    .metadata()
                    .map_err(|_| message("无法读取本机文件信息"))?;
                if !info.is_file() {
                    return Err(message(SPECIAL));
                }
                Item::Regular(file, info)
            }
            _ => return Err(message(SPECIAL)),
        };
        return Ok(Some((name.to_owned(), item)));
    }
}

pub(in crate::sftp) async fn upload_folder<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    progress(0, None)?;
    let staging = remote_temp(remote)?;
    let local = local.to_owned();
    let root = spawn_blocking(move || {
        fs::open(local, read_flags() | OFlags::DIRECTORY, Mode::empty()).and_then(Dir::new)
    })
    .await
    .map_err(|_| message("读取本机目录的任务已中断"))?
    .map_err(|_| message("无法打开本机文件夹，请选择原始目录并检查权限"))?;
    require_missing(client, remote).await?;
    client.mkdir(&staging).await?;
    // Record only paths we successfully created, for rollback in reverse order.
    // Unrelated files created by another process never enter the journal.
    let mut created = Vec::new();
    let result = async {
        let mut pending = vec![(root, staging.clone())];
        let mut remaining = PATH_BUDGET;
        let mut done = 0;
        while let Some((mut dir, parent)) = pending.pop() {
            progress(done, None)?;
            let (dir, child) = spawn_blocking(move || {
                let entry = next_child(&mut dir)?;
                Ok::<_, Error>((dir, entry))
            })
            .await
            .map_err(|_| message("读取本机目录的任务已中断"))??;
            let Some((name, item)) = child else { continue };
            let path = join(&parent, &name);
            remaining = remaining
                .checked_sub(path.len() + size_of::<(String, bool)>())
                .ok_or_else(|| message(TOO_LARGE))?;
            pending.push((dir, parent));
            match item {
                Item::Folder(child) => {
                    if pending.len() >= MAX_DEPTH {
                        return Err(message(TOO_LARGE));
                    }
                    client.mkdir(&path).await?;
                    created.push((path.clone(), true));
                    pending.push((child, path));
                }
                Item::Regular(file, info) => {
                    let handle = client.create_exclusive(&path).await?;
                    created.push((path, false));
                    let count =
                        send_contents(client, File::from_std(file), info, &handle, |n, _| {
                            progress(add_bytes(done, n)?, None)
                        })
                        .await?;
                    done = add_bytes(done, count)?;
                }
            }
        }
        require_missing(client, remote).await?;
        progress(done, None)?;
        client.rename(&staging, remote).await?;
        Ok(done)
    }
    .await;
    if result.is_err() {
        for (path, directory) in created.into_iter().rev() {
            let _ = if directory {
                client.rmdir(&path).await
            } else {
                client.remove(&path).await
            };
        }
        if client.rmdir(&staging).await.is_err() {
            return Err(message(
                "上传未能确认，远端可能留有 .tidetty-*.part 临时目录",
            ));
        }
    }
    result
}

async fn make_directory(path: &Path) -> Result<()> {
    tokio::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Exists
            } else {
                message("无法在本机创建下载目录")
            }
        })
}

// A visible Finder destination may receive unrelated files while a transfer
// is running. Unlink only known names with matching file IDs, never recursively
// delete the destination. Keep the journal bounded just like the upload side.
#[derive(Default)]
struct Created {
    items: Vec<(PathBuf, u64, u64, bool)>,
    bytes: usize,
}

impl Created {
    fn reserve(&mut self, path: &Path) -> Result<()> {
        self.bytes += path.as_os_str().len() + size_of::<(PathBuf, u64, u64, bool)>();
        if self.bytes > PATH_BUDGET {
            return Err(message(TOO_LARGE));
        }
        Ok(())
    }
    async fn record(&mut self, path: &Path, is_dir: bool) -> Result<()> {
        let info = tokio::fs::symlink_metadata(path)
            .await
            .map_err(|_| message("下载目标已变化"))?;
        if (is_dir && !info.is_dir()) || (!is_dir && !info.is_file()) {
            return Err(message("下载目标类型已变化"));
        }
        self.items
            .push((path.to_owned(), info.dev(), info.ino(), is_dir));
        Ok(())
    }
    fn cleanup(items: Vec<(PathBuf, u64, u64, bool)>) {
        for (path, dev, ino, is_dir) in items.into_iter().rev() {
            if let Ok(meta) = path.symlink_metadata()
                && meta.dev() == dev
                && meta.ino() == ino
            {
                if is_dir && meta.is_dir() {
                    let _ = std::fs::remove_dir(path);
                } else if !is_dir && meta.is_file() {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

impl Drop for Created {
    fn drop(&mut self) {
        if !self.items.is_empty() {
            // Abrupt session teardown may drop the transfer future mid-read.
            let pending = std::mem::take(&mut self.items);
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn_blocking(move || Self::cleanup(pending));
            } else {
                Self::cleanup(pending);
            }
        }
    }
}

pub(in crate::sftp) async fn download_promised_folder<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    check_remote(remote)?;
    progress(0, None)?;
    if !local.is_absolute() || local.file_name().is_none() {
        return Err(message("下载目录无效"));
    }
    let mut created = Created::default();
    created.reserve(local)?;
    make_directory(local).await?;
    created.record(local, true).await?;
    let result = receive_tree(client, local, remote, Some(&mut created), progress).await;
    spawn_blocking(move || {
        if result.is_err() {
            Created::cleanup(std::mem::take(&mut created.items));
        } else {
            created.items.clear();
        }
        result
    })
    .await
    .map_err(|_| message("本机下载任务已中断"))?
}

async fn receive_tree<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    mut journal: Option<&mut Created>,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    // Only remember subdirectories waiting to be visited. A directory with
    // many regular files is transferred one READDIR response at a time.
    let mut pending = vec![(local.to_owned(), remote.to_owned(), 1)];
    let mut queued_bytes = 0;
    let mut done = 0;
    while let Some((dest, source, depth)) = pending.pop() {
        progress(done, None)?;
        if depth > 1 {
            queued_bytes -= dest.as_os_str().len() + source.len();
        }
        if client.lstat(&source).await?.kind != Kind::Directory {
            return Err(message("远程文件夹已变化或是链接，已停止下载"));
        }
        let handle = client.open_directory(&source).await?;
        let result = async {
            loop {
                progress(done, None)?;
                let Some((page, _)) = client.directory_page(&handle, true).await? else {
                    return Ok::<_, Error>(());
                };
                for entry in page {
                    progress(done, None)?;
                    let path = dest.join(&entry.name);
                    let from = join(&source, &entry.name);
                    if let Some(created) = journal.as_deref_mut() {
                        created.reserve(&path)?;
                    }
                    match entry.kind {
                        Kind::Directory => {
                            queued_bytes += path.as_os_str().len() + from.len();
                            if depth >= MAX_DEPTH || queued_bytes > PATH_BUDGET {
                                return Err(message(TOO_LARGE));
                            }
                            make_directory(&path).await?;
                            if let Some(created) = journal.as_deref_mut() {
                                created.record(&path, true).await?;
                            }
                            pending.push((path, from, depth + 1));
                        }
                        Kind::File => {
                            let n = download_promised(client, &path, &from, |n, _| {
                                progress(add_bytes(done, n)?, None)
                            })
                            .await?;
                            if let Some(created) = journal.as_deref_mut() {
                                created.record(&path, false).await?;
                            }
                            done = add_bytes(done, n)?;
                        }
                        _ => return Err(message(SPECIAL)),
                    }
                }
            }
        }
        .await;
        let closed = client.close(&handle).await;
        result?;
        closed?;
    }
    progress(done, None)?;
    Ok(done)
}

pub(in crate::sftp) async fn download_folder<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    local: &Path,
    remote: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<u64> {
    check_remote(remote)?;
    progress(0, None)?;
    let target = local.to_owned();
    let (staging, target) = spawn_blocking(move || {
        let parent = local_parent(&target)?;
        let staging = tempfile::Builder::new()
            .prefix(".tidetty-")
            .suffix(".part")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map_err(|_| message("无法创建本机临时目录"))?;
        Ok::<_, Error>((staging, target))
    })
    .await
    .map_err(|_| message("创建本机临时目录的任务已中断"))??;
    let result = receive_tree(client, staging.path(), remote, None, progress).await;
    // Directory cleanup can entail thousands of unlinks. Keep it off the
    // shared SSH runtime thread on error, cancellation and name collisions.
    spawn_blocking(move || {
        let done = result?;
        fs::renameat_with(CWD, staging.path(), CWD, &target, RenameFlags::NOREPLACE).map_err(
            |err| match err {
                rustix::io::Errno::EXIST | rustix::io::Errno::NOTEMPTY => Error::Exists,
                _ => message("本机文件夹保存失败"),
            },
        )?;
        let _ = staging.keep();
        Ok(done)
    })
    .await
    .map_err(|_| message("保存本机文件夹的任务已中断"))?
}
