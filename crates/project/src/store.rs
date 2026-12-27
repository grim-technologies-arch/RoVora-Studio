//! Local history in SQLite.

use std::path::{Path, PathBuf};

use rovora_contracts::{Provider, StudioTarget};
use rovora_design::{Op, Snapshot};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

pub struct Store {
    db: Connection,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: i64,
    pub project: String,
    pub provider: Provider,
    pub native_id: Option<String>,
    pub title: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub updated: i64,
}

/// One applied change, with what is needed to undo it.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkpoint {
    pub id: i64,
    pub screen: String,
    pub label: String,
    pub ops: Vec<Op>,
    pub base_before: Option<Snapshot>,
    pub created: i64,
    pub undone: bool,
}

type Result<T> = std::result::Result<T, String>;

fn sql(e: rusqlite::Error) -> String {
    format!("RoVora's history database reported an error: {e}")
}
fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}
fn decode<T: DeserializeOwned>(text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// Unpublished places all have id 0, so their name is part of the key.
fn place(target: &StudioTarget) -> String {
    format!("{}:{}:{}", target.game_id, target.place_id, target.place_name)
}

const MIGRATIONS: &[&str] = &["
    CREATE TABLE projects (path TEXT PRIMARY KEY, name TEXT NOT NULL, opened INTEGER NOT NULL);
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE sessions (
        id INTEGER PRIMARY KEY, project TEXT NOT NULL, provider TEXT NOT NULL, native_id TEXT, title TEXT NOT NULL,
        model TEXT, effort TEXT, updated INTEGER NOT NULL
    );
    CREATE TABLE items (session INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, seq INTEGER NOT NULL, json TEXT NOT NULL, PRIMARY KEY (session, seq));
    CREATE TABLE installs (project TEXT NOT NULL, place TEXT NOT NULL, screen TEXT NOT NULL, base TEXT NOT NULL, PRIMARY KEY (project, place, screen));
    CREATE TABLE checkpoints (
        id INTEGER PRIMARY KEY, project TEXT NOT NULL, place TEXT NOT NULL, screen TEXT NOT NULL, label TEXT NOT NULL,
        ops TEXT NOT NULL, base_before TEXT NOT NULL, created INTEGER NOT NULL, undone INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE runs (id INTEGER PRIMARY KEY, project TEXT NOT NULL, screen TEXT NOT NULL, kind TEXT NOT NULL, summary TEXT NOT NULL, json TEXT NOT NULL, created INTEGER NOT NULL);
"];

impl Store {
    /// `ROVORA_DATA` points tests and portable installs at another folder.
    pub fn default_path() -> PathBuf {
        if let Some(folder) = std::env::var_os("ROVORA_DATA") {
            return PathBuf::from(folder).join("history.db");
        }
        let base = if cfg!(windows) { std::env::var_os("LOCALAPPDATA").map(PathBuf::from) } else { std::env::home_dir().map(|h| h.join("Library/Application Support")) };
        base.unwrap_or_else(std::env::temp_dir).join("RoVora Studio").join("history.db")
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        Self::prepare(Connection::open(path).map_err(sql)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory().map_err(sql)?)
    }

    fn prepare(mut db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 4000;").map_err(sql)?;
        let version: usize = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).map_err(sql)? as usize;
        if version > MIGRATIONS.len() {
            return Err("This history was created by a newer RoVora Studio. Update the app to open it.".into());
        }
        for (i, step) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = db.transaction().map_err(sql)?;
            tx.execute_batch(step).and_then(|()| tx.pragma_update(None, "user_version", i as i64 + 1)).map_err(sql)?;
            tx.commit().map_err(sql)?;
        }
        Ok(Self { db })
    }

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let text: Option<String> = self.db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional().ok()?;
        serde_json::from_str(&text?).ok()
    }

    pub fn set_setting(&self, key: &str, value: &impl Serialize) -> Result<()> {
        self.db.execute("INSERT INTO settings VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", params![key, encode(value)?]).map(drop).map_err(sql)
    }

    pub fn open_project(&self, path: &str, name: &str) -> Result<()> {
        self.db
            .execute("INSERT INTO projects VALUES (?1, ?2, unixepoch()) ON CONFLICT(path) DO UPDATE SET opened = unixepoch()", [path, name])
            .map(drop)
            .map_err(sql)
    }

    /// (path, name), most recent first.
    pub fn projects(&self) -> Result<Vec<(String, String)>> {
        let mut q = self.db.prepare("SELECT path, name FROM projects ORDER BY opened DESC, rowid DESC LIMIT 30").map_err(sql)?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).and_then(Iterator::collect).map_err(sql)
    }

    pub fn forget_project(&self, path: &str) -> Result<()> {
        self.db.execute("DELETE FROM projects WHERE path = ?1", [path]).map(drop).map_err(sql)
    }

    pub fn create_session(&self, project: &str, provider: Provider, title: &str) -> Result<i64> {
        self.db
            .execute("INSERT INTO sessions (project, provider, title, updated) VALUES (?1, ?2, ?3, unixepoch())", [project, provider.key(), title])
            .map_err(sql)?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn update_session(&self, s: &Session) -> Result<()> {
        self.db
            .execute(
                "UPDATE sessions SET native_id = ?2, title = ?3, model = ?4, effort = ?5, provider = ?6, updated = unixepoch() WHERE id = ?1",
                params![s.id, s.native_id, s.title, s.model, s.effort, s.provider.key()],
            )
            .map(drop)
            .map_err(sql)
    }

    pub fn sessions(&self, project: &str) -> Result<Vec<Session>> {
        let mut q = self
            .db
            .prepare("SELECT id, project, provider, native_id, title, model, effort, updated FROM sessions WHERE project = ?1 ORDER BY updated DESC, id DESC LIMIT 200")
            .map_err(sql)?;
        q.query_map([project], |r| {
            Ok(Session {
                id: r.get(0)?, project: r.get(1)?, provider: Provider::from_key(&r.get::<_, String>(2)?).unwrap_or(Provider::Codex),
                native_id: r.get(3)?, title: r.get(4)?, model: r.get(5)?, effort: r.get(6)?, updated: r.get(7)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(sql)
    }

    pub fn delete_session(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM sessions WHERE id = ?1", [id]).map(drop).map_err(sql)
    }

    /// Writes the rows that changed and drops the ones past `count`.
    pub fn save_rows<T: Serialize>(&mut self, session: i64, changed: &[(usize, &T)], count: usize) -> Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        tx.execute("DELETE FROM items WHERE session = ?1 AND seq >= ?2", params![session, count as i64]).map_err(sql)?;
        {
            let mut put = tx.prepare("INSERT INTO items VALUES (?1, ?2, ?3) ON CONFLICT(session, seq) DO UPDATE SET json = ?3").map_err(sql)?;
            for (n, item) in changed {
                put.execute(params![session, *n as i64, encode(item)?]).map_err(sql)?;
            }
        }
        tx.commit().map_err(sql)
    }

    /// How many rows a session has, when they are numbered without gaps.
    pub fn rows(&self, session: i64) -> Result<usize> {
        let (count, last): (i64, i64) = self.db.query_row("SELECT count(*), coalesce(max(seq), -1) FROM items WHERE session = ?1", [session], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        if count == last + 1 { Ok(count as usize) } else { Err("Some rows are missing".into()) }
    }

    pub fn items<T: DeserializeOwned>(&self, session: i64) -> Result<Vec<T>> {
        let mut q = self.db.prepare("SELECT json FROM items WHERE session = ?1 ORDER BY seq").map_err(sql)?;
        let rows: Vec<String> = q.query_map([session], |r| r.get(0)).and_then(Iterator::collect).map_err(sql)?;
        Ok(rows.iter().filter_map(|t| serde_json::from_str(t).ok()).collect())
    }

    pub fn base(&self, project: &str, target: &StudioTarget, screen: &str) -> Result<Option<Snapshot>> {
        self.db
            .query_row("SELECT base FROM installs WHERE project = ?1 AND place = ?2 AND screen = ?3", [project, &place(target), screen], |r| decode(&r.get::<_, String>(0)?))
            .optional()
            .map_err(sql)
    }

    /// Records an applied change and the new base together, or neither.
    pub fn record(&mut self, project: &str, target: &StudioTarget, label: &str, ops: &[Op], before: Option<&Snapshot>, after: &Snapshot) -> Result<i64> {
        let tx = self.db.transaction().map_err(sql)?;
        let screen = &after.screen_id;
        tx.execute(
            "INSERT INTO checkpoints (project, place, screen, label, ops, base_before, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6, unixepoch())",
            params![project, place(target), screen, label, encode(&ops)?, encode(&before)?],
        ).map_err(sql)?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO installs VALUES (?1, ?2, ?3, ?4) ON CONFLICT(project, place, screen) DO UPDATE SET base = ?4",
            params![project, place(target), screen, encode(after)?],
        ).map_err(sql)?;
        tx.commit().map_err(sql)?;
        Ok(id)
    }

    pub fn checkpoints(&self, project: &str, target: &StudioTarget) -> Result<Vec<Checkpoint>> {
        let mut q = self
            .db
            .prepare("SELECT id, screen, label, ops, base_before, created, undone FROM checkpoints WHERE project = ?1 AND place = ?2 ORDER BY id DESC LIMIT 100")
            .map_err(sql)?;
        q.query_map([project, &place(target)], |r| {
            Ok(Checkpoint {
                id: r.get(0)?, screen: r.get(1)?, label: r.get(2)?, ops: decode(&r.get::<_, String>(3)?)?,
                base_before: decode(&r.get::<_, String>(4)?)?, created: r.get(5)?, undone: r.get(6)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(sql)
    }

    /// Marks a change undone and restores the base from before it.
    pub fn mark_undone(&mut self, project: &str, target: &StudioTarget, point: &Checkpoint) -> Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        tx.execute("UPDATE checkpoints SET undone = 1 WHERE id = ?1", [point.id]).map_err(sql)?;
        let key = params![project, place(target), point.screen];
        match &point.base_before {
            Some(base) => tx.execute(
                "UPDATE installs SET base = ?4 WHERE project = ?1 AND place = ?2 AND screen = ?3",
                params![project, place(target), point.screen, encode(base)?],
            ),
            None => tx.execute("DELETE FROM installs WHERE project = ?1 AND place = ?2 AND screen = ?3", key),
        }.map_err(sql)?;
        tx.commit().map_err(sql)
    }

    pub fn add_run(&self, project: &str, screen: &str, kind: &str, summary: &str, detail: &impl Serialize) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO runs (project, screen, kind, summary, json, created) VALUES (?1, ?2, ?3, ?4, ?5, unixepoch())",
                params![project, screen, kind, summary, encode(detail)?],
            )
            .map(drop)
            .map_err(sql)
    }

    /// (screen, kind, summary, unix time), newest first.
    pub fn runs(&self, project: &str) -> Result<Vec<(String, String, String, i64)>> {
        let mut q = self.db.prepare("SELECT screen, kind, summary, created FROM runs WHERE project = ?1 ORDER BY id DESC LIMIT 100").map_err(sql)?;
        q.query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).and_then(Iterator::collect).map_err(sql)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_round_trips_and_undo_restores_the_old_base() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x/history.db");
        let mut s = Store::open(&path).unwrap();
        let id = s.create_session("p", Provider::Claude, "Hi").unwrap();
        s.save_rows(id, &[(0, &"a"), (1, &"x"), (2, &"y")], 3).unwrap();
        // Only the changed row is written, and rows past the end go.
        s.save_rows(id, &[(1, &"b")], 2).unwrap();
        assert_eq!(s.rows(id), Ok(2));
        s.set_setting("glass", &0.7).unwrap();
        let t = StudioTarget { studio_id: "1".into(), studio_name: "n".into(), place_id: 0, game_id: 0, place_name: "Test".into() };
        let snap = |n: &str| Snapshot { screen_id: "shop".into(), instances: [(n.to_string(), rovora_design::compiler::Instance { class: "Frame".into(), name: n.into(), parent: None, props: Default::default() })].into() };
        s.record("p", &t, "one", &[], None, &snap("one")).unwrap();
        s.record("p", &t, "two", &[], Some(&snap("one")), &snap("two")).unwrap();
        drop(s);
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.items::<String>(id).unwrap(), ["a", "b"]);
        assert_eq!(s.setting::<f64>("glass"), Some(0.7));
        let points = s.checkpoints("p", &t).unwrap();
        s.mark_undone("p", &t, &points[0]).unwrap();
        assert_eq!(s.base("p", &t, "shop").unwrap(), Some(snap("one")));
        s.mark_undone("p", &t, &points[1]).unwrap();
        assert_eq!(s.base("p", &t, "shop").unwrap(), None);
        let other = StudioTarget { place_name: "Other".into(), ..t };
        assert!(s.checkpoints("p", &other).unwrap().is_empty());
        s.delete_session(id).unwrap();
        assert!(s.items::<String>(id).unwrap().is_empty());
    }
}
