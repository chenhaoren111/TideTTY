//! Local metadata only. Secrets never enter the schema.
use crate::{
    protocol::{Profile, Recent, SavedHost},
    settings::{FontChoice, Settings, Theme},
};
use rusqlite::{Connection, OptionalExtension, Result, params};
#[cfg(not(all(test, feature = "ui-tests")))]
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
};

pub struct Store(Connection);
#[path = "forward_store.rs"]
mod forward_store;
impl Store {
    #[cfg(all(test, feature = "ui-tests"))]
    pub fn open() -> std::result::Result<Self, String> {
        Connection::open_in_memory()
            .and_then(Self::init)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(all(test, feature = "ui-tests")))]
    pub fn open() -> std::result::Result<Self, String> {
        let dir = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("无主目录")?)
            .join("Library/Application Support/TideTTY");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|_| "无法创建数据目录")?;
        let path = dir.join("connections.sqlite3");
        if path.is_symlink() || dir.is_symlink() {
            return Err("拒绝使用符号链接存储".into());
        }
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(|_| "无法创建主机数据库")?;
        Connection::open(path)
            .and_then(Self::init)
            .map_err(|_| "无法读取主机数据库".into())
    }
    fn init(mut db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_millis(40))?;
        // Serialize schema inspection and migration across newly opened windows.
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("
        CREATE TABLE IF NOT EXISTS trust(host TEXT,port INTEGER,fingerprint TEXT NOT NULL, PRIMARY KEY(host,port));
        CREATE TABLE IF NOT EXISTS recent(id INTEGER PRIMARY KEY AUTOINCREMENT,host TEXT,port INTEGER,user TEXT,keyfile TEXT, UNIQUE(host,port,user));
        CREATE TABLE IF NOT EXISTS saved_hosts(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            host TEXT NOT NULL,
            port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
            user TEXT NOT NULL,
            keyfile TEXT
        );
        CREATE TABLE IF NOT EXISTS forward_rules(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            host TEXT NOT NULL, port INTEGER NOT NULL, user TEXT NOT NULL,
            mode TEXT NOT NULL, listen INTEGER NOT NULL CHECK(listen BETWEEN 1 AND 65535),
            target_host TEXT NOT NULL, target_port INTEGER NOT NULL CHECK(target_port BETWEEN 0 AND 65535),
            UNIQUE(host,port,user,mode,listen,target_host,target_port)
        );
        CREATE TABLE IF NOT EXISTS settings(
            id INTEGER PRIMARY KEY CHECK(id=1),
            motion INTEGER NOT NULL,
            start_hosts INTEGER NOT NULL,
            show_recent INTEGER NOT NULL,
            sidebar INTEGER NOT NULL,
            theme INTEGER NOT NULL,
            font INTEGER NOT NULL,
            size INTEGER NOT NULL,
            copy_on_select INTEGER NOT NULL DEFAULT 1,
            right_click_paste INTEGER NOT NULL DEFAULT 1
        );")?;
        // Pre-0.1.7 history has no bookmark link. Resolve it by account at read time.
        if !tx.column_exists(None, "recent", "saved_id")? {
            tx.execute("ALTER TABLE recent ADD COLUMN saved_id INTEGER", [])?;
        }
        for column in ["copy_on_select", "right_click_paste"] {
            if !tx.column_exists(None, "settings", column)? {
                tx.execute(
                    &format!("ALTER TABLE settings ADD COLUMN {column} INTEGER NOT NULL DEFAULT 1"),
                    [],
                )?;
            }
        }
        tx.commit()?;
        Ok(Self(db))
    }
    pub fn settings(&self) -> Result<Settings> {
        let defaults = Settings::default();
        let saved = self
            .0
            .query_row(
                "SELECT motion,start_hosts,show_recent,sidebar,theme,font,size,
                    copy_on_select,right_click_paste FROM settings WHERE id=1",
                [],
                |row| {
                    // A malformed value or a newer version's option must not discard
                    // unrelated preferences that this build still understands.
                    let flag = |i: usize, default| match row.get::<_, u8>(i) {
                        Ok(0) => false,
                        Ok(1) => true,
                        _ => default,
                    };
                    let theme = row.get::<_, u8>(4).ok();
                    let font = row.get::<_, u8>(5).ok();
                    Ok(Settings {
                        motion: flag(0, defaults.motion),
                        start_hosts: flag(1, defaults.start_hosts),
                        show_recent: flag(2, defaults.show_recent),
                        sidebar: flag(3, defaults.sidebar),
                        copy_on_select: flag(7, defaults.copy_on_select),
                        right_click_paste: flag(8, defaults.right_click_paste),
                        theme: Theme::ALL
                            .into_iter()
                            .find(|t| Some(*t as u8) == theme)
                            .unwrap_or(defaults.theme),
                        font: FontChoice::ALL
                            .into_iter()
                            .find(|f| Some(*f as u8) == font)
                            .unwrap_or(defaults.font),
                        size: row
                            .get::<_, u8>(6)
                            .ok()
                            .filter(|size| (Settings::MIN_SIZE..=Settings::MAX_SIZE).contains(size))
                            .unwrap_or(defaults.size),
                    })
                },
            )
            .optional()?;
        Ok(saved.unwrap_or(defaults))
    }

    pub fn save_settings(&self, settings: Settings) -> Result<()> {
        // A single SQLite statement publishes the whole snapshot atomically.
        self.0.execute(
            "INSERT INTO settings(id,motion,start_hosts,show_recent,sidebar,theme,font,size,
                                  copy_on_select,right_click_paste)
             VALUES(1,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET motion=excluded.motion, start_hosts=excluded.start_hosts,
             show_recent=excluded.show_recent, sidebar=excluded.sidebar, theme=excluded.theme,
             font=excluded.font, size=excluded.size,
             copy_on_select=excluded.copy_on_select, right_click_paste=excluded.right_click_paste",
            params![
                settings.motion,
                settings.start_hosts,
                settings.show_recent,
                settings.sidebar,
                settings.theme as u8,
                settings.font as u8,
                settings.size.clamp(Settings::MIN_SIZE, Settings::MAX_SIZE),
                settings.copy_on_select,
                settings.right_click_paste,
            ],
        )?;
        Ok(())
    }

    pub fn hosts(&self) -> Result<Vec<SavedHost>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,name,host,port,user,keyfile FROM saved_hosts ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok(SavedHost {
                id: r.get(0)?,
                name: r.get(1)?,
                profile: Profile {
                    host: r.get(2)?,
                    port: r.get(3)?,
                    user: r.get(4)?,
                    key_file: r.get(5)?,
                },
            })
        })?;
        rows.collect()
    }
    // A manual connection can reuse a matching title without
    // letting a bookmark change the address, account, port or authentication.
    pub fn alias(&self, p: &Profile) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT name FROM saved_hosts WHERE host=?1 AND port=?2 AND user=?3
             AND name<>?4 AND trim(name)<>'' ORDER BY (keyfile IS ?5) DESC, id DESC LIMIT 1",
                params![p.host, p.port, p.user, p.address(), p.key_file],
                |r| r.get(0),
            )
            .optional()
    }
    /// A NULL keyfile selects password authentication. The password itself is never stored.
    pub fn save_host(&self, id: Option<i64>, name: &str, p: &Profile) -> Result<i64> {
        let name = name.trim();
        if name.chars().any(char::is_control) {
            return Err(rusqlite::Error::ToSqlConversionFailure(
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "主机名称含控制字符").into(),
            ));
        }
        let name = if name.is_empty() {
            p.address()
        } else {
            name.to_owned()
        };
        // Never upsert an edit. Another window may already have deleted this id.
        if let Some(id) = id {
            let changed = self.0.execute(
                "UPDATE saved_hosts SET name=?,host=?,port=?,user=?,keyfile=? WHERE id=?",
                params![name, p.host, p.port, p.user, p.key_file, id],
            )?;
            if changed == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(id)
        } else {
            self.0.execute(
                "INSERT INTO saved_hosts(name,host,port,user,keyfile) VALUES(?,?,?,?,?)",
                params![name, p.host, p.port, p.user, p.key_file],
            )?;
            Ok(self.0.last_insert_rowid())
        }
    }
    pub fn remove_host(&self, id: i64) -> Result<()> {
        if self.0.execute("DELETE FROM saved_hosts WHERE id=?", [id])? == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    }
    pub fn pin(&self, p: &Profile) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT fingerprint FROM trust WHERE host=? AND port=?",
                params![p.host, p.port],
                |r| r.get(0),
            )
            .optional()
    }
    pub fn trust(&self, p: &Profile, fp: &str) -> Result<()> {
        // Two windows can both be showing the same first-use prompt. Only an
        // identical pin is a no-op. A different pin still violates the primary key.
        self.0.execute(
            "INSERT INTO trust(host,port,fingerprint)
             SELECT ?1,?2,?3 WHERE NOT EXISTS (
                 SELECT 1 FROM trust WHERE host=?1 AND port=?2 AND fingerprint=?3
             )",
            params![p.host, p.port, fp],
        )?;
        Ok(())
    }
    pub fn remember(&self, p: &Profile, title: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO recent(host,port,user,keyfile,saved_id)
             VALUES(?1,?2,?3,?4,(SELECT id FROM saved_hosts WHERE host=?1 AND port=?2
               AND user=?3 AND name=?5 ORDER BY (keyfile IS ?4) DESC, id DESC LIMIT 1))",
            params![p.host, p.port, p.user, p.key_file, title],
        )?;
        tx.execute(
            "DELETE FROM recent WHERE id NOT IN (SELECT id FROM recent ORDER BY id DESC LIMIT 5)",
            [],
        )?;
        tx.commit()
    }
    pub fn recent(&self) -> Result<Vec<Recent>> {
        let mut stmt = self.0.prepare(
            "SELECT r.host,r.port,r.user,r.keyfile,h.name FROM recent r
             LEFT JOIN saved_hosts h ON h.id=r.saved_id AND h.host=r.host AND h.port=r.port AND h.user=r.user
             ORDER BY r.id DESC LIMIT 5")?;
        let rows = stmt.query_map([], |r| {
            let profile = Profile {
                host: r.get(0)?,
                port: r.get(1)?,
                user: r.get(2)?,
                key_file: r.get(3)?,
            };
            let saved: Option<String> = r.get(4)?;
            let name = match saved {
                Some(name) if name != profile.address() && !name.trim().is_empty() => name,
                _ => self
                    .alias(&profile)?
                    .unwrap_or_else(|| profile.host.clone()),
            };
            Ok(Recent { profile, name })
        })?;
        rows.collect()
    }
    pub fn forget(&self, p: &Profile) -> Result<()> {
        self.0.execute(
            "DELETE FROM recent WHERE host=? AND port=? AND user=?",
            params![p.host, p.port, p.user],
        )?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_shared_by_windows_and_survive_restart() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("connections.sqlite3");
        let one = Store::init(Connection::open(&path)?)?;
        let two = Store::init(Connection::open(&path)?)?;
        assert_eq!(one.settings()?, Settings::default());
        let mut custom = Settings {
            motion: false,
            start_hosts: true,
            show_recent: false,
            sidebar: false,
            copy_on_select: false,
            right_click_paste: true,
            theme: Theme::Graphite,
            font: FontChoice::JetBrainsNerd,
            size: Settings::MIN_SIZE,
        };
        one.save_settings(custom)?;
        assert_eq!(two.settings()?, custom);
        custom.theme = Theme::Daylight;
        custom.copy_on_select = true;
        custom.right_click_paste = false;
        custom.font = FontChoice::SFMono;
        custom.size = Settings::MAX_SIZE;
        two.save_settings(custom)?;
        assert_eq!(one.settings()?, custom);
        drop((one, two));
        let reopened = Store::init(Connection::open(path)?)?;
        assert_eq!(reopened.settings()?, custom);
        reopened.save_settings(Settings::default())?;
        assert_eq!(reopened.settings()?, Settings::default());
        Ok(())
    }

    #[test]
    fn old_settings_gain_mouse_preferences_without_losing_existing_choices() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE settings(id INTEGER PRIMARY KEY, motion INTEGER NOT NULL,
                start_hosts INTEGER NOT NULL, show_recent INTEGER NOT NULL, sidebar INTEGER NOT NULL,
                theme INTEGER NOT NULL, font INTEGER NOT NULL, size INTEGER NOT NULL);
             INSERT INTO settings VALUES(1,0,1,0,1,2,1,19);",
        )?;
        let store = Store::init(db)?;
        let mut expected = Settings {
            motion: false,
            start_hosts: true,
            show_recent: false,
            sidebar: true,
            theme: Theme::Daylight,
            font: FontChoice::Monaco,
            size: 19,
            copy_on_select: true,
            right_click_paste: true,
        };
        assert_eq!(store.settings()?, expected);
        expected.right_click_paste = false;
        expected.copy_on_select = false;
        store.save_settings(expected)?;
        let reopened = Store::init(store.0)?;
        assert_eq!(reopened.settings()?, expected);
        Ok(())
    }

    #[test]
    fn invalid_settings_recover_individually() -> Result<()> {
        let db = Store::init(Connection::open_in_memory()?)?;
        db.0.execute(
            "INSERT INTO settings VALUES(1,0,1,'broken',-1,99,512,25,-1,0)",
            [],
        )?;
        assert_eq!(
            db.settings()?,
            Settings {
                motion: false,
                start_hosts: true,
                right_click_paste: false,
                ..Settings::default()
            }
        );
        db.save_settings(Settings {
            size: 0,
            ..Settings::default()
        })?;
        assert_eq!(db.settings()?.size, Settings::MIN_SIZE);
        Ok(())
    }

    #[test]
    fn recent_uses_selected_alias_tracks_rename_and_preserves_the_profile() -> Result<()> {
        let db = Store::init(Connection::open_in_memory()?)?;
        let p = Profile::parse("login.example", "2222", "guest", "").unwrap();
        db.remember(&p, "")?;
        assert_eq!(db.recent()?[0].name, p.host);
        let id = db.save_host(None, "qa", &p)?;
        assert_eq!(db.recent()?[0].name, "qa");
        db.save_host(None, "备用", &p)?;
        db.remember(&p, "qa")?;
        assert_eq!(db.recent()?[0].name, "qa");
        db.save_host(Some(id), "主集群", &p)?;
        assert_eq!(db.recent()?[0].name, "主集群");
        db.save_host(
            Some(id),
            "另一台",
            &Profile {
                port: 22,
                ..p.clone()
            },
        )?;
        assert_eq!(
            db.recent()?[0],
            Recent {
                profile: p,
                name: "备用".into()
            }
        );
        Ok(())
    }

    #[test]
    fn recent_alias_is_scoped_to_account_and_prefers_matching_auth() -> Result<()> {
        let db = Store::init(Connection::open_in_memory()?)?;
        let p = Profile::parse("server.example", "22", "guest", "").unwrap();
        db.save_host(None, "", &p)?;
        assert_eq!(db.alias(&p)?, None);
        db.save_host(None, "dev", &p)?;
        let keyed = Profile {
            key_file: Some("~/key".into()),
            ..p.clone()
        };
        db.save_host(None, "备用入口", &keyed)?;
        assert_eq!(db.alias(&p)?.as_deref(), Some("dev"));
        assert_eq!(db.alias(&keyed)?.as_deref(), Some("备用入口"));
        for other in [
            Profile {
                port: 2200,
                ..p.clone()
            },
            Profile {
                user: "admin".into(),
                ..p.clone()
            },
            Profile {
                host: "another.example".into(),
                ..p.clone()
            },
        ] {
            assert_eq!(db.alias(&other)?, None);
        }
        Ok(())
    }

    #[test]
    fn upgrade_preserves_history_and_pins_without_creating_bookmarks() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE trust(host TEXT,port INTEGER,fingerprint TEXT NOT NULL,PRIMARY KEY(host,port));
             CREATE TABLE recent(id INTEGER PRIMARY KEY AUTOINCREMENT,host TEXT,port INTEGER,user TEXT,keyfile TEXT,UNIQUE(host,port,user));
             INSERT INTO trust VALUES('cluster.example',22,'key1');
             INSERT INTO recent(host,port,user,keyfile) VALUES('cluster.example',22,'guest','~/key');",
        )?;
        let db = Store::init(db)?;
        assert_eq!(db.settings()?, Settings::default());
        let p = Profile::parse("cluster.example", "22", "guest", "~/key").unwrap();
        assert_eq!(db.pin(&p)?.as_deref(), Some("key1"));
        assert_eq!(db.recent()?[0].profile, p);
        assert!(db.hosts()?.is_empty());
        let id = db.save_host(None, "  集群  ", &p)?;
        let db = Store::init(db.0)?;
        assert_eq!(
            db.hosts()?,
            [SavedHost {
                id,
                name: "集群".into(),
                profile: p.clone()
            }]
        );
        db.remove_host(id)?;
        assert_eq!(db.pin(&p)?.as_deref(), Some("key1"));
        assert_eq!(db.recent()?[0].profile, p);
        Ok(())
    }

    #[test]
    fn bookmarks_are_independent_of_aliases_accounts_and_recent_limit() -> Result<()> {
        let db = Store::init(Connection::open_in_memory()?)?;
        let p = Profile::parse("cluster.example", "22", "guest", "").unwrap();
        let id = db.save_host(None, "   ", &p)?;
        db.save_host(None, "日志", &p)?;
        for i in 0..7 {
            let other = Profile {
                user: format!("guest{i}"),
                ..p.clone()
            };
            db.save_host(None, "集群", &other)?;
            db.remember(&other, "")?;
        }
        assert_eq!(db.recent()?.len(), 5);
        let saved = db.hosts()?;
        assert_eq!(saved.len(), 9);
        assert_eq!(saved.last().unwrap().name, p.address());
        assert_eq!(saved[7].name, "日志");
        let key = Profile::parse("[::1]", "2222", "test", "~/id").unwrap();
        assert_eq!(db.save_host(Some(id), "测试", &key)?, id);
        assert_eq!(db.hosts()?.last().unwrap().profile, key);
        db.save_host(Some(id), "密码", &p)?;
        assert_eq!(db.hosts()?.last().unwrap().profile, p);
        assert!(db.save_host(Some(id), "bad\nname", &key).is_err());
        assert_eq!(db.hosts()?.last().unwrap().name, "密码");
        Ok(())
    }

    #[test]
    fn windows_share_bookmarks_but_cannot_overwrite_deleted_ids_or_pins() -> Result<()> {
        let uri = "file:tidetty-hosts-test?mode=memory&cache=shared";
        let first = Store::init(Connection::open(uri)?)?;
        let second = Store::init(Connection::open(uri)?)?;
        let p = Profile::parse("cluster.example", "22", "guest", "").unwrap();
        let id = first.save_host(None, "原记录", &p)?;
        assert_eq!(second.hosts()?[0].id, id);
        second.remove_host(id)?;
        let next = second.save_host(None, "新记录", &p)?;
        assert_ne!(id, next);
        assert!(matches!(
            first.save_host(Some(id), "旧编辑", &p),
            Err(rusqlite::Error::QueryReturnedNoRows)
        ));
        assert!(first.remove_host(id).is_err());
        assert_eq!(first.hosts()?.len(), 1);
        assert_eq!(first.hosts()?[0].name, "新记录");
        first.trust(&p, "key1")?;
        second.trust(&p, "key1")?;
        assert!(second.trust(&p, "key2").is_err());
        assert_eq!(first.pin(&p)?.as_deref(), Some("key1"));
        Ok(())
    }

    #[test]
    fn pins_do_not_follow_history() {
        let db = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let p = Profile::parse("cluster.example", "22", "guest", "").unwrap();
        db.trust(&p, "key1").unwrap();
        db.remember(&p, "").unwrap();
        assert!(db.trust(&p, "key2").is_err());
        db.forget(&p).unwrap();
        assert!(db.recent().unwrap().is_empty());
        assert_eq!(db.pin(&p).unwrap().as_deref(), Some("key1"));
        let other = Profile { port: 2222, ..p };
        assert_eq!(db.pin(&other).unwrap(), None);
    }
}
