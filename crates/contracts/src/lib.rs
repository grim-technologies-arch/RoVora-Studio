//! Types shared by every RoVora crate. No I/O lives here.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Claude,
    Opencode,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Codex, Provider::Claude, Provider::Opencode];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Codex => "Codex",
            Provider::Claude => "Claude Code",
            Provider::Opencode => "OpenCode",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Provider::Codex => "codex",
            Provider::Claude => "claude",
            Provider::Opencode => "opencode",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
}

/// A model exactly as the installed provider advertised it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub is_default: bool,
    /// Ordered from least to most reasoning. Empty when the model has no effort control.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// Whether the model can reason before answering, even without selectable effort levels.
    #[serde(default)]
    pub reasoning: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Tokens occupying the context window after the latest request.
    pub context_tokens: u64,
    pub context_window: Option<u64>,
    /// Totals for the whole session.
    pub total_input: u64,
    pub total_cached: u64,
    pub total_output: u64,
    pub total_reasoning: u64,
    /// Only set when the provider itself reports a cost.
    pub reported_cost_usd: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    AllowOnce,
    AllowSession,
    Deny,
}

/// Provider-neutral events. `TurnCompleted` is only produced by a native completion event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AgentEvent {
    Ready { version: String, account: String, billing: String, models: Vec<ModelInfo> },
    SessionCreated { native_id: String },
    SessionResumed { native_id: String },
    TurnStarted { turn_id: String },
    MessageDelta { item_id: String, text: String },
    /// Authoritative full text; replaces any accumulated deltas.
    MessageFinal { item_id: String, text: String },
    ReasoningDelta { text: String },
    ToolStarted { item_id: String, name: String, detail: String },
    ToolFinished { item_id: String, ok: bool, output: String },
    ImageStarted { item_id: String },
    /// A picture the provider made. `path` is the provider's own copy; `data` is base64 when there is no file.
    ImageFinished { item_id: String, prompt: String, path: Option<String>, data: String, failure: Option<String> },
    PlanUpdated { steps: Vec<(String, bool)> },
    PermissionRequested { request_id: String, title: String, detail: String, session_scope: bool },
    PermissionDecided { request_id: String, decision: Decision },
    UsageObserved { usage: Usage },
    /// The provider is replacing the conversation so far with a summary. `auto` means nobody asked for it.
    Compacting { auto: bool },
    /// It did. `before` is the tokens in context, `after` the tokens of what took the conversation's place, without
    /// the fixed instructions. Both are 0 when the provider does not measure them.
    Compacted { auto: bool, before: u64, after: u64 },
    /// The summary the provider goes on with.
    CompactSummary { text: String },
    /// Nothing changed. The message is empty when there is nothing to tell the user.
    CompactFailed { message: String },
    TurnCompleted { turn_id: String },
    TurnInterrupted { turn_id: String },
    TurnFailed { turn_id: String, message: String },
    Notice { message: String },
    /// An event this version does not understand. Kept so nothing is dropped silently.
    Unknown { method: String },
    Disconnected { reason: String },
}

/// Permission classes are independent: granting one never grants another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionClass {
    Inspect,
    LocalWrite,
    StudioWrite,
    PaidGeneration,
    AssetUpload,
    PublicPublish,
}

/// The exact Studio session and place a task is allowed to touch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioTarget {
    pub studio_id: String,
    pub studio_name: String,
    pub place_id: i64,
    pub game_id: i64,
    pub place_name: String,
}

/// How a result was obtained. Never collapse these into one "verified" flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Evidence {
    StaticAnalysis,
    SyntheticPreview,
    /// Measured by Roblox's own layout engine inside a frame of the device's size.
    StudioLayout,
    StudioCapture,
    Interaction,
    Manual,
    Skipped,
}

impl Evidence {
    pub fn label(self) -> &'static str {
        match self {
            Evidence::StaticAnalysis => "Static analysis",
            Evidence::SyntheticPreview => "Synthetic preview",
            Evidence::StudioLayout => "Studio layout",
            Evidence::StudioCapture => "Studio capture",
            Evidence::Interaction => "Interaction",
            Evidence::Manual => "Manual",
            Evidence::Skipped => "Skipped",
        }
    }
}

/// Reads a string at a JSON pointer, or "" when absent.
pub fn text_at<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or_default()
}
