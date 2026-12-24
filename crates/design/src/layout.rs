//! A synthetic model of Roblox's UI layout, used for the canvas and for static checks.
//!
//! It is an approximation: text is shaped with Studio's fonts when Studio is installed and estimated otherwise. Results from here are always
//! labelled "synthetic". Studio measurements come from `lua/measure.luau` instead.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    compiler::Values,
    schema,
    spec::{Action, AssetMap, MotionKind, Node, ScreenSpec, resolve_prop},
    style::StyleProfile,
    value::PropValue,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    pub fn area(&self) -> f64 {
        self.w * self.h
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub name: String,
    pub width: f64,
    pub height: f64,
    /// Left, top, right, bottom space Roblox reserves (top bar, notch, home bar).
    pub insets: [f64; 4],
    pub touch: bool,
}

impl Device {
    fn new(name: &str, width: f64, height: f64, insets: [f64; 4], touch: bool) -> Self {
        Self { name: name.into(), width, height, insets, touch }
    }
    /// Editable defaults. The 58 px top inset is Roblox's current top bar.
    pub fn presets() -> Vec<Device> {
        vec![
            Self::new("Small phone", 667.0, 375.0, [0.0, 58.0, 0.0, 0.0], true),
            Self::new("Large phone", 932.0, 430.0, [59.0, 58.0, 59.0, 21.0], true),
            Self::new("Tablet", 1180.0, 820.0, [0.0, 58.0, 0.0, 20.0], true),
            Self::new("Tablet portrait", 820.0, 1180.0, [0.0, 58.0, 0.0, 20.0], true),
            Self::new("Small desktop", 1366.0, 768.0, [0.0, 58.0, 0.0, 0.0], false),
            Self::new("Desktop", 1920.0, 1080.0, [0.0, 58.0, 0.0, 0.0], false),
            Self::new("Ultrawide", 2560.0, 1080.0, [0.0, 58.0, 0.0, 0.0], false),
            Self::new("Phone portrait", 390.0, 844.0, [0.0, 58.0, 0.0, 34.0], true),
        ]
    }
    /// The part of the screen a ScreenGui covers for its ScreenInsets value, as Roblox reports it in play.
    /// Only `CoreUISafeInsets` leaves the top bar free; `DeviceSafeInsets` avoids just the notch and home bar.
    pub fn area(&self, insets: &str) -> Rect {
        let [l, t, r, b] = self.insets;
        match insets {
            "None" => Rect::new(0.0, 0.0, self.width, self.height),
            "DeviceSafeInsets" => Rect::new(l, 0.0, (self.width - l - r).max(1.0), (self.height - b).max(1.0)),
            // The first 164 px hold Roblox's own buttons.
            "TopbarSafeInsets" => Rect::new(l + 164.0, 0.0, (self.width - l - r - 164.0).max(1.0), t),
            _ => self.safe_area(),
        }
    }

    pub fn safe_area(&self) -> Rect {
        let [l, t, r, b] = self.insets;
        Rect::new(l, t, (self.width - l - r).max(1.0), (self.height - t - b).max(1.0))
    }
}

/// Which screen state is shown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub label: String,
    pub show: BTreeSet<String>,
    /// Toggle keys flipped away from their default.
    pub flipped: BTreeSet<String>,
    /// Button id → interaction state.
    pub states: BTreeMap<String, String>,
    /// Seconds into the screen's loops; `None` shows everything at rest.
    #[serde(default)]
    pub time: Option<f64>,
}

impl View {
    /// The states a person can reach: closed, then each panel opened.
    pub fn reachable(spec: &ScreenSpec) -> Vec<View> {
        let mut views = vec![View { label: "Closed".into(), ..Default::default() }];
        let mut seen = BTreeSet::new();
        for binding in &spec.bindings {
            if let Action::Show { target } | Action::ToggleVisible { target } = &binding.action
                && spec.root.find(target).is_some_and(|n| n.props.get("Visible") == Some(&false.into()))
                && seen.insert(target)
            {
                let name = spec.root.find(target).map(Node::instance_name).unwrap_or_default();
                views.push(View { label: format!("{name} open"), show: BTreeSet::from([target.clone()]), ..Default::default() });
            }
        }
        if views.len() == 1 {
            views[0].label = "Default".into();
        }
        views
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextFit {
    pub needed: (f64, f64),
    pub fits: bool,
    pub size: f64,
    /// What each line holds after wrapping and truncation.
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: [u8; 3],
    pub width: f64,
    pub clear: f64,
    /// Follows the letters instead of the box.
    pub text: bool,
    pub join: String,
}

/// `[a, b, c, d, e, f]`: x' = ax + cy + e, y' = bx + dy + f.
pub type Turn = [f64; 6];
const STILL: Turn = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn turned(by: &Turn, x: f64, y: f64) -> (f64, f64) {
    (by[0] * x + by[2] * y + by[4], by[1] * x + by[3] * y + by[5])
}

#[derive(Clone, Debug)]
pub struct Placed {
    pub id: String,
    pub parent: Option<String>,
    pub class: String,
    pub name: String,
    pub rect: Rect,
    /// Visible part after clipping by ancestors and the device.
    pub clip: Rect,
    /// Set when an ancestor scrolls, so being outside `clip` is expected.
    pub in_scroller: bool,
    pub props: Values,
    pub corner: f64,
    pub strokes: Vec<Stroke>,
    pub gradient: Option<(Vec<(f64, u8, u8, u8)>, f64)>,
    /// The gradient's transparency stops and offset.
    pub fade: (Vec<(f64, f64)>, [f64; 2]),
    /// Where ancestors let this draw. Outlines reach past `rect` into it.
    pub window: Rect,
    /// Rotation of this and its ancestors.
    pub turn: Turn,
    /// Product of the UIScales above and on this element.
    pub scale: f64,
    pub text: Option<TextFit>,
    pub canvas: Option<(f64, f64)>,
}

impl Placed {
    /// Whether a point on screen falls on the visible part, rotation included.
    pub fn covers(&self, x: f64, y: f64) -> bool {
        let [a, b, c, d, e, f] = self.turn;
        let det = a * d - b * c;
        let (x, y) = (x - e, y - f);
        self.clip.contains((d * x - c * y) / det, (a * y - b * x) / det)
    }
    /// The box around the element as drawn, rotation included.
    pub fn outline(&self) -> Rect {
        let r = self.rect;
        let at = [(r.x, r.y), (r.right(), r.y), (r.x, r.bottom()), (r.right(), r.bottom())].map(|(x, y)| turned(&self.turn, x, y));
        let (x, y) = at.iter().fold((f64::MAX, f64::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
        let (right, bottom) = at.iter().fold((f64::MIN, f64::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
        Rect::new(x, y, right - x, bottom - y)
    }
    pub fn turned(&self) -> bool {
        self.turn != STILL
    }
    pub fn number(&self, name: &str, default: f64) -> f64 {
        self.props.get(name).and_then(PropValue::as_number).unwrap_or(default)
    }
    pub fn color(&self, name: &str) -> Option<[u8; 3]> {
        self.props.get(name).and_then(PropValue::as_color)
    }
    pub fn string(&self, name: &str) -> &str {
        self.props.get(name).and_then(PropValue::as_text).unwrap_or_default()
    }
    pub fn item(&self, name: &str) -> &str {
        self.props.get(name).and_then(PropValue::enum_item).unwrap_or_default()
    }
}

struct Resolved<'a> {
    node: &'a Node,
    props: Values,
    kids: Vec<Resolved<'a>>,
    /// Extra size from a pulse.
    grow: f64,
}

impl Resolved<'_> {
    fn own_scale(&self) -> f64 {
        self.part("UIScale").map_or(1.0, |k| k.num("Scale", 1.0)) * self.grow
    }
    fn part(&self, class: &str) -> Option<&Resolved<'_>> {
        self.kids.iter().find(|k| k.node.class == class)
    }
    fn num(&self, name: &str, default: f64) -> f64 {
        self.props.get(name).and_then(PropValue::as_number).unwrap_or(default)
    }
    fn flag(&self, name: &str, default: bool) -> bool {
        self.props.get(name).and_then(PropValue::as_bool).unwrap_or(default)
    }
    fn item(&self, name: &str) -> &str {
        self.props.get(name).and_then(PropValue::enum_item).unwrap_or_default()
    }
    fn udim2(&self, name: &str) -> [f64; 4] {
        if let Some(PropValue::UDim2(v)) = self.props.get(name) { *v } else { [0.0; 4] }
    }
    fn udim(&self, name: &str) -> [f64; 2] {
        if let Some(PropValue::UDim(v)) = self.props.get(name) { *v } else { [0.0; 2] }
    }
    fn vec2(&self, name: &str, default: [f64; 2]) -> [f64; 2] {
        if let Some(PropValue::Vector2(v)) = self.props.get(name) { *v } else { default }
    }
    fn objects(&self) -> Vec<&Resolved<'_>> {
        self.kids.iter().filter(|k| schema::is_gui_object(&k.node.class) && k.flag("Visible", true)).collect()
    }
}

struct Solver {
    out: Vec<Placed>,
}

/// Average glyph width relative to text size. Heavier display faces run wider.
fn glyph_width(font: &str) -> f64 {
    match font {
        "RobotoMono" => 0.60,
        "FredokaOne" | "LuckiestGuy" | "GothamBlack" | "MontserratBold" => 0.60,
        "Oswald" | "Bangers" => 0.43,
        f if f.contains("Bold") => 0.55,
        _ => 0.51,
    }
}

pub fn plain_text(text: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in text.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// The width of one line, and the height one line takes.
fn line_width(text: &str, size: f64, font: &str) -> f64 {
    match crate::fonts::get(font) {
        Some(f) => f.width(text, size),
        None => text.chars().count() as f64 * size * glyph_width(font),
    }
}

fn break_lines(text: &str, size: f64, font: &str, wrap: Option<f64>) -> Vec<String> {
    let mut lines = vec![];
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            if wrap.is_some_and(|max| !line.is_empty() && line_width(&format!("{line}{}", word.trim_end()), size, font) > max + 0.01) {
                lines.push(line.trim_end().to_string());
                line.clear();
            }
            line.push_str(word);
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

fn measure_lines(lines: &[String], size: f64, font: &str, line: f64) -> (f64, f64) {
    let slack = if crate::fonts::get(font).is_some() { 1.0 } else { 1.05 };
    (lines.iter().map(|l| line_width(l, size, font)).fold(0.0, f64::max), lines.len() as f64 * size * line.max(1.0) * slack)
}

fn fit_text(r: &Resolved, w: f64, h: f64, scale: f64) -> Option<TextFit> {
    if !schema::has_text(&r.node.class) {
        return None;
    }
    let raw = r.props.get("Text").and_then(PropValue::as_text).unwrap_or("Label");
    if raw.is_empty() {
        return None;
    }
    let text = if r.flag("RichText", false) { plain_text(raw) } else { raw.to_string() };
    let font = r.item("Font").to_string();
    let line = r.num("LineHeight", 1.0);
    let scaled = r.flag("TextScaled", false);
    let wrap = (scaled || r.flag("TextWrapped", false)).then_some(w.max(1.0));
    if scaled {
        let limit = r.part("UITextSizeConstraint");
        let max = limit.map_or(100.0, |l| l.num("MaxTextSize", 100.0));
        let min = limit.map_or(1.0, |l| l.num("MinTextSize", 1.0));
        let (mut size, mut lines, mut needed);
        size = max;
        loop {
            lines = break_lines(&text, size, &font, wrap);
            needed = measure_lines(&lines, size, &font, line);
            if size <= min || needed.0 <= w && needed.1 <= h {
                break;
            }
            size = (size - 1.0).max(min);
        }
        return Some(TextFit { needed, fits: needed.0 <= w + 1.0 && needed.1 <= h + 1.0, size, lines });
    }
    let size = r.num("TextSize", 8.0) * scale;
    let mut lines = break_lines(&text, size, &font, wrap);
    let needed = measure_lines(&lines, size, &font, line);
    // Truncation makes a too-long label a deliberate choice, but not a too-tall one.
    let width_ok = needed.0 <= w + 1.0 || matches!(r.item("TextTruncate"), "AtEnd" | "SplitWord");
    if needed.0 > w + 1.0 && r.item("TextTruncate") != "" && r.item("TextTruncate") != "None" {
        for l in lines.iter_mut().filter(|l| line_width(l, size, &font) > w) {
            while !l.is_empty() && line_width(&format!("{l}…"), size, &font) > w {
                l.pop();
            }
            l.push('…');
        }
    }
    Some(TextFit { needed, fits: width_ok && needed.1 <= h + 1.0, size, lines })
}

impl Solver {
    fn padding(r: &Resolved, w: f64, h: f64, s: f64) -> [f64; 4] {
        let Some(p) = r.part("UIPadding") else { return [0.0; 4] };
        let side = |name: &str, basis: f64| {
            let u = p.udim(name);
            u[0] * basis + u[1] * s
        };
        [side("PaddingLeft", w), side("PaddingTop", h), side("PaddingRight", w), side("PaddingBottom", h)]
    }

    /// Size of an object given its parent's content box.
    fn size(r: &Resolved, pw: f64, ph: f64, s: f64) -> (f64, f64) {
        let u = r.udim2("Size");
        let own = r.own_scale();
        let (mut w, mut h) = ((u[0] * pw + u[1] * s) * own, (u[2] * ph + u[3] * s) * own);
        let auto = r.item("AutomaticSize");
        if matches!(auto, "X" | "Y" | "XY") {
            let (cw, ch) = Self::content(r, w, h, s * own);
            if auto.contains('X') {
                w = w.max(cw);
            }
            if auto.contains('Y') {
                h = h.max(ch);
            }
        }
        if let Some(limit) = r.part("UISizeConstraint") {
            let (min, max) = (limit.vec2("MinSize", [0.0; 2]), limit.vec2("MaxSize", [1e9; 2]));
            let k = s * own;
            w = w.min(max[0] * k).max(min[0] * k);
            h = h.min(max[1] * k).max(min[1] * k);
        }
        if let Some(aspect) = r.part("UIAspectRatioConstraint") {
            let ratio = aspect.num("AspectRatio", 1.0);
            if aspect.item("AspectType") == "ScaleWithParentSize" {
                if aspect.item("DominantAxis") == "Height" { w = h * ratio } else { h = w / ratio }
            } else if w / h.max(1e-6) > ratio {
                w = h * ratio;
            } else {
                h = w / ratio;
            }
        }
        (w.max(0.0), h.max(0.0))
    }

    /// Space the children (or text) need, including padding.
    fn content(r: &Resolved, w: f64, h: f64, s: f64) -> (f64, f64) {
        let pad = Self::padding(r, w, h, s);
        let (iw, ih) = ((w - pad[0] - pad[2]).max(0.0), (h - pad[1] - pad[3]).max(0.0));
        let (mut cw, mut ch) = (0.0f64, 0.0f64);
        for (_, rect) in Self::arrange(r, Rect::new(0.0, 0.0, iw, ih), s) {
            cw = cw.max(rect.right());
            ch = ch.max(rect.bottom());
        }
        if schema::has_text(&r.node.class) {
            let mut text = fit_text(r, if r.item("AutomaticSize").contains('X') { 1e9 } else { iw }, 1e9, s).map_or((0.0, 0.0), |t| t.needed);
            text.0 += 2.0;
            cw = cw.max(text.0);
            ch = ch.max(text.1);
        }
        (cw + pad[0] + pad[2], ch + pad[1] + pad[3])
    }

    /// Positions visible children inside a content box.
    fn arrange<'a>(r: &'a Resolved<'a>, area: Rect, s: f64) -> Vec<(&'a Resolved<'a>, Rect)> {
        let mut kids = r.objects();
        let align = |item: &str, free: f64| match item {
            "Center" => free / 2.0,
            "Right" | "Bottom" => free,
            _ => 0.0,
        };
        if let Some(list) = r.part("UIListLayout") {
            kids.sort_by(|a, b| a.num("LayoutOrder", 0.0).total_cmp(&b.num("LayoutOrder", 0.0)));
            let row = list.item("FillDirection") == "Horizontal";
            let gap = list.udim("Padding");
            let main = if row { area.w } else { area.h };
            let gap = gap[0] * main + gap[1] * s;
            let sizes: Vec<(f64, f64)> = kids.iter().map(|k| Self::size(k, area.w, area.h, s)).collect();
            let along = |z: &(f64, f64)| if row { z.0 } else { z.1 };
            let across = |z: &(f64, f64)| if row { z.1 } else { z.0 };
            let mut lines: Vec<Vec<usize>> = vec![vec![]];
            let mut used = 0.0;
            for (i, z) in sizes.iter().enumerate() {
                let line = lines.last_mut().expect("starts with one line");
                if list.flag("Wraps", false) && !line.is_empty() && used + gap + along(z) > main + 0.5 {
                    lines.push(vec![i]);
                    used = along(z);
                } else {
                    used += along(z) + if line.is_empty() { 0.0 } else { gap };
                    line.push(i);
                }
            }
            let thick = |line: &Vec<usize>| line.iter().map(|i| across(&sizes[*i])).fold(0.0, f64::max);
            let total: f64 = lines.iter().map(thick).sum::<f64>() + gap * (lines.len().max(1) - 1) as f64;
            let (main_align, cross_align) = if row {
                (list.item("HorizontalAlignment"), list.item("VerticalAlignment"))
            } else {
                (list.item("VerticalAlignment"), list.item("HorizontalAlignment"))
            };
            let mut cross = align(cross_align, if row { area.h } else { area.w } - total);
            let mut out = vec![];
            for line in &lines {
                let length: f64 = line.iter().map(|i| along(&sizes[*i])).sum::<f64>() + gap * line.len().saturating_sub(1) as f64;
                let mut at = align(main_align, main - length);
                let depth = thick(line);
                for i in line {
                    let z = sizes[*i];
                    let off = cross + align(cross_align, depth - across(&z));
                    let (x, y) = if row { (at, off) } else { (off, at) };
                    out.push((kids[*i], Rect::new(area.x + x, area.y + y, z.0, z.1)));
                    at += along(&z) + gap;
                }
                cross += depth + gap;
            }
            return out;
        }
        if let Some(grid) = r.part("UIGridLayout") {
            kids.sort_by(|a, b| a.num("LayoutOrder", 0.0).total_cmp(&b.num("LayoutOrder", 0.0)));
            let cell = match grid.props.get("CellSize") {
                Some(PropValue::UDim2(v)) => *v,
                _ => [0.0, 100.0, 0.0, 100.0],
            };
            let gap = match grid.props.get("CellPadding") {
                Some(PropValue::UDim2(v)) => *v,
                _ => [0.0, 5.0, 0.0, 5.0],
            };
            let (cw, ch) = (cell[0] * area.w + cell[1] * s, cell[2] * area.h + cell[3] * s);
            let (gx, gy) = (gap[0] * area.w + gap[1] * s, gap[2] * area.h + gap[3] * s);
            let across = grid.item("FillDirection") != "Vertical";
            let room = if across { (area.w + gx + 0.5) / (cw + gx).max(1.0) } else { (area.h + gy + 0.5) / (ch + gy).max(1.0) };
            let mut per = (room.floor() as usize).max(1);
            let max = grid.num("FillDirectionMaxCells", 0.0) as usize;
            if max > 0 {
                per = per.min(max);
            }
            let lines = kids.len().div_ceil(per);
            let extent = |n: usize, size: f64, gap: f64| n as f64 * size + n.saturating_sub(1) as f64 * gap;
            return kids
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    let (line, slot) = (i / per, i % per);
                    let in_line = if line + 1 == lines { kids.len() - line * per } else { per };
                    let (col, row, cols, rows) = if across { (slot, line, in_line, lines) } else { (line, slot, lines, in_line) };
                    let x = align(grid.item("HorizontalAlignment"), area.w - extent(cols, cw, gx)) + col as f64 * (cw + gx);
                    let y = align(grid.item("VerticalAlignment"), area.h - extent(rows, ch, gy)) + row as f64 * (ch + gy);
                    (*k, Rect::new(area.x + x, area.y + y, cw, ch))
                })
                .collect();
        }
        kids.into_iter()
            .map(|k| {
                let (w, h) = Self::size(k, area.w, area.h, s);
                let (p, anchor) = (k.udim2("Position"), k.vec2("AnchorPoint", [0.0; 2]));
                let x = area.x + p[0] * area.w + p[1] * s - anchor[0] * w;
                let y = area.y + p[2] * area.h + p[3] * s - anchor[1] * h;
                (k, Rect::new(x, y, w, h))
            })
            .collect()
    }

    fn place(&mut self, r: &Resolved, parent: Option<&str>, rect: Rect, clip: Rect, s: f64, in_scroller: bool, turn: Turn) {
        let s = s * r.own_scale();
        let pad = Self::padding(r, rect.w, rect.h, s);
        let (iw, ih) = ((rect.w - pad[0] - pad[2]).max(0.0), (rect.h - pad[1] - pad[3]).max(0.0));
        let scroller = r.node.class == "ScrollingFrame";
        let mut area = Rect::new(rect.x + pad[0], rect.y + pad[1], iw, ih);
        let mut canvas = None;
        if scroller {
            let c = r.udim2("CanvasSize");
            let (mut cw, mut ch) = (c[0] * rect.w + c[1] * s, c[2] * rect.h + c[3] * s);
            let auto = r.item("AutomaticCanvasSize");
            let (nw, nh) = Self::content(r, rect.w, rect.h, s);
            if auto.contains('X') {
                cw = cw.max(nw);
            }
            if auto.contains('Y') {
                ch = ch.max(nh);
            }
            // Roblox's default scroll bar lies over the content and takes no room from it.
            area.h = area.h.max(ch - pad[1] - pad[3]);
            canvas = Some((cw.max(rect.w), ch.max(rect.h)));
        }
        let corner = r.part("UICorner").map_or(0.0, |c| {
            let u = if c.props.contains_key("CornerRadius") { c.udim("CornerRadius") } else { [0.0, 8.0] };
            (u[0] * rect.w.min(rect.h) + u[1] * s).clamp(0.0, rect.w.min(rect.h) / 2.0)
        });
        let text_class = schema::has_text(&r.node.class);
        let strokes = r.kids.iter().filter(|k| k.node.class == "UIStroke").map(|k| Stroke {
            color: k.props.get("Color").and_then(PropValue::as_color).unwrap_or([0, 0, 0]),
            width: k.num("Thickness", 1.0) * s,
            clear: k.num("Transparency", 0.0),
            text: text_class && k.item("ApplyStrokeMode") != "Border",
            join: k.item("LineJoinMode").to_string(),
        });
        let strokes = strokes.collect();
        let spin = r.num("Rotation", 0.0).to_radians();
        let turn = if spin == 0.0 {
            turn
        } else {
            let ((sin, cos), (cx, cy)) = (spin.sin_cos(), (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
            let (ox, oy) = turned(&turn, cx - cos * cx + sin * cy, cy - sin * cx - cos * cy);
            let [a, b, c, d, ..] = turn;
            [a * cos + c * sin, b * cos + d * sin, c * cos - a * sin, d * cos - b * sin, ox, oy]
        };
        let fade = r.part("UIGradient").filter(|g| g.flag("Enabled", true)).map_or((vec![], [0.0; 2]), |g| {
            let stops = if let Some(PropValue::Numbers(n)) = g.props.get("Transparency") { n.clone() } else { vec![] };
            (stops, g.vec2("Offset", [0.0; 2]))
        });
        let gradient = r.part("UIGradient").filter(|g| g.flag("Enabled", true)).and_then(|g| match g.props.get("Color") {
            Some(PropValue::Colors(c)) => Some((c.clone(), g.num("Rotation", 0.0))),
            _ if !g.props.contains_key("Transparency") => None,
            _ => Some((vec![(0.0, 255, 255, 255), (1.0, 255, 255, 255)], g.num("Rotation", 0.0))),
        });
        self.out.push(Placed {
            id: r.node.id.clone(),
            parent: parent.map(Into::into),
            class: r.node.class.clone(),
            name: r.node.instance_name(),
            rect,
            clip: clip.intersect(&rect),
            in_scroller,
            props: r.props.clone(),
            corner,
            strokes,
            gradient,
            fade,
            window: clip,
            turn,
            scale: s,
            text: fit_text(r, iw, ih, s),
            canvas,
        });
        let inner = if scroller || r.flag("ClipsDescendants", false) { clip.intersect(&rect) } else { clip };
        let mut kids = Self::arrange(r, area, s);
        kids.sort_by(|a, b| a.0.num("ZIndex", 1.0).total_cmp(&b.0.num("ZIndex", 1.0)));
        for (kid, rect) in kids {
            self.place(kid, Some(&r.node.id), rect, inner, s, in_scroller || scroller, turn);
        }
    }
}

/// Lays out one state of a screen on one device, in paint order.
pub fn solve(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap, device: &Device, view: &View) -> Vec<Placed> {
    let mut patches: BTreeMap<&str, Vec<(&String, &serde_json::Value)>> = BTreeMap::new();
    for binding in &spec.bindings {
        if let Action::ToggleValue { key, default, on, off } = &binding.action {
            let list = if *default != view.flipped.contains(key) { on } else { off };
            for patch in list {
                patches.entry(&patch.node).or_default().extend(&patch.props);
            }
        }
    }
    fn resolve<'a>(
        node: &'a Node, style: &StyleProfile, assets: &AssetMap, view: &View,
        patches: &BTreeMap<&str, Vec<(&String, &serde_json::Value)>>,
    ) -> Resolved<'a> {
        let mut props = Values::new();
        let state = view.states.get(&node.id).and_then(|s| node.states.get(s));
        let layered = node.props.iter().chain(patches.get(node.id.as_str()).into_iter().flatten().copied()).chain(state.into_iter().flatten());
        for (name, json) in layered {
            if let Ok(value) = resolve_prop(&node.class, name, json, style, assets) {
                props.insert(name.clone(), value);
            }
        }
        if view.show.contains(&node.id) {
            props.insert("Visible".into(), PropValue::Bool(true));
        }
        crate::spec::settle(&mut props);
        let mut grow = 1.0;
        for m in view.time.iter().flat_map(|t| node.motion.iter().map(move |m| (t, m))) {
            let ((amount, seconds), (t, m)) = (m.1.settings(), m);
            let at = (t + m.delay.unwrap_or(0.0)) / seconds;
            let (part, wave) = (at.rem_euclid(1.0), (at * std::f64::consts::TAU).sin());
            let mut turn = |by: f64| {
                let now = props.get("Rotation").and_then(PropValue::as_number).unwrap_or(0.0);
                props.insert("Rotation".into(), PropValue::Number(now + by));
            };
            let mut slide = (0.0, 0.0);
            match m.kind {
                MotionKind::Spin | MotionKind::Turn => turn(amount * part),
                MotionKind::Wiggle => turn(amount * wave),
                MotionKind::Float => slide.1 = amount * wave,
                MotionKind::Drift => slide = (m.x.unwrap_or(0.0) * part, m.y.unwrap_or(0.0) * part),
                MotionKind::Pulse => grow *= 1.0 + amount * wave,
                MotionKind::Shine => {
                    props.insert("Offset".into(), PropValue::Vector2([(part * 1.6).min(1.0) * 2.0 - 1.0, 0.0]));
                }
            }
            if slide != (0.0, 0.0) {
                let now = if let Some(PropValue::UDim2(v)) = props.get("Position") { *v } else { [0.0; 4] };
                props.insert("Position".into(), PropValue::UDim2([now[0], now[1] + slide.0, now[2], now[3] + slide.1]));
            }
        }
        let mut kids: Vec<Resolved> = node.children.iter().map(|c| resolve(c, style, assets, view, patches)).collect();
        for (i, kid) in kids.iter_mut().enumerate() {
            kid.props.entry("LayoutOrder".into()).or_insert(PropValue::Number(i as f64));
        }
        Resolved { node, props, kids, grow }
    }
    let root = resolve(&spec.root, style, assets, view, &patches);
    let full = Rect::new(0.0, 0.0, device.width, device.height);
    let area = device.area(spec.insets());
    let mut solver = Solver { out: vec![] };
    let mut kids = Solver::arrange(&root, area, 1.0);
    kids.sort_by(|a, b| a.0.num("ZIndex", 1.0).total_cmp(&b.0.num("ZIndex", 1.0)));
    for (kid, rect) in kids {
        solver.place(kid, Some(&root.node.id), rect, full, 1.0, false, STILL);
    }
    solver.out
}
