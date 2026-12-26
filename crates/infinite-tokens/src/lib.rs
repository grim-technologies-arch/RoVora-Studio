//! The Rust port of `tokens.ts`.

#![forbid(unsafe_code)]

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_IP_ENTRIES: usize = 500;
const MAX_SESSION_ENTRIES: usize = 500;

#[derive(Clone, Default, PartialEq, Eq)]
struct Counts {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Counts {
    fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.reasoning)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    fn to_json(&self) -> Value {
        serde_json::json!({
            "input": self.input as f64,
            "output": self.output as f64,
            "reasoning": self.reasoning as f64,
            "cacheRead": self.cache_read as f64,
            "cacheWrite": self.cache_write as f64,
            "total": self.total() as f64,
        })
    }

    fn add(&mut self, delta: &Counts) {
        self.input = self.input.saturating_add(delta.input);
        self.output = self.output.saturating_add(delta.output);
        self.reasoning = self.reasoning.saturating_add(delta.reasoning);
        self.cache_read = self.cache_read.saturating_add(delta.cache_read);
        self.cache_write = self.cache_write.saturating_add(delta.cache_write);
    }

    fn max_with(&self, next: &Counts) -> Counts {
        Counts {
            input: self.input.max(next.input),
            output: self.output.max(next.output),
            reasoning: self.reasoning.max(next.reasoning),
            cache_read: self.cache_read.max(next.cache_read),
            cache_write: self.cache_write.max(next.cache_write),
        }
    }

    fn delta_to(&self, next: &Counts) -> Counts {
        Counts {
            input: next.input.saturating_sub(self.input),
            output: next.output.saturating_sub(self.output),
            reasoning: next.reasoning.saturating_sub(self.reasoning),
            cache_read: next.cache_read.saturating_sub(self.cache_read),
            cache_write: next.cache_write.saturating_sub(self.cache_write),
        }
    }
}

#[derive(Clone, Default)]
struct IpEntry {
    counts: Counts,
    updated_at: u64,
}

#[derive(Clone, Default)]
struct StoreData {
    seeded_db: bool,
    all_time: Counts,
    by_ip: HashMap<String, IpEntry>,
    sessions: HashMap<String, Counts>,
    /// Last time each session was touched, used to prune `sessions` by recency. Kept beside
    /// `sessions` so the persisted JSON stays backward compatible with the count shape.
    session_seen: HashMap<String, u64>,
    /// Newest `time_updated` (ms) already folded into `all_time` from `opencode.db`. Absent
    /// sessions older than this were pruned after being counted and must not be added again.
    db_reconciled_at: u64,
}

struct TrackerSlot {
    state: Option<StoreData>,
    db_synced: bool,
    /// Set on every mutation and cleared only after a successful flush. Reading stats retries
    /// the flush while this is set, so a failed write is not quietly lost on exit.
    pending_flush: bool,
    /// Present when load found a corrupt/unreadable store that was quarantined; flushes refuse
    /// to overwrite the store until an explicit reset clears this.
    write_blocked: Option<String>,
    last_error: Option<String>,
    /// Bumped on every in-memory mutation so a flush that raced a newer mutation does not clear
    /// `pending_flush` for data it did not write.
    mutation_seq: u64,
}

impl TrackerSlot {
    fn new() -> Self {
        TrackerSlot {
            state: None,
            db_synced: false,
            pending_flush: false,
            write_blocked: None,
            last_error: None,
            mutation_seq: 0,
        }
    }
}

struct LoadResult {
    state: StoreData,
    blocked: Option<String>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TRACKERS: OnceLock<Mutex<HashMap<u64, TrackerSlot>>> = OnceLock::new();

fn trackers() -> &'static Mutex<HashMap<u64, TrackerSlot>> {
    TRACKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn to_count(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n
            .as_f64()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .map(|x| x.round() as u64)
            .unwrap_or(0),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .map(|x| x.round() as u64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn parse_raw_counts(raw: Option<&Value>) -> Counts {
    let Some(v) = raw.filter(|v| v.is_object()) else {
        return Counts::default();
    };
    let cache_read = v
        .get("cache")
        .and_then(|c| c.get("read"))
        .or_else(|| v.get("cacheRead"))
        .map(to_count)
        .unwrap_or(0);
    let cache_write = v
        .get("cache")
        .and_then(|c| c.get("write"))
        .or_else(|| v.get("cacheWrite"))
        .map(to_count)
        .unwrap_or(0);
    Counts {
        input: to_count(&v["input"]),
        output: to_count(&v["output"]),
        reasoning: to_count(&v["reasoning"]),
        cache_read,
        cache_write,
    }
}

fn parse_counts_value(v: Option<&Value>) -> Counts {
    let Some(obj) = v.filter(|x| x.is_object()) else {
        return Counts::default();
    };
    Counts {
        input: to_count(&obj["input"]),
        output: to_count(&obj["output"]),
        reasoning: to_count(&obj["reasoning"]),
        cache_read: to_count(&obj["cacheRead"]),
        cache_write: to_count(&obj["cacheWrite"]),
    }
}

pub fn empty_token_counts() -> Result<Value, String> {
    Ok(Counts::default().to_json())
}

pub fn normalize_token_counts(raw: Option<Value>) -> Result<Value, String> {
    Ok(parse_raw_counts(raw.as_ref()).to_json())
}

pub fn clone_token_counts(counts: Option<Value>) -> Result<Value, String> {
    Ok(parse_counts_value(counts.as_ref()).to_json())
}

pub fn delta_token_counts(prev: Option<Value>, next: Value) -> Result<Value, String> {
    let p = parse_counts_value(prev.as_ref());
    let n = parse_counts_value(Some(&next));
    Ok(p.delta_to(&n).to_json())
}

pub fn parse_sse_usage(block: String) -> Result<Value, String> {
    if !block.contains("session.usage.updated") {
        return Ok(Value::Null);
    }
    let mut data_lines = Vec::new();
    for line in block.split('\n') {
        let trimmed = line.trim_end_matches('\r');
        if let Some(rest) = trimmed.strip_prefix("data:") {
            data_lines.push(rest.trim_start());
        }
    }
    if data_lines.is_empty() {
        return Ok(Value::Null);
    }
    let raw = data_lines.join("\n");
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Ok(Value::Null);
    };
    if parsed["type"].as_str() != Some("session.usage.updated") {
        return Ok(Value::Null);
    }
    let Some(session_id) = parsed["data"]["sessionID"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(Value::Null);
    };
    let tokens = parse_raw_counts(parsed["data"].get("tokens"));
    Ok(serde_json::json!({
        "sessionID": session_id,
        "tokens": tokens.to_json(),
    }))
}

fn quarantine_store(path: &Path) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("infinite-tokens.json");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let backup = path.with_file_name(format!(
        "{name}.corrupt.{}.{nonce}",
        std::process::id()
    ));
    std::fs::rename(path, &backup)
        .map_err(|e| format!("could not quarantine {}: {e}", path.display()))?;
    Ok(backup)
}

fn load_store_from_file(path: &Path) -> LoadResult {
    let raw = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadResult {
                state: StoreData::default(),
                blocked: None,
            };
        }
        Err(e) => {
            return LoadResult {
                state: StoreData::default(),
                blocked: Some(format!(
                    "could not read token store {}: {e}; refusing to overwrite it until readable or explicitly reset",
                    path.display()
                )),
            };
        }
    };
    let parsed = std::str::from_utf8(&raw)
        .map_err(|e| format!("token store is not UTF-8: {e}"))
        .and_then(|text| serde_json::from_str::<Value>(text).map_err(|e| format!("token store is not valid JSON: {e}")))
        .and_then(|value| match value {
            Value::Object(map) => Ok(map),
            _ => Err("token store is not a JSON object".to_string()),
        });
    let raw = match parsed {
        Ok(map) => Value::Object(map),
        Err(e) => {
            let blocked = match quarantine_store(path) {
                Ok(backup) => format!(
                    "{} ({e}); moved to {}; refusing to overwrite until explicitly reset",
                    path.display(),
                    backup.display()
                ),
                Err(q) => format!(
                    "{} ({e}); quarantine failed: {q}; refusing to overwrite until explicitly reset",
                    path.display()
                ),
            };
            return LoadResult {
                state: StoreData::default(),
                blocked: Some(blocked),
            };
        }
    };
    let mut by_ip = HashMap::new();
    if let Some(map) = raw["byIp"].as_object() {
        for (ip, entry) in map {
            if ip.is_empty() || !entry.is_object() {
                continue;
            }
            let counts = parse_counts_value(Some(entry));
            let updated_at = entry["updatedAt"]
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .map(|x| x as u64)
                .unwrap_or(0);
            by_ip.insert(ip.clone(), IpEntry { counts, updated_at });
        }
    }
    let mut sessions = HashMap::new();
    let mut session_seen = HashMap::new();
    if let Some(map) = raw["sessions"].as_object() {
        for (id, entry) in map {
            if id.is_empty() || !entry.is_object() {
                continue;
            }
            let seen = entry["updatedAt"]
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .map(|x| x as u64)
                .unwrap_or(0);
            sessions.insert(id.clone(), parse_counts_value(Some(entry)));
            session_seen.insert(id.clone(), seen);
        }
    }
    let db_reconciled_at = raw["dbReconciledAt"]
        .as_f64()
        .filter(|x| x.is_finite() && *x >= 0.0)
        .map(|x| x as u64)
        .unwrap_or(0);
    let mut state = StoreData {
        seeded_db: raw["seededDb"].as_bool() == Some(true),
        all_time: parse_counts_value(raw.get("allTime")),
        by_ip,
        sessions,
        session_seen,
        db_reconciled_at,
    };
    prune_ip_entries(&mut state.by_ip, "");
    prune_sessions(&mut state, "");
    LoadResult {
        state,
        blocked: None,
    }
}

fn ensure_loaded<'a>(slot: &'a mut TrackerSlot, store_file: &str) -> &'a mut StoreData {
    if slot.state.is_none() {
        let loaded = load_store_from_file(Path::new(store_file));
        slot.state = Some(loaded.state);
        if loaded.blocked.is_some() && slot.write_blocked.is_none() {
            slot.write_blocked = loaded.blocked;
        }
    }
    slot.state.as_mut().unwrap()
}

fn prune_ip_entries(by_ip: &mut HashMap<String, IpEntry>, keep_ip: &str) {
    if by_ip.len() <= MAX_IP_ENTRIES {
        return;
    }
    let mut removable: Vec<(String, u64)> = by_ip
        .iter()
        .filter(|(k, _)| k.as_str() != keep_ip)
        .map(|(k, v)| (k.clone(), v.updated_at))
        .collect();
    removable.sort_by_key(|(_, ts)| *ts);
    let excess = by_ip.len().saturating_sub(MAX_IP_ENTRIES);
    for (k, _) in removable.into_iter().take(excess) {
        by_ip.remove(&k);
    }
}

fn prune_sessions(store: &mut StoreData, keep_id: &str) {
    if store.sessions.len() <= MAX_SESSION_ENTRIES {
        return;
    }
    let mut removable: Vec<(String, u64)> = store
        .sessions
        .keys()
        .filter(|k| k.as_str() != keep_id)
        .map(|k| (k.clone(), store.session_seen.get(k).copied().unwrap_or(0)))
        .collect();
    removable.sort_by_key(|(_, ts)| *ts);
    let excess = store.sessions.len().saturating_sub(MAX_SESSION_ENTRIES);
    for (k, _) in removable.into_iter().take(excess) {
        store.sessions.remove(&k);
        store.session_seen.remove(&k);
    }
}

fn reconcile_db(store: &mut StoreData, db_file: Option<&str>) -> Result<bool, String> {
    let Some(db_path) = db_file.filter(|s| !s.is_empty()) else {
        if !store.seeded_db {
            store.seeded_db = true;
            return Ok(true);
        }
        return Ok(false);
    };
    if !Path::new(db_path).exists() {
        if !store.seeded_db {
            store.seeded_db = true;
            return Ok(true);
        }
        return Ok(false);
    }
    // A database this process cannot read is not a database that was already seeded. Marking it
    // here persisted the lie with the next save: every later start skipped the historical totals the
    // first read was supposed to bring in, so "All time" stayed short for good. The read is also
    // buffered until the whole scan succeeds, so a mid-scan SQLite error leaves the store untouched.
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open token db {}: {e}", db_path))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write, time_updated FROM session_v2",
        )
        .map_err(|e| format!("prepare token db query: {e}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| format!("query token db: {e}"))?;
    let mut scanned: Vec<(String, Counts, u64)> = Vec::new();
    loop {
        let row = rows
            .next()
            .map_err(|e| format!("read token db row: {e}"))?;
        let Some(row) = row else {
            break;
        };
        let id = row
            .get::<_, String>(0)
            .map_err(|e| format!("read token db session id: {e}"))?;
        if id.is_empty() {
            continue;
        }
        let next = Counts {
            input: row.get::<_, i64>(1).unwrap_or(0).max(0) as u64,
            output: row.get::<_, i64>(2).unwrap_or(0).max(0) as u64,
            reasoning: row.get::<_, i64>(3).unwrap_or(0).max(0) as u64,
            cache_read: row.get::<_, i64>(4).unwrap_or(0).max(0) as u64,
            cache_write: row.get::<_, i64>(5).unwrap_or(0).max(0) as u64,
        };
        let updated_at = row
            .get::<_, i64>(6)
            .ok()
            .filter(|v| *v > 0)
            .map(|v| v as u64)
            .unwrap_or(0);
        scanned.push((id, next, updated_at));
    }
    drop(rows);
    drop(stmt);
    drop(conn);

    let seeded = store.seeded_db;
    let watermark = store.db_reconciled_at;
    let mut changed = !seeded;
    let mut newest = watermark;
    for (id, next, updated_at) in scanned {
        newest = newest.max(updated_at);
        if let Some(prev) = store.sessions.get(&id).cloned() {
            let delta = prev.delta_to(&next);
            if delta.total() != 0 {
                let seen = if updated_at > 0 { updated_at } else { now_ms() };
                store.sessions.insert(id.clone(), prev.max_with(&next));
                store.session_seen.insert(id, seen);
                store.all_time.add(&delta);
                changed = true;
            } else if updated_at > 0 {
                store.session_seen.entry(id).or_insert(updated_at);
            }
            continue;
        }
        // A session pruned from the bounded map after being counted once must not be counted
        // again from the database on the next start; only rows newer than the watermark are new.
        if seeded && updated_at <= watermark {
            continue;
        }
        if next.total() == 0 {
            continue;
        }
        store.session_seen.insert(id.clone(), updated_at);
        store.sessions.insert(id, next.clone());
        store.all_time.add(&next);
        changed = true;
    }
    store.db_reconciled_at = newest;
    store.seeded_db = true;
    if changed {
        prune_sessions(store, "");
    }
    Ok(changed)
}

fn run_reconcile(slot: &mut TrackerSlot, db_file: Option<&str>) -> Result<bool, String> {
    let store = slot.state.as_mut().expect("token store state loaded");
    match reconcile_db(store, db_file) {
        Ok(changed) => {
            slot.db_synced = true;
            slot.last_error = None;
            if changed {
                slot.pending_flush = true;
                slot.mutation_seq = slot.mutation_seq.wrapping_add(1);
            }
            Ok(changed)
        }
        Err(e) => {
            slot.db_synced = false;
            slot.last_error = Some(e.clone());
            Err(e)
        }
    }
}

fn serialize_store(store: &StoreData) -> Value {
    let mut by_ip_map = Map::new();
    for (ip, entry) in &store.by_ip {
        let mut obj = match entry.counts.to_json() {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        obj.insert("updatedAt".into(), serde_json::json!(entry.updated_at as f64));
        by_ip_map.insert(ip.clone(), Value::Object(obj));
    }
    let mut sessions_map = Map::new();
    for (id, counts) in &store.sessions {
        let mut obj = match counts.to_json() {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        let seen = store.session_seen.get(id).copied().unwrap_or(0);
        obj.insert("updatedAt".into(), serde_json::json!(seen as f64));
        sessions_map.insert(id.clone(), Value::Object(obj));
    }
    serde_json::json!({
        "version": 1,
        "seededDb": store.seeded_db,
        "dbReconciledAt": store.db_reconciled_at as f64,
        "allTime": store.all_time.to_json(),
        "byIp": by_ip_map,
        "sessions": sessions_map,
    })
}

pub fn tracker_create() -> Result<f64, String> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut map = trackers().lock().map_err(|e| e.to_string())?;
    map.insert(id, TrackerSlot::new());
    Ok(id as f64)
}

pub fn tracker_reconcile(id: f64, store_file: String, db_file: Option<String>) -> Result<bool, String> {
    let mut map = trackers().lock().map_err(|e| e.to_string())?;
    let slot = map.entry(id as u64).or_insert_with(TrackerSlot::new);
    ensure_loaded(slot, &store_file);
    run_reconcile(slot, db_file.as_deref())
}

/// Explicit reset: drops the in-memory store and clears a quarantine write block so the next
/// flush writes a fresh `infinite-tokens.json`. Any quarantined backup stays on disk untouched.
pub fn tracker_reset_store(id: f64, _store_file: String) -> Result<Value, String> {
    let mut map = trackers().lock().map_err(|e| e.to_string())?;
    let slot = map.entry(id as u64).or_insert_with(TrackerSlot::new);
    slot.state = Some(StoreData::default());
    slot.db_synced = false;
    slot.pending_flush = false;
    slot.write_blocked = None;
    slot.last_error = None;
    slot.mutation_seq = slot.mutation_seq.wrapping_add(1);
    Ok(serde_json::json!({ "ok": true, "reset": true }))
}

pub fn tracker_record_usage(
    id: f64,
    store_file: String,
    db_file: Option<String>,
    session_id: String,
    raw_tokens: Value,
    ip: String,
) -> Result<Value, String> {
    let next = parse_raw_counts(Some(&raw_tokens));
    let mut map = trackers().lock().map_err(|e| e.to_string())?;
    let slot = map.entry(id as u64).or_insert_with(TrackerSlot::new);
    ensure_loaded(slot, &store_file);
    let reconcile_error = if slot.db_synced {
        None
    } else {
        run_reconcile(slot, db_file.as_deref()).err()
    };
    let now = now_ms();
    let store = slot.state.as_mut().unwrap();
    let prev = store.sessions.get(&session_id).cloned().unwrap_or_default();
    let delta = prev.delta_to(&next);
    if delta.total() == 0 {
        let mut out = serde_json::json!({
            "applied": false,
            "dirty": slot.pending_flush,
        });
        if let Some(e) = reconcile_error {
            out["reconcileError"] = serde_json::json!(e);
        }
        return Ok(out);
    }
    store
        .sessions
        .insert(session_id.clone(), prev.max_with(&next));
    store.session_seen.insert(session_id.clone(), now);
    store.all_time.add(&delta);
    let active_ip = if ip.trim().is_empty() {
        "unknown".to_string()
    } else {
        ip.trim().to_string()
    };
    let entry = store.by_ip.entry(active_ip.clone()).or_default();
    entry.counts.add(&delta);
    entry.updated_at = now;
    prune_ip_entries(&mut store.by_ip, &active_ip);
    prune_sessions(store, &session_id);
    slot.pending_flush = true;
    slot.mutation_seq = slot.mutation_seq.wrapping_add(1);
    let mut out = serde_json::json!({
        "applied": true,
        "dirty": true,
        "pendingFlush": true,
    });
    if let Some(e) = reconcile_error {
        out["reconcileError"] = serde_json::json!(e);
    }
    if let Some(e) = &slot.write_blocked {
        out["writeBlocked"] = serde_json::json!(e);
    }
    Ok(out)
}

pub fn tracker_get_stats(
    id: f64,
    store_file: String,
    db_file: Option<String>,
    ip: String,
) -> Result<Value, String> {
    let (stats, pending, reconcile_error, write_blocked) = {
        let mut map = trackers().lock().map_err(|e| e.to_string())?;
        let slot = map.entry(id as u64).or_insert_with(TrackerSlot::new);
        ensure_loaded(slot, &store_file);
        let reconcile_error = if slot.db_synced {
            None
        } else {
            run_reconcile(slot, db_file.as_deref()).err()
        };
        let store = slot.state.as_ref().unwrap();
        // Usage recorded without a known exit IP lands in the "unknown" bucket; querying with an
        // empty string used to miss it and report zero for the current-IP counter.
        let clean_ip = if ip.trim().is_empty() {
            "unknown".to_string()
        } else {
            ip.trim().to_string()
        };
        let ip_tokens = store
            .by_ip
            .get(&clean_ip)
            .map(|e| e.counts.to_json())
            .unwrap_or_else(|| Counts::default().to_json());
        let stats = serde_json::json!({
            "allTime": store.all_time.to_json(),
            "ip": clean_ip,
            "ipTokens": ip_tokens,
            "ipCount": store.by_ip.len() as f64,
        });
        (
            stats,
            slot.pending_flush,
            reconcile_error,
            slot.write_blocked.clone(),
        )
    };
    let mut dirty = pending;
    let mut flush_error = None;
    if dirty {
        match tracker_flush(id, store_file) {
            Ok(_) => dirty = false,
            Err(e) => flush_error = Some(e),
        }
    }
    let mut out = serde_json::json!({
        "dirty": dirty,
        "stats": stats,
    });
    if let Some(e) = reconcile_error {
        out["reconcileError"] = serde_json::json!(e);
    }
    if let Some(e) = flush_error {
        out["flushError"] = serde_json::json!(e);
    }
    if let Some(e) = write_blocked {
        out["writeBlocked"] = serde_json::json!(e);
    }
    Ok(out)
}

fn note_flush_failure(id: u64, message: &str) {
    if let Ok(mut map) = trackers().lock() {
        if let Some(slot) = map.get_mut(&id) {
            slot.pending_flush = true;
            slot.last_error = Some(message.to_string());
        }
    }
}

pub fn tracker_flush(id: f64, store_file: String) -> Result<Value, String> {
    static FLUSH_LOCK: Mutex<()> = Mutex::new(());
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let _guard = FLUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (payload, seq_at_snapshot) = {
        let mut map = trackers().lock().map_err(|e| e.to_string())?;
        let slot = map.entry(id as u64).or_insert_with(TrackerSlot::new);
        ensure_loaded(slot, &store_file);
        if let Some(reason) = &slot.write_blocked {
            return Err(format!("token store write blocked: {reason}"));
        }
        let payload = serde_json::to_string(&serialize_store(slot.state.as_ref().unwrap()))
            .map_err(|e| format!("serialize token store: {e}"))?;
        (payload, slot.mutation_seq)
    };
    let target = Path::new(&store_file);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(payload.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        let message = format!("write {}: {e}", tmp.display());
        note_flush_failure(id as u64, &message);
        return Err(message);
    }
    // Rename over the target so readers never see a truncated store. Windows can refuse the
    // replace briefly while another process reads the file; retry, and never fall back to an
    // in-place write that would truncate the store if it fails midway.
    let mut last_err = None;
    for _ in 0..8 {
        match std::fs::rename(&tmp, target) {
            Ok(()) => {
                let mut map = trackers().lock().map_err(|e| e.to_string())?;
                if let Some(slot) = map.get_mut(&(id as u64)) {
                    if slot.mutation_seq == seq_at_snapshot {
                        slot.pending_flush = false;
                    }
                    slot.last_error = None;
                }
                return Ok(Value::Null);
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    let message = format!(
        "replace {}: {}",
        target.display(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    );
    note_flush_failure(id as u64, &message);
    Err(message)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_sse_usage, tracker_create, tracker_flush, tracker_get_stats, tracker_record_usage,
        tracker_reset_store,
    };

    #[test]
    fn a_database_that_cannot_be_read_does_not_count_as_seeded() {
        // A locked WAL database or a transient EPERM must not be recorded as "already seeded": that
        // flag is saved and every later start skips the historical totals for good.
        let dir = std::env::temp_dir().join(format!("tokens_rs_seed_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // Present, so it is not the "no database at all" branch, but not a database this can read.
        let junk = dir.join("junk.db");
        std::fs::write(&junk, b"not a database").unwrap();
        let mut store = super::StoreData::default();

        assert!(super::reconcile_db(&mut store, Some(&junk.to_string_lossy())).is_err());
        assert!(!store.seeded_db);

        // No database at all is not a failure, and it does mark the store: that is what stops the
        // reconcile from running again on every tick.
        assert!(super::reconcile_db(&mut store, None).unwrap());
        assert!(store.seeded_db);
    }

    #[test]
    fn corrupt_store_is_quarantined_and_write_blocked_until_reset() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "tokens_rs_quarantine_{}_{}",
            std::process::id(),
            nonce
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = dir.join("infinite-tokens.json");
        let corrupt = "{\"allTime\":{\"input\":9";
        std::fs::write(&store, corrupt).unwrap();
        let id = tracker_create().unwrap();

        assert!(tracker_get_stats(id, store.to_string_lossy().into_owned(), None, String::new()).is_ok());
        assert!(!store.exists(), "corrupt store must be moved aside, not overwritten");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), corrupt);

        assert!(tracker_flush(id, store.to_string_lossy().into_owned()).is_err());
        assert!(!store.exists(), "write stays refused until an explicit reset");

        tracker_reset_store(id, store.to_string_lossy().into_owned()).unwrap();
        tracker_flush(id, store.to_string_lossy().into_owned()).unwrap();
        assert!(store.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_flush_stays_pending_and_is_reported() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "tokens_rs_pending_{}_{}",
            std::process::id(),
            nonce
        ));
        let _ = std::fs::create_dir_all(&dir);
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        // A file where the parent directory should be makes the flush fail deterministically.
        let store = blocker.join("infinite-tokens.json").to_string_lossy().into_owned();
        let id = tracker_create().unwrap();
        tracker_record_usage(
            id,
            store.clone(),
            None,
            "s1".into(),
            serde_json::json!({"input": 10, "output": 2}),
            "10.0.0.9".into(),
        )
        .unwrap();
        let err = tracker_flush(id, store.clone()).unwrap_err();
        assert!(!err.is_empty());
        let stats = tracker_get_stats(id, store, None, "10.0.0.9".into()).unwrap();
        assert_eq!(stats["dirty"], true);
        assert!(stats["flushError"].is_string());
        assert_eq!(stats["stats"]["allTime"]["total"], 12.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sessions_stay_bounded_while_all_time_is_kept() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "tokens_rs_sessions_{}_{}",
            std::process::id(),
            nonce
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = dir.join("infinite-tokens.json").to_string_lossy().into_owned();
        let id = tracker_create().unwrap();
        for i in 0..(super::MAX_SESSION_ENTRIES + 25) {
            tracker_record_usage(
                id,
                store.clone(),
                None,
                format!("s{i}"),
                serde_json::json!({"input": 1, "output": 0}),
                "10.0.0.1".into(),
            )
            .unwrap();
        }
        tracker_flush(id, store.clone()).unwrap();
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&store).unwrap()).unwrap();
        assert_eq!(
            persisted["sessions"].as_object().unwrap().len(),
            super::MAX_SESSION_ENTRIES
        );
        assert_eq!(
            persisted["allTime"]["total"].as_f64(),
            Some((super::MAX_SESSION_ENTRIES + 25) as f64)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_sse_and_isolates_per_ip_tokens() {
        let blk = "event: message\ndata: {\"type\":\"session.usage.updated\",\"data\":{\"sessionID\":\"ses_1\",\"tokens\":{\"input\":100,\"output\":25,\"reasoning\":10,\"cache\":{\"read\":400,\"write\":5}}}}\n\n";
        let parsed = parse_sse_usage(blk.into()).unwrap();
        assert_eq!(parsed["sessionID"], "ses_1");
        assert_eq!(parsed["tokens"]["total"], 540.0);

        let dir = std::env::temp_dir().join(format!("tokens_rs_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let store = dir.join("infinite-tokens.json").to_string_lossy().into_owned();
        let id = tracker_create().unwrap();

        tracker_record_usage(
            id,
            store.clone(),
            None,
            "s1".into(),
            serde_json::json!({"input": 100, "output": 50, "cache": {"read": 200, "write": 0}}),
            "10.0.0.1".into(),
        )
        .unwrap();
        tracker_record_usage(
            id,
            store.clone(),
            None,
            "s1".into(),
            serde_json::json!({"input": 200, "output": 100, "cache": {"read": 500, "write": 10}}),
            "10.0.0.2".into(),
        )
        .unwrap();
        tracker_flush(id, store.clone()).unwrap();

        let stats1 = tracker_get_stats(id, store.clone(), None, "10.0.0.1".into()).unwrap();
        assert_eq!(stats1["stats"]["allTime"]["total"], 810.0);
        assert_eq!(stats1["stats"]["ipTokens"]["total"], 350.0);
        assert_eq!(stats1["stats"]["ipCount"], 2.0);

        // No known exit IP (direct mode): usage goes to the "unknown" bucket and must be visible.
        tracker_record_usage(
            id,
            store.clone(),
            None,
            "s2".into(),
            serde_json::json!({"input": 10, "output": 5, "cache": {"read": 0, "write": 0}}),
            String::new(),
        )
        .unwrap();
        let stats2 = tracker_get_stats(id, store.clone(), None, String::new()).unwrap();
        assert_eq!(stats2["stats"]["ip"], "unknown");
        assert_eq!(stats2["stats"]["ipTokens"]["total"], 15.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
