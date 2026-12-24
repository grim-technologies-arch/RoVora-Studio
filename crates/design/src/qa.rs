//! Rule-based checks. Every finding says what was measured, where, and how.

use std::collections::{BTreeMap, BTreeSet};

use rovora_contracts::Evidence;
use serde::{Deserialize, Serialize};

use crate::{
    layout::{Device, Placed, Rect, View, solve},
    schema,
    spec::{AssetMap, ScreenSpec},
    style::StyleProfile,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub node: String,
    pub device: String,
    /// The screen state that was tested, e.g. "Settings open".
    pub state: String,
    pub evidence: Evidence,
    pub observed: String,
    pub fix: String,
}

/// Defaults and why: 44 px follows common touch guidance; 4.5 and 3.0 are WCAG AA contrast
/// for body and large text; 12 px is about the smallest label readable on a phone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Thresholds {
    pub touch_min: f64,
    pub text_min: f64,
    pub contrast_body: f64,
    pub contrast_large: f64,
    pub large_text: f64,
    /// Share of a control that may be hidden before it is an error.
    pub clip_tolerance: f64,
    pub stretch_tolerance: f64,
    pub max_instances: usize,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            touch_min: 44.0, text_min: 12.0, contrast_body: 4.5, contrast_large: 3.0, large_text: 24.0,
            clip_tolerance: 0.02, stretch_tolerance: 0.12, max_instances: 400,
        }
    }
}

/// Rules that static analysis cannot answer. Reported as skipped, never as passed.
pub const NOT_COVERED: &[(&str, &str)] = &[
    ("Gamepad navigation", "Needs a controller in a playtest"),
    ("Loading performance", "Needs a profiled playtest"),
    ("Final font shaping", "Synthetic text is estimated; run the Studio layout check"),
];

fn channel(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn luminance(c: [u8; 3]) -> f64 {
    0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
}
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The colour behind an object: its own fill, or the nearest opaque ancestor's.
/// A gradient counts at its stop closest to the text colour, the hardest case to read.
fn backdrop(placed: &BTreeMap<&str, &Placed>, item: &Placed, text: [u8; 3]) -> Option<[u8; 3]> {
    let mut at = Some(item);
    while let Some(p) = at {
        let image = !p.string("Image").is_empty() && p.id != item.id;
        if image {
            return None;
        }
        if p.number("BackgroundTransparency", 0.0) < 0.35 {
            let base = p.color("BackgroundColor3").unwrap_or([163, 162, 165]);
            let Some((stops, _)) = &p.gradient else { return Some(base) };
            let tint = |a: u8, b: u8| (a as u16 * b as u16 / 255) as u8;
            return stops
                .iter()
                .map(|s| [tint(base[0], s.1), tint(base[1], s.2), tint(base[2], s.3)])
                .min_by(|a, b| contrast(*a, text).total_cmp(&contrast(*b, text)));
        }
        at = p.parent.as_deref().and_then(|id| placed.get(id)).copied();
    }
    None
}

fn bounds(r: &Rect) -> String {
    format!("{:.0}×{:.0} at {:.0}, {:.0}", r.w, r.h, r.x, r.y)
}

/// Checks one state on one device from the synthetic layout.
pub fn check_view(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap, device: &Device, view: &View, t: &Thresholds) -> Vec<Finding> {
    let placed = solve(spec, style, assets, device, view);
    let by_id: BTreeMap<&str, &Placed> = placed.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut out = vec![];
    let mut add = |rule: &str, severity, node: &str, observed: String, fix: &str| {
        out.push(Finding {
            rule: rule.into(), severity, node: node.into(), device: device.name.clone(), state: view.label.clone(),
            evidence: Evidence::StaticAnalysis, observed, fix: fix.into(),
        })
    };
    let screen = Rect::new(0.0, 0.0, device.width, device.height);
    let safe = device.safe_area();
    for p in &placed {
        let button = schema::is_button(&p.class);
        let matters = button || p.text.is_some() || !p.string("Image").is_empty();
        if p.rect.area() <= 0.0 && matters {
            add("RV-ZERO-SIZE", Severity::Error, &p.id, bounds(&p.rect), "Give it a size, or remove it.");
            continue;
        }
        if matters && !p.in_scroller {
            let hidden = 1.0 - p.clip.area() / p.rect.area();
            if hidden > t.clip_tolerance {
                let off = p.rect.intersect(&screen).area() < p.rect.area() * (1.0 - t.clip_tolerance);
                let (rule, fix) = if off {
                    ("RV-OFFSCREEN", "Use scale with a UISizeConstraint, or move its anchor inward.")
                } else {
                    ("RV-CLIPPED", "Enlarge the clipping parent, or put the content in a ScrollingFrame.")
                };
                let severity = if button || hidden > 0.25 { Severity::Error } else { Severity::Warning };
                add(rule, severity, &p.id, format!("{:.0}% hidden; {}", hidden * 100.0, bounds(&p.rect)), fix);
            }
        }
        if button && !p.in_scroller && p.rect.intersect(&safe).area() < p.rect.area() * 0.98 && p.rect.intersect(&screen).area() > 0.0 {
            add("RV-SAFE-AREA", Severity::Warning, &p.id, format!("{} crosses the reserved screen edge", bounds(&p.rect)), "Set ScreenInsets to CoreUISafeInsets, or move the control inward.");
        }
        if button && device.touch && (p.rect.w < t.touch_min - 0.5 || p.rect.h < t.touch_min - 0.5) {
            add("RV-TOUCH-TARGET", Severity::Error, &p.id, format!("{:.0}×{:.0} px; minimum {}", p.rect.w, p.rect.h, t.touch_min), "Add a UISizeConstraint with a larger MinSize.");
        }
        if button && device.touch && !p.in_scroller {
            // Roblox's default thumbstick (left) and jump button (right) areas.
            let zones = [
                ("thumbstick", Rect::new(0.0, screen.h * 0.6, screen.w * 0.2, screen.h * 0.4)),
                ("jump button", Rect::new(screen.w - 120.0, screen.h - 120.0, 120.0, 120.0)),
            ];
            let covered = |z: &Rect| p.rect.intersect(z).area() > p.rect.area() * 0.25;
            if view.show.is_empty() && let Some((name, _)) = zones.iter().find(|(_, z)| covered(z)) {
                add("RV-MOBILE-CONTROLS", Severity::Warning, &p.id, format!("{} overlaps the default {name}", bounds(&p.rect)), "Move it to the top half or centre edge of the screen.");
            }
        }
        if p.corner > 1.0 && let Some(s) = p.strokes.iter().find(|s| !s.text && s.width >= 1.5 && (s.join == "Bevel" || s.join == "Miter")) {
            add("RV-SQUARE-OUTLINE", Severity::Warning, &p.id, format!("{} joins square off the outline of this rounded box in Studio", s.join), "Set LineJoinMode Round on outlines of boxes; keep Bevel for text.");
        }
        let clear = p.number("BackgroundTransparency", 0.0);
        if clear > 0.02 && clear < 0.98 && p.rect.intersect(&safe).area() > safe.area() * 0.95 {
            add("RV-DIM-LAYER", Severity::Warning, &p.id, format!("a see-through layer ({:.0}% solid) covers the whole game", (1.0 - clear) * 100.0),
                "Set BackgroundTransparency 1 and Active false. Keep it only if the user asked for a dimmed game.");
        }
        if let Some(text) = &p.text {
            if !text.fits {
                add("RV-TEXT-OVERFLOW", Severity::Error, &p.id,
                    format!("text needs about {:.0}×{:.0}; box is {:.0}×{:.0}", text.needed.0, text.needed.1, p.rect.w, p.rect.h),
                    "Widen the box, wrap the text, or use TextScaled with a UITextSizeConstraint.");
            }
            if text.size < t.text_min {
                add("RV-TEXT-SMALL", Severity::Warning, &p.id, format!("{:.0} px; minimum {}", text.size, t.text_min), "Raise TextSize, or MinTextSize when scaled.");
            }
            if let Some(s) = p.strokes.iter().find(|s| s.text && s.width > text.size * 0.29) {
                add("RV-STROKE-HEAVY", Severity::Warning, &p.id, format!("{:.1} px outline on {:.0} px text fills the letters in", s.width, text.size), "Use larger text or a thinner UIStroke.");
            }
            let color = p.color("TextColor3").unwrap_or([27, 42, 53]);
            if p.number("TextTransparency", 0.0) < 0.9 && let Some(back) = backdrop(&by_id, p, color) {
                // An outline separates the letters from whatever is behind them.
                let edge = p.strokes.iter().filter(|s| s.text && s.width >= 1.0 && s.clear < 0.4).map(|s| contrast(color, s.color)).fold(0.0, f64::max);
                let ratio = contrast(color, back).max(edge);
                let need = if text.size >= t.large_text { t.contrast_large } else { t.contrast_body };
                if ratio < need {
                    let severity = if ratio < need * 0.7 { Severity::Error } else { Severity::Warning };
                    add("RV-CONTRAST", severity, &p.id, format!("{ratio:.1}:1; needs {need}:1"), "Use a text colour token with more contrast against this surface.");
                }
            }
        }
        if let Some((_, height)) = p.canvas
            && height > p.rect.h * 1.02
            && p.number("ScrollBarThickness", 12.0) < 1.0
        {
            add("RV-SCROLL-HIDDEN", Severity::Info, &p.id, format!("{height:.0} px of content in {:.0} px with no scroll bar", p.rect.h), "Show a thin scroll bar so people know there is more.");
        }
    }
    // Only controls that are not nested in each other can compete for a tap.
    let ancestors = |p: &Placed| {
        let mut set = BTreeSet::new();
        let mut at = p.parent.clone();
        while let Some(id) = at {
            at = by_id.get(id.as_str()).and_then(|p| p.parent.clone());
            set.insert(id);
        }
        set
    };
    let buttons: Vec<&Placed> = placed.iter().filter(|p| schema::is_button(&p.class) && p.clip.area() > 0.0).collect();
    for (i, a) in buttons.iter().enumerate() {
        for b in &buttons[i + 1..] {
            let shared = a.clip.intersect(&b.clip).area();
            if shared <= a.clip.area().min(b.clip.area()) * 0.05 || ancestors(a).contains(&b.id) || ancestors(b).contains(&a.id) {
                continue;
            }
            // An open panel is meant to cover what is behind it.
            let covering = |p: &Placed| view.show.contains(&p.id) || ancestors(p).iter().any(|id| view.show.contains(id));
            if covering(a) != covering(b) {
                continue;
            }
            add("RV-OVERLAP", Severity::Error, &a.id, format!("overlaps {} by {:.0} px²", b.id, shared), "Separate them with a layout, or hide one while the other is open.");
        }
    }
    out
}

/// Every device and state, plus checks that do not depend on a device.
pub fn check(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap, devices: &[Device], t: &Thresholds) -> Vec<Finding> {
    let mut out = vec![];
    let views = View::reachable(spec);
    for device in devices {
        for view in &views {
            out.extend(check_view(spec, style, assets, device, view, t));
        }
    }
    let mut add = |rule: &str, severity, node: &str, observed: String, fix: &str| {
        out.push(Finding {
            rule: rule.into(), severity, node: node.into(), device: "All".into(), state: "All".into(),
            evidence: Evidence::StaticAnalysis, observed, fix: fix.into(),
        })
    };
    for id in spec.asset_ids() {
        if assets.get(&id).is_none_or(Option::is_none) {
            add("RV-ASSET-UNVERIFIED", Severity::Error, &id, "no verified Roblox asset id; it will show nothing in Studio".into(), "Upload it from Asset Studio, or replace it.");
        }
    }
    let mut count = 0;
    spec.root.walk(&mut |node, _| {
        count += 1;
        if schema::is_button(&node.class) {
            for state in ["hover", "pressed"] {
                if !node.states.contains_key(state) {
                    add("RV-STATE-MISSING", Severity::Info, &node.id, format!("no {state} state"), "Add it so the control reacts to input.");
                }
            }
            if !spec.bindings.iter().any(|b| b.node == node.id) {
                add("RV-UNBOUND", Severity::Warning, &node.id, "nothing happens when it is pressed".into(), "Bind it to an action or a game controller.");
            }
        }
        if node.class.starts_with("Image")
            && node.props.get("ScaleType").is_none_or(|s| s == "Stretch")
            && node.props.get("Image").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty())
            && !node.children.iter().any(|c| c.class == "UIAspectRatioConstraint")
        {
            add("RV-STRETCH", Severity::Warning, &node.id, "stretched image without an aspect constraint".into(), "Use ScaleType Fit or Slice, or add a UIAspectRatioConstraint.");
        }
    });
    if count > t.max_instances {
        add("RV-INSTANCE-COUNT", Severity::Warning, &spec.root.id, format!("{count} instances; budget {}", t.max_instances), "Reuse rows, or build long lists at runtime.");
    }
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.rule.cmp(&b.rule)).then_with(|| a.node.cmp(&b.node)));
    out
}

/// One element as Roblox's engine laid it out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Measured {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub fits: Option<bool>,
    #[serde(default)]
    pub text_w: Option<f64>,
    #[serde(default)]
    pub text_h: Option<f64>,
}

/// Checks engine measurements. `area` is the part of the device the screen covers, which the copy was laid out in.
pub fn check_measured(spec: &ScreenSpec, device: &Device, state: &str, rows: &[Measured], t: &Thresholds) -> Vec<Finding> {
    let area = device.area(spec.insets());
    let mut out = vec![];
    let mut scrolled = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    fn mark<'a>(node: &'a crate::Node, inside: bool, set: &mut BTreeSet<&'a str>, test: &impl Fn(&crate::Node) -> bool) {
        if inside {
            set.insert(&node.id);
        }
        let inside = inside || test(node);
        node.children.iter().for_each(|c| mark(c, inside, set, test));
    }
    mark(&spec.root, false, &mut scrolled, &|n| n.class == "ScrollingFrame");
    let open = View::reachable(spec).into_iter().find(|v| v.label == state).map(|v| v.show).unwrap_or_default();
    let closed = |n: &crate::Node| n.props.get("Visible") == Some(&false.into()) && !open.contains(&n.id);
    mark(&spec.root, false, &mut hidden, &closed);
    for row in rows {
        let Some(node) = spec.root.find(&row.id) else { continue };
        if hidden.contains(row.id.as_str()) || closed(node) {
            continue;
        }
        let button = schema::is_button(&node.class);
        let mut add = |rule: &str, severity, observed: String, fix: &str| {
            out.push(Finding {
                rule: rule.into(), severity, node: row.id.clone(), device: device.name.clone(), state: state.into(),
                evidence: Evidence::StudioLayout, observed, fix: fix.into(),
            })
        };
        let rect = Rect::new(row.x, row.y, row.w, row.h);
        let inside = rect.intersect(&Rect::new(0.0, 0.0, area.w, area.h)).area();
        if (button || row.fits.is_some()) && !scrolled.contains(row.id.as_str()) && rect.area() > 0.0 && inside < rect.area() * (1.0 - t.clip_tolerance) {
            add("RV-OFFSCREEN", Severity::Error, format!("{} in a {:.0}×{:.0} safe area", bounds(&rect), area.w, area.h), "Use scale with a UISizeConstraint, or move its anchor inward.");
        }
        if button && device.touch && (row.w < t.touch_min - 0.5 || row.h < t.touch_min - 0.5) {
            add("RV-TOUCH-TARGET", Severity::Error, format!("{:.0}×{:.0} px; minimum {}", row.w, row.h, t.touch_min), "Add a UISizeConstraint with a larger MinSize.");
        }
        if row.fits == Some(false) {
            add("RV-TEXT-OVERFLOW", Severity::Error,
                format!("text needs {:.0}×{:.0}; box is {:.0}×{:.0}", row.text_w.unwrap_or(0.0), row.text_h.unwrap_or(0.0), row.w, row.h),
                "Widen the box, wrap the text, or use TextScaled with a UITextSizeConstraint.");
        }
    }
    out
}
