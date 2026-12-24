//! Shortening long conversations: `/compact`, `/autocompact` and the line both leave in the chat.
//!
//! The provider writes the summary itself and goes on with it. The chat on screen keeps every message.

use gpui::prelude::FluentBuilder as _;
use rovora_agents::{AutoCompact, Turn};
use rovora_contracts::Provider;

use super::*;
use crate::ui::theme::*;

/// The smallest size Claude Code accepts.
const LEAST: u64 = 100_000;

/// What Settings offers besides a custom size. The first leaves it to the provider.
pub const SIZES: [Option<u64>; 4] = [None, Some(100_000), Some(200_000), Some(400_000)];

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Shorten now. The text says what the summary should keep.
    Now(String),
    /// Show the automatic setting.
    Show,
    Auto(AutoCompact),
    Wrong(String),
}

/// `200k`, `1m` or `200000`.
fn tokens(word: &str) -> Option<u64> {
    let word = word.to_lowercase();
    let (number, unit) = match word.strip_suffix('k') {
        Some(n) => (n, 1e3),
        None => word.strip_suffix('m').map_or((word.as_str(), 1.0), |n| (n, 1e6)),
    };
    number.replace([',', '_'], "").parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).map(|n| (n * unit) as u64)
}

pub fn size(n: u64) -> String {
    match n {
        1_000_000.. if n % 1_000_000 == 0 => format!("{}m", n / 1_000_000),
        10_000.. => format!("{}k", (n + 500) / 1000),
        1000.. => format!("{:.1}k", n as f64 / 1000.0),
        _ => n.to_string(),
    }
}

/// Like `size`, but never rounded, for a box the user edits.
fn exact(n: u64) -> String {
    match n {
        _ if n % 1_000_000 == 0 => format!("{}m", n / 1_000_000),
        _ if n % 1000 == 0 => format!("{}k", n / 1000),
        _ => n.to_string(),
    }
}

/// A message that is a command and not for the model.
pub fn command(text: &str) -> Option<Command> {
    let text = text.trim();
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let rest = rest.trim();
    match word.to_lowercase().as_str() {
        "/compact" => Some(Command::Now(rest.into())),
        "/autocompact" => Some(match rest.to_lowercase().as_str() {
            "" => Command::Show,
            "auto" | "on" => Command::Auto(AutoCompact { on: true, window: None }),
            "off" => Command::Auto(AutoCompact { on: false, window: None }),
            size => match tokens(size) {
                Some(n) if n >= LEAST => Command::Auto(AutoCompact { on: true, window: Some(n) }),
                Some(_) => Command::Wrong("The smallest size is 100k tokens".into()),
                None => Command::Wrong("Use /autocompact auto, /autocompact off, or a size such as /autocompact 200k".into()),
            },
        }),
        _ => None,
    }
}

impl Prefs {
    pub fn compacting(&self) -> AutoCompact {
        AutoCompact { on: self.auto_compact, window: self.compact_window }
    }
}

pub fn about(auto: AutoCompact) -> String {
    match auto {
        AutoCompact { on: false, .. } => "Auto-compact is off. Codex still compacts when its window is full".into(),
        AutoCompact { window: None, .. } => "Auto-compact is on, at the size that suits the model".into(),
        AutoCompact { window: Some(n), .. } => format!("Auto-compact is on, at {} tokens", size(n)),
    }
}

impl Studio {
    pub fn set_auto_compact(&mut self, auto: AutoCompact, cx: &mut Context<Self>) {
        (self.prefs.auto_compact, self.prefs.compact_window) = (auto.on, auto.window);
        self.save_prefs();
        cx.notify();
    }

    /// One of the fixed sizes in Settings, or `None` for "Custom", which waits for a size to be typed.
    pub fn pick_compact_size(&mut self, window: Option<Option<u64>>, cx: &mut Context<Self>) {
        self.pages.compact_custom = window.is_none();
        if let Some(window) = window {
            return self.set_auto_compact(AutoCompact { on: true, window }, cx);
        }
        self.fill_compact_size(cx);
        self.later(cx, |this, window, cx| this.pages.compact_at.update(cx, |i, cx| i.focus(window, cx)));
    }

    /// Shows the size in use in the box.
    pub fn fill_compact_size(&mut self, cx: &mut Context<Self>) {
        let now = self.prefs.compact_window.map(exact).unwrap_or_default();
        self.later(cx, move |this, window, cx| this.pages.compact_at.update(cx, |i, cx| i.set_value(now, window, cx)));
    }

    /// The size typed in Settings. `done` is false when the box was only left, which puts a wrong size back quietly.
    pub fn set_compact_size(&mut self, text: &str, done: bool, cx: &mut Context<Self>) {
        let text = text.trim();
        // Choosing a fixed size takes the box away, and that also counts as leaving it.
        let shown = self.pages.compact_custom || !SIZES.contains(&self.prefs.compact_window);
        if !shown || text.is_empty() || tokens(text) == self.prefs.compact_window {
            return;
        }
        match tokens(text) {
            Some(n) if n >= LEAST => {
                self.pages.compact_custom = true;
                self.set_auto_compact(AutoCompact { on: true, window: Some(n) }, cx);
                self.toast(about(self.prefs.compacting()), false, cx);
            }
            _ if !done => self.fill_compact_size(cx),
            Some(_) => self.toast("The smallest size is 100k tokens", true, cx),
            None => self.toast("Type a size such as 250k or 1m", true, cx),
        }
    }

    /// Runs a command. False when it could not start, so the text goes back to the message box.
    pub fn slash_command(&mut self, command: Command, typed: &str, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Now(focus) => return self.compact(focus, typed, cx),
            Command::Show => self.toast(about(self.prefs.compacting()), false, cx),
            Command::Auto(auto) => {
                self.set_auto_compact(auto, cx);
                self.toast(about(auto), false, cx);
            }
            Command::Wrong(why) => {
                self.toast(why, true, cx);
                return false;
            }
        }
        true
    }

    pub fn compact(&mut self, focus: String, typed: &str, cx: &mut Context<Self>) -> bool {
        self.popover = None;
        let Some((id, chat)) = self.active.and_then(|id| Some((id, self.chats.get_mut(&id)?))).filter(|(_, c)| c.session.native_id.is_some()) else {
            self.toast("There is nothing to compact yet", false, cx);
            return true;
        };
        if chat.busy.is_some() {
            self.toast("Wait for this turn to finish, or stop it first", true, cx);
            return false;
        }
        // The model that holds the conversation shortens it, even when another one is chosen for the next message.
        let provider = chat.session.provider;
        if !self.providers.get(&provider).is_some_and(|p| p.ready(provider)) {
            self.toast(format!("{} is not ready. Check Settings.", provider.label()), true, cx);
            return false;
        }
        let turn = Turn { text: focus.clone(), model: chat.session.model.clone(), effort: chat.session.effort.clone(), compact: true, ..Default::default() };
        chat.items.push(Item::User { text: typed.trim().into(), files: vec![] });
        if provider == Provider::Codex && !focus.is_empty() {
            chat.items.push(Item::Notice { text: "Codex decides by itself what to keep, so the words after /compact were not used.".into(), bad: false });
        }
        (chat.busy, chat.compacting) = (Some(Instant::now()), true);
        self.chat_scroll.scroll_to_bottom();
        self.start_turn(id, turn, cx);
        true
    }

    /// The line where the summary took the place of the conversation. A click shows the summary.
    pub fn compact_row(&self, key: &str, auto: bool, before: u64, after: u64, summary: &str, cx: &mut Context<Self>) -> Div {
        let (open, toggle) = (self.open_tools.contains(key), key.to_string());
        let sizes = if after > 0 && before > 0 { format!(" · {} tokens, now a {} summary", size(before), size(after)) } else { String::new() };
        let rule = || div().flex_1().h(px(1.0)).bg(line());
        let name = h_flex()
            .id(SharedString::from(format!("compact-{key}")))
            .test_support()
            .gap(px(7.0))
            .text_size(px(12.0))
            .text_color(muted())
            .child(icon("stack", 13.0, hex(self.accent(), 1.0)))
            .child(format!("Conversation compacted{}{sizes}", if auto { " automatically" } else { "" }))
            .when(!summary.is_empty(), |d| {
                d.role(Role::Button).aria_label("Show the summary").cursor_pointer().hover(|s| s.text_color(text())).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open_tools.remove(&toggle) {
                        this.open_tools.insert(toggle.clone());
                    }
                    cx.notify();
                }))
            });
        v_flex().w_full().gap(px(8.0)).child(h_flex().w_full().gap(px(10.0)).child(rule()).child(name).child(rule())).when(open, |d| {
            d.child(
                div().id(SharedString::from(format!("compact-text-{key}"))).max_h(px(320.0)).overflow_y_scroll().p(px(12.0)).rounded(px(12.0)).bg(veil(0.045)).text_size(px(12.5)).text_color(muted())
                    .child(pick(format!("compact-said-{key}"), summary.trim().to_string())),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AutoCompact, Command, Prefs, command, exact, size};

    #[test]
    fn only_whole_words_are_commands() {
        assert_eq!(command("/compact"), Some(Command::Now(String::new())));
        assert_eq!(command(" /Compact keep the shop  prices \n"), Some(Command::Now("keep the shop  prices".into())));
        assert_eq!(command("/autocompact"), Some(Command::Show));
        for text in ["/compacting", "please /compact", "compact", "/voxel-props a duck", ""] {
            assert_eq!(command(text), None, "{text}");
        }
        let at = |on, window| Some(Command::Auto(AutoCompact { on, window }));
        assert_eq!((command("/autocompact 200k"), command("/autocompact 1M"), command("/autocompact 250,000")), (at(true, Some(200_000)), at(true, Some(1_000_000)), at(true, Some(250_000))));
        assert_eq!((command("/autocompact auto"), command("/autocompact off")), (at(true, None), at(false, None)));
        assert!(matches!(command("/autocompact 5k"), Some(Command::Wrong(_))) && matches!(command("/autocompact soon"), Some(Command::Wrong(_))));
        assert_eq!([size(950), size(1272), size(18_246), size(1_000_000)], ["950", "1.3k", "18k", "1m"]);
        assert_eq!([exact(250_500), exact(250_000), exact(2_000_000)], ["250500", "250k", "2m"]);
    }

    #[test]
    fn older_settings_keep_it_on() {
        let old: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(old.compacting(), AutoCompact::default());
    }
}
