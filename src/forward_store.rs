//! Rules belong to a server account, while listeners belong to individual tabs.
//! A modified rule receives a new id, so another window cannot start a
//! different destination from the one shown in its stale sheet.
use super::*;
use crate::protocol::{ForwardKind, ForwardSpec};

impl Store {
    pub fn forwards(&self, p: &Profile) -> Result<Vec<(i64, ForwardSpec)>> {
        let mut stmt=self.0.prepare("SELECT id,mode,listen,target_host,target_port FROM forward_rules WHERE host=? AND port=? AND user=? ORDER BY id DESC")?;
        stmt.query_map(params![p.host, p.port, p.user], |row| {
            let kind = match row.get::<_, String>(1)?.as_str() {
                "local" => ForwardKind::Local,
                "remote" => ForwardKind::Remote,
                "socks5" => ForwardKind::Dynamic,
                "http" => ForwardKind::Http,
                _ => return Err(rusqlite::Error::InvalidQuery),
            };
            let spec = ForwardSpec::parse(
                kind,
                &row.get::<_, u16>(2)?.to_string(),
                &row.get::<_, String>(3)?,
                &row.get::<_, u16>(4)?.to_string(),
            )
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok((row.get(0)?, spec))
        })?
        .collect()
    }

    pub fn save_forward(&self, p: &Profile, old: Option<i64>, spec: &ForwardSpec) -> Result<i64> {
        let mode = match spec.kind {
            ForwardKind::Local => "local",
            ForwardKind::Remote => "remote",
            ForwardKind::Dynamic => "socks5",
            ForwardKind::Http => "http",
        };
        let tx = self.0.unchecked_transaction()?;
        if let Some(id) = old {
            self.remove_forward(p, id)?;
        }
        tx.execute("INSERT INTO forward_rules(host,port,user,mode,listen,target_host,target_port) VALUES(?,?,?,?,?,?,?)",
            params![p.host,p.port,p.user,mode,spec.port,spec.host,spec.target])?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn remove_forward(&self, p: &Profile, id: i64) -> Result<()> {
        if self.0.execute(
            "DELETE FROM forward_rules WHERE host=? AND port=? AND user=? AND id=?",
            params![p.host, p.port, p.user, id],
        )? != 1
        {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_rules_are_account_scoped_and_edits_are_atomic() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Store::init(Connection::open(&path)?)?;
        let p = Profile::parse("lab.example", "22", "guest", "").unwrap();
        let q = Profile::parse("lab.example", "22", "guest2", "").unwrap();
        let r = Profile::parse("lab.example", "2222", "guest", "").unwrap();
        let a = ForwardSpec::parse(ForwardKind::Local, "8901", "localhost", "8000").unwrap();
        let b = ForwardSpec::parse(ForwardKind::Dynamic, "1080", "", "").unwrap();
        let id = db.save_forward(&p, None, &a)?;
        let proxy = db.save_forward(&p, None, &b)?;
        assert!(db.forwards(&q)?.is_empty() && db.forwards(&r)?.is_empty());
        assert!(db.remove_forward(&q, id).is_err());
        assert!(db.save_forward(&p, Some(id), &b).is_err());
        drop(db);
        let db = Store::init(Connection::open(&path)?)?;
        assert_eq!(db.forwards(&p)?, [(proxy, b), (id, a.clone())]);
        db.remove_forward(&p, id)?;
        assert!(db.save_forward(&p, Some(id), &a).is_err());
        let replacement = db.save_forward(&p, Some(proxy), &a)?;
        assert_ne!(proxy, replacement);
        assert_eq!(db.forwards(&p)?, [(replacement, a)]);
        Ok(())
    }
}
