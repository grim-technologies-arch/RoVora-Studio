//! Design Studio: the canvas, layers, inspector and the path into Roblox Studio.

use std::{cell::{Cell, RefCell}, collections::BTreeSet, rc::Rc, time::Instant};

use gpui_kit::{prelude::FluentBuilder as _, *};
use rovora_design::{
    ChangeSet, Device, Finding, Node, Placed, PropValue, Resolution, ScreenSpec, Severity, StyleProfile, Thresholds, View, check,
    kits::KITS, qa::NOT_COVERED, solve, spec::{Motion, MotionKind, resolve_prop},
};
use rovora_render::{Backdrop, Scene};
use rovora_project::{Store, requests::Ask};
use serde_json::{Value, json};

use super::{Page, Popover, Studio, stage, theme::*};
use crate::flow;

mod inspector;
mod picker;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Tab {
    #[default]
    Properties,
    Style,
    History,
}

struct Drag {
    from: Point<Pixels>,
    before: ScreenSpec,
    moved: bool,
    resize: bool,
    /// Zoom of the frame the drag started in.
    scale: f32,
}

/// Numbers for a property, written as 12 rather than 12.0.
fn tidy(values: &[f64]) -> Value {
    values.iter().map(|v| if v.fract() == 0.0 { json!(*v as i64) } else { json!((v * 10_000.0).round() / 10_000.0) }).collect()
}

/// The bar above the canvas covers this one, with a button that solves it.
const UNUPLOADED: &str = "RV-ASSET-UNVERIFIED";

/// A rule in words.
fn plain(rule: &str) -> String {
    match rule {
        "RV-SQUARE-OUTLINE" => "Outline has square corners",
        "RV-DIM-LAYER" => "Tints the whole game",
        "RV-STROKE-HEAVY" => "Outline fills the letters",
        "RV-TEXT-SMALL" => "Text is too small",
        "RV-TEXT-OVERFLOW" => "Text does not fit",
        "RV-CONTRAST" => "Text is hard to read",
        "RV-OFFSCREEN" => "Off the screen",
        "RV-CLIPPED" => "Cut off",
        "RV-OVERLAP" => "Buttons overlap",
        "RV-SAFE-AREA" => "Under Roblox's top bar",
        "RV-TOUCH-TARGET" => "Too small to tap",
        "RV-MOBILE-CONTROLS" => "Under the touch controls",
        "RV-ZERO-SIZE" => "Has no size",
        "RV-UNBOUND" => "Button does nothing",
        "RV-STRETCH" => "Picture may stretch",
        "RV-INSTANCE-COUNT" => "Many objects",
        other => other,
    }
    .into()
}

/// Space above each device for its name.
const HEADER: f32 = 24.0;

/// Where one device was drawn in the last frame.
#[derive(Clone, Copy)]
struct Frame {
    device: usize,
    origin: Point<Pixels>,
    scale: f32,
}

fn glyph(device: &Device) -> &'static str {
    match device.width.min(device.height) {
        _ if !device.touch => "desktop",
        short if short < 600.0 => "device-mobile",
        _ => "device-tablet",
    }
}

/// Places devices in rows of one height, as large as the room allows. Returns x, y and scale for each.
fn arrange(sizes: &[(f32, f32)], wide: f32, tall: f32, zoom: f32) -> Vec<(f32, f32, f32)> {
    const GAP: f32 = 22.0;
    let rows = |height: f32| {
        let mut rows: Vec<(Vec<usize>, f32)> = vec![(vec![], 0.0)];
        for (i, (w, h)) in sizes.iter().enumerate() {
            let w = w / h * height;
            let row = rows.last_mut().expect("starts with a row");
            if !row.0.is_empty() && row.1 + GAP + w > wide {
                rows.push((vec![i], w));
            } else {
                row.1 += w + if row.0.is_empty() { 0.0 } else { GAP };
                row.0.push(i);
            }
        }
        rows
    };
    let fits = |height: f32| {
        let rows = rows(height);
        rows.iter().all(|r| r.1 <= wide) && rows.len() as f32 * (height + HEADER) + (rows.len() - 1) as f32 * GAP <= tall
    };
    let (mut low, mut high) = (40.0, tall.max(41.0));
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if fits(middle) { low = middle } else { high = middle }
    }
    let rows = rows(low);
    let widest = rows.iter().map(|r| r.1).fold(0.0, f32::max);
    let mut out = vec![(0.0, 0.0, 0.0); sizes.len()];
    for (n, (row, width)) in rows.iter().enumerate() {
        let mut x = (widest - width) / 2.0;
        for i in row {
            let k = low / sizes[*i].1;
            out[*i] = (x * zoom, n as f32 * (low * zoom + HEADER + GAP), k * zoom);
            x += sizes[*i].0 * k + GAP;
        }
    }
    out
}

const COMPARING: &str = "Comparing with Studio";
const APPLYING: &str = "Applying to Studio";

/// A change waiting for approval, together with the exact design it was made from.
pub struct Pending {
    spec: ScreenSpec,
    change: ChangeSet,
    choices: flow::Choices,
    /// The chat it came from, when it was added without a click.
    chat: Option<i64>,
}

pub struct Design {
    pub open: Option<ScreenSpec>,
    pub is_draft: bool,
    dirty: bool,
    undo: Vec<ScreenSpec>,
    redo: Vec<ScreenSpec>,
    selected: Vec<String>,
    folded: BTreeSet<String>,
    device: usize,
    view: usize,
    /// 0 fits the canvas.
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Drag>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    frames: Rc<RefCell<Vec<Frame>>>,
    /// Every device at once, or only `device`.
    wide: bool,
    /// Which kinds of device the overview shows.
    group: usize,
    playing: bool,
    started: Instant,
    backdrop: Backdrop,
    controls: bool,
    layers: bool,
    inspector: bool,
    issues: bool,
    scale: Rc<Cell<f32>>,
    fields: Vec<inspector::Field>,
    /// The property whose choices are unfolded.
    row: Option<(&'static str, Option<usize>)>,
    picker: picker::Picker,
    /// A colour being dragged, and whether it already has its place in the undo list.
    stroke: Option<bool>,
    stale_fields: bool,
    tab: Tab,
    compare: Option<ScreenSpec>,
    pub findings: Vec<Finding>,
    pub pending: Option<Pending>,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            open: None, is_draft: false, dirty: false, undo: vec![], redo: vec![], selected: vec![], folded: BTreeSet::new(), device: 1, view: 1, zoom: 0.0,
            pan: Point::default(), drag: None, bounds: Rc::default(), frames: Rc::default(), wide: true, group: 0, playing: false, started: Instant::now(), backdrop: Backdrop::World,
            controls: true, layers: true, inspector: true, issues: false, scale: Rc::new(Cell::new(1.0)), fields: vec![], row: None, picker: Default::default(), stroke: None, stale_fields: true,
            tab: Tab::default(), compare: None, findings: vec![], pending: None,
        }
    }
}

fn arranged(spec: &ScreenSpec, id: &str) -> bool {
    let mut result = false;
    spec.root.walk(&mut |node, parent| {
        if node.id == id {
            result = parent.is_some_and(|p| p.children.iter().any(|c| matches!(c.class.as_str(), "UIListLayout" | "UIGridLayout")));
        }
    });
    result
}

impl Design {
    /// The screen is open here with edits that were not saved.
    pub fn edited(&self, screen: &str) -> bool {
        self.dirty && self.open.as_ref().is_some_and(|s| s.screen_id == screen)
    }
}

impl Studio {
    pub fn open_screen(&mut self, id: &str, cx: &mut Context<Self>) {
        let draft = self.drafts.iter().find(|s| s.screen_id == id).cloned();
        let is_draft = draft.is_some();
        let Some(spec) = draft.or_else(|| self.screens.iter().find(|s| s.screen_id == id).cloned()) else { return };
        let was = std::mem::take(&mut self.design);
        self.design = Design {
            is_draft, view: View::reachable(&spec).len() - 1, open: Some(spec), device: was.device, tab: was.tab, wide: was.wide, group: was.group, backdrop: was.backdrop,
            controls: was.controls, layers: was.layers, inspector: was.inspector, issues: was.issues, ..Default::default()
        };
        self.fetch_pictures(cx);
        self.recheck();
        self.page = Page::Design;
        self.popover = None;
        cx.notify();
    }

    fn recheck(&mut self) {
        self.design.stale_fields = true;
        self.design.findings = match &self.design.open {
            Some(spec) => check(spec, &self.style, &stage::assets(self.library.as_ref()), &Device::presets(), &Thresholds::default()),
            None => vec![],
        };
    }

    /// Applies an edit if the design is still valid afterwards, and makes it undoable.
    fn edit(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut ScreenSpec)) -> bool {
        let Some(before) = self.design.open.clone() else { return false };
        let mut after = before.clone();
        act(&mut after);
        if after == before {
            return true;
        }
        let errors = after.validate(&self.style, &stage::assets(self.library.as_ref()));
        if let Some(first) = errors.first() {
            self.toast(first.clone(), true, cx);
            self.design.stale_fields = true;
            return false;
        }
        // One drag is one step back, however many colours it passed.
        if self.design.stroke != Some(true) {
            self.design.undo.push(before);
        }
        if self.design.undo.len() > 200 {
            self.design.undo.remove(0);
        }
        self.design.redo.clear();
        self.design.open = Some(after);
        self.design.dirty = true;
        match &mut self.design.stroke {
            // The checks run once the colour is let go, so dragging stays smooth.
            Some(kept) => (*kept, self.design.stale_fields) = (true, true),
            None => self.recheck(),
        }
        cx.notify();
        true
    }

    pub fn undo_edit(&mut self, redo: bool, cx: &mut Context<Self>) {
        let d = &mut self.design;
        let (from, to) = if redo { (&mut d.redo, &mut d.undo) } else { (&mut d.undo, &mut d.redo) };
        if let (Some(next), Some(now)) = (from.pop(), d.open.as_ref()) {
            to.push(now.clone());
            d.open = Some(next);
            d.dirty = true;
            self.recheck();
            cx.notify();
        }
    }

    pub fn save_design(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(w), Some(mut spec)) = (self.project.clone(), self.design.open.clone()) else { return false };
        let was_draft = self.design.is_draft;
        if !was_draft && !self.design.dirty {
            return true;
        }
        let saved = w.save_screen(&mut spec).and_then(|()| if was_draft { w.discard_draft(&spec.screen_id) } else { Ok(()) });
        if let Err(e) = saved {
            self.toast(e, true, cx);
            return false;
        }
        self.toast(format!("Saved {} as revision {}", spec.title, spec.revision), false, cx);
        self.design.open = Some(spec);
        (self.design.is_draft, self.design.dirty) = (false, false);
        self.reload_design(cx);
        true
    }

    pub fn new_from_kit(&mut self, kit: usize, cx: &mut Context<Self>) {
        let Some(w) = self.project.clone() else { return self.toast("Open a project first", true, cx) };
        let id = KITS[kit].id;
        if !self.screens.iter().chain(&self.drafts).any(|s| s.screen_id == id) {
            let mut spec = KITS[kit].build(&self.style);
            if let Err(e) = w.save_screen(&mut spec) {
                return self.toast(e, true, cx);
            }
            self.reload_design(cx);
        }
        self.open_screen(id, cx);
    }

    fn discard_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(w) = &self.project
            && let Err(e) = w.discard_draft(id)
        {
            self.toast(e, true, cx);
        }
        self.design = Default::default();
        self.reload_design(cx);
    }

    pub fn delete_nodes(&mut self, cx: &mut Context<Self>) {
        let ids = std::mem::take(&mut self.design.selected);
        self.edit(cx, |spec| {
            fn prune(node: &mut Node, ids: &[String]) {
                node.children.retain(|c| !ids.contains(&c.id));
                node.children.iter_mut().for_each(|c| prune(c, ids));
            }
            prune(&mut spec.root, &ids);
        });
    }

    /// Moves selected elements by whole Roblox pixels.
    fn shift(&self, spec: &mut ScreenSpec, dx: f64, dy: f64) -> usize {
        let assets = stage::assets(self.library.as_ref());
        let free: Vec<String> = self.design.selected.iter().filter(|id| !arranged(spec, id)).cloned().collect();
        let mut moved = 0;
        for id in free {
            let Some(node) = spec.root.find_mut(&id) else { continue };
            let now = node.props.get("Position").and_then(|p| resolve_prop(&node.class, "Position", p, &self.style, &assets).ok());
            let [xs, xo, ys, yo] = match now {
                Some(PropValue::UDim2(v)) => v,
                None if node.props.contains_key("Size") => [0.0; 4],
                _ => continue,
            };
            node.props.insert("Position".into(), tidy(&[xs, xo + dx.round(), ys, yo + dy.round()]));
            moved += 1;
        }
        moved
    }

    pub fn nudge(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        let Some(mut spec) = self.design.open.clone() else { return };
        if self.shift(&mut spec, dx, dy) > 0 {
            self.edit(cx, |s| *s = spec);
        } else if !self.design.selected.is_empty() {
            self.toast("A layout object places this. Change its LayoutOrder instead.", true, cx);
        }
    }

    fn view_now(&self) -> Option<View> {
        let views = View::reachable(self.design.open.as_ref()?);
        let time = self.design.playing.then(|| self.design.started.elapsed().as_secs_f64());
        Some(View { time, ..views.get(self.design.view.min(views.len() - 1))?.clone() })
    }

    /// The devices on the canvas, with their place in the preset list.
    fn shown_devices(&self) -> Vec<(usize, Device)> {
        let all = Device::presets().into_iter().enumerate();
        if !self.design.wide {
            return all.filter(|(i, _)| *i == self.design.device).collect();
        }
        let kind = |d: &Device| match glyph(d) { "device-mobile" => 1, "device-tablet" => 2, _ => 3 };
        all.filter(|(_, d)| self.design.group == 0 || self.design.group == kind(d)).collect()
    }

    fn focus_device(&mut self, index: usize, cx: &mut Context<Self>) {
        (self.design.device, self.design.wide, self.design.zoom, self.design.pan) = (index, false, 0.0, Point::default());
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let d = &mut self.design;
        d.zoom = if d.wide { (if d.zoom > 0.0 { d.zoom } else { 1.0 } * factor).clamp(0.5, 6.0) } else { (d.scale.get() * factor).clamp(0.1, 4.0) };
        cx.notify();
    }

    fn frame_at(&self, at: Point<Pixels>) -> Option<Frame> {
        let devices = Device::presets();
        self.design.frames.borrow().iter().copied().find(|f| {
            let (local, d) = (at - f.origin, &devices[f.device]);
            let (x, y) = (f32::from(local.x) / f.scale, f32::from(local.y) / f.scale);
            x >= 0.0 && y >= 0.0 && x <= d.width as f32 && y <= d.height as f32
        })
    }

    fn hit(&self, at: Point<Pixels>) -> Option<String> {
        let spec = self.design.open.as_ref()?;
        let frame = self.frame_at(at)?;
        let local = at - frame.origin;
        let (x, y) = ((f32::from(local.x) / frame.scale) as f64, (f32::from(local.y) / frame.scale) as f64);
        let placed = solve(spec, &self.style, flow::art(self.library.as_ref()).assets(), &Device::presets()[frame.device], &self.view_now()?);
        placed.iter().rev().find(|p| p.covers(x, y) && p.class != "ScreenGui").map(|p| p.id.clone())
    }

    /// Resizes the selected element so its corner follows the pointer.
    fn grow(&self, spec: &mut ScreenSpec, dx: f64, dy: f64) {
        let assets = stage::assets(self.library.as_ref());
        let Some(node) = self.design.selected.first().and_then(|id| spec.root.find_mut(id)) else { return };
        let now = |name: &str| node.props.get(name).and_then(|p| resolve_prop(&node.class, name, p, &self.style, &assets).ok());
        let Some(PropValue::UDim2([xs, xo, ys, yo])) = now("Size") else { return };
        let anchor = if let Some(PropValue::Vector2(a)) = now("AnchorPoint") { a } else { [0.0; 2] };
        // An anchored element grows on both sides, so only part of the growth reaches the corner.
        let by = |d: f64, a: f64| (d / (1.0 - a).max(0.5)).round();
        node.props.insert("Size".into(), tidy(&[xs, xo + by(dx, anchor[0]), ys, yo + by(dy, anchor[1])]));
    }

    /// Pins the selection to an edge or the middle of its parent, the way Roblox expects: anchor plus scale.
    fn align(&mut self, across: bool, to: f64, cx: &mut Context<Self>) {
        let assets = stage::assets(self.library.as_ref());
        let Some(mut spec) = self.design.open.clone() else { return };
        let free: Vec<String> = self.design.selected.iter().filter(|id| !arranged(&spec, id)).cloned().collect();
        if free.is_empty() {
            return self.toast("A layout object places this. Change its LayoutOrder instead.", true, cx);
        }
        for id in free {
            let Some(node) = spec.root.find_mut(&id).filter(|n| rovora_design::schema::is_gui_object(&n.class)) else { continue };
            let now = |name: &str| node.props.get(name).and_then(|p| resolve_prop(&node.class, name, p, &self.style, &assets).ok());
            let mut at = if let Some(PropValue::UDim2(v)) = now("Position") { v } else { [0.0; 4] };
            let mut anchor = if let Some(PropValue::Vector2(v)) = now("AnchorPoint") { v } else { [0.0; 2] };
            let axis = if across { 0 } else { 1 };
            anchor[axis] = to;
            (at[axis * 2], at[axis * 2 + 1]) = (to, 0.0);
            node.props.insert("Position".into(), tidy(&at));
            node.props.insert("AnchorPoint".into(), tidy(&anchor));
        }
        self.edit(cx, |s| *s = spec);
    }

    pub fn duplicate_nodes(&mut self, cx: &mut Context<Self>) {
        let ids = self.design.selected.clone();
        let mut made = vec![];
        let ok = self.edit(cx, |spec| {
            let mut used = BTreeSet::new();
            spec.root.walk(&mut |n, _| {
                used.insert(n.id.clone());
            });
            fn renamed(node: &mut Node, used: &mut BTreeSet<String>) {
                let base: String = node.id.chars().take(58).collect();
                node.id = (2..).map(|n| format!("{base}-{n}")).find(|id| !used.contains(id)).unwrap_or_default();
                used.insert(node.id.clone());
                node.children.iter_mut().for_each(|c| renamed(c, used));
            }
            fn insert(node: &mut Node, id: &str, used: &mut BTreeSet<String>, made: &mut Vec<String>) {
                if let Some(at) = node.children.iter().position(|c| c.id == id) {
                    let mut copy = node.children[at].clone();
                    renamed(&mut copy, used);
                    // Its old name would clash with the original beside it.
                    copy.name = None;
                    made.push(copy.id.clone());
                    node.children.insert(at + 1, copy);
                    return;
                }
                node.children.iter_mut().for_each(|c| insert(c, id, used, made));
            }
            ids.iter().for_each(|id| insert(&mut spec.root, id, &mut used, &mut made));
        });
        if ok && !made.is_empty() {
            self.design.selected = made;
            self.nudge(12.0, 12.0, cx);
        }
    }

    /// Adds a loop to the selection, or takes it away.
    fn toggle_motion(&mut self, kind: MotionKind, cx: &mut Context<Self>) {
        let ids = self.design.selected.clone();
        self.edit(cx, |spec| {
            for id in &ids {
                let Some(node) = spec.root.find_mut(id) else { continue };
                if node.motion.iter().any(|m| m.kind == kind) {
                    node.motion.retain(|m| m.kind != kind);
                } else {
                    node.motion.push(Motion { kind, amount: None, seconds: None, delay: None, x: None, y: None });
                }
            }
        });
    }

    /// Library pictures this screen uses that Studio cannot show yet.
    fn blank(&self) -> Vec<String> {
        self.design.open.as_ref().map(|spec| self.missing_pictures(spec)).unwrap_or_default()
    }

    /// Library pictures a screen uses that have no Roblox id yet.
    pub fn missing_pictures(&self, spec: &ScreenSpec) -> Vec<String> {
        let Some(library) = &self.library else { return vec![] };
        spec.asset_ids().into_iter().filter(|id| library.assets.get(id).is_some_and(|a| a.roblox_id.is_none())).collect()
    }

    fn select(&mut self, id: Option<String>, add: bool, cx: &mut Context<Self>) {
        let list = &mut self.design.selected;
        match id {
            Some(id) if add => match list.iter().position(|s| *s == id) {
                Some(i) => drop(list.remove(i)),
                None => list.push(id),
            },
            Some(id) if list.contains(&id) && list.len() > 1 => {}
            Some(id) => *list = vec![id],
            None => list.clear(),
        }
        self.design.stale_fields = true;
        cx.notify();
    }

    /// Compares with Studio, then opens the approval sheet or, when the person turned that off, applies.
    pub fn review_change(&mut self, choices: flow::Choices, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.target.is_some()) else {
            self.popover = Some(Popover::Studios);
            self.toast("Connect a Studio place first", true, cx);
            return;
        };
        if !self.save_design(cx) {
            return;
        }
        let Some(spec) = self.design.open.clone() else { return };
        self.compare_with_studio(gateway, spec, choices, None, cx);
    }

    /// Saves a finished draft and takes it to Studio, reporting in the chat it came from.
    pub fn add_draft(&mut self, chat: i64, mut spec: ScreenSpec, cx: &mut Context<Self>) {
        let (Some(w), Some(gateway)) = (self.project.clone(), self.gateway.clone()) else { return };
        if let Err(e) = w.save_screen(&mut spec).and_then(|()| w.discard_draft(&spec.screen_id)) {
            return self.say(chat, e, true, cx);
        }
        self.reload_design(cx);
        if self.design.open.as_ref().is_some_and(|s| s.screen_id == spec.screen_id) {
            self.design.open = Some(spec.clone());
            (self.design.is_draft, self.design.dirty) = (false, false);
            self.recheck();
        }
        self.compare_with_studio(gateway, spec, flow::Choices::default(), Some(chat), cx);
    }

    pub fn studio_busy(&self) -> bool {
        self.working(COMPARING) || self.working(APPLYING)
    }

    /// Tells the chat a change came from, or shows a toast when it came from the Design tab.
    fn report(&mut self, chat: Option<i64>, text: String, bad: bool, cx: &mut Context<Self>) {
        match chat {
            Some(chat) => self.say(chat, text, bad, cx),
            None => self.toast(text, bad, cx),
        }
    }

    fn compare_with_studio(&mut self, gateway: std::sync::Arc<rovora_studio_gateway::Gateway>, spec: ScreenSpec, choices: flow::Choices, chat: Option<i64>, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let title = spec.title.clone();
        let (key, style, assets) = (self.key(), self.style.clone(), stage::assets(self.library.as_ref()));
        self.job(
            COMPARING,
            cx,
            move || {
                // Its own connection: undo history must be writable before anything is applied.
                let store = Store::open(&Store::default_path())?;
                let change = flow::preview(&gateway, &store, &key, &spec, &style, &assets, &choices)?;
                Ok(Pending { spec, change, choices, chat })
            },
            move |this, result, cx| match result {
                Ok(_) if this.target != target => this.report(chat, format!("{title} was not added, because the chosen Studio place changed."), true, cx),
                Ok(p) if p.change.ops.is_empty() && p.change.conflicts.is_empty() => this.report(chat, format!("Studio already matches {title}"), false, cx),
                Ok(p) => {
                    // An edit made in both places is a choice only the person can make.
                    let clear = p.change.conflicts.is_empty() && p.choices.is_empty();
                    this.design.pending = Some(p);
                    if clear && this.prefs.may_studio() {
                        this.apply_pending(cx);
                    } else if let Some(chat) = chat {
                        this.say(chat, format!("{title} was also edited in Studio, so choose what to keep."), false, cx);
                    }
                }
                Err(e) => this.report(chat, e, true, cx),
            },
        );
    }

    fn apply_pending(&mut self, cx: &mut Context<Self>) {
        let (Some(gateway), Some(Pending { spec, change, chat, .. })) = (self.gateway.clone(), self.design.pending.take()) else { return };
        let key = self.key();
        let count = change.ops.len();
        let place = self.target.as_ref().map(|t| t.place_name.clone()).unwrap_or_default();
        let title = spec.title.clone();
        self.job(
            APPLYING,
            cx,
            move || {
                let mut store = Store::open(&Store::default_path())?;
                flow::apply(&gateway, &mut store, &key, &spec, &change)
            },
            move |this, result, cx| {
                match result {
                    Ok(done) if done.unconfirmed.is_empty() => this.report(chat, format!("Added {title} to {place}: {count} changes, read back from Studio. You can undo this in Changes."), false, cx),
                    Ok(done) => this.report(chat, format!("Added {title} to {place}, but {} could not be confirmed: {}", if done.unconfirmed.len() == 1 { "1 change".into() } else { format!("{} changes", done.unconfirmed.len()) }, done.unconfirmed.join("; ")), true, cx),
                    Err(e) => this.report(chat, e, true, cx),
                }
                this.refresh_checkpoints();
                this.reload_tree(cx);
            },
        );
    }

    pub fn design_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.project.is_none() {
            return self.need_project(cx);
        }
        if self.design.open.is_none() {
            return self.design_library(cx);
        }
        self.sync_fields(window, cx);
        // The canvas needs the room more than the panels do on a narrow window.
        let room = f32::from(window.viewport_size().width) - if self.prefs.sidebar { 220.0 } else { 0.0 };
        let (layers, inspector) = (self.design.layers && room >= 920.0, self.design.inspector && room >= 700.0);
        v_flex()
            .size_full()
            .child(self.design_bar(room < 1130.0, cx))
            .children((room < 1130.0).then(|| self.second_bar(cx)))
            .children(self.blank_note(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(layers, |d| d.child(self.layers(cx)))
                    .child(v_flex().flex_1().min_w_0().h_full().child(self.canvas(window, cx)).child(self.findings_strip(cx)))
                    .when(inspector, |d| d.child(self.inspector(cx))),
            )
            .into_any_element()
    }

    /// Warns before anything reaches Studio with holes where its pictures should be.
    fn blank_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let ids = self.blank();
        let n = ids.len();
        (n > 0).then(|| {
            h_flex()
                .flex_none()
                .h(px(38.0))
                .px(px(14.0))
                .gap(px(8.0))
                .bg(hex(WARN, 0.09))
                .border_b_1()
                .border_color(line())
                .text_size(px(12.5))
                .child(icon("warning", 14.0, hex(WARN, 1.0)))
                .child(div().flex_1().min_w_0().truncate().child(if n == 1 { "1 picture is not on Roblox yet, so Studio will show a gap there.".to_string() } else { format!("{n} pictures are not on Roblox yet, so Studio will show gaps there.") }))
                .child(button("upload-blank", Some("upload-simple"), if n == 1 { "Upload it" } else { "Upload them" }, Kind::Plain, true, Box::new(cx.listener(move |this, _, _, cx| this.ask_for(Ask::Upload, ids.clone(), cx)))))
        })
    }

    fn design_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tile = |this: &Self, spec: &ScreenSpec, draft: bool, cx: &mut Context<Self>| {
            let id = spec.screen_id.clone();
            card()
                .id(SharedString::from(format!("screen-{draft}-{id}")))
                .w(px(290.0))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|s| s.border_color(veil(0.2)).bg(veil(0.06)))
                .child(div().p(px(8.0)).child(this.preview(format!("tile-{draft}-{}", spec.screen_id), spec, 272.0, cx)))
                .child(h_flex().px(px(12.0)).pb(px(11.0)).pt(px(2.0)).justify_between().child(div().font_weight(FontWeight::MEDIUM).child(spec.title.clone())).child(if draft {
                    chip(None, "Draft", hex(this.accent(), 1.0)).into_any_element()
                } else {
                    small(format!("Rev {}", spec.revision)).into_any_element()
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.open_screen(&id, cx)))
        };
        let mine: Vec<AnyElement> = self.drafts.iter().map(|s| (s, true)).chain(self.screens.iter().map(|s| (s, false))).map(|(s, d)| tile(self, s, d, cx).into_any_element()).collect();
        div()
            .id("design-library")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .p(px(28.0))
                    .gap(px(18.0))
                    .child(heading("Design", "Screens compile to native, editable Roblox objects."))
                    .when(!mine.is_empty(), |d| d.child(h_flex().items_start().flex_wrap().gap(px(12.0)).children(mine)))
                    .child(label("Start from a component"))
                    .child(h_flex().items_start().flex_wrap().gap(px(10.0)).children(KITS.iter().enumerate().map(|(i, kit)| {
                        card()
                            .id(("kit", i))
                            .w(px(214.0))
                            .min_h(px(124.0))
                            .p(px(13.0))
                            .gap(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.border_color(veil(0.2)).bg(veil(0.06)))
                            .child(icon(kit.icon, 20.0, hex(self.accent(), 0.95)))
                            .child(div().mt(px(4.0)).font_weight(FontWeight::MEDIUM).child(kit.title))
                            .child(small(kit.about))
                            .on_click(cx.listener(move |this, _, _, cx| this.new_from_kit(i, cx)))
                    }))),
            )
            .into_any_element()
    }

    /// The states of the screen, to switch between.
    fn view_switch(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let views = View::reachable(self.design.open.as_ref()?);
        let names: Vec<&str> = views.iter().map(|v| v.label.as_str()).collect();
        let widest = names.iter().map(|n| n.chars().count()).max().unwrap_or(0).max(8) as f32;
        let entity = cx.entity();
        (names.len() > 1 && names.len() < 4).then(|| {
            segments("views", &names, self.design.view.min(names.len() - 1), widest * 8.2 * names.len() as f32 + 22.0, move |i, _, cx| entity.update(cx, |this, cx| { this.design.view = i; cx.notify() }))
        })
    }

    /// Holds what does not fit in the first bar of a small window.
    fn second_bar(&self, cx: &mut Context<Self>) -> Div {
        let Some(spec) = &self.design.open else { return div() };
        h_flex().flex_none().h(px(42.0)).px(px(12.0)).gap(px(6.0)).border_b_1().border_color(line())
            .children(self.view_switch(cx))
            .child(div().flex_1())
            .child(self.stage_tools(spec, cx))
    }

    fn design_bar(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let Some(spec) = &self.design.open else { return div() };
        let state = if self.design.is_draft { "Draft" } else if self.design.dirty { "Edited" } else { "Saved" };
        let id = spec.screen_id.clone();
        let comparing = self.design.compare.is_some();
        let busy = self.working("Comparing with Studio") || self.working("Applying to Studio");
        h_flex()
            .flex_none()
            .h(px(48.0))
            .px(px(12.0))
            .gap(px(6.0))
            .border_b_1()
            .border_color(line())
            .child(icon_button("back", "caret-left", "All screens", false, Box::new(cx.listener(|this, _, _, cx| {
                if this.design.dirty && !this.design.is_draft {
                    this.save_design(cx);
                }
                this.design = Default::default();
                cx.notify();
            }))))
            .child(div().font_weight(FontWeight::SEMIBOLD).max_w(px(170.0)).truncate().child(spec.title.clone()))
            .child(small(format!("{state} · rev {}", spec.revision)))
            .child(div().flex_1())
            .when(!narrow, |d| {
                d.children(self.view_switch(cx)).child(self.stage_tools(spec, cx)).child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(line()))
            })
            .child(icon_button("undo", "arrow-counter-clockwise", "Undo", false, Box::new(cx.listener(|this, _, _, cx| this.undo_edit(false, cx)))))
            .child(icon_button("redo", "arrow-clockwise", "Redo", false, Box::new(cx.listener(|this, _, _, cx| this.undo_edit(true, cx)))))
            .child(icon_button("compare", "eye", if comparing { "Show current" } else { "Show last saved" }, comparing, Box::new(cx.listener(move |this, _, _, cx| {
                this.design.compare = if this.design.compare.is_some() {
                    None
                } else {
                    let before = this.screens.iter().find(|s| s.screen_id == id).cloned().or_else(|| this.design.undo.first().cloned());
                    if before.is_none() {
                        this.toast("There is no earlier version to compare with", false, cx);
                    }
                    before
                };
                cx.notify();
            }))))
            .when(self.design.is_draft, |d| {
                let id = spec.screen_id.clone();
                d.child(button("discard", None, "Discard", Kind::Danger, true, Box::new(cx.listener(move |this, _, _, cx| this.discard_draft(&id, cx)))))
            })
            .child(button("save", None, "Save", Kind::Plain, self.design.is_draft || self.design.dirty, Box::new(cx.listener(|this, _, _, cx| { this.save_design(cx); }))))
            .child(button("review", Some("cube"), if busy { "Working" } else if self.prefs.may_studio() { "Add to Studio" } else { "Review for Studio" }, Kind::Primary, !busy, Box::new(cx.listener(|this, _, _, cx| this.review_change(Default::default(), cx)))))
    }

    fn layers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = vec![];
        fn add(this: &Studio, node: &Node, depth: usize, rows: &mut Vec<AnyElement>, cx: &mut Context<Studio>) {
            let on = this.design.selected.contains(&node.id);
            let folded = this.design.folded.contains(&node.id);
            let (id, fold) = (node.id.clone(), node.id.clone());
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("layer-{}", node.id)))
                    .h(px(26.0))
                    .pl(px(6.0 + depth as f32 * 10.0))
                    .pr(px(6.0))
                    .gap(px(5.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(hex(this.accent(), 0.18)))
                    .hover(|s| s.bg(veil(0.07)))
                    .child(this.pages.classes.show(&node.class, 15.0))
                    .child(div().min_w_0().truncate().text_size(px(12.5)).text_color(if on { text() } else { muted() }).child(node.instance_name()))
                    .when(folded && !node.children.is_empty(), |d| d.child(div().flex_1()).child(small(node.children.len().to_string())))
                    .when(!node.motion.is_empty(), |d| d.child(icon("lightning", 10.0, faint())))
                    .when(!folded, |d| d.children(this.swatch(node).map(|s| h_flex().flex_1().justify_end().child(s))))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        if e.click_count() == 2 && !this.design.folded.remove(&fold) {
                            this.design.folded.insert(fold.clone());
                        }
                        this.select(Some(id.clone()), e.modifiers().shift || e.modifiers().control, cx);
                    }))
                    .into_any_element(),
            );
            if !folded {
                for child in &node.children {
                    add(this, child, depth + 1, rows, cx);
                }
            }
        }
        if let Some(spec) = &self.design.open {
            add(self, &spec.root, 0, &mut rows, cx);
        }
        v_flex()
            .w(px(250.0))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(line())
            .child(div().px(px(14.0)).pt(px(12.0)).pb(px(6.0)).child(label("Layers")))
            .child(div().id("layers").flex_1().min_h_0().overflow_y_scroll().px(px(6.0)).pb(px(10.0)).children(rows))
    }

    fn canvas(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.design.compare.as_ref().or(self.design.open.as_ref()).cloned();
        let Some((spec, view)) = shown.zip(self.view_now()) else { return div().into_any_element() };
        if self.design.playing {
            window.request_animation_frame();
        }
        let d = &self.design;
        let area = d.bounds.get().size;
        let room = (f32::from(area.width).max(240.0), f32::from(area.height).max(200.0));
        let devices = self.shown_devices();
        let spots = if d.wide {
            arrange(&devices.iter().map(|(_, d)| (d.width as f32, d.height as f32)).collect::<Vec<_>>(), room.0 - 36.0, room.1 - 76.0, if d.zoom > 0.0 { d.zoom } else { 1.0 })
        } else {
            let device = &devices[0].1;
            let fit = ((room.0 - 56.0) / device.width as f32).min((room.1 - 116.0) / device.height as f32);
            vec![(0.0, 0.0, if d.zoom > 0.0 { d.zoom } else { fit })]
        };
        let extent = |axis: fn(&Device, f32) -> f32, at: fn(&(f32, f32, f32)) -> f32| spots.iter().zip(&devices).map(|(s, (_, d))| at(s) + axis(d, s.2)).fold(0.0, f32::max);
        let (wide, tall) = (extent(|d, k| d.width as f32 * k, |s| s.0), extent(|d, k| d.height as f32 * k + HEADER, |s| s.1));
        let start = point(px((room.0 - wide) / 2.0) + d.pan.x, px(((room.1 - 52.0 - tall) / 2.0).max(10.0)) + d.pan.y);
        let scene = Scene { backdrop: d.backdrop, controls: d.controls };
        let art = flow::art(self.library.as_ref());
        let mut frames = vec![];
        let mut drawn: Vec<AnyElement> = vec![];
        for ((index, device), (x, y, scale)) in devices.iter().zip(&spots) {
            let (index, scale) = (*index, *scale);
            let at = start + point(px(*x), px(*y));
            let (w, h) = (device.width as f32 * scale, device.height as f32 * scale);
            frames.push(Frame { device: index, origin: d.bounds.get().origin + at + point(px(0.0), px(HEADER)), scale });
            let marks: Vec<AnyElement> = if d.compare.is_none() && !d.selected.is_empty() {
                let placed = solve(&spec, &self.style, art.assets(), device, &view);
                placed.iter().filter(|p| d.selected.contains(&p.id)).map(|p| self.mark(p, scale, d.selected.len() == 1 && !d.wide, cx).into_any_element()).collect()
            } else {
                vec![]
            };
            let bad = d.findings.iter().filter(|f| f.rule != UNUPLOADED && f.device == device.name && f.severity >= Severity::Warning).map(|f| (&f.rule, &f.node)).collect::<BTreeSet<_>>().len();
            let phone = device.touch && device.width.min(device.height) < 600.0;
            let corner = if device.touch { px((26.0 * scale).clamp(5.0, 26.0)) } else { px(6.0) };
            let title = h_flex()
                .id(("frame-title", index))
                .h(px(HEADER))
                .w(px(w))
                .gap(px(6.0))
                .text_size(px(11.5))
                .text_color(muted())
                .overflow_hidden()
                .whitespace_nowrap()
                .child(icon(glyph(device), 12.0, faint()))
                .child(div().truncate().child(device.name.clone()))
                .when(w > 190.0, |d| d.child(div().text_color(faint()).child(format!("{} × {}", device.width, device.height))))
                .child(div().flex_1())
                .child(if bad == 0 { icon("check-circle", 12.0, hex(GOOD, 0.9)).into_any_element() } else { h_flex().gap(px(3.0)).text_color(hex(WARN, 1.0)).child(icon("warning", 12.0, hex(WARN, 1.0))).child(bad.to_string()).into_any_element() })
                .when(d.wide, |d| {
                    d.cursor_pointer().hover(|s| s.text_color(text())).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(move |this, _, _, cx| this.focus_device(index, cx)))
                });
            let slot = format!("design-{}-{}", if d.compare.is_some() { "before" } else { "now" }, device.name);
            drawn.push(
                v_flex()
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .child(title)
                    .child(
                        div()
                            .relative()
                            .w(px(w))
                            .h(px(h))
                            .child(
                                div()
                                    .absolute()
                                    .inset(px(if phone { -4.0 } else { -1.0 }))
                                    .rounded(corner + px(if phone { 4.0 } else { 1.0 }))
                                    .bg(hex(if phone { 0x0B0C0E } else { 0x2A2D33 }, 1.0))
                                    .border_1()
                                    .border_color(veil(0.14))
                                    .shadow_lg(),
                            )
                            .child(div().absolute().inset_0().child(self.shot(slot, &spec, device, &view, w, f32::from(corner), scene, cx)))
                            .child(div().absolute().inset_0().overflow_hidden().children(marks)),
                    )
                    .into_any_element(),
            );
        }
        d.scale.set(frames.first().map_or(1.0, |f| f.scale));
        *d.frames.borrow_mut() = frames;
        let (bounds, entity) = (d.bounds.clone(), cx.entity().downgrade());
        div()
            .id("stage")
            .key_context("Stage")
            .track_focus(&self.pages.stage_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(hex(0, 0.22))
            // Measure the real space, then fit to it on the next frame.
            .child(canvas(move |b, _, cx| {
                if bounds.replace(b) != b {
                    let entity = entity.clone();
                    cx.defer(move |cx| drop(entity.update(cx, |_, cx| cx.notify())));
                }
            }, |_, _, _, _| {}).absolute().size_full())
            .children(drawn)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                this.pages.stage_focus.focus(window, cx);
                let hit = this.hit(e.position);
                if e.click_count == 2 && this.design.wide && let Some(frame) = this.frame_at(e.position) {
                    return this.focus_device(frame.device, cx);
                }
                let add = e.modifiers.shift || e.modifiers.control;
                this.select(hit.clone(), add, cx);
                if hit.is_some() && !add && this.design.compare.is_none() {
                    let scale = this.frame_at(e.position).map_or(1.0, |f| f.scale);
                    this.design.drag = this.design.open.clone().map(|before| Drag { from: e.position, before, moved: false, resize: false, scale });
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let Some(Drag { from, before, moved, resize, scale }) = &mut this.design.drag else { return };
                let d = e.position - *from;
                if !*moved && f32::from(d.x).abs() + f32::from(d.y).abs() < 5.0 {
                    return;
                }
                *moved = true;
                let (mut spec, resize, k) = (before.clone(), *resize, *scale);
                // Alt moves freely; otherwise positions land on a 4 px grid of movement.
                let grid = if e.modifiers.alt { 1.0 } else { 4.0 };
                let snap = |v: Pixels| ((f32::from(v) / k) as f64 / grid).round() * grid;
                if resize {
                    this.grow(&mut spec, snap(d.x), snap(d.y));
                } else {
                    this.shift(&mut spec, snap(d.x), snap(d.y));
                }
                this.design.open = Some(spec);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(Drag { before, moved: true, .. }) = this.design.drag.take() {
                    // Replay as one undoable edit.
                    if let Some(after) = this.design.open.replace(before) {
                        this.edit(cx, |s| *s = after);
                    }
                }
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                let delta = e.delta.pixel_delta(window.line_height());
                if e.modifiers.control {
                    this.zoom_by((f32::from(delta.y) * 0.003).exp(), cx);
                } else {
                    this.design.pan += delta;
                }
                cx.notify();
            }))
            .child(self.device_dock(cx))
            .child(div().absolute().top(px(16.0)).left(px(14.0)).text_size(px(11.5)).text_color(faint()).child(if d.compare.is_some() { "Last saved version" } else { "" }))
            .into_any_element()
    }

    /// The outline of a selected element, following its rotation's bounding box.
    fn mark(&self, p: &Placed, scale: f32, handle: bool, cx: &mut Context<Self>) -> Div {
        let (accent, r) = (self.accent(), p.outline());
        div()
            .absolute()
            .left(px(r.x as f32 * scale - 1.0))
            .top(px(r.y as f32 * scale - 1.0))
            .w(px(r.w as f32 * scale + 2.0))
            .h(px(r.h as f32 * scale + 2.0))
            .border_1()
            .border_color(hex(accent, 1.0))
            .when(handle, |d| {
                d.child(div().absolute().left(px(-1.0)).top(px(-18.0)).px(px(4.0)).rounded(px(4.0)).bg(hex(accent, 1.0)).text_color(hex(0x101012, 1.0)).text_size(px(10.0)).whitespace_nowrap().child(format!("{} × {}", r.w.round(), r.h.round())))
                    .when(!p.turned(), |d| {
                        d.child(
                            div()
                                .id("resize")
                                .absolute()
                                .right(px(-6.0))
                                .bottom(px(-6.0))
                                .size(px(11.0))
                                .rounded(px(3.0))
                                .bg(hex(accent, 1.0))
                                .border_1()
                                .border_color(hex(0x101012, 0.8))
                                .cursor(CursorStyle::ResizeUpLeftDownRight)
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.design.drag = this.design.open.clone().map(|before| Drag { from: e.position, before, moved: false, resize: true, scale });
                                })),
                        )
                    })
            })
    }

    fn device_dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.design;
        let pick = |id: usize, on: bool, name: SharedString, mark: AnyElement| {
            let tip = name.clone();
            h_flex()
                .id(("device", id))
                .test_support()
                .role(Role::Button)
                .aria_label(name)
                .h(px(28.0))
                .min_w(px(28.0))
                .px(px(6.0))
                .justify_center()
                .rounded(px(9.0))
                .cursor_pointer()
                .when(on, |s| s.bg(veil(0.13)))
                .hover(|s| s.bg(veil(0.09)))
                .child(mark)
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        };
        let tint = |on: bool| if on { text() } else { muted() };
        let rule = || div().w(px(1.0)).h(px(16.0)).mx(px(3.0)).bg(line());
        let groups = ["All", "Phones", "Tablets", "Desktops"];
        let shown = if d.wide && d.zoom <= 0.0 { "Fit".to_string() } else if d.wide { format!("{:.0}%", d.zoom * 100.0) } else { format!("{:.0}%", d.scale.get() * 100.0) };
        div().absolute().bottom(px(12.0)).left_0().right_0().flex().justify_center().child(
            h_flex()
                .p(px(3.0))
                .gap(px(2.0))
                .rounded(px(12.0))
                .bg(hex(POP, 0.94))
                .border_1()
                .border_color(line())
                .shadow_md()
                .occlude()
                .child(pick(100, d.wide, "All devices at once".into(), h_flex().gap(px(6.0)).text_size(px(12.0)).text_color(tint(d.wide)).child(icon("squares-four", 15.0, tint(d.wide))).child("Devices").into_any_element()).on_click(cx.listener(|this, _, _, cx| {
                    (this.design.wide, this.design.zoom, this.design.pan) = (!this.design.wide, 0.0, Point::default());
                    cx.notify();
                })))
                .child(rule())
                .map(|dock| if d.wide {
                    dock.children(groups.into_iter().enumerate().map(|(i, name)| {
                        pick(200 + i, d.group == i, format!("Show {}", name.to_lowercase()).into(), div().text_size(px(12.0)).text_color(tint(d.group == i)).child(name).into_any_element()).on_click(cx.listener(move |this, _, _, cx| {
                            (this.design.group, this.design.zoom, this.design.pan) = (i, 0.0, Point::default());
                            cx.notify();
                        }))
                    }))
                } else {
                    dock.children(Device::presets().into_iter().enumerate().map(|(i, device)| {
                        let on = i == d.device;
                        let size = if device.name.starts_with("Small") { 13.0 } else { 16.0 };
                        let mark = icon(glyph(&device), size, tint(on)).when(device.touch && device.width > device.height, |s| s.with_transformation(Transformation::rotate(percentage(0.25))));
                        pick(i, on, format!("{} · {} × {}", device.name, device.width, device.height).into(), mark.into_any_element()).on_click(cx.listener(move |this, _, _, cx| this.focus_device(i, cx)))
                    }))
                })
                .child(rule())
                .child(pick(300, false, "Zoom out".into(), icon("minus", 12.0, muted()).into_any_element()).on_click(cx.listener(|this, _, _, cx| this.zoom_by(0.8, cx))))
                .child(pick(301, false, "Fit to the canvas".into(), div().min_w(px(34.0)).text_center().text_size(px(12.0)).text_color(muted()).child(shown).into_any_element()).on_click(cx.listener(|this, _, _, cx| {
                    (this.design.zoom, this.design.pan) = (0.0, Point::default());
                    cx.notify();
                })))
                .child(pick(302, false, "Zoom in".into(), icon("plus", 12.0, muted()).into_any_element()).on_click(cx.listener(|this, _, _, cx| this.zoom_by(1.25, cx)))),
        )
    }

    fn stage_tools(&self, spec: &ScreenSpec, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.design;
        let mut moves = false;
        spec.root.walk(&mut |n, _| moves |= !n.motion.is_empty());
        let backdrop = match d.backdrop {
            Backdrop::World => "Backdrop: world",
            Backdrop::Dark => "Backdrop: dark",
            Backdrop::Light => "Backdrop: light",
        };
        h_flex()
            .gap(px(2.0))
            .when(moves, |t| {
                t.child(icon_button("play-motion", if d.playing { "stop" } else { "play" }, if d.playing { "Stop motion" } else { "Play motion" }, d.playing, Box::new(cx.listener(|this, _, _, cx| {
                    this.design.playing = !this.design.playing;
                    this.design.started = std::time::Instant::now();
                    cx.notify();
                }))))
            })
            .child(icon_button("backdrop", "image", backdrop, false, Box::new(cx.listener(|this, _, _, cx| {
                this.design.backdrop = match this.design.backdrop {
                    Backdrop::World => Backdrop::Dark,
                    Backdrop::Dark => Backdrop::Light,
                    Backdrop::Light => Backdrop::World,
                };
                cx.notify();
            }))))
            .child(icon_button("controls", "game-controller", "Roblox's own controls", d.controls, Box::new(cx.listener(|this, _, _, cx| {
                this.design.controls = !this.design.controls;
                cx.notify();
            }))))
            .child(icon_button("show-layers", "stack", "Layers", d.layers, Box::new(cx.listener(|this, _, _, cx| {
                this.design.layers = !this.design.layers;
                cx.notify();
            }))))
            .child(icon_button("show-inspector", "sliders-horizontal", "Inspector", d.inspector, Box::new(cx.listener(|this, _, _, cx| {
                this.design.inspector = !this.design.inspector;
                cx.notify();
            }))))
    }

    fn findings_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut groups: Vec<(&Finding, usize)> = vec![];
        for f in self.design.findings.iter().filter(|f| f.severity >= Severity::Warning && f.rule != UNUPLOADED) {
            match groups.iter_mut().find(|(g, _)| g.rule == f.rule && g.node == f.node) {
                Some((_, n)) => *n += 1,
                None => groups.push((f, 1)),
            }
        }
        groups.sort_by_key(|(f, _)| std::cmp::Reverse(f.severity));
        let count = groups.len();
        v_flex()
            .flex_none()
            .max_h(px(168.0))
            .border_t_1()
            .border_color(line())
            .child(
                h_flex()
                    .id("issues-head")
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.design.issues = !this.design.issues;
                        cx.notify();
                    }))
                    .h(px(36.0))
                    .px(px(14.0))
                    .gap(px(7.0))
                    .child(icon(if count == 0 { "seal-check" } else { "warning" }, 15.0, hex(if count == 0 { GOOD } else { WARN }, 1.0)))
                    .child(div().text_size(px(12.5)).child(if count == 0 { format!("No static problems on {} devices", Device::presets().len()) } else { format!("{count} to look at") }))
                    .child(div().flex_1())
                    .when(count > 0, |d| {
                        d.child(button("fix", Some("sparkle"), "Ask agent to fix", Kind::Ghost, true, Box::new(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_to_fix(window, cx);
                        }))))
                    }),
            )
            .when(count > 0 && self.design.issues, |d| {
                d.child(div().id("findings").flex_1().min_h_0().overflow_y_scroll().px(px(8.0)).pb(px(8.0)).children(groups.into_iter().enumerate().map(|(i, (f, n))| {
                    let (node, device, state) = (f.node.clone(), f.device.clone(), f.state.clone());
                    h_flex()
                        .id(("finding", i))
                        .px(px(7.0))
                        .py(px(4.0))
                        .gap(px(8.0))
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(veil(0.06)))
                        .text_size(px(12.5))
                        .child(div().size(px(6.0)).flex_none().rounded_full().bg(hex(if f.severity == Severity::Error { BAD } else { WARN }, 1.0)))
                        .child(div().flex_none().w(px(150.0)).truncate().child(plain(&f.rule)))
                        .child(div().flex_none().max_w(px(170.0)).truncate().text_color(muted()).child(f.node.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_color(faint()).child(f.observed.clone()))
                        .child(div().flex_none().text_color(faint()).child(if n > 1 { format!("{n} cases") } else { f.device.clone() }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Shows the problem where it happens.
                            if let Some(i) = Device::presets().iter().position(|d| d.name == device) {
                                this.focus_device(i, cx);
                            }
                            if let Some(i) = this.design.open.as_ref().and_then(|s| View::reachable(s).iter().position(|v| v.label == state)) {
                                this.design.view = i;
                            }
                            this.select(Some(node.clone()), false, cx);
                        }))
                })))
            })
    }

    /// Hands exact findings to the agent. The person still sends the message.
    pub fn ask_to_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = &self.design.open else { return };
        let mut lines: Vec<String> = self.design.findings.iter().filter(|f| f.severity >= Severity::Warning).map(|f| format!("- {} on {} ({}, {}): {}", f.rule, f.node, f.device, f.state, f.observed)).collect();
        lines.truncate(30);
        let text = format!("Fix these problems in screen \"{}\". Read it with get_screen, change only what is needed, and submit one new draft.\n{}", spec.screen_id, lines.join("\n"));
        if self.design.dirty {
            self.save_design(cx);
        }
        self.composer.update(cx, |c, cx| {
            c.set_value(text, window, cx);
            c.focus(window, cx);
        });
        self.go(Page::Chat, cx);
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let tabs = [Tab::Properties, Tab::Style, Tab::History];
        let at = tabs.iter().position(|t| *t == self.design.tab).unwrap_or(0);
        let body = match self.design.tab {
            Tab::Properties => self.properties(cx),
            Tab::Style => self.style_panel(cx),
            Tab::History => self.history_panel(cx),
        };
        v_flex()
            .w(px(316.0))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(line())
            .child(div().p(px(10.0)).child(segments("inspector", &["Properties", "Style", "History"], at, 296.0, move |i, _, cx| entity.update(cx, |this, cx| { this.design.tab = tabs[i]; cx.notify() }))))
            .child(div().id("inspector-body").flex_1().min_h_0().overflow_y_scroll().px(px(12.0)).pb(px(16.0)).child(body))
    }

    fn use_style(&mut self, style: StyleProfile, cx: &mut Context<Self>) {
        let Some(w) = &self.project else { return };
        if let Err(e) = w.save_style(&style) {
            return self.toast(e, true, cx);
        }
        self.style = style;
        self.recheck();
        cx.notify();
    }

    fn style_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.style;
        v_flex()
            .gap(px(12.0))
            .child(v_flex().child(div().font_weight(FontWeight::SEMIBOLD).child(s.name.clone())).child(small(s.art_direction.clone())))
            .child(label("Profiles"))
            .children(StyleProfile::presets().into_iter().map(|p| {
                let on = p.id == s.id;
                let swatches: Vec<_> = ["background", "surface", "primary", "accent", "text"].iter().filter_map(|n| rovora_design::value::parse_hex(p.colors.get(*n)?)).collect();
                h_flex()
                    .id(SharedString::from(format!("style-{}", p.id)))
                    .p(px(9.0))
                    .gap(px(9.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if on { hex(self.accent(), 0.7) } else { line() })
                    .hover(|s| s.bg(veil(0.06)))
                    .child(div().flex().children(swatches.into_iter().map(|c| div().w(px(12.0)).h(px(20.0)).bg(rgb8(c, 1.0)))))
                    .child(div().text_size(px(13.0)).child(p.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.use_style(p.clone(), cx)))
            }))
            .child(label("Colour tokens"))
            .children(s.colors.iter().filter_map(|(name, value)| {
                Some(h_flex().gap(px(8.0)).text_size(px(12.5)).child(div().size(px(18.0)).rounded(px(6.0)).border_1().border_color(veil(0.16)).bg(rgb8(rovora_design::value::parse_hex(value)?, 1.0))).child(div().flex_1().child(name.clone())).child(div().font_family(MONO).text_size(px(11.5)).text_color(faint()).child(value.clone())))
            }))
            .child(label("Type and spacing"))
            .children([("Text", &s.text), ("Space", &s.space), ("Radius", &s.radius)].into_iter().map(|(n, m)| {
                h_flex().items_start().gap(px(8.0)).child(div().w(px(52.0)).flex_none().text_size(px(12.5)).text_color(muted()).child(n)).child(div().min_w_0().font_family(MONO).text_size(px(11.5)).text_color(faint()).child(m.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join("  ")))
            }))
            .into_any_element()
    }

    fn history_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(w), Some(spec)) = (&self.project, &self.design.open) else { return div().into_any_element() };
        let versions = w.history(&spec.screen_id);
        if versions.is_empty() {
            return v_flex().pt(px(30.0)).items_center().gap(px(6.0)).child(icon("clock-counter-clockwise", 20.0, faint())).child(small("Earlier versions appear after you save")).into_any_element();
        }
        v_flex()
            .gap(px(10.0))
            .children(versions.into_iter().take(12).map(|old| {
                let restore = old.clone();
                card().p(px(8.0)).gap(px(8.0)).child(self.preview(format!("old-{}", old.revision), &old, 236.0, cx)).child(h_flex().justify_between().child(small(format!("Revision {}", old.revision))).child(button(
                    ("restore", old.revision as usize), None, "Restore", Kind::Plain, true,
                    Box::new(cx.listener(move |this, _, _, cx| {
                        let old = restore.clone();
                        this.edit(cx, |s| {
                            let revision = s.revision;
                            *s = old;
                            s.revision = revision;
                        });
                    })),
                )))
            }))
            .into_any_element()
    }

    /// The approval sheet: exactly what will change, where, and which edits are being kept.
    pub fn pending_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.design.pending.as_ref()?;
        let place = self.target.as_ref().map(|t| t.place_name.clone()).unwrap_or_default();
        let (ops, conflicts) = (&p.change.ops, &p.change.conflicts);
        let count = |kind: &str| ops.iter().filter(|o| o.summary().starts_with(kind)).count();
        let (new, gone) = (count("Create"), count("Delete"));
        let parts: Vec<String> = [(new, "added"), (ops.len() - new - gone, "changed"), (gone, "removed")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{n} {w}")).collect();
        let body = pop()
            .w(px(600.0))
            .max_h(px(620.0))
            .child(v_flex().p(px(20.0)).pb(px(12.0)).gap(px(3.0)).child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(format!("Apply {} to {place}?", p.spec.title))).child(small(if parts.is_empty() { "Nothing else needs to change.".to_string() } else { format!("{} in StarterGui. RoVora can undo this and keeps edits made in Studio.", parts.join(", ")) })))
            .when(!conflicts.is_empty(), |d| {
                d.child(v_flex().px(px(20.0)).pb(px(12.0)).gap(px(6.0)).child(label(format!("{} edited in both places", conflicts.len()))).children(conflicts.iter().take(12).enumerate().map(|(i, c)| {
                    let key = (c.id.clone(), c.field.clone());
                    let mine = p.choices.get(&key) == Some(&Resolution::UseDesign);
                    let entity = cx.entity();
                    h_flex()
                        .gap(px(10.0))
                        .p(px(9.0))
                        .rounded(px(10.0))
                        .bg(hex(WARN, 0.08))
                        .child(v_flex().flex_1().min_w_0().child(div().text_size(px(13.0)).truncate().child(format!("{} · {}", c.id, c.field))).child(div().truncate().font_family(MONO).text_size(px(11.0)).text_color(muted()).child(format!("Studio {} · design {}", c.current, c.desired))))
                        .map(|d| if c.can_override {
                            const IDS: [&str; 12] = ["c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11"];
                            d.child(segments(IDS[i], &["Keep Studio", "Use design"], mine as usize, 176.0, move |pick, _, cx| {
                                let key = key.clone();
                                entity.update(cx, |this, cx| {
                                    let Some(p) = &this.design.pending else { return };
                                    let mut choices = p.choices.clone();
                                    choices.insert(key, if pick == 1 { Resolution::UseDesign } else { Resolution::KeepStudio });
                                    this.review_change(choices, cx);
                                })
                            }))
                        } else {
                            d.child(small("Kept as is"))
                        })
                })))
            })
            .child(
                div().id("ops").flex_1().min_h_0().overflow_y_scroll().mx(px(20.0)).p(px(8.0)).rounded(px(12.0)).bg(hex(0, 0.28)).children(ops.iter().take(400).map(|op| {
                    let line_ = op.summary();
                    let (glyph, tint) = if line_.starts_with("Create") { ("plus", GOOD) } else if line_.starts_with("Delete") { ("minus", BAD) } else { ("pencil-simple", WARN) };
                    h_flex().h(px(22.0)).gap(px(8.0)).text_size(px(12.0)).child(icon(glyph, 11.0, hex(tint, 1.0))).child(div().w(px(170.0)).flex_none().truncate().text_color(muted()).child(op.id().to_string())).child(div().min_w_0().truncate().child(line_))
                })),
            )
            .child(
                h_flex()
                    .p(px(16.0))
                    .gap(px(8.0))
                    .child(div().flex_1().font_family(MONO).text_size(px(11.0)).text_color(faint()).child(format!("change {}", &p.change.hash[..12])))
                    .child(button("cancel-apply", None, "Cancel", Kind::Ghost, true, Box::new(cx.listener(|this, _, _, cx| {
                        this.design.pending = None;
                        cx.notify();
                    }))))
                    .child(button("apply", None, format!("Apply to {place}"), Kind::Primary, !ops.is_empty(), Box::new(cx.listener(|this, _, _, cx| this.apply_pending(cx))))),
            );
        Some(self.modal("apply-sheet", body, cx))
    }

    pub fn not_covered() -> impl Iterator<Item = (&'static str, &'static str)> {
        NOT_COVERED.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::arrange;

    #[test]
    fn every_device_fits_without_touching() {
        let sizes: Vec<(f32, f32)> = rovora_design::Device::presets().iter().map(|d| (d.width as f32, d.height as f32)).collect();
        for (w, h) in [(1500.0, 800.0), (700.0, 900.0), (420.0, 500.0)] {
            let boxes: Vec<_> = arrange(&sizes, w, h, 1.0).into_iter().zip(&sizes).map(|((x, y, k), s)| (x, y, x + s.0 * k, y + s.1 * k + super::HEADER)).collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(a.0 >= -0.1 && a.2 <= w + 0.5 && a.3 <= h + 0.5, "{a:?} in {w} by {h}");
                for b in &boxes[i + 1..] {
                    assert!(a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1, "{a:?} touches {b:?}");
                }
            }
        }
    }
}
