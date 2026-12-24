//! Turns an approved ScreenSpec into the smallest set of native changes.
//!
//! Three states are compared: `base` (what RoVora last installed), `current` (what Studio
//! has now) and `desired` (the spec). A value that differs from `base` was edited by a
//! person, so it becomes a conflict instead of being overwritten.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{luau, spec::{AssetMap, Node, ScreenSpec, resolve_prop}, style::StyleProfile, value::PropValue};

pub const CONTROLLER_ID: &str = "rovora-controller";
pub type Values = BTreeMap<String, PropValue>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub class: String,
    pub name: String,
    pub parent: Option<String>,
    pub props: Values,
}

/// Managed instances of one screen by stable id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub screen_id: String,
    pub instances: BTreeMap<String, Instance>,
}

/// What Studio reported before planning.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Observed {
    pub snapshot: Snapshot,
    /// Managed id → number of direct children RoVora does not own.
    pub foreign: BTreeMap<String, u32>,
    /// Class → property → engine default, for resetting removed properties.
    pub defaults: BTreeMap<String, Values>,
    /// True when an unmanaged object already uses the ScreenGui's name.
    pub name_taken: bool,
    /// Managed ids that appear more than once, e.g. after a copy and paste.
    pub duplicates: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    Create { id: String, class: String, name: String, parent: Option<String>, props: Values },
    Set { id: String, prop: String, before: PropValue, after: PropValue },
    Rename { id: String, before: String, after: String },
    Move { id: String, before: Option<String>, after: Option<String> },
    /// `class`, `name`, `parent` and `props` let the deletion be verified and undone.
    Delete { id: String, class: String, name: String, parent: Option<String>, props: Values },
}

impl Op {
    pub fn id(&self) -> &str {
        match self {
            Op::Create { id, .. } | Op::Set { id, .. } | Op::Rename { id, .. } | Op::Move { id, .. } | Op::Delete { id, .. } => id,
        }
    }
    pub fn summary(&self) -> String {
        match self {
            Op::Create { class, name, .. } => format!("Create {class} {name}"),
            Op::Set { prop, before, after, .. } => format!("{prop}: {} → {}", before.display(), after.display()),
            Op::Rename { before, after, .. } => format!("Rename {before} → {after}"),
            Op::Move { after, .. } => format!("Move under {}", after.as_deref().unwrap_or("StarterGui")),
            Op::Delete { class, name, .. } => format!("Delete {class} {name}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub id: String,
    /// Property name, or "Name", "Parent", "ClassName", "Deleted", "Children".
    pub field: String,
    pub base: String,
    pub current: String,
    pub desired: String,
    /// False when the only safe outcome is keeping what is in Studio.
    pub can_override: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    #[default]
    KeepStudio,
    UseDesign,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSet {
    pub screen_id: String,
    pub ops: Vec<Op>,
    pub conflicts: Vec<Conflict>,
    /// State expected in Studio after a successful apply.
    pub result: Snapshot,
    /// The design itself. Stored as the next `base`, so kept edits show up again next time.
    pub desired: Snapshot,
    pub hash: String,
}

impl Snapshot {
    /// Parents before children, siblings by id.
    pub fn order(&self) -> Vec<&String> {
        let mut children: BTreeMap<Option<&String>, Vec<&String>> = BTreeMap::new();
        for (id, instance) in &self.instances {
            let parent = instance.parent.as_ref().filter(|p| self.instances.contains_key(*p));
            children.entry(parent).or_default().push(id);
        }
        let mut out = vec![];
        let mut stack: Vec<&String> = children.get(&None).cloned().unwrap_or_default();
        stack.reverse();
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(kids) = children.get(&Some(id)) {
                stack.extend(kids.iter().rev());
            }
        }
        out
    }

    pub fn hash(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("snapshots contain only finite, string-keyed data");
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Deterministic: the same spec, style and asset map always give the same snapshot.
pub fn compile(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap) -> Result<Snapshot, Vec<String>> {
    let errors = spec.validate(style, assets);
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut instances = BTreeMap::new();
    let patched = spec.restacked();
    let mut add = |node: &Node, parent: Option<&Node>| {
        let mut props = Values::new();
        // Layout order follows the spec unless the author chose one.
        if let Some(parent) = parent.filter(|_| crate::schema::is_gui_object(&node.class)) {
            let index = parent.children.iter().position(|c| c.id == node.id).unwrap_or(0);
            props.insert("LayoutOrder".into(), PropValue::Number(index as f64));
            props.insert("BorderSizePixel".into(), PropValue::Number(0.0));
        }
        match node.class.as_str() {
            "ScreenGui" => {
                props.insert("ResetOnSpawn".into(), PropValue::Bool(false));
                props.insert("ZIndexBehavior".into(), PropValue::Enum("ZIndexBehavior.Sibling".into()));
            }
            "UIListLayout" | "UIGridLayout" => {
                props.insert("SortOrder".into(), PropValue::Enum("SortOrder.LayoutOrder".into()));
            }
            c if crate::schema::is_button(c) => {
                props.insert("AutoButtonColor".into(), PropValue::Bool(node.states.is_empty()));
            }
            _ => {}
        }
        for (name, json) in &node.props {
            if let Ok(value) = resolve_prop(&node.class, name, json, style, assets) {
                props.insert(name.clone(), value);
            }
        }
        if let Some(z) = parent.and_then(|p| crate::spec::stacking(p, &patched)).and_then(|order| order.get(&node.id).copied()) {
            props.insert("ZIndex".into(), PropValue::Number(z));
        }
        crate::spec::settle(&mut props);
        instances.insert(node.id.clone(), Instance {
            class: node.class.clone(), name: node.instance_name(), parent: parent.map(|p| p.id.clone()), props,
        });
    };
    spec.root.walk(&mut add);
    if let Some(source) = luau::controller(spec, style, assets) {
        instances.insert(CONTROLLER_ID.into(), Instance {
            class: "LocalScript".into(),
            name: "RoVoraController".into(),
            parent: Some(spec.root.id.clone()),
            props: Values::from([("Source".into(), PropValue::Text(source).canonical())]),
        });
    }
    Ok(Snapshot { screen_id: spec.screen_id.clone(), instances })
}

fn show(value: Option<&PropValue>) -> String {
    value.map_or_else(|| "not recorded".into(), PropValue::display)
}

/// Computes the minimal change from `observed` to `desired`.
pub fn plan(
    desired: &Snapshot,
    observed: &Observed,
    base: Option<&Snapshot>,
    resolutions: &BTreeMap<(String, String), Resolution>,
) -> Result<ChangeSet, String> {
    if observed.name_taken {
        return Err("StarterGui already has an object with this screen's name that RoVora did not create. Rename one of them first.".into());
    }
    if !observed.duplicates.is_empty() {
        return Err(format!("These RoVora ids appear more than once in Studio: {}. Remove the copies first.", observed.duplicates.join(", ")));
    }
    let current = &observed.snapshot.instances;
    let base_of = |id: &str| base.and_then(|b| b.instances.get(id));
    let mut ops = vec![];
    let mut conflicts: Vec<Conflict> = vec![];
    let mut result = observed.snapshot.clone();
    result.screen_id = desired.screen_id.clone();

    // True when the design's value may be written.
    let mut decide = |id: &str, field: &str, base: String, current: String, wanted: String, can_override: bool| {
        let choice = resolutions.get(&(id.to_string(), field.to_string())).copied().unwrap_or_default();
        conflicts.push(Conflict { id: id.into(), field: field.into(), base, current, desired: wanted, can_override });
        can_override && choice == Resolution::UseDesign
    };

    // Subtrees that a person deleted stay deleted unless the design wins.
    let mut skipped = BTreeSet::new();
    for id in desired.order() {
        let want = &desired.instances[id];
        if want.parent.as_ref().is_some_and(|p| skipped.contains(p)) {
            skipped.insert(id.clone());
            continue;
        }
        let Some(have) = current.get(id) else {
            let removed_by_hand = base_of(id).is_some() && !current.is_empty();
            if removed_by_hand && !decide(id, "Deleted", want.class.clone(), "deleted in Studio".into(), "recreate".into(), true) {
                skipped.insert(id.clone());
                continue;
            }
            ops.push(Op::Create {
                id: id.clone(), class: want.class.clone(), name: want.name.clone(), parent: want.parent.clone(), props: want.props.clone(),
            });
            result.instances.insert(id.clone(), want.clone());
            continue;
        };
        if have.class != want.class {
            // Changing a class means replacing the object, which would drop references to it.
            decide(id, "ClassName", show(None), have.class.clone(), want.class.clone(), false);
            skipped.insert(id.clone());
            continue;
        }
        let was = base_of(id);
        let entry = result.instances.get_mut(id).expect("result starts as a copy of current");
        if have.name != want.name {
            let edited = was.is_none_or(|b| b.name != have.name);
            let from = was.map_or("not recorded".into(), |b| b.name.clone());
            if !edited || decide(id, "Name", from, have.name.clone(), want.name.clone(), true) {
                ops.push(Op::Rename { id: id.clone(), before: have.name.clone(), after: want.name.clone() });
                entry.name = want.name.clone();
            }
        }
        if have.parent != want.parent {
            let edited = was.is_none_or(|b| b.parent != have.parent);
            let text = |p: &Option<String>| p.clone().unwrap_or_else(|| "unmanaged parent".into());
            if !edited || decide(id, "Parent", was.map_or("not recorded".into(), |b| text(&b.parent)), text(&have.parent), text(&want.parent), true) {
                ops.push(Op::Move { id: id.clone(), before: have.parent.clone(), after: want.parent.clone() });
                entry.parent = want.parent.clone();
            }
        }
        // Properties the previous design set but this one does not return to the engine default.
        let mut wanted = want.props.clone();
        for prop in was.into_iter().flat_map(|b| b.props.keys()).filter(|p| !want.props.contains_key(*p)) {
            if let Some(default) = observed.defaults.get(&want.class).and_then(|d| d.get(prop)) {
                wanted.insert(prop.clone(), default.clone());
            }
        }
        for (prop, after) in wanted {
            let Some(before) = have.props.get(&prop) else {
                return Err(format!("Studio did not report {id}.{prop}, so it cannot be changed safely."));
            };
            if *before == after {
                continue;
            }
            let recorded = was.and_then(|b| b.props.get(&prop));
            // Not set by the last design: only a conflict if it is no longer the default.
            let expected = recorded.or_else(|| was.and(observed.defaults.get(&want.class)).and_then(|d| d.get(&prop)));
            if expected != Some(before) && !decide(id, &prop, show(expected), before.display(), after.display(), true) {
                continue;
            }
            ops.push(Op::Set { id: id.clone(), prop: prop.clone(), before: before.clone(), after: after.clone() });
            entry.props.insert(prop, after);
        }
    }

    // Deletions run deepest first so a kept child keeps its ancestors.
    let mut kept = BTreeSet::new();
    let order: Vec<String> = observed.snapshot.order().into_iter().rev().cloned().collect();
    for id in order {
        if desired.instances.contains_key(&id) {
            continue;
        }
        let have = &current[&id];
        let edited = base_of(&id).is_none_or(|b| b.props.iter().any(|(p, v)| have.props.get(p) != Some(v)));
        let foreign = observed.foreign.get(&id).copied().unwrap_or(0) > 0;
        let blocked = foreign || kept.contains(&id);
        let allowed = if blocked {
            decide(&id, "Children", "none".into(), "contains objects to keep".into(), "delete".into(), false)
        } else {
            !edited || decide(&id, "Deleted", "as installed".into(), "edited in Studio".into(), "delete".into(), true)
        };
        if allowed {
            ops.push(Op::Delete {
                id: id.clone(), class: have.class.clone(), name: have.name.clone(), parent: have.parent.clone(), props: have.props.clone(),
            });
            result.instances.remove(&id);
        } else if let Some(parent) = &have.parent {
            kept.insert(parent.clone());
        }
    }
    let hash = result.hash();
    Ok(ChangeSet { screen_id: desired.screen_id.clone(), ops, conflicts, result, desired: desired.clone(), hash })
}

/// The inverse operations, newest first. Each carries the value it expects to find,
/// so anything a person changed afterwards is left alone when these are applied.
pub fn undo_plan(ops: &[Op]) -> Vec<Op> {
    ops.iter()
        .rev()
        .map(|op| match op.clone() {
            Op::Create { id, class, name, parent, props } => Op::Delete { id, class, name, parent, props },
            Op::Delete { id, class, name, parent, props } => Op::Create { id, class, name, parent, props },
            Op::Set { id, prop, before, after } => Op::Set { id, prop, before: after, after: before },
            Op::Rename { id, before, after } => Op::Rename { id, before: after, after: before },
            Op::Move { id, before, after } => Op::Move { id, before: after, after: before },
        })
        .collect()
}

/// Confirms each operation against a fresh read of Studio. Returns what did not take effect.
pub fn verify(ops: &[Op], readback: &Observed) -> Vec<String> {
    let now = &readback.snapshot.instances;
    let mut problems = vec![];
    for op in ops {
        let id = op.id();
        let found = now.get(id);
        match (op, found) {
            (Op::Delete { .. }, None) => {}
            (Op::Delete { .. }, Some(_)) => problems.push(format!("{id} still exists")),
            (_, None) => problems.push(format!("{id} is missing")),
            (Op::Create { class, name, parent, props, .. }, Some(i)) => {
                if (&i.class, &i.name, &i.parent) != (class, name, parent) {
                    problems.push(format!("{id} was installed as {} {} under {:?}", i.class, i.name, i.parent));
                }
                for (prop, want) in props {
                    if i.props.get(prop) != Some(want) {
                        problems.push(format!("{id}.{prop} reads {} instead of {}", show(i.props.get(prop)), want.display()));
                    }
                }
            }
            (Op::Set { prop, after, .. }, Some(i)) if i.props.get(prop) != Some(after) => {
                problems.push(format!("{id}.{prop} reads {} instead of {}", show(i.props.get(prop)), after.display()));
            }
            (Op::Rename { after, .. }, Some(i)) if i.name != *after => problems.push(format!("{id} is named {}", i.name)),
            (Op::Move { after, .. }, Some(i)) if i.parent != *after => problems.push(format!("{id} is under {:?}", i.parent)),
            _ => {}
        }
    }
    problems
}
