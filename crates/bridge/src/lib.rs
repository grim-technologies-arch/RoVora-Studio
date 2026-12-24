//! The MCP server RoVora gives to agents.
//!
//! Agents can read context, propose drafts and ask for uploads. They cannot change Studio or
//! upload anything: a person does that in the app, after seeing exactly what will happen.

use std::{io::{BufRead, Write}, path::{Path, PathBuf}, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use rovora_assets::{Asset, Category, Library, UploadState};
use rovora_design::{Device, ScreenSpec, Severity, Thresholds, check, View};
use rovora_project::{Index, Workspace, files, packs::{self, Icon}, requests::{self, Ask}, skills};
use rovora_studio_gateway::Gateway;
use serde_json::{Value, json};

/// Short on purpose: everything detailed is behind a tool.
pub const INSTRUCTIONS: &str = "You are working in RoVora Studio, a Roblox development app. \
Every step sends the whole conversation again, so ask for everything you already know you need in one step, with parallel calls or one script, and do not look up what you were already given. Use the rovora tools: \
a new conversation opens with the project context: style tokens, saved screens and Studio target. Call project_context only when that block is missing or may be out of date; submit_screen to propose any Roblox UI as an editable ScreenSpec \
(call screen_guide once for the format; small edits to a screen you have read do not need it); read_code for a Luau function or type whose name you know, and find_symbols only when you do not, before reading whole files; studio_read to inspect the connected place. \
You cannot write to Studio directly. submit_screen answers with pictures of the draft: study them and fix what looks wrong with edit_screen, at most three times, then tell the user the draft is ready. RoVora then asks them before it changes Studio, or adds it by itself if they chose that; do not say it is in Studio. \
\
Style: a skill the user called or turned on decides the look of a screen. Its colours, sizes, fonts and textures go in as literal values and win over the project's style tokens and over older drafts. \
A skill may ship its own Luau kit; read it for exact values, but build the screen as a ScreenSpec, with motion for its animation, because RoVora does not install kits or loose scripts for a screen. Never leave a separate animation script behind. \
\
Skills: the user turns skills on so that you use them. When the project context says none are on, there is nothing to search. Otherwise, for every task, pick the skill that fits best, read it with the skills tool before you start, and follow it. \
A message may end with a rovora-skills block that names the closest ones or holds a skill the user called with /name; a called skill always comes first. Search again with the skills tool when the task changes. \
\
Icons: when project_context lists icon packs, any screen that needs icons uses them. Call find_icons for each thing you need, look at the preview, keep one drawing style across the screen, call use_icons with your picks, and put the asset:<id> it returns in an Image. \
Do not use emoji, letters or plain shapes where a pack has a fitting icon. \
\
Art: when no icon pack has what a screen needs, make the picture with your image generation tool if you have one, one object per picture, transparent background, no words in the art. \
Each finished picture is added to the project's asset library by itself; call list_assets to get its id, and use \"asset:<id>\" as Image in a ScreenSpec. \
For a file that already exists in the project, call add_asset. Use the library picture in the draft first, then call request_upload once with every asset that needs a Roblox id: \
it shows the user a card and waits for their answer, or uploads at once if they chose that, and returns the ids. This can take minutes. Wait for its result before you write your final message. Drafts using asset:<id> pick up the Roblox id by themselves, so do not send them again. \
3D: for any 3D object, prop, pet or building, call make_model, with the skill that fits best. Read that skill first; do not run Blender in a shell, RoVora does. When a skill has example files, change the closest one. When the user asks for movement, animate it in the script and put the clip they asked for first. \
Uploading a model uploads its animations too, as bones and Roblox animations. To change the clip in the game, set the inserted model's Animation attribute to the clip's name, or load the Animation objects in its Animations folder. \
request_insert puts any uploaded asset in the open place: models, animations, sounds, pictures as decals, and videos. For a sound, video or Roblox file the user has, call add_asset first. If the user declines or something fails, say so and stop; never ask for or handle an API key. \
Never invent Roblox asset ids, and never claim something was tested unless a tool result shows it.";

/// The project context, for the first message of a conversation. It saves the step every agent begins with.
pub fn opening(root: &Path) -> String {
    match Bridge::new(root).call("project_context", &json!({})) {
        Ok(context) => format!("[Project context, from RoVora:]\n{context}\n[End of the project context]\n\n"),
        // The agent can still ask for it and will then see what is wrong.
        Err(_) => String::new(),
    }
}

pub struct Bridge {
    workspace: Workspace,
    index: Index,
    gateway: Option<Gateway>,
    /// Shared skills and icon packs.
    library: PathBuf,
    /// PNG pictures that go out with the current answer.
    pictures: Vec<Vec<u8>>,
    /// Where Roblox pictures for previews are kept, and whether new ones may be looked up.
    previews: Option<(PathBuf, bool)>,
    /// The last screen that failed its checks, so that it can be fixed without sending it again.
    rejected: Option<ScreenSpec>,
}

fn tool(name: &str, about: &str, read_only: bool, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name, "description": about,
        "inputSchema": { "type": "object", "properties": properties, "required": required, "additionalProperties": false },
        "annotations": { "readOnlyHint": read_only, "destructiveHint": false, "openWorldHint": false },
    })
}

pub fn tools() -> Value {
    let text = |about: &str| json!({ "type": "string", "description": about });
    json!([
        tool("project_context", "Style tokens, saved screens, drafts, enabled skills, source ownership and the pinned Studio place.", true, json!({}), &[]),
        tool("screen_guide", "The ScreenSpec format with every supported type and property. Read once before submit_screen.", true, json!({}), &[]),
        tool("get_screen", "The ScreenSpec of one screen: its draft if there is one, otherwise the saved screen.", true, json!({ "screen_id": text("Screen id from project_context") }), &["screen_id"]),
        tool("submit_screen", "Validates a complete ScreenSpec and saves it as a draft for the user to review. Returns every problem found. Does not change Studio.",
            false, json!({ "spec": { "type": "object", "description": "A complete ScreenSpec v1" } }), &["spec"]),
        tool("edit_screen", "Changes parts of a draft or saved screen, or fixes one that submit_screen refused. Send only what changes; never resend a whole screen for a fix. Checks, saves and shows it like submit_screen. All changes apply, or none.", false,
            json!({ "screen_id": text("Screen id"), "screen": { "type": "object", "description": "Optional new title, bindings or styleProfile" },
                "changes": { "type": "array", "description": "Applied in order", "items": { "type": "object", "required": ["id"], "properties": {
                    "id": text("Node to change"),
                    "set": { "type": "object", "description": "Merged into the node, for example {\"props\":{\"TextSize\":18,\"Visible\":null}}. null removes. Lists are replaced whole" },
                    "add": { "type": "array", "items": { "type": "object" }, "description": "New child nodes" },
                    "at": { "type": "integer", "minimum": 0, "description": "Position for add or move; last when left out" },
                    "move": text("Id of the new parent"), "delete": { "type": "boolean" } } } } }), &["screen_id", "changes"]),
        tool("view_screen", "A picture of a draft or saved screen on one device, drawn with Roblox's fonts and pictures.", true,
            json!({ "screen_id": text("Screen id"), "device": text("Small phone, Large phone, Phone portrait, Tablet, Tablet portrait, Small desktop, Desktop or Ultrawide"), "state": text("A state such as Closed; the last panel is open when left out") }), &["screen_id"]),
        tool("find_symbols", "Finds Luau functions, types and values by part of a name, with file and line. With the exact name, call read_code directly.", true, json!({ "query": text("Part of a name") }), &["query"]),
        tool("read_code", "The exact source of one Luau function, type or value, with line numbers and its comments. With only a path, lists what the file defines. Much cheaper than reading the file.", true,
            json!({ "symbol": text("Name, such as Buy or Shop.Buy"), "path": text("A file in the project; optional with symbol") }), &[]),
        tool("skills", "Finds the skills that fit a task, or reads one when name is given. Read the best fit before you start and follow it.", true,
            json!({ "query": text("What you need help with"), "name": text("Skill to read"), "file": text("A text or picture inside that skill") }), &[]),
        tool("find_icons", "Searches the user's icon packs and shows the matches as one preview picture. Use before making or requesting any icon.", true,
            json!({ "query": text("One thing, such as coin, settings or close. A colour or style word helps: blue, flat, glossy, outline") }), &["query"]),
        tool("use_icons", "Adds icons from find_icons to the project's asset library and returns their asset ids for Image.", false,
            json!({ "icons": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 40, "description": "Icon paths from find_icons" } }), &["icons"]),
        tool("studio_read", "Reads the pinned Studio place. tool is search_game_tree, inspect_instance, script_read, script_grep, script_search or get_console_output; args are that tool's arguments without studio_id.",
            true, json!({ "tool": text("Studio tool name"), "args": { "type": "object" } }), &["tool"]),
        tool("read_attachment", "Reads a file the user attached or text they pasted, in parts, and shows its pictures. Works on every file inside an attached archive or folder too.", true,
            json!({ "path": text("The path given in the message"), "from": { "type": "integer", "minimum": 0, "description": "Character to start at; 0 when left out" }, "find": text("A word or phrase; returns only the places that contain it. Cheaper than reading a long text") }), &["path"]),
        tool("list_assets", "Pictures and models in the project's asset library, newest first, with their Roblox ids if uploaded.", true, json!({}), &[]),
        tool("add_asset", "Copies a file into the asset library, so it can be uploaded: a picture, a .glb model, a sound (mp3, ogg, wav, flac), a video (mp4, mov), or a Roblox .rbxm or .rbxmx file with a model or an animation. The file is in the project folder or attached to the chat. Generated pictures are added without this.", false,
            json!({ "path": text("File inside the project folder"), "source": text("Where it came from and what it may be used for"), "kind": { "type": "string", "enum": ["icon", "frame", "item", "texture", "store"] } }), &["path", "source"]),
        tool("make_model", "Makes a textured 3D model by running a Python script in the user's Blender. RoVora shows the script, runs it when the user agrees, bakes all colours into one texture, scales the model, and adds a Roblox-ready .glb to the library. Answers with pictures of the result. Keyframed objects and rigs play as a live animation in the user's preview, and go to Roblox as bones and Roblox animations. Move, turn or scale whole objects or bones. One rig may hold several clips, one action each.", false,
            json!({ "name": text("Short name, like Duck"), "script": text("Python that builds the model. Leave only the model in the scene: no ground, no camera, no render, no export, no pip packages. Z is up and the front faces -Y. At most 20000 triangles"), "runner": text("Path of a skill's own Blender program, when it has one that takes the script as its argument, such as scripts/studlib.py. The script is then the file that program expects"), "args": { "type": "array", "items": { "type": "string" }, "description": "What the runner gets after the script, for example a mode that builds without rendering" }, "height_studs": { "type": "number", "minimum": 0.1, "maximum": 500, "description": "Height in Roblox. A character is about 5" }, "reason": text("One short sentence the user will read") }), &["name", "script", "height_studs", "reason"]),
        tool("request_upload", "Asks the user to upload library assets to their Roblox account and waits for the answer, up to 10 minutes. Returns the Roblox ids. Send every asset in one call.", false,
            json!({ "assets": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 20, "description": "Library ids from list_assets" }, "reason": text("One short sentence the user will read") }), &["assets", "reason"]),
        tool("request_insert", "Asks the user to insert one uploaded asset into the open Studio place and waits for the answer. A model comes with its animations and a script that plays the first one; a sound goes to SoundService or the selected part; a picture becomes a Decal and a video a VideoFrame on the selected part or a new one; an animation goes in an Animations folder.", false,
            json!({ "asset": text("Library id"), "reason": text("One short sentence the user will read") }), &["asset", "reason"]),
    ])
}

/// How long an agent waits for a person. Shorter than the providers' own tool limit.
const PATIENCE: Duration = Duration::from_secs(600);

fn library_id(text: &str) -> &str {
    text.strip_prefix("asset:").unwrap_or(text)
}

fn describe(a: &Asset) -> String {
    let size = if a.width > 0 { format!("{}x{} px", a.width, a.height) } else { a.category.noun().into() };
    let state = match (&a.roblox_id, a.upload) {
        (Some(id), UploadState::Uploaded) => format!("uploaded as {id}{}", if a.moderation.is_empty() { String::new() } else { format!(" ({})", a.moderation) }),
        (Some(id), _) => format!("id entered by the user: {id}"),
        _ => "not uploaded".into(),
    };
    format!("asset:{} | {} | {:?} | {size} | {state}", a.id, a.name, a.category)
}

impl Bridge {
    pub fn new(root: &Path) -> Self {
        Self { workspace: Workspace::new(root), index: Index::default(), gateway: None, library: packs::home(), pictures: vec![], previews: None, rejected: None }
    }

    /// Uses this skill and icon library. Agents do not always pass the app's environment on.
    /// Turns on pictures of submitted screens.
    pub fn with_previews(mut self, cache: PathBuf, lookup: bool) -> Self {
        self.previews = Some((cache, lookup));
        self
    }

    /// Draws a screen for the agent to look at. `wanted` is a device and a state; without it, one desktop and one phone.
    fn picture(&mut self, spec: &ScreenSpec, wanted: Option<(&str, Option<&str>)>) -> Result<Vec<String>, String> {
        let Some((cache, lookup)) = self.previews.clone() else { return Ok(vec![]) };
        let library = Library::open(&self.workspace.root).ok();
        let art = rovora_render::Art::new(library.as_ref(), cache);
        if lookup {
            let notes = skills::notes(Some(&self.workspace.root), &self.library);
            // A preview without a few pictures is still worth having.
            let _ = art.fetch(&art.wanted(spec), |id| rovora_render::neighbours(&notes, id));
        }
        let style = self.workspace.style()?;
        let views = View::reachable(spec);
        let names: Vec<&str> = match &wanted {
            Some((device, _)) => vec![device],
            None => vec!["Small desktop", "Small phone"],
        };
        let mut shown = vec![];
        for name in names {
            let device = Device::presets().into_iter().find(|d| d.name.eq_ignore_ascii_case(name)).ok_or_else(|| {
                format!("No device named {name}; use one of {}", Device::presets().iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", "))
            })?;
            let view = match wanted.as_ref().and_then(|w| w.1) {
                Some(state) => views.iter().find(|v| v.label.eq_ignore_ascii_case(state)).ok_or_else(|| format!("No state named {state}; use one of {}", views.iter().map(|v| v.label.clone()).collect::<Vec<_>>().join(", ")))?,
                None => &views[views.len() - 1],
            };
            let placed = rovora_design::solve(spec, &style, art.assets(), &device, view);
            let scale = (1100.0 / device.width.max(device.height)).min(1.25) as f32;
            let drawn = rovora_render::paint(&placed, &device, scale, &art, Default::default()).ok_or("The preview could not be drawn")?;
            self.pictures.push(drawn.encode_png().map_err(|e| e.to_string())?);
            shown.push(format!("{} ({})", device.name, view.label));
        }
        Ok(shown)
    }

    /// The draft of a screen, or the saved one.
    fn newest(&self, id: &str) -> Result<ScreenSpec, String> {
        match self.workspace.drafts().into_iter().find(|d| d.screen_id == id) {
            Some(draft) => Ok(draft),
            None => self.workspace.screen(id)?.ok_or_else(|| format!("There is no screen called {id}")),
        }
    }

    /// Checks a screen, saves it as a draft and draws it.
    fn keep(&mut self, spec: ScreenSpec) -> Result<String, String> {
        let (style, assets) = (self.workspace.style()?, self.workspace.asset_map());
        let errors = spec.validate(&style, &assets);
        if !errors.is_empty() {
            self.rejected = Some(spec);
            return Err(format!("Not saved. Fix these with edit_screen; the rest of the screen is remembered:\n- {}", errors.join("\n- ")));
        }
        self.workspace.save_draft(&spec)?;
        self.rejected = None;
        let shown = self.picture(&spec, None).unwrap_or_default();
        let mut lines = std::collections::BTreeMap::<String, Vec<String>>::new();
        for f in check(&spec, &style, &assets, &Device::presets(), &Thresholds::default()).into_iter().filter(|f| f.severity >= Severity::Warning) {
            lines.entry(format!("{} {}: {} Fix: {}", f.rule, f.node, f.observed, f.fix)).or_default().push(f.device);
        }
        let mut out = format!("Draft \"{}\" saved for review. Not installed in Studio.\n", spec.screen_id);
        if lines.is_empty() {
            out.push_str("Static checks on every device found no errors or warnings. This is not a Studio test.");
        } else {
            out.push_str("Static checks found problems worth fixing with edit_screen:\n");
            for (line, devices) in lines.iter().take(25) {
                out.push_str(&format!("- {line} [{}]\n", devices.join(", ")));
            }
        }
        if !shown.is_empty() {
            out.push_str(&format!("\nAttached: RoVora's drawing of it on {}, with Roblox's fonts and pictures. Look at them as a player would: gaps, crowding, cut or tiny text, weak contrast, dull empty areas. If something looks off, fix it with edit_screen before you answer.", shown.join(" and ")));
        }
        Ok(out)
    }

    pub fn with_library(mut self, library: PathBuf) -> Self {
        self.library = library;
        self
    }

    fn skills(&self) -> (Vec<skills::Skill>, Vec<String>) {
        (skills::discover(&skills::roots(Some(&self.workspace.root), &self.library)), self.workspace.enabled_skills(&self.library))
    }

    /// A Blender program that belongs to the project or to a skill that is on or was called.
    fn runner(&self, path: &str) -> Result<PathBuf, String> {
        let (all, on) = self.skills();
        let called = self.workspace.called_skills();
        let folders: Vec<PathBuf> = std::iter::once(self.workspace.root.clone()).chain(all.into_iter().filter(|s| on.contains(&s.id) || called.contains(&s.id)).map(|s| s.folder)).collect();
        let real = |p: PathBuf| p.canonicalize().ok().filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "py"));
        let mut found = folders.iter().filter_map(|f| real(f.join(path)).filter(|p| f.canonicalize().is_ok_and(|f| p.starts_with(f))));
        found.next().map(|p| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string())).ok_or_else(|| format!("{path} is not a .py file of this project or of a skill that is on"))
    }

    /// Pictures from the packs that are on.
    fn icons(&self) -> Vec<Icon> {
        let off = packs::Choices::load(&self.library).icon_packs_off;
        packs::icon_packs(&self.library).into_iter().filter(|(name, _)| !off.contains(name)).flat_map(|(_, icons)| icons).collect()
    }

    pub fn call(&mut self, name: &str, args: &Value) -> Result<String, String> {
        let arg = |key: &str| args[key].as_str().filter(|s| !s.is_empty());
        match name {
            "project_context" => {
                let w = &self.workspace;
                let list = |specs: Vec<ScreenSpec>| specs.iter().map(|s| format!("{} (rev {}, {})", s.screen_id, s.revision, s.title)).collect::<Vec<_>>().join(", ");
                let assets: Vec<String> = w.asset_map().into_iter().map(|(id, up)| format!("asset:{id}{}", if up.is_some() { "" } else { " (not uploaded)" })).collect();
                let or_none = |s: String| if s.is_empty() { "none".to_string() } else { s };
                let (all, on) = self.skills();
                let mut icons = std::collections::BTreeMap::<String, usize>::new();
                for icon in self.icons() {
                    *icons.entry(icon.pack).or_default() += 1;
                }
                Ok(format!(
                    "Project: {}\nSource ownership: {:?}\nStudio place: {}\n\nStyle: {}\n\nScreens: {}\nDrafts: {}\nLocal assets: {}\nIcon packs (search with find_icons): {}\nSkills that are on: {}",
                    w.name(), w.ownership(), w.target().map_or("not connected".into(), |t| format!("{} ({})", t.place_name, t.place_id)), w.style()?.brief(),
                    or_none(list(w.screens())), or_none(list(w.drafts())), or_none(assets.join(", ")),
                    or_none(icons.iter().map(|(name, n)| format!("{name} ({n} icons)")).collect::<Vec<_>>().join(", ")),
                    or_none(skills::active(&all, &on).iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", ")),
                ))
            }
            "screen_guide" => Ok(ScreenSpec::guide()),
            "get_screen" => {
                let spec = self.newest(arg("screen_id").ok_or("screen_id is required")?)?;
                serde_json::to_string(&spec).map_err(|e| e.to_string())
            }
            "submit_screen" => {
                // Some clients send nested objects as a string.
                let spec = match &args["spec"] {
                    Value::String(text) => ScreenSpec::from_json(text)?,
                    other => ScreenSpec::from_json(&other.to_string())?,
                };
                self.keep(spec)
            }
            "edit_screen" => {
                let id = arg("screen_id").ok_or("screen_id is required")?;
                let parsed;
                let changes = match &args["changes"] {
                    Value::String(text) => {
                        parsed = serde_json::from_str::<Value>(text).map_err(|e| format!("changes: {e}"))?;
                        &parsed
                    }
                    other => other,
                };
                let changes = changes.as_array().ok_or("changes must be a list")?;
                let base = match self.rejected.clone().filter(|s| s.screen_id == id) {
                    Some(spec) => spec,
                    None => self.newest(id)?,
                };
                let spec = rovora_design::edit::apply(&base, args.get("screen"), changes).map_err(|e| format!("Nothing changed: {e}"))?;
                self.keep(spec)
            }
            "view_screen" => {
                let id = arg("screen_id").ok_or("screen_id is required")?;
                let draft = self.workspace.drafts().into_iter().find(|d| d.screen_id == id);
                let spec = match draft { Some(d) => d, None => self.workspace.screen(id)?.ok_or_else(|| format!("No screen named {id}"))? };
                let shown = self.picture(&spec, Some((arg("device").unwrap_or("Small phone"), arg("state"))))?;
                Ok(if shown.is_empty() { "Previews are not available here.".into() } else { format!("{}. This is RoVora's drawing, not a Studio capture.", shown.join(", ")) })
            }
            "find_symbols" => {
                self.index.refresh(&self.workspace.root);
                let query = arg("query").ok_or("query is required")?;
                let hits = self.index.find(query, 40);
                if hits.is_empty() {
                    return Ok(format!("No Luau symbol matches {query:?}."));
                }
                let line = |(p, s): &(&Path, &rovora_project::index::Symbol)| format!("{}:{} {} {}", p.strip_prefix(&self.workspace.root).unwrap_or(p).display(), s.line, s.kind, s.name);
                Ok(hits.iter().map(line).collect::<Vec<_>>().join("\n"))
            }
            "read_code" => {
                self.index.refresh(&self.workspace.root);
                let root = &self.workspace.root;
                let file = match arg("path") {
                    Some(path) => {
                        let real = root.join(path).canonicalize().map_err(|_| format!("{path} does not exist"))?;
                        let inside = real.strip_prefix(root.canonicalize().map_err(|e| e.to_string())?).map_err(|_| format!("{path} is outside the project"))?.to_path_buf();
                        Some(root.join(inside))
                    }
                    None => None,
                };
                match (arg("symbol"), file) {
                    (Some(symbol), file) => rovora_project::source::read(&self.index, root, symbol, file.as_deref()),
                    (None, Some(file)) => rovora_project::source::outline(&file),
                    (None, None) => Err("Give a symbol, a path, or both".into()),
                }
            }
            "skills" => {
                let (all, on) = self.skills();
                if let Some(name) = arg("name") {
                    let called = self.workspace.called_skills();
                    let skill = skills::resolve(&all, &on, name).filter(|s| on.contains(&s.id) || called.contains(&s.id)).ok_or_else(|| format!("{name} is not turned on. The user can turn it on in Skills, or call it with /{name}."))?;
                    if let Some(file) = arg("file").filter(|f| [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| f.trim_matches(['`', '"', '\'']).to_lowercase().ends_with(e))) {
                        self.pictures.push(rovora_assets::preview(&skills::locate(skill, file)?, 1024)?);
                        return Ok(format!("{file} from {name}"));
                    }
                    return skills::load(skill, arg("file"));
                }
                let hits = skills::search(skills::active(&all, &on).into_iter().filter(|s| !s.manual), arg("query").unwrap_or_default());
                let short = |s: &skills::Skill| format!("{}: {}", s.name, s.description.chars().take(220).collect::<String>());
                Ok(if hits.is_empty() { "No enabled skill matches.".into() } else { hits.into_iter().take(8).map(short).collect::<Vec<_>>().join("\n") })
            }
            "find_icons" => {
                const COLUMNS: usize = 6;
                let icons = self.icons();
                if icons.is_empty() {
                    return Err("No icon pack is installed or turned on. The user can add one in Skills.".into());
                }
                let query = arg("query").ok_or("query is required")?;
                let hits = packs::find_icons(&icons, query, 24);
                if hits.is_empty() {
                    return Ok(format!("No icon matches {query:?}. Try one plain word for the object, or another word for it."));
                }
                self.pictures.push(rovora_assets::contact_sheet(&hits.iter().map(|i| i.file.clone()).collect::<Vec<_>>(), COLUMNS as u32, 96)?);
                let rows = hits.chunks(COLUMNS).enumerate().map(|(n, row)| format!("Row {}:\n{}", n + 1, row.iter().map(|i| format!("  {}", i.id)).collect::<Vec<_>>().join("\n")));
                Ok(format!("{} icons, left to right in the preview. Pass the ones you want to use_icons.\n{}", hits.len(), rows.collect::<Vec<_>>().join("\n")))
            }
            "use_icons" => {
                let asked: Vec<&str> = args["icons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if asked.is_empty() || asked.len() > 40 {
                    return Err("Give 1 to 40 icon paths from find_icons.".into());
                }
                let all = self.icons();
                // Every path is checked first, so a typo does not leave half of them added.
                let icons = asked.iter().map(|id| all.iter().find(|i| i.id == *id).ok_or_else(|| format!("There is no icon called {id}. Copy the path from find_icons."))).collect::<Result<Vec<_>, _>>()?;
                let mut library = Library::open(&self.workspace.root)?;
                let mut lines = vec![];
                for icon in icons {
                    let asset = library.import(&icon.file, Category::Icon, &packs::rights(&self.library, icon))?;
                    lines.push(format!("{} -> {}", icon.id, describe(&asset)));
                }
                Ok(lines.join("\n"))
            }
            "studio_read" => {
                let target = self.workspace.target().ok_or("No Studio place is selected. Ask the user to choose one in RoVora Studio.")?;
                if self.gateway.is_none() {
                    self.gateway = Some(Gateway::connect()?);
                }
                let gateway = self.gateway.as_ref().expect("connected above");
                if gateway.target().is_none() {
                    let studio = gateway.studios()?.into_iter().find(|s| s.id == target.studio_id).ok_or("The selected Studio window is closed.")?;
                    let now = gateway.pin(&studio)?;
                    if (now.place_id, now.game_id, &now.place_name) != (target.place_id, target.game_id, &target.place_name) {
                        gateway.unpin();
                        return Err(format!("Studio now has {} open instead of {}.", now.place_name, target.place_name));
                    }
                }
                let args = if args["args"].is_object() { args["args"].clone() } else { json!({}) };
                gateway.read(arg("tool").ok_or("tool is required")?, args)
            }
            "read_attachment" => {
                let path = PathBuf::from(arg("path").ok_or("path is required")?);
                if let Some(word) = arg("find") {
                    return rovora_attach::find(&path, word, &self.library.join("attachments"));
                }
                let (words, pictures) = rovora_attach::part(&path, args["from"].as_u64().unwrap_or(0) as usize, &self.library.join("attachments"))?;
                self.pictures.extend(pictures);
                Ok(words)
            }
            "list_assets" => {
                let mut all: Vec<Asset> = Library::open(&self.workspace.root)?.assets.into_values().collect();
                all.sort_by(|a, b| b.added.cmp(&a.added).then(a.id.cmp(&b.id)));
                Ok(if all.is_empty() { "The asset library is empty.".into() } else { all.iter().take(200).map(describe).collect::<Vec<_>>().join("\n") })
            }
            "add_asset" => {
                let path = arg("path").ok_or("path is required")?;
                let mut roots = vec![self.workspace.root.clone(), self.library.clone()];
                // Art that comes with a skill the user turned on or called may be used too.
                let (all, on) = self.skills();
                let called = self.workspace.called_skills();
                roots.extend(all.into_iter().filter(|s| on.contains(&s.id) || called.contains(&s.id)).map(|s| s.folder));
                let roots: Vec<_> = roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
                let wanted = self.workspace.root.join(path);
                let file = files::retry(|| wanted.canonicalize()).map_err(|e| files::explain(&wanted, &e))?;
                if !roots.iter().any(|r| file.starts_with(r)) {
                    return Err(format!("{path} is outside the project. Copy it into the project folder first, then add that copy."));
                }
                let kind = match arg("kind") {
                    Some("frame") => Category::Frame,
                    Some("item") => Category::ItemRender,
                    Some("texture") => Category::Texture,
                    Some("store") => Category::StoreArt,
                    _ => Category::Icon,
                };
                let asset = Library::open(&self.workspace.root)?.import(&file, kind, arg("source").unwrap_or_default())?;
                Ok(format!("In the library: {}", describe(&asset)))
            }
            "make_model" => {
                let height = args["height_studs"].as_f64().filter(|h| (0.1..=500.0).contains(h)).ok_or("height_studs must be between 0.1 and 500")?;
                let name: String = arg("name").ok_or("name is required")?.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(40).collect();
                if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
                    return Err("Give the model a name with letters".into());
                }
                let runner = arg("runner").map(|r| self.runner(r)).transpose()?;
                let list = args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let job = requests::Job { name, script: arg("script").ok_or("script is required")?.into(), runner, args: list, height };
                let answer = requests::ask_blender(&self.workspace.root, job, arg("reason").unwrap_or_default(), PATIENCE)?;
                // The answer names the asset the app added.
                let id = answer.split_whitespace().find_map(|w| w.strip_prefix("asset:")).unwrap_or_default();
                let library = Library::open(&self.workspace.root)?;
                if let Some(asset) = library.assets.get(id) {
                    let model = rovora_assets::model::load_moving(&library.path(asset), &library.motion(asset))?;
                    for yaw in [0.6, 3.6] {
                        self.pictures.push(rovora_assets::model::picture(&model, 560, 480, yaw, 0.3)?);
                    }
                    for clip in 0..model.clips.len().min(3) {
                        self.pictures.push(rovora_assets::model::moments(&model, clip, 5, 220, 260)?);
                    }
                }
                Ok(format!("{answer}\nAttached: the front, the back, then five moments of each of the first three clips. The user sees it live in the chat. If something is wrong, fix the script and make it again with the same name, at most three times. To put it in the game, call request_upload and then request_insert."))
            }
            "request_upload" => {
                let library = Library::open(&self.workspace.root)?;
                let mut ids: Vec<String> = args["assets"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| library_id(s).to_string()).collect();
                ids.dedup();
                if ids.is_empty() || ids.len() > 20 {
                    return Err("Give 1 to 20 library ids.".into());
                }
                for id in &ids {
                    // Finds an unusable file before a person is asked about it.
                    library.outgoing(id)?;
                }
                let (have, need): (Vec<String>, Vec<String>) = library.with_clips(&ids).into_iter().partition(|id| library.assets[id].roblox_id.is_some());
                let mut lines: Vec<String> = have.iter().map(|id| describe(&library.assets[id])).collect();
                if !need.is_empty() {
                    lines.push(requests::ask(&self.workspace.root, Ask::Upload, need, arg("reason").unwrap_or_default(), PATIENCE)?);
                }
                Ok(lines.join("\n"))
            }
            "request_insert" => {
                let id = library_id(arg("asset").ok_or("asset is required")?).to_string();
                let library = Library::open(&self.workspace.root)?;
                let asset = library.assets.get(&id).ok_or_else(|| format!("{id} is not in the asset library"))?;
                if asset.roblox_id.is_none() {
                    return Err("Upload this first with request_upload.".into());
                }
                requests::ask(&self.workspace.root, Ask::Insert, vec![id], arg("reason").unwrap_or_default(), PATIENCE)
            }
            _ => Err(format!("Unknown tool {name}")),
        }
    }

    /// Handles one JSON-RPC message. Notifications return `None`.
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} }, "serverInfo": { "name": "rovora", "version": env!("CARGO_PKG_VERSION") }, "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let params = &message["params"];
                self.pictures.clear();
                let (text, is_error) = match self.call(params["name"].as_str().unwrap_or_default(), &params["arguments"]) {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                let mut content = vec![json!({ "type": "text", "text": text })];
                content.extend(self.pictures.drain(..).map(|p| json!({ "type": "image", "data": STANDARD.encode(p), "mimeType": "image/png" })));
                json!({ "content": content, "isError": is_error })
            }
            other => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("{other} is not supported") } })),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// Serves until stdin closes.
    pub fn serve(mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.handle(&message),
                Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
            };
            if let Some(reply) = reply {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rovora_design::{StyleProfile, kits::KITS};

    #[test]
    fn an_agent_can_read_context_and_only_submit_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Bridge::new(dir.path());
        assert!(b.call("project_context", &json!({})).unwrap().contains("$color.primary"));
        assert!(b.call("screen_guide", &json!({})).unwrap().contains("ScrollingFrame"));
        let spec = serde_json::to_value(KITS[0].build(&StyleProfile::default())).unwrap();
        assert!(b.call("submit_screen", &json!({ "spec": spec })).unwrap().contains("Not installed in Studio"));
        assert!(b.call("submit_screen", &json!({ "spec": spec.to_string() })).is_ok());
        let w = Workspace::new(dir.path());
        assert_eq!((w.drafts().len(), w.screens().len()), (1, 0));
        let mut bad = spec;
        bad["root"]["children"][0]["type"] = json!("Script");
        assert!(b.call("submit_screen", &json!({ "spec": bad })).unwrap_err().contains("unsupported type"));
        // The refused screen is remembered, so a fix is one small change.
        let id = KITS[0].build(&StyleProfile::default()).screen_id;
        let broken = bad["root"]["children"][0]["id"].clone();
        assert!(b.call("edit_screen", &json!({ "screen_id": id, "changes": [{ "id": broken, "set": { "type": "TextButton" } }] })).unwrap().contains("saved for review"));
        assert!(b.call("get_screen", &json!({ "screen_id": id })).unwrap().contains("\"TextButton\""));
        assert!(b.call("edit_screen", &json!({ "screen_id": id, "changes": [{ "id": "nope", "delete": true }] })).unwrap_err().contains("Nothing changed"));
        std::fs::write(dir.path().join("A.luau"), "local function go()\n\treturn 1\nend\n").unwrap();
        assert!(b.call("read_code", &json!({ "symbol": "go" })).unwrap().contains("3: end"));
        assert!(b.call("read_code", &json!({ "path": "A.luau" })).unwrap().contains("1-3 function go"));
        assert!(b.call("read_code", &json!({ "path": "../x.luau" })).is_err());
        assert!(b.call("execute_luau", &json!({})).is_err());
        assert!(b.call("studio_read", &json!({ "tool": "execute_luau" })).is_err());
    }

    #[test]
    fn uploads_are_only_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        // The smallest valid PNG: one pixel.
        let png: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];
        std::fs::write(dir.path().join("coin.png"), png).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("x.png"), png).unwrap();
        let mut b = Bridge::new(dir.path());
        assert!(b.call("add_asset", &json!({ "path": outside.path().join("x.png"), "source": "me" })).unwrap_err().contains("outside the project"));
        assert!(b.call("add_asset", &json!({ "path": "coin.png", "source": "made by me" })).unwrap().contains("asset:coin"));
        assert!(b.call("list_assets", &json!({})).unwrap().contains("not uploaded"));
        assert!(b.call("request_upload", &json!({ "assets": ["nope"], "reason": "" })).is_err());
        assert!(b.call("request_insert", &json!({ "asset": "coin", "reason": "" })).unwrap_err().contains("request_upload"));
        let root = dir.path().to_path_buf();
        let person = std::thread::spawn(move || loop {
            if let Some(r) = requests::waiting(&root).pop() {
                return requests::answer(&root, &r.id, false, "The user declined the upload.").unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        assert!(b.call("request_upload", &json!({ "assets": ["asset:coin"], "reason": "shop icon" })).unwrap_err().contains("declined"));
        person.join().unwrap();
        assert!(Library::open(dir.path()).unwrap().assets["coin"].roblox_id.is_none());
    }

    #[test]
    fn icons_and_skills_reach_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let (project, home) = (dir.path().join("project"), dir.path().join("home"));
        let folder = home.join("icons").join("Pack").join("Items");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let png: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];
        std::fs::write(folder.join("Blue Coin.png"), png).unwrap();
        let skill = home.join("skills").join("maps");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nname: maps\ndescription: Builds maps\n---\nSteps").unwrap();
        std::fs::write(skill.join("look.png"), png).unwrap();
        let mut b = Bridge::new(&project);
        b.library = home.clone();

        let found = b.handle(&json!({ "id": 1, "method": "tools/call", "params": { "name": "find_icons", "arguments": { "query": "coin" } } })).unwrap();
        assert!(found["result"]["content"][0]["text"].as_str().unwrap().contains("Pack/Items/Blue Coin.png"));
        assert_eq!(found["result"]["content"][1]["mimeType"], "image/png");
        assert!(b.call("use_icons", &json!({ "icons": ["Pack/Items/Blue Coin.png", "Pack/../x.png"] })).is_err());
        assert!(Library::open(&project).unwrap().assets.is_empty());
        assert!(b.call("use_icons", &json!({ "icons": ["Pack/Items/Blue Coin.png"] })).unwrap().contains("asset:blue-coin"));

        assert!(b.call("skills", &json!({ "name": "maps" })).unwrap_err().contains("not turned on"));
        b.workspace.note_called(["rovora/maps".to_string()]).unwrap();
        assert!(b.call("skills", &json!({ "name": "maps" })).unwrap().ends_with("Steps"));
        packs::Choices { skills: Some(vec!["rovora/maps".into()]), icon_packs_off: vec!["Pack".into()] }.save(&home).unwrap();
        assert!(b.call("skills", &json!({ "query": "build a map" })).unwrap().starts_with("maps:"));
        assert!(b.call("skills", &json!({ "name": "maps", "file": "look.png" })).is_ok() && b.pictures.len() == 1);
        assert!(b.call("find_icons", &json!({ "query": "coin" })).unwrap_err().contains("turned on"));
    }

    #[test]
    fn speaks_json_rpc_and_survives_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let input = "not json\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"id\":1,\"method\":\"tools/list\"}\n{\"id\":2,\"method\":\"nope\"}\n";
        let mut out = vec![];
        Bridge::new(dir.path()).serve(input.as_bytes(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 18);
        assert_eq!(lines[2]["error"]["code"], -32601);
    }
}
