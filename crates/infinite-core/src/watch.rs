//! Shared pure-Rust background watcher: SSE `/api/event` stream (free-limit detection + token counting)
//! and periodic 15s IP watchdog. Used directly by Rune (and optionally any native host).

#![forbid(unsafe_code)]

use crate::engine::{
    RecoveryGuard, StatusEvent, auto_status, check_ip, cleanup_probe_sessions, decide, get_mode,
    get_options, hunt_ip, is_stopped, known_ip, leave_mode, limit_retry, limit_session, lock,
    pending_contains, pending_insert, pending_insert_for, pending_is_empty, pending_take_all,
    prepare_mode, proxy_env,
    resume_session, rotate_cancel_token, rotate_only_cancellable, rotate_until_answer,
    rotate_until_answer_from, rotation_cancelled, service_env, session_model, set_sidecar,
    set_status_hook, stop_changed, stop_generation, unlock_epoch,
};
use crate::host;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default)]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TokenStats {
    pub all_time: TokenCounts,
    pub ip: String,
    pub ip_tokens: TokenCounts,
    pub ip_count: u64,
}

fn parse_counts(v: &Value) -> TokenCounts {
    TokenCounts {
        input: v["input"].as_f64().unwrap_or(0.0).round() as u64,
        output: v["output"].as_f64().unwrap_or(0.0).round() as u64,
        reasoning: v["reasoning"].as_f64().unwrap_or(0.0).round() as u64,
        cache_read: v["cacheRead"].as_f64().unwrap_or(0.0).round() as u64,
        cache_write: v["cacheWrite"].as_f64().unwrap_or(0.0).round() as u64,
        total: v["total"].as_f64().unwrap_or(0.0).round() as u64,
    }
}

fn tracker_id() -> u64 {
    static TRACKER: OnceLock<u64> = OnceLock::new();
    *TRACKER.get_or_init(|| infinite_tokens::tracker_create().unwrap_or(1.0) as u64)
}

pub fn token_store_file() -> String {
    host::user_data_dir()
        .join("infinite-tokens.json")
        .to_string_lossy()
        .into_owned()
}

pub fn token_db_file() -> String {
    host::data_dir()
        .join("opencode.db")
        .to_string_lossy()
        .into_owned()
}

pub fn get_token_stats() -> TokenStats {
    let ip = known_ip()
        .ok()
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_default();
    let res = infinite_tokens::tracker_get_stats(
        tracker_id() as f64,
        token_store_file(),
        Some(token_db_file()),
        ip,
    )
    .unwrap_or(Value::Null);
    if res["dirty"].as_bool() == Some(true) {
        let _ = infinite_tokens::tracker_flush(tracker_id() as f64, token_store_file());
    }
    let st = &res["stats"];
    TokenStats {
        all_time: parse_counts(&st["allTime"]),
        ip: st["ip"].as_str().unwrap_or("").to_string(),
        ip_tokens: parse_counts(&st["ipTokens"]),
        ip_count: st["ipCount"].as_f64().unwrap_or(0.0).round() as u64,
    }
}

pub fn flush_tokens() {
    let _ = infinite_tokens::tracker_flush(tracker_id() as f64, token_store_file());
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
pub fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(4 * 1024 * 1024)
            .enable_all()
            .build()
            .expect("infinite tokio runtime")
    })
}

/// Triggers an action to restart or refresh the sidecar when the mode or IP changes.
pub type RestartSidecarFn = Arc<dyn Fn() + Send + Sync>;
pub type OnStatusFn = Arc<dyn Fn(StatusEvent) + Send + Sync>;

/// The recovery entry point the watch loop itself uses, kept so a caller that saw the limit event on
/// its own feed can hand it over instead of rotating on its own.
static LIMIT_TRIGGER: OnceLock<Arc<dyn Fn(String, String, bool, u64, u64) + Send + Sync>> = OnceLock::new();
/// Notified with the rotation result when the watch loop recovers a waiting chat, so the control
/// API can settle the open limit event and record the exit that answered.
static LIMIT_RECOVERED: OnceLock<Arc<dyn Fn(&Value) + Send + Sync>> = OnceLock::new();

pub fn set_limit_recovery_hook(hook: Arc<dyn Fn(&Value) + Send + Sync>) {
    let _ = LIMIT_RECOVERED.set(hook);
}

/// Asks the watch loop to recover a chat that reached the free limit.
///
/// The desktop UI reads `session.step.failed` from its own event feed and used to run its own
/// rotation: the watch loop saw the same event, waited 2 s for the engine lock the UI held, then
/// rotated again for the same chat. It answered by rotating, so it never resumed the chat either.
/// Handing the session over keeps one owner for the pending set, the rotation and the resume.
/// Returns false when no watch loop is running, so the caller can fall back to rotating itself.
pub fn request_limit_recovery(session_id: &str) -> bool {
    let stop_gen = stop_generation();
    let cancel_at = rotate_cancel_token();
    if session_id.is_empty() || stop_changed(stop_gen) || is_stopped() {
        return false;
    }
    let Some(trigger) = LIMIT_TRIGGER.get() else {
        return false;
    };
    // The handed-over session is waiting on the rotation, not doing work that blocks it.
    // Re-check under the pending-set lock so a racing Stop either clears the entry or makes
    // this insertion fail instead of re-arming the queue after the reset.
    if !mark_limit_waiting_session_gated(session_id, stop_gen) {
        return false;
    }
    // `true` for `from_stream`: the caller saw the event on the sidecar's own stream, so the quiet
    // window that only guards the renderer's duplicate deliveries must not block it.
    trigger("limit reached".into(), session_id.to_string(), true, stop_gen, cancel_at);
    true
}

struct WatchState {
    last: f64,
    streak: i64,
    swapped_at: f64,
    /// Automatic retries since the last limit event or working rotation.
    retries: u32,
    /// Timestamp (ms) until which automatic rotations stay paused after a failure/429 cooldown.
    cooldown_until: f64,
    /// Mode that triggered `cooldown_until` (empty = applies to any mode).
    cooldown_mode: String,
    /// True while a single `retry_later` timer is already pending, preventing duplicate pile-ups.
    retry_scheduled: bool,
    /// Addresses already spent earlier in this recovery, so the attempt counter keeps climbing
    /// across `retry_later` hops instead of restarting at 1 on every retry.
    attempt_base: i64,
    /// Identifier of the one live delayed-retry timer, so a timer that exits after Stop cannot
    /// clear the marker of a newer timer scheduled by a later explicit action.
    retry_token: u64,
}

/// How long a failed rotation waits before it is tried again for chats still waiting.
const LIMIT_RETRY_MS: u64 = 180_000;
/// Automatic retries in a row; after that only a new limit event or the person starts another.
const LIMIT_RETRIES: u32 = 3;

/// Try the rotation again later? Only while chats wait, not after a None that cut in, and a few
/// times at most unless `Rotate until it works` (`forever`) is enabled.
fn should_retry(result: &Value, waiting: bool, retries: u32, forever: bool) -> bool {
    waiting
        && result["superseded"].as_bool() != Some(true)
        && result["stopped"].as_bool() != Some(true)
        && (forever || retries < LIMIT_RETRIES)
}

static WATCH_STATE: OnceLock<Mutex<WatchState>> = OnceLock::new();
fn wst() -> &'static Mutex<WatchState> {
    WATCH_STATE.get_or_init(|| {
        Mutex::new(WatchState {
            last: 0.0,
            streak: 0,
            swapped_at: 0.0,
            retries: 0,
            cooldown_until: 0.0,
            cooldown_mode: String::new(),
            retry_scheduled: false,
            attempt_base: 0,
            retry_token: 0,
        })
    })
}

/// Takes the watch state even after a panic poisoned it. These guards live in the long-lived SSE and
/// watchdog tasks, and this state is only counters: a panic elsewhere must not kill the loop that
/// recovers chats for the rest of the session.
fn wst_lock() -> std::sync::MutexGuard<'static, WatchState> {
    wst().lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn reset_watch_fields(g: &mut WatchState) {
    g.last = 0.0;
    g.streak = 0;
    g.swapped_at = 0.0;
    g.retries = 0;
    g.cooldown_until = 0.0;
    g.cooldown_mode.clear();
    g.retry_scheduled = false;
    g.attempt_base = 0;
    g.retry_token = 0;
}

/// Clears every watcher queue, retry timer marker, cooldown and limit-wait record. Called by the
/// shared Stop path in `engine::reset_for_stop`; the bumped cancel token and stop generation make
/// any in-flight `retry_later` / limit-swap / trigger task abort on its next check so resetting
/// `retry_scheduled` cannot let a stale timer slip through.
pub fn reset_watch_state() {
    reset_watch_fields(&mut wst_lock());
    limit_retry_sessions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    LIMIT_SWAP_TOKEN.store(0, Ordering::Release);
    let _ = pending_take_all();
    active_changed().notify_waiters();
}

/// Applies a watcher-state change only while the task's Stop generation and rotation cancel token
/// are both current. The check runs under the same lock `reset_watch_state` takes, so Stop either
/// clears the write or makes it fail; a stale task cannot resurrect counters or cooldowns.
fn update_watch_state<T>(
    stop_gen: u64,
    cancel_at: u64,
    f: impl FnOnce(&mut WatchState) -> T,
) -> Option<T> {
    let mut g = wst_lock();
    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
        return None;
    }
    Some(f(&mut g))
}

/// Takes the next `\n\n`-terminated block out of `buffer` as text.
///
/// The decode has to happen per block, not per chunk: a chunk can end in the middle of a multi-byte
/// character, and `String::from_utf8_lossy` on the chunk replaced that half with U+FFFD. The block
/// that followed was then invalid JSON, `limit_session` returned nothing for it, and the free limit
/// was never acted on â€” silently, since nothing is logged for a block that does not parse.
const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;

/// Takes the next `\n\n`-terminated block out of `buffer` as text, advancing `search_from` so
/// scanning stays O(n) over large streams instead of re-scanning from byte 0 on every chunk.
fn take_block(buffer: &mut Vec<u8>, search_from: &mut usize) -> Option<String> {
    let start = (*search_from).min(buffer.len()).saturating_sub(1);
    let rel = buffer[start..].windows(2).position(|w| w == b"\n\n");
    let Some(rel_idx) = rel else {
        *search_from = buffer.len();
        return None;
    };
    let idx = start + rel_idx;
    let block = String::from_utf8_lossy(&buffer[..idx]).into_owned();
    buffer.drain(..idx + 2);
    *search_from = 0;
    Some(block)
}

static ACTIVE_CHANGED: OnceLock<tokio::sync::Notify> = OnceLock::new();
fn active_changed() -> &'static tokio::sync::Notify {
    ACTIVE_CHANGED.get_or_init(tokio::sync::Notify::new)
}

static LIMIT_RETRY_SESSIONS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
fn limit_retry_sessions() -> &'static Mutex<HashSet<String>> {
    LIMIT_RETRY_SESSIONS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Monotonic token naming the one live limit-swap task. A bool let an older task's drop clobber
/// the claim of a newer swap started after Stop reset the flag; the token only clears its own.
static LIMIT_SWAP_TOKEN: AtomicU64 = AtomicU64::new(0);
static SWAP_SEQ: AtomicU64 = AtomicU64::new(0);
struct SwapClaim(u64);
impl Drop for SwapClaim {
    fn drop(&mut self) {
        let _ = LIMIT_SWAP_TOKEN.compare_exchange(self.0, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

fn parse_sse_json(block: &str) -> Option<Value> {
    let data: String = block
        .split('\n')
        .filter(|l| l.starts_with("data:"))
        .map(|l| l[5..].trim())
        .collect();
    serde_json::from_str(&data).ok()
}

fn sse_event_meta(block: &str) -> Option<(String, Option<String>)> {
    let ev = parse_sse_json(block)?;
    let ty = ev["type"].as_str()?.to_string();
    let sid = ev["data"]["sessionID"]
        .as_str()
        .or_else(|| ev["properties"]["sessionID"].as_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some((ty, sid))
}

fn note_limit_retry_session(sid: &str, active: bool) {
    if sid.is_empty() {
        return;
    }
    if let Ok(mut set) = limit_retry_sessions().lock() {
        if active {
            set.insert(sid.to_string());
        } else {
            set.remove(sid);
        }
    }
}

/// Marks the session that hit the free limit as waiting on rotation, not as an active blocker.
fn mark_limit_waiting_session(sid: &str) {
    note_limit_retry_session(sid, true);
    active_changed().notify_waiters();
}

/// Inserts a waiting session only while the Stop generation captured before the insert is still
/// live; removes its own insert if Stop raced it, closing the check-then-insert window.
fn mark_limit_waiting_session_gated(sid: &str, stop_gen: u64) -> bool {
    if stop_changed(stop_gen) {
        return false;
    }
    note_limit_retry_session(sid, true);
    active_changed().notify_waiters();
    if stop_changed(stop_gen) {
        note_limit_retry_session(sid, false);
        return false;
    }
    true
}

fn note_limit_retry_session_gated(sid: &str, stop_gen: u64, active: bool) -> bool {
    if stop_changed(stop_gen) {
        return false;
    }
    note_limit_retry_session(sid, active);
    if active && stop_changed(stop_gen) {
        note_limit_retry_session(sid, false);
        return false;
    }
    true
}

fn snapshot_limit_retry_sessions() -> HashSet<String> {
    limit_retry_sessions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Whether automatic limit recovery has a route to rotate: `NONE` has no exit to change, and
/// `auto` off means the person does not want background rotations.
fn route_available_for(auto: bool, mode: &str) -> bool {
    auto && !mode.is_empty() && mode != "NONE"
}

fn rotation_route_available() -> bool {
    let auto = get_options()
        .ok()
        .and_then(|v| v["auto"].as_bool())
        .unwrap_or(true);
    let mode = get_mode()
        .ok()
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_default();
    route_available_for(auto, &mode)
}

/// Emits an empty status event when no rotation or recovery is active, so a cancelled wait cannot
/// leave its message (and recovering flag) frozen in the status slot.
fn clear_status_if_idle(on_update: &OnStatusFn) {
    if !super::engine::is_rotating() && !super::engine::is_recovering() {
        on_update(StatusEvent {
            rotating: false,
            recovering: Some(false),
            ..Default::default()
        });
    }
}

fn parse_active_session_ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn blocking_active_sessions<F>(
    active_ids: &[String],
    mut is_pending: F,
    limit_retry_ids: &HashSet<String>,
) -> Vec<String>
where
    F: FnMut(&str) -> bool,
{
    active_ids
        .iter()
        .filter(|id| {
            !id.starts_with("ses_probe")
                && !is_pending(id)
                && !limit_retry_ids.contains(id.as_str())
        })
        .cloned()
        .collect()
}

fn active_client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .ok()
        })
        .as_ref()
}

async fn fetch_active_sessions(
    sidecar_url: &(dyn Fn() -> Option<(String, Option<String>)> + Send + Sync),
) -> Option<Vec<String>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (Some(client), Some((base, pass))) = (active_client(), sidecar_url()) else {
        return None;
    };
    let url = format!("{}/api/session/active", base.trim_end_matches('/'));
    let mut req = client.get(&url);
    if let Some(p) = pass.filter(|s| !s.is_empty()) {
        req = req.header(
            "Authorization",
            format!("Basic {}", STANDARD.encode(format!("opencode:{p}"))),
        );
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>()
        .await
        .ok()
        .map(|b| parse_active_session_ids(&b))
}

/// Returns non-probe, non-limit-retry active sessions from the given `(base_url, password)`.
/// Fail closed: query errors leave the caller unaware of whether chats are running, so callers
/// that guard rotation should prefer `current_blocking_sessions`.
pub async fn blocking_sessions_for(endpoint: Option<(String, Option<String>)>) -> Vec<String> {
    let Some(ep) = endpoint else {
        return Vec::new();
    };
    let Some(active) = fetch_active_sessions(&move || Some(ep.clone())).await else {
        return vec!["<unknown-active-session>".into()];
    };
    let retrying = snapshot_limit_retry_sessions();
    blocking_active_sessions(&active, pending_contains, &retrying)
}

async fn current_blocking_sessions(
    sidecar_url: &(dyn Fn() -> Option<(String, Option<String>)> + Send + Sync),
) -> Option<Vec<String>> {
    let active = fetch_active_sessions(sidecar_url).await?;
    let retrying = snapshot_limit_retry_sessions();
    Some(blocking_active_sessions(&active, pending_contains, &retrying))
}

/// Waits until all other active (non-probe, non-free-limit-waiting) sessions finish their turn
/// before rotating the exit IP, so parallel requests are never dropped mid-flight.
/// Returns `true` when safe to rotate, or `false` if cancelled / turned off / no chats wait.
async fn wait_for_other_sessions(
    sidecar_url: &Arc<dyn Fn() -> Option<(String, Option<String>)> + Send + Sync>,
    on_update: &OnStatusFn,
    cancel_at: u64,
    abort_if_pending_empty: bool,
) -> bool {
    let mut last_count: Option<Option<usize>> = None;
    loop {
        if rotation_cancelled(cancel_at) || is_stopped() || !rotation_route_available() {
            return false;
        }
        if abort_if_pending_empty && pending_is_empty() {
            return false;
        }
        let blocking = current_blocking_sessions(sidecar_url.as_ref()).await;
        if rotation_cancelled(cancel_at) || is_stopped() {
            return false;
        }
        let Some(blocking) = blocking else {
            // Fail closed on transient active-session lookup errors: never rotate blind while
            // another chat may still be streaming.
            if last_count != Some(None) {
                last_count = Some(None);
                let msg = "Free limit reached; waiting to confirm active sessions finished before changing IP…".to_string();
                let _ = auto_status(msg.clone(), None, None);
                on_update(StatusEvent {
                    rotating: false,
                    recovering: Some(true),
                    message: msg,
                    ..Default::default()
                });
            }
            let notified = active_changed().notified();
            let _ = tokio::time::timeout(Duration::from_millis(1_000), notified).await;
            continue;
        };
        if blocking.is_empty() {
            return true;
        }
        let count = blocking.len();
        if last_count != Some(Some(count)) {
            last_count = Some(Some(count));
            let word = if count == 1 { "session" } else { "sessions" };
            let msg = format!(
                "Free limit reached; waiting for {count} active {word} to finish before changing IPâ€¦"
            );
            let _ = auto_status(msg.clone(), None, None);
            on_update(StatusEvent {
                rotating: false,
                recovering: Some(true),
                message: msg,
                ..Default::default()
            });
        }
        let notified = active_changed().notified();
        let _ = tokio::time::timeout(Duration::from_millis(1_000), notified).await;
    }
}

/// Spawns background SSE + 15s IP watchdog loops inside the shared Tokio runtime.
pub fn start_background_watch(
    sidecar_url: Arc<dyn Fn() -> Option<(String, Option<String>)> + Send + Sync>,
    restart_sidecar: RestartSidecarFn,
    on_update: OnStatusFn,
) {
    static STARTED: OnceLock<()> = OnceLock::new();
    let mut first = false;
    STARTED.get_or_init(|| {
        first = true;
    });
    if !first {
        return;
    }

    set_status_hook(Arc::clone(&on_update));

    let command_cli = Arc::new(|| -> Vec<String> { vec!["opencode-cli.exe".into()] });
    let rt = runtime();

    // Sync initial sidecar credentials if already up
    if let Some((url, pass)) = sidecar_url() {
        let _ = set_sidecar(Some(url), pass);
        let _ = cleanup_probe_sessions();
    }

    let sidecar_clone = Arc::clone(&sidecar_url);
    let restart_clone = Arc::clone(&restart_sidecar);
    let update_clone = Arc::clone(&on_update);

    let trigger_rotate = Arc::new(
        move |why: String, session_id: String, from_stream: bool, stop_gen: u64, cancel_at: u64| {
            if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                return;
            }
            let rt = runtime();
            let sc = Arc::clone(&sidecar_clone);
            let rst = Arc::clone(&restart_clone);
            let upd = Arc::clone(&update_clone);
            let cmd_fn = Arc::clone(&command_cli);
            rt.spawn(async move {
                if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                    return;
                }
                trigger_rotate_async(
                    why,
                    session_id,
                    from_stream,
                    sc,
                    rst,
                    upd,
                    cmd_fn,
                    stop_gen,
                    cancel_at,
                )
                .await;
            });
        },
    );
    let trigger_shared: Arc<dyn Fn(String, String, bool, u64, u64) + Send + Sync> =
        trigger_rotate.clone();
    let _ = LIMIT_TRIGGER.set(trigger_shared);

    // Adaptive IP + TTL watchdog: 5 s checks for 60 s after any rotation, 15 s otherwise.
    let trig_wd = Arc::clone(&trigger_rotate);
    let sc_wd = Arc::clone(&sidecar_url);
    let upd_wd = Arc::clone(&on_update);
    rt.spawn(async move {
        let mut fails = 0u32;
        loop {
            let stop_gen = stop_generation();
            let fast = now_ms() - wst_lock().swapped_at < 60_000.0;
            let wait = if fast { 5 } else { 15 };
            tokio::time::sleep(Duration::from_secs(wait)).await;
            if stop_changed(stop_gen) || is_stopped() {
                fails = 0;
                continue;
            }
            if let Some((url, pass)) = sc_wd() {
                let _ = set_sidecar(Some(url), pass);
            }
            let mode = get_mode().ok().and_then(|v| v.as_str().map(ToOwned::to_owned)).unwrap_or_default();
            let opts = get_options().unwrap_or(Value::Null);
            let auto = opts["auto"].as_bool().unwrap_or(true);
            let custom = opts["custom"].as_str().is_some_and(|s| !s.is_empty());
            let own_list = (mode == "PROXY" && custom) || mode == "SOCKS";
            let locked = super::engine::lock_holder(Some(now_ms()))
                .ok()
                .and_then(|v| v.as_str().map(|s| !s.is_empty()))
                .unwrap_or(false);
            if mode == "NONE" || locked || (!auto && !own_list) {
                continue;
            }
            let ok = check_ip().await.ok().and_then(|r| r["ok"].as_bool()).unwrap_or(false);
            if stop_changed(stop_gen) || is_stopped() {
                fails = 0;
                continue;
            }
            if ok {
                fails = 0;
                continue;
            }
            fails += 1;
            // During the post-rotation fast window a single failed probe rotates immediately.
            if fails < if fast { 1 } else { 2 } {
                continue;
            }
            fails = 0;
            if auto {
                trig_wd(
                    "connection lost".into(),
                    String::new(),
                    false,
                    stop_gen,
                    rotate_cancel_token(),
                );
            } else if !stop_changed(stop_gen) {
                let cancel_at = rotate_cancel_token();
                if let Some(epoch) = lock(Some("proxy watchdog".into()), Some(now_ms()))
                    .ok()
                    .and_then(|v| v.as_f64())
                {
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        let _ = unlock_epoch(epoch);
                        fails = 0;
                        continue;
                    }
                    let _ = auto_status(
                        "the proxy stopped answering, moving to the next oneâ€¦".into(),
                        None,
                        None,
                    );
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        let _ = unlock_epoch(epoch);
                        fails = 0;
                        continue;
                    }
                    let res = rotate_only_cancellable(Some(cancel_at)).await;
                    let _ = unlock_epoch(epoch);
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        fails = 0;
                        continue;
                    }
                    if let Ok(r) = res {
                        let msg = if r["ok"].as_bool() == Some(true) {
                            "moved to the next proxy".into()
                        } else {
                            r["message"].as_str().unwrap_or("").to_string()
                        };
                        let _ = auto_status(msg.clone(), Some(true), None);
                        upd_wd(StatusEvent {
                            rotating: false,
                            recovering: None,
                            attempt: None,
                            budget: None,
                            forever: false,
                            message: msg,
                            ip: r["ip"].as_str().map(ToOwned::to_owned),
                        });
                    }
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        fails = 0;
                        continue;
                    }
                    if update_watch_state(stop_gen, cancel_at, |g| g.swapped_at = now_ms()).is_none() {
                        fails = 0;
                    }
                }
            }
        }
    });

    // Persistent SSE /api/event listener for limit detection + live token accumulation
    let trig_sse = Arc::clone(&trigger_rotate);
    let sc_sse = Arc::clone(&sidecar_url);
    let upd_sse = Arc::clone(&on_update);
    rt.spawn(async move {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let client = reqwest::Client::builder().no_proxy().build().ok();
        loop {
            if let (Some(c), Some((base, pass))) = (&client, sc_sse()) {
                let _ = set_sidecar(Some(base.clone()), pass.clone());
                let url = format!("{}/api/event", base.trim_end_matches('/'));
                let mut req = c.get(&url);
                if let Some(p) = pass.filter(|s| !s.is_empty()) {
                    req = req.header("Authorization", format!("Basic {}", STANDARD.encode(format!("opencode:{p}"))));
                }
                if let Ok(mut resp) = req.send().await
                    && resp.status().is_success()
                {
                    if infinite_tokens::tracker_reconcile(
                        tracker_id() as f64,
                        token_store_file(),
                        Some(token_db_file()),
                    )
                    .unwrap_or(false)
                    {
                        flush_tokens();
                    }
                    let mut buffer: Vec<u8> = Vec::new();
                    let mut search_from: usize = 0;
                    while let Ok(Some(chunk)) = resp.chunk().await {
                        if buffer.len().saturating_add(chunk.len()) > MAX_SSE_BUFFER_BYTES {
                            eprintln!("[infinite] SSE buffer exceeded {MAX_SSE_BUFFER_BYTES} bytes; reconnecting");
                            break;
                        }
                        buffer.extend_from_slice(&chunk);
                        while let Some(block) = take_block(&mut buffer, &mut search_from) {
                            let meta = sse_event_meta(&block);
                            if let Some((ref ty, Some(ref ev_sid))) = meta {
                                if matches!(
                                    ty.as_str(),
                                    "session.execution.succeeded"
                                        | "session.execution.failed"
                                        | "session.execution.interrupted"
                                        | "session.step.started"
                                ) {
                                    note_limit_retry_session(ev_sid, false);
                                    if ty != "session.step.started" {
                                        active_changed().notify_waiters();
                                    }
                                }
                            }
                            if let Ok(Value::String(sid)) = limit_session(block.clone())
                                && !sid.is_empty()
                            {
                                // A Stop latches off automatic recovery until the next explicit
                                // rotation; late limit events from an in-flight turn must not
                                // re-arm the queue after the user stopped.
                                let stop_gen = stop_generation();
                                let cancel_at = rotate_cancel_token();
                                if !stop_changed(stop_gen)
                                    && mark_limit_waiting_session_gated(&sid, stop_gen)
                                {
                                    // The host does not emit `session.retry.scheduled` for a free-limit
                                    // failure, so this is the only place that marks the limit session
                                    // as waiting; without it the session counts as an active blocker
                                    // of its own rotation.
                                    trig_sse("limit reached".into(), sid, true, stop_gen, cancel_at);
                                }
                            } else if limit_retry(block.clone()).ok().and_then(|v| v.as_bool()) == Some(true)
                            {
                                let stop_gen = stop_generation();
                                if let Some((_, Some(ref retry_sid))) = meta
                                    && note_limit_retry_session_gated(retry_sid, stop_gen, true)
                                {
                                    active_changed().notify_waiters();
                                }
                                // Background swap on free-limit retry: spawned off the SSE reader so
                                // completion events for parallel sessions keep arriving while we wait.
                                let swap_token = SWAP_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
                                let should_spawn = {
                                    let now = now_ms();
                                    let g = wst_lock();
                                    let locked = super::engine::lock_holder(Some(now))
                                        .ok()
                                        .and_then(|v| v.as_str().map(|s| !s.is_empty()))
                                        .unwrap_or(false);
                                    let auto = get_options().ok().and_then(|v| v["auto"].as_bool()).unwrap_or(true);
                                    let auto_route = get_options().ok().and_then(|v| v["autoRoute"].as_bool()).unwrap_or(false);
                                    let mode = get_mode().ok().and_then(|v| v.as_str().map(ToOwned::to_owned)).unwrap_or_default();
                                    let cooling = now < g.cooldown_until
                                        && (g.cooldown_mode.is_empty() || g.cooldown_mode == mode);
                                    let warp_blocked = mode == "WARP"
                                        && !auto_route
                                        && super::engine::warp_registration_blocked();
                                    route_available_for(auto, &mode)
                                        && !stop_changed(stop_gen)
                                        && !locked
                                        && !cooling
                                        && !warp_blocked
                                        && now - g.swapped_at >= 3_000.0
                                        && LIMIT_SWAP_TOKEN
                                            .compare_exchange(0, swap_token, Ordering::AcqRel, Ordering::Acquire)
                                            .is_ok()
                                };
                                if should_spawn {
                                    let sc_swap = Arc::clone(&sc_sse);
                                    let upd_swap = Arc::clone(&upd_sse);
                                    let cancel_at = rotate_cancel_token();
                                    runtime().spawn(async move {
                                        let _waiting = SwapClaim(swap_token);
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            return;
                                        }
                                        let rec_guard = RecoveryGuard::enter();
                                        let epoch = loop {
                                            if stop_changed(stop_gen)
                                                || !wait_for_other_sessions(&sc_swap, &upd_swap, cancel_at, false).await
                                            {
                                                rec_guard.finish();
                                                if !stop_changed(stop_gen) {
                                                    upd_swap(StatusEvent {
                                                        rotating: false,
                                                        recovering: Some(false),
                                                        ..Default::default()
                                                    });
                                                }
                                                return;
                                            }
                                            let Some(epoch) = lock(Some("limit swap".into()), Some(now_ms()))
                                                .ok()
                                                .and_then(|v| v.as_f64())
                                            else {
                                                rec_guard.finish();
                                                if !stop_changed(stop_gen) {
                                                    upd_swap(StatusEvent {
                                                        rotating: false,
                                                        recovering: Some(false),
                                                        attempt: None,
                                                        budget: None,
                                                        forever: false,
                                                        message: String::new(),
                                                        ip: None,
                                                    });
                                                }
                                                return;
                                            };
                                            if matches!(
                                                current_blocking_sessions(sc_swap.as_ref()).await,
                                                Some(ref b) if b.is_empty()
                                            ) {
                                                break epoch;
                                            }
                                            let _ = unlock_epoch(epoch);
                                        };
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        if update_watch_state(stop_gen, cancel_at, |g| g.swapped_at = now_ms()).is_none() {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        let init_msg = "Free limit reached, changing the IP while the chat waitsâ€¦".to_string();
                                        let _ = auto_status(init_msg.clone(), None, None);
                                        let forever = get_options().ok().and_then(|v| v["rotateForever"].as_bool()).unwrap_or(false);
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        upd_swap(StatusEvent {
                                            rotating: true,
                                            recovering: Some(true),
                                            attempt: Some(1),
                                            budget: None,
                                            forever,
                                            message: init_msg,
                                            ip: None,
                                        });
                                        let budget = get_options()
                                            .ok()
                                            .and_then(|v| v["attempts"].as_i64())
                                            .unwrap_or(15);
                                        let Some(base) = update_watch_state(stop_gen, cancel_at, |g| g.attempt_base) else {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        };
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        let r = rotate_until_answer_from(budget, base, cancel_at)
                                            .await
                                            .unwrap_or(Value::Null);
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        let next_base = if r["ok"].as_bool() == Some(true) {
                                            0
                                        } else {
                                            r["tries"].as_i64().unwrap_or(base).max(base)
                                        };
                                        // Only "rotate until it works" counts across retries; a
                                        // fixed budget restarts with its own 1..N on each call.
                                        let next_attempt_base = if forever { next_base } else { 0 };
                                        if update_watch_state(stop_gen, cancel_at, |g| g.attempt_base = next_attempt_base).is_none() {
                                            let _ = unlock_epoch(epoch);
                                            rec_guard.finish();
                                            return;
                                        }
                                        let _ = unlock_epoch(epoch);
                                        rec_guard.finish();
                                        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                                            return;
                                        }
                                        upd_swap(StatusEvent {
                                            rotating: false,
                                            recovering: Some(false),
                                            attempt: r["tries"].as_u64(),
                                            budget: None,
                                            forever: false,
                                            message: r["message"].as_str().unwrap_or("").into(),
                                            ip: r["ip"].as_str().map(ToOwned::to_owned),
                                        });
                                    });
                                }
                            }
                            if let Ok(parsed) = infinite_tokens::parse_sse_usage(block)
                                && let Some(sid) = parsed["sessionID"].as_str().filter(|s| !s.is_empty())
                            {
                                let ip = known_ip()
                                    .ok()
                                    .and_then(|v| v.as_str().map(ToOwned::to_owned))
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| "unknown".into());
                                if let Ok(r) = infinite_tokens::tracker_record_usage(
                                    tracker_id() as f64,
                                    token_store_file(),
                                    Some(token_db_file()),
                                    sid.to_string(),
                                    parsed["tokens"].clone(),
                                    ip,
                                ) && r["dirty"].as_bool() == Some(true)
                                {
                                    flush_tokens();
                                }
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// Schedules at most one delayed retry task at a time so overlapping limit events cannot stack
/// back-to-back rotations during a cooldown window.
static RETRY_SEQ: AtomicU64 = AtomicU64::new(0);

fn spawn_retry_later(
    sidecar_url: Arc<dyn Fn() -> Option<(String, Option<String>)> + Send + Sync>,
    restart_sidecar: RestartSidecarFn,
    on_update: OnStatusFn,
    command_cli: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    cancel_at: u64,
    stop_gen: u64,
    delay_ms: u64,
) {
    if stop_changed(stop_gen) {
        return;
    }
    let timer_id = RETRY_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut g = wst_lock();
        if g.retry_scheduled || stop_changed(stop_gen) {
            return;
        }
        g.retry_scheduled = true;
        g.retry_token = timer_id;
    }
    runtime().spawn(retry_later(
        sidecar_url,
        restart_sidecar,
        on_update,
        command_cli,
        cancel_at,
        stop_gen,
        timer_id,
        delay_ms,
    ));
}

/// The delayed retry, boxed with an explicit `Send` type: spawning `trigger_rotate_async` from
/// inside itself is a type cycle the compiler cannot prove `Send` through.
fn retry_later(
    sidecar_url: Arc<dyn Fn() -> Option<(String, Option<String>)> + Send + Sync>,
    restart_sidecar: RestartSidecarFn,
    on_update: OnStatusFn,
    command_cli: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    cancel_at: u64,
    stop_gen: u64,
    timer_id: u64,
    delay_ms: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    struct ClearScheduled(u64);
    impl Drop for ClearScheduled {
        fn drop(&mut self) {
            clear_retry_scheduled(&mut wst_lock(), self.0);
        }
    }
    Box::pin(async move {
        let guard = ClearScheduled(timer_id);
        let mut waited = 0u64;
        while waited < delay_ms {
            if stop_changed(stop_gen)
                || rotation_cancelled(cancel_at)
                || pending_is_empty()
                || !rotation_route_available()
            {
                return;
            }
            let step = (delay_ms - waited).min(500);
            tokio::time::sleep(Duration::from_millis(step)).await;
            waited += step;
        }
        drop(guard);
        if stop_changed(stop_gen)
            || rotation_cancelled(cancel_at)
            || pending_is_empty()
            || !rotation_route_available()
        {
            clear_status_if_idle(&on_update);
            return;
        }
        trigger_rotate_async(
            "free limit still reached".into(),
            String::new(),
            false,
            sidecar_url,
            restart_sidecar,
            on_update,
            command_cli,
            stop_gen,
            cancel_at,
        )
        .await;
    })
}

fn clear_retry_scheduled(g: &mut WatchState, timer_id: u64) {
    if g.retry_token == timer_id {
        g.retry_scheduled = false;
        g.retry_token = 0;
    }
}

fn is_limit_reason(why: &str) -> bool {
    let lower = why.to_ascii_lowercase();
    lower.contains("limit")
}

enum TurnDecision {
    Abort,
    Run(Option<super::engine::RecoveryGuard>),
}

enum RetryStep {
    RetryMs(u64),
    Stop,
    Proceed(Option<super::engine::RecoveryGuard>),
}

/// Drives the retry sleep iteratively so long waits keep O(1) stack depth.
async fn run_turn_loop<F>(
    mut step: F,
    mut session_id: String,
    mut from_stream: bool,
    stop_gen: u64,
    cancel_at: u64,
) -> TurnDecision
where
    F: FnMut(&str, bool) -> RetryStep,
{
    loop {
        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
            return TurnDecision::Abort;
        }
        match step(&session_id, from_stream) {
            RetryStep::Stop => return TurnDecision::Abort,
            RetryStep::Proceed(guard) => return TurnDecision::Run(guard),
            RetryStep::RetryMs(retry_ms) => {
                let wait_ms = retry_ms.max(1);
                let mut elapsed = 0u64;
                while elapsed < wait_ms {
                    if stop_changed(stop_gen)
                        || rotation_cancelled(cancel_at)
                        || pending_is_empty()
                    {
                        return TurnDecision::Abort;
                    }
                    let chunk = (wait_ms - elapsed).min(250);
                    tokio::time::sleep(Duration::from_millis(chunk)).await;
                    elapsed += chunk;
                }
                if stop_changed(stop_gen)
                    || rotation_cancelled(cancel_at)
                    || pending_is_empty()
                {
                    return TurnDecision::Abort;
                }
                session_id.clear();
                from_stream = false;
            }
        }
    }
}

/// Waits iteratively until `decide()` clears a watch-triggered rotation or cancels it.
///
/// Running this as a `loop` instead of recursive `Box::pin(...).await` keeps the Tokio worker
/// stack at O(1) depth: previously, holding the engine lock for ~13+ minutes stacked ~390 nested
/// `Future::poll` frames on a 2 MB Windows thread stack and crashed with `0xC00000FD`.
async fn await_rotation_turn(
    why: &str,
    session_id: String,
    from_stream: bool,
    on_update: &OnStatusFn,
    stop_gen: u64,
    cancel_at: u64,
) -> TurnDecision {
    run_turn_loop(
        move |sid, from_s| {
            if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                return RetryStep::Stop;
            }
            let now = now_ms();
            if !sid.is_empty()
                && super::engine::is_session_blocked(sid, from_s, Some(now))
                    .ok()
                    .and_then(|v| v.as_bool())
                    == Some(true)
            {
                return RetryStep::Stop;
            }
            let opts = get_options().unwrap_or(Value::Null);
            let auto_route = opts["autoRoute"].as_bool().unwrap_or(false);
            let mode = get_mode()
                .ok()
                .and_then(|v| v.as_str().map(ToOwned::to_owned))
                .unwrap_or_default();
            if !route_available_for(opts["auto"].as_bool() == Some(true), &mode) {
                return RetryStep::Stop;
            }
            if !sid.is_empty() {
                if !pending_insert_for(sid, stop_gen) {
                    return RetryStep::Stop;
                }
                // A new limit event starts a new round of automatic retries.
                if update_watch_state(stop_gen, cancel_at, |g| g.retries = 0).is_none() {
                    return RetryStep::Stop;
                }
            }
            let Some((last, streak, cooldown_until, cooldown_mode)) =
                update_watch_state(stop_gen, cancel_at, |g| {
                    if now - g.last > 180_000.0 {
                        g.streak = 0;
                    }
                    (g.last, g.streak, g.cooldown_until, g.cooldown_mode.clone())
                })
            else {
                return RetryStep::Stop;
            };
            if is_limit_reason(why) {
                let warp_rem_ms = if mode == "WARP" && !auto_route {
                    super::engine::warp_registration_blocked_remaining_ms()
                } else {
                    0
                };
                let cool_rem_ms = if now < cooldown_until
                    && (cooldown_mode.is_empty() || cooldown_mode == mode)
                {
                    (cooldown_until - now) as u64
                } else {
                    0
                };
                let wait_ms = warp_rem_ms.max(cool_rem_ms);
                if wait_ms > 0 {
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        return RetryStep::Stop;
                    }
                    let msg = if warp_rem_ms > 0 {
                        let mins = warp_rem_ms.div_ceil(60_000).max(1);
                        format!(
                            "Cloudflare is refusing new WARP registrations (HTTP 429). Waiting ~{mins} min before retrying; switch to Psiphon or Lantern to rotate now."
                        )
                    } else {
                        let secs = wait_ms.div_ceil(1_000).max(1);
                        format!("Waiting {secs}s before retrying exit IP rotationâ€¦")
                    };
                    let _ = auto_status(msg.clone(), None, None);
                    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                        return RetryStep::Stop;
                    }
                    on_update(StatusEvent {
                        rotating: false,
                        recovering: Some(true),
                        message: msg,
                        ..Default::default()
                    });
                    return RetryStep::RetryMs(wait_ms.min(LIMIT_RETRY_MS));
                }
            }
            let locked = super::engine::lock_holder(Some(now))
                .ok()
                .and_then(|v| v.as_str().map(|s| !s.is_empty()))
                .unwrap_or(false);
            let decision = decide(serde_json::json!({
                "now": now,
                "last": last,
                "streak": streak,
                "locked": locked,
                "pending": !pending_is_empty(),
            }))
            .unwrap_or(Value::Null);
            if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                return RetryStep::Stop;
            }
            if decision["pause"].as_bool() == Some(true) {
                let msg =
                    "auto-rotate paused: 10 rotations in a row, it tries again in 3 minutes"
                        .to_string();
                let _ = auto_status(msg.clone(), None, None);
                if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                    return RetryStep::Stop;
                }
                on_update(StatusEvent {
                    rotating: false,
                    recovering: Some(true),
                    message: msg,
                    ..Default::default()
                });
            }
            if let Some(retry_ms) = decision["retryMs"].as_f64() {
                return RetryStep::RetryMs(retry_ms.max(100.0) as u64);
            }
            if decision["run"].as_bool() != Some(true) {
                return RetryStep::Stop;
            }
            if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
                return RetryStep::Stop;
            }
            RetryStep::Proceed(is_limit_reason(why).then(RecoveryGuard::enter))
        },
        session_id,
        from_stream,
        stop_gen,
        cancel_at,
    )
    .await
}

async fn trigger_rotate_async(
    why: String,
    session_id: String,
    from_stream: bool,
    sidecar_url: Arc<dyn Fn() -> Option<(String, Option<String>)> + Send + Sync>,
    restart_sidecar: RestartSidecarFn,
    on_update: OnStatusFn,
    _command_cli: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    stop_gen: u64,
    cancel_at: u64,
) {
    if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
        return;
    }
    if is_limit_reason(&why) && !session_id.is_empty()
        && !mark_limit_waiting_session_gated(&session_id, stop_gen)
    {
        return;
    }
    let rec_guard = match await_rotation_turn(
        &why,
        session_id,
        from_stream,
        &on_update,
        stop_gen,
        cancel_at,
    )
    .await
    {
        TurnDecision::Abort => {
            clear_status_if_idle(&on_update);
            return;
        }
        TurnDecision::Run(guard) => {
            if stop_changed(stop_gen) {
                if let Some(g) = guard {
                    g.finish();
                }
                return;
            }
            guard
        }
    };
    let epoch = loop {
        if stop_changed(stop_gen) {
            if let Some(g) = rec_guard {
                g.finish();
            }
            return;
        }
        if is_limit_reason(&why) {
            let safe = wait_for_other_sessions(&sidecar_url, &on_update, cancel_at, true).await;
            if stop_changed(stop_gen) {
                if let Some(g) = rec_guard {
                    g.finish();
                }
                return;
            }
            if !safe {
                if let Some(g) = rec_guard {
                    g.finish();
                }
                on_update(StatusEvent {
                    rotating: false,
                    recovering: Some(false),
                    ..Default::default()
                });
                return;
            }
        }
        let Some(epoch) = lock(Some("auto-rotate".into()), Some(now_ms()))
            .ok()
            .and_then(|v| v.as_f64())
        else {
            if let Some(g) = rec_guard {
                g.finish();
            }
            // Lost the lock race after `await_rotation_turn` cleared us: retry shortly instead of
            // leaving waiting chats stuck in `pending` until another limit event arrives.
            if !pending_is_empty() && !rotation_cancelled(cancel_at) && !stop_changed(stop_gen) {
                spawn_retry_later(
                    sidecar_url,
                    restart_sidecar,
                    on_update,
                    _command_cli,
                    cancel_at,
                    stop_gen,
                    2_000,
                );
            }
            return;
        };
        if stop_changed(stop_gen) {
            let _ = unlock_epoch(epoch);
            if let Some(g) = rec_guard {
                g.finish();
            }
            return;
        }
        if !is_limit_reason(&why)
            || matches!(current_blocking_sessions(sidecar_url.as_ref()).await, Some(ref b) if b.is_empty())
        {
            break epoch;
        }
        let _ = unlock_epoch(epoch);
    };
    if stop_changed(stop_gen) {
        let _ = unlock_epoch(epoch);
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    }
    let now = now_ms();
    if update_watch_state(stop_gen, cancel_at, |g| {
        g.last = now;
        g.streak += 1;
    })
    .is_none()
    {
        let _ = unlock_epoch(epoch);
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    }
    let start_msg = format!("{why}, changing the IPâ€¦");
    let _ = auto_status(start_msg.clone(), None, None);
    let opts = get_options().unwrap_or(Value::Null);
    let budget = opts["attempts"].as_i64().unwrap_or(15);
    let forever = opts["rotateForever"].as_bool().unwrap_or(false);
    if stop_changed(stop_gen) {
        let _ = unlock_epoch(epoch);
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    }
    on_update(StatusEvent {
        rotating: true,
        recovering: Some(is_limit_reason(&why)),
        attempt: Some(1),
        budget: (!forever).then_some(budget.max(1) as u64),
        forever,
        message: start_msg,
        ip: None,
    });
    // A new address is only worth resuming the chat on when the free model really answers on it;
    // an address that still says "limit" is spent, so the next one is tried before the wait ends.
    let Some(base) = update_watch_state(stop_gen, cancel_at, |g| g.attempt_base) else {
        let _ = unlock_epoch(epoch);
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    };
    let res = rotate_until_answer_from(budget, base, cancel_at).await;
    let _ = unlock_epoch(epoch);
    if stop_changed(stop_gen) {
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    }
    if update_watch_state(stop_gen, cancel_at, |g| g.last = now_ms()).is_none() {
        if let Some(g) = rec_guard {
            g.finish();
        }
        return;
    }
    let (r, err_msg) = match res {
        Ok(v) => (v, None),
        Err(e) => (Value::Null, Some(e)),
    };
    // A rotation that found no working address is not a reason to wake the chats: they would each
    // drain on the same spent IP and fail with the free limit. They stay pending, and since a
    // waiting chat sends no new limit event, the rotation itself is tried again a little later.
    if r["ok"].as_bool() != Some(true) {
        let cur_mode = get_mode()
            .ok()
            .and_then(|v| v.as_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let rate_limited = r["rateLimited"].as_bool() == Some(true);
        let wait_ms = if rate_limited && cur_mode == "WARP" {
            let rem = super::engine::warp_registration_blocked_remaining_ms();
            if rem > 0 {
                rem.min(LIMIT_RETRY_MS)
            } else {
                LIMIT_RETRY_MS
            }
        } else {
            LIMIT_RETRY_MS
        };
        let again = update_watch_state(stop_gen, cancel_at, |g| {
            g.attempt_base = if forever {
                r["tries"].as_i64().unwrap_or(base).max(base)
            } else {
                0
            };
            let again = should_retry(&r, !pending_is_empty(), g.retries, forever);
            if again {
                g.retries += 1;
                g.cooldown_until = now_ms() + wait_ms as f64;
                g.cooldown_mode = cur_mode.clone();
            } else if rate_limited {
                g.cooldown_until = now_ms() + wait_ms as f64;
                g.cooldown_mode = cur_mode.clone();
            }
            again
        });
        if let Some(g) = rec_guard {
            g.finish();
        }
        let Some(again) = again else {
            return;
        };
        if stop_changed(stop_gen) {
            return;
        }
        if again {
            if stop_changed(stop_gen) {
                return;
            }
            let raw_msg = r["message"].as_str().unwrap_or("");
            let retry_lbl = if wait_ms >= 60_000 {
                let mins = wait_ms.div_ceil(60_000);
                if mins == 1 {
                    "1 minute".to_string()
                } else {
                    format!("{mins} minutes")
                }
            } else {
                format!("{}s", wait_ms.div_ceil(1_000).max(1))
            };
            let msg = if rate_limited && !raw_msg.is_empty() {
                format!("{raw_msg} (retrying in {retry_lbl})")
            } else if let Some(e) = err_msg.as_deref().filter(|s| !s.is_empty()) {
                format!("{e} â€” trying again in {retry_lbl}")
            } else {
                format!("no working address yet; waiting chats stay paused, trying again in {retry_lbl}")
            };
            let _ = auto_status(msg.clone(), None, None);
            if stop_changed(stop_gen) {
                return;
            }
            on_update(StatusEvent {
                rotating: false,
                recovering: Some(true),
                attempt: r["tries"].as_u64(),
                budget: (!forever).then_some(budget.max(1) as u64),
                forever,
                message: msg,
                ip: r["ip"].as_str().map(ToOwned::to_owned),
            });
            spawn_retry_later(
                sidecar_url,
                restart_sidecar,
                on_update,
                _command_cli,
                cancel_at,
                stop_gen,
                wait_ms,
            );
        } else {
            if update_watch_state(stop_gen, cancel_at, |g| g.attempt_base = 0).is_none() {
                return;
            }
            let msg = if !r.is_null() {
                r["message"].as_str().unwrap_or("").to_string()
            } else {
                err_msg.unwrap_or_default()
            };
            on_update(StatusEvent {
                rotating: false,
                recovering: Some(false),
                attempt: r["tries"].as_u64(),
                budget: (!forever).then_some(budget.max(1) as u64),
                forever,
                message: msg,
                ip: r["ip"].as_str().map(ToOwned::to_owned),
            });
        }
        return;
    }
    if let Some(g) = rec_guard {
        g.finish();
    }
    if stop_changed(stop_gen) {
        return;
    }
    if let Some(hook) = LIMIT_RECOVERED.get() {
        hook(&r);
    }
    if stop_changed(stop_gen) {
        return;
    }
    if !r.is_null() {
        if stop_changed(stop_gen) || rotation_cancelled(cancel_at) {
            return;
        }
        on_update(StatusEvent {
            rotating: false,
            recovering: Some(false),
            attempt: r["tries"].as_u64(),
            budget: (!forever).then_some(budget.max(1) as u64),
            forever,
            message: r["message"].as_str().unwrap_or("").into(),
            ip: r["ip"].as_str().map(ToOwned::to_owned),
        });
    }
    if update_watch_state(stop_gen, cancel_at, |g| {
        g.retries = 0;
        g.attempt_base = 0;
        g.cooldown_until = 0.0;
        g.cooldown_mode.clear();
    })
    .is_none()
    {
        return;
    }
    let mode = get_mode().ok().and_then(|v| v.as_str().map(ToOwned::to_owned)).unwrap_or_default();
    if mode != "WARP" && mode != "PROXY" {
        restart_sidecar();
    }
    for sid in pending_take_all() {
        if stop_changed(stop_gen) {
            break;
        }
        // A restarted sidecar publishes a new address and password a moment later, and a chat that
        // never woke must stay queued: nothing else triggers another rotation for it.
        let mut woke = false;
        for _ in 0..3 {
            if stop_changed(stop_gen) {
                break;
            }
            if let Some((url, pass)) = sidecar_url() {
                let _ = set_sidecar(Some(url), pass);
            }
            if resume_session(sid.clone()).await.unwrap_or(Value::Bool(false)).as_bool() == Some(true) {
                woke = true;
                break;
            }
            for _ in 0..8 {
                if stop_changed(stop_gen) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        if !woke && !stop_changed(stop_gen) {
            let _ = pending_insert_for(&sid, stop_gen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT_RETRIES, should_retry, take_block};
    use serde_json::json;

    #[test]
    fn a_failed_rotation_is_retried_only_while_chats_wait() {
        let failed = json!({ "ok": false });
        assert!(should_retry(&failed, true, 0, false));
        assert!(!should_retry(&failed, false, 0, false), "no chat waits");
        assert!(!should_retry(&failed, true, LIMIT_RETRIES, false), "retries used up");
        assert!(
            should_retry(&failed, true, LIMIT_RETRIES, true),
            "rotateForever keeps retrying while chats wait"
        );
        assert!(
            !should_retry(&json!({ "ok": false, "superseded": true }), true, 0, true),
            "None cut in"
        );
        assert!(
            !should_retry(&json!({ "ok": false, "stopped": true }), true, 0, true),
            "user stopped"
        );
        assert!(
            should_retry(&serde_json::Value::Null, true, 0, false),
            "an error result is retried too"
        );
    }

    #[test]
    fn a_chunk_split_inside_a_character_keeps_the_event() {
        // A chunk can end between the two bytes of `Ã±`. Decoding the chunk on its own put U+FFFD
        // there, the block became invalid JSON and the limit it carried was dropped without a word.
        let event = "data: {\"t\":\"Ã±\"}\n\n".as_bytes();
        // Ends right after the 0xC3 that opens `Ã±`, i.e. between its two bytes.
        let split = event.iter().position(|b| *b == 0xC3).expect("Ã± is there") + 1;
        let mut buffer = Vec::new();

        let mut search_from = 0usize;
        buffer.extend_from_slice(&event[..split]);
        assert!(take_block(&mut buffer, &mut search_from).is_none(), "no terminator yet");

        buffer.extend_from_slice(&event[split..]);
        let block = take_block(&mut buffer, &mut search_from).expect("the block is complete now");
        assert_eq!(block, "data: {\"t\":\"Ã±\"}");
        assert!(take_block(&mut buffer, &mut search_from).is_none(), "buffer drained");
    }

    #[test]
    fn retry_loop_runs_hundreds_of_waits_on_a_small_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                super::pending_insert("ses_retry_stack_test");
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let mut count = 0usize;
                let decision = rt.block_on(super::run_turn_loop(
                    |_sid, _from| {
                        count += 1;
                        if count <= 600 {
                            super::RetryStep::RetryMs(1)
                        } else {
                            super::RetryStep::Proceed(None)
                        }
                    },
                    "ses_retry_stack_test".into(),
                    true,
                    super::stop_generation(),
                    super::rotate_cancel_token(),
                ));
                let _ = super::pending_take_all();
                assert_eq!(count, 601);
                assert!(matches!(decision, super::TurnDecision::Run(None)));
            })
            .unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn route_availability_excludes_none_and_auto_off() {
        assert!(super::route_available_for(true, "WARP"));
        assert!(super::route_available_for(true, "PSIPHON"));
        assert!(!super::route_available_for(true, "NONE"));
        assert!(!super::route_available_for(false, "WARP"));
        assert!(!super::route_available_for(true, ""));
    }

    #[test]
    fn marked_limit_session_is_not_an_active_blocker() {
        let sid = "ses_limit_self_test";
        super::mark_limit_waiting_session(sid);
        let retrying = super::snapshot_limit_retry_sessions();
        assert!(retrying.contains(sid));
        let active = vec![sid.to_string(), "ses_other".to_string()];
        let blocking = super::blocking_active_sessions(&active, |_| false, &retrying);
        assert_eq!(blocking, vec!["ses_other".to_string()]);
        super::note_limit_retry_session(sid, false);
    }

    #[test]
    fn active_sessions_filter_excludes_probes_pending_and_limit_retries() {
        use std::collections::HashSet;
        let active = vec![
            "ses_keep_running".to_string(),
            "ses_probe_abc123".to_string(),
            "ses_waiting_pending".to_string(),
            "ses_waiting_retry".to_string(),
            "ses_other_running".to_string(),
        ];
        let mut retry = HashSet::new();
        retry.insert("ses_waiting_retry".to_string());
        let blocking = super::blocking_active_sessions(
            &active,
            |id| id == "ses_waiting_pending",
            &retry,
        );
        assert_eq!(
            blocking,
            vec!["ses_keep_running".to_string(), "ses_other_running".to_string()]
        );
    }

    #[test]
    fn parses_active_session_ids_and_sse_meta() {
        let body = json!({
            "data": {
                "ses_a": { "type": "running" },
                "ses_b": { "type": "running" }
            }
        });
        let mut ids = super::parse_active_session_ids(&body);
        ids.sort();
        assert_eq!(ids, vec!["ses_a".to_string(), "ses_b".to_string()]);
        assert!(super::parse_active_session_ids(&json!({})).is_empty());

        let block = "data: {\"type\":\"session.retry.scheduled\",\"data\":{\"sessionID\":\"ses_x\",\"error\":{\"type\":\"provider.free-limit\"}}}";
        assert_eq!(
            super::sse_event_meta(block),
            Some(("session.retry.scheduled".to_string(), Some("ses_x".to_string())))
        );
        let prop_block = "data: {\"type\":\"session.execution.succeeded\",\"properties\":{\"sessionID\":\"ses_y\"}}";
        assert_eq!(
            super::sse_event_meta(prop_block),
            Some(("session.execution.succeeded".to_string(), Some("ses_y".to_string())))
        );
    }

    #[test]
    fn stop_reset_fields_zero_every_watch_value() {
        let mut g = super::WatchState {
            last: 123.5,
            streak: 4,
            swapped_at: 456.0,
            retries: 2,
            cooldown_until: 789.0,
            cooldown_mode: "WARP".into(),
            retry_scheduled: true,
            attempt_base: 5,
            retry_token: 11,
        };
        super::reset_watch_fields(&mut g);
        assert_eq!(g.last, 0.0);
        assert_eq!(g.streak, 0);
        assert_eq!(g.swapped_at, 0.0);
        assert_eq!(g.retries, 0);
        assert_eq!(g.cooldown_until, 0.0);
        assert!(g.cooldown_mode.is_empty());
        assert!(!g.retry_scheduled);
        assert_eq!(g.attempt_base, 0);
        assert_eq!(g.retry_token, 0);
    }

    #[test]
    fn stale_retry_timer_cannot_clear_a_newer_claim() {
        let mut g = super::WatchState {
            last: 0.0,
            streak: 0,
            swapped_at: 0.0,
            retries: 0,
            cooldown_until: 0.0,
            cooldown_mode: String::new(),
            retry_scheduled: true,
            attempt_base: 0,
            retry_token: 7,
        };
        super::clear_retry_scheduled(&mut g, 6);
        assert!(g.retry_scheduled);
        assert_eq!(g.retry_token, 7);
        super::clear_retry_scheduled(&mut g, 7);
        assert!(!g.retry_scheduled);
        assert_eq!(g.retry_token, 0);
    }

    #[test]
    fn swap_claim_only_releases_its_own_token() {
        use std::sync::atomic::Ordering;
        super::LIMIT_SWAP_TOKEN.store(9002, Ordering::Release);
        {
            let _claim = super::SwapClaim(9001);
        }
        assert_eq!(super::LIMIT_SWAP_TOKEN.load(Ordering::Acquire), 9002);
        {
            let _claim = super::SwapClaim(9002);
        }
        assert_eq!(super::LIMIT_SWAP_TOKEN.load(Ordering::Acquire), 0);
    }

    #[test]
    fn update_watch_state_rejects_stale_generation_and_cancel_token() {
        let stop_gen = super::stop_generation();
        let tok = super::rotate_cancel_token();
        let mut called = false;
        assert!(
            super::update_watch_state(stop_gen ^ 1, tok, |_| {
                called = true;
            })
            .is_none()
        );
        assert!(!called);
        let mut called = false;
        assert!(
            super::update_watch_state(stop_gen, tok ^ 1, |_| {
                called = true;
            })
            .is_none()
        );
        assert!(!called);
        assert!(super::update_watch_state(stop_gen, tok, |g| g.retries).is_some());
    }

    #[test]
    fn mark_limit_waiting_session_gated_rejects_stale_generation() {
        let sid = "ses_stale_limit_gate_test";
        let stale_gen = super::stop_generation() ^ 1;
        assert!(!super::mark_limit_waiting_session_gated(sid, stale_gen));
        assert!(!super::snapshot_limit_retry_sessions().contains(sid));
    }

    #[test]
    fn run_turn_loop_aborts_stale_stop_generation_without_work() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut calls = 0usize;
        let decision = rt.block_on(super::run_turn_loop(
            |_sid, _from| {
                calls += 1;
                super::RetryStep::Proceed(None)
            },
            "ses_stale_loop_test".into(),
            true,
            super::stop_generation() ^ 1,
            super::rotate_cancel_token(),
        ));
        assert!(matches!(decision, super::TurnDecision::Abort));
        assert_eq!(calls, 0);
    }
}