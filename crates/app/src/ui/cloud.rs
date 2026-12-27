//! Pictures agents make, and everything that reaches the user's Roblox account.
//!
//! The API key is asked for the first time someone approves an upload, never at launch.
//! Agents only write requests; every upload starts from a click in this file.

use std::{path::{Path, PathBuf}, time::Duration};

use base64::Engine as _;
use gpui_kit::{component::input::{Input, InputEvent, InputState}, prelude::FluentBuilder as _, *};
use rovora_assets::{Asset, Category, Library, UploadState};
use rovora_cloud::{Cloud, KEY_PAGE, Kind as Sort, KeyInfo, Owner, Upload, UploadError, Vault};
use rovora_project::requests::{self, Ask, Request};
use serde::{Deserialize, Serialize};

use super::{Item, Page, Studio, theme::*};

const UPLOADING: &str = "Uploading to Roblox";
const MODELLING: &str = "Making a model in Blender";
const CHECKING: &str = "Checking the API key";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", content = "text", rename_all = "camelCase")]
pub enum AskState {
    Waiting,
    Working,
    Done(String),
    Declined,
    Failed(String),
    Expired,
}

impl AskState {
    pub fn open(&self) -> bool {
        matches!(self, Self::Waiting | Self::Working)
    }
}

pub struct CloudState {
    /// Whether a key is stored. The key itself is only read when it is used.
    stored: bool,
    info: Option<KeyInfo>,
    error: Option<String>,
    sheet: bool,
    /// The request that was approved before a key existed.
    after: Option<Request>,
    key: Entity<InputState>,
    group: Entity<InputState>,
    /// Requests that belong to no chat, shown on their own.
    loose: Vec<(Request, AskState)>,
    /// Request ids seen but not yet placed, with how often.
    unplaced: Vec<(String, u8)>,
    manifest: Option<std::time::SystemTime>,
    /// The enlarged picture and its size in pixels.
    pub zoom: Option<(PathBuf, f32, f32)>,
    _subscriptions: Vec<Subscription>,
}

/// Development builds can point at a local stand-in for Roblox. Release builds cannot.
fn stand_in() -> Option<String> {
    #[cfg(feature = "driver")]
    if let Some(base) = std::env::var("ROVORA_CLOUD_URL").ok().filter(|u| u.starts_with("http://127.0.0.1:")) {
        return Some(base);
    }
    None
}

fn vault() -> Result<Vault, String> {
    Vault::open(if stand_in().is_some() { "RoVora Studio (test)" } else { "RoVora Studio" })
}

fn cloud(key: &str) -> Cloud {
    stand_in().map_or_else(|| Cloud::new(key), |base| Cloud::at(&base, key))
}

/// A short name from a long prompt: the first few words that say what it is.
pub fn name_from(prompt: &str) -> String {
    const FILLER: &[&str] = &[
        "generate", "create", "exactly", "chunky", "make", "draw", "design", "render", "produce", "one", "a", "an", "the", "simple", "single", "clean", "game", "roblox", "icon", "image", "picture", "illustration", "asset",
        "of", "for", "flat", "cartoon", "stylized", "polished", "2d", "ui", "use", "case", "type", "primary", "request", "style", "isolated", "centered",
    ];
    const END: &[&str] = &["with", "on", "in", "and", "that", "which", "from", "at", "is", "to", "by", "featuring"];
    // Agents often write prompts as labelled parts, and only some of those name the subject.
    let part = |label: &str| {
        let at = prompt.to_ascii_lowercase().find(label)? + label.len();
        prompt[at..].split(['.', '\n', ';']).next().map(str::trim).filter(|p| !p.is_empty())
    };
    let prompt = part("primary request:").or_else(|| part("subject:")).or_else(|| part("asset type:")).unwrap_or_else(|| match part("use case:") {
        Some(case) => prompt[prompt.find(case).map_or(0, |at| at + case.len())..].trim_start_matches(['.', ';', '\n', ' ']),
        None => prompt,
    });
    let mut words: Vec<String> = vec![];
    for raw in prompt.split_whitespace().take(60) {
        let word: String = raw.chars().filter(|c| c.is_alphanumeric() || *c == '-').collect();
        let low = word.to_lowercase();
        if !words.is_empty() && END.contains(&low.as_str()) {
            break;
        }
        if !word.is_empty() && !FILLER.contains(&low.trim_matches('-')) && !END.contains(&low.as_str()) {
            words.push(low);
        }
        if words.len() == 4 || (!words.is_empty() && raw.ends_with(['.', ',', ';', ':'])) {
            break;
        }
    }
    let name = words.join(" ");
    let mut c = name.chars();
    c.next().map_or_else(|| "Generated picture".into(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// What a finished batch means to the person and to the agent.
/// The icon for an asset that has no picture.
pub fn glyph(what: Category) -> &'static str {
    match what {
        Category::Animation => "play",
        Category::Audio => "music-notes",
        Category::Video => "film-strip",
        Category::Package => "stack",
        _ => "cube",
    }
}

fn summary(results: &[(String, Result<(String, String), String>)]) -> (bool, String) {
    let lines: Vec<String> = results
        .iter()
        .map(|(id, r)| match r {
            Ok((roblox, state)) if state.is_empty() || state == "Approved" => format!("asset:{id} is rbxassetid://{roblox}"),
            Ok((roblox, state)) => format!("asset:{id} is rbxassetid://{roblox} (moderation: {state}; it may stay blank until Roblox approves it)"),
            Err(e) => format!("asset:{id} was not uploaded: {e}"),
        })
        .collect();
    (results.iter().any(|(_, r)| r.is_ok()), lines.join("\n"))
}

type Results = Vec<(String, Result<(String, String), String>)>;

/// Runs on its own thread. The outer error means nothing was sent.
fn upload_all(project: &Path, ids: &[String], group: Option<String>) -> Result<(KeyInfo, Results), String> {
    let key = vault()?.load().ok_or("Add a Roblox API key first.")?;
    let cloud = cloud(&key);
    let info = cloud.check()?;
    let owner = group.map_or_else(|| Owner::User(info.user_id.clone()), Owner::Group);
    let mut library = Library::open(project)?;
    let mut results = vec![];
    for id in ids {
        let Some(asset) = library.assets.get(id).cloned() else {
            results.push((id.clone(), Err("It is no longer in the library.".into())));
            continue;
        };
        if let Some(have) = &asset.roblox_id {
            results.push((id.clone(), Ok((have.trim_start_matches("rbxassetid://").into(), asset.moderation.clone()))));
            continue;
        }
        let sent = library.outgoing(id).map_err(UploadError::Refused).and_then(|file| {
            cloud.upload(&Upload {
                kind: match file.what { Category::Model | Category::Package => Sort::Model, Category::Animation => Sort::Animation, Category::Audio => Sort::Audio, Category::Video => Sort::Video, _ => Sort::Image }, name: &asset.name, description: "Uploaded with RoVora Studio", mime: file.mime, bytes: &file.bytes, owner: owner.clone(),
            })
        });
        let stop = matches!(sent, Err(UploadError::Unknown(_)));
        results.push((id.clone(), match sent {
            Ok(up) => match library.uploaded(id, &up.asset_id, &up.moderation) {
                Ok(()) => Ok((up.asset_id, up.moderation)),
                // The id must not be lost: the file is already on Roblox.
                Err(e) => Err(format!("It is on Roblox as {}, but the library could not be saved: {e}", up.asset_id)),
            },
            Err(e) => Err(e.to_string()),
        }));
        if stop {
            break;
        }
    }
    for id in ids.iter().skip(results.len()) {
        results.push((id.clone(), Err("Not tried, because an earlier upload had an unclear result.".into())));
    }
    Ok((info, results))
}

impl CloudState {
    pub fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste your API key"));
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("Your own account"));
        let subscriptions = vec![
            cx.subscribe(&key, |this: &mut Studio, _, e: &InputEvent, cx| match e {
                InputEvent::Change => {
                    this.cloud.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.save_key(cx),
                _ => {}
            }),
            cx.subscribe(&group, |this: &mut Studio, i, e: &InputEvent, cx| {
                if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = i.read(cx).value().trim().to_string();
                    this.set_group(&text, cx);
                }
            }),
        ];
        Self {
            stored: vault().ok().and_then(|v| v.load()).is_some(), info: None, error: None, sheet: false, after: None, key, group, loose: vec![], unplaced: vec![], manifest: None, zoom: None,
            _subscriptions: subscriptions,
        }
    }
}

impl Studio {
    /// Looks for agent requests and library changes a few times a second.
    pub fn watch_cloud(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if this.update(cx, |this, cx| this.cloud_tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn cloud_tick(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if let Some(library) = &mut self.library {
            let changed = library.changed();
            if changed != self.cloud.manifest {
                self.cloud.manifest = changed;
                if library.refresh().is_ok() {
                    cx.notify();
                }
            }
        }
        for request in requests::waiting(&root) {
            if self.asked(&request.id) {
                continue;
            }
            let tool = match request.ask {
                Ask::Upload => "request_upload",
                Ask::Insert => "request_insert",
                Ask::Blender => "make_model",
            };
            let owner = self.chats.iter().find(|(_, c)| c.busy.is_some() && c.items.iter().any(|i| matches!(i, Item::Tool { name, ok: None, .. } if name.contains(tool)))).map(|(id, _)| *id);
            let at = match self.cloud.unplaced.iter().position(|(id, _)| *id == request.id) {
                Some(at) => at,
                None => {
                    self.cloud.unplaced.push((request.id.clone(), 0));
                    self.cloud.unplaced.len() - 1
                }
            };
            self.cloud.unplaced[at].1 += 1;
            // The chat may hear about the tool call slightly after the request file appears.
            if owner.is_none() && self.cloud.unplaced[at].1 < 6 {
                continue;
            }
            self.cloud.unplaced.remove(at);
            let quiet = self.hands_off(&request, &AskState::Waiting) || (request.ask == Ask::Blender && owner.is_some_and(|id| self.auto.blender.contains(&id)));
            if let Some(chat) = owner.and_then(|id| self.chats.get_mut(&id)) {
                chat.items.push(Item::Ask { request, state: AskState::Waiting });
                if !quiet && (self.active != owner || self.page != Page::Chat) {
                    self.toast("An agent is waiting for your answer in its chat", false, cx);
                }
            } else {
                self.cloud.loose.push((request, AskState::Waiting));
            }
            if let Some(chat) = owner { self.to_end(chat); }
            cx.notify();
        }
        self.settle_uploads(cx);
        self.auto_tick(cx);
        // Each agent is a program of its own, often larger than this one.
        let active = self.active;
        for chat in self.chats.iter_mut().filter(|(id, _)| Some(**id) != active).map(|(_, c)| c).filter(|c| c.resting()) {
            (chat.agent, chat.started_with) = (None, None);
        }
        // An agent that stopped waiting takes its question back.
        let gone: Vec<String> = self.cloud.loose.iter().filter(|(r, s)| *s == AskState::Waiting && !r.id.starts_with("local-") && !root.join(".rovora/requests").join(format!("{}.ask.json", r.id)).exists()).map(|(r, _)| r.id.clone()).collect();
        if !gone.is_empty() {
            self.cloud.loose.retain(|(r, _)| !gone.contains(&r.id));
            cx.notify();
        }
    }

    /// Answers upload questions whose files have all reached Roblox some other way, such as from
    /// the Design tab or another chat.
    fn settle_uploads(&mut self, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        let done: Vec<(String, String)> = self
            .asks()
            .filter(|(r, state)| **state == AskState::Waiting && r.ask == Ask::Upload && !r.assets.is_empty())
            .filter_map(|(r, _)| {
                let have = |id: &String| {
                    let asset = library.assets.get(id)?;
                    Some((id.clone(), Ok((asset.roblox_id.as_ref()?.trim_start_matches("rbxassetid://").to_string(), asset.moderation.clone()))))
                };
                Some((r.id.clone(), summary(&r.assets.iter().map(have).collect::<Option<Results>>()?).1))
            })
            .collect();
        for (id, text) in done {
            self.tell(&id, true, &text);
            self.set_ask(&id, AskState::Done(text), cx);
        }
    }

    /// Every request that is known, in chats or on its own.
    pub fn asks(&self) -> impl Iterator<Item = (&Request, &AskState)> {
        let asked = self.chats.values().flat_map(|c| &c.items).filter_map(|i| if let Item::Ask { request, state } = i { Some((request, state)) } else { None });
        asked.chain(self.cloud.loose.iter().map(|(r, s)| (r, s)))
    }

    pub fn key_stored(&self) -> bool {
        self.cloud.stored
    }

    pub fn uploading(&self) -> bool {
        self.working(UPLOADING)
    }

    fn asked(&self, id: &str) -> bool {
        self.cloud.loose.iter().any(|(r, _)| r.id == id) || self.chats.values().any(|c| c.items.iter().any(|i| matches!(i, Item::Ask { request, .. } if request.id == id)))
    }

    fn set_ask(&mut self, id: &str, to: AskState, cx: &mut Context<Self>) {
        let mut chat = None;
        for (chat_id, c) in &mut self.chats {
            for item in &mut c.items {
                if let Item::Ask { request, state } = item && request.id == id {
                    *state = to.clone();
                    chat = Some(*chat_id);
                }
            }
        }
        if let Some(chat) = chat {
            // The card changes its height, wherever it is.
            self.chats[&chat].rows.resized();
            self.save_chat(chat);
        }
        for (r, state) in &mut self.cloud.loose {
            if r.id == id {
                *state = to.clone();
            }
        }
        if !to.open() {
            self.cloud.loose.retain(|(r, _)| r.id != id);
        }
        cx.notify();
    }

    fn tell(&self, id: &str, ok: bool, text: &str) {
        if let Some(p) = &self.project {
            let _ = requests::answer(&p.root, id, ok, text);
        }
    }

    /// The Upload and Insert buttons go through the same card an agent's request does.
    pub fn ask_myself(&mut self, ask: Ask, asset: &str, cx: &mut Context<Self>) {
        self.ask_for(ask, vec![asset.into()], cx);
    }

    pub fn ask_for(&mut self, ask: Ask, mut assets: Vec<String>, cx: &mut Context<Self>) {
        if ask == Ask::Upload && let Some(library) = &self.library {
            assets = library.with_clips(&assets);
        }
        if ask == Ask::Upload && let Some(e) = self.library.as_ref().and_then(|l| assets.iter().find_map(|a| l.outgoing(a).err())) {
            return self.toast(e, true, cx);
        }
        self.next_id += 1;
        self.cloud.loose.push((Request { id: format!("local-{}", self.next_id), ask, assets, reason: String::new(), job: None }, AskState::Waiting));
        cx.notify();
    }

    fn decline(&mut self, request: &Request, cx: &mut Context<Self>) {
        self.tell(&request.id, false, "The user declined. Do not ask again unless they want it.");
        self.set_ask(&request.id, AskState::Declined, cx);
    }

    pub fn approve(&mut self, request: Request, cx: &mut Context<Self>) {
        match request.ask {
            Ask::Upload => self.upload(request, cx),
            Ask::Insert => self.insert(request, cx),
            Ask::Blender => self.make_model(request, cx),
        }
    }

    pub fn modelling(&self) -> bool {
        self.working(MODELLING)
    }

    /// Runs exactly the script the card showed, then keeps the model and shows it in the chat.
    pub fn make_model(&mut self, request: Request, cx: &mut Context<Self>) {
        let (Some(root), Some(job)) = (self.project.as_ref().map(|p| p.root.clone()), request.job.clone()) else { return };
        if self.modelling() {
            return self.toast("Blender is still making another model", true, cx);
        }
        self.set_ask(&request.id, AskState::Working, cx);
        let chat = self.chats.iter().find(|(_, c)| c.items.iter().any(|i| matches!(i, Item::Ask { request: r, .. } if r.id == request.id))).map(|(id, c)| (*id, c.session.provider.label().to_string()));
        let maker = chat.as_ref().map_or_else(|| "An agent".to_string(), |(_, maker)| maker.clone());
        let work = move || {
            let made = crate::blender::run(&root, &job)?;
            let asset = Library::open(&root)?.modelled(&job.name, &made.file, made.motion.as_deref(), made.rig.as_deref(), &maker, job.height)?;
            Ok((asset, made))
        };
        self.job(MODELLING, cx, work, move |this, result, cx| {
            if let Some(library) = &mut this.library {
                let _ = library.refresh();
            }
            match result {
                Ok((asset, made)) => {
                    let [w, d, h] = made.size;
                    this.tell(&request.id, true, &format!("Made asset:{} in Blender: {} triangles, {w:.1} wide, {d:.1} deep and {h:.1} high in studs.{}", asset.id, made.triangles, if made.clips.is_empty() { String::new() } else { format!(" Clips: {}.", made.clips.iter().map(|(n, s)| format!("{n} ({s:.1} s)")).collect::<Vec<_>>().join(", ")) } + if made.off > 0.03 { " Part of the movement bends the mesh in a way bones cannot repeat, so it will look different in Roblox. Move, turn and scale whole parts or bones instead of single vertices." } else { "" }));
                    this.viewers.forget(&asset.id, cx);
                    // The same model may have been drawn again.
                    if let Some(drawn) = this.library.as_ref().and_then(|l| l.picture(&asset)) { super::pictures::forget(&drawn, cx); }
                    // A corrected model takes the place of its first try, unless that one went to Roblox.
                    let older: Vec<String> = this.library.iter().flat_map(|l| l.assets.values()).filter(|a| a.id == asset.id || (a.name == asset.name && a.roblox_id.is_none())).map(|a| a.id.clone()).collect();
                    if let Some(chat) = chat.as_ref().and_then(|(id, _)| this.chats.get_mut(id)) {
                        chat.items.retain(|i| !matches!(i, Item::Model { asset: a } if older.contains(a)));
                        chat.items.push(Item::Model { asset: asset.id.clone() });
                    }
                    this.set_ask(&request.id, AskState::Done(format!("Made {} in Blender", asset.name)), cx);
                    if let Some((id, _)) = &chat { this.to_end(*id); }
                }
                // The agent reads why and can correct its script.
                Err(e) => {
                    this.tell(&request.id, false, &e);
                    this.set_ask(&request.id, AskState::Failed(format!("Blender: {}", e.lines().next().unwrap_or_default())), cx);
                }
            }
        });
    }

    /// Asks before a script runs. It is a program, so the card says so and shows all of it.
    fn blender_card(&self, request: &Request, state: &AskState, cx: &mut Context<Self>) -> Div {
        let Some(job) = &request.job else { return div() };
        let past = |glyph: &'static str, tint: Hsla, text: String| h_flex().items_start().gap(px(7.0)).text_size(px(12.5)).text_color(faint()).child(lead(icon(glyph, 14.0, tint))).child(div().min_w_0().child(text));
        match state {
            AskState::Declined => return past("x-circle", faint(), format!("Declined: make {}", job.name)),
            AskState::Expired => return past("x-circle", faint(), format!("Expired: make {}", job.name)),
            AskState::Failed(e) => return past("warning-circle", hex(BAD, 1.0), e.clone()).text_color(hex(BAD, 1.0)),
            AskState::Done(text) => return past("check-circle", hex(GOOD, 0.9), text.clone()),
            AskState::Working => return past("cube", muted(), format!("Making {} in Blender", job.name)).items_center().child(blocks(SharedString::from(format!("busy-{}", request.id)), hex(self.accent(), 1.0), cx)),
            AskState::Waiting => {}
        }
        let chat = self.chats.iter().find(|(_, c)| c.items.iter().any(|i| matches!(i, Item::Ask { request: r, .. } if r.id == request.id))).map(|(id, _)| *id);
        let (no, once, always) = (request.clone(), request.clone(), request.clone());
        card()
            .w(px(480.0))
            .p(px(14.0))
            .gap(px(12.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.0)).child(format!("Make {} in Blender?", job.name)))
            .when(!request.reason.is_empty(), |d| d.child(small(request.reason.clone())))
            .child(div().id(SharedString::from(format!("script-{}", request.id))).max_h(px(180.0)).overflow_y_scroll().p(px(10.0)).rounded(px(10.0)).bg(hex(0, 0.28)).font_family(MONO).text_size(px(11.5)).text_color(muted()).child(job.script.clone()))
            .when_some(job.runner.clone(), |d, r| d.child(div().text_size(px(12.0)).text_color(faint()).child(format!("Runs with {} {}", r.display(), job.args.join(" ")))))
            .child(h_flex().items_start().gap(px(7.0)).text_size(px(12.0)).text_color(muted()).child(lead(icon("warning", 13.0, hex(WARN, 1.0)))).child(div().min_w_0().child("This is a Python script. It runs on your computer and can reach your files.")))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(button("ask-no", None, "Not now", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| this.decline(&no, cx)))))
                    .when_some(chat, |d, chat| {
                        d.child(button("ask-chat", None, "Allow in this chat", Kind::Plain, true, Box::new(cx.listener(move |this, _, _, cx| {
                            this.auto.blender.insert(chat);
                            this.make_model(always.clone(), cx);
                        }))))
                    })
                    .child(button("ask-yes", Some("cube"), "Run once", Kind::Primary, true, Box::new(cx.listener(move |this, _, _, cx| this.make_model(once.clone(), cx))))),
            )
    }

    /// A finished 3D model in the chat.
    pub fn model_card(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let Some(a) = self.library.as_ref().and_then(|l| l.assets.get(id)).cloned() else {
            return h_flex().gap(px(8.0)).child(icon("cube", 15.0, faint())).child(small("This model is no longer in the library"));
        };
        let (look, send) = (a.id.clone(), a.id.clone());
        let uploaded = a.roblox_id.is_some();
        let spin = move |this: &mut Self, id: &str, cx: &mut Context<Self>| {
            this.go(Page::Assets, cx);
            this.select_asset(id, cx);
        };
        card()
            .w(px(440.0))
            .overflow_hidden()
            .child(self.viewer(&a, 330.0, 13.0, false, cx))
            .children(self.clip_row(&a.id, cx).map(|r| div().px(px(12.0)).pt(px(10.0)).child(r)))
            .child(
                h_flex()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .child(v_flex().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(a.name.clone())).child(small(match (uploaded, a.studs) {
                        (true, _) => "On Roblox".to_string(),
                        (_, Some(h)) => format!("3D model · {h} studs high"),
                        _ => "3D model".into(),
                    })))
                    .child(button(SharedString::from(format!("spin-{id}")), None, "Open in Assets", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| spin(this, &look, cx)))))
                    .child(button(SharedString::from(format!("send-{id}")), Some(if uploaded { "cube" } else { "upload-simple" }), if uploaded { "Insert in Studio" } else { "Upload" }, Kind::Primary, !uploaded || self.target.is_some(), Box::new(cx.listener(move |this, _, _, cx| this.ask_myself(if uploaded { Ask::Insert } else { Ask::Upload }, &send, cx))))),
            )
    }

    pub fn upload(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.working(UPLOADING) {
            return self.toast("Another upload is still running", true, cx);
        }
        if !self.cloud.stored {
            self.cloud.after = Some(request);
            return self.open_key_sheet(cx);
        }
        self.set_ask(&request.id, AskState::Working, cx);
        let (ids, group) = (request.assets.clone(), self.prefs.upload_group.clone());
        self.job(UPLOADING, cx, move || upload_all(&root, &ids, group), move |this, result, cx| {
            if let Some(library) = &mut this.library {
                let _ = library.refresh();
            }
            match result {
                Ok((info, results)) => {
                    this.cloud.info = Some(info);
                    let (ok, text) = summary(&results);
                    this.tell(&request.id, ok, &text);
                    if request.id.starts_with("local-") {
                        let bad = results.iter().find_map(|(_, r)| r.as_ref().err().cloned());
                        this.toast(bad.clone().unwrap_or_else(|| "Uploaded to Roblox".into()), bad.is_some(), cx);
                        if let Some(id) = this.pages.selected_asset() {
                            this.select_asset(&id, cx);
                        }
                    }
                    this.set_ask(&request.id, if ok { AskState::Done(text) } else { AskState::Failed(text) }, cx);
                }
                // Nothing was sent, so the card stays open for another try.
                Err(e) => {
                    this.set_ask(&request.id, AskState::Waiting, cx);
                    if e.contains("key") {
                        this.cloud.after = Some(request);
                        this.open_key_sheet(cx);
                        this.cloud.error = Some(e);
                    } else {
                        this.toast(e, true, cx);
                    }
                }
            }
        });
    }

    fn insert(&mut self, request: Request, cx: &mut Context<Self>) {
        let asset = request.assets.first().and_then(|id| self.library.as_ref()?.assets.get(id)).cloned();
        let Some((asset, roblox)) = asset.and_then(|a| Some((a.clone(), a.roblox_id?))) else { return self.toast("Upload this first", true, cx) };
        let mut clips: Vec<(String, String)> = self.library.iter().flat_map(|l| l.clips(&asset)).filter_map(|(name, id)| Some((name, id?))).collect();
        // The game starts with the clip the preview starts with.
        clips.sort_by_key(|(name, _)| name.to_lowercase().contains("idle"));
        let (Some(gateway), Some(target)) = (self.gateway.clone(), self.target.clone()) else { return self.toast("Choose a Studio place first", true, cx) };
        self.set_ask(&request.id, AskState::Working, cx);
        self.job("Inserting in Studio", cx, move || match asset.category {
            Category::Model | Category::Package => gateway.insert_model(&roblox, &asset.name, asset.studs, &clips),
            Category::Audio => gateway.insert_media("sound", &roblox, &asset.name, (0, 0)),
            Category::Video => gateway.insert_media("video", &roblox, &asset.name, (16, 9)),
            Category::Animation => gateway.insert_media("animation", &roblox, asset.recipe.strip_prefix("clip: ").unwrap_or(&asset.name), (0, 0)),
            _ => gateway.insert_media("picture", &roblox, &asset.name, (asset.width, asset.height)),
        }, move |this, result, cx| {
            let (ok, text) = match result {
                Ok(name) => (true, format!("Inserted {name} in {}", target.place_name)),
                Err(e) => (false, e),
            };
            this.tell(&request.id, ok, &text);
            if request.id.starts_with("local-") {
                this.toast(text.clone(), !ok, cx);
            }
            this.set_ask(&request.id, if ok { AskState::Done(text) } else { AskState::Failed(text) }, cx);
            this.reload_tree(cx);
        });
    }

    // The key

    pub fn open_key_sheet(&mut self, cx: &mut Context<Self>) {
        (self.cloud.sheet, self.cloud.error) = (true, None);
        self.later(cx, |this, window, cx| {
            this.cloud.key.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            })
        });
    }

    /// True when there was a sheet to close.
    pub fn close_cloud(&mut self, cx: &mut Context<Self>) -> bool {
        if self.cloud.zoom.take().is_some() {
            return true;
        }
        if self.cloud.sheet && !self.working(CHECKING) {
            (self.cloud.sheet, self.cloud.after, self.cloud.error) = (false, None, None);
            self.wipe_key(cx);
            return true;
        }
        let before = self.cloud.loose.len();
        self.cloud.loose.retain(|(r, s)| !(r.id.starts_with("local-") && *s == AskState::Waiting));
        before != self.cloud.loose.len()
    }

    fn wipe_key(&mut self, cx: &mut Context<Self>) {
        self.later(cx, |this, window, cx| this.cloud.key.update(cx, |i, cx| i.set_value("", window, cx)));
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let key = self.cloud.key.read(cx).unmask_value().trim().to_string();
        if key.is_empty() || self.working(CHECKING) {
            return;
        }
        self.cloud.error = None;
        let work = move || {
            let info = cloud(&key).check()?;
            vault()?.save(&key)?;
            Ok(info)
        };
        self.job(CHECKING, cx, work, |this, result, cx| match result {
            Ok(info) => {
                (this.cloud.info, this.cloud.stored, this.cloud.sheet) = (Some(info), true, false);
                this.wipe_key(cx);
                this.toast("API key checked and saved", false, cx);
                if let Some(request) = this.cloud.after.take() {
                    this.upload(request, cx);
                }
            }
            Err(e) => this.cloud.error = Some(e),
        });
        cx.notify();
    }

    fn check_key(&mut self, cx: &mut Context<Self>) {
        let work = || cloud(&vault()?.load().ok_or("No API key is stored.")?).check();
        self.job(CHECKING, cx, work, |this, result, cx| match result {
            Ok(info) => {
                (this.cloud.info, this.cloud.error) = (Some(info), None);
                this.toast("The API key works", false, cx);
            }
            Err(e) => (this.cloud.info, this.cloud.error) = (None, Some(e)),
        });
        cx.notify();
    }

    fn forget_key(&mut self, cx: &mut Context<Self>) {
        match vault().and_then(|v| v.forget()) {
            Ok(()) => {
                (self.cloud.stored, self.cloud.info, self.cloud.error) = (false, None, None);
                self.toast("API key removed from this computer. It still exists in Creator Hub.", false, cx);
            }
            Err(e) => self.toast(e, true, cx),
        }
    }

    fn set_group(&mut self, text: &str, cx: &mut Context<Self>) {
        let next = (!text.is_empty()).then(|| text.to_string());
        if next == self.prefs.upload_group {
            return;
        }
        if text.len() > 20 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return self.toast("A group ID is a number from the group's web address", true, cx);
        }
        self.prefs.upload_group = next;
        self.save_prefs();
        cx.notify();
    }

    fn destination(&self) -> String {
        match (&self.prefs.upload_group, &self.cloud.info) {
            (Some(group), _) => format!("Group {group}"),
            (None, Some(info)) => format!("Your account, user {}", info.user_id),
            (None, None) => "Your Roblox account".into(),
        }
    }

    // Generated pictures

    pub fn picture_finished(&mut self, chat: i64, item: String, prompt: String, path: Option<String>, data: String, failure: Option<String>, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let maker = self.chats.get(&chat).map_or("an agent", |c| c.session.provider.label());
        let words = prompt.clone();
        let work = move || {
            if let Some(e) = failure {
                return Err(e);
            }
            let bytes = match path {
                Some(path) => rovora_project::files::read(std::path::Path::new(&path))?,
                None => base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|_| "The picture arrived damaged")?,
            };
            Library::open(&root)?.generated(&name_from(&words), &bytes, maker, &words)
        };
        self.job("Saving the picture", cx, work, move |this, result, _| {
            if let Some(library) = &mut this.library {
                let _ = library.refresh();
            }
            let done = match result {
                Ok(asset) => Item::Picture { id: item.clone(), prompt, asset: Some(asset.id), error: None },
                Err(e) => Item::Picture { id: item.clone(), prompt, asset: None, error: Some(e) },
            };
            if let Some(c) = this.chats.get_mut(&chat) {
                match c.items.iter_mut().find(|i| matches!(i, Item::Picture { id, .. } if *id == item)) {
                    Some(old) => *old = done,
                    None => c.items.push(done),
                }
            }
            this.save_chat(chat);
        });
    }

    pub fn picture_view(&self, id: &str, asset: Option<&str>, error: Option<&str>, cx: &mut Context<Self>) -> Div {
        if let Some(e) = error {
            return h_flex().items_start().gap(px(8.0)).text_size(px(13.0)).text_color(hex(BAD, 1.0)).child(lead(icon("image", 15.0, hex(BAD, 1.0)))).child(div().min_w_0().child(format!("No picture: {e}")));
        }
        let Some(asset) = asset else {
            let field = waves(SharedString::from(format!("draw-{id}")), 208.0, hex(self.accent(), 1.0), cx);
            return div().child(h_flex().size(px(240.0)).justify_center().rounded(px(16.0)).border_1().border_color(line()).bg(veil(0.03)).child(field));
        };
        let Some((a, path)) = self.library.as_ref().and_then(|l| l.assets.get(asset).map(|a| (a.clone(), l.path(a)))) else {
            return h_flex().gap(px(8.0)).child(icon("image", 15.0, faint())).child(small("This picture is no longer in the library"));
        };
        // The box takes the picture's own shape, so nothing jumps when it loads.
        let scale = (420.0 / a.width.max(1) as f32).min(340.0 / a.height.max(1) as f32).min(1.0);
        let (w, h) = ((a.width as f32 * scale).max(48.0), (a.height as f32 * scale).max(48.0));
        let (big, show, up) = ((path.clone(), a.width as f32, a.height as f32), a.id.clone(), a.id.clone());
        v_flex()
            .gap(px(8.0))
            .items_start()
            .child(
                div()
                    .id(SharedString::from(format!("picture-{id}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Open {}", a.name)))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(16.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(line())
                    .bg(hex(0x1B1B1E, 1.0))
                    .cursor_pointer()
                    .hover(|s| s.border_color(veil(0.22)))
                    .child(super::pictures::pic(path, w.max(h)).size_full().object_fit(ObjectFit::Contain))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cloud.zoom = Some(big.clone());
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(a.name.clone()))
                    .child(small(format!("{} × {}", a.width, a.height)))
                    .child(div().w(px(6.0)))
                    .child(button(SharedString::from(format!("show-{id}")), Some("images"), "Show in Assets", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| {
                        this.go(Page::Assets, cx);
                        this.select_asset(&show, cx);
                    }))))
                    .map(|d| match &a.roblox_id {
                        Some(_) => d.child(chip(Some("check"), "On Roblox", hex(GOOD, 1.0))),
                        None => d.child(button(SharedString::from(format!("up-{id}")), Some("upload-simple"), "Upload", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| this.ask_myself(Ask::Upload, &up, cx))))),
                    }),
            )
    }

    // The request card

    pub fn ask_card(&self, request: &Request, state: &AskState, cx: &mut Context<Self>) -> Div {
        if request.ask == Ask::Blender {
            return self.blender_card(request, state, cx);
        }
        let upload = request.ask == Ask::Upload;
        let assets: Vec<(Asset, Option<PathBuf>)> = self.library.iter().flat_map(|l| request.assets.iter().filter_map(|id| l.assets.get(id).map(|a| (a.clone(), l.picture(a))))).collect();
        let what = match assets.as_slice() {
            [(one, _)] => one.name.clone(),
            many => {
                // Some may have been uploaded since the question was asked.
                let left = many.iter().filter(|(a, _)| !(upload && *state == AskState::Waiting && a.roblox_id.is_some())).count();
                format!("{left} asset{}", if left == 1 { "" } else { "s" })
            }
        };
        let past = |glyph: &'static str, tint: Hsla, text: String| h_flex().items_start().gap(px(7.0)).text_size(px(12.5)).text_color(faint()).child(lead(icon(glyph, 14.0, tint))).child(div().min_w_0().child(text));
        match state {
            AskState::Declined => return past("x-circle", faint(), format!("Declined: {} {what}", if upload { "upload" } else { "insert" })),
            AskState::Expired => return past("x-circle", faint(), format!("Expired: {} {what}", if upload { "upload" } else { "insert" })),
            AskState::Failed(e) => return past("warning-circle", hex(BAD, 1.0), e.clone()).text_color(hex(BAD, 1.0)),
            AskState::Done(text) if !upload => return past("check-circle", hex(GOOD, 0.9), text.clone()),
            _ => {}
        }
        let rows = assets.iter().map(|(a, path)| {
            let note = match (&a.roblox_id, a.upload) {
                (Some(id), UploadState::Uploaded) if !a.moderation.is_empty() && a.moderation != "Approved" => format!("{} · {}", id.trim_start_matches("rbxassetid://"), a.moderation),
                (Some(id), _) => id.trim_start_matches("rbxassetid://").to_string(),
                _ if a.width > 0 => format!("{} × {}", a.width, a.height),
                _ => a.category.noun().into(),
            };
            h_flex()
                .gap(px(11.0))
                .child(h_flex().size(px(44.0)).flex_none().justify_center().rounded(px(9.0)).overflow_hidden().bg(veil(0.05)).child(match path { None => icon(glyph(a.category), 22.0, muted()).into_any_element(), Some(p) => super::pictures::pic(p.clone(), 38.0).size(px(38.0)).object_fit(ObjectFit::Contain).into_any_element() }))
                .child(v_flex().flex_1().min_w_0().child(div().truncate().text_size(px(13.0)).child(a.name.clone())).child(div().truncate().text_size(px(11.5)).text_color(faint()).child(note)))
                .when(a.roblox_id.is_some() && upload, |d| d.child(icon("check-circle", 15.0, hex(GOOD, 0.9))))
        });
        let list = div().id(SharedString::from(format!("ask-list-{}", request.id))).max_h(px(230.0)).overflow_y_scroll().child(v_flex().gap(px(8.0)).children(rows));
        let failed = match state {
            AskState::Done(text) => text.lines().filter(|l| l.contains("was not uploaded")).map(String::from).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        if let AskState::Done(_) = state {
            return card().w(px(420.0)).p(px(13.0)).gap(px(10.0)).child(h_flex().gap(px(7.0)).child(icon("check-circle", 15.0, hex(GOOD, 1.0))).child(div().font_weight(FontWeight::MEDIUM).text_size(px(13.0)).child("Uploaded to Roblox"))).child(list).when(!failed.is_empty(), |d| {
                d.child(div().text_size(px(12.0)).text_color(hex(BAD, 1.0)).child(failed))
            });
        }
        let place = self.target.as_ref().map(|t| t.place_name.clone());
        let to = if upload { self.destination() } else { place.clone().unwrap_or_else(|| "No Studio place chosen".into()) };
        let busy = *state == AskState::Working;
        let (yes, no) = (request.clone(), request.clone());
        card()
            .w(px(420.0))
            .p(px(14.0))
            .gap(px(12.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.0)).child(if upload { format!("Upload {what} to Roblox?") } else { format!("Insert {what} in Studio?") }))
            .when(!request.reason.is_empty(), |d| d.child(small(request.reason.clone())))
            .child(list)
            .child(h_flex().gap(px(7.0)).text_size(px(12.0)).text_color(muted()).child(icon(if upload { "user" } else { "cube" }, 13.0, faint())).child(div().min_w_0().truncate().child(to)))
            .when(upload && !self.cloud.stored, |d| d.child(div().text_size(px(12.0)).text_color(faint()).child("Next, RoVora asks for a Roblox API key. You only do that once.")))
            .child(h_flex().justify_end().gap(px(8.0)).map(|d| {
                if busy {
                    d.child(blocks(SharedString::from(format!("busy-{}", request.id)), hex(self.accent(), 1.0), cx)).child(small(if upload { "Uploading" } else { "Inserting" }))
                } else {
                    d.child(button("ask-no", None, "Not now", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| this.decline(&no, cx))))).child(button(
                        "ask-yes",
                        Some(if upload { "upload-simple" } else { "cube" }),
                        if upload { "Upload" } else { "Insert" },
                        Kind::Primary,
                        !assets.is_empty() && (upload || place.is_some()),
                        Box::new(cx.listener(move |this, _, _, cx| this.approve(yes.clone(), cx))),
                    ))
                }
            }))
    }

    /// Sheets drawn over everything: a picture, the key prompt, or a request without a chat.
    pub fn cloud_sheets(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some((path, w, h)) = &self.cloud.zoom {
            let view = window.viewport_size();
            let scale = (f32::from(view.width) * 0.86 / w).min(f32::from(view.height) * 0.86 / h).min(1.0);
            let body = div()
                .id("zoomed")
                .w(px(w * scale))
                .h(px(h * scale))
                .rounded(px(18.0))
                .overflow_hidden()
                .border_1()
                .border_color(line())
                .bg(hex(0x1B1B1E, 1.0))
                .cursor_pointer()
                .child(super::pictures::pic(path.clone(), w.max(*h) * scale).size_full().object_fit(ObjectFit::Contain))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cloud.zoom = None;
                    cx.notify();
                }));
            return Some(self.modal("zoom", div().child(body), cx));
        }
        if self.cloud.sheet {
            return Some(self.modal("key-sheet", self.key_sheet(cx), cx));
        }
        let (request, state) = self.cloud.loose.iter().find(|(r, s)| !self.hands_off(r, s))?;
        // The card is translucent in a chat; over the page it needs a solid ground.
        Some(self.modal("ask-sheet", pop().child(self.ask_card(request, state, cx).border_0()), cx))
    }

    fn key_sheet(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.working(CHECKING);
        let filled = !self.cloud.key.read(cx).unmask_value().trim().is_empty();
        let step = |n: &'static str, text: &'static str| {
            h_flex().items_start().gap(px(10.0)).text_size(px(13.0)).child(lead(h_flex().size(px(20.0)).flex_none().justify_center().rounded_full().bg(veil(0.08)).text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).child(n))).child(div().min_w_0().text_color(muted()).child(text))
        };
        pop()
            .w(px(440.0))
            .p(px(20.0))
            .gap(px(14.0))
            .child(v_flex().gap(px(3.0)).child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child("Connect your Roblox account")).child(small("Uploads use an Open Cloud API key that you create and can turn off at any time.")))
            .child(
                v_flex()
                    .gap(px(9.0))
                    .child(step("1", "Open Creator Hub and choose Create API Key."))
                    .child(step("2", "Under Access Permissions, add Assets with Read and Write."))
                    .child(step("3", "Save it, copy the key and paste it here.")),
            )
            .child(h_flex().child(button("key-page", Some("arrow-square-out"), "Open Creator Hub", Kind::Plain, true, Box::new(|_: &ClickEvent, _: &mut Window, cx: &mut App| cx.open_url(KEY_PAGE)))))
            .child(Input::new(&self.cloud.key))
            .when_some(self.cloud.error.clone(), |d, e| d.child(h_flex().items_start().gap(px(7.0)).text_size(px(12.5)).text_color(hex(BAD, 1.0)).child(lead(icon("warning-circle", 14.0, hex(BAD, 1.0)))).child(div().min_w_0().child(e))))
            .child(div().text_size(px(12.0)).text_color(faint()).child(if cfg!(windows) { "Kept in Windows Credential Manager. It is never sent to an agent or saved in your project." } else { "Kept in your keychain. It is never sent to an agent or saved in your project." }))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .when(busy, |d| d.child(blocks("checking-key", hex(self.accent(), 1.0), cx)))
                    .child(button("key-cancel", None, "Cancel", Kind::Ghost, !busy, Box::new(cx.listener(|this, _, _, cx| {
                        this.close_cloud(cx);
                        cx.notify();
                    }))))
                    .child(button("key-save", None, if busy { "Checking" } else { "Check and save" }, Kind::Primary, filled && !busy, Box::new(cx.listener(|this, _, _, cx| this.save_key(cx))))),
            )
    }

    pub fn cloud_settings(&self, cx: &mut Context<Self>) -> Div {
        let c = &self.cloud;
        let busy = self.working(CHECKING);
        let (tint, status) = match (&c.error, &c.info) {
            _ if busy => (FAINT, "Checking".to_string()),
            (Some(e), _) if !c.sheet => (BAD, e.clone()),
            _ if !c.stored => (FAINT, "Not set. RoVora asks for one when you first upload.".into()),
            (_, Some(i)) => (GOOD, format!("{} · user {}{}", i.name, i.user_id, i.expires.as_ref().map_or(String::new(), |e| format!(" · expires {}", e.chars().take(10).collect::<String>())))),
            _ => (GOOD, "Saved on this computer".into()),
        };
        let line_ = |d: Div| d.p(px(14.0)).gap(px(12.0)).border_b_1().border_color(line());
        card()
            .child(
                line_(h_flex())
                    .child(icon("key", 18.0, muted()))
                    .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child("Open Cloud API key")).child(h_flex().gap(px(7.0)).child(div().size(px(7.0)).flex_none().rounded_full().bg(hex(tint, 1.0))).child(div().min_w_0().text_size(px(12.5)).text_color(muted()).child(status))))
                    .when(c.stored, |d| {
                        d.child(button("key-forget", None, "Remove", Kind::Ghost, !busy, Box::new(cx.listener(|this, _, _, cx| this.forget_key(cx))))).child(button("key-check", None, "Check key", Kind::Plain, !busy, Box::new(cx.listener(|this, _, _, cx| this.check_key(cx)))))
                    })
                    .child(button("key-change", None, if c.stored { "Change key" } else { "Add key" }, Kind::Plain, !busy, Box::new(cx.listener(|this, _, _, cx| {
                        this.cloud.after = None;
                        this.open_key_sheet(cx);
                    })))),
            )
            .child(
                line_(h_flex())
                    .gap(px(16.0))
                    .child(v_flex().flex_1().min_w_0().child(div().child("Upload pictures, sounds and videos without asking")).child(small("Files an agent or you want on Roblox go up straight away. 3D models have their own switch below.")))
                    .child(switch("auto-upload", self.prefs.may_upload(), self.accent(), Box::new(cx.listener(|this, _, _, cx| this.set_auto_upload(!this.prefs.may_upload(), cx))))),
            )
            .child(
                h_flex()
                    .p(px(14.0))
                    .gap(px(16.0))
                    .child(v_flex().flex_1().min_w_0().child(div().child("Upload to a group")).child(small("Enter a group ID, or leave it empty to upload to your own account. The key needs access to the group.")))
                    .child(div().w(px(190.0)).child(Input::new(&c.group))),
            )
    }

    pub fn fill_group(&mut self, cx: &mut Context<Self>) {
        let group = self.prefs.upload_group.clone().unwrap_or_default();
        self.later(cx, move |this, window, cx| this.cloud.group.update(cx, |i, cx| i.set_value(group, window, cx)));
    }

    /// Settles what the turn left running. A question stays open: the agent may end its turn
    /// while the card waits, and the person can still answer it.
    pub fn settle(&mut self, chat: i64) {
        for item in self.chats.get_mut(&chat).into_iter().flat_map(|c| &mut c.items) {
            match item {
                Item::Tool { name, ok, .. } if ok.is_none() => *ok = Some(name.contains("request_")),
                Item::Picture { asset: None, error, .. } if error.is_none() => *error = Some("the turn ended first".into()),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{name_from, summary};

    #[test]
    fn names_come_from_the_subject_of_the_prompt() {
        assert_eq!(name_from("Generate one simple game icon: a single gold coin with a centered star"), "Gold coin");
        assert_eq!(name_from("A polished 2D game icon of a treasure chest, glowing."), "Treasure chest");
        assert_eq!(name_from("Use case: stylized-concept. Asset type: Roblox shop gem icon. One single chunky gemstone."), "Shop gem");
        assert_eq!(name_from("Use case: icon\nPrimary request: a red potion bottle\nStyle: toy"), "Red potion bottle");
        assert_eq!(name_from("Use case: stylized-concept. Create exactly one gold coin icon for a Roblox game. Plain."), "Gold coin");
        assert_eq!(name_from(""), "Generated picture");
        assert_eq!(name_from("generate an image"), "Generated picture");
    }

    #[test]
    fn a_mixed_batch_reports_every_asset() {
        let (ok, text) = summary(&[("a".into(), Ok(("5".into(), "Approved".into()))), ("b".into(), Ok(("6".into(), "Reviewing".into()))), ("c".into(), Err("too big".into()))]);
        assert!(ok && text.contains("asset:a is rbxassetid://5\n") && text.contains("Reviewing") && text.contains("asset:c was not uploaded: too big"));
        assert!(!summary(&[("c".into(), Err("x".into()))]).0);
    }
}
