//! The only way RoVora reaches Roblox Studio: its official MCP server, over stdio.
//!
//! Callers get typed operations on one pinned place. There is no general "run this code"
//! entry point; every script comes from `rovora_design::luau`.

mod explore;
mod mcp;

use std::{path::PathBuf, sync::Mutex, time::Duration};

use base64::Engine as _;
use rovora_contracts::StudioTarget;
use rovora_design::{
    Device, Observed, Op, ScreenSpec, luau,
    qa::Measured,
};
use serde_json::{Value, json};

pub use explore::{Child, Details, Step};
pub use mcp::{McpClient, ToolReply};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudioEntry {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Click,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApplyReport {
    pub ok: bool,
    pub applied: u64,
    /// (node id, reason)
    pub skipped: Vec<(String, String)>,
    /// Whether Studio's own undo history recorded the change.
    pub recorded: bool,
}

pub struct Gateway {
    client: McpClient,
    target: Mutex<Option<StudioTarget>>,
}

/// Studio installs side by side; the registry names the one in use.
pub fn find_server() -> Option<PathBuf> {
    // Development builds can use a stand-in. Release builds cannot.
    #[cfg(debug_assertions)]
    if let Some(exe) = std::env::var_os("ROVORA_STUDIO_SERVER") {
        return Some(exe.into());
    }
    #[cfg(windows)]
    {
        let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Software\Roblox\RobloxStudio").ok();
        let content: Option<String> = key.and_then(|k| k.get_value("ContentFolder").ok());
        if let Some(exe) = content.map(|c| PathBuf::from(c).with_file_name("StudioMCP.exe")).filter(|p| p.is_file()) {
            return Some(exe);
        }
        let versions = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Roblox\Versions");
        let found = std::fs::read_dir(versions).ok()?.flatten().map(|d| d.path().join("StudioMCP.exe"));
        found.filter(|p| p.is_file()).max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from("/Applications/RobloxStudio.app/Contents/MacOS/StudioMCP")).filter(|p| p.is_file())
    }
}

const SHORT: Duration = Duration::from_secs(20);
const LONG: Duration = Duration::from_secs(120);

/// The number in a Roblox asset id.
fn number(asset_id: &str) -> Result<&str, String> {
    let digits = asset_id.trim_start_matches("rbxassetid://");
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("That is not a Roblox asset ID".into());
    }
    Ok(digits)
}

impl Gateway {
    pub fn connect() -> Result<Self, String> {
        let exe = find_server().ok_or("Roblox Studio's MCP server was not found. Install or update Roblox Studio.")?;
        let client = McpClient::start(rovora_process::command(exe), "rovora-studio")?;
        for tool in ["list_roblox_studios", "execute_luau", "get_studio_state"] {
            if !client.has_tool(tool) {
                return Err(format!("This Studio version has no {tool} tool. Update Roblox Studio."));
            }
        }
        Ok(Self { client, target: Mutex::new(None) })
    }

    pub fn server_version(&self) -> &str {
        &self.client.server
    }

    pub fn studios(&self) -> Result<Vec<StudioEntry>, String> {
        let reply = self.client.call("list_roblox_studios", json!({}), SHORT)?;
        let json: Value = serde_json::from_str(&reply.text).map_err(|e| format!("Studio's list could not be read: {e}"))?;
        let list = json["studios"].as_array().ok_or("Studio's list had an unexpected shape")?;
        Ok(list
            .iter()
            .filter_map(|s| {
                let id = s["id"].as_str().map(Into::into).or_else(|| s["id"].as_i64().map(|n| n.to_string()))?;
                Some(StudioEntry { name: s["name"].as_str().unwrap_or(&id).to_string(), id })
            })
            .collect())
    }

    fn luau(&self, studio: &str, datamodel: &str, code: &str, timeout: Duration) -> Result<Value, String> {
        let args = json!({ "studio_id": studio, "datamodel_type": datamodel, "code": code });
        let reply = self.client.call("execute_luau", args, timeout)?;
        let Some((key, count)) = luau::pieces(&reply.text) else { return luau::reply(&reply.text) };
        let mut whole = String::new();
        for i in 1..=count {
            let args = json!({ "studio_id": studio, "datamodel_type": datamodel, "code": luau::piece(&key, i) });
            whole.push_str(luau::inside(&self.client.call("execute_luau", args, timeout)?.text)?);
        }
        luau::decode(&whole)
    }

    fn identify(&self, studio: &StudioEntry) -> Result<StudioTarget, String> {
        let code = "return '<<RV>>' .. game:GetService('HttpService'):JSONEncode({ p = game.PlaceId, g = game.GameId, n = game.Name }) .. '<</RV>>'";
        let json = self.luau(&studio.id, "Edit", code, SHORT)?;
        Ok(StudioTarget {
            studio_id: studio.id.clone(),
            studio_name: studio.name.clone(),
            place_id: json["p"].as_i64().unwrap_or(0),
            game_id: json["g"].as_i64().unwrap_or(0),
            place_name: json["n"].as_str().unwrap_or_default().to_string(),
        })
    }

    /// Chooses the Studio session every later call is limited to.
    pub fn pin(&self, studio: &StudioEntry) -> Result<StudioTarget, String> {
        let target = self.identify(studio)?;
        *self.target.lock().unwrap() = Some(target.clone());
        Ok(target)
    }

    pub fn unpin(&self) {
        *self.target.lock().unwrap() = None;
    }

    pub fn target(&self) -> Option<StudioTarget> {
        self.target.lock().unwrap().clone()
    }

    /// The pinned target, confirmed to still be the same place. Unpins it otherwise.
    pub fn verified(&self) -> Result<StudioTarget, String> {
        let target = self.target().ok_or("Choose a Studio place first.")?;
        let studio = self.studios()?.into_iter().find(|s| s.id == target.studio_id);
        let Some(studio) = studio else {
            self.unpin();
            return Err("That Studio window was closed. Choose a place again before continuing.".into());
        };
        let now = self.identify(&studio)?;
        if (now.place_id, now.game_id, &now.place_name) != (target.place_id, target.game_id, &target.place_name) {
            self.unpin();
            return Err(format!("Studio switched from {} to {}. Choose a place again before continuing.", target.place_name, now.place_name));
        }
        Ok(target)
    }

    pub fn state(&self) -> Result<String, String> {
        let target = self.target().ok_or("Choose a Studio place first.")?;
        Ok(self.client.call("get_studio_state", json!({ "studio_id": target.studio_id }), SHORT)?.text)
    }

    pub fn observe(&self, spec: &ScreenSpec) -> Result<Observed, String> {
        let target = self.verified()?;
        let code = luau::observe(&spec.screen_id, &spec.root.instance_name(), Some(&target));
        luau::parse_observed(&spec.screen_id, self.luau(&target.studio_id, "Edit", &code, LONG)?)
    }

    /// Writes operations. `soft` skips anything that no longer matches instead of refusing.
    /// A failure here is never retried: the caller must observe again first.
    pub fn apply(&self, screen_id: &str, ops: &[Op], soft: bool, label: &str) -> Result<ApplyReport, String> {
        let target = self.verified()?;
        let json = self.luau(&target.studio_id, "Edit", &luau::apply(screen_id, ops, soft, label, &target), LONG)?;
        let skipped = json["skipped"].as_array().into_iter().flatten();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Ok(ApplyReport {
            ok: json["ok"].as_bool().unwrap_or(false),
            applied: json["applied"].as_u64().unwrap_or(0),
            skipped: skipped.map(|s| (text(&s["id"]), text(&s["reason"]))).collect(),
            recorded: json["recorded"].as_bool().unwrap_or(false),
        })
    }

    /// Roblox's own layout results for each device, from a temporary copy.
    pub fn measure(&self, screen_id: &str, insets: &str, devices: &[Device], show: &[String]) -> Result<Vec<(String, Vec<Measured>)>, String> {
        let target = self.verified()?;
        let json = self.luau(&target.studio_id, "Edit", &luau::measure(screen_id, insets, devices, show, &target), LONG)?;
        json["devices"]
            .as_array()
            .ok_or("Studio returned no measurements")?
            .iter()
            .map(|d| {
                let rows = if d["rows"].as_array().is_some_and(Vec::is_empty) { vec![] } else { serde_json::from_value(d["rows"].clone()).map_err(|e| e.to_string())? };
                Ok((d["name"].as_str().unwrap_or_default().to_string(), rows))
            })
            .collect()
    }

    pub fn play(&self, start: bool) -> Result<String, String> {
        let target = if start { self.verified()? } else { self.target().ok_or("Choose a Studio place first.")? };
        Ok(self.client.call("start_stop_play", json!({ "studio_id": target.studio_id, "is_start": start }), LONG)?.text)
    }

    /// Sends a real mouse click to an element during a playtest.
    pub fn click(&self, path: &str) -> Result<String, String> {
        let target = self.target().ok_or("Choose a Studio place first.")?;
        let args = json!({
            "studio_id": target.studio_id, "datamodel_type": "Client",
            "actions": [
                { "action": "moveTo", "instance_path": path },
                { "action": "mouseButtonClick", "mouse_button": "left" },
                { "action": "wait", "wait_time_ms": 600 }
            ]
        });
        Ok(self.client.call("user_mouse_input", args, LONG)?.text)
    }

    /// Reads one property or attribute of a managed node in the running client.
    pub fn read_live(&self, screen_id: &str, node: &str, field: &str, attribute: bool) -> Result<Value, String> {
        let target = self.target().ok_or("Choose a Studio place first.")?;
        let q = |s: &str| Value::from(s).to_string();
        let code = format!(
            "local want, id, field, attr = {}, {}, {}, {attribute}\n\
             local gui\nfor _, g in game:GetService('Players').LocalPlayer.PlayerGui:GetChildren() do if g:GetAttribute('RoVoraScreen') == want then gui = g end end\n\
             if not gui then error('RV_NOT_RUNNING: the screen is not in PlayerGui', 0) end\n\
             local inst: any = nil\nif gui:GetAttribute('RoVoraId') == id then inst = gui end\n\
             for _, d in gui:GetDescendants() do if d:GetAttribute('RoVoraId') == id then inst = d end end\n\
             if not inst then error('RV_NO_NODE: ' .. id, 0) end\n\
             local v = if attr then inst:GetAttribute(field) else inst[field]\n\
             return '<<RV>>' .. game:GetService('HttpService'):JSONEncode({{ v = if type(v) == 'boolean' or type(v) == 'number' then v else tostring(v), path = inst:GetFullName() }}) .. '<</RV>>'",
            q(screen_id), q(node), q(field),
        );
        self.luau(&target.studio_id, "Client", &code, SHORT)
    }

    /// A real capture of the Studio viewport as image bytes.
    pub fn capture(&self, id: &str, client: bool) -> Result<Vec<u8>, String> {
        let target = self.target().ok_or("Choose a Studio place first.")?;
        let args = json!({ "studio_id": target.studio_id, "capture_id": id, "datamodel_type": if client { "Client" } else { "Edit" } });
        let reply = self.client.call("screen_capture", args, LONG)?;
        let data = reply.images.into_iter().next().ok_or_else(|| format!("Studio returned no image: {}", reply.text))?;
        base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| format!("The capture was unreadable: {e}"))
    }

    /// Read-only tools offered to agents and the explorer. The pinned Studio is always supplied here.
    pub fn read(&self, tool: &str, mut args: Value) -> Result<String, String> {
        const ALLOWED: &[&str] = &["search_game_tree", "inspect_instance", "script_read", "script_grep", "script_search", "get_console_output"];
        if !ALLOWED.contains(&tool) {
            return Err(format!("{tool} is not a read-only tool RoVora exposes"));
        }
        let target = self.verified()?;
        args["studio_id"] = json!(target.studio_id);
        if tool != "get_console_output" {
            args["datamodel_type"] = json!("Edit");
        }
        Ok(self.client.call(tool, args, LONG)?.text)
    }

    /// Loads an uploaded model into Workspace, in front of the camera. Returns its name.
    /// Never repeated on failure: a second call would add a second copy.
    /// `clips` are names and ids of its animations. The first one plays in the game.
    pub fn insert_model(&self, asset_id: &str, name: &str, height: Option<f64>, clips: &[(String, String)]) -> Result<String, String> {
        let digits = number(asset_id)?;
        let list = clips.iter().map(|(n, id)| Ok(format!("{{ {}, {} }}", luau::quote(n), luau::quote(&format!("rbxassetid://{}", number(id)?))))).collect::<Result<Vec<_>, String>>()?.join(", ");
        let target = self.verified()?;
        let place = include_str!("place_model.luau");
        let code = format!(
            "local ok, box = pcall(function() return game:GetService('InsertService'):LoadAsset({digits}) end)\n\
             if not ok then return '<<RV>>' .. game:GetService('HttpService'):JSONEncode({{ error = tostring(box) }}) .. '<</RV>>' end\n\
             for _, d in box:GetDescendants() do if d:IsA('LuaSourceContainer') then box:Destroy(); return '<<RV>>' .. game:GetService('HttpService'):JSONEncode({{ error = 'This model contains scripts, so it was not inserted.' }}) .. '<</RV>>' end end\n\
             local kids = box:GetChildren()\nlocal model = box\n\
             if #kids == 1 and kids[1]:IsA('PVInstance') then model = kids[1] end\n\
             model.Name = {}\nmodel.Parent = workspace\nif model ~= box then box:Destroy() end\n\
             local want = {}\nif want > 0 then\n\
             if model:IsA('Model') then local y = model:GetExtentsSize().Y if y > 0 then model:ScaleTo(model:GetScale() * want / y) end\n\
             elseif model:IsA('BasePart') and model.Size.Y > 0 then model.Size *= want / model.Size.Y end end\n\
             for _, d in model:GetDescendants() do if d:IsA('BasePart') then d.Anchored = true end end\nif model:IsA('BasePart') then model.Anchored = true end\n\
             if model:IsA('PVInstance') then {place} end\n\
             local clips = {{ {list} }}\nif #clips > 0 then\n\
             local moves = model:FindFirstChildWhichIsA('AnimationController', true) or Instance.new('AnimationController')\nif not moves.Parent then moves.Parent = model end\n\
             if not moves:FindFirstChildOfClass('Animator') then Instance.new('Animator').Parent = moves end\n\
             local poses = model:FindFirstChild('InitialPoses')\nif poses then poses:Destroy() end\n\
             local folder = Instance.new('Folder')\nfolder.Name = 'Animations'\nfolder.Parent = model\n\
             for _, c in clips do local a = Instance.new('Animation')\na.Name, a.AnimationId = c[1], c[2]\na.Parent = folder end\n\
             model:SetAttribute('Animation', clips[1][1])\n\
             local play = Instance.new('Script')\nplay.Name = 'PlayAnimation'\nplay.Source = {}\nplay.Parent = model end\n\
             game:GetService('Selection'):Set({{ model }})\n\
             return '<<RV>>' .. game:GetService('HttpService'):JSONEncode({{ name = model:GetFullName(), kind = model.ClassName }}) .. '<</RV>>'",
            luau::quote(name),
            height.filter(|h| h.is_finite() && (0.05..=2000.0).contains(h)).unwrap_or(0.0),
            luau::quote(include_str!("play_animation.luau")),
        );
        let reply = self.luau(&target.studio_id, "Edit", &code, LONG)?;
        match reply["error"].as_str() {
            Some(e) => Err(format!("Studio could not load the model: {e}")),
            None => Ok(format!("{} ({})", reply["name"].as_str().unwrap_or(name), reply["kind"].as_str().unwrap_or("Model"))),
        }
    }

    /// Puts an uploaded `picture`, `sound`, `video` or `animation` in the place. Returns where.
    /// Never repeated on failure: a second call would add a second copy.
    pub fn insert_media(&self, what: &str, asset_id: &str, name: &str, size: (u32, u32)) -> Result<String, String> {
        let digits = number(asset_id)?;
        let target = self.verified()?;
        let code = format!("local WHAT, NAME, ID, WIDTH, HEIGHT = {}, {}, \"{digits}\", {}, {}\n{}", luau::quote(what), luau::quote(name), size.0, size.1, include_str!("insert_media.luau"));
        let reply = self.luau(&target.studio_id, "Edit", &code, LONG)?;
        Ok(format!("{} ({})", reply["name"].as_str().unwrap_or(name), reply["kind"].as_str().unwrap_or(what)))
    }

    /// Opens a local place file in a Studio that is on its start page.
    pub fn open_file(&self, studio: &StudioEntry, path: &std::path::Path) -> Result<String, String> {
        Ok(self.client.call("open_place", json!({ "studio_id": studio.id, "file_path": path }), LONG)?.text)
    }
}
