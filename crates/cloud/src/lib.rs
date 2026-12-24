//! Roblox Open Cloud: checking an API key and uploading assets with it.
//!
//! An upload that may have reached Roblox is never sent again by this crate.

use std::{thread::sleep, time::{Duration, Instant}};

use serde_json::{Value, json};

/// Where people create a key.
pub const KEY_PAGE: &str = "https://create.roblox.com/dashboard/credentials?activeTab=ApiKeysTab";
const BASE: &str = "https://apis.roblox.com";
/// Roblox's limit for one upload.
pub const MAX_BYTES: usize = 20 << 20;

/// The key's place in Windows Credential Manager or the macOS keychain.
pub struct Vault(keyring::Entry);

impl Vault {
    pub fn open(service: &str) -> Result<Self, String> {
        keyring::Entry::new(service, "roblox-open-cloud").map(Self).map_err(|e| format!("The system's password store is not available: {e}"))
    }

    pub fn load(&self) -> Option<String> {
        self.0.get_secret().ok().and_then(|b| String::from_utf8(b).ok()).filter(|k| !k.is_empty())
    }

    pub fn save(&self, key: &str) -> Result<(), String> {
        // Raw bytes: stored as text, a long key would not fit Windows' 2560 byte limit.
        self.0.set_secret(key.as_bytes()).map_err(|e| format!("The key could not be stored: {e}"))
    }

    pub fn forget(&self) -> Result<(), String> {
        match self.0.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("The key could not be removed: {e}")),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyInfo {
    pub name: String,
    pub user_id: String,
    /// Groups the key may upload to. `*` means every group its owner may.
    pub groups: Vec<String>,
    pub expires: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    User(String),
    Group(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Not `Decal`: a decal's id does not work in an ImageLabel.
    Image,
    Model,
    Animation,
    Audio,
    Video,
}

pub struct Upload<'a> {
    pub kind: Kind,
    pub name: &'a str,
    pub description: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
    pub owner: Owner,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Uploaded {
    pub asset_id: String,
    /// Roblox's own word, such as `Approved` or `Reviewing`. Empty when it gave none.
    pub moderation: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UploadError {
    /// Roblox did not create anything.
    Refused(String),
    /// Something may have been created. A person has to look before trying again.
    Unknown(String),
}

impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(e) => f.write_str(e),
            Self::Unknown(e) => write!(f, "{e} It may have been uploaded anyway. Look in Creator Hub before you try again."),
        }
    }
}

pub struct Cloud {
    base: String,
    key: String,
    agent: ureq::Agent,
    pause: Duration,
}

fn message(status: u16, body: &Value) -> String {
    let said = ["/message", "/errors/0/message", "/error/message", "/title"].iter().find_map(|p| body.pointer(p).and_then(Value::as_str)).unwrap_or_default();
    if said.contains("IdVerification") {
        return "Roblox takes this kind of file only from accounts with a verified ID. Verify yours in Roblox under Settings, Account Info, then try again.".into();
    }
    let hint = match status {
        401 => "Roblox did not accept this API key.",
        403 => "This API key may not upload here. It needs Assets with Read and Write, for the account or group that will own the asset.",
        413 => "The file is too large for Roblox.",
        429 => "Roblox is limiting uploads right now. Wait a minute.",
        500.. => "Roblox had a problem.",
        _ => "Roblox refused the request.",
    };
    if said.is_empty() { format!("{hint} (HTTP {status})") } else { format!("{hint} It said: {}", said.chars().take(300).collect::<String>()) }
}

/// Roblox shows names of up to 50 characters.
fn title(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).take(50).collect();
    if clean.trim().is_empty() { "RoVora asset".into() } else { clean.trim().into() }
}

impl Cloud {
    pub fn new(key: &str) -> Self {
        Self::at(BASE, key)
    }

    /// Another server, for tests.
    pub fn at(base: &str, key: &str) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(90))).http_status_as_error(false).max_redirects(0).build().into();
        Self { base: base.trim_end_matches('/').into(), key: key.trim().into(), agent, pause: Duration::from_millis(1000) }
    }

    fn read(reply: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Value), String> {
        let mut reply = reply.map_err(|e| format!("Roblox could not be reached: {e}."))?;
        let text = reply.body_mut().read_to_string().map_err(|e| format!("Roblox's answer was cut off: {e}."))?;
        Ok((reply.status().as_u16(), serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    /// Asks Roblox what this key may do. Fails when it cannot upload assets.
    pub fn check(&self) -> Result<KeyInfo, String> {
        if self.key.len() < 20 || self.key.chars().any(char::is_whitespace) {
            return Err("That does not look like an Open Cloud API key. Copy the whole key.".into());
        }
        let body = json!({ "apiKey": self.key }).to_string();
        let (status, v) = Self::read(self.agent.post(format!("{}/api-keys/v1/introspect", self.base)).header("Content-Type", "application/json").send(&body))?;
        if status != 200 {
            return Err(if status == 400 || status == 404 { "Roblox does not know this API key. Copy the whole key.".into() } else { message(status, &v) });
        }
        if v["expired"].as_bool() == Some(true) {
            return Err("This API key has expired. Create a new one.".into());
        }
        if v["enabled"].as_bool() == Some(false) {
            return Err("This API key is turned off in Creator Hub.".into());
        }
        let texts = |v: &Value| v.as_array().into_iter().flatten().map(|x| x.as_str().map_or_else(|| x.to_string(), Into::into)).collect::<Vec<String>>();
        let (mut can, mut groups) = (vec![], vec![]);
        for scope in v["scopes"].as_array().into_iter().flatten().filter(|s| s["name"] == "asset") {
            can.extend(texts(&scope["operations"]));
            groups.extend(texts(&scope["groupIds"]));
        }
        let missing: Vec<&str> = [("read", "Read"), ("write", "Write")].iter().filter(|(op, _)| !can.iter().any(|c| c == op)).map(|(_, n)| *n).collect();
        if !missing.is_empty() {
            return Err(format!("This key works but lacks permission. In Creator Hub, add the Assets API to it with {}.", missing.join(" and ")));
        }
        let user_id = match &v["authorizedUserId"] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err("Roblox did not say who owns this key.".into()),
        };
        Ok(KeyInfo { name: v["name"].as_str().unwrap_or("API key").into(), user_id, groups, expires: v["expirationTimeUtc"].as_str().map(Into::into) })
    }

    pub fn upload(&self, u: &Upload) -> Result<Uploaded, UploadError> {
        if u.bytes.len() > MAX_BYTES {
            return Err(UploadError::Refused(format!("The file is {} MB. Roblox accepts up to 20 MB.", u.bytes.len() >> 20)));
        }
        let creator = match &u.owner {
            Owner::User(id) => json!({ "userId": id }),
            Owner::Group(id) => json!({ "groupId": id }),
        };
        let kind = match u.kind {
            Kind::Image => "Image",
            Kind::Model => "Model",
            Kind::Animation => "Animation",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
        };
        let ext = match u.mime {
            "model/gltf-binary" => "glb",
            "model/x-rbxm" if u.bytes.starts_with(b"<roblox!") => "rbxm",
            "model/x-rbxm" => "rbxmx",
            "audio/mpeg" => "mp3",
            other => other.rsplit('/').next().unwrap_or("bin"),
        };
        let request = json!({
            "assetType": kind, "displayName": title(u.name), "description": u.description.chars().take(900).collect::<String>(),
            "creationContext": { "creator": creator },
        });
        const EDGE: &str = "rovora-7f3c1e9a5b2d4860";
        let mut body = format!(
            "--{EDGE}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{request}\r\n--{EDGE}\r\nContent-Disposition: form-data; name=\"fileContent\"; filename=\"asset.{ext}\"\r\nContent-Type: {}\r\n\r\n",
            u.mime
        )
        .into_bytes();
        body.extend_from_slice(u.bytes);
        body.extend_from_slice(format!("\r\n--{EDGE}--\r\n").as_bytes());
        let sent = self.agent.post(format!("{}/assets/v1/assets", self.base)).header("x-api-key", &self.key).header("Content-Type", format!("multipart/form-data; boundary={EDGE}")).send(&body[..]);
        // Without an answer there is no way to tell whether the file arrived.
        let (status, mut v) = Self::read(sent).map_err(UploadError::Unknown)?;
        if status >= 500 {
            return Err(UploadError::Unknown(message(status, &v)));
        }
        if status >= 300 {
            return Err(UploadError::Refused(message(status, &v)));
        }
        let path = v["path"].as_str().and_then(|p| p.strip_prefix("operations/")).filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).map(String::from);
        let started = Instant::now();
        loop {
            if v["done"].as_bool() == Some(true) {
                return Self::finished(&v);
            }
            let Some(path) = &path else { return Err(UploadError::Unknown("Roblox's answer had no operation to follow.".into())) };
            if started.elapsed() > Duration::from_secs(120) {
                return Err(UploadError::Unknown("Roblox is still working on it after two minutes.".into()));
            }
            sleep(self.pause);
            match Self::read(self.agent.get(format!("{}/assets/v1/operations/{path}", self.base)).header("x-api-key", &self.key).call()) {
                Ok((200, next)) => v = next,
                // Reading again is safe, so short outages are waited out.
                Ok((429 | 500.., _)) | Err(_) => {}
                Ok((status, body)) => return Err(UploadError::Unknown(message(status, &body))),
            }
        }
    }

    fn finished(v: &Value) -> Result<Uploaded, UploadError> {
        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
            return Err(UploadError::Refused(format!("Roblox rejected the file: {}", e["message"].as_str().unwrap_or("no reason given"))));
        }
        let r = &v["response"];
        let id = r["assetId"].as_str().map(String::from).or_else(|| r["assetId"].as_u64().map(|n| n.to_string()));
        let Some(asset_id) = id.filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit())) else {
            return Err(UploadError::Unknown("Roblox finished without giving an asset ID.".into()));
        };
        Ok(Uploaded { asset_id, moderation: r.pointer("/moderationResult/moderationState").and_then(Value::as_str).unwrap_or_default().into() })
    }
}

/// Pictures of Roblox assets from the public thumbnail service, by asset number.
/// Assets it will not show are left out. No key is used and nothing but the numbers is sent.
pub fn thumbnails(ids: &[u64]) -> Result<std::collections::BTreeMap<u64, Vec<u8>>, String> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().new_agent();
    let mut found = std::collections::BTreeMap::new();
    for part in ids.chunks(50) {
        let list = part.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        let url = format!("https://thumbnails.roblox.com/v1/assets?assetIds={list}&size=420x420&format=Png&isCircular=false");
        let mut waiting: Vec<(u64, String)> = vec![];
        for turn in 0..3 {
            let mut reply = agent.get(&url).call().map_err(|e| format!("Roblox's thumbnails could not be reached: {e}"))?;
            if !reply.status().is_success() {
                return Err(format!("Roblox's thumbnail service answered {}", reply.status()));
            }
            let json: Value = serde_json::from_str(&reply.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let rows = json["data"].as_array().cloned().unwrap_or_default();
            waiting = rows.iter().filter_map(|r| Some((r["targetId"].as_u64()?, picture_url(r)?.to_string()))).collect();
            if turn == 2 || !rows.iter().any(|r| r["state"] == "Pending") {
                break;
            }
            sleep(Duration::from_millis(900));
        }
        for (id, url) in waiting {
            let Ok(mut reply) = agent.get(&url).call() else { continue };
            if reply.status().is_success() && let Ok(bytes) = reply.body_mut().with_config().limit(8 << 20).read_to_vec() {
                found.insert(id, bytes);
            }
        }
    }
    Ok(found)
}

/// The address of a real picture. Blocked assets get a shared "not available" image, which has no asset type in its path.
fn picture_url(row: &Value) -> Option<&str> {
    let url = row["imageUrl"].as_str().filter(|_| row["state"] == "Completed")?;
    let host = url.strip_prefix("https://")?.split('/').next()?;
    let real = ["/Image/", "/Decal/"].iter().any(|k| url.contains(k));
    (host.ends_with(".rbxcdn.com") && real).then_some(url)
}

#[cfg(test)]
mod tests {
    use std::{io::{Read, Write}, net::TcpListener, sync::mpsc};

    use super::*;

    const KEY: &str = "test-key-0123456789-abcdef";

    /// Answers one request per entry, in order, and hands back what it received.
    fn server(replies: Vec<(u16, Value)>) -> (Cloud, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (status, reply) in replies {
                let (mut s, _) = listener.accept().unwrap();
                let (mut got, mut chunk) = (vec![], [0u8; 4096]);
                loop {
                    let n = s.read(&mut chunk).unwrap();
                    got.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&got).to_lowercase();
                    let Some(head) = text.find("\r\n\r\n") else { continue };
                    let want: usize = text.split("content-length: ").nth(1).and_then(|t| t.split("\r\n").next()).and_then(|t| t.parse().ok()).unwrap_or(0);
                    if n == 0 || got.len() >= head + 4 + want {
                        break;
                    }
                }
                tx.send(String::from_utf8_lossy(&got).into_owned()).unwrap();
                let body = reply.to_string();
                // Status 0 stands for a connection that drops without an answer.
                if status > 0 {
                    write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            }
        });
        let mut cloud = Cloud::at(&base, KEY);
        cloud.pause = Duration::from_millis(5);
        (cloud, rx)
    }

    fn picture() -> Upload<'static> {
        Upload { kind: Kind::Image, name: "Coin", description: "", mime: "image/png", bytes: b"PNGDATA", owner: Owner::User("42".into()) }
    }

    fn scopes(ops: &[&str]) -> Value {
        json!({ "name": "k", "authorizedUserId": 42, "enabled": true, "expired": false, "scopes": [{ "name": "asset", "operations": ops, "groupIds": ["7"] }] })
    }

    #[test]
    fn a_key_is_checked_before_it_is_trusted() {
        let (c, rx) = server(vec![(200, scopes(&["read", "write"]))]);
        let info = c.check().unwrap();
        assert_eq!((info.user_id.as_str(), info.groups), ("42", vec!["7".to_string()]));
        assert!(rx.recv().unwrap().contains("/api-keys/v1/introspect"));
        assert!(server(vec![(200, scopes(&["read"]))]).0.check().unwrap_err().contains("with Write"));
        let mut old = scopes(&["read", "write"]);
        old["expired"] = json!(true);
        assert!(server(vec![(200, old)]).0.check().unwrap_err().contains("expired"));
        assert!(server(vec![(400, json!({}))]).0.check().unwrap_err().contains("does not know"));
        assert!(Cloud::at("http://127.0.0.1:1", "short").check().unwrap_err().contains("whole key"));
    }

    #[test]
    fn an_upload_is_followed_until_it_has_an_id() {
        let done = json!({ "path": "operations/a-1", "done": true, "response": { "assetId": "998877", "moderationResult": { "moderationState": "Reviewing" } } });
        let (c, rx) = server(vec![(200, json!({ "path": "operations/a-1" })), (503, json!({})), (200, json!({ "path": "operations/a-1", "done": false })), (200, done)]);
        assert_eq!(c.upload(&picture()).unwrap(), Uploaded { asset_id: "998877".into(), moderation: "Reviewing".into() });
        let sent = rx.recv().unwrap();
        assert!(sent.contains("\"assetType\":\"Image\"") && sent.contains("\"userId\":\"42\"") && sent.contains("PNGDATA") && sent.to_lowercase().contains("x-api-key: test-key"));
        assert!(rx.recv().unwrap().contains("/assets/v1/operations/a-1"));
    }

    #[test]
    fn a_refusal_and_an_uncertain_result_are_told_apart() {
        let refused = server(vec![(403, json!({ "message": "no scope" }))]).0.upload(&picture()).unwrap_err();
        assert!(matches!(&refused, UploadError::Refused(e) if e.contains("no scope")));
        let (c, rx) = server(vec![(0, json!({}))]);
        let lost = c.upload(&picture()).unwrap_err();
        assert!(matches!(lost, UploadError::Unknown(_)) && lost.to_string().contains("Look in Creator Hub"));
        // It was sent once and only once.
        rx.recv().unwrap();
        assert!(rx.recv().is_err());
        let failed = server(vec![(200, json!({ "path": "operations/x", "done": true, "error": { "message": "bad image" } }))]).0.upload(&picture()).unwrap_err();
        assert!(matches!(failed, UploadError::Refused(e) if e.contains("bad image")));
        assert!(matches!(server(vec![(200, json!({ "path": "operations/x", "done": true, "response": {} }))]).0.upload(&picture()), Err(UploadError::Unknown(_))));
    }

    #[test]
    fn errors_never_contain_the_key() {
        let e = Cloud::at("http://127.0.0.1:1", KEY).check().unwrap_err();
        assert!(!e.contains(KEY));
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;

    #[test]
    fn only_real_pictures_from_roblox_are_downloaded() {
        let url = |u: &str| picture_url(&json!({ "state": "Completed", "imageUrl": u })).is_some();
        assert!(url("https://tr.rbxcdn.com/180DAY-1/420/420/Image/Png/noFilter"));
        assert!(!url("https://t0.rbxcdn.com/180DAY-e5bef3179d5ce82a42fdc8ddc83a2ba9"));
        assert!(!url("https://example.com/420/Image/Png"));
        assert!(!url("http://tr.rbxcdn.com/Image/Png"));
    }
}
