//! Plain data shared by the native file panel and the SSH worker.
#[path = "directory_cache.rs"]
mod directory_cache;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Kind {
    Directory,
    File,
    Link,
    Other,
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: Option<u64>,
}
pub const PREVIEW_LIMIT: usize = 32 * 1024 * 1024;

/// An extension is a UI hint only. Decoding checks the actual contents.
pub fn previewable(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    [
        "png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "heic", "heif", "bmp", "pdf",
    ]
    .iter()
    .any(|s| s.eq_ignore_ascii_case(ext))
}

pub enum Operation {
    Preview(String),
    List(String),
    /// A terminal path can refer to a directory or to one file in its parent.
    Reveal(String),
    Upload {
        local: PathBuf,
        remote: String,
    },
    Download {
        local: PathBuf,
        remote: String,
    },
    DownloadFolder {
        local: PathBuf,
        remote: String,
    },
    FinderDownload {
        local: PathBuf,
        remote: String,
        is_dir: bool,
    },
    PasteImage(Vec<u8>),
}
impl Operation {
    pub fn download(local: PathBuf, remote: String, is_dir: bool) -> Self {
        if is_dir {
            Self::DownloadFolder { local, remote }
        } else {
            Self::Download { local, remote }
        }
    }
}
pub struct Job {
    pub op: Operation,
    pub cancelled: Arc<AtomicBool>,
}
#[derive(Debug)]
pub enum Update {
    Directory {
        path: String,
        entries: Vec<Entry>,
    },
    Located {
        path: String,
        entries: Vec<Entry>,
        name: String,
    },
    Progress(u64, Option<u64>),
    Finished(u64),
    ImageReady(String),
    PreviewReady(Vec<u8>),
    Failed(String),
    Cancelled,
}

pub fn join(parent: &str, name: &str) -> String {
    format!("{}/{}", parent.trim_end_matches('/'), name)
}
pub fn bytes(n: u64) -> String {
    let mut size = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB", "PB"] {
        if size < 1024. || unit == "PB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.;
    }
    unreachable!()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    Toggle,
    Up,
    Home,
    Refresh,
    Enter(usize),
    SaveAs(usize),
    Upload,
    Cancel,
    Page(bool),
    EditPath,
    Hidden,
}

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    pub path: String,
    pub entries: Vec<Entry>,
    pub offset: usize,
    pub hidden: bool,
    pub located: Option<String>,
    pub busy: Option<Arc<AtomicBool>>,
    pub choosing: bool,
    pub progress: Option<(u64, Option<u64>)>,
    pub message: String,
    pub error: bool,
    pub uploading: bool,
    pub pasting: bool,
    pub previewing: bool,
    pub scrolling: f32,
    pub(crate) navigation: directory_cache::Navigation,
}
impl Browser {
    pub fn locked(&self) -> bool {
        self.busy.is_some() || self.choosing
    }
    pub fn cancel(&self) {
        if let Some(cancel) = &self.busy {
            cancel.store(true, Ordering::Relaxed)
        }
    }
    // Revealing a dotfile must not change the user's display preference.
    pub fn showing_hidden(&self) -> bool {
        self.hidden
            || self
                .located
                .as_deref()
                .is_some_and(|name| name.starts_with('.'))
    }
    pub fn toggle_hidden(&mut self) {
        self.hidden = !self.showing_hidden();
        if self.located.take().is_some() {
            self.message.clear();
        }
        self.offset = 0;
    }
    // Dotfiles form one contiguous suffix, with no second copy of the list.
    pub fn visible(&self) -> &[Entry] {
        if self.showing_hidden() {
            &self.entries
        } else {
            &self.entries[..self.entries.partition_point(|e| !e.name.starts_with('.'))]
        }
    }
    pub fn start(&mut self, op: Operation) -> Job {
        self.error = false;
        self.uploading = matches!(op, Operation::Upload { .. });
        self.pasting = matches!(op, Operation::PasteImage(_));
        self.previewing = matches!(op, Operation::Preview(_));
        if self.uploading || self.pasting {
            // A write can change listings even when interrupted.
            self.invalidate_listings();
        }
        self.navigation.request(&op);
        self.message = match &op {
            Operation::List(_) | Operation::Reveal(_) => "正在读取目录…".into(),
            Operation::Preview(_) => "正在读取预览…".into(),
            Operation::PasteImage(_) => "正在上传图片，Esc 取消…".into(),
            Operation::Upload { remote, .. }
            | Operation::Download { remote, .. }
            | Operation::FinderDownload { remote, .. }
            | Operation::DownloadFolder { remote, .. } => {
                let direction = if self.uploading { "上传" } else { "下载" };
                format!(
                    "{} · {}",
                    direction,
                    remote.rsplit('/').next().unwrap_or_default()
                )
            }
        };
        self.progress = if self.navigation.requested.is_some() {
            None
        } else {
            Some((0, None))
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        self.busy = Some(cancelled.clone());
        Job { op, cancelled }
    }
    pub fn update(&mut self, event: Update) {
        if let Update::Progress(done, total) = event {
            self.progress = Some((done, total));
            return;
        }
        let event = if matches!(event, Update::Directory { .. } | Update::Located { .. })
            && self
                .busy
                .as_ref()
                .is_some_and(|busy| busy.load(Ordering::Relaxed))
        {
            Update::Cancelled
        } else {
            event
        };
        self.pasting = false;
        self.previewing = false;
        self.busy = None;
        self.progress = None;
        self.error = false;
        match event {
            Update::Directory { path, entries } => self.received_listing(path, entries),
            Update::Located {
                path,
                entries,
                name,
            } => {
                if let Some(index) = entries
                    .iter()
                    .position(|e| e.name == name && e.kind == Kind::File)
                {
                    self.received_listing(path, entries);
                    self.offset = index;
                    self.message = format!("已定位 · {name}");
                    self.located = Some(name);
                } else {
                    self.error = true;
                    self.message = "远端文件已移动或不可见".into();
                }
            }
            Update::PreviewReady(_) => self.message.clear(),
            Update::ImageReady(_) => self.message = "图片已粘贴到远端".into(),
            Update::Failed(message) => {
                self.message = message;
                self.error = true;
            }
            Update::Cancelled => self.message = "操作已取消".into(),
            Update::Finished(n) => {
                self.message = format!(
                    "{}完成 · {}",
                    if self.uploading { "上传" } else { "下载" },
                    bytes(n)
                )
            }
            Update::Progress(..) => unreachable!(),
        }
        self.navigation.requested = None;
        self.navigation.queued = None;
    }
}
