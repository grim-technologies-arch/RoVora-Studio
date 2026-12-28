//! OpenCode adapter: runs the installed `opencode-cli serve` sidecar over its HTTP API and
//! embeds OpenCode Infinite's own `infinite-core` engine for free-limit rotation and auto-resume.
//!
//! The server is shared by every RoVora chat in this process and its endpoint/password stay fixed
//! for the process lifetime, so infinite-core's global sidecar registration never goes stale.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use futures_util::StreamExt;
use infinite_core::engine::StatusEvent;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use rovora_contracts::{AgentEvent, Decision, ModelInfo, Usage, text_at};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use crate::{Config, Turn, clip};

const LIMIT_ERROR: &str = "provider.free-limit";
const SERVER_USER: &str = "opencode";

fn auth_headers(password: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{SERVER_USER}:{password}"));
    if let Ok(value) = HeaderValue::from_str(&format!("Basic {token}")) {
        headers.insert(AUTHORIZATION, value);
    }
    headers
}

// ---------------------------------------------------------------------------
// Shared server process
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Endpoint {
    base: String,
    password: String,
    port: u16,
}

struct RunningServer {
    child: Child,
}

static SERVER: OnceLock<Mutex<Option<RunningServer>>> = OnceLock::new();
static ENDPOINT: OnceLock<Endpoint> = OnceLock::new();
static BIN: OnceLock<PathBuf> = OnceLock::new();
static WATCH_TX: OnceLock<broadcast::Sender<StatusEvent>> = OnceLock::new();
static HOST_READY: OnceLock<()> = OnceLock::new();
static WATCH_READY: OnceLock<()> = OnceLock::new();
static PREPARE_READY: OnceLock<()> = OnceLock::new();
static MODEL_WATCHERS: OnceLock<Mutex<Vec<async_channel::Sender<Vec<ModelInfo>>>>> = OnceLock::new();

/// The app listens here for the provider-wide model list as OpenCode changes it, even when no
/// chat is open. Senders whose receiver was dropped are forgotten on the next publish.
pub(crate) fn watch_models(sender: async_channel::Sender<Vec<ModelInfo>>) {
    let watchers = MODEL_WATCHERS.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut list) = watchers.lock() {
        list.push(sender);
    }
}

fn publish_models(models: &[ModelInfo]) {
    let Some(watchers) = MODEL_WATCHERS.get() else { return };
    let Ok(mut list) = watchers.lock() else { return };
    list.retain(|sender| sender.try_send(models.to_vec()).is_ok() || !sender.is_closed());
}

fn server_slot() -> &'static Mutex<Option<RunningServer>> {
    SERVER.get_or_init(|| Mutex::new(None))
}

fn endpoint() -> &'static Endpoint {
    ENDPOINT.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").ok();
        let port = listener.as_ref().and_then(|l| l.local_addr().ok()).map_or(39731, |a| a.port());
        drop(listener);
        Endpoint { base: format!("http://127.0.0.1:{port}"), password: random_password(), port }
    })
}

fn random_password() -> String {
    let mut x = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0x9e3779b97f4a7c15u64, |d| d.as_nanos() as u64)
        ^ ((std::process::id() as u64) << 32)
        ^ (&ENDPOINT as *const _ as usize as u64);
    let mut out = String::with_capacity(40);
    for _ in 0..20 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!("{:02x}", (x & 0xff) as u8));
    }
    out
}

fn log_file() -> PathBuf {
    std::env::temp_dir().join("rovora-opencode-server.log")
}

fn log_tail() -> String {
    let text = std::fs::read_to_string(log_file()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().filter(|l| !l.trim().is_empty()).take(4).collect();
    let mut lines = lines;
    lines.reverse();
    lines.join(" | ")
}

fn init_host(install: &crate::Install) -> Result<(), String> {
    HOST_READY.get_or_init(|| {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("rovora-appdata"));
        // Share the Rune install's saved settings and token store, exactly as OpenCode Infinite Rune keeps them.
        let user_data = appdata.join("rune-opencode");
        let state_dir = user_data.join("infinite");
        let resources = install.path.parent().map(Path::to_path_buf);
        infinite_core::host::set_host_paths(infinite_core::host::HostPaths {
            user_data_dir: Some(user_data),
            resources_dir: resources,
            app_path: None,
            state_dir: Some(state_dir),
            data_dir: None,
            config_dir: None,
        });
        let _ = infinite_core::watch::runtime().block_on(infinite_core::providers::ensure_providers());
    });
    BIN.get_or_init(|| install.path.clone());
    Ok(())
}

fn merged_no_proxy(envs: &[(String, String)]) -> String {
    // Upstream's `apply_loopback_no_proxy`: keep the user's entries and add loopback.
    let inherited = [
        std::env::var("NO_PROXY").unwrap_or_default(),
        std::env::var("no_proxy").unwrap_or_default(),
    ];
    let engine = envs.iter().rev().find(|(k, _)| k == "NO_PROXY").map(|(_, v)| v.as_str()).unwrap_or("");
    let mut seen = std::collections::BTreeSet::new();
    let mut merged: Vec<&str> = Vec::new();
    for source in [inherited[0].as_str(), inherited[1].as_str(), engine, "127.0.0.1,localhost,::1"] {
        for entry in source.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(entry) {
                merged.push(entry);
            }
        }
    }
    merged.join(",")
}

fn service_env_map() -> Result<Vec<(String, String)>, String> {
    let value = infinite_core::engine::service_env().map_err(|e| format!("OpenCode Infinite engine could not prepare its proxy: {e}"))?;
    let mut envs: Vec<(String, String)> = value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().filter(|s| !s.is_empty()).map(|s| (k.clone(), s.to_string())))
        .collect();
    let has = |envs: &[(String, String)], key: &str| envs.iter().any(|(k, _)| k == key);
    // An inherited OPENCODE_CONFIG_CONTENT makes the engine skip building its own; rebuild it so a
    // RoVora started from an OpenCode shell still gets the context limits.
    if !has(&envs, "OPENCODE_CONFIG_CONTENT") {
        let cfg = serde_json::json!({
            "providers": {
                "opencode": {
                    "models": {
                        "deepseek-v4.1-flash-free": { "limit": { "context": 262_144 } },
                        "nemotron-3.5-lightning-free": { "limit": { "context": 490_000 } },
                        "big-pickle": { "limit": { "context": 305_000, "input": 305_000 } },
                    }
                }
            }
        });
        envs.push(("OPENCODE_CONFIG_CONTENT".into(), cfg.to_string()));
    }
    // The overrides the upstream desktop host puts on its sidecar (shell_env.rs:apply_service_overrides).
    envs.push(("OPENCODE_EXPERIMENTAL_ICON_DISCOVERY".into(), "true".into()));
    envs.push(("OPENCODE_EXPERIMENTAL_FILEWATCHER".into(), "true".into()));
    envs.push(("OPENCODE_CLIENT".into(), "desktop".into()));
    if !cfg!(debug_assertions) {
        let current = std::env::var("OPENCODE_FLAGS").unwrap_or_default();
        let mut flags: Vec<String> = current.split(',').map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect();
        // Release builds ship with this disabled, as the desktop host does.
        if !flags.iter().any(|f| f == "-google_ai_plan") {
            flags.push("-google_ai_plan".into());
        }
        envs.push(("OPENCODE_FLAGS".into(), flags.join(",")));
    }
    let no_proxy = merged_no_proxy(&envs);
    envs.retain(|(k, _)| k != "NO_PROXY" && k != "no_proxy");
    envs.push(("NO_PROXY".into(), no_proxy.clone()));
    envs.push(("no_proxy".into(), no_proxy));
    Ok(envs)
}

const MANAGED_ENV: &[&str] = &[
    "OPENCODE_CONFIG_CONTENT",
    // Never set here. Listed so that one from the environment is not passed on.
    "OPENCODE_INFINITE_AUTO_JB_FILE",
    "OPENCODE_INFINITE_FREE_RETRY",
    "OPENCODE_DISABLE_CHANNEL_DB",
    "OPENCODE_NATIVE_DIR",
    "OPENCODE_CLIENT",
    "OPENCODE_EXPERIMENTAL_ICON_DISCOVERY",
    "OPENCODE_EXPERIMENTAL_FILEWATCHER",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "http_proxy",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
];

fn spawn_server(bin: &Path, port: u16, password: &str, envs: &[(String, String)]) -> Result<Child, String> {
    let mut command = rovora_process::command(bin);
    command.arg("serve").arg("--hostname").arg("127.0.0.1").arg("--port").arg(port.to_string());
    command.current_dir(std::env::temp_dir());
    command.env("OPENCODE_SERVER_PASSWORD", password);
    // A parent OpenCode/desktop shell may carry stale copies; the engine's values always win.
    for key in MANAGED_ENV {
        command.env_remove(key);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_file()).ok();
    match log {
        Some(file) => {
            if let Ok(err) = file.try_clone() {
                command.stdout(Stdio::from(file)).stderr(Stdio::from(err));
            } else {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        None => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    let child = command.spawn().map_err(|e| format!("Could not start OpenCode: {e}"))?;
    hand_to_job(&child);
    Ok(child)
}

fn wait_for_server(base: &str, password: &str, child: &mut Child, timeout: Duration) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(800))
        .build()
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let url = format!("{base}/api/info");
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let tail = log_tail();
            return Err(if tail.is_empty() { format!("OpenCode stopped while starting ({status})") } else { format!("OpenCode stopped while starting ({status}): {tail}") });
        }
        if client.get(&url).basic_auth(SERVER_USER, Some(password)).send().is_ok_and(|r| r.status().is_success()) {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            let tail = log_tail();
            return Err(if tail.is_empty() { "OpenCode did not answer within 30 seconds".into() } else { format!("OpenCode did not answer within 30 seconds: {tail}") });
        }
        thread::sleep(Duration::from_millis(120));
    }
}

/// Keeps the shared OpenCode server from outliving RoVora Studio. The job handle is never
/// closed on purpose: Windows closes it when this process exits and then ends every server
/// spawned into it, including an unexpected exit.
#[cfg(windows)]
fn hand_to_job(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(handle);
            return 0;
        }
        handle as isize
    });
    if job == 0 {
        return;
    }
    unsafe {
        AssignProcessToJobObject(job as HANDLE, child.as_raw_handle() as HANDLE);
    }
}

#[cfg(not(windows))]
fn hand_to_job(_child: &Child) {}

fn server_alive(ep: &Endpoint) -> bool {
    let Ok(client) = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_millis(600)).build() else { return false };
    client.get(format!("{}/api/info", ep.base)).basic_auth(SERVER_USER, Some(&ep.password)).send().is_ok_and(|r| r.status().is_success())
}

fn kill_server(slot: &mut Option<RunningServer>) {
    if let Some(mut running) = slot.take() {
        let _ = running.child.kill();
        let _ = running.child.wait();
    }
}

fn start_server_now(ep: &Endpoint) -> Result<(), String> {
    let bin = BIN.get().cloned().ok_or("OpenCode's path was not recorded")?;
    let envs = service_env_map()?;
    let mut slot = server_slot().lock().unwrap_or_else(|p| p.into_inner());
    kill_server(&mut slot);
    let mut child = spawn_server(&bin, ep.port, &ep.password, &envs)?;
    wait_for_server(&ep.base, &ep.password, &mut child, Duration::from_secs(30))?;
    *slot = Some(RunningServer { child });
    let _ = infinite_core::engine::set_sidecar(Some(ep.base.clone()), Some(ep.password.clone()));
    Ok(())
}

fn start_watch_once() {
    WATCH_READY.get_or_init(|| {
        let (tx, _) = broadcast::channel::<StatusEvent>(64);
        let _ = WATCH_TX.set(tx.clone());
        let sidecar = Arc::new(|| {
            let ep = ENDPOINT.get()?;
            Some((ep.base.clone(), Some(ep.password.clone())))
        });
        let restart = Arc::new(|| {
            let ep = endpoint();
            if let Err(e) = start_server_now(ep) {
                eprintln!("[rovora] OpenCode restart after rotation failed: {e}");
            }
        });
        let on_update = Arc::new(move |ev: StatusEvent| {
            let _ = tx.send(ev);
        });
        infinite_core::watch::start_background_watch(sidecar, restart, on_update);
    });
}

fn start_prepare_once() {
    PREPARE_READY.get_or_init(|| {
        infinite_core::watch::runtime().spawn(async {
            let _ = infinite_core::engine::prepare_mode().await;
        });
    });
}

fn ensure_server(install: &crate::Install) -> Result<Endpoint, String> {
    init_host(install)?;
    let ep = endpoint();
    let mut slot = server_slot().lock().unwrap_or_else(|p| p.into_inner());
    let healthy = slot.as_mut().is_some_and(|s| s.child.try_wait().ok().flatten().is_none()) && server_alive(ep);
    if !healthy {
        kill_server(&mut slot);
        let envs = service_env_map()?;
        let mut child = spawn_server(&install.path, ep.port, &ep.password, &envs)?;
        wait_for_server(&ep.base, &ep.password, &mut child, Duration::from_secs(30))?;
        *slot = Some(RunningServer { child });
    }
    drop(slot);
    let _ = infinite_core::engine::set_sidecar(Some(ep.base.clone()), Some(ep.password.clone()));
    start_watch_once();
    start_prepare_once();
    start_model_watch(ep.clone());
    Ok(Endpoint { base: ep.base.clone(), password: ep.password.clone(), port: ep.port })
}

async fn refresh_global_models(client: &reqwest::Client, base: &str, cwd: &str, last: &mut Vec<ModelInfo>, force: bool) {
    if let Ok(list) = fetch_model_list(client, base, cwd).await {
        let payload = convert_models(&list);
        if !payload.models.is_empty() && (force || payload.models != *last) {
            *last = payload.models;
            publish_models(last);
        }
    }
}

/// One SSE connection shared by the whole process that watches the catalog and tells the app
/// about model changes as they happen, without needing an open chat. A slow safety refresh
/// catches anything the event stream did not announce.
fn start_model_watch(ep: Endpoint) {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        infinite_core::watch::runtime().spawn(async move {
            let Ok(client) = reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(Duration::from_secs(5))
                .default_headers(auth_headers(&ep.password))
                .build()
            else {
                return;
            };
            let cwd = std::env::temp_dir().to_string_lossy().into_owned();
            let mut last: Vec<ModelInfo> = Vec::new();
            loop {
                refresh_global_models(&client, &ep.base, &cwd, &mut last, true).await;
                let response = client.get(format!("{}/api/event", ep.base)).send().await;
                let response = match response {
                    Ok(r) if r.status().is_success() => r,
                    _ => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                let mut stream = response.bytes_stream();
                let mut buffer: Vec<u8> = Vec::new();
                let mut next_check = tokio::time::Instant::now() + Duration::from_secs(20);
                while let Some(chunk) = stream.next().await {
                    let Ok(bytes) = chunk else { break };
                    buffer.extend_from_slice(&bytes);
                    if buffer.len() > 8 * 1024 * 1024 {
                        buffer.clear();
                    }
                    let mut dirty = false;
                    while let Some(block) = take_sse_block(&mut buffer) {
                        let Some(event) = sse_payload(&block) else { continue };
                        match text_at(&event, "/type") {
                            "model.updated" | "provider.updated" | "credential.updated" | "credential.switched" | "integration.updated" | "models-dev.refreshed" | "server.connected" => dirty = true,
                            _ => {}
                        }
                    }
                    if dirty || tokio::time::Instant::now() >= next_check {
                        // Publish even when unchanged: a chat opened or finished probing in the
                        // meantime may still be showing a list from before the last change.
                        refresh_global_models(&client, &ep.base, &cwd, &mut last, true).await;
                        next_check = tokio::time::Instant::now() + Duration::from_secs(20);
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Handles
// ---------------------------------------------------------------------------

enum Cmd {
    Turn(Turn),
    Interrupt,
    Decide { request_id: String, decision: Decision },
    Sse(Value),
    SseConnected,
    SseDown(String),
    Models { seq: u64, payload: Option<ModelsPayload>, error: Option<String> },
    RefreshModels,
    Status(StatusEvent),
    ResumeTimeout { turn_id: String },
}

struct ModelsPayload {
    models: Vec<ModelInfo>,
    providers: HashMap<String, String>,
    windows: HashMap<String, u64>,
}

pub(crate) struct Opencode {
    tx: mpsc::UnboundedSender<Cmd>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Opencode {
    fn drop(&mut self) {
        // The actor's SSE loop and model refreshes hold sender clones; this flag is what lets
        // them and the actor exit once the chat that owns this handle is gone.
        self.alive.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Opencode {
    pub(crate) fn turn(&self, turn: Turn) {
        let _ = self.tx.send(Cmd::Turn(turn));
    }

    pub(crate) fn interrupt(&self) {
        let _ = self.tx.send(Cmd::Interrupt);
    }

    pub(crate) fn decide(&self, request: &str, decision: Decision) {
        let _ = self.tx.send(Cmd::Decide { request_id: request.to_string(), decision });
    }
}

pub(crate) fn connect(config: Config, events: async_channel::Sender<AgentEvent>) -> Result<Opencode, String> {
    let ep = ensure_server(&config.install)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let handle = Opencode { tx: tx.clone(), alive: alive.clone() };
    infinite_core::watch::runtime().spawn(run_actor(config, ep, events, tx, rx, alive));
    Ok(handle)
}

// ---------------------------------------------------------------------------
// Model list
// ---------------------------------------------------------------------------

fn num(value: &Value) -> u64 {
    value.as_u64().or_else(|| value.as_f64().map(|f| f.round().max(0.0) as u64)).unwrap_or(0)
}

fn convert_models(list: &[Value]) -> ModelsPayload {
    let mut models = Vec::new();
    let mut providers = HashMap::new();
    let mut windows = HashMap::new();
    let mut first = true;
    for m in list {
        if m["enabled"].as_bool() == Some(false) || m["status"].as_str() == Some("deprecated") {
            continue;
        }
        // Model.Ref.id is the catalog id, not the provider's wire model id (modelID).
        let id = text_at(m, "/id");
        let id = if id.is_empty() { text_at(m, "/modelID") } else { id };
        if id.is_empty() {
            continue;
        }
        let provider = text_at(m, "/providerID");
        let name = Some(text_at(m, "/name")).filter(|n| !n.is_empty()).unwrap_or(id);
        let context = m["limit"]["context"].as_u64().unwrap_or(0);
        let variants: Vec<String> = m["variants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["id"].as_str().map(String::from))
            .filter(|v| !v.is_empty())
            .collect();
        // Reasoning support: an explicit reasoning field in the provider's wire format, or
        // selectable reasoning variants. Both mean the model can think before answering.
        let reasoning = !text_at(m, "/compatibility/reasoningField").is_empty() || !variants.is_empty();
        let efforts = variants;
        let default_effort = {
            let advertised = text_at(m, "/experimental/defaultVariant");
            if !advertised.is_empty() && efforts.iter().any(|v| v == advertised) {
                Some(advertised.to_string())
            } else {
                None
            }
        };
        let description = if context > 0 { format!("{provider} · {}k context", context / 1000) } else { provider.to_string() };
        models.push(ModelInfo {
            id: id.to_string(),
            name: name.to_string(),
            description,
            is_default: first,
            efforts,
            default_effort,
            reasoning,
        });
        first = false;
        providers.entry(id.to_string()).or_insert_with(|| provider.to_string());
        if context > 0 {
            windows.insert(id.to_string(), context);
        }
    }
    ModelsPayload { models, providers, windows }
}

async fn fetch_model_list(client: &reqwest::Client, base: &str, cwd: &str) -> Result<Vec<Value>, String> {
    let response = client
        .get(format!("{base}/api/model"))
        .query(&[("location[directory]", cwd)])
        .send()
        .await
        .map_err(|e| format!("OpenCode is unreachable: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("OpenCode returned HTTP {}", response.status().as_u16()));
    }
    let body: Value = response.json().await.unwrap_or(Value::Null);
    Ok(body["data"].as_array().cloned().unwrap_or_default())
}

async fn fetch_models_task(client: reqwest::Client, base: String, cwd: String, tx: mpsc::UnboundedSender<Cmd>, seq: u64, initial: bool, alive: Arc<std::sync::atomic::AtomicBool>) {
    let attempts = if initial { 50 } else { 1 };
    let mut last_error = None;
    for _ in 0..attempts {
        if tx.is_closed() || !alive.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        match fetch_model_list(&client, &base, &cwd).await {
            Ok(list) if !list.is_empty() => {
                let payload = convert_models(&list);
                let _ = tx.send(Cmd::Models { seq, payload: Some(payload), error: None });
                return;
            }
            Ok(_) => last_error = Some("OpenCode listed no models".to_string()),
            Err(e) => last_error = Some(e),
        }
        if initial {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    if initial {
        let _ = tx.send(Cmd::Models { seq, payload: None, error: last_error });
    }
}

// ---------------------------------------------------------------------------
// SSE reader
// ---------------------------------------------------------------------------

fn take_sse_block(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut i = 0;
    while i < buffer.len() {
        if buffer[i] == b'\n' {
            if i + 1 < buffer.len() && buffer[i + 1] == b'\n' {
                let block = buffer[..i].to_vec();
                buffer.drain(..i + 2);
                return Some(block);
            }
            if i + 2 < buffer.len() && buffer[i + 1] == b'\r' && buffer[i + 2] == b'\n' {
                let block = buffer[..i].to_vec();
                buffer.drain(..i + 3);
                return Some(block);
            }
        }
        i += 1;
    }
    None
}

fn sse_payload(block: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(block);
    let mut data = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.trim_start());
        }
    }
    if data.is_empty() {
        return None;
    }
    serde_json::from_str(&data).ok()
}

async fn sse_loop(base: String, password: String, tx: mpsc::UnboundedSender<Cmd>, alive: Arc<std::sync::atomic::AtomicBool>) {
    let running = || !tx.is_closed() && alive.load(std::sync::atomic::Ordering::Relaxed);
    let build = || {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .default_headers(auth_headers(&password))
            .build()
    };
    let client = match build() {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(Cmd::SseDown(e.to_string()));
            return;
        }
    };
    let mut announced_down = false;
    loop {
        if !running() {
            return;
        }
        let response = client.get(format!("{base}/api/event")).send().await;
        let response = match response {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                if !announced_down {
                    announced_down = true;
                    let _ = tx.send(Cmd::SseDown(format!("OpenCode event stream returned HTTP {}", r.status().as_u16())));
                }
                // Server may be restarting after a rotation; wait and retry.
                for _ in 0..20 {
                    if !running() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                continue;
            }
            Err(e) => {
                if !announced_down {
                    announced_down = true;
                    let _ = tx.send(Cmd::SseDown(e.to_string()));
                }
                for _ in 0..20 {
                    if !running() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                continue;
            }
        };
        announced_down = false;
        let _ = tx.send(Cmd::SseConnected);
        let mut stream = response.bytes_stream();
        let mut buffer: Vec<u8> = Vec::new();
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    buffer.extend_from_slice(&bytes);
                    if buffer.len() > 8 * 1024 * 1024 {
                        buffer.clear();
                    }
                    while let Some(block) = take_sse_block(&mut buffer) {
                        if let Some(event) = sse_payload(&block) {
                            let connected = text_at(&event, "/type") == "server.connected";
                            let _ = tx.send(Cmd::Sse(event));
                            if connected {
                                let _ = tx.send(Cmd::SseConnected);
                            }
                        }
                    }
                }
                Err(e) => {
                    if !announced_down {
                        announced_down = true;
                        let _ = tx.send(Cmd::SseDown(e.to_string()));
                    }
                    break;
                }
            }
        }
        if !running() {
            return;
        }
        for _ in 0..10 {
            if !running() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Actor
// ---------------------------------------------------------------------------

struct Actor {
    config: Config,
    events: async_channel::Sender<AgentEvent>,
    base: String,
    client: reqwest::Client,
    version: String,
    session: Option<String>,
    resume_announced: bool,
    session_announced: bool,
    in_flight: bool,
    compact_turn: bool,
    awaiting_resume: bool,
    turns: u64,
    active_turn_id: String,
    models: Vec<ModelInfo>,
    model_providers: HashMap<String, String>,
    model_windows: HashMap<String, u64>,
    model_seq: u64,
    ready_sent: bool,
    usage: Usage,
    current_window: Option<u64>,
    tool_names: HashMap<String, String>,
    tool_inputs: HashMap<String, String>,
    started_tools: HashSet<String>,
    finished_tools: HashSet<String>,
    permissions: HashMap<String, String>,
    mcp_registered: Option<String>,
    last_status_message: String,
    limit_notice_shown: bool,
    sse_notice_shown: bool,
}

impl Actor {
    fn emit(&self, event: AgentEvent) {
        let _ = self.events.try_send(event);
    }

    fn ready(&self) -> AgentEvent {
        let billing = match self.models.len() {
            0 => "Loading models".to_string(),
            1 => "1 model · auto-continue".to_string(),
            n => format!("{n} models · auto-continue"),
        };
        AgentEvent::Ready {
            version: self.version.clone(),
            account: "OpenCode Infinite".into(),
            billing,
            models: self.models.clone(),
        }
    }

    async fn api(&self, method: reqwest::Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value, String> {
        let mut request = self.client.request(method, format!("{}{}", self.base, path)).query(query);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| format!("OpenCode is unreachable: {e}"))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| value.pointer("/message").and_then(Value::as_str))
                .or_else(|| value.as_str())
                .filter(|m| !m.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("OpenCode returned HTTP {}", status.as_u16()));
            return Err(message);
        }
        Ok(value)
    }

    fn cwd_string(&self) -> String {
        self.config.cwd.to_string_lossy().into_owned()
    }

    fn tool_started(&mut self, id: &str, name: String, detail: String) {
        if self.started_tools.insert(id.to_string()) {
            self.emit(AgentEvent::ToolStarted { item_id: id.to_string(), name, detail });
        }
    }

    fn tool_finished(&mut self, id: &str, ok: bool, output: String) {
        if !self.started_tools.contains(id) {
            let name = self.tool_names.get(id).cloned().unwrap_or_else(|| "Tool".into());
            let detail = self.tool_inputs.get(id).cloned().unwrap_or_default();
            self.tool_started(id, name, clip(&detail, 1200));
        }
        if self.finished_tools.insert(id.to_string()) {
            self.emit(AgentEvent::ToolFinished { item_id: id.to_string(), ok, output: clip(&output, 12_000) });
        }
    }

    fn finish_completed(&mut self) {
        if !self.in_flight {
            return;
        }
        self.in_flight = false;
        self.compact_turn = false;
        self.awaiting_resume = false;
        self.limit_notice_shown = false;
        let turn_id = self.active_turn_id.clone();
        self.emit(AgentEvent::TurnCompleted { turn_id });
    }

    fn finish_interrupted(&mut self) {
        if !self.in_flight {
            return;
        }
        self.in_flight = false;
        self.compact_turn = false;
        self.awaiting_resume = false;
        self.limit_notice_shown = false;
        let turn_id = self.active_turn_id.clone();
        self.emit(AgentEvent::TurnInterrupted { turn_id });
    }

    fn finish_failed(&mut self, message: String) {
        if !self.in_flight {
            return;
        }
        self.in_flight = false;
        self.compact_turn = false;
        self.awaiting_resume = false;
        self.limit_notice_shown = false;
        let turn_id = self.active_turn_id.clone();
        self.emit(AgentEvent::TurnFailed { turn_id, message });
    }

    fn model_for(&self, wanted: Option<&str>) -> Option<(String, String)> {
        if let Some(id) = wanted {
            let provider = self.model_providers.get(id).cloned().unwrap_or_else(|| "opencode".into());
            return Some((id.to_string(), provider));
        }
        self.models.first().map(|m| (m.id.clone(), self.model_providers.get(&m.id).cloned().unwrap_or_else(|| "opencode".into())))
    }

    fn model_ref(&self, wanted: Option<&str>, effort: Option<&str>) -> Option<Value> {
        let (id, provider) = self.model_for(wanted)?;
        let mut model = json!({ "id": id, "providerID": provider });
        if let Some(variant) = effort.filter(|v| !v.is_empty()) {
            model["variant"] = json!(variant);
        }
        Some(model)
    }

    fn mcp_server_name(cwd: &str) -> String {
        // One MCP server entry per project directory: RoVora's tool server is started with that
        // project as its --project argument, and OpenCode's MCP overrides are process-wide.
        let mut hash = 0xcbf29ce484222325u64;
        for byte in cwd.to_ascii_lowercase().bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        format!("rovora-{:08x}", hash as u32)
    }

    async fn register_mcp(&mut self) {
        let cwd = self.cwd_string();
        let has_studio = crate::roblox_mcp().is_some();
        let executor = crate::executor_mcp();
        let marker = format!("{cwd}\n{has_studio}\n{}", executor.as_ref().map_or(String::new(), |(c, _)| c.clone()));
        if self.mcp_registered.as_deref() == Some(marker.as_str()) {
            return;
        }
        let mut ok = true;
        let mut failed = None;
        if let Some(tools) = &self.config.tools {
            let mut command = vec![tools.command.to_string_lossy().into_owned()];
            command.extend(tools.args.clone());
            let name = Self::mcp_server_name(&cwd);
            let body = json!({ "config": { "type": "local", "command": command, "cwd": cwd } });
            if let Err(e) = self.api(reqwest::Method::PUT, &format!("/api/experimental/mcp/{name}"), &[("location[directory]", &cwd)], Some(body)).await {
                ok = false;
                failed = Some(e);
            }
        }
        if let Some((program, args)) = crate::roblox_mcp() {
            let mut command = vec![program.to_string()];
            command.extend(args);
            let body = json!({ "config": { "type": "local", "command": command, "cwd": cwd, "protocol": "legacy" } });
            if let Err(e) = self.api(reqwest::Method::PUT, "/api/experimental/mcp/Roblox_Studio", &[("location[directory]", &cwd)], Some(body)).await {
                if ok {
                    ok = false;
                    failed = Some(e);
                }
            }
        }
        // The user's Roblox Executor MCP reaches the running game client. It is registered for
        // the project location too, so it is present even when the global OpenCode config is not.
        if let Some((program, args)) = executor {
            let mut command = vec![program];
            command.extend(args);
            let body = json!({ "config": { "type": "local", "command": command, "cwd": cwd } });
            if let Err(e) = self.api(reqwest::Method::PUT, "/api/experimental/mcp/roblox-mcp", &[("location[directory]", &cwd)], Some(body)).await {
                if ok {
                    ok = false;
                    failed = Some(e);
                }
            }
        }
        match (ok, failed) {
            (true, _) => self.mcp_registered = Some(marker),
            (false, e) => self.emit(AgentEvent::Notice { message: format!("Could not attach an MCP server to OpenCode: {}", e.unwrap_or_default()) }),
        }
    }

    async fn ensure_session(&mut self, turn: &Turn, instructions: &str) -> Result<String, String> {
        if let Some(id) = &self.session {
            if !self.session_announced {
                self.session_announced = true;
                let event = if self.config.resume.is_some() || self.resume_announced {
                    AgentEvent::SessionResumed { native_id: id.clone() }
                } else {
                    AgentEvent::SessionCreated { native_id: id.clone() }
                };
                self.emit(event);
            }
            return Ok(id.clone());
        }
        if let Some(resume) = &self.config.resume {
            let id = resume.clone();
            self.session = Some(id.clone());
            self.session_announced = true;
            self.emit(AgentEvent::SessionResumed { native_id: id.clone() });
            return Ok(id);
        }
        let model = self.model_ref(turn.model.as_deref(), turn.effort.as_deref());
        let mut body = json!({
            "title": prompt_title(&turn.text),
            "location": { "directory": self.cwd_string() },
        });
        if let Some(model) = model {
            body["model"] = model;
        }
        let created = self.api(reqwest::Method::POST, "/api/session", &[], Some(body)).await?;
        let id = text_at(&created, "/data/id").to_string();
        if id.is_empty() {
            return Err("OpenCode did not return a session id".into());
        }
        self.session = Some(id.clone());
        self.session_announced = true;
        self.emit(AgentEvent::SessionCreated { native_id: id.clone() });
        let _ = instructions;
        Ok(id)
    }

    async fn start_turn(&mut self, turn: Turn) {
        if self.in_flight {
            // A new message while one is busy should not happen in RoVora, but keep the protocol honest.
            self.finish_failed("A turn is already running".into());
        }
        self.turns += 1;
        let turn_id = format!("opencode-{}", self.turns);
        self.active_turn_id = turn_id.clone();
        self.in_flight = true;
        self.awaiting_resume = false;
        self.limit_notice_shown = false;
        self.last_status_message.clear();
        self.compact_turn = turn.compact;

        let cwd = self.cwd_string();
        let instructions = self.config.instructions.clone();
        self.register_mcp().await;
        let session = match self.ensure_session(&turn, &instructions).await {
            Ok(id) => id,
            Err(e) => {
                self.finish_failed(e);
                return;
            }
        };
        self.emit(AgentEvent::TurnStarted { turn_id: turn_id.clone() });

        if turn.compact {
            let result = self.api(reqwest::Method::POST, &format!("/api/session/{session}/compact"), &[], Some(json!({}))).await;
            if let Err(e) = result {
                self.finish_failed(format!("Could not compact the conversation: {e}"));
            }
            return;
        }

        if let Some(model) = self.model_ref(turn.model.as_deref(), turn.effort.as_deref()) {
            if let Err(e) = self.api(reqwest::Method::POST, &format!("/api/session/{session}/model"), &[], Some(json!({ "model": model }))).await {
                self.finish_failed(format!("Could not select the model: {e}"));
                return;
            }
        }

        let mut text = turn.text.clone();
        if self.config.resume.is_none() && self.turns == 1 && !instructions.is_empty() {
            text = format!("[RoVora Studio instructions]\n{instructions}\n[End of instructions]\n\n{text}");
        }
        let mut files = Vec::new();
        for path in &turn.images {
            if let Ok(bytes) = std::fs::read(path) {
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                let mut file = json!({ "uri": format!("data:image/png;base64,{encoded}") });
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    file["name"] = json!(name);
                }
                files.push(file);
            }
        }
        let mut body = json!({ "text": text });
        if !files.is_empty() {
            body["files"] = json!(files);
        }
        let _ = cwd;
        if let Err(e) = self.api(reqwest::Method::POST, &format!("/api/session/{session}/prompt"), &[], Some(body)).await {
            self.finish_failed(e);
        }
    }

    async fn interrupt(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let result = self.api(reqwest::Method::POST, &format!("/api/session/{session}/interrupt"), &[("resume", "false")], None).await;
        match result {
            Err(_) => {
                if self.in_flight {
                    self.finish_interrupted();
                }
            }
            Ok(value) => {
                // `interrupted: false` means the server had no live execution to stop (for
                // example while a free-limit rotation was waiting). Nothing else will end the
                // turn, so end it here.
                let interrupted = value
                    .pointer("/data/interrupted")
                    .or_else(|| value.pointer("/interrupted"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if !interrupted && self.in_flight {
                    self.finish_interrupted();
                }
            }
        }
    }

    async fn decide(&mut self, request_id: &str, decision: Decision) {
        let session = self.permissions.remove(request_id).or_else(|| self.session.clone());
        let Some(session) = session else {
            self.emit(AgentEvent::Notice { message: "That request has already ended.".into() });
            return;
        };
        let word = match decision {
            Decision::AllowOnce => "once",
            Decision::AllowSession => "always",
            Decision::Deny => "reject",
        };
        let path = format!("/api/session/{session}/permission/{request_id}/reply");
        match self.api(reqwest::Method::POST, &path, &[], Some(json!({ "decision": word }))).await {
            Ok(_) => self.emit(AgentEvent::PermissionDecided { request_id: request_id.to_string(), decision }),
            Err(e) => {
                self.emit(AgentEvent::Notice { message: format!("Could not answer the permission request: {e}") });
                self.emit(AgentEvent::PermissionDecided { request_id: request_id.to_string(), decision: Decision::Deny });
            }
        }
    }

    async fn on_status(&mut self, ev: StatusEvent) {
        if !self.in_flight || ev.message.is_empty() {
            return;
        }
        if ev.message != self.last_status_message {
            self.last_status_message = ev.message.clone();
            self.emit(AgentEvent::Notice { message: ev.message });
        }
    }

    async fn on_sse(&mut self, event: Value, tx: &mpsc::UnboundedSender<Cmd>) {
        let ty = text_at(&event, "/type").to_string();
        let data = if event.get("data").is_some_and(|v| !v.is_null()) { event["data"].clone() } else { event["properties"].clone() };
        let data_sid = data["sessionID"].as_str().unwrap_or("");
        match ty.as_str() {
            "model.updated" | "provider.updated" | "credential.updated" | "credential.switched" | "integration.updated" | "models-dev.refreshed" => {
                if self.ready_sent {
                    let _ = tx.send(Cmd::RefreshModels);
                }
                return;
            }
            "server.connected" => return,
            "permission.asked" => {
                if !self.is_our_session(data_sid) {
                    return;
                }
                let id = data["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return;
                }
                let action = data["action"].as_str().unwrap_or("run a tool");
                let resources: Vec<String> = data["resources"].as_array().into_iter().flatten().filter_map(|r| r.as_str().map(String::from)).collect();
                let message = data["message"].as_str().unwrap_or("");
                let mut detail = String::new();
                if !message.is_empty() {
                    detail.push_str(message);
                }
                for resource in &resources {
                    if !detail.is_empty() {
                        detail.push('\n');
                    }
                    detail.push_str(resource);
                }
                let session_scope = data["save"].as_array().is_some_and(|s| !s.is_empty());
                self.permissions.insert(id.clone(), data_sid.to_string());
                self.emit(AgentEvent::PermissionRequested {
                    request_id: id,
                    title: format!("Allow {action}?"),
                    detail: clip(detail.trim(), 4000),
                    session_scope,
                });
                return;
            }
            "permission.replied" => {
                if !self.is_our_session(data_sid) {
                    return;
                }
                let request_id = data["requestID"].as_str().unwrap_or("").to_string();
                let decision = match data["reply"].as_str() {
                    Some("once") => Decision::AllowOnce,
                    Some("always") => Decision::AllowSession,
                    _ => Decision::Deny,
                };
                self.permissions.remove(&request_id);
                self.emit(AgentEvent::PermissionDecided { request_id, decision });
                return;
            }
            "form.created" => {
                let form = &data["form"];
                let sid = form["sessionID"].as_str().unwrap_or(data_sid);
                if !self.is_our_session(sid) {
                    return;
                }
                let form_id = form["id"].as_str().unwrap_or("");
                if !form_id.is_empty() && !sid.is_empty() {
                    let path = format!("/api/session/{sid}/form/{form_id}");
                    let _ = self.api(reqwest::Method::DELETE, &path, &[("message", "RoVora Studio cannot display this form.")], None).await;
                }
                self.emit(AgentEvent::Notice { message: "OpenCode asked a question this window cannot show, so it was skipped.".into() });
                return;
            }
            _ => {}
        }
        if data_sid.is_empty() || !self.is_our_session(data_sid) {
            // Session-less or foreign events are not ours.
            return;
        }
        match ty.as_str() {
            "session.execution.started" => {
                self.awaiting_resume = false;
            }
            "session.step.started" => {
                self.awaiting_resume = false;
                let model_id = data["model"]["id"].as_str().unwrap_or("");
                self.current_window = self.model_windows.get(model_id).copied();
            }
            "session.text.delta" => {
                let message_id = data["assistantMessageID"].as_str().unwrap_or("");
                let ordinal = num(&data["ordinal"]);
                let delta = data["delta"].as_str().unwrap_or("");
                if !delta.is_empty() {
                    self.emit(AgentEvent::MessageDelta { item_id: format!("{message_id}:{ordinal}"), text: delta.to_string() });
                }
            }
            "session.text.ended" => {
                let message_id = data["assistantMessageID"].as_str().unwrap_or("");
                let ordinal = num(&data["ordinal"]);
                let text = data["text"].as_str().unwrap_or("").to_string();
                self.emit(AgentEvent::MessageFinal { item_id: format!("{message_id}:{ordinal}"), text });
            }
            "session.reasoning.delta" => {
                let delta = data["delta"].as_str().unwrap_or("");
                if !delta.is_empty() {
                    self.emit(AgentEvent::ReasoningDelta { text: delta.to_string() });
                }
            }
            "session.tool.input.started" => {
                let id = data["id"].as_str().unwrap_or("").to_string();
                let name = data["name"].as_str().unwrap_or("Tool").to_string();
                self.tool_names.insert(id, name);
            }
            "session.tool.input.ended" => {
                let id = data["id"].as_str().unwrap_or("").to_string();
                let text = data["text"].as_str().unwrap_or("").to_string();
                self.tool_inputs.insert(id, text);
            }
            "session.tool.called" => {
                let id = data["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return;
                }
                let name = self.tool_names.get(&id).cloned().unwrap_or_else(|| "Tool".into());
                let input = &data["input"];
                let detail = if input.as_object().is_some_and(|o| !o.is_empty()) {
                    input.to_string()
                } else {
                    self.tool_inputs.get(&id).cloned().unwrap_or_default()
                };
                self.tool_started(&id, name, clip(&detail, 1200));
            }
            "session.tool.success" | "session.tool.failed" => {
                let id = data["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return;
                }
                let content = tool_content(&data["content"]);
                if ty == "session.tool.success" {
                    self.tool_finished(&id, true, content);
                } else {
                    let message = text_at(&data, "/error/message").to_string();
                    let output = if message.is_empty() { content } else if content.is_empty() { message } else { format!("{message}\n{content}") };
                    self.tool_finished(&id, false, output);
                }
            }
            "session.step.ended" => {
                let tokens = &data["tokens"];
                let input = num(&tokens["input"]);
                let output = num(&tokens["output"]);
                let reasoning = num(&tokens["reasoning"]);
                let cache_read = num(&tokens["cache"]["read"]);
                let cache_write = num(&tokens["cache"]["write"]);
                let cost = data["cost"].as_f64().unwrap_or(0.0);
                self.usage.total_input = self.usage.total_input.saturating_add(input + cache_read + cache_write);
                self.usage.total_cached = self.usage.total_cached.saturating_add(cache_read);
                self.usage.total_output = self.usage.total_output.saturating_add(output);
                self.usage.total_reasoning = self.usage.total_reasoning.saturating_add(reasoning);
                self.usage.reported_cost_usd = Some(self.usage.reported_cost_usd.unwrap_or(0.0) + cost);
                self.usage.context_tokens = input + cache_read + cache_write + output + reasoning;
                if self.current_window.is_some() {
                    self.usage.context_window = self.current_window;
                }
                self.emit(AgentEvent::UsageObserved { usage: self.usage.clone() });
            }
            "session.usage.updated" => {
                let tokens = &data["tokens"];
                let input = num(&tokens["input"]);
                let output = num(&tokens["output"]);
                let reasoning = num(&tokens["reasoning"]);
                let cache_read = num(&tokens["cache"]["read"]);
                let cache_write = num(&tokens["cache"]["write"]);
                // The session totals are cumulative; trust them over our own running sum.
                if input + output + reasoning + cache_read + cache_write > 0 {
                    self.usage.total_input = input + cache_read + cache_write;
                    self.usage.total_cached = cache_read;
                    self.usage.total_output = output;
                    self.usage.total_reasoning = reasoning;
                }
                if let Some(cost) = data["cost"].as_f64() {
                    self.usage.reported_cost_usd = Some(cost);
                }
                self.emit(AgentEvent::UsageObserved { usage: self.usage.clone() });
            }
            "session.step.failed" => {
                if text_at(&data, "/error/type") == LIMIT_ERROR {
                    // One owner for the rotation and the resume: hand the session to the watch
                    // loop from our own feed too, in case its feed missed the failure.
                    if !data_sid.is_empty() {
                        let _ = infinite_core::watch::request_limit_recovery(data_sid);
                    }
                    self.note_limit(tx);
                }
            }
            "session.retry.scheduled" => {
                let error_type = text_at(&data, "/error/type");
                if error_type == LIMIT_ERROR {
                    self.note_limit(tx);
                } else {
                    let attempt = num(&data["attempt"]);
                    let message = text_at(&data, "/error/message");
                    self.emit(AgentEvent::Notice { message: format!("OpenCode is retrying (attempt {attempt}): {message}") });
                }
            }
            "session.execution.failed" => {
                let error_type = text_at(&data, "/error/type");
                let message = text_at(&data, "/error/message");
                if error_type == LIMIT_ERROR {
                    if !data_sid.is_empty() {
                        let _ = infinite_core::watch::request_limit_recovery(data_sid);
                    }
                    self.note_limit(tx);
                } else {
                    let text = if message.is_empty() { if error_type.is_empty() { "OpenCode ended the turn without saying why".into() } else { error_type.to_string() } } else { message.to_string() };
                    self.finish_failed(text);
                }
            }
            "session.execution.succeeded" => {
                self.finish_completed();
            }
            "session.execution.interrupted" => {
                self.finish_interrupted();
            }
            "session.idle" => {
                if self.in_flight && !self.awaiting_resume && !self.compact_turn {
                    self.finish_completed();
                }
            }
            "session.compaction.started" => {
                let auto = data["reason"].as_str() != Some("manual");
                self.emit(AgentEvent::Compacting { auto });
            }
            "session.compaction.ended" => {
                let auto = data["reason"].as_str() != Some("manual");
                let text = data["text"].as_str().unwrap_or("").to_string();
                let after = num(&data["tokens"]["output"]);
                self.emit(AgentEvent::Compacted { auto, before: 0, after });
                self.emit(AgentEvent::CompactSummary { text });
                if !auto && self.compact_turn {
                    self.finish_completed();
                }
            }
            "session.compaction.failed" => {
                let auto = data["reason"].as_str() != Some("manual");
                let message = text_at(&data, "/error/message").to_string();
                self.emit(AgentEvent::CompactFailed { message });
                if !auto && self.compact_turn {
                    self.finish_failed("The conversation could not be compacted".into());
                }
            }
            // Known and deliberately not shown; they carry no UI state RoVora renders.
            _ => {}
        }
        let _ = tx;
    }

    /// Free-limit failure: keep the turn alive and wait for infinite-core's watch to rotate the
    /// address and resume this session through OpenCode's own `/synthetic` path.
    fn note_limit(&mut self, tx: &mpsc::UnboundedSender<Cmd>) {
        self.awaiting_resume = true;
        if self.limit_notice_shown {
            return;
        }
        self.limit_notice_shown = true;
        self.emit(AgentEvent::Notice { message: "Free limit reached. Rotating and auto-continuing...".into() });
        let turn_id = self.active_turn_id.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            // A failed rotation leaves the session parked with nobody to wake it; after this
            // long, report it instead of sitting busy forever.
            tokio::time::sleep(Duration::from_secs(240)).await;
            let _ = tx.send(Cmd::ResumeTimeout { turn_id });
        });
    }

    fn is_our_session(&self, sid: &str) -> bool {
        !sid.is_empty() && self.session.as_deref() == Some(sid)
    }
}

fn prompt_title(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let short: String = line.chars().take(60).collect();
    if short.is_empty() { "RoVora chat".into() } else { short }
}

fn tool_content(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str() {
            Some("text") => part["text"].as_str().map(String::from),
            Some("file") => part["name"].as_str().or_else(|| part["uri"].as_str()).map(|n| format!("[file] {n}")),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn run_actor(config: Config, ep: Endpoint, events: async_channel::Sender<AgentEvent>, tx: mpsc::UnboundedSender<Cmd>, mut rx: mpsc::UnboundedReceiver<Cmd>, alive: Arc<std::sync::atomic::AtomicBool>) {
    let client = match reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .default_headers(auth_headers(&ep.password))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = events.try_send(AgentEvent::Disconnected { reason: format!("Could not create the OpenCode client: {e}") });
            return;
        }
    };
    let mut actor = Actor {
        config,
        events,
        base: ep.base.clone(),
        client: client.clone(),
        version: String::new(),
        session: None,
        resume_announced: false,
        session_announced: false,
        in_flight: false,
        compact_turn: false,
        awaiting_resume: false,
        turns: 0,
        active_turn_id: String::new(),
        models: Vec::new(),
        model_providers: HashMap::new(),
        model_windows: HashMap::new(),
        model_seq: 1,
        ready_sent: false,
        usage: Usage::default(),
        current_window: None,
        tool_names: HashMap::new(),
        tool_inputs: HashMap::new(),
        started_tools: HashSet::new(),
        finished_tools: HashSet::new(),
        permissions: HashMap::new(),
        mcp_registered: None,
        last_status_message: String::new(),
        limit_notice_shown: false,
        sse_notice_shown: false,
    };
    actor.version = actor.config.install.version.clone();
    if let Some(resume) = actor.config.resume.clone() {
        actor.session = Some(resume.clone());
        actor.resume_announced = true;
        actor.session_announced = true;
        // Announce the resumed session immediately; the app already has this id, but this keeps
        // the event stream identical to the native adapters.
        actor.emit(AgentEvent::SessionResumed { native_id: resume });
    }
    let start_cwd = actor.cwd_string();
    tokio::spawn(fetch_models_task(client.clone(), ep.base.clone(), start_cwd, tx.clone(), actor.model_seq, true, alive.clone()));
    tokio::spawn(sse_loop(ep.base.clone(), ep.password.clone(), tx.clone(), alive.clone()));
    if let Some(status_tx) = WATCH_TX.get() {
        let mut status_rx = status_tx.subscribe();
        let status_cmd = tx.clone();
        tokio::spawn(async move {
            loop {
                match status_rx.recv().await {
                    Ok(ev) => {
                        if status_cmd.send(Cmd::Status(ev)).is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
    while let Some(cmd) = rx.recv().await {
        if !alive.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        match cmd {
            Cmd::Turn(turn) => actor.start_turn(turn).await,
            Cmd::Interrupt => actor.interrupt().await,
            Cmd::Decide { request_id, decision } => actor.decide(&request_id, decision).await,
            Cmd::Sse(event) => actor.on_sse(event, &tx).await,
            Cmd::SseConnected => {
                actor.mcp_registered = None;
                actor.sse_notice_shown = false;
                if actor.ready_sent {
                    actor.model_seq += 1;
                    let seq = actor.model_seq;
                    let cwd = actor.cwd_string();
                    tokio::spawn(fetch_models_task(actor.client.clone(), actor.base.clone(), cwd, tx.clone(), seq, false, alive.clone()));
                }
            }
            Cmd::SseDown(_reason) => {
                actor.mcp_registered = None;
                if actor.in_flight && !actor.sse_notice_shown {
                    actor.sse_notice_shown = true;
                    actor.emit(AgentEvent::Notice { message: "The connection to OpenCode was interrupted. Reconnecting...".into() });
                }
            }
            Cmd::Models { seq, payload, error } => {
                if seq != actor.model_seq {
                    continue;
                }
                match payload {
                    Some(payload) => {
                        let changed = payload.models != actor.models;
                        actor.models = payload.models;
                        actor.model_providers = payload.providers;
                        actor.model_windows = payload.windows;
                        if changed || !actor.ready_sent {
                            actor.ready_sent = true;
                            actor.emit(actor.ready());
                        }
                    }
                    None if !actor.ready_sent => {
                        // The first model list never arrived. Tell the app now instead of letting
                        // it wait out its own patience timer.
                        let reason = error.unwrap_or_else(|| "OpenCode did not list any models".into());
                        actor.emit(AgentEvent::Disconnected { reason });
                    }
                    None => {}
                }
            }
            Cmd::Status(ev) => actor.on_status(ev).await,
            Cmd::RefreshModels => {
                if actor.ready_sent {
                    actor.model_seq += 1;
                    let seq = actor.model_seq;
                    let cwd = actor.cwd_string();
                    tokio::spawn(fetch_models_task(actor.client.clone(), actor.base.clone(), cwd, tx.clone(), seq, false, alive.clone()));
                }
            }
            Cmd::ResumeTimeout { turn_id } => {
                if actor.in_flight && actor.awaiting_resume && actor.active_turn_id == turn_id {
                    actor.finish_failed("Free limit reached, and OpenCode Infinite could not get a working address to continue.".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_carry_efforts_and_reasoning_support() {
        let list = vec![
            json!({"id":"deepseek","modelID":"deepseek","providerID":"opencode","name":"DeepSeek","enabled":true,"status":"active","limit":{"context":262144},"compatibility":{"reasoningField":"reasoning_content"},"variants":[{"id":"low"},{"id":"high"}]}),
            json!({"id":"plain","modelID":"plain","providerID":"opencode","name":"Plain","enabled":true,"status":"active","limit":{"context":200000},"variants":[]}),
            json!({"id":"off","modelID":"off","providerID":"opencode","name":"Off","enabled":false,"status":"active","variants":[]}),
        ];
        let converted = convert_models(&list);
        assert_eq!(converted.models.len(), 2);
        assert_eq!(converted.models[0].efforts, vec!["low", "high"]);
        assert!(converted.models[0].reasoning);
        assert!(converted.models[0].is_default);
        assert_eq!(converted.models[0].default_effort.as_deref(), None);
        assert!(!converted.models[1].reasoning);
        assert!(converted.models[1].efforts.is_empty());
        assert_eq!(converted.providers.get("plain").map(String::as_str), Some("opencode"));
        assert_eq!(converted.windows.get("deepseek"), Some(&262144));
    }

    #[test]
    fn sse_blocks_split_across_chunks() {
        let mut buffer = b"data: {\"type\":\"x\"}\n".to_vec();
        assert!(take_sse_block(&mut buffer).is_none());
        buffer.extend_from_slice(b"\n");
        let block = take_sse_block(&mut buffer).unwrap();
        assert_eq!(sse_payload(&block).unwrap()["type"], "x");
        let mut crlf = b"data: {\"type\":\"y\"}\r\n\r\n".to_vec();
        let block = take_sse_block(&mut crlf).unwrap();
        assert_eq!(sse_payload(&block).unwrap()["type"], "y");
    }
}
