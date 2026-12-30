//! Recently visited directories in one tab. Move the old Vec out of the panel
//! rather than cloning thousands of filenames. No disk cache or prefetch tasks.
use super::{Browser, Entry, Operation};
use std::{
    collections::VecDeque,
    mem,
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_secs(10);
const MAX_LISTINGS: usize = 8;
const MAX_BYTES: usize = 512 * 1024;

struct Listing {
    path: String,
    entries: Vec<Entry>,
    offset: usize,
    fetched: Instant,
    bytes: usize,
}

#[derive(PartialEq)]
pub(super) struct Jump {
    path: String,
    reveal: bool,
}

#[derive(Default)]
pub(crate) struct Navigation {
    recent: VecDeque<Listing>,
    current_fetched: Option<Instant>,
    home: Option<String>,
    pub(super) requested: Option<Jump>,
    pub(super) queued: Option<Jump>,
}

impl Navigation {
    pub(super) fn request(&mut self, op: &Operation) {
        self.requested = match op {
            Operation::List(path) | Operation::Reveal(path) => Some(Jump {
                path: path.clone(),
                reveal: matches!(op, Operation::Reveal(_)),
            }),
            _ => None,
        };
    }

    fn prune(&mut self, now: Instant) {
        self.recent
            .retain(|item| now.duration_since(item.fetched) < LIFETIME);
    }

    fn save(&mut self, mut item: Listing) {
        item.bytes = item.path.capacity() + item.entries.capacity() * size_of::<Entry>();
        if item.bytes > MAX_BYTES {
            return;
        }
        item.bytes += item
            .entries
            .iter()
            .map(|e| e.name.capacity())
            .sum::<usize>();
        if item.bytes > MAX_BYTES {
            return;
        }
        let mut total = item.bytes + self.recent.iter().map(|d| d.bytes).sum::<usize>();
        while self.recent.len() >= MAX_LISTINGS || total > MAX_BYTES {
            let Some(evicted) = self.recent.pop_front() else {
                break;
            };
            total -= evicted.bytes;
        }
        self.recent.push_back(item);
    }
}

impl Browser {
    pub fn invalidate_listings(&mut self) {
        self.navigation.recent.clear();
        self.navigation.current_fetched = None;
    }

    pub fn release_listings(&mut self) {
        self.navigation = Navigation::default();
        self.entries = Vec::new();
        self.located = None;
    }

    pub(super) fn received_listing(&mut self, path: String, entries: Vec<Entry>) {
        let now = Instant::now();
        if self
            .navigation
            .requested
            .as_ref()
            .is_some_and(|j| j.path == ".")
        {
            self.navigation.home = Some(path.clone());
        }
        self.navigation.prune(now);
        self.navigation.recent.retain(|d| d.path != path);
        let offset = if path == self.path { self.offset } else { 0 };
        self.display_listing(
            Listing {
                path,
                entries,
                offset,
                fetched: now,
                bytes: 0,
            },
            now,
        );
        self.message.clear();
    }

    // During a list request the visible rows remain bound to their old path
    // and are read-only. Coalesce repeated Up/Home clicks into one destination.
    pub fn reading(&self) -> bool {
        self.navigation.requested.is_some()
            && self
                .busy
                .as_ref()
                .is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn parent_path(&self) -> Option<&str> {
        let base = if !self.locked() {
            &self.path
        } else if self.reading() {
            let nav = &self.navigation;
            let path = &nav.queued.as_ref().or(nav.requested.as_ref())?.path;
            // Only ascend known ancestors. Never guess where a symlink, ".."
            // or a newly entered path will resolve before REALPATH completes.
            if path != &self.path && !self.path.strip_prefix(path)?.starts_with('/') {
                return None;
            }
            path
        } else {
            return None;
        };
        if base == "/" {
            return None;
        }
        let (parent, _) = base.rsplit_once('/')?;
        Some(if parent.is_empty() { "/" } else { parent })
    }

    pub fn queue_jump(&mut self, path: String) {
        self.queue(Jump {
            path,
            reveal: false,
        });
    }

    pub fn queue_reveal(&mut self, path: String) {
        self.queue(Jump { path, reveal: true });
    }

    fn queue(&mut self, jump: Jump) {
        if self.reading() {
            if self.navigation.requested.as_ref() == Some(&jump) {
                self.navigation.queued = None;
                self.message = "正在读取目录…".into();
                return;
            }
            let path = &jump.path;
            self.message = if path == "." {
                "正在返回主目录…".into()
            } else {
                format!("正在前往 {path}")
            };
            self.navigation.queued = Some(jump);
        }
    }

    pub fn take_jump(&mut self) -> Option<Operation> {
        let jump = self.navigation.queued.take()?;
        if !self.reading() {
            return None;
        }
        Some(if jump.reveal {
            Operation::Reveal(jump.path)
        } else {
            Operation::List(jump.path)
        })
    }

    pub fn restore(&mut self, requested: &str) -> bool {
        self.restore_at(requested, Instant::now())
    }

    fn restore_at(&mut self, requested: &str, now: Instant) -> bool {
        let nav = &mut self.navigation;
        nav.prune(now);
        // Only the server can resolve aliases, symlinks, relative paths and "..".
        // A home lookup can reuse the canonical path confirmed by REALPATH(".").
        let expanded;
        let key = if requested == "." {
            let Some(home) = nav.home.as_deref() else {
                return false;
            };
            home
        } else if let Some(relative) = requested.strip_prefix("./") {
            let Some(home) = nav.home.as_deref() else {
                return false;
            };
            expanded = super::join(home, relative);
            expanded.as_str()
        } else {
            requested
        };
        let key = key
            .strip_suffix('/')
            .filter(|p| !p.is_empty())
            .unwrap_or(key);
        let Some(index) = nav.recent.iter().position(|d| d.path == key) else {
            return false;
        };
        let item = nav.recent.remove(index).expect("index found above");
        self.display_listing(item, now);
        self.message = "最近浏览 · 点刷新获取最新内容".into();
        true
    }

    fn display_listing(&mut self, item: Listing, now: Instant) {
        let nav = &mut self.navigation;
        if let Some(fetched) = nav.current_fetched.replace(item.fetched)
            && self.path != item.path
            && now.duration_since(fetched) < LIFETIME
        {
            nav.save(Listing {
                path: mem::take(&mut self.path),
                entries: mem::take(&mut self.entries),
                offset: self.offset,
                fetched,
                bytes: 0,
            });
        }
        self.located = None;
        self.path = item.path;
        self.entries = item.entries;
        self.offset = item.offset.min(self.visible().len().saturating_sub(1));
        self.scrolling = 0.;
        self.error = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{Kind, Update};

    fn browse(b: &mut Browser, request: &str, path: &str, count: usize) {
        b.start(Operation::List(request.into()));
        b.update(Update::Directory {
            path: path.into(),
            entries: (0..count)
                .map(|i| Entry {
                    name: format!("file-{i:06}"),
                    kind: Kind::File,
                    size: Some(4),
                })
                .collect(),
        });
    }

    #[test]
    fn queued_paths_keep_their_intent_and_cancellation_prevents_late_location() {
        let mut b = Browser::default();
        browse(&mut b, ".", "/work", 1);
        b.start(Operation::List("/other".into()));
        b.queue_jump("/data".into());
        b.queue_reveal("/work/file".into());
        assert!(matches!(b.take_jump(), Some(Operation::Reveal(path)) if path == "/work/file"));
        b.update(Update::Cancelled);
        b.start(Operation::Reveal("/work/file".into()));
        assert!(b.reading() && b.progress.is_none());
        b.queue_reveal("/work/file".into());
        assert!(b.take_jump().is_none());
        b.queue_jump("/".into());
        assert!(matches!(b.take_jump(), Some(Operation::List(path)) if path == "/"));
        b.queue_reveal("/elsewhere".into());
        b.cancel();
        assert!(b.take_jump().is_none());
        b.update(Update::Located {
            path: "/other".into(),
            name: "file".into(),
            entries: vec![Entry {
                name: "file".into(),
                kind: Kind::File,
                size: None,
            }],
        });
        assert!(b.located.is_none() && !b.locked() && !b.error);
        assert_eq!(b.path, "/work");
    }

    #[test]
    fn missing_target_preserves_the_previous_directory() {
        let mut b = Browser::default();
        browse(&mut b, ".", "/work", 1);
        b.start(Operation::Reveal("/other/lost".into()));
        b.update(Update::Located {
            path: "/other".into(),
            entries: vec![],
            name: "lost".into(),
        });
        assert!(b.error && b.located.is_none());
        assert_eq!(b.path, "/work");
        assert_eq!(b.entries.len(), 1);
    }

    #[test]
    fn cache_retains_position_and_snapshot_age_but_never_aliases_or_other_tabs() {
        let mut b = Browser::default();
        browse(&mut b, ".", "/work", 40);
        b.offset = 20;
        let fetched = b.navigation.current_fetched.unwrap();
        let original = b.entries.as_ptr();
        browse(&mut b, "/work/link", "/data", 2);
        assert!(b.restore("."));
        assert_eq!(b.path, "/work");
        assert_eq!(b.offset, 20);
        assert_eq!(b.entries.as_ptr(), original);
        assert!(!b.restore("/work/link"));
        assert!(!b.restore("/work/../data"));
        assert!(b.restore("/data"));
        assert!(!Browser::default().restore("/work"));
        assert!(!b.restore_at("/work", fetched + LIFETIME));
        assert_eq!(b.path, "/data");
    }

    #[test]
    fn typed_home_relative_and_trailing_slash_paths_recall_only_known_directories() {
        let mut b = Browser::default();
        browse(&mut b, ".", "/work", 1);
        browse(&mut b, "/work/project", "/work/project", 1);
        assert!(b.restore("/work/"));
        assert!(!b.restore("./project/../project"));
        assert!(b.restore("./project/"));
        assert_eq!(b.path, "/work/project");
        assert!(b.restore("."));
        assert_eq!(b.path, "/work");
    }

    #[test]
    fn cache_is_bounded_by_both_capacity_and_count() {
        let mut b = Browser::default();
        for i in 0..=16 {
            let path = format!("/dir{i}");
            browse(&mut b, &path, &path, 20);
        }
        assert_eq!(b.navigation.recent.len(), MAX_LISTINGS);
        assert!(!b.restore("/dir0"));
        for i in 0..=5 {
            let path = format!("/many{i}");
            browse(&mut b, &path, &path, 3000);
        }
        assert!(
            b.navigation
                .recent
                .iter()
                .map(|item| item.bytes)
                .sum::<usize>()
                <= MAX_BYTES
        );
        assert!(b.navigation.recent.len() < 5);
        browse(&mut b, "/big", "/big", 10000);
        browse(&mut b, "/small", "/small", 0);
        assert!(!b.restore("/big"));
        assert!(b.restore("/many5"));
        b.release_listings();
        assert!(b.entries.is_empty() && b.navigation.recent.is_empty());
        assert!(!b.restore("/small"));
    }

    #[test]
    fn uploads_refresh_and_cancel_never_resurrect_old_lists() {
        let mut b = Browser::default();
        browse(&mut b, ".", "/work", 1);
        browse(&mut b, "/data", "/data", 2);
        b.start(Operation::Upload {
            local: "sample.txt".into(),
            remote: "/data/sample.txt".into(),
        });
        assert!(!b.reading() && b.parent_path().is_none());
        b.update(Update::Finished(2));
        browse(&mut b, "/data", "/data", 3);
        assert!(!b.restore("."));
        b.start(Operation::List("/".into()));
        b.cancel();
        b.update(Update::Directory {
            path: "/".into(),
            entries: vec![],
        });
        assert_eq!(b.path, "/data");
        assert_eq!(b.entries.len(), 3);
        b.invalidate_listings();
        browse(&mut b, "/other", "/other", 1);
        assert!(!b.restore("/data"));
    }
}
