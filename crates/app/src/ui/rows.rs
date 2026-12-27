//! The rows of a conversation. Only the ones on screen are built, so a chat with thousands of rows
//! costs as much per frame as a short one, and only rows that changed are written to the history.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    time::{Duration, Instant},
};

use gpui_kit::*;

use super::{Item, theme::ease};

/// How long a new row takes to appear.
const ENTER: Duration = Duration::from_millis(240);
/// The markdown view lays out texts up to this size at once. A longer one would first be empty and
/// make the rows around it jump when it comes into view.
const PIECE: usize = 4 * 1024;
/// Rows this close to the end may still be written to.
const LIVE: usize = 64;

pub struct Rows {
    list: ListState,
    items: usize,
    extra: usize,
    /// First index and time of rows that are still appearing.
    fresh: Vec<(usize, Instant)>,
}

impl Default for Rows {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(500.0));
        // Stays at the newest row until someone scrolls away from it.
        list.set_follow_mode(FollowMode::Tail);
        Self { list, items: 0, extra: 0, fresh: vec![] }
    }
}

impl Rows {
    pub fn to_end(&self) {
        self.list.set_follow_mode(FollowMode::Tail);
    }

    /// Rows may have another height now, on screen or not.
    pub fn resized(&self) {
        self.list.remeasure();
    }

    pub fn resized_from(&self, first: usize) {
        let count = self.list.item_count();
        if first < count {
            self.list.remeasure_items(first..count);
        }
    }

    /// Takes over the number of items, and of rows after them such as "Thinking".
    pub fn sync(&mut self, items: usize, extra: usize) -> ListState {
        self.fresh.retain(|(_, at)| at.elapsed() < ENTER);
        if (items, extra) != (self.items, self.extra) {
            let keep = items.min(self.items);
            self.list.splice(keep..self.list.item_count(), items - keep + extra);
            if items < self.items {
                self.list.remeasure();
            } else if items > self.items {
                self.fresh.push((self.items, Instant::now()));
            }
            (self.items, self.extra) = (items, extra);
        }
        self.list.clone()
    }

    /// Fades and lifts a row that was just added. Rows that only scroll into view are simply there.
    /// The element keeps its place in the tree afterwards, so text in it stays laid out.
    pub fn enter(&self, n: usize, row: Div, window: &mut Window, cx: &App) -> Div {
        let Some((_, at)) = self.fresh.iter().rev().find(|(first, _)| *first <= n).filter(|_| !cx.reduce_motion()) else { return row };
        let t = at.elapsed().as_secs_f32() / ENTER.as_secs_f32();
        if t >= 1.0 {
            return row;
        }
        window.request_animation_frame();
        let t = ease()(t);
        row.relative().opacity(t).top(px(8.0 * (1.0 - t)))
    }
}

/// Splits markdown between blocks, never inside a code block, so each part can be laid out at once.
pub fn pieces(text: &str) -> Vec<Range<usize>> {
    if text.len() <= PIECE {
        return vec![0..text.len()];
    }
    let (mut out, mut start, mut cut, mut at, mut fence) = (vec![], 0, 0, 0, None);
    for line in text.split_inclusive('\n') {
        let mark = line.trim_start();
        match fence {
            None => {
                // A new block starts in the first column; an indented line may belong to a list above.
                if at > cut && text[..at].ends_with("\n\n") && !line.starts_with([' ', '\t', '\n', '\r']) {
                    cut = at;
                }
                fence = ["```", "~~~"].into_iter().find(|f| mark.starts_with(f));
            }
            Some(f) if mark.starts_with(f) => fence = None,
            _ => {}
        }
        at += line.len();
        if at - start > PIECE && cut > start {
            out.push(start..cut);
            start = cut;
        }
    }
    out.push(start..text.len());
    out
}

/// One number per row that changes when the row does. Long texts far from the end no longer change,
/// so only their size counts.
pub fn marks(items: &[Item]) -> Vec<u64> {
    let live = items.len().saturating_sub(LIVE);
    let mark = |(n, item): (usize, &Item)| {
        let mut h = DefaultHasher::new();
        std::mem::discriminant(item).hash(&mut h);
        match item {
            Item::User { text, files } => (text, files.len()).hash(&mut h),
            Item::Assistant { id, text } => {
                (id, text.len()).hash(&mut h);
                if n >= live {
                    text.hash(&mut h);
                }
            }
            Item::Tool { id, name, detail, output, ok, ms } => (id, name, detail.len(), output.len(), ok, ms).hash(&mut h),
            Item::Gate { id, answer, .. } => (id, answer).hash(&mut h),
            Item::Plan { steps } => steps.hash(&mut h),
            Item::Draft { screen } => screen.hash(&mut h),
            Item::Picture { id, prompt, asset, error } => (id, prompt, asset, error).hash(&mut h),
            Item::Model { asset } => asset.hash(&mut h),
            Item::Ask { request, state } => (&request.id, format!("{state:?}")).hash(&mut h),
            Item::Notice { text, bad } => (text, bad).hash(&mut h),
            Item::Switch { from, to, thread, tokens, brief } => (from, to, thread, tokens, brief.len()).hash(&mut h),
            Item::Compact { auto, before, after, summary } => (auto, before, after, summary).hash(&mut h),
            Item::Done { seconds, tokens } => (seconds, tokens).hash(&mut h),
        }
        h.finish()
    };
    items.iter().enumerate().map(mark).collect()
}

#[cfg(test)]
mod tests {
    use super::{Item, marks, pieces};

    #[test]
    fn long_markdown_splits_between_blocks_only() {
        let code = format!("```lua\n{}```\n\n", "local a = 1\n\n".repeat(500));
        let text = format!("{}{code}- one\n\n  still one\n\n{}", "Some words here.\n\n".repeat(400), "The end of it.\n\n".repeat(300));
        let parts = pieces(&text);
        assert!(parts.len() > 2);
        assert_eq!(parts.iter().map(|r| &text[r.clone()]).collect::<String>(), text);
        for part in parts.iter().map(|r| &text[r.clone()]) {
            assert_eq!(part.matches("```").count() % 2, 0);
            assert!(!part.starts_with([' ', '\n']));
        }
        assert_eq!(pieces("short").len(), 1);
        // One block without a place to split stays whole.
        assert_eq!(pieces(&"word ".repeat(3000)).len(), 1);
    }

    #[test]
    fn parts_stay_the_same_while_an_answer_grows() {
        let text = "Words that arrive.\n\n".repeat(900);
        let whole = pieces(&text);
        let early = pieces(&text[..text.len() / 2]);
        assert_eq!(early[..early.len() - 1], whole[..early.len() - 1]);
    }

    #[test]
    fn only_changed_rows_get_another_mark() {
        let tool = |n: usize, ok| Item::Tool { id: format!("t{n}"), name: "command".into(), detail: "x".into(), output: String::new(), ok, ms: 0 };
        let mut items: Vec<Item> = (0..300).map(|n| tool(n, None)).collect();
        items.push(Item::Assistant { id: "a".into(), text: "same size 1".into() });
        let before = marks(&items);
        items[7] = tool(7, Some(true));
        items[300] = Item::Assistant { id: "a".into(), text: "same size 2".into() };
        let changed: Vec<usize> = marks(&items).iter().zip(&before).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
        assert_eq!(changed, [7, 300]);
    }
}
