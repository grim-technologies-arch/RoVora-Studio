//! The RoVora Studio window.

mod attach;
mod auto;
mod chat;
mod classes;
mod luau;
mod design;
mod cloud;
mod compact;
mod effort;
mod glass;
mod glide;
#[cfg(feature = "driver")]
mod pace;
mod pages;
mod pictures;
mod rows;
mod shell;
mod stage;
mod theme;
mod viewer;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui_kit::{component::input::{EditorState, InputEvent, InputState, TextareaState}, component::speech::SpeechState, *};
use rovora_agents::{Agent, ClaudeAuth, Install};
use rovora_assets::Library;
use rovora_contracts::{AgentEvent, ModelInfo, Provider, StudioTarget};
use rovora_design::{ScreenSpec, StyleProfile};
use rovora_project::{Index, Skill, Store, Workspace, packs, store::{Checkpoint, Session}};
use rovora_studio_gateway::{Gateway, StudioEntry};
use serde::{Deserialize, Serialize};

actions!(rovora, [Palette, NewChat, AddFiles, ToggleSidebar, Undo, Redo, Save, Escape, EffortUp, EffortDown, Quit, OpenSettings, DeleteNode, DuplicateNode, NudgeLeft, NudgeRight, NudgeUp, NudgeDown, DeckUp, DeckDown, DeckPick]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    Chat,
    Design,
    Assets,
    Code,
    Live,
    Changes,
    Tests,
    Skills,
    Settings,
}

impl Page {
    pub const NAV: [Page; 8] = [Page::Chat, Page::Design, Page::Assets, Page::Code, Page::Live, Page::Changes, Page::Tests, Page::Skills];
    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Chat => "Chat",
            Page::Design => "Design",
            Page::Assets => "Assets",
            Page::Code => "Code",
            Page::Live => "Live Studio",
            Page::Changes => "Changes",
            Page::Tests => "Tests",
            Page::Skills => "Skills",
            Page::Settings => "Settings",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Page::Home => "house",
            Page::Chat => "chat-circle-dots",
            Page::Design => "paint-brush-broad",
            Page::Assets => "images",
            Page::Code => "code",
            Page::Live => "cube",
            Page::Changes => "git-diff",
            Page::Tests => "flask",
            Page::Skills => "puzzle-piece",
            Page::Settings => "gear-six",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub glass: f32,
    pub reduce_motion: bool,
    pub accent: usize,
    pub sidebar: bool,
    pub provider: String,
    /// Provider key → (model id, effort).
    pub models: BTreeMap<String, (String, String)>,
    pub can_edit: bool,
    /// Pictures upload without a question each time.
    pub auto_upload: bool,
    /// Finished screens are added to the chosen Studio place without a question each time.
    pub auto_studio: bool,
    /// Model scripts run in Blender without a question each time.
    pub auto_blender: bool,
    /// 3D models are uploaded and inserted in Studio without a question each time.
    pub auto_models: bool,
    /// Nothing asks: all of the above, file edits, and the agents' own permission prompts.
    pub auto_all: bool,
    /// Long conversations are shortened by the provider before they are full.
    pub auto_compact: bool,
    /// Tokens at which that happens, instead of the provider's own choice.
    pub compact_window: Option<u64>,
    /// Uploads go to this group instead of the key's owner.
    pub upload_group: Option<String>,
    pub paths: BTreeMap<String, String>,
    pub project: Option<String>,
    /// Previews may ask Roblox's public thumbnail service for pictures by asset number.
    pub roblox_pictures: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            glass: 0.62, upload_group: None, reduce_motion: false, accent: 0, sidebar: true, provider: "codex".into(),
            models: BTreeMap::new(), can_edit: false, auto_upload: false, auto_studio: false, auto_blender: false, auto_models: false, auto_all: false, auto_compact: true, compact_window: None, paths: BTreeMap::new(), project: None, roblox_pictures: true,
        }
    }
}

/// One row of a conversation. Saved as is.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Item {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<rovora_attach::Attachment>,
    },
    Assistant { id: String, text: String },
    Tool { id: String, name: String, detail: String, output: String, ok: Option<bool>, ms: u64 },
    Gate { id: String, title: String, detail: String, session: bool, answer: Option<String> },
    Plan { steps: Vec<(String, bool)> },
    Draft { screen: String },
    Picture { id: String, prompt: String, asset: Option<String>, error: Option<String> },
    /// A 3D model made in Blender, by its id in the library.
    Model { asset: String },
    Ask { request: rovora_project::requests::Request, state: cloud::AskState },
    Notice { text: String, bad: bool },
    /// Another model took over. `thread` and `tokens` describe the conversation that was left.
    Switch { from: String, to: String, thread: Option<String>, tokens: u64, brief: String },
    /// A summary took the place of the conversation so far. The sizes are 0 when the provider gave none.
    Compact { auto: bool, before: u64, after: u64, summary: String },
    Done { seconds: u64, tokens: u64 },
}

pub struct Chat {
    pub session: Session,
    pub items: Vec<Item>,
    agent: Option<Agent>,
    /// What the running agent was started with; a change means starting it again.
    started_with: Option<(bool, rovora_agents::AutoCompact)>,
    pub busy: Option<Instant>,
    rows: rows::Rows,
    /// What the history holds, one mark per row.
    saved: Vec<u64>,
    /// When its agent last did something.
    used: Instant,
    /// The conversation is being shortened right now.
    compacting: bool,
    pub usage: Option<rovora_contracts::Usage>,
    tool_clock: BTreeMap<String, Instant>,
    waiting: Option<rovora_agents::Turn>,
    /// The provider the next message goes to, when it is not the current one.
    next: Option<Provider>,
    /// The user chose to send everything to the new model instead of a summary.
    whole: bool,
    /// Messages typed while the agent was working; each is sent when the current turn settles.
    pub queued: VecDeque<(String, Vec<rovora_attach::Attachment>)>,
    /// Counts agents, so that words from a replaced one are ignored.
    run: u64,
    /// The skills this conversation has already been told are on.
    told: Option<Vec<String>>,
}

impl Chat {
    fn new(session: Session, items: Vec<Item>) -> Self {
        Self {
            session, items, agent: None, started_with: None, busy: None, rows: Default::default(), saved: vec![], used: Instant::now(), compacting: false, usage: None, tool_clock: Default::default(),
            waiting: None, told: None, next: None, whole: false, queued: Default::default(), run: 0,
        }
    }

    /// Its agent can stop to free memory: nothing is running or open, and the next message starts it
    /// again where it was. Not after an "Allow this session", which would be forgotten.
    fn resting(&self) -> bool {
        const REST: Duration = Duration::from_secs(15 * 60);
        self.agent.is_some() && self.busy.is_none() && self.queued.is_empty() && self.session.native_id.is_some() && self.used.elapsed() > REST
            && !self.items.iter().any(|i| match i {
                Item::Ask { state, .. } => state.open(),
                Item::Gate { answer, .. } => answer.as_deref().is_none_or(|a| a == "Allowed for this session"),
                _ => false,
            })
    }

    /// A tool is running, or a picture is being made.
    fn tasking(&self) -> bool {
        self.items.iter().any(|i| matches!(i, Item::Tool { ok: None, .. } | Item::Picture { asset: None, error: None, .. }))
    }
}

#[derive(Default)]
pub struct ProviderState {
    pub install: Option<Install>,
    pub account: String,
    pub billing: String,
    pub models: Vec<ModelInfo>,
    pub error: Option<String>,
    pub checking: bool,
    pub claude: Option<ClaudeAuth>,
}

impl ProviderState {
    pub fn ready(&self, provider: Provider) -> bool {
        self.install.is_some() && !self.models.is_empty() && !self.account.starts_with("Not signed in") && (provider != Provider::Claude || self.claude.as_ref().is_some_and(|c| c.embedded))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Popover {
    /// The reasoning slider, with the model's name leading to `ModelList`.
    Models,
    ModelList,
    Access,
    /// What the + button offers.
    Add,
    Usage,
    Projects,
    Studios,
}

pub struct Toast {
    id: usize,
    text: String,
    bad: bool,
}

pub struct Studio {
    prefs: Prefs,
    /// The strength in use: `prefs.glass`, or 0 while Windows has transparency switched off.
    glass: f32,
    store: Arc<Mutex<Store>>,
    page: Page,
    project: Option<Workspace>,
    projects: Vec<(String, String)>,
    popover: Option<Popover>,
    /// A press on a menu's own button closes the menu first; the click must not reopen it.
    popover_closed: Option<(Popover, std::time::Instant)>,
    toasts: Vec<Toast>,
    next_id: usize,
    /// What is running in the background, for the status line.
    jobs: BTreeMap<usize, String>,

    providers: BTreeMap<Provider, ProviderState>,
    sessions: Vec<Session>,
    chats: BTreeMap<i64, Chat>,
    active: Option<i64>,
    composer: Entity<TextareaState>,
    composer_text: String,
    /// Files that go with the message being written.
    attached: Vec<attach::Held>,
    deck: usize,
    deck_scroll: ScrollHandle,
    speech: Entity<SpeechState>,
    dictated_from: Option<String>,
    /// Set while the middle mouse button scrolls.
    glide: Option<glide::Glide>,
    open_tools: BTreeSet<String>,
    motion: effort::Motion,

    palette: Option<Entity<InputState>>,
    palette_at: usize,

    style: StyleProfile,
    screens: Vec<ScreenSpec>,
    drafts: Vec<ScreenSpec>,
    design: design::Design,
    stage: stage::Stage,

    library: Option<Library>,
    cloud: cloud::CloudState,
    auto: auto::Auto,
    pages: pages::Pages,
    viewers: viewer::Viewers,

    gateway: Option<Arc<Gateway>>,
    studios: Vec<StudioEntry>,
    target: Option<StudioTarget>,
    studio_error: Option<String>,
    checkpoints: Vec<Checkpoint>,

    skills: Vec<Skill>,
    enabled_skills: Vec<String>,
    /// Installed icon packs and how many icons each has.
    icon_packs: Vec<(String, usize)>,
    icon_packs_off: Vec<String>,
    index: Arc<Mutex<Index>>,
    editor: Entity<EditorState>,
    /// Shows a script from the open place. Read only.
    viewer: Entity<EditorState>,
    focus: FocusHandle,
    /// Inputs that must be filled from the next frame, where a window is available.
    fill: Vec<Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(project: Option<PathBuf>) {
    gpui_kit::application().with_assets(theme::Assets).run(move |cx| {
        gpui_kit::init(cx);
        theme::setup(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-k", Palette, None),
            KeyBinding::new("ctrl-n", NewChat, None),
            KeyBinding::new("ctrl-u", AddFiles, None),
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("ctrl-s", Save, None),
            KeyBinding::new("escape", Escape, None),
            KeyBinding::new("ctrl-shift-up", EffortUp, None),
            KeyBinding::new("ctrl-shift-down", EffortDown, None),
            KeyBinding::new("up", DeckUp, Some("Deck > Input")),
            KeyBinding::new("down", DeckDown, Some("Deck > Input")),
            KeyBinding::new("tab", DeckPick, Some("Deck > Input")),
            KeyBinding::new("ctrl-z", Undo, Some("Stage")),
            KeyBinding::new("ctrl-shift-z", Redo, Some("Stage")),
            KeyBinding::new("ctrl-y", Redo, Some("Stage")),
            KeyBinding::new("delete", DeleteNode, Some("Stage")),
            KeyBinding::new("ctrl-d", DuplicateNode, Some("Stage")),
            KeyBinding::new("left", NudgeLeft, Some("Stage")),
            KeyBinding::new("right", NudgeRight, Some("Stage")),
            KeyBinding::new("up", NudgeUp, Some("Stage")),
            KeyBinding::new("down", NudgeDown, Some("Stage")),
        ]);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1360.0), px(860.0)), cx)),
            window_min_size: Some(size(px(940.0), px(600.0))),
            titlebar: Some(TitlebarOptions { title: Some("RoVora Studio".into()), appears_transparent: true, traffic_light_position: Some(point(px(14.0), px(14.0))) }),
            window_background: WindowBackgroundAppearance::Blurred,
            // It is often watched beside Studio, where the library would halve its frame rate. This keeps
            // 60 or more on every common screen: each refresh at 60 Hz, every second one at 144.
            inactive_frame_interval: Some(Duration::from_millis(12)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Studio::new(project, window, cx))).detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

impl Studio {
    fn new(project: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut trouble = None;
        let store = Store::open(&Store::default_path()).unwrap_or_else(|e| {
            trouble = Some(format!("History could not be opened, so nothing will be saved this time. {e}"));
            Store::in_memory().expect("an in-memory database can always be created")
        });
        let prefs: Prefs = store.setting("prefs").unwrap_or_default();
        cx.set_reduce_motion(prefs.reduce_motion);

        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe what to build, or type / for skills and screens").auto_grow(1, 9).submit_on_enter(true));
        let editor = cx.new(|cx| EditorState::new(window, cx).language("luau").tab_size(gpui_kit::component::input::TabSize { tab_size: 4, hard_tabs: true }));
        let viewer = cx.new(|cx| EditorState::new(window, cx).language("luau").tab_size(gpui_kit::component::input::TabSize { tab_size: 4, hard_tabs: true }));
        let speech = cx.new(SpeechState::new);
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, Self::composer_event),
            cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.pages.code_dirty = this.pages.code_saved.as_deref() != Some(editor.read(cx).value().as_ref());
                    cx.notify();
                }
            }),
            cx.observe_in(&speech, window, Self::dictation),
            // Windows' own transparency switch may have changed while another window was in front.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.glass = glass::apply(this.prefs.glass, window);
                    cx.notify();
                }
            }),
            // Keeps the line and column under the editors current.
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.observe(&viewer, |_, _, cx| cx.notify()),
        ];
        let glass = glass::apply(prefs.glass, window);
        let mut this = Self {
            store: Arc::new(Mutex::new(store)), page: Page::Home, project: None, projects: vec![], popover: None, popover_closed: None, toasts: vec![], next_id: 0,
            jobs: BTreeMap::new(), providers: BTreeMap::new(), sessions: vec![], chats: BTreeMap::new(), active: None, composer, composer_text: String::new(), attached: vec![],
            deck: 0, deck_scroll: ScrollHandle::new(), speech, dictated_from: None, glide: None, open_tools: BTreeSet::new(), motion: Default::default(),
            palette: None, palette_at: 0, style: StyleProfile::default(), screens: vec![], drafts: vec![], design: Default::default(), stage: Default::default(), viewers: Default::default(), library: None,
            cloud: cloud::CloudState::new(window, cx), auto: Default::default(), pages: pages::Pages::new(window, cx), gateway: None, studios: vec![], target: None, studio_error: None, checkpoints: vec![], skills: vec![],
            enabled_skills: vec![], icon_packs: vec![], icon_packs_off: vec![], index: Default::default(), editor, viewer, focus: cx.focus_handle(), fill: vec![], _subscriptions: subscriptions, prefs, glass,
        };
        this.projects = this.store.lock().unwrap().projects().unwrap_or_default();
        for provider in Provider::ALL {
            this.check_provider(provider, cx);
        }
        if let Some(text) = trouble {
            this.toast(text, true, cx);
        }
        let start = project.or_else(|| this.prefs.project.clone().map(PathBuf::from)).filter(|p| p.is_dir());
        if let Some(path) = start {
            this.open_project(&path, cx);
        }
        this.watch_cloud(cx);
        this.fill_group(cx);
        this.connect_studio(false, cx);
        // OpenCode can add or remove models at any time; the catalog watcher pushes each change
        // so the model menu stays current even with no chat open.
        let (model_tx, model_rx) = async_channel::unbounded();
        rovora_agents::watch_opencode_models(model_tx);
        cx.spawn(async move |this, cx| {
            while let Ok(models) = model_rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    let changed = match this.providers.get_mut(&Provider::Opencode) {
                        Some(state) if !models.is_empty() && state.models != models => {
                            state.models = models;
                            true
                        }
                        _ => false,
                    };
                    if changed {
                        this.sync_motion();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        this.focus.focus(window, cx);
        this
    }

    fn accent(&self) -> u32 {
        theme::ACCENTS[self.prefs.accent.min(theme::ACCENTS.len() - 1)].1
    }

    fn save_prefs(&mut self) {
        let _ = self.store.lock().unwrap().set_setting("prefs", &self.prefs);
    }

    fn key(&self) -> String {
        self.project.as_ref().map(|p| p.root.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn toast(&mut self, text: impl Into<String>, bad: bool, cx: &mut Context<Self>) {
        self.next_id += 1;
        let id = self.next_id;
        self.toasts.push(Toast { id, text: text.into(), bad });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(if bad { 12 } else { 5 })).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Runs blocking work on its own thread, so a slow Studio never freezes the window.
    fn job<T: Send + 'static>(
        &mut self,
        label: &str,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        self.next_id += 1;
        let id = self.next_id;
        self.jobs.insert(id, label.into());
        let (send, receive) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = send.send_blocking(work());
        });
        cx.spawn(async move |this, cx| {
            let result = receive.recv().await.unwrap_or_else(|_| Err("This stopped unexpectedly".into()));
            let _ = this.update(cx, |this, cx| {
                this.jobs.remove(&id);
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn working(&self, label: &str) -> bool {
        self.jobs.values().any(|l| l == label)
    }

    /// Runs `act` on the next frame, where text inputs can be changed.
    fn later(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        self.fill.push(Box::new(act));
        cx.notify();
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.popover = None;
        match page {
            Page::Code => self.refresh_files(cx),
            Page::Changes => self.refresh_changes(cx),
            Page::Tests => self.refresh_runs(),
            Page::Settings => self.fill_compact_size(cx),
            _ => {}
        }
        cx.notify();
    }

    fn choose_project(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.open_project(&path, cx));
            }
        })
        .detach();
    }

    fn open_project(&mut self, path: &Path, cx: &mut Context<Self>) {
        let workspace = Workspace::new(path);
        let key = path.to_string_lossy().into_owned();
        {
            let store = self.store.lock().unwrap();
            let _ = store.open_project(&key, &workspace.name());
            self.projects = store.projects().unwrap_or_default();
            self.sessions = store.sessions(&key).unwrap_or_default();
        }
        // Dropping a chat stops its agent.
        self.chats.clear();
        self.active = None;
        self.forget_queue();
        // Requests from an earlier run have nobody waiting for them.
        rovora_project::requests::clear(path);
        self.design = Default::default();
        self.project = Some(workspace);
        self.prefs.project = Some(key);
        self.save_prefs();
        self.library = match Library::open(path) {
            Ok(library) => Some(library),
            Err(e) => {
                self.toast(e, true, cx);
                None
            }
        };
        let folder = path.to_path_buf();
        self.job("Drawing models", cx, move || Library::open(&folder).map(|l| l.draw_missing()), |_, _, _| {});
        // Says so now, not when the first save fails.
        if let Err(e) = rovora_project::files::check_folder(path) {
            self.toast(e, true, cx);
        }
        self.pages.reset();
        self.viewers.clear(cx);
        self.reload_design(cx);
        self.refresh_skills(cx);
        self.popover = None;
        self.page = Page::Chat;
        // Agents may only see the place chosen for this project in this run.
        self.publish_target();
        self.refresh_changes(cx);
        cx.notify();
    }

    fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        let root = self.project.as_ref().map(|p| p.root.clone());
        let library = packs::home();
        self.enabled_skills = self.project.as_ref().map(|w| w.enabled_skills(&library)).unwrap_or_default();
        self.icon_packs_off = packs::Choices::load(&library).icon_packs_off;
        let work = move || {
            let icons = packs::icon_packs(&library).into_iter().map(|(name, icons)| (name, icons.len())).collect::<Vec<_>>();
            Ok((rovora_project::skills::discover(&rovora_project::skills::roots(root.as_deref(), &library)), icons))
        };
        self.job("Finding skills", cx, work, |this, found, _| {
            (this.skills, this.icon_packs) = found.unwrap_or_default();
        });
    }

    fn reload_design(&mut self, cx: &mut Context<Self>) {
        let Some(w) = &self.project else { return };
        match w.style() {
            Ok(style) => self.style = style,
            Err(e) => self.toast(e, true, cx),
        }
        let Some(w) = &self.project else { return };
        self.screens = w.screens();
        self.drafts = w.drafts();
        self.fetch_pictures(cx);
        cx.notify();
    }

    fn check_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.providers.entry(provider).or_default().checking = true;
        let chosen = self.prefs.paths.get(provider.key()).map(PathBuf::from);
        let work = move || {
            let install = rovora_agents::find(provider, chosen.as_deref()).ok_or_else(|| format!("{} was not found on this computer", provider.label()))?;
            let claude = (provider == Provider::Claude).then(|| rovora_agents::claude_auth(&install));
            let mut state = ProviderState { install: Some(install.clone()), claude, ..Default::default() };
            let config = rovora_agents::Config {
                provider, install, cwd: std::env::temp_dir(), resume: None, instructions: String::new(), tools: None, folders: vec![], access: rovora_agents::Access::ReadOnly, compact: Default::default(),
            };
            match Agent::connect(config) {
                Ok((_agent, events)) => {
                    let started = Instant::now();
                    while state.models.is_empty() && state.error.is_none() && started.elapsed() < Duration::from_secs(30) {
                        match events.try_recv() {
                            Ok(AgentEvent::Ready { account, billing, models, .. }) => (state.account, state.billing, state.models) = (account, billing, models),
                            Ok(AgentEvent::Disconnected { reason }) => state.error = Some(reason),
                            Ok(_) => {}
                            Err(async_channel::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(40)),
                            Err(_) => state.error = Some("It closed before answering".into()),
                        }
                    }
                    if state.models.is_empty() && state.error.is_none() {
                        state.error = Some("It did not answer within 30 seconds".into());
                    }
                }
                Err(e) => state.error = Some(e),
            }
            Ok(state)
        };
        self.job(&format!("Checking {}", provider.label()), cx, work, move |this, result, _| {
            let state = result.unwrap_or_else(|e| ProviderState { error: Some(e), ..Default::default() });
            this.providers.insert(provider, state);
            this.sync_motion();
        });
    }

    /// `loud` reports failures; the quiet form is used at start-up, when Studio may simply be closed.
    fn connect_studio(&mut self, loud: bool, cx: &mut Context<Self>) {
        if self.working("Looking for Studio") {
            return;
        }
        let existing = self.gateway.clone();
        self.job(
            "Looking for Studio",
            cx,
            move || {
                if let Some(gateway) = existing
                    && let Ok(studios) = gateway.studios()
                {
                    return Ok((gateway, studios));
                }
                let gateway = Arc::new(Gateway::connect()?);
                let mut studios = gateway.studios()?;
                // Studio windows announce themselves a moment after the server starts.
                for _ in 0..6 {
                    if !studios.is_empty() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    studios = gateway.studios()?;
                }
                Ok((gateway, studios))
            },
            move |this, result, cx| match result {
                Ok((gateway, studios)) => {
                    this.studio_error = None;
                    if this.target.as_ref().is_some_and(|t| !studios.iter().any(|s| s.id == t.studio_id)) {
                        gateway.unpin();
                        this.target = None;
                        this.publish_target();
                        this.toast("The connected Studio window was closed", true, cx);
                    }
                    if loud && studios.is_empty() {
                        this.toast("No Studio window is connected. Open a place and turn on the MCP server in Studio's Assistant settings.", true, cx);
                    }
                    this.gateway = Some(gateway);
                    this.studios = studios;
                }
                Err(e) => {
                    if loud {
                        this.toast(e.clone(), true, cx);
                    }
                    this.studio_error = Some(e);
                }
            },
        );
    }

    /// Choosing a window is always the person's decision, even when only one is open.
    fn pin_studio(&mut self, studio: StudioEntry, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        self.popover = None;
        self.job("Connecting to place", cx, move || gateway.pin(&studio), |this, result, cx| match result {
            Ok(target) => {
                this.toast(format!("Connected to {}", target.place_name), false, cx);
                this.target = Some(target);
                this.pages.tree.clear();
                this.publish_target();
                this.refresh_changes(cx);
                this.load_tree(vec![], cx);
            }
            Err(e) => this.toast(e, true, cx),
        });
    }

    fn publish_target(&mut self) {
        if let Some(w) = &self.project {
            let _ = w.save_target(self.target.as_ref());
        }
    }

    fn refresh_checkpoints(&mut self) {
        self.checkpoints = match &self.target {
            Some(target) => self.store.lock().unwrap().checkpoints(&self.key(), target).unwrap_or_default(),
            None => vec![],
        };
    }
}
