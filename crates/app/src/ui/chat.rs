//! Conversations: transcript, approvals and the composer.

use std::time::Instant;

use gpui_kit::{component::{input::{InputEvent, Textarea, TextareaState}, speech::{SpeechState, SpeechWaveform}, text::TextView}, prelude::FluentBuilder as _, *};
use rovora_agents::{Access, Agent, Config, Turn};
use rovora_contracts::{AgentEvent, Decision, ModelInfo, Provider};

use rovora_attach::Attachment;
use rovora_project::{Skill, skills};

use crate::handoff;

use super::{Chat, Item, Page, Popover, Studio, cloud::AskState, effort, rows, theme::*};

/// Something the "/" deck can insert.
#[derive(Clone)]
pub struct Card {
    pub icon: &'static str,
    pub title: String,
    pub about: String,
    pub insert: String,
}

fn now_title(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let short: String = line.chars().take(46).collect();
    if short.len() < line.len() { format!("{}…", short.trim_end()) } else { short }
}

/// " from a 1.4k token summary instead of 84k". The saving is only named when there is one.
fn saving(summary: u64, whole: u64) -> String {
    let k = |n: u64| if n < 10_000 { format!("{:.1}k", n as f64 / 1000.0) } else { format!("{}k", n / 1000) };
    format!(" from a {} token summary{}", k(summary), if whole > summary * 2 { format!(" instead of {}", k(whole)) } else { String::new() })
}

impl Studio {
    pub fn provider(&self) -> Provider {
        self.active.and_then(|id| self.chats.get(&id)).map(|c| c.next.unwrap_or(c.session.provider)).or_else(|| Provider::from_key(&self.prefs.provider)).unwrap_or(Provider::Codex)
    }

    /// The chosen model for the current provider, falling back to its default.
    pub fn model(&self) -> Option<&ModelInfo> {
        let provider = self.provider();
        let models = &self.providers.get(&provider)?.models;
        let chosen = self.prefs.models.get(provider.key()).map(|(m, _)| m.as_str());
        models.iter().find(|m| Some(m.id.as_str()) == chosen).or_else(|| models.iter().find(|m| m.is_default)).or(models.first())
    }

    pub fn effort_index(&self) -> usize {
        let Some(model) = self.model() else { return 0 };
        let saved = self.prefs.models.get(self.provider().key()).map(|(_, e)| e.as_str());
        let find = |e: &str| model.efforts.iter().position(|x| x == e);
        saved.and_then(find).or_else(|| model.default_effort.as_deref().and_then(find)).or_else(|| find("medium")).unwrap_or(0)
    }

    pub fn sync_motion(&mut self) {
        let stops = self.model().map_or(1, |m| m.efforts.len());
        self.motion.at.set(if stops > 1 { self.effort_index() as f32 / (stops - 1) as f32 } else { 1.0 });
    }

    pub fn set_effort(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((id, effort)) = self.model().and_then(|m| Some((m.id.clone(), m.efforts.get(index)?.clone()))) else { return };
        let key = self.provider().key().to_string();
        if self.prefs.models.get(&key) != Some(&(id.clone(), effort.clone())) {
            self.prefs.models.insert(key, (id, effort));
            self.save_prefs();
        }
        cx.notify();
    }

    pub fn nudge_effort(&mut self, up: bool, cx: &mut Context<Self>) {
        let i = self.effort_index();
        self.set_effort(if up { i + 1 } else { i.saturating_sub(1) }, cx);
    }

    fn pick_model(&mut self, provider: Provider, id: String, cx: &mut Context<Self>) {
        let effort = self.prefs.models.get(provider.key()).map(|(_, e)| e.clone()).unwrap_or_default();
        self.prefs.models.insert(provider.key().into(), (id, effort));
        self.pick_provider(provider, cx);
        self.save_prefs();
    }

    /// The chat goes on with the new provider from the next message. See `handoff`.
    pub fn pick_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        if let Some(chat) = self.active.and_then(|id| self.chats.get_mut(&id)) {
            chat.next = (provider != chat.session.provider).then_some(provider);
        }
        self.prefs.provider = provider.key().into();
        self.save_prefs();
        self.sync_motion();
        cx.notify();
    }

    /// How the next message in this chat reaches the chosen model, when that is not the one in use.
    fn next_move(&self, id: i64) -> Option<handoff::Move> {
        let chat = self.chats.get(&id)?;
        let (from, to) = (chat.session.provider, self.provider());
        if chat.whole && from == to {
            return None;
        }
        let tokens = handoff::context(&chat.items).max(chat.usage.as_ref().map_or(0, |u| u.context_tokens));
        handoff::plan(&chat.items, (from, chat.session.model.as_deref()), (to, self.model().map(|m| m.id.as_str())), tokens)
    }

    /// The plan's allowance ran out: finish the same request with the other provider.
    fn carry_on(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.pick_provider(provider, cx);
        // On failure the chat stays as it was, and submit has already said why.
        let _ = self.submit("Continue where you left off.".into(), vec![], cx);
    }

    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        self.page = Page::Chat;
        self.popover = None;
        self.later(cx, |this, window, cx| this.composer.update(cx, |c, cx| c.focus(window, cx)));
    }

    pub fn open_chat(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.chats.contains_key(&id) {
            let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else { return };
            let (mut items, whole): (Vec<Item>, bool) = {
                let store = self.store.lock().unwrap();
                let items: Vec<Item> = store.items(id).unwrap_or_default();
                let whole = store.rows(id) == Ok(items.len());
                (items, whole)
            };
            // Rows an older or newer version wrote differently are written again.
            let saved = if whole { rows::marks(&items) } else { vec![] };
            // An approval left open when the app closed can no longer be answered.
            for item in &mut items {
                match item {
                    Item::Gate { answer, .. } if answer.is_none() => *answer = Some("Expired".into()),
                    Item::Tool { ok, .. } if ok.is_none() => *ok = Some(false),
                    Item::Ask { state, .. } if state.open() => *state = AskState::Expired,
                    Item::Picture { asset: None, error, .. } if error.is_none() => *error = Some("the app closed first".into()),
                    _ => {}
                }
            }
            self.chats.insert(id, Chat { saved, ..Chat::new(session, items) });
        }
        #[cfg(feature = "driver")]
        if super::pace::pretend_busy() && let Some(chat) = self.chats.get_mut(&id) {
            chat.busy = Some(Instant::now());
        }
        self.active = Some(id);
        self.page = Page::Chat;
        self.sync_motion();
        self.to_end(id);
        cx.notify();
    }

    pub fn delete_chat(&mut self, id: i64, cx: &mut Context<Self>) {
        let items = self.chats.remove(&id).map(|c| c.items).or_else(|| self.store.lock().unwrap().items(id).ok()).unwrap_or_default();
        for file in items.iter().filter_map(|i| if let Item::User { files, .. } = i { Some(files) } else { None }).flatten() {
            file.path.parent().inspect(|folder| super::attach::discard(folder));
        }
        super::attach::discard(&handoff::folder(id));
        if self.active == Some(id) {
            self.active = None;
        }
        let result = self.store.lock().unwrap().delete_session(id);
        self.sessions.retain(|s| s.id != id);
        if let Err(e) = result {
            self.toast(e, true, cx);
        }
        cx.notify();
    }

    pub fn composer_event(&mut self, state: &Entity<TextareaState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.composer_text = state.read(cx).value().to_string();
                self.deck = 0;
                self.deck_scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } => {
                // A command that is already written out runs at once.
                let cards = if super::compact::command(&self.composer_text).is_some() { vec![] } else { self.deck_cards() };
                match cards.get(self.deck).cloned() {
                    Some(card) => self.insert_card(card, window, cx),
                    None => self.send(window, cx),
                }
            }
            _ => {}
        }
    }

    pub fn dictation(&mut self, speech: Entity<SpeechState>, window: &mut Window, cx: &mut Context<Self>) {
        let (transcript, active) = { let s = speech.read(cx); (s.transcript(), s.status().is_active()) };
        if let Some(before) = self.dictated_from.clone() {
            if !transcript.is_empty() {
                let gap = if before.is_empty() || before.ends_with(' ') { "" } else { " " };
                let text = format!("{before}{gap}{transcript}");
                self.composer.update(cx, |c, cx| c.set_value(text, window, cx));
            }
            if !active {
                self.dictated_from = None;
            }
        }
        cx.notify();
    }

    fn deck_query(&self) -> Option<&str> {
        let last = self.composer_text.rsplit([' ', '\n']).next()?;
        last.strip_prefix('/')
    }

    /// Skills, screens and quick tasks matching what was typed after "/".
    pub fn deck_cards(&self) -> Vec<Card> {
        let Some(query) = self.deck_query().map(str::to_lowercase) else { return vec![] };
        let mut cards = vec![];
        for (title, about) in [("/compact", "Free up context by summarizing the conversation. Add what to keep, if you like"), ("/autocompact", "When to compact by itself: auto, off, or a size such as 200k")] {
            cards.push(Card { icon: "stack", title: title.into(), about: about.into(), insert: format!("{title} ") });
        }
        for (title, about, insert) in [
            ("design", "Propose an editable Roblox screen", "Design a Roblox screen and submit it as a ScreenSpec draft: "),
            ("review", "Check saved screens for problems", "Review the saved screens with the rovora tools and list concrete problems, worst first. "),
            ("explain", "Explain part of this project", "Explain how this part of the project works, citing files: "),
        ] {
            cards.push(Card { icon: "lightning", title: title.into(), about: about.into(), insert: insert.into() });
        }
        for s in &self.screens {
            cards.push(Card { icon: "frame-corners", title: s.screen_id.clone(), about: format!("{} screen, revision {}", s.title, s.revision), insert: format!("screen \"{}\" ", s.screen_id) });
        }
        cards.retain(|c| c.title.to_lowercase().contains(&query));
        // Skills that are on come first, but any installed one can be called.
        let on = skills::active(&self.skills, &self.enabled_skills);
        let mut found: Vec<&Skill> = if query.is_empty() { on.clone() } else { skills::search(&self.skills, &query) };
        found.retain(|s| skills::resolve(&self.skills, &self.enabled_skills, &s.name).is_some_and(|r| r.id == s.id));
        found.sort_by_key(|s| {
            let name = skills::slug(&s.name);
            (!name.starts_with(&query), !name.contains(&query), !on.iter().any(|o| o.id == s.id))
        });
        // With nothing typed, quick tasks stay first; after that the best skill does.
        let split = if query.is_empty() { 5.min(cards.len()) } else { cards.iter().take_while(|c| c.icon == "stack").count() };
        let found = found.into_iter().map(|s| Card { icon: "puzzle-piece", title: format!("/{}", skills::slug(&s.name)), about: s.description.clone(), insert: format!("/{} ", skills::slug(&s.name)) });
        cards.splice(split..split, found.collect::<Vec<_>>());
        cards
    }

    /// Replaces the message being written and leaves the cursor at its end.
    pub fn fill_composer(&mut self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let text: SharedString = text.into();
        self.composer.update(cx, |c, cx| {
            c.set_value("", window, cx);
            c.insert(text, window, cx);
            c.focus(window, cx);
        });
        (self.deck, self.popover) = (0, None);
        self.deck_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn move_deck(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.deck_cards().len().max(1);
        self.deck = (self.deck.min(count - 1) + count).saturating_add_signed(by) % count;
        self.deck_scroll.scroll_to_item(self.deck);
        cx.notify();
    }

    fn insert_card(&mut self, card: Card, window: &mut Window, cx: &mut Context<Self>) {
        let keep = self.composer_text.len() - self.deck_query().map_or(0, |q| q.len() + 1);
        let text = format!("{}{}", &self.composer_text[..keep], card.insert);
        self.fill_composer(text, window, cx);
    }

    /// Shows the newest row of a chat.
    pub fn to_end(&self, id: i64) {
        if let Some(chat) = self.chats.get(&id) {
            chat.rows.to_end();
        }
    }

    pub fn save_chat(&mut self, id: i64) {
        if let Some(chat) = self.chats.get_mut(&id) {
            let mut store = self.store.lock().unwrap();
            let marks = rows::marks(&chat.items);
            let changed: Vec<(usize, &Item)> = marks.iter().zip(&chat.items).enumerate().filter(|(n, (mark, _))| chat.saved.get(*n) != Some(mark)).map(|(n, (_, item))| (n, item)).collect();
            if store.save_rows(id, &changed, chat.items.len()).is_ok() {
                chat.saved = marks;
            }
            let _ = store.update_session(&chat.session);
            self.sessions = store.sessions(&chat.session.project).unwrap_or_default();
        }
    }

    /// Sends a message to the active chat, creating one when needed. An unsent message is handed back.
    pub fn submit(&mut self, text: String, files: Vec<Attachment>, cx: &mut Context<Self>) -> Result<(), (String, Vec<Attachment>)> {
        if files.is_empty() && let Some(command) = super::compact::command(&text) {
            return if self.slash_command(command, &text, cx) { Ok(()) } else { Err((text, files)) };
        }
        if self.project.is_none() {
            self.toast("Open a project first", true, cx);
            return Err((text, files));
        }
        let provider = self.provider();
        if !self.providers.get(&provider).is_some_and(|p| p.ready(provider)) {
            self.toast(format!("{} is not ready. Check Settings.", provider.label()), true, cx);
            self.go(Page::Settings, cx);
            return Err((text, files));
        }
        let key = self.key();
        let id = match self.active.filter(|id| self.chats.contains_key(id)) {
            Some(id) => id,
            None => {
                let created = self.store.lock().unwrap().create_session(&key, provider, &now_title(if text.is_empty() { files.first().map_or("Files", |f| &f.name) } else { &text }));
                let id = match created {
                    Ok(id) => id,
                    Err(e) => {
                        self.toast(e, true, cx);
                        return Err((text, files));
                    }
                };
                self.sessions = self.store.lock().unwrap().sessions(&key).unwrap_or_default();
                let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else { return Err((text, files)) };
                self.chats.insert(id, Chat::new(session, vec![]));
                self.active = Some(id);
                id
            }
        };
        // Queued while the agent works: it shows as pending and goes out as soon as the
        // current turn settles, so it lands in the transcript in the right place.
        if let Some(chat) = self.chats.get_mut(&id).filter(|c| c.busy.is_some()) {
            chat.queued.push_back((text, files));
            chat.rows.to_end();
            cx.notify();
            return Ok(());
        }
        self.begin_turn(id, text, files, true, cx)
    }

    /// Sends a message to a chat that is not busy. `echo` adds the user's bubble when a queued
    /// message finally starts its turn.
    fn begin_turn(&mut self, id: i64, text: String, files: Vec<Attachment>, echo: bool, cx: &mut Context<Self>) -> Result<(), (String, Vec<Attachment>)> {
        let Some(project) = self.project.clone() else {
            self.toast("Open a project first", true, cx);
            return Err((text, files));
        };
        let provider = self.provider();
        if !self.providers.get(&provider).is_some_and(|p| p.ready(provider)) {
            self.toast(format!("{} is not ready. Check Settings.", provider.label()), true, cx);
            return Err((text, files));
        }
        let step = self.next_move(id);
        let called = skills::called(&self.skills, &self.enabled_skills, &text);
        // The agent may read a called skill, and any skill its page builds on, even while they are off.
        let allowed: Vec<String> = called.iter().flat_map(|s| skills::companions(&self.skills, &self.enabled_skills, s).into_iter().chain([*s])).map(|s| s.id.clone()).collect();
        if !allowed.is_empty() && let Err(e) = project.note_called(allowed) {
            self.toast(e, true, cx);
        }
        let news = self.chats.get(&id).is_none_or(|c| step.is_some() || c.told.as_ref() != Some(&self.enabled_skills));
        let note = skills::note(&self.skills, &self.enabled_skills, &text, news);
        let turn = {
            let model = self.model().cloned();
            let model = model.as_ref();
            let mut all = files.clone();
            let mut lead = String::new();
            if let (Some(step), Some(chat)) = (&step, self.chats.get(&id)) {
                lead = handoff::brief(&chat.items, step.since, &handoff::keep(id, &chat.items));
                all.splice(0..0, handoff::unfinished_files(&chat.items));
            }
            let (brief, images) = rovora_attach::brief(&all);
            if let Some(step) = step {
                let name = model.map_or(provider.label().to_string(), |m| m.name.clone());
                let Some(chat) = self.chats.get_mut(&id) else { return Err((text, files)) };
                chat.items.push(Item::Switch { from: chat.session.provider.key().into(), to: name, thread: chat.session.native_id.take(), tokens: step.tokens, brief: lead.clone() });
                chat.session.native_id = step.thread;
                (chat.agent, chat.usage) = (None, None);
            }
            // Only a conversation the provider does not have yet needs telling.
            let opening = if self.chats.get(&id).is_none_or(|c| c.session.native_id.is_none()) { rovora_bridge::opening(&project.root) } else { String::new() };
            Turn { text: format!("{opening}{lead}{text}{note}{brief}"), images, model: model.map(|m| m.id.clone()), effort: model.and_then(|m| m.efforts.get(self.effort_index()).cloned()), compact: false }
        };
        let Some(chat) = self.chats.get_mut(&id) else { return Err((text, files)) };
        // A chat whose first turn never started has nothing to hand over, only a provider to change.
        if chat.session.provider != provider {
            chat.session.provider = provider;
            chat.agent = None;
        }
        (chat.next, chat.whole) = (None, false);
        if echo {
            chat.items.push(Item::User { text, files });
        }
        chat.busy = Some(Instant::now());
        chat.told = Some(self.enabled_skills.clone());
        (chat.session.model, chat.session.effort) = (turn.model.clone(), turn.effort.clone());
        chat.rows.to_end();
        self.start_turn(id, turn, cx);
        Ok(())
    }

    /// Hands a turn to the chat's agent, which is started first when it is not running or its settings changed.
    pub(super) fn start_turn(&mut self, id: i64, turn: Turn, cx: &mut Context<Self>) {
        let settings = (self.prefs.can_edit || self.prefs.auto_all, self.prefs.compacting());
        let (Some(project), Some(chat)) = (self.project.clone(), self.chats.get_mut(&id)) else { return };
        chat.used = Instant::now();
        let provider = chat.session.provider;
        let install = self.providers.get(&provider).and_then(|p| p.install.clone());
        if chat.started_with != Some(settings) {
            chat.agent = None;
        }
        if let Some(agent) = &chat.agent {
            agent.turn(turn);
            self.save_chat(id);
            cx.notify();
            return;
        }
        let Some(install) = install else { return };
        chat.started_with = Some(settings);
        chat.waiting = Some(turn);
        chat.run += 1;
        let run = chat.run;
        let config = Config {
            provider, install, cwd: project.root.clone(), resume: chat.session.native_id.clone(), instructions: rovora_bridge::INSTRUCTIONS.into(),
            tools: crate::cli::tools(&project.root, self.prefs.roblox_pictures), folders: vec![rovora_project::packs::home()], access: if settings.0 { Access::Edit } else { Access::ReadOnly },
            compact: settings.1,
        };
        self.save_chat(id);
        self.job(&format!("Starting {}", provider.label()), cx, move || Agent::connect(config), move |this, result, cx| {
            let Some(chat) = this.chats.get_mut(&id) else { return };
            match result {
                Ok((agent, events)) => {
                    chat.agent = Some(agent);
                    cx.spawn(async move |this, cx| {
                        while let Ok(event) = events.recv().await {
                            // Handle everything already queued together: one redraw, not one per token.
                            let mut batch = vec![event];
                            while let Ok(more) = events.try_recv() {
                                batch.push(more);
                            }
                            let alive = this.update(cx, |this, cx| {
                                if this.chats.get(&id).is_none_or(|c| c.run != run) {
                                    return;
                                }
                                for event in batch {
                                    this.agent_event(id, event, cx);
                                }
                                // Rows of this turn may have grown or shrunk out of sight.
                                if let Some(chat) = this.chats.get(&id) {
                                    chat.rows.resized_from(chat.items.iter().rposition(|i| matches!(i, Item::User { .. })).unwrap_or(0));
                                }
                                cx.notify();
                            });
                            if alive.is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                Err(e) => {
                    chat.busy = None;
                    chat.waiting = None;
                    chat.compacting = false;
                    chat.items.push(Item::Notice { text: e, bad: true });
                    this.drain_queue(id, cx);
                }
            }
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if (text.is_empty() && self.attached.is_empty()) || !self.files_ready() || self.project.is_none() {
            return;
        }
        self.speech.update(cx, |s, cx| s.cancel(cx));
        self.dictated_from = None;
        self.composer.update(cx, |c, cx| c.set_value("", window, cx));
        let files = self.take_files();
        if let Err((text, files)) = self.submit(text, files, cx) {
            self.return_files(files);
            self.composer.update(cx, |c, cx| c.set_value(text, window, cx));
        }
    }

    fn agent_event(&mut self, id: i64, event: AgentEvent, cx: &mut Context<Self>) {
        let mut save = false;
        let mut reload = false;
        let mut failure = None;
        let mut picture = None;
        let mut over = false;
        let mut finished = false;
        let mut motion = false;
        let Some(chat) = self.chats.get_mut(&id) else { return };
        chat.used = Instant::now();
        match event {
            AgentEvent::Ready { account, billing, models, .. } => {
                // Models can change while a chat is open (OpenCode refreshes them live), so the
                // provider state follows every readiness announcement, not only the first.
                if let Some(state) = self.providers.get_mut(&chat.session.provider) {
                    state.account = account;
                    state.billing = billing;
                    if !models.is_empty() {
                        state.models = models;
                    }
                }
                motion = true;
                if let (Some(agent), Some(turn)) = (&chat.agent, chat.waiting.take()) {
                    agent.turn(turn);
                }
            }
            AgentEvent::SessionCreated { native_id } | AgentEvent::SessionResumed { native_id } => {
                chat.session.native_id = Some(native_id);
                save = true;
            }
            AgentEvent::TurnStarted { .. } | AgentEvent::ReasoningDelta { .. } => {}
            AgentEvent::MessageDelta { item_id, text } => match chat.items.iter_mut().rev().find(|i| matches!(i, Item::Assistant { id, .. } if *id == item_id)) {
                Some(Item::Assistant { text: old, .. }) => old.push_str(&text),
                _ => chat.items.push(Item::Assistant { id: item_id, text }),
            },
            AgentEvent::MessageFinal { item_id, text } => match chat.items.iter_mut().rev().find(|i| matches!(i, Item::Assistant { id, .. } if *id == item_id)) {
                Some(Item::Assistant { text: old, .. }) => *old = text,
                _ if text.trim().is_empty() => {}
                _ => chat.items.push(Item::Assistant { id: item_id, text }),
            },
            AgentEvent::ToolStarted { item_id, name, detail } => {
                let known = chat.items.iter().any(|i| matches!(i, Item::Tool { id, .. } if *id == item_id));
                if !known {
                    chat.tool_clock.insert(item_id.clone(), Instant::now());
                    chat.items.push(Item::Tool { id: item_id, name, detail, output: String::new(), ok: None, ms: 0 });
                }
            }
            AgentEvent::ToolFinished { item_id, ok, output } => {
                let took = chat.tool_clock.remove(&item_id).map_or(0, |t| t.elapsed().as_millis() as u64);
                let mut draft = None;
                if let Some(Item::Tool { name, detail, output: old, ok: state, ms, .. }) = chat.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id, .. } if *id == item_id)) {
                    (*state, *ms) = (Some(ok), took);
                    *old = output.chars().take(12_000).collect();
                    if ok && (name.contains("submit_screen") || name.contains("edit_screen")) {
                        // The tool answers: Draft "<id>" saved for review.
                        draft = output.split('"').nth(1).map(String::from);
                    }
                    if detail.len() > 4000 {
                        *detail = detail.chars().take(4000).collect();
                    }
                }
                if let Some(screen) = draft {
                    chat.items.retain(|i| !matches!(i, Item::Draft { screen: s } if *s == screen));
                    chat.items.push(Item::Draft { screen });
                    reload = true;
                }
                save = true;
            }
            AgentEvent::ImageStarted { item_id } => {
                if !chat.items.iter().any(|i| matches!(i, Item::Picture { id, .. } if *id == item_id)) {
                    chat.items.push(Item::Picture { id: item_id, prompt: String::new(), asset: None, error: None });
                }
            }
            AgentEvent::ImageFinished { item_id, prompt, path, data, failure } => picture = Some((item_id, prompt, path, data, failure)),
            AgentEvent::PlanUpdated { steps } => {
                let last_user = chat.items.iter().rposition(|i| matches!(i, Item::User { .. })).unwrap_or(0);
                match chat.items[last_user..].iter_mut().find(|i| matches!(i, Item::Plan { .. })) {
                    Some(Item::Plan { steps: old }) => *old = steps,
                    _ => chat.items.push(Item::Plan { steps }),
                }
            }
            AgentEvent::PermissionRequested { request_id, title, detail, session_scope } => {
                chat.items.push(Item::Gate { id: request_id, title, detail, session: session_scope, answer: None });
            }
            AgentEvent::PermissionDecided { request_id, decision } => {
                let word = match decision {
                    Decision::AllowOnce => "Allowed once",
                    Decision::AllowSession => "Allowed for this session",
                    Decision::Deny => "Denied",
                };
                if let Some(Item::Gate { answer, .. }) = chat.items.iter_mut().find(|i| matches!(i, Item::Gate { id, .. } if *id == request_id)) {
                    *answer = Some(word.into());
                }
            }
            AgentEvent::UsageObserved { usage } => chat.usage = Some(usage),
            AgentEvent::Compacting { .. } => chat.compacting = true,
            AgentEvent::Compacted { auto, before, after } => {
                chat.compacting = false;
                // The summary may have lost which skills are on, so the next message says it again.
                chat.told = None;
                if let Some(usage) = &mut chat.usage {
                    usage.context_tokens = 0;
                }
                chat.items.push(Item::Compact { auto, before, after, summary: String::new() });
                save = true;
            }
            AgentEvent::CompactSummary { text } => {
                if let Some(Item::Compact { summary, .. }) = chat.items.iter_mut().rev().find(|i| matches!(i, Item::Compact { .. })) {
                    *summary = text;
                }
                save = true;
            }
            AgentEvent::CompactFailed { message } => {
                chat.compacting = false;
                if !message.is_empty() {
                    chat.items.push(Item::Notice { text: message, bad: false });
                }
            }
            AgentEvent::TurnCompleted { .. } => {
                let seconds = chat.busy.take().map_or(0, |t| t.elapsed().as_secs());
                // A /compact ends with its own line; a queued follow-up starts right after, so
                // the finished row would land between it and its answer.
                let asked = chat.items.iter().rev().find_map(|i| if let Item::User { text, .. } = i { Some(super::compact::command(text).is_some()) } else { None }).unwrap_or(false);
                if !asked && chat.queued.is_empty() {
                    chat.items.push(Item::Done { seconds, tokens: chat.usage.as_ref().map_or(0, |u| u.context_tokens) });
                }
                chat.compacting = false;
                (save, reload, over, finished) = (true, true, true, true);
            }
            AgentEvent::TurnInterrupted { .. } => {
                (chat.busy, chat.compacting) = (None, false);
                chat.items.push(Item::Notice { text: "Stopped".into(), bad: false });
                (save, over) = (true, true);
            }
            AgentEvent::TurnFailed { message, .. } => failure = Some(message),
            AgentEvent::Notice { message } => chat.items.push(Item::Notice { text: message, bad: false }),
            AgentEvent::Unknown { .. } => {}
            AgentEvent::Disconnected { reason } => {
                chat.agent = None;
                chat.started_with = None;
                if chat.busy.is_some() {
                    failure = Some(reason);
                }
            }
        }
        if let Some(text) = failure {
            (chat.busy, chat.compacting) = (None, false);
            chat.waiting = None;
            for item in &mut chat.items {
                match item {
                    Item::Gate { answer, .. } if answer.is_none() => *answer = Some("Expired".into()),
                    Item::Tool { ok, .. } if ok.is_none() => *ok = Some(false),
                    _ => {}
                }
            }
            chat.items.push(Item::Notice { text, bad: true });
            (save, over) = (true, true);
        }
        if let Some((item, prompt, path, data, failure)) = picture {
            self.picture_finished(id, item, prompt, path, data, failure, cx);
        }
        if over {
            self.settle(id);
            self.drain_queue(id, cx);
        }
        if save {
            self.save_chat(id);
        }
        if reload {
            self.reload_design(cx);
        }
        if finished {
            self.queue_drafts(id, cx);
        }
        if motion {
            self.sync_motion();
        }
    }

    /// Sends the next message the user typed while the agent was working, once it is free.
    fn drain_queue(&mut self, id: i64, cx: &mut Context<Self>) {
        let next = match self.chats.get_mut(&id) {
            Some(chat) if chat.busy.is_none() => chat.queued.pop_front(),
            _ => None,
        };
        let Some((text, files)) = next else { return };
        if let Err((text, files)) = self.begin_turn(id, text, files, true, cx) {
            if let Some(chat) = self.chats.get_mut(&id) {
                chat.queued.push_front((text, files));
            }
        }
    }

    fn answer(&mut self, request: &str, decision: Decision, cx: &mut Context<Self>) {
        if let Some(agent) = self.active.and_then(|id| self.chats.get(&id)).and_then(|c| c.agent.as_ref()) {
            agent.decide(request, decision);
        }
        cx.notify();
    }

    pub fn chat_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let chat = self.active.and_then(|id| self.chats.get(&id));
        let blank = chat.is_none_or(|c| c.items.is_empty());
        let composer = self.composer_box(window, cx);
        if blank {
            let start = self.chat_start(composer, cx);
            return self.drop_zone(start, cx);
        }
        let rows = self.transcript(cx);
        let page = v_flex()
            .size_full()
            .child(
                div().id("transcript").flex_1().min_h_0().child(rows),
            )
            .child(div().w_full().max_w(px(820.0)).mx_auto().px(px(24.0)).pb(px(18.0)).child(composer))
            .into_any_element();
        self.drop_zone(page, cx)
    }

    fn chat_start(&mut self, composer: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let ideas = [
            ("gear-six", "Settings menu", "Design a compact settings menu with music, sound effects and camera shake toggles, plus open and close buttons."),
            ("storefront", "Item shop", "Design a shop screen with six products, clear prices and one highlighted offer."),
            ("magnifying-glass", "Review my UI", "Review the saved screens with the rovora tools and list concrete problems, worst first."),
        ];
        let name = self.project.as_ref().map(|p| p.name()).unwrap_or_default();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .child(enter("start-title", div().mb(px(22.0)).text_size(px(27.0)).font_weight(FontWeight::SEMIBOLD).text_color(text()).child(format!("What should we build in {name}?")), cx))
            .child(div().w_full().max_w(px(760.0)).child(composer))
            .child(h_flex().mt(px(16.0)).gap(px(8.0)).flex_wrap().justify_center().children(ideas.into_iter().map(|(i, title, prompt)| {
                button(title, Some(i), title, Kind::Plain, true, Box::new(cx.listener(move |this, _, window, cx| {
                    this.fill_composer(prompt, window, cx);
                })))
            })))
            .into_any_element()
    }

    fn transcript(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((id, chat)) = self.active.and_then(|id| Some((id, self.chats.get_mut(&id)?))) else { return div().into_any_element() };
        let state = chat.rows.sync(chat.items.len(), chat.busy.is_some() as usize + chat.queued.len());
        let last = state.item_count().saturating_sub(1);
        list(state, cx.processor(move |this: &mut Self, n: usize, window, cx| {
            let column = v_flex().w_full().max_w(px(820.0)).mx_auto().px(px(24.0)).pt(px(if n == 0 { 20.0 } else { 0.0 })).pb(px(if n == last { 28.0 } else { 14.0 }));
            div().w_full().child(column.children(this.chat_row(id, n, window, cx))).into_any_element()
        }))
        .size_full()
        .into_any_element()
    }

    /// Row `n` of a chat: its items, then what its agent is doing, then messages waiting their turn.
    fn chat_row(&self, id: i64, n: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.chats.get(&id)?;
        if let Some(item) = chat.items.get(n) {
            let key = SharedString::from(format!("row-{id}-{n}"));
            let row = match item {
                Item::User { text: t, files } => v_flex()
                    .w_full()
                    .items_end()
                    .gap(px(6.0))
                    .children(Some(skills::called(&self.skills, &self.enabled_skills, t)).filter(|c| !c.is_empty()).map(|called| {
                        h_flex().gap(px(6.0)).flex_wrap().justify_end().children(called.into_iter().map(|s| {
                            h_flex().gap(px(5.0)).text_size(px(12.0)).text_color(muted()).child(icon("puzzle-piece", 13.0, hex(self.accent(), 1.0))).child(format!("Using {}", s.name))
                        }))
                    }))
                    .when(!files.is_empty(), |d| d.child(self.sent_files(&key, files, cx)))
                    .when(!t.is_empty(), |d| d.child(div().max_w(px(600.0)).px(px(15.0)).py(px(10.0)).rounded(px(18.0)).rounded_br(px(6.0)).bg(veil(0.09)).text_color(text()).text_size(px(14.0)).child(pick(format!("said-{key}"), t.clone())))),
                Item::Assistant { id: item, text: t } => div().w_full().text_size(px(14.0)).line_height(px(22.0)).text_color(text()).flex().flex_col().gap(px(14.0)).children(rows::pieces(t).into_iter().enumerate().map(|(i, part)| TextView::markdown(SharedString::from(format!("md-{id}-{item}-{i}")), t[part].to_string()).selectable(true))),
                Item::Tool { id: call, name, detail, output, ok, ms } => self.call_chip(call, name, detail, output, *ok, *ms, cx),
                Item::Gate { id: request, title, detail, session, answer } => self.gate(request, title, detail, *session, answer.as_deref(), cx),
                Item::Plan { steps } => card().p(px(12.0)).gap(px(8.0)).child(label("Plan")).children(steps.iter().enumerate().map(|(i, (step, done))| check_row(format!("{key}-{i}"), step, *done, self.accent()))),
                Item::Draft { screen } => self.draft_card(screen, cx),
                Item::Picture { id: picture, asset, error, .. } => self.picture_view(picture, asset.as_deref(), error.as_deref(), cx),
                Item::Model { asset } => self.model_card(asset, cx),
                Item::Ask { request, state } => div().child(self.ask_card(request, state, cx)),
                Item::Notice { text: t, bad } if let Some(other) = self.other_provider(n, chat, t, *bad) => self.limit_card(&key, chat.session.provider, other, t, cx),
                Item::Notice { text: t, bad } => h_flex()
                    .items_start()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .text_color(if *bad { hex(BAD, 1.0) } else { muted() })
                    .child(lead(icon(if *bad { "warning-circle" } else { "info" }, 15.0, if *bad { hex(BAD, 1.0) } else { faint() })))
                    .child(div().min_w_0().child(pick(format!("note-{key}"), t.clone()))),
                Item::Switch { to, tokens, brief, .. } => self.switch_row(&key, to, *tokens, brief, cx),
                Item::Compact { auto, before, after, summary } => self.compact_row(&key, *auto, *before, *after, summary, cx),
                Item::Done { seconds, tokens } => h_flex().gap(px(6.0)).text_size(px(12.0)).text_color(faint()).child(icon("check-circle", 13.0, faint())).child(format!(
                    "Finished in {}{}",
                    if *seconds >= 60 { format!("{}m {:02}s", seconds / 60, seconds % 60) } else { format!("{seconds}s") },
                    if *tokens > 0 { format!(" · {:.1}k tokens in context", *tokens as f64 / 1000.0) } else { String::new() }
                )),
            };
            return Some(chat.rows.enter(n, row, window, cx).into_any_element());
        }
        let after = n - chat.items.len();
        if let Some(started) = chat.busy.filter(|_| after == 0) {
            let waiting = chat.items.iter().any(|i| matches!(i, Item::Gate { answer: None, .. } | Item::Ask { state: AskState::Waiting, .. }));
            let seconds = started.elapsed().as_secs();
            let tasking = chat.tasking();
            let drawing = chat.items.iter().any(|i| matches!(i, Item::Picture { asset: None, error: None, .. }));
            return Some(
                h_flex()
                    .gap(px(9.0))
                    .text_size(px(13.0))
                    .text_color(muted())
                    .child(if waiting { icon("shield-check", 16.0, hex(WARN, 1.0)).into_any_element() } else if tasking { blocks("tasking", hex(self.accent(), 1.0), cx) } else { lattice("thinking", hex(self.accent(), 1.0), cx) })
                    .child(if waiting { "Waiting for your decision" } else if chat.agent.is_none() { "Starting" } else if chat.compacting { "Compacting the conversation" } else if drawing { "Drawing" } else if tasking { "Working" } else { "Thinking" })
                    .child(div().text_color(faint()).child(format!("{seconds}s")))
                    .into_any_element(),
            );
        }
        // Follow-ups typed while the agent works wait below the active turn until it settles.
        let n = after - chat.busy.is_some() as usize;
        chat.queued.get(n).map(|(text, files)| {
            let key = format!("queued-{id}-{n}");

                v_flex()
                    .w_full()
                    .items_end()
                    .gap(px(4.0))
                    .when(!files.is_empty(), |d| d.child(self.sent_files(&key, files, cx)))
                    .when(!text.is_empty(), |d| {
                        d.child(
                            div()
                                .max_w(px(600.0))
                                .px(px(15.0))
                                .py(px(10.0))
                                .rounded(px(18.0))
                                .rounded_br(px(6.0))
                                .border_1()
                                .border_color(veil(0.10))
                                .bg(veil(0.03))
                                .text_color(muted())
                                .text_size(px(14.0))
                                .child(pick(format!("said-{key}"), text.clone())),
                        )
                    })
                    .child(h_flex().gap(px(5.0)).text_size(px(11.5)).text_color(faint()).child(icon("clock", 12.0, faint())).child("Queued, sends when this turn finishes"))
                    .into_any_element()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn call_chip(&self, call: &str, name: &str, detail: &str, output: &str, ok: Option<bool>, ms: u64, cx: &mut Context<Self>) -> Div {
        let open = self.open_tools.contains(call);
        let (group, tool) = name.split_once(" · ").unwrap_or(("", name));
        let glyph = match group {
            "rovora" => "sparkle",
            "" if name.contains("command") || name.to_lowercase().contains("bash") => "terminal-window",
            "" => "file-code",
            _ => "plugs-connected",
        };
        let brief: String = detail.replace(['\n', '\r'], " ").chars().take(90).collect();
        let took = if ms >= 1000 { format!("{:.1}s", ms as f64 / 1000.0) } else { format!("{ms}ms") };
        let toggle = call.to_string();
        v_flex()
            .w_full()
            .child(
                h_flex()
                    .id(SharedString::from(format!("call-{call}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{name} details")))
                    .max_w_full()
                    .self_start()
                    .h(px(30.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .rounded(px(10.0))
                    .bg(veil(0.045))
                    .border_1()
                    .border_color(line())
                    .cursor_pointer()
                    .hover(|s| s.bg(veil(0.08)))
                    .text_size(px(12.5))
                    .child(match ok {
                        None => blocks(SharedString::from(format!("run-{call}")), muted(), cx),
                        Some(true) => icon(glyph, 14.0, muted()).into_any_element(),
                        Some(false) => icon("x-circle", 14.0, hex(BAD, 1.0)).into_any_element(),
                    })
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(text()).child(tool.replace('_', " ")))
                    .when(!brief.is_empty() && brief != "{}", |d| d.child(div().min_w_0().truncate().font_family(MONO).text_size(px(11.5)).text_color(faint()).child(brief)))
                    .when(ok.is_some(), |d| d.child(div().flex_none().text_color(faint()).child(took)))
                    .child(icon(if open { "caret-down" } else { "caret-right" }, 11.0, faint()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_tools.remove(&toggle) {
                            this.open_tools.insert(toggle.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                let body = if output.is_empty() { detail.to_string() } else if detail.is_empty() || detail == "{}" { output.to_string() } else { format!("{detail}\n\n{output}") };
                d.child(
                    div()
                        .id(SharedString::from(format!("out-{call}")))
                        .mt(px(6.0))
                        .p(px(12.0))
                        .max_h(px(300.0))
                        .overflow_y_scroll()
                        .rounded(px(12.0))
                        .bg(hex(0, 0.28))
                        .border_1()
                        .border_color(line())
                        .font_family(MONO)
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(muted())
                        .child(pick("body", body)),
                )
            })
    }

    fn gate(&self, request: &str, title: &str, detail: &str, session: bool, answer: Option<&str>, cx: &mut Context<Self>) -> Div {
        if let Some(answer) = answer {
            let good = answer.starts_with("Allowed");
            return h_flex()
                .gap(px(7.0))
                .text_size(px(12.5))
                .text_color(faint())
                .child(icon(if good { "shield-check" } else { "x-circle" }, 14.0, if good { hex(GOOD, 0.9) } else { faint() }))
                .child(div().min_w_0().truncate().child(format!("{answer}: {title}")));
        }
        let act = |decision: Decision| {
            let request = request.to_string();
            Box::new(cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| this.answer(&request, decision, cx)))
        };
        card()
            .border_color(hex(WARN, 0.35))
            .p(px(14.0))
            .gap(px(12.0))
            .child(
                h_flex()
                    .items_start()
                    .gap(px(12.0))
                    .child(h_flex().size(px(34.0)).flex_none().justify_center().rounded(px(10.0)).bg(hex(WARN, 0.14)).child(icon("shield-check", 18.0, hex(WARN, 1.0))))
                    .child(v_flex().min_w_0().gap(px(3.0)).child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.0)).child(title.to_string())).child(
                        div().id(SharedString::from(format!("gate-{request}"))).max_h(px(160.0)).overflow_y_scroll().font_family(MONO).text_size(px(12.0)).text_color(muted()).child(pick("detail", detail.to_string())),
                    )),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(button("deny", None, "Deny", Kind::Ghost, true, act(Decision::Deny)))
                    .when(session, |d| d.child(button("allow-session", None, "Allow this session", Kind::Plain, true, act(Decision::AllowSession))))
                    .child(button("allow-once", None, "Allow once", Kind::Primary, true, act(Decision::AllowOnce))),
            )
    }

    fn draft_card(&self, screen: &str, cx: &mut Context<Self>) -> Div {
        let draft = self.drafts.iter().find(|s| s.screen_id == screen);
        let spec = draft.or_else(|| self.screens.iter().find(|s| s.screen_id == screen));
        let Some(spec) = spec else { return h_flex().gap(px(8.0)).child(icon("frame-corners", 15.0, faint())).child(small(format!("The {screen} draft was discarded"))) };
        const PICTURE: f32 = 520.0;
        let id = screen.to_string();
        card()
            .w(px(PICTURE + 22.0))
            .child(div().p(px(10.0)).pb(px(0.0)).child(self.preview(format!("chat-{screen}"), spec, PICTURE, cx)))
            .child(
                h_flex()
                    .p(px(12.0))
                    .gap(px(10.0))
                    .child(icon("frame-corners", 17.0, muted()))
                    .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(spec.title.clone())).child(small(if draft.is_some() { "Draft · not in Studio yet" } else { "Saved to this project" })))
                    .child(button(SharedString::from(format!("open-{screen}")), None, "Open in Design", Kind::Primary, true, Box::new(cx.listener(move |this, _, _, cx| this.open_screen(&id, cx))))),
            )
    }

    fn composer_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.active.and_then(|id| self.chats.get(&id)).is_some_and(|c| c.busy.is_some());
        let queued = self.active.and_then(|id| self.chats.get(&id)).map_or(0, |c| c.queued.len());
        let focused = self.composer.focus_handle(cx).is_focused(window);
        // Text set by code raises no change event, so read it here.
        self.composer_text = self.composer.read(cx).value().to_string();
        // While the agent works, a non-empty box sends a follow-up instead of stopping: the
        // message waits in the queue and goes out as soon as the current turn settles.
        let can_send = (!self.composer_text.trim().is_empty() || !self.attached.is_empty()) && self.files_ready() && self.project.is_some();
        let provider = self.provider();
        let (model, index, stops) = (self.model().map(|m| m.name.clone()), self.effort_index(), self.model().map_or(0, |m| m.efforts.len()));
        let effort_name = self.model().and_then(|m| m.efforts.get(index)).map(|e| effort::title(e));
        let listening = self.dictated_from.is_some();
        let voice = self.speech.read(cx).is_available(cx);
        let usage = self.active.and_then(|id| self.chats.get(&id)).and_then(|c| c.usage.clone());
        let popover = self.popover;
        let cards = self.deck_cards();

        let p = &self.prefs;
        let auto = p.may_upload() || p.may_studio() || p.may_blender() || p.may_models();
        let access = match (self.prefs.can_edit, auto) {
            _ if self.prefs.auto_all => ("lightning", "Auto accept"),
            (true, false) => ("pencil-simple", "Can edit files"),
            (true, true) => ("pencil-simple", "Can edit files · Auto"),
            (false, false) => ("lock-simple", "Read only"),
            (false, true) => ("lock-simple", "Read only · Auto"),
        };
        let bar = h_flex()
            .px(px(8.0))
            .pb(px(8.0))
            .gap(px(4.0))
            .child(icon_button("add", "plus", "Add files and more", popover == Some(Popover::Add), self.toggle_popover(Popover::Add, cx)))
            .child(button("access", Some(access.0), access.1, Kind::Ghost, true, self.toggle_popover(Popover::Access, cx)))
            .child(div().flex_1())
            .when(queued > 0, |d| d.child(small(format!("{queued} queued")).flex_none()))
            .when_some(usage, |d, u| d.child(self.context_ring(&u, cx)))
            .child(
                h_flex()
                    .id("model")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Model and reasoning")
                    .h(px(30.0))
                    .px(px(10.0))
                    .gap(px(7.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .when(matches!(popover, Some(Popover::Models | Popover::ModelList)), |d| d.bg(veil(0.09)))
                    .hover(|s| s.bg(veil(0.09)))
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(text()).child(model.unwrap_or_else(|| provider.label().to_string())))
                    .when_some(effort_name, |d, e| d.child(effort::meter(index, stops, provider)).child(div().text_color(muted()).child(e)))
                    .child(icon("caret-down", 11.0, faint()))
                    .on_click(self.toggle_popover(Popover::Models, cx)),
            )
            .when(voice, |d| {
                d.when(listening, |d| d.child(div().w(px(70.0)).h(px(22.0)).child(SpeechWaveform::new(&self.speech)))).child(icon_button("voice", if listening { "stop" } else { "microphone" }, if listening { "Stop dictation" } else { "Dictate" }, listening, Box::new(cx.listener(|this, _, _, cx| {
                    if this.dictated_from.is_some() {
                        this.speech.update(cx, |s, cx| s.stop(cx));
                    } else {
                        this.dictated_from = Some(this.composer_text.clone());
                        this.speech.update(cx, |s, cx| s.start(cx));
                    }
                    cx.notify();
                }))))
            })
            .child({
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    // Stop stays reachable while a busy box holds a follow-up; otherwise the
                    // arrow queues the text and there would be no way to end the current turn.
                    .when(busy, |d| {
                        d.child(
                            h_flex()
                                .id("stop")
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Stop")
                                .size(px(32.0))
                                .ml(px(2.0))
                                .justify_center()
                                .rounded_full()
                                .bg(veil(0.08))
                                .cursor_pointer()
                                .hover(|s| s.bg(veil(0.16)))
                                .active(|s| s.opacity(0.8))
                                .child(icon("stop", 15.0, hex(0xF4F4F5, 1.0)))
                                .on_click(cx.listener(move |this, _, _, _| {
                                    if let Some(agent) = this.active.and_then(|id| this.chats.get(&id)).and_then(|c| c.agent.as_ref()) {
                                        agent.interrupt();
                                    }
                                })),
                        )
                    })
                    .child({
                        let on = can_send;
                        h_flex()
                            .id("send")
                            .test_support()
                            .role(Role::Button)
                            .aria_label(if busy { "Queue message" } else { "Send" })
                            .size(px(32.0))
                            .ml(if busy { px(0.0) } else { px(2.0) })
                            .justify_center()
                            .rounded_full()
                            .bg(if on { hex(0xF4F4F5, 1.0) } else { veil(0.08) })
                            .when(on, |d| d.cursor_pointer().hover(|s| s.bg(hex(0xFFFFFF, 1.0))).active(|s| s.opacity(0.8)))
                            .child(icon("arrow-up", 15.0, if on { hex(0x101012, 1.0) } else { faint() }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if can_send {
                                    this.send(window, cx);
                                }
                            }))
                    })
            });

        let studio = cx.entity();
        let paste = move |item: &ClipboardItem, _: &mut Window, cx: &mut App| studio.update(cx, |this, cx| this.paste_files(item, cx));
        div()
            .relative()
            .w_full()
            .when(!cards.is_empty(), |d| {
                d.key_context("Deck")
                    .on_action(cx.listener(|this, _: &super::DeckUp, _, cx| this.move_deck(-1, cx)))
                    .on_action(cx.listener(|this, _: &super::DeckDown, _, cx| this.move_deck(1, cx)))
                    .on_action(cx.listener(|this, _: &super::DeckPick, window, cx| {
                        if let Some(card) = this.deck_cards().get(this.deck).cloned() {
                            this.insert_card(card, window, cx);
                        }
                    }))
            })
            .child(
                v_flex()
                    .w_full()
                    .rounded(px(22.0))
                    .bg(hex(0x1C1C1F, 0.86))
                    .border_1()
                    .border_color(if focused { veil(0.20) } else { veil(0.09) })
                    .shadow(vec![BoxShadow { color: hex(0, 0.28), offset: point(px(0.), px(10.)), blur_radius: px(30.), spread_radius: px(-10.), inset: false }])
                    .children(self.switch_hint(cx))
                    .children(self.held_files(cx))
                    .child(div().px(px(10.0)).pt(px(10.0)).pb(px(4.0)).text_size(px(14.5)).child(Textarea::new(&self.composer).appearance(false).on_paste(paste)))
                    .child(bar),
            )
            .when(!cards.is_empty(), |d| d.child(self.deck_view(cards, window, cx)))
            .when(popover == Some(Popover::Models), |d| d.child(self.effort_menu(cx)))
            .when(popover == Some(Popover::ModelList), |d| d.child(self.model_menu(window, cx)))
            .when(popover == Some(Popover::Add), |d| d.child(self.add_menu(cx)))
            .when(popover == Some(Popover::Access), |d| d.child(self.access_menu(cx)))
            .when(popover == Some(Popover::Usage), |d| d.child(self.usage_menu(cx)))
            .into_any_element()
    }

    pub fn toggle_popover(&self, which: Popover, cx: &mut Context<Self>) -> Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static> {
        Box::new(cx.listener(move |this, _, _, cx| {
            let same = |p: Popover| p == which || (p == Popover::ModelList && which == Popover::Models);
            let just_closed = this.popover_closed.take().is_some_and(|(p, at)| same(p) && at.elapsed().as_millis() < 600);
            this.popover = if just_closed || this.popover.is_some_and(same) { None } else { Some(which) };
            if which == Popover::Models {
                this.sync_motion();
            }
            cx.notify();
        }))
    }

    /// A menu that opens upward from the composer and closes when clicking elsewhere.
    pub fn menu(&self, which: Popover, width: f32, right: f32, body: Div, cx: &mut Context<Self>) -> AnyElement {
        let menu = pop().absolute().bottom(relative(1.0)).mb(px(10.0)).w(px(width)).map(|d| if right >= 0.0 { d.right(px(right)) } else { d.left(px(0.0)) }).child(body).on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            if this.popover == Some(which) && !this.motion.dragging() {
                this.popover = None;
                this.popover_closed = Some((which, std::time::Instant::now()));
                cx.notify();
            }
        }));
        let id = SharedString::from(format!("menu-{which:?}"));
        if cx.reduce_motion() {
            return deferred(menu).with_priority(2).into_any_element();
        }
        deferred(menu.with_animation(id, Animation::new(std::time::Duration::from_millis(200)).with_easing(ease()), |el, t| el.opacity(t).mb(px(2.0 + 8.0 * t)))).with_priority(2).into_any_element()
    }

    /// The provider that can take over from a used-up plan, for the last row of the chat.
    fn other_provider(&self, row: usize, chat: &Chat, message: &str, bad: bool) -> Option<Provider> {
        if !bad || row + 1 != chat.items.len() || chat.busy.is_some() || !handoff::out_of_usage(message) {
            return None;
        }
        Provider::ALL.into_iter().find(|p| *p != chat.session.provider && self.providers.get(p).is_some_and(|s| s.ready(*p)))
    }

    /// A used-up plan, with the way to go on. Only shown while the other provider is signed in.
    fn limit_card(&self, key: &str, spent: Provider, other: Provider, message: &str, cx: &mut Context<Self>) -> Div {
        card()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .p(px(12.0))
            .child(h_flex().flex_none().size(px(36.0)).justify_center().rounded(px(10.0)).bg(veil(0.06)).child(icon("hourglass-medium", 17.0, muted())))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(text()).child(format!("{} is out of usage", spent.label())))
                    .child(div().text_size(px(12.5)).text_color(muted()).child(pick(format!("limit-{key}"), message.to_string()))),
            )
            .child(div().flex_none().child(button("carry-on", None, format!("Continue with {}", other.label()), Kind::Primary, true, Box::new(cx.listener(move |this, _, _, cx| this.carry_on(other, cx))))))
    }

    /// Says what the new model was given. Clicking shows the exact text.
    fn switch_row(&self, key: &str, to: &str, tokens: u64, brief: &str, cx: &mut Context<Self>) -> Div {
        let (open, toggle) = (self.open_tools.contains(key), key.to_string());
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(
                h_flex().w_full().gap(px(10.0)).child(div().flex_1().h(px(1.0)).bg(line())).child(
                    h_flex()
                        .id(SharedString::from(format!("switch-{key}")))
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Show the summary")
                        .gap(px(7.0))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(muted())
                        .hover(|s| s.text_color(text()))
                        .child(icon("swap", 13.0, hex(self.accent(), 1.0)))
                        .child(format!("{to} took over{}", saving(handoff::count(brief), tokens)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open_tools.remove(&toggle) {
                                this.open_tools.insert(toggle.clone());
                            }
                            cx.notify();
                        })),
                ).child(div().flex_1().h(px(1.0)).bg(line())),
            )
            .when(open, |d| {
                d.child(
                    div().id(SharedString::from(format!("summary-{key}"))).max_h(px(320.0)).overflow_y_scroll().p(px(12.0)).rounded(px(12.0)).bg(veil(0.045)).text_size(px(12.5)).text_color(muted())
                        .child(pick(format!("brief-{key}"), brief.trim().to_string())),
                )
            })
    }

    /// Shown above the message box while a different model is picked.
    fn switch_hint(&self, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.active?;
        let chat = self.chats.get(&id).filter(|c| c.busy.is_none())?;
        let same = chat.session.provider == self.provider();
        let step = self.next_move(id);
        if step.is_none() && !(chat.whole && same) {
            return None;
        }
        let words = match &step {
            Some(step) => {
                let brief = handoff::brief(&chat.items, step.since, &handoff::folder(id).join("contents.txt"));
                format!("{} continues{}", self.model().map_or(self.provider().label(), |m| &m.name), saving(handoff::count(&brief), step.tokens))
            }
            None => "The whole chat will be read again".into(),
        };
        let whole = step.is_none();
        Some(
            h_flex().px(px(14.0)).pt(px(10.0)).gap(px(8.0)).text_size(px(12.5)).text_color(muted()).child(icon("swap", 14.0, hex(self.accent(), 1.0))).child(div().min_w_0().flex_1().truncate().child(words)).when(same, |d| {
                d.child(
                    div().id("switch-whole").test_support().role(Role::Button).flex_none().cursor_pointer().text_color(faint()).hover(|s| s.text_color(text())).child(if whole { "Use a summary" } else { "Send everything" }).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(chat) = this.chats.get_mut(&id) {
                                chat.whole = !whole;
                            }
                            cx.notify();
                        },
                    )),
                )
            }),
        )
    }

    fn deck_view(&self, cards: Vec<Card>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let at = self.deck.min(cards.len() - 1);
        let blank = self.active.and_then(|id| self.chats.get(&id)).is_none_or(|c| c.items.is_empty());
        let height = f32::from(window.viewport_size().height);
        let room = (if blank { height / 2.0 - 90.0 } else { height - 200.0 }).clamp(150.0, 330.0);
        let body = v_flex().id("deck-list").p(px(6.0)).max_h(px(room)).overflow_y_scroll().track_scroll(&self.deck_scroll).children(cards.into_iter().enumerate().map(|(i, c)| {
            let pick = c.clone();
            h_flex()
                .id(("card", i))
                .flex_none()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .gap(px(10.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .when(i == at, |d| d.bg(veil(0.08)))
                .hover(|s| s.bg(veil(0.08)))
                .child(icon(c.icon, 16.0, muted()))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(c.title))
                .child(div().min_w_0().flex_1().truncate().text_size(px(12.5)).text_color(faint()).child(c.about))
                .on_click(cx.listener(move |this, _, window, cx| this.insert_card(pick.clone(), window, cx)))
        }));
        deferred(pop().absolute().bottom(relative(1.0)).left(px(0.0)).right(px(0.0)).mb(px(10.0)).child(body)).with_priority(2).into_any_element()
    }

    /// Small on purpose: the level, the model behind it, and one slim slider.
    fn effort_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = self.model() else { return self.menu(Popover::Models, 230.0, 0.0, v_flex().p(px(12.0)).child(small("No model is available yet")), cx) };
        let (index, stops) = (self.effort_index(), model.efforts.len());
        let to_list = h_flex()
            .id("pick-model")
            .test_support()
            .role(Role::Button)
            .aria_label("Choose a model")
            .justify_center()
            .gap(px(3.0))
            .px(px(7.0))
            .h(px(20.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .text_color(muted())
            .hover(|s| s.bg(veil(0.08)).text_color(text()))
            .child(model.name.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.popover = Some(Popover::ModelList);
                cx.notify();
            }));
        let mut body = v_flex().relative().items_center().px(px(11.0)).pt(px(9.0)).pb(px(11.0)).gap(px(1.0));
        if stops > 1 {
            let level = index as f32 / (stops - 1) as f32;
            let effort = model.efforts.get(index).cloned().unwrap_or_default();
            let default = model.default_effort.as_ref().and_then(|d| model.efforts.iter().position(|e| e == d));
            let (motion, studio) = (self.motion.clone(), cx.entity().downgrade());
            let pick = move |stop, cx: &mut App| {
                let _ = studio.update(cx, |this, cx| this.set_effort(stop, cx));
            };
            body = body
                .child(div().h(px(20.0)).child(effort::name(&effort, level, self.provider(), cx)))
                .child(to_list)
                .child(
                    div()
                        .id("effort")
                        .test_support()
                        .role(Role::Slider)
                        .aria_label("Reasoning effort")
                        .w_full()
                        .mt(px(9.0))
                        .cursor_pointer()
                        .child(effort::slider(stops, index, &self.motion, self.provider(), pick, cx))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            // A double click goes back to the model's default.
                            let stop = match default {
                                Some(stop) if e.click_count == 2 => {
                                    motion.release();
                                    stop
                                }
                                _ => motion.hold(e.position.x, stops),
                            };
                            this.set_effort(stop, cx);
                        })),
                );
        } else {
            body = body.child(to_list);
        }
        self.menu(Popover::Models, 230.0, 0.0, body, cx)
    }

    fn model_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let provider = self.provider();
        let chosen = self.model().map(|m| m.id.clone());
        // A new chat centres the composer, which leaves less space above it.
        let blank = self.active.and_then(|id| self.chats.get(&id)).is_none_or(|c| c.items.is_empty());
        let height = f32::from(window.viewport_size().height);
        let room = (if blank { height / 2.0 - 70.0 } else { height - 180.0 }).clamp(140.0, 300.0);
        let mut list = v_flex().id("models").p(px(5.0)).max_h(px(room)).overflow_y_scroll();
        for p in Provider::ALL {
            let Some(state) = self.providers.get(&p) else { continue };
            let ready = state.ready(p);
            list = list.child(
                h_flex().flex_none().h(px(24.0)).px(px(9.0)).justify_between().text_size(px(11.5)).text_color(faint()).child(p.label()).map(|d| {
                    if ready || state.checking {
                        d.child(div().max_w(px(120.0)).truncate().child(if state.checking { "Checking".to_string() } else { state.billing.clone() }))
                    } else {
                        d.child(div().id(SharedString::from(format!("setup-{}", p.key()))).cursor_pointer().text_color(hex(self.accent(), 1.0)).child("Set up").on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))))
                    }
                }),
            );
            for m in &state.models {
                let (id, on) = (m.id.clone(), p == provider && Some(&m.id) == chosen.as_ref());
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("m-{}-{}", p.key(), m.id)))
                        .test_support()
                        .role(Role::MenuItem)
                        .aria_label(SharedString::from(m.name.clone()))
                        .flex_none()
                        .h(px(27.0))
                        .px(px(9.0))
                        .gap(px(8.0))
                        .rounded(px(7.0))
                        .text_size(px(13.0))
                        .map(|d| {
                            if ready {
                                d.cursor_pointer().hover(|s| s.bg(veil(0.08))).on_click(cx.listener(move |this, _, _, cx| {
                                    this.pick_model(p, id.clone(), cx);
                                    this.sync_motion();
                                    this.popover = Some(Popover::Models);
                                    cx.notify();
                                }))
                            } else {
                                d.opacity(0.4)
                            }
                        })
                        .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
                        .when(on, |d| d.child(icon("check", 12.0, hex(self.accent(), 1.0)))),
                );
            }
        }
        self.menu(Popover::ModelList, 230.0, 0.0, v_flex().child(list), cx)
    }

    fn access_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = |edit: bool, glyph: &'static str, title: &'static str, about: &'static str| {
            let on = !self.prefs.auto_all && self.prefs.can_edit == edit;
            h_flex()
                .id(title)
                .items_start()
                .p(px(10.0))
                .gap(px(10.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(veil(0.08)))
                .child(lead(icon(glyph, 16.0, muted())))
                .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(title)).child(small(about)))
                .when(on, |d| d.child(lead(icon("check", 13.0, hex(self.accent(), 1.0)))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.prefs.can_edit, this.prefs.auto_all) = (edit, false);
                    this.save_prefs();
                    this.popover = None;
                    cx.notify();
                }))
        };
        let accent = self.accent();
        let auto = |id: &'static str, glyph: &'static str, title: &'static str, about: &'static str, on: bool, click: Box<super::theme::Click>| {
            h_flex()
                .id(id)
                .items_start()
                .p(px(10.0))
                .gap(px(10.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(veil(0.08)))
                .child(lead(icon(glyph, 16.0, muted())))
                .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(title)).child(small(about)))
                .child(switch(SharedString::from(format!("{id}-switch")), on, accent, Box::new(|_, _, _| {})))
                .on_click(click)
        };
        let body = v_flex()
            .p(px(6.0))
            .child(row(false, "lock-simple", "Read only", "Proposes drafts. Asks before anything else."))
            .child(row(true, "pencil-simple", "Can edit files", "May change files in this project folder."))
            .child(auto("auto-all-row", "lightning", "Auto accept everything", "Never asks. Commands, scripts, files, uploads and Studio changes all go ahead.", self.prefs.auto_all, Box::new(cx.listener(|this, _, _, cx| this.set_auto_all(!this.prefs.auto_all, cx)))));
        // One line for the single switches, which would make this menu taller than the window.
        let p = &self.prefs;
        let some: Vec<&str> = [(p.auto_upload, "pictures"), (p.auto_studio, "screens"), (p.auto_blender, "Blender"), (p.auto_models, "3D models")].into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect();
        let about = if some.is_empty() || p.auto_all { "Choose single things to auto accept".to_string() } else { format!("Auto accepts {}", some.join(", ")) };
        let body = body.child(div().h(px(1.0)).mx(px(10.0)).my(px(6.0)).bg(line())).child(
            h_flex()
                .id("auto-more")
                .test_support()
                .role(Role::Button)
                .aria_label("More in Settings")
                .p(px(10.0))
                .gap(px(10.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .hover(|s| s.bg(veil(0.08)))
                .child(icon("gear-six", 16.0, muted()))
                .child(div().flex_1().child(small(about)))
                .child(icon("caret-right", 11.0, faint()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.popover = None;
                    this.go(Page::Settings, cx);
                })),
        );
        self.menu(Popover::Access, 380.0, -1.0, body, cx)
    }

    fn context_ring(&self, usage: &rovora_contracts::Usage, cx: &mut Context<Self>) -> AnyElement {
        // Not measured yet since the conversation was compacted.
        let fresh = usage.context_tokens == 0;
        let share = usage.context_window.filter(|w| *w > 0).map(|w| (usage.context_tokens as f32 / w as f32).clamp(0.0, 1.0));
        let tint = match share {
            Some(s) if s > 0.85 => BAD,
            Some(s) if s > 0.65 => WARN,
            _ => MUTED,
        };
        h_flex()
            .id("usage")
            .test_support()
            .role(Role::Button)
            .aria_label("Context use")
            .h(px(30.0))
            .px(px(8.0))
            .gap(px(6.0))
            .rounded(px(9.0))
            .cursor_pointer()
            .hover(|s| s.bg(veil(0.09)))
            .text_size(px(12.0))
            .text_color(muted())
            .child(ring(share.unwrap_or(0.0), tint))
            .child(if fresh { "–".into() } else { share.map_or_else(|| format!("{:.0}k", usage.context_tokens as f32 / 1000.0), |s| if s < 0.01 { "<1%".into() } else { format!("{:.0}%", s * 100.0) }) })
            .on_click(self.toggle_popover(Popover::Usage, cx))
            .into_any_element()
    }

    fn usage_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(u) = self.active.and_then(|id| self.chats.get(&id)).and_then(|c| c.usage.clone()) else { return div().into_any_element() };
        let idle = self.active.and_then(|id| self.chats.get(&id)).is_some_and(|c| c.busy.is_none());
        let k = |n: u64| if n >= 1000 { format!("{:.1}k", n as f64 / 1000.0) } else { n.to_string() };
        let row = |name: &'static str, value: String| h_flex().justify_between().text_size(px(13.0)).child(div().text_color(muted()).child(name)).child(div().font_family(MONO).text_size(px(12.0)).child(value));
        let body = v_flex()
            .p(px(16.0))
            .gap(px(8.0))
            .child(label("Context"))
            .child(row("In context now", if u.context_tokens == 0 { "after the next reply".into() } else { u.context_window.map_or_else(|| k(u.context_tokens), |w| format!("{} of {}", k(u.context_tokens), super::compact::size(w))) }))
            .child(div().h(px(1.0)).bg(line()))
            .child(label("This session, as reported by the provider"))
            .child(row("Input", k(u.total_input)))
            .child(row("From cache", k(u.total_cached)))
            .child(row("Output", k(u.total_output)))
            .child(row("Reasoning", k(u.total_reasoning)))
            .when_some(u.reported_cost_usd, |d, c| d.child(row("Reported cost", format!("${c:.4}"))))
            .child(div().h(px(1.0)).bg(line()))
            .child(small(super::compact::about(self.prefs.compacting())))
            .child(button("compact-now", Some("stack"), "Compact now", Kind::Plain, idle, Box::new(cx.listener(|this, _, _, cx| {
                this.compact(String::new(), "/compact", cx);
            }))));
        self.menu(Popover::Usage, 300.0, 150.0, body, cx)
    }
}

/// A done/not-done row whose box fills and whose text is struck through when finished.
fn check_row(id: String, step: &str, done: bool, accent: u32) -> Div {
    h_flex()
        .items_start()
        .gap(px(9.0))
        .text_size(px(13.5))
        .child(lead(
            div().size(px(16.0)).flex_none().rounded(px(5.0)).border_1().border_color(if done { hex(accent, 1.0) } else { veil(0.25) }).flex().items_center().justify_center().child(
                div().rounded(px(4.0)).flex().items_center().justify_center().bg(hex(accent, 1.0)).overflow_hidden().child(icon("check", 10.0, hex(0x101012, 1.0))).with_spring(
                    SharedString::from(id),
                    SpringAnimation::new(SpringConfig::new(500.0, 22.0, 1.0)).to(if done { 1.0 } else { 0.0 }),
                    |el, v: f32| el.size(px((16.0 * v).clamp(0.0, 18.0))),
                ),
            ),
        ))
        .child(div().min_w_0().when(done, |d| d.line_through().text_color(faint())).child(step.to_string()))
}

pub fn ring(share: f32, tint: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, window, _| {
        let (center, r) = (b.center(), 5.5f32);
        let arc = |to: f32| {
            let mut p = PathBuilder::stroke(px(2.4));
            let steps = 40;
            for i in 0..=steps {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * to * i as f32 / steps as f32;
                let at = center + point(px(a.cos() * r), px(a.sin() * r));
                if i == 0 { p.move_to(at) } else { p.line_to(at) }
            }
            p.build()
        };
        if let Ok(path) = arc(1.0) {
            window.paint_path(path, veil(0.15));
        }
        if share > 0.0
            && let Ok(path) = arc(share.max(0.03))
        {
            window.paint_path(path, hex(tint, 1.0));
        }
    })
    .size(px(15.0))
    .flex_none()
}
