//! Things an agent asks a person to do in the app.
//!
//! The agent's tool server writes a request and waits. The app shows it, and only the app
//! can carry it out. The tool server has no key and no way to upload.

use std::{fs, path::{Path, PathBuf}, thread::sleep, time::{Duration, Instant, SystemTime}};

use rovora_assets::files;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ask {
    /// Upload library assets to Roblox.
    Upload,
    /// Put an uploaded model into the open place.
    Insert,
    /// Run a model script in Blender.
    Blender,
}

/// What to run in Blender. The app shows it and runs exactly this, so it cannot change after the answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub name: String,
    pub script: String,
    /// A skill's own Blender program, which gets the script as its first argument.
    pub runner: Option<PathBuf>,
    pub args: Vec<String>,
    /// Height of the finished model in studs.
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub ask: Ask,
    pub assets: Vec<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Job>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Reply {
    ok: bool,
    text: String,
}

fn folder(project: &Path) -> PathBuf {
    project.join(".rovora").join("requests")
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() < 60 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    crate::write_atomic(path, &serde_json::to_vec(value).map_err(|e| e.to_string())?)
}

/// Requests nobody has answered.
pub fn waiting(project: &Path) -> Vec<Request> {
    let files = fs::read_dir(folder(project)).into_iter().flatten().flatten().map(|e| e.path());
    let mut found: Vec<Request> = files
        .filter(|p| p.to_string_lossy().ends_with(".ask.json"))
        .filter_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok())
        .filter(|r: &Request| valid(&r.id) && !folder(project).join(format!("{}.reply.json", r.id)).exists())
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

pub fn answer(project: &Path, id: &str, ok: bool, text: &str) -> Result<(), String> {
    if !valid(id) {
        return Err("That request is not valid".into());
    }
    // The agent may have stopped waiting; then there is nobody to tell.
    if !folder(project).join(format!("{id}.ask.json")).exists() {
        return Ok(());
    }
    write(&folder(project).join(format!("{id}.reply.json")), &Reply { ok, text: text.into() })
}

/// Removes everything, for requests left by an agent that is gone.
pub fn clear(project: &Path) {
    let _ = fs::remove_dir_all(folder(project));
}

/// Asks and waits. `Err` carries the reason a person or Roblox gave.
pub fn ask(project: &Path, ask: Ask, assets: Vec<String>, reason: &str, patience: Duration) -> Result<String, String> {
    send(project, Request { id: String::new(), ask, assets, reason: reason.into(), job: None }, patience)
}

/// Asks to run a model script in Blender.
pub fn ask_blender(project: &Path, job: Job, reason: &str, patience: Duration) -> Result<String, String> {
    send(project, Request { id: String::new(), ask: Ask::Blender, assets: vec![], reason: reason.into(), job: Some(job) }, patience)
}

fn send(project: &Path, request: Request, patience: Duration) -> Result<String, String> {
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let id = format!("{nanos}-{}", std::process::id());
    let (question, reply) = (folder(project).join(format!("{id}.ask.json")), folder(project).join(format!("{id}.reply.json")));
    write(&question, &Request { id, reason: request.reason.chars().take(300).collect(), ..request })?;
    let started = Instant::now();
    let result = loop {
        if let Some(r) = fs::read(&reply).ok().and_then(|b| serde_json::from_slice::<Reply>(&b).ok()) {
            break if r.ok { Ok(r.text) } else { Err(r.text) };
        }
        if !question.exists() {
            break Err("The request was cancelled in RoVora Studio.".into());
        }
        if started.elapsed() > patience {
            break Err("Nobody answered in RoVora Studio. Nothing was done. Tell the user, and do not ask again unless they want it.".into());
        }
        sleep(Duration::from_millis(150));
    };
    let _ = files::remove(&question);
    let _ = files::remove(&reply);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_waits_for_a_person() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let asking = std::thread::spawn({
            let root = root.clone();
            move || ask(&root, Ask::Upload, vec!["coin".into()], "for the shop", Duration::from_secs(10))
        });
        let found = loop {
            if let Some(r) = waiting(&root).pop() {
                break r;
            }
            sleep(Duration::from_millis(10));
        };
        assert_eq!((found.ask, found.assets.clone()), (Ask::Upload, vec!["coin".to_string()]));
        answer(&root, &found.id, true, "coin is rbxassetid://12345").unwrap();
        assert!(waiting(&root).is_empty());
        assert_eq!(asking.join().unwrap().unwrap(), "coin is rbxassetid://12345");
        assert!(ask(&root, Ask::Upload, vec![], "", Duration::from_millis(1)).unwrap_err().contains("Nobody answered"));
        assert!(answer(&root, "../../x", true, "").is_err());
    }
}
