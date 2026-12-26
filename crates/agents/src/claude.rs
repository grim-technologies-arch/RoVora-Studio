//! Claude Code adapter: the unmodified binary in print mode with streaming JSON.
//!
//! Anthropic lets products run Claude Code when the binary is unmodified, no built-in sign-in
//! method is blocked, and each person uses their own sign-in. RoVora therefore starts
//! `claude auth login` for sign-in and never reads, stores or passes on a credential.
//! See https://code.claude.com/docs/en/legal-and-compliance.

use std::{collections::{HashMap, HashSet}, path::Path, process::Command};

use rovora_contracts::{AgentEvent, Decision, ModelInfo, Usage, text_at};
use base64::Engine as _;
use serde_json::{Value, json};

use crate::{Access, Config, Install, Output, Protocol, Tools, Turn, clip};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeAuth {
    pub label: String,
    pub billing: String,
    /// Whether RoVora may run turns inside its own window with this sign-in.
    pub embedded: bool,
}

/// Variables another Claude session sets for its own children. They are not the user's sign-in.
const HOST_VARIABLES: &[&str] = &[
    "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_SSE_PORT", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_EXECPATH",
];

fn base(path: &Path) -> Command {
    let mut command = rovora_process::command(path);
    if std::env::var_os("CLAUDECODE").is_some() {
        for name in HOST_VARIABLES {
            command.env_remove(name);
        }
    }
    command
}

fn classify(status: &Value) -> ClaudeAuth {
    let make = |label: &str, billing: &str, embedded| ClaudeAuth { label: label.into(), billing: billing.into(), embedded };
    if text_at(status, "/apiProvider") != "firstParty" && !text_at(status, "/apiProvider").is_empty() {
        return make("Cloud provider", &format!("Billed by {}", text_at(status, "/apiProvider")), true);
    }
    match text_at(status, "/authMethod") {
        "api_key" | "api_key_helper" | "console" => make("Anthropic API key", "Anthropic API, pay as you go", true),
        "claude.ai" | "oauth_token" => make("Claude subscription", "Uses your Claude plan", true),
        "none" | "" => make("Not signed in", "Claude Code needs its own sign-in", false),
        other => make("Unknown sign-in", other, false),
    }
}

pub fn auth(install: &Install) -> ClaudeAuth {
    let output = base(&install.path).args(["auth", "status", "--json"]).output();
    let status = output.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or(Value::Null);
    classify(&status)
}

/// Runs Claude Code's own sign-in in a visible window and waits for it to close.
pub fn login(install: &Install) -> Result<(), String> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = {
        let mut c = base(&install.path);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, NEW_CONSOLE);
        c
    };
    let mut child = command.args(["auth", "login"]).spawn().map_err(|e| format!("Could not open Claude Code: {e}"))?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > std::time::Duration::from_secs(600) => {
                let _ = child.kill();
                return Err("The sign-in was not finished within 10 minutes".into());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
    // The exit code alone does not say who is signed in, so ask.
    match auth(install) {
        a if a.label == "Not signed in" => Err("Claude Code is still signed out. The sign-in was closed or did not finish.".into()),
        _ => Ok(()),
    }
}

#[cfg(windows)]
const NEW_CONSOLE: u32 = 0x10;

/// Claude Code tools for its own scheduling, plugins and remote sessions. RoVora has no place for
/// them, and their descriptions cost thousands of tokens in every request. Skills reach the agent through
/// RoVora's own tool, which also finds the ones in Claude's folders. `--disable-slash-commands` would drop
/// them too, but `/compact` with them.
const UNUSED: &str = "CronCreate,CronDelete,CronList,EnterWorktree,ExitWorktree,ListAgents,McpTaskCheck,NotebookEdit,PushNotification,RemoteTrigger,ReportFindings,SavePlugin,ScheduleWakeup,SendMessage,Skill";

fn mcp_config(tools: &Tools) -> String {
    let mut servers = serde_json::Map::new();
    servers.insert("rovora".into(), json!({ "command": tools.command, "args": tools.args }));
    if let Some((command, args)) = crate::roblox_mcp() {
        servers.insert("Roblox_Studio".into(), json!({ "command": command, "args": args }));
    }
    if let Some((command, args)) = crate::executor_mcp() {
        servers.insert("roblox-mcp".into(), json!({ "command": command, "args": args }));
    }
    json!({ "mcpServers": servers }).to_string()
}

pub(crate) fn command(config: &Config, model: Option<&str>, effort: Option<&str>, resume: Option<&str>) -> Command {
    let mut c = base(&config.install.path);
    c.current_dir(&config.cwd).args([
        "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
        "--permission-prompt-tool", "stdio", "--permission-mode", "default", "--setting-sources", "project", "--strict-mcp-config",
        "--disallowedTools", UNUSED,
    ]);
    if !config.compact.on {
        c.env("DISABLE_AUTO_COMPACT", "1");
    } else if let Some(window) = config.compact.window {
        // Claude Code takes nothing smaller.
        c.env("CLAUDE_CODE_AUTO_COMPACT_WINDOW", window.max(100_000).to_string());
    }
    if !config.instructions.is_empty() {
        c.args(["--append-system-prompt", &config.instructions]);
    }
    if let Some(tools) = &config.tools {
        // RoVora's own tools read, draft or ask. Uploads and inserts still wait for the user's answer in the app.
        // The official Roblox Studio tools act in the open place at once, so they are allowed while attached.
        let config_json = mcp_config(tools);
        c.arg("--allowedTools").arg("mcp__rovora");
        if crate::roblox_mcp().is_some() {
            c.arg("mcp__Roblox_Studio");
        }
        if crate::executor_mcp().is_some() {
            c.arg("mcp__roblox-mcp");
        }
        c.arg("--mcp-config").arg(&config_json).env("MCP_TOOL_TIMEOUT", (crate::TOOL_PATIENCE * 1000).to_string());
    }
    // Reading here needs no approval. Changing anything still does.
    for folder in config.folders.iter().filter(|f| f.is_dir()) {
        c.arg("--add-dir").arg(folder);
    }
    if config.access == Access::ReadOnly {
        c.args(["--tools", "Read,Glob,Grep"]);
    }
    for (flag, value) in [("--model", model), ("--effort", effort), ("--resume", resume)] {
        if let Some(value) = value {
            c.args([flag, value]);
        }
    }
    c
}

/// Opens Claude Code itself in a new terminal window, with RoVora's tools available.
pub fn handoff(install: &Install, cwd: &Path, tools: &Tools) -> Result<(), String> {
    let folder = cwd.join(".rovora");
    let file = folder.join("claude-mcp.json");
    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, mcp_config(tools))).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = base(&install.path);
        c.creation_flags(NEW_CONSOLE);
        c
    };
    #[cfg(not(windows))]
    let mut command = base(&install.path);
    command.current_dir(cwd).arg("--mcp-config").arg(&file).spawn().map(drop).map_err(|e| format!("Could not open Claude Code: {e}"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Compact {
    #[default]
    Idle,
    /// The running turn is a `/compact` and has not shortened anything yet.
    Asked,
    /// Shortened; the summary comes next.
    Done,
}

pub(crate) struct Claude {
    compact: Compact,
    config: Config,
    auth: ClaudeAuth,
    session: Option<String>,
    running: (Option<String>, Option<String>),
    relaunch: Option<Turn>,
    turns: u64,
    active: Option<String>,
    interrupting: bool,
    message: String,
    text_item: Option<String>,
    blocks: u64,
    tools: HashSet<String>,
    done: HashSet<String>,
    asks: HashMap<String, Value>,
    usage: Usage,
}

impl Claude {
    pub(crate) fn new(config: Config, auth: ClaudeAuth) -> Self {
        Self {
            session: config.resume.clone(), config, auth, running: (None, None), relaunch: None, turns: 0, active: None, interrupting: false,
            compact: Compact::Idle, message: String::new(), text_item: None, blocks: 0, tools: HashSet::new(), done: HashSet::new(), asks: HashMap::new(), usage: Usage::default(),
        }
    }

    fn stream(&mut self, event: &Value) -> Vec<AgentEvent> {
        match text_at(event, "/type") {
            "message_start" => {
                self.message = text_at(event, "/message/id").into();
                self.text_item = None;
                self.observe_usage(&event["message"]["usage"]);
                vec![AgentEvent::UsageObserved { usage: self.usage.clone() }]
            }
            "content_block_start" if text_at(event, "/content_block/type") == "text" => {
                self.blocks += 1;
                self.text_item = Some(format!("{}:{}", self.message, self.blocks));
                vec![]
            }
            "content_block_delta" => match (text_at(event, "/delta/type"), &self.text_item) {
                ("text_delta", Some(id)) => vec![AgentEvent::MessageDelta { item_id: id.clone(), text: text_at(event, "/delta/text").into() }],
                ("thinking_delta", _) => vec![AgentEvent::ReasoningDelta { text: text_at(event, "/delta/thinking").into() }],
                _ => vec![],
            },
            _ => vec![],
        }
    }

    fn observe_usage(&mut self, usage: &Value) {
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        self.usage.context_tokens = n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens") + n("output_tokens");
    }

    fn assistant(&mut self, message: &Value) -> Vec<AgentEvent> {
        let mut events = vec![];
        for block in message["message"]["content"].as_array().into_iter().flatten() {
            match text_at(block, "/type") {
                "text" => {
                    let item_id = self.text_item.take().unwrap_or_else(|| {
                        self.blocks += 1;
                        format!("{}:{}", text_at(message, "/message/id"), self.blocks)
                    });
                    events.push(AgentEvent::MessageFinal { item_id, text: text_at(block, "/text").into() });
                }
                "tool_use" => {
                    let item_id = text_at(block, "/id").to_string();
                    if self.tools.insert(item_id.clone()) {
                        events.push(AgentEvent::ToolStarted { item_id, name: friendly(text_at(block, "/name")), detail: describe(&block["input"]) });
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn results(&mut self, message: &Value) -> Vec<AgentEvent> {
        let blocks = message["message"]["content"].as_array().into_iter().flatten().filter(|b| text_at(b, "/type") == "tool_result");
        let mut events = vec![];
        for block in blocks {
            let item_id = text_at(block, "/tool_use_id").to_string();
            if !self.done.insert(item_id.clone()) {
                continue;
            }
            let output = match &block["content"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            events.push(AgentEvent::ToolFinished { item_id, ok: !block["is_error"].as_bool().unwrap_or(false), output: clip(&output, 12_000) });
        }
        events
    }

    fn result(&mut self, message: &Value) -> Vec<AgentEvent> {
        let Some(turn_id) = self.active.take() else { return vec![] };
        self.asks.clear();
        let n = |k: &str| message["usage"][k].as_u64().unwrap_or(0);
        self.usage.total_input += n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
        self.usage.total_cached += n("cache_read_input_tokens");
        self.usage.total_output += n("output_tokens");
        let compact = std::mem::take(&mut self.compact);
        self.usage.reported_cost_usd = message["total_cost_usd"].as_f64();
        self.usage.context_window = message["modelUsage"].as_object().and_then(|m| m.values().filter_map(|u| u["contextWindow"].as_u64()).max()).or(self.usage.context_window);
        let failed = message["is_error"].as_bool().unwrap_or(false) || text_at(message, "/subtype") != "success";
        let end = if std::mem::take(&mut self.interrupting) && failed {
            AgentEvent::TurnInterrupted { turn_id }
        } else if failed {
            let reason = [text_at(message, "/result"), text_at(message, "/errors/0"), text_at(message, "/subtype")].into_iter().find(|s| !s.is_empty());
            AgentEvent::TurnFailed { turn_id, message: reason.unwrap_or("Claude Code ended the turn without saying why").into() }
        } else {
            AgentEvent::TurnCompleted { turn_id }
        };
        let mut events = vec![AgentEvent::UsageObserved { usage: self.usage.clone() }];
        // It ends well without a word when there was too little to shorten.
        if compact == Compact::Asked && matches!(end, AgentEvent::TurnCompleted { .. }) {
            events.push(AgentEvent::CompactFailed { message: Some(text_at(message, "/result")).filter(|m| !m.is_empty()).unwrap_or("There is not enough to compact yet.").into() });
        }
        events.push(end);
        events
    }

    fn begin(&mut self, turn: Turn) -> Output {
        self.turns += 1;
        let turn_id = format!("claude-{}", self.turns);
        self.active = Some(turn_id.clone());
        self.interrupting = false;
        // The pictures come first, as Anthropic recommends.
        let pictures = turn.images.iter().filter_map(|path| {
            let bytes = std::fs::read(path).ok()?;
            Some(json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(bytes) } }))
        });
        let mut content: Vec<Value> = pictures.collect();
        self.compact = if turn.compact { Compact::Asked } else { Compact::Idle };
        let text = if turn.compact {
            format!("/compact {}", turn.text).trim_end().to_string()
        } else if turn.text.starts_with('/') {
            // An invisible character keeps Claude Code from taking the message for one of its own commands.
            format!("\u{200b}{}", turn.text)
        } else {
            turn.text
        };
        content.push(json!({ "type": "text", "text": text }));
        let message = json!({ "type": "user", "message": { "role": "user", "content": content }, "parent_tool_use_id": null, "session_id": self.session.clone().unwrap_or_default() });
        Output { send: vec![message], events: vec![AgentEvent::TurnStarted { turn_id }] }
    }
}

/// `mcp__rovora__submit_screen` → `rovora · submit_screen`
fn friendly(name: &str) -> String {
    name.strip_prefix("mcp__").and_then(|n| n.split_once("__")).map_or_else(|| name.to_string(), |(server, tool)| format!("{server} · {tool}"))
}

fn describe(input: &Value) -> String {
    ["command", "file_path", "path", "pattern", "query", "url"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .map_or_else(|| if input.as_object().is_some_and(|o| !o.is_empty()) { clip(&input.to_string(), 1200) } else { String::new() }, Into::into)
}

/// Claude Code lists its default as "Default (recommended)", next to the model it stands for. People
/// need to see which model they are using, so the two become one entry under the model's own name.
fn models(listed: &[Value]) -> Vec<ModelInfo> {
    let default = listed.iter().find(|m| text_at(m, "/value") == "default");
    let stands_for = default.map(|m| text_at(m, "/resolvedModel")).unwrap_or_default();
    let twin = listed.iter().find(|m| !stands_for.is_empty() && text_at(m, "/value") != "default" && text_at(m, "/resolvedModel") == stands_for).map(|m| text_at(m, "/value"));
    listed
        .iter()
        .filter(|m| twin.is_none() || text_at(m, "/value") != "default")
        .map(|m| {
            let (id, about) = (text_at(m, "/value"), text_at(m, "/description"));
            // Without a twin, the description still starts with the name: "Opus 5.6 · For complex work".
            let named = about.split_once(" · ").filter(|_| id == "default");
            let efforts: Vec<String> = m["supportedEffortLevels"].as_array().into_iter().flatten().filter_map(|e| Some(e.as_str()?.to_string())).collect();
            ModelInfo {
                id: id.into(),
                name: named.map_or(text_at(m, "/displayName"), |(name, _)| name).into(),
                description: named.map_or(about, |(_, rest)| rest).into(),
                is_default: id == twin.unwrap_or("default"),
                reasoning: !efforts.is_empty(),
                efforts,
                default_effort: None,
            }
        })
        .collect()
}

impl Protocol for Claude {
    fn hello(&mut self) -> Vec<Value> {
        vec![json!({ "type": "control_request", "request_id": "rovora-init", "request": { "subtype": "initialize", "hooks": null } })]
    }

    fn receive(&mut self, message: Value) -> Output {
        let events = match text_at(&message, "/type") {
            "control_response" if text_at(&message, "/response/request_id") == "rovora-init" => {
                let models = models(message.pointer("/response/response/models").and_then(Value::as_array).map_or(&[], Vec::as_slice));
                vec![AgentEvent::Ready { version: self.config.install.version.clone(), account: self.auth.label.clone(), billing: self.auth.billing.clone(), models }]
            }
            "control_response" => vec![],
            "control_request" if text_at(&message, "/request/subtype") == "can_use_tool" => {
                let id = text_at(&message, "/request_id").to_string();
                let request = message["request"].clone();
                let session_scope = request["permission_suggestions"].as_array().is_some_and(|s| !s.is_empty());
                let event = AgentEvent::PermissionRequested {
                    request_id: id.clone(), title: format!("Use {}?", friendly(text_at(&request, "/tool_name"))), detail: describe(&request["input"]), session_scope,
                };
                self.asks.insert(id, request);
                vec![event]
            }
            "control_request" => {
                let refusal = json!({ "type": "control_response", "response": { "subtype": "error", "request_id": message["request_id"], "error": "RoVora Studio does not support this request" } });
                return Output { send: vec![refusal], events: vec![AgentEvent::Unknown { method: text_at(&message, "/request/subtype").into() }] };
            }
            "control_cancel_request" => {
                self.asks.remove(text_at(&message, "/request_id"));
                vec![]
            }
            "system" if text_at(&message, "/subtype") == "init" => {
                let native_id = text_at(&message, "/session_id").to_string();
                match self.session.replace(native_id.clone()) {
                    Some(old) if old == native_id && self.turns > 1 => vec![],
                    Some(_) => vec![AgentEvent::SessionResumed { native_id }],
                    None => vec![AgentEvent::SessionCreated { native_id }],
                }
            }
            "system" if text_at(&message, "/subtype") == "status" => match (text_at(&message, "/status"), text_at(&message, "/compact_result")) {
                ("compacting", _) => vec![AgentEvent::Compacting { auto: self.compact != Compact::Asked }],
                (_, "") | (_, "success") => vec![],
                // The end of the turn says why, when a person asked for it.
                _ if self.compact == Compact::Asked => vec![],
                _ => vec![AgentEvent::CompactFailed { message: String::new() }],
            },
            "system" if text_at(&message, "/subtype") == "compact_boundary" => {
                let data = &message["compact_metadata"];
                let n = |k: &str| data[k].as_u64().unwrap_or(0);
                self.compact = Compact::Done;
                // The fixed instructions come on top of post_tokens, so the next request has the real number.
                self.usage.context_tokens = 0;
                let auto = text_at(data, "/trigger") == "auto";
                vec![AgentEvent::Compacted { auto, before: n("pre_tokens"), after: n("post_tokens") }, AgentEvent::UsageObserved { usage: self.usage.clone() }]
            }
            "user" if self.compact == Compact::Done && message["message"]["content"].is_string() => {
                self.compact = Compact::Idle;
                let text = text_at(&message, "/message/content");
                vec![AgentEvent::CompactSummary { text: text.split_once("Summary:\n").map_or(text, |(_, s)| s).trim().into() }]
            }
            "stream_event" if message["parent_tool_use_id"].is_null() => self.stream(&message["event"]),
            "assistant" if message["parent_tool_use_id"].is_null() => self.assistant(&message),
            "user" if message["parent_tool_use_id"].is_null() => self.results(&message),
            "result" => self.result(&message),
            "system" | "stream_event" | "assistant" | "user" | "rate_limit_event" | "tool_progress" | "auth_status" | "keep_alive" | "tool_use_summary" => vec![],
            other => vec![AgentEvent::Unknown { method: other.into() }],
        };
        Output { send: vec![], events }
    }

    fn turn(&mut self, turn: Turn) -> Output {
        if !self.auth.embedded {
            let message = format!("{}. Sign in to Claude Code from Settings, then send this again.", self.auth.label);
            return Output::event(AgentEvent::TurnFailed { turn_id: String::new(), message });
        }
        let wanted = (turn.model.clone(), turn.effort.clone());
        if wanted != self.running {
            // Effort is a launch option, so the session is resumed with new arguments.
            self.running = wanted;
            self.relaunch = Some(turn);
            return Output::default();
        }
        self.begin(turn)
    }

    fn restart(&mut self) -> Option<(Command, Turn)> {
        let turn = self.relaunch.take()?;
        let (model, effort) = &self.running;
        Some((command(&self.config, model.as_deref(), effort.as_deref(), self.session.as_deref()), turn))
    }

    fn interrupt(&mut self) -> Output {
        if self.active.is_none() {
            return Output::default();
        }
        self.interrupting = true;
        Output::send(json!({ "type": "control_request", "request_id": format!("rovora-stop-{}", self.turns), "request": { "subtype": "interrupt" } }))
    }

    fn decide(&mut self, key: &str, decision: Decision) -> Output {
        let Some(request) = self.asks.remove(key) else {
            return Output::event(AgentEvent::Notice { message: "That request has already ended.".into() });
        };
        let answer = match decision {
            Decision::Deny => json!({ "behavior": "deny", "message": "The user declined this action." }),
            Decision::AllowOnce => json!({ "behavior": "allow", "updatedInput": request["input"] }),
            Decision::AllowSession => json!({ "behavior": "allow", "updatedInput": request["input"], "updatedPermissions": request["permission_suggestions"] }),
        };
        Output {
            send: vec![json!({ "type": "control_response", "response": { "subtype": "success", "request_id": key, "response": answer } })],
            events: vec![AgentEvent::PermissionDecided { request_id: key.into(), decision }],
        }
    }

    fn closed(&mut self, stderr: &str) -> Vec<AgentEvent> {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it exited without an error message");
        let mut events = vec![];
        if let Some(turn_id) = self.active.take() {
            events.push(AgentEvent::TurnFailed { turn_id, message: "Claude Code stopped before the turn finished".into() });
        }
        self.asks.clear();
        events.push(AgentEvent::Disconnected { reason: format!("Claude Code stopped: {last}") });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(embedded: bool) -> Claude {
        Claude::new(
            Config {
                provider: rovora_contracts::Provider::Claude,
                install: Install { path: "claude".into(), version: "2.1.355".into(), origin: "PATH" },
                cwd: ".".into(), resume: None, instructions: String::new(), tools: None, folders: vec![], access: Access::ReadOnly, compact: Default::default(),
            },
            ClaudeAuth { label: "x".into(), billing: "y".into(), embedded },
        )
    }

    #[test]
    fn turns_need_a_known_sign_in() {
        for (status, embedded) in [
            (json!({ "authMethod": "claude.ai", "apiProvider": "firstParty" }), true),
            (json!({ "authMethod": "oauth_token", "apiProvider": "firstParty" }), true),
            (json!({ "authMethod": "something_new", "apiProvider": "firstParty" }), false),
            (json!({ "authMethod": "none", "apiProvider": "firstParty" }), false),
            (json!({ "authMethod": "api_key", "apiProvider": "firstParty" }), true),
            (json!({ "authMethod": "third_party", "apiProvider": "bedrock" }), true),
        ] {
            assert_eq!(classify(&status).embedded, embedded, "{status}");
        }
        let out = claude(false).turn(Turn { text: "hi".into(), ..Default::default() });
        assert!(out.send.is_empty() && matches!(out.events[0], AgentEvent::TurnFailed { .. }));
    }

    #[test]
    fn streams_text_and_only_the_result_completes_the_turn() {
        let mut c = claude(true);
        c.turn(Turn { text: "hi".into(), ..Default::default() });
        for m in [
            json!({ "type": "stream_event", "event": { "type": "message_start", "message": { "id": "m", "usage": { "input_tokens": 5 } } } }),
            json!({ "type": "stream_event", "event": { "type": "content_block_start", "content_block": { "type": "text" } } }),
        ] {
            c.receive(m);
        }
        let delta = c.receive(json!({ "type": "stream_event", "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "He" } } })).events;
        let whole = c.receive(json!({ "type": "assistant", "message": { "id": "m", "content": [{ "type": "text", "text": "Hey" }] } })).events;
        let (AgentEvent::MessageDelta { item_id: a, .. }, AgentEvent::MessageFinal { item_id: b, .. }) = (&delta[0], &whole[0]) else { panic!() };
        assert_eq!(a, b);
        let done = json!({ "type": "result", "subtype": "success", "is_error": false, "usage": {} });
        assert!(matches!(c.receive(done.clone()).events[1], AgentEvent::TurnCompleted { .. }));
        assert!(c.receive(done).events.is_empty());
    }

    #[test]
    fn compacting_reports_what_it_did() {
        let mut c = claude(true);
        let sent = c.turn(Turn { text: "keep the names".into(), compact: true, ..Default::default() }).send;
        assert_eq!(sent[0]["message"]["content"][0]["text"], "/compact keep the names");
        assert_eq!(c.receive(json!({ "type": "system", "subtype": "status", "status": "compacting" })).events, vec![AgentEvent::Compacting { auto: false }]);
        assert!(c.receive(json!({ "type": "system", "subtype": "status", "status": null, "compact_result": "success" })).events.is_empty());
        let done = c.receive(json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 5642, "post_tokens": 1272 } })).events;
        assert_eq!(done[0], AgentEvent::Compacted { auto: false, before: 5642, after: 1272 });
        let summary = c.receive(json!({ "type": "user", "message": { "content": "This session is being continued.\nSummary:\n1. A fox" } })).events;
        assert_eq!(summary, vec![AgentEvent::CompactSummary { text: "1. A fox".into() }]);
        let end = c.receive(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "", "usage": {} })).events;
        assert!(end.len() == 2 && matches!(&end[0], AgentEvent::UsageObserved { usage } if usage.context_tokens == 0));
        // Too short to compact: the turn succeeds and says so.
        c.turn(Turn { compact: true, ..Default::default() });
        let end = c.receive(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "Not enough messages to compact.", "usage": {} })).events;
        assert_eq!(end[1], AgentEvent::CompactFailed { message: "Not enough messages to compact.".into() });
        // By itself, in the middle of a turn. A failure there is not the user's business.
        c.turn(Turn { text: "/voxel make a duck".into(), ..Default::default() });
        assert_eq!(c.receive(json!({ "type": "system", "subtype": "status", "status": "compacting" })).events, vec![AgentEvent::Compacting { auto: true }]);
        assert_eq!(c.receive(json!({ "type": "system", "subtype": "status", "status": null, "compact_result": "failed", "compact_error": "too_few_groups" })).events, vec![AgentEvent::CompactFailed { message: String::new() }]);
    }

    #[test]
    fn messages_are_never_commands() {
        let mut c = claude(true);
        let sent = c.turn(Turn { text: "/clear the shelf".into(), ..Default::default() }).send;
        assert_eq!(sent[0]["message"]["content"][0]["text"], "\u{200b}/clear the shelf");
    }

    #[test]
    fn an_error_marked_success_is_a_failure() {
        let mut c = claude(true);
        c.turn(Turn { text: "hi".into(), ..Default::default() });
        let events = c.receive(json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Not logged in" })).events;
        assert_eq!(events[1], AgentEvent::TurnFailed { turn_id: "claude-1".into(), message: "Not logged in".into() });
    }

    #[test]
    fn permissions_round_trip_and_changing_effort_relaunches() {
        let mut c = claude(true);
        c.receive(json!({ "type": "control_request", "request_id": "r", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } } }));
        assert_eq!(c.decide("r", Decision::Deny).send[0]["response"]["response"]["behavior"], "deny");
        assert!(c.decide("r", Decision::AllowOnce).send.is_empty());
        assert!(c.turn(Turn { text: "a".into(), effort: Some("high".into()), ..Default::default() }).send.is_empty());
        let (command, turn) = c.restart().unwrap();
        assert!(command.get_args().any(|a| a == "high") && turn.text == "a");
        assert_eq!(c.turn(turn).send.len(), 1);
    }

    #[test]
    fn the_default_model_goes_by_its_real_name() {
        let default = json!({ "value": "default", "resolvedModel": "o", "displayName": "Default (recommended)", "description": "Opus 9 · For work" });
        let opus = json!({ "value": "opus", "resolvedModel": "o", "displayName": "Opus 9", "description": "For work" });
        let haiku = json!({ "value": "haiku", "resolvedModel": "h", "displayName": "Haiku 9" });
        let short = |list: &[Value]| models(list).into_iter().map(|m| (m.id, m.name, m.is_default)).collect::<Vec<_>>();
        assert_eq!(short(&[default.clone(), opus, haiku.clone()]), [("opus".into(), "Opus 9".into(), true), ("haiku".into(), "Haiku 9".into(), false)]);
        assert_eq!(short(&[default, haiku])[0], ("default".into(), "Opus 9".into(), true));
    }

    #[test]
    fn malformed_messages_do_not_panic() {
        let mut c = claude(true);
        for bad in [json!({}), json!([1]), json!({ "type": "assistant" }), json!({ "type": "result" }), json!({ "type": "stream_event" }), json!({ "type": "control_request" })] {
            c.receive(bad);
        }
    }
}
