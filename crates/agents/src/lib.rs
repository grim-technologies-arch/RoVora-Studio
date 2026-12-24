//! Native provider sessions. Each adapter runs the provider's own unmodified binary and its
//! own sign-in. RoVora never reads, stores or forwards provider credentials.

mod claude;
mod codex;
mod discover;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

use rovora_contracts::{AgentEvent, Decision, Provider};
use rovora_process::{JsonProcess, Line};
use serde_json::Value;

pub use claude::{ClaudeAuth, auth as claude_auth, handoff as claude_handoff, login as claude_login};
pub use discover::{Install, find};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// May read project files, never change them.
    #[default]
    ReadOnly,
    /// May edit inside the project folder. The provider still asks before anything riskier.
    Edit,
}

/// Seconds a RoVora tool may take: some wait for a person to look at a request.
pub(crate) const TOOL_PATIENCE: u64 = 900;

#[derive(Clone, Debug)]
pub struct Tools {
    pub command: PathBuf,
    pub args: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub provider: Provider,
    pub install: Install,
    pub cwd: PathBuf,
    /// Native id of the session to continue.
    pub resume: Option<String>,
    /// Extra developer instructions. Kept short; detail is loaded through tools.
    pub instructions: String,
    pub tools: Option<Tools>,
    /// Folders outside the project the agent may read without asking, such as the skill library.
    pub folders: Vec<PathBuf>,
    pub access: Access,
    pub compact: AutoCompact,
}

/// When a provider may shorten a long conversation without being asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoCompact {
    pub on: bool,
    /// Tokens at which it happens. `None` leaves it to the provider, which knows its models.
    pub window: Option<u64>,
}

impl Default for AutoCompact {
    fn default() -> Self {
        Self { on: true, window: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub text: String,
    /// PNG files the model should see.
    pub images: Vec<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Shorten the conversation instead of answering. `text` is then what the summary should keep.
    pub compact: bool,
}

/// Translates one provider's protocol. Pure state, so it can be tested from recorded messages.
pub(crate) trait Protocol: Send {
    /// Messages to send as soon as the process starts.
    fn hello(&mut self) -> Vec<Value>;
    fn receive(&mut self, message: Value) -> Output;
    fn turn(&mut self, turn: Turn) -> Output;
    fn interrupt(&mut self) -> Output;
    fn decide(&mut self, request: &str, decision: Decision) -> Output;
    /// The process ended. An unfinished turn must be reported as failed.
    fn closed(&mut self, stderr: &str) -> Vec<AgentEvent>;
    /// Set when the next turn needs different launch arguments.
    fn restart(&mut self) -> Option<(std::process::Command, Turn)> {
        None
    }
}

#[derive(Default)]
pub(crate) struct Output {
    pub send: Vec<Value>,
    pub events: Vec<AgentEvent>,
}

impl Output {
    fn event(event: AgentEvent) -> Self {
        Self { send: vec![], events: vec![event] }
    }
    fn send(message: Value) -> Self {
        Self { send: vec![message], events: vec![] }
    }
}

struct Shared {
    protocol: Box<dyn Protocol>,
    process: Option<Arc<JsonProcess>>,
    /// Increases on restart so output from a replaced process is ignored.
    generation: u64,
}

pub struct Agent {
    shared: Arc<Mutex<Shared>>,
    events: async_channel::Sender<AgentEvent>,
}

impl Agent {
    pub fn connect(config: Config) -> Result<(Self, async_channel::Receiver<AgentEvent>), String> {
        let (events, rx) = async_channel::unbounded();
        let (protocol, command): (Box<dyn Protocol>, _) = match config.provider {
            Provider::Codex => {
                let command = codex::command(&config);
                (Box::new(codex::Codex::new(config)), command)
            }
            Provider::Claude => {
                let auth = claude::auth(&config.install);
                let command = claude::command(&config, None, None, config.resume.as_deref());
                (Box::new(claude::Claude::new(config, auth)), command)
            }
        };
        let agent = Self { shared: Arc::new(Mutex::new(Shared { protocol, process: None, generation: 0 })), events };
        agent.launch(command)?;
        Ok((agent, rx))
    }

    fn launch(&self, command: std::process::Command) -> Result<(), String> {
        let (process, lines) = JsonProcess::spawn(command).map_err(|e| format!("Could not start the provider: {e}"))?;
        let (generation, hello) = {
            let mut shared = self.shared.lock().unwrap();
            shared.generation += 1;
            shared.process = Some(process.clone());
            (shared.generation, shared.protocol.hello())
        };
        for message in hello {
            process.send(&message).map_err(|e| format!("The provider stopped during start-up: {e}"))?;
        }
        let (shared, events) = (self.shared.clone(), self.events.clone());
        thread::spawn(move || {
            while let Ok(line) = lines.recv_blocking() {
                let output = {
                    let mut shared = shared.lock().unwrap();
                    if shared.generation != generation {
                        return;
                    }
                    match line {
                        Line::Json(message) => shared.protocol.receive(message),
                        Line::Text(_) => continue,
                        Line::Closed(stderr) => {
                            shared.process = None;
                            Output { send: vec![], events: shared.protocol.closed(&stderr) }
                        }
                    }
                };
                deliver(output, &process, &events);
            }
        });
        Ok(())
    }

    fn run(&self, act: Box<dyn FnOnce(&mut dyn Protocol) -> Output + '_>) {
        let (output, process, restart) = {
            let mut shared = self.shared.lock().unwrap();
            let output = act(shared.protocol.as_mut());
            (output, shared.process.clone(), shared.protocol.restart())
        };
        if let Some((command, turn)) = restart {
            if let Some(old) = process {
                self.shared.lock().unwrap().generation += 1;
                old.stop();
            }
            if let Err(message) = self.launch(command) {
                let _ = self.events.send_blocking(AgentEvent::Disconnected { reason: message });
                return;
            }
            self.run(Box::new(|p| p.turn(turn)));
            return;
        }
        match process {
            Some(process) => deliver(output, &process, &self.events),
            None => {
                let _ = self.events.send_blocking(AgentEvent::Disconnected { reason: "The provider is not running. Reconnect to continue.".into() });
            }
        }
    }

    pub fn turn(&self, turn: Turn) {
        self.run(Box::new(|p| p.turn(turn)));
    }
    pub fn interrupt(&self) {
        self.run(Box::new(|p| p.interrupt()));
    }
    pub fn decide(&self, request: &str, decision: Decision) {
        self.run(Box::new(|p| p.decide(request, decision)));
    }
}

fn deliver(output: Output, process: &JsonProcess, events: &async_channel::Sender<AgentEvent>) {
    for message in output.send {
        // A failed write means the process is ending; the reader thread reports that.
        let _ = process.send(&message);
    }
    for event in output.events {
        let _ = events.send_blocking(event);
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let mut shared = self.shared.lock().unwrap();
        shared.generation += 1;
        if let Some(process) = shared.process.take() {
            process.stop();
        }
    }
}

/// Keeps very long tool output out of the UI and database while staying useful.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let cut = |i: usize, up: bool| (0..=3).map(|d| if up { i + d } else { i - d }).find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    let (head, tail) = (cut(max * 2 / 3, false), cut(text.len() - max / 3, true));
    format!("{}\n… {} bytes hidden …\n{}", &text[..head], tail - head, &text[tail..])
}
