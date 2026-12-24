//! The versioned ScreenSpec: a typed description of one native Roblox screen.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::{schema, style::StyleProfile, value::{self, PropValue}};

pub const SCHEMA_VERSION: u32 = 1;
pub type Props = BTreeMap<String, Json>;
/// Local asset id → uploaded Roblox content id, when one has been verified.
pub type AssetMap = BTreeMap<String, Option<String>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenSpec {
    pub schema_version: u32,
    pub screen_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "one")]
    pub revision: u32,
    pub style_profile: String,
    /// Only StarterGui is supported. Kept explicit so a spec states where it installs.
    #[serde(default = "starter_gui")]
    pub target: String,
    pub root: Node,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Props::is_empty")]
    pub props: Props,
    /// Interaction states: hover, pressed, selected, disabled → property overrides.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, Props>,
    /// Movement that never stops while the element is on screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motion: Vec<Motion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localization_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MotionKind {
    /// Turns all the way round: light rays, coins.
    Spin,
    /// Rocks from side to side.
    Wiggle,
    /// Bobs up and down.
    Float,
    /// Slides by `x`, `y` and starts again: scrolling tiled backgrounds.
    Drift,
    /// Grows and shrinks.
    Pulse,
    /// Rotates a UIGradient.
    Turn,
    /// Sweeps a UIGradient across, then waits.
    Shine,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Motion {
    pub kind: MotionKind,
    /// Degrees, pixels or a share of the size, depending on the kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
    /// Length of one loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
}

impl Motion {
    /// Amount and seconds, with the kind's own defaults filled in.
    pub fn settings(&self) -> (f64, f64) {
        let (amount, seconds) = match self.kind {
            MotionKind::Spin | MotionKind::Turn => (360.0, 14.0),
            MotionKind::Wiggle => (4.0, 2.4),
            MotionKind::Float => (6.0, 3.0),
            MotionKind::Drift => (0.0, 6.0),
            MotionKind::Pulse => (0.04, 1.6),
            MotionKind::Shine => (0.0, 3.0),
        };
        (self.amount.unwrap_or(amount), self.seconds.unwrap_or(seconds))
    }

    fn problem(&self, class: &str) -> Option<String> {
        let gradient = matches!(self.kind, MotionKind::Turn | MotionKind::Shine);
        if gradient && class != "UIGradient" {
            return Some(format!("motion {:?} belongs on a UIGradient", self.kind));
        }
        if !gradient && !schema::is_gui_object(class) {
            return Some(format!("motion {:?} belongs on a visible object, not a {class}", self.kind));
        }
        let (amount, seconds) = self.settings();
        if !(0.2..=600.0).contains(&seconds) {
            return Some("motion seconds must be 0.2 to 600".into());
        }
        if [amount, self.delay.unwrap_or(0.0), self.x.unwrap_or(0.0), self.y.unwrap_or(0.0)].iter().any(|n| !n.is_finite() || n.abs() > 5000.0) {
            return Some("motion numbers must be within 5000".into());
        }
        (self.kind == MotionKind::Drift && self.x.is_none() && self.y.is_none()).then(|| "motion drift needs x or y, the pixels it slides per loop".into())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    /// Stable name that game code can listen for.
    pub name: String,
    /// The button that triggers it.
    pub node: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Patch {
    pub node: String,
    pub props: Props,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Action {
    Show { target: String },
    Hide { target: String },
    ToggleVisible { target: String },
    /// Flips a boolean stored as an attribute on the ScreenGui, and restyles nodes to match.
    ToggleValue { key: String, #[serde(default)] default: bool, on: Vec<Patch>, off: Vec<Patch> },
    /// Fires a BindableEvent for the game's own controller. RoVora adds no game logic.
    Controller,
}

impl Action {
    pub fn opens(&self, id: &str) -> bool {
        matches!(self, Action::Show { target } | Action::Hide { target } | Action::ToggleVisible { target } if target == id)
    }
}

fn one() -> u32 {
    1
}
fn starter_gui() -> String {
    "StarterGui".into()
}

impl Node {
    pub fn new(id: impl Into<String>, class: &str) -> Self {
        Self {
            id: id.into(), class: class.into(), name: None, props: Props::new(), states: BTreeMap::new(),
            motion: vec![], localization_key: None, children: vec![],
        }
    }
    pub fn set(mut self, name: &str, value: impl Into<Json>) -> Self {
        self.props.insert(name.into(), value.into());
        self
    }
    pub fn state(mut self, state: &str, props: &[(&str, Json)]) -> Self {
        self.states.insert(state.into(), props.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        self
    }
    pub fn child(mut self, child: Node) -> Self {
        self.children.push(child);
        self
    }
    pub fn children(mut self, children: impl IntoIterator<Item = Node>) -> Self {
        self.children.extend(children);
        self
    }
    /// The Instance name: explicit, or the id in PascalCase.
    pub fn instance_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.id
                .split(['-', '_'])
                .map(|w| w.chars().enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c }).collect::<String>())
                .collect()
        })
    }
    pub fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Node, Option<&'a Node>)) {
        fn go<'a>(node: &'a Node, parent: Option<&'a Node>, visit: &mut impl FnMut(&'a Node, Option<&'a Node>)) {
            visit(node, parent);
            node.children.iter().for_each(|c| go(c, Some(node), visit));
        }
        go(self, None, visit);
    }
    pub fn find(&self, id: &str) -> Option<&Node> {
        if self.id == id { Some(self) } else { self.children.iter().find_map(|c| c.find(id)) }
    }
    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.id == id { Some(self) } else { self.children.iter_mut().find_map(|c| c.find_mut(id)) }
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Resolves tokens and asset references, then type-checks one property.
pub fn resolve_prop(class: &str, name: &str, json: &Json, style: &StyleProfile, assets: &AssetMap) -> Result<PropValue, String> {
    let kind = schema::prop(class, name)
        .ok_or_else(|| format!("{class} has no supported property {name}; use one of {}", schema::prop_names(class).join(", ")))?;
    if let (schema::Kind::Asset, Some(id)) = (kind, json.as_str().and_then(|s| s.strip_prefix("asset:"))) {
        let uploaded = assets.get(id).ok_or_else(|| format!("asset {id:?} is not in the project library"))?;
        return Ok(PropValue::Text(uploaded.clone().unwrap_or_default()));
    }
    value::parse(kind, &style.resolve(json)?).map_err(|e| format!("{name}: {e}"))
}

/// Fills in what a design clearly meant. Roblox stretches a Tile picture without a TileSize over the whole element.
pub fn settle(props: &mut crate::compiler::Values) {
    if props.get("ScaleType").and_then(PropValue::enum_item) == Some("Tile") {
        props.entry("TileSize".into()).or_insert(PropValue::UDim2([0.0, 48.0, 0.0, 48.0]));
    }
}

/// Draw order for each child of `parent`, back to front from 1.
/// Studio breaks ties by when an object was made, so equal ZIndex values cannot be relied on.
/// `None` when a state or toggle changes ZIndex here, because only the author's own numbers are right then.
pub fn stacking(parent: &Node, patched: &BTreeSet<&str>) -> Option<BTreeMap<String, f64>> {
    let kids: Vec<&Node> = parent.children.iter().filter(|c| schema::is_gui_object(&c.class)).collect();
    if kids.len() < 2 || kids.iter().any(|k| patched.contains(k.id.as_str()) || k.states.values().any(|s| s.contains_key("ZIndex"))) {
        return None;
    }
    let depth = |n: &Node| n.props.get("ZIndex").and_then(Json::as_f64).unwrap_or(1.0);
    let mut order = kids;
    order.sort_by(|a, b| depth(a).total_cmp(&depth(b)));
    Some(order.into_iter().enumerate().map(|(i, n)| (n.id.clone(), i as f64 + 1.0)).collect())
}

impl ScreenSpec {
    /// Nodes whose ZIndex a toggle changes.
    pub fn restacked(&self) -> BTreeSet<&str> {
        let patches = self.bindings.iter().flat_map(|b| match &b.action {
            Action::ToggleValue { on, off, .. } => on.iter().chain(off).collect::<Vec<_>>(),
            _ => vec![],
        });
        patches.filter(|p| p.props.contains_key("ZIndex")).map(|p| p.node.as_str()).collect()
    }

    pub fn new(screen_id: &str, title: &str, style: &StyleProfile, root: Node) -> Self {
        Self {
            schema_version: SCHEMA_VERSION, screen_id: screen_id.into(), title: title.into(), revision: 1,
            style_profile: style.id.clone(), target: starter_gui(), root, bindings: vec![],
        }
    }

    /// The root's ScreenInsets value, or Roblox's default.
    pub fn insets(&self) -> &str {
        self.root.props.get("ScreenInsets").and_then(Json::as_str).unwrap_or("CoreUISafeInsets")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| {
            // The text around the fault says more than its column number.
            let line = text.lines().nth(e.line().saturating_sub(1)).unwrap_or("").as_bytes();
            let at = e.column().min(line.len());
            let near = String::from_utf8_lossy(&line[at.saturating_sub(90)..(at + 30).min(line.len())]);
            format!("not a valid ScreenSpec: {e}, near `{near}`")
        })
    }

    /// Every problem found, each prefixed by where it is. Empty means the spec can compile.
    pub fn validate(&self, style: &StyleProfile, assets: &AssetMap) -> Vec<String> {
        let mut errors = vec![];
        if self.schema_version != SCHEMA_VERSION {
            errors.push(format!("schemaVersion {} is not supported; expected {SCHEMA_VERSION}", self.schema_version));
        }
        if !valid_id(&self.screen_id) {
            errors.push(format!("screenId {:?} must be lowercase letters, digits and dashes", self.screen_id));
        }
        if self.style_profile != style.id {
            errors.push(format!("styleProfile {:?} does not match the project's {:?}", self.style_profile, style.id));
        }
        if self.target != "StarterGui" {
            errors.push(format!("target {:?} is not allowed; only StarterGui is", self.target));
        }
        if self.root.class != "ScreenGui" {
            errors.push("root must be a ScreenGui".into());
        }
        let mut ids = BTreeSet::new();
        let mut count = 0usize;
        self.root.walk(&mut |node, parent| {
            count += 1;
            let at = &node.id;
            if !valid_id(at) || at == crate::compiler::CONTROLLER_ID {
                errors.push(format!("{at:?}: ids must be lowercase letters, digits and dashes, and not reserved"));
            }
            if !ids.insert(at.as_str()) {
                errors.push(format!("{at}: duplicate id"));
            }
            if !schema::CLASSES.contains(&node.class.as_str()) {
                errors.push(format!("{at}: unsupported type {:?}", node.class));
                return;
            }
            if parent.is_some() && node.class == "ScreenGui" {
                errors.push(format!("{at}: ScreenGui is only allowed at the root"));
            }
            if !schema::is_gui_object(&node.class) && node.class != "ScreenGui" && !node.children.is_empty() {
                errors.push(format!("{at}: {} cannot have children", node.class));
            }
            let mut names = BTreeSet::new();
            for child in &node.children {
                if !names.insert(child.instance_name()) {
                    errors.push(format!("{at}: two children are named {}", child.instance_name()));
                }
            }
            for (name, json) in &node.props {
                if let Err(e) = resolve_prop(&node.class, name, json, style, assets) {
                    errors.push(format!("{at}: {e}"));
                }
            }
            for motion in &node.motion {
                if let Some(e) = motion.problem(&node.class) {
                    errors.push(format!("{at}: {e}"));
                }
                if motion.kind == MotionKind::Pulse && self.bindings.iter().any(|b| b.action.opens(at)) {
                    errors.push(format!("{at}: this opens and closes, which already scales it; put pulse on a child"));
                }
            }
            for (state, props) in &node.states {
                if !["hover", "pressed", "selected", "disabled"].contains(&state.as_str()) {
                    errors.push(format!("{at}: unknown state {state:?}"));
                }
                if !schema::is_button(&node.class) {
                    errors.push(format!("{at}: only buttons can have states"));
                }
                for (name, json) in props {
                    if let Err(e) = resolve_prop(&node.class, name, json, style, assets) {
                        errors.push(format!("{at}.{state}: {e}"));
                    }
                }
            }
        });
        if count > 2000 {
            errors.push(format!("{count} nodes is over the limit of 2000"));
        }
        let mut names = BTreeSet::new();
        for binding in &self.bindings {
            let at = format!("binding {}", binding.name);
            if binding.name.is_empty() || !binding.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                errors.push(format!("{at}: names use letters, digits and underscores"));
            }
            if !names.insert(&binding.name) {
                errors.push(format!("{at}: duplicate name"));
            }
            match self.root.find(&binding.node) {
                None => errors.push(format!("{at}: node {:?} does not exist", binding.node)),
                Some(n) if !schema::is_button(&n.class) => errors.push(format!("{at}: {} is a {}, not a button", n.id, n.class)),
                _ => {}
            }
            match &binding.action {
                Action::Show { target } | Action::Hide { target } | Action::ToggleVisible { target } => {
                    if !self.root.find(target).is_some_and(|n| schema::is_gui_object(&n.class)) {
                        errors.push(format!("{at}: target {target:?} is not a visible object"));
                    }
                }
                Action::ToggleValue { key, on, off, .. } => {
                    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                        errors.push(format!("{at}: key uses letters, digits and underscores"));
                    }
                    for patch in on.iter().chain(off) {
                        let Some(node) = self.root.find(&patch.node) else {
                            errors.push(format!("{at}: node {:?} does not exist", patch.node));
                            continue;
                        };
                        for (name, json) in &patch.props {
                            if let Err(e) = resolve_prop(&node.class, name, json, style, assets) {
                                errors.push(format!("{at} → {}: {e}", patch.node));
                            }
                        }
                    }
                }
                Action::Controller => {}
            }
        }
        errors
    }

    /// Ids of local assets this screen refers to.
    pub fn asset_ids(&self) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        self.root.walk(&mut |node, _| {
            if let Some(id) = node.props.get("Image").and_then(Json::as_str).and_then(|s| s.strip_prefix("asset:")) {
                ids.insert(id.to_string());
            }
        });
        ids
    }

    /// The authoring guide given to agents. Generated from the schema so it cannot drift.
    pub fn guide() -> String {
        let mut out = String::from(
            "ScreenSpec v1 is JSON: {schemaVersion:1, screenId, title, styleProfile, root, bindings}. Binding names and keys use letters, digits and underscores.\n\
             Node: {id, type, name?, props, states?, motion?, children}. ids are lowercase-with-dashes and must stay stable between revisions.\n\
             Values: UDim2 [xScale,xOffset,yScale,yOffset]; UDim [scale,offset] or offset; Vector2 [x,y]; Color \"#RRGGBB\"; enums by item name; \
             gradients are colour lists. Prefer style tokens such as \"$color.primary\", \"$radius.md\", \"$text.body\", \"$font.heading\".\n\
             UICorner, UIStroke, UIPadding, layouts and constraints are child nodes.\n\
             Buttons take states hover, pressed, selected, disabled with property overrides.\n\
             A button with a UIScale child also grows on hover and dips when pressed, so give buttons a centre AnchorPoint and one UIScale.\n\
             motion is a list of loops that run while the element is visible and stop for players who reduce motion; never write a separate animation script for these. \
             {kind, amount?, seconds?, delay?}: spin (degrees per loop, 360), wiggle (degrees, 4), float (pixels, 6), drift {x, y} (pixels per loop, for scrolling patterns), \
             pulse (share of size, 0.04); on a UIGradient: turn (degrees, 360), shine (a sweep).\n\
             An animated background: a Frame with ClipsDescendants holding a Tile ImageLabel that is one TileSize larger than it on each side, with drift x and y equal to TileSize.\n\
             ScaleType Tile takes TileSize, [0,48,0,48] when left out.\n\
             On boxes use LineJoinMode Round: Bevel and Miter square off rounded corners. For text, Bevel keeps small letters open.\n\
             Never put a see-through colour layer over the whole screen behind a panel: it tints the game and stops below the top bar. Add one only when the user asks for a dimmed game. \
             A full-screen holder has BackgroundTransparency 1 and Active false.\n\
             Later siblings draw over earlier ones unless ZIndex says otherwise.\n\
             Text outlines are a UIStroke child of the text object. Keep Thickness under a quarter of the smallest text size, or letters fill in.\n\
             Bindings: {name, node, action}. action.kind is show|hide|toggleVisible {target}, toggleValue {key, default, on:[{node,props}], off:[…]}, or controller.\n\
             When a skill the user called or turned on sets a look, its colours, sizes and fonts win over the style tokens: write its literal values.\n\
             Images use \"rbxassetid://…\" or \"asset:<local id>\". Never invent asset ids. Keep labels as TextLabels, never baked into art.\n\
             Use scale plus UISizeConstraint and layouts so 667x375 phones and 1920x1080 desktops both work. Buttons are at least 44x44 px.\n\nTypes:\n",
        );
        for class in schema::CLASSES {
            let props = schema::groups(class).into_iter().flatten().flat_map(|g| g.iter());
            let list = props.map(|(n, k)| match k {
                schema::Kind::Enum { items, .. } if items.len() <= 6 => format!("{n}({})", items.join("|")),
                _ => n.to_string(),
            });
            out.push_str(&format!("{class}: {}\n", list.collect::<Vec<_>>().join(", ")));
        }
        out.push_str(&format!("Fonts: {}\n", schema::FONTS.join(", ")));
        out
    }
}
