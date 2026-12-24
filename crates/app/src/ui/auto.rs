//! Hands-free mode: uploads, Studio changes and Blender scripts the person chose not to be asked about.
//!
//! The choices are separate and all start off. Anything that needs a decision, such as an
//! edit made in both places, still stops and asks.

use std::collections::BTreeSet;

use rovora_assets::Category;
use rovora_contracts::StudioTarget;
use rovora_project::requests::{Ask, Request};

use super::{cloud::AskState, *};

/// A finished draft on its way to Studio.
struct Queued {
    chat: i64,
    screen: String,
    /// The place that was chosen when the turn ended. It goes nowhere else.
    target: StudioTarget,
    /// Its missing pictures were already sent for upload once.
    asked: bool,
}

#[derive(Default)]
pub struct Auto {
    queue: Vec<Queued>,
    /// Requests that were already tried once. A failed one waits for the person.
    tried: BTreeSet<String>,
    /// Chats whose Blender scripts run without a question, until RoVora closes.
    pub blender: BTreeSet<i64>,
}

impl Prefs {
    pub fn may_upload(&self) -> bool {
        self.auto_all || self.auto_upload
    }

    pub fn may_studio(&self) -> bool {
        self.auto_all || self.auto_studio
    }

    pub fn may_blender(&self) -> bool {
        self.auto_all || self.auto_blender
    }

    pub fn may_models(&self) -> bool {
        self.auto_all || self.auto_models
    }

    /// Turns "everything" into its parts, so that switching one of them off leaves the others on.
    pub fn split_all(&mut self) {
        if std::mem::take(&mut self.auto_all) {
            (self.can_edit, self.auto_upload, self.auto_studio, self.auto_blender, self.auto_models) = (true, true, true, true, true);
        }
    }
}

impl Studio {
    /// Whether the person chose not to be asked about this kind of request.
    fn allowed(&self, request: &Request) -> bool {
        let model = |id: &String| self.library.as_ref().and_then(|l| l.assets.get(id)).map(|a| matches!(a.category, Category::Model | Category::Package | Category::Animation));
        match request.ask {
            // Pictures, sounds and videos share a switch, models and their animations another.
            // They have a switch each, and a mixed request needs both.
            Ask::Upload => self.key_stored() && !request.assets.is_empty() && request.assets.iter().all(|id| match model(id) {
                Some(true) => self.prefs.may_models(),
                Some(false) => self.prefs.may_upload(),
                None => false,
            }),
            Ask::Insert => self.target.is_some() && request.assets.iter().all(|id| match model(id) {
                Some(true) => self.prefs.may_models(),
                Some(false) => self.prefs.may_studio(),
                None => false,
            }),
            Ask::Blender => self.prefs.may_blender() || self.chats.iter().any(|(id, c)| self.auto.blender.contains(id) && c.items.iter().any(|i| matches!(i, Item::Ask { request: r, .. } if r.id == request.id))),
        }
    }

    /// True while a request is being handled without the person, so no card has to be shown over the page.
    pub fn hands_off(&self, request: &Request, state: &AskState) -> bool {
        self.allowed(request) && (*state == AskState::Working || (*state == AskState::Waiting && !self.auto.tried.contains(&request.id)))
    }

    /// Says yes to the agents' own permission prompts. Each one stays in the chat with its answer.
    /// Saying it twice does no harm: an agent ignores answers to prompts it no longer has.
    fn answer_gates(&self) {
        for chat in self.chats.values().filter(|c| c.busy.is_some()) {
            for item in &chat.items {
                if let Item::Gate { id, answer: None, .. } = item
                    && let Some(agent) = &chat.agent
                {
                    agent.decide(id, rovora_contracts::Decision::AllowOnce);
                }
            }
        }
    }

    pub fn auto_tick(&mut self, cx: &mut Context<Self>) {
        if self.prefs.auto_all {
            self.answer_gates();
        }
        let ready = |r: &Request| match r.ask {
            Ask::Upload => !self.uploading(),
            Ask::Insert => !self.studio_busy(),
            Ask::Blender => !self.modelling(),
        };
        let next = self.asks().find(|(r, s)| **s == AskState::Waiting && ready(r) && self.hands_off(r, s)).map(|(r, _)| r.clone());
        if let Some(request) = next {
            self.auto.tried.insert(request.id.clone());
            self.approve(request, cx);
        }
        if !self.prefs.may_studio() {
            self.auto.queue.clear();
        }
        if !self.auto.queue.is_empty() && !self.studio_busy() && self.design.pending.is_none() {
            self.next_screen(cx);
        }
    }

    /// Lines up the drafts of the turn that just ended well. Waiting for the end means a draft the
    /// agent is still correcting is written once, not at every step.
    pub fn queue_drafts(&mut self, chat: i64, cx: &mut Context<Self>) {
        let Some(c) = self.chats.get(&chat).filter(|_| self.prefs.may_studio()) else { return };
        let from = c.items.iter().rposition(|i| matches!(i, Item::User { .. })).unwrap_or(0);
        let screens: Vec<String> = c.items[from..].iter().filter_map(|i| if let Item::Draft { screen } = i { Some(screen.clone()) } else { None }).collect();
        if screens.is_empty() {
            return;
        }
        let Some(target) = self.target.clone() else {
            return self.say(chat, "Not added to Studio, because no Studio place is chosen. Choose one, then use Add to Studio in the Design tab.", true, cx);
        };
        self.auto.queue.retain(|q| !screens.contains(&q.screen));
        self.auto.queue.extend(screens.into_iter().map(|screen| Queued { chat, screen, target: target.clone(), asked: false }));
    }

    fn next_screen(&mut self, cx: &mut Context<Self>) {
        // One that waits for its pictures must not hold up the others.
        for at in 0..self.auto.queue.len() {
            let q = &self.auto.queue[at];
            let (chat, screen, asked) = (q.chat, q.screen.clone(), q.asked);
            let Some(spec) = self.drafts.iter().find(|s| s.screen_id == screen).cloned() else {
                // Saved or discarded by hand in the meantime.
                self.auto.queue.remove(at);
                return;
            };
            if self.target.as_ref() != Some(&q.target) {
                self.auto.queue.remove(at);
                return self.say(chat, format!("{} was not added, because the chosen Studio place changed.", spec.title), true, cx);
            }
            if self.design.edited(&screen) {
                self.auto.queue.remove(at);
                return self.say(chat, format!("{} was not added, because it has unsaved edits in the Design tab.", spec.title), true, cx);
            }
            let blank = self.missing_pictures(&spec);
            if !blank.is_empty() {
                if self.asks().any(|(r, s)| s.open() && r.ask == Ask::Upload && r.assets.iter().any(|a| blank.contains(a))) {
                    continue;
                }
                if !asked && self.prefs.may_upload() && self.key_stored() {
                    self.auto.queue[at].asked = true;
                    return self.ask_for(Ask::Upload, blank, cx);
                }
                self.auto.queue.remove(at);
                let n = blank.len();
                return self.say(chat, format!("{} was not added to Studio, because {} not on Roblox yet. Upload {} and use Add to Studio in the Design tab.", spec.title, if n == 1 { "1 of its pictures is".into() } else { format!("{n} of its pictures are") }, if n == 1 { "it" } else { "them" }), true, cx);
            }
            self.auto.queue.remove(at);
            return self.add_draft(chat, spec, cx);
        }
    }

    /// A line in the chat, kept with it, plus a toast when that chat is not on screen.
    pub fn say(&mut self, chat: i64, text: impl Into<String>, bad: bool, cx: &mut Context<Self>) {
        let text = text.into();
        if let Some(c) = self.chats.get_mut(&chat) {
            c.items.push(Item::Notice { text: text.clone(), bad });
            self.save_chat(chat);
            self.chat_scroll.scroll_to_bottom();
        }
        if self.active != Some(chat) || self.page != Page::Chat {
            self.toast(text, bad, cx);
        }
        cx.notify();
    }

    pub fn set_auto_all(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.auto_all = on;
        self.save_prefs();
        self.popover = None;
        cx.notify();
    }

    pub fn set_auto_upload(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.split_all();
        self.prefs.auto_upload = on;
        self.save_prefs();
        if on && !self.key_stored() {
            self.popover = None;
            self.open_key_sheet(cx);
        }
        cx.notify();
    }

    pub fn set_auto_studio(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.split_all();
        self.prefs.auto_studio = on;
        self.save_prefs();
        cx.notify();
    }

    pub fn set_auto_blender(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.split_all();
        self.prefs.auto_blender = on;
        self.save_prefs();
        cx.notify();
    }

    pub fn set_auto_models(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.split_all();
        self.prefs.auto_models = on;
        self.save_prefs();
        if on && !self.key_stored() {
            self.popover = None;
            self.open_key_sheet(cx);
        }
        cx.notify();
    }

    pub fn forget_queue(&mut self) {
        self.auto = Auto::default();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_is_automatic_until_someone_chooses_it() {
        // Settings saved by an earlier version know none of the choices.
        let old: super::Prefs = serde_json::from_str(r#"{"can_edit":true}"#).unwrap();
        assert!(old.can_edit && !old.auto_upload && !old.auto_studio && !old.auto_blender && !old.auto_models && !old.auto_all);
    }

    #[test]
    fn everything_covers_each_part_and_can_be_split() {
        let mut p: super::Prefs = serde_json::from_str(r#"{"auto_all":true}"#).unwrap();
        assert!(p.may_upload() && p.may_studio() && p.may_blender() && p.may_models());
        p.split_all();
        p.auto_blender = false;
        assert!(p.can_edit && p.may_upload() && p.may_studio() && !p.may_blender() && p.may_models() && !p.auto_all);
    }
}
