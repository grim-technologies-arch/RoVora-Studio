//! A minimal MCP client for stdio servers.

use std::{
    collections::HashMap,
    process::Command,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}, mpsc},
    thread,
    time::Duration,
};

use rovora_process::{JsonProcess, Line};
use serde_json::{Value, json};

type Pending = Arc<Mutex<Option<HashMap<u64, mpsc::Sender<Value>>>>>;

pub struct McpClient {
    process: Arc<JsonProcess>,
    /// `None` once the server has exited.
    pending: Pending,
    next: AtomicU64,
    tools: Vec<String>,
    pub server: String,
}

#[derive(Clone, Debug, Default)]
pub struct ToolReply {
    pub text: String,
    /// Base64 image payloads.
    pub images: Vec<String>,
}

const GONE: &str = "Studio's MCP server stopped. Reconnect to continue.";

impl McpClient {
    pub fn start(command: Command, client: &str) -> Result<Self, String> {
        let (process, lines) = JsonProcess::spawn(command).map_err(|e| format!("Could not start the MCP server: {e}"))?;
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let waiting = pending.clone();
        thread::spawn(move || {
            while let Ok(line) = lines.recv_blocking() {
                match line {
                    Line::Json(message) => {
                        // Late, duplicate and unknown ids find no waiter and are ignored.
                        let id = message["id"].as_u64().filter(|_| message.get("method").is_none());
                        let sender = id.and_then(|id| waiting.lock().unwrap().as_mut()?.remove(&id));
                        if let Some(sender) = sender {
                            let _ = sender.send(message);
                        }
                    }
                    Line::Text(_) => {}
                    Line::Closed(_) => break,
                }
            }
            *waiting.lock().unwrap() = None;
        });
        let mut this = Self { process, pending, next: AtomicU64::new(1), tools: vec![], server: String::new() };
        let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": client, "version": env!("CARGO_PKG_VERSION") } });
        let info = this.request("initialize", hello, Duration::from_secs(20))?;
        this.server = format!("{} {}", info["serverInfo"]["name"].as_str().unwrap_or("MCP"), info["serverInfo"]["version"].as_str().unwrap_or(""));
        this.process.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).map_err(|e| e.to_string())?;
        let mut cursor = Value::Null;
        loop {
            let params = if cursor.is_null() { json!({}) } else { json!({ "cursor": cursor }) };
            let page = this.request("tools/list", params, Duration::from_secs(20))?;
            this.tools.extend(page["tools"].as_array().into_iter().flatten().filter_map(|t| Some(t["name"].as_str()?.to_string())));
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                break;
            }
        }
        Ok(this)
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t == name)
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().as_mut().ok_or(GONE)?.insert(id, tx);
        if self.process.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).is_err() {
            return Err(GONE.into());
        }
        let message = rx.recv_timeout(timeout).map_err(|e| {
            if let Some(pending) = self.pending.lock().unwrap().as_mut() {
                pending.remove(&id);
            }
            match e {
                mpsc::RecvTimeoutError::Timeout => format!("{method} did not finish within {} seconds. Its outcome is unknown; check Studio before trying again.", timeout.as_secs()),
                mpsc::RecvTimeoutError::Disconnected => GONE.to_string(),
            }
        })?;
        match message.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("The MCP server reported an error").to_string()),
            None => Ok(message["result"].clone()),
        }
    }

    pub fn call(&self, tool: &str, args: Value, timeout: Duration) -> Result<ToolReply, String> {
        let result = self.request("tools/call", json!({ "name": tool, "arguments": args }), timeout)?;
        let mut reply = ToolReply::default();
        for part in result["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("text") => {
                    if !reply.text.is_empty() {
                        reply.text.push('\n');
                    }
                    reply.text.push_str(part["text"].as_str().unwrap_or_default());
                }
                Some("image") => reply.images.extend(part["data"].as_str().map(Into::into)),
                _ => {}
            }
        }
        if result["isError"].as_bool().unwrap_or(false) { Err(reply.text) } else { Ok(reply) }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.process.stop();
    }
}
