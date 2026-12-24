//! Changing parts of a screen without sending all of it again.

use serde_json::{Map, Value};

use crate::ScreenSpec;

/// JSON merge patch, RFC 7396: null removes, objects merge, anything else replaces.
fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(target) = target else { return };
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            merge(target.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

fn find<'a>(node: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if node["id"] == id {
        return Some(node);
    }
    node.get_mut("children")?.as_array_mut()?.iter_mut().find_map(|c| find(c, id))
}

/// Takes a node out of its parent.
fn take(node: &mut Value, id: &str) -> Option<Value> {
    let children = node.get_mut("children")?.as_array_mut()?;
    match children.iter().position(|c| c["id"] == id) {
        Some(at) => Some(children.remove(at)),
        None => children.iter_mut().find_map(|c| take(c, id)),
    }
}

fn put(parent: &mut Value, node: Value, at: Option<usize>) -> Result<(), String> {
    let children = parent.as_object_mut().ok_or("the parent is not a node")?.entry("children").or_insert_with(|| Value::Array(vec![]));
    let children = children.as_array_mut().ok_or("children is not a list")?;
    children.insert(at.unwrap_or(children.len()).min(children.len()), node);
    Ok(())
}

/// Applies every change or none. Each one names a node by `id` and has any of `set`, `add`, `move` and `delete`.
pub fn apply(spec: &ScreenSpec, screen: Option<&Value>, changes: &[Value]) -> Result<ScreenSpec, String> {
    let mut all = serde_json::to_value(spec).map_err(|e| e.to_string())?;
    if let Some(screen) = screen.and_then(Value::as_object) {
        for (key, value) in screen {
            if !["title", "bindings", "styleProfile"].contains(&key.as_str()) {
                return Err(format!("screen can hold title, bindings and styleProfile, not {key}"));
            }
            merge(&mut all[key], value);
        }
    }
    for (n, change) in changes.iter().enumerate() {
        let id = change["id"].as_str().ok_or_else(|| format!("change {n} needs the id of a node"))?;
        let missing = || format!("change {n}: no node has the id {id:?}");
        let root = &mut all["root"];
        for key in change.as_object().into_iter().flat_map(|c| c.keys()) {
            if !["id", "set", "add", "at", "move", "delete"].contains(&key.as_str()) {
                return Err(format!("change {n}: {key} is not one of set, add, at, move, delete. Properties go in set.props"));
            }
        }
        let at = change["at"].as_u64().map(|a| a as usize);
        if change["delete"] == true {
            take(root, id).ok_or_else(|| if root["id"] == id { "the root cannot be deleted".into() } else { missing() })?;
            continue;
        }
        let node = find(root, id).ok_or_else(missing)?;
        if let Some(set) = change.get("set") {
            if set.get("children").is_some() {
                return Err(format!("change {n}: use add, move and delete for children"));
            }
            merge(node, set);
        }
        for (i, child) in change["add"].as_array().into_iter().flatten().enumerate() {
            put(node, child.clone(), at.map(|a| a + i))?;
        }
        if let Some(parent) = change["move"].as_str() {
            let node = take(root, id).ok_or_else(missing)?;
            put(find(root, parent).ok_or_else(|| format!("change {n}: no node has the id {parent:?}, or it is inside {id:?}"))?, node, at)?;
        }
    }
    ScreenSpec::from_json(&all.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{StyleProfile, kits::KITS};

    #[test]
    fn small_changes_match_a_full_rewrite() {
        let spec = KITS[0].build(&StyleProfile::default());
        let mut wanted = serde_json::to_value(&spec).unwrap();
        let first = wanted["root"]["children"][0]["id"].as_str().unwrap().to_string();
        let root = spec.root.id.clone();
        wanted["title"] = json!("New");
        wanted["root"]["children"][0]["props"]["Visible"] = json!(false);
        let label = json!({ "id": "extra", "type": "TextLabel", "props": { "Text": "Hi" } });
        wanted["root"]["children"].as_array_mut().unwrap().insert(0, label.clone());
        let done = apply(&spec, Some(&json!({ "title": "New" })), &[json!({ "id": first, "set": { "props": { "Visible": false } } }), json!({ "id": root, "add": [label], "at": 0 })]).unwrap();
        assert_eq!(done, ScreenSpec::from_json(&wanted.to_string()).unwrap());
        let back = apply(&done, Some(&json!({ "title": spec.title })), &[json!({ "id": "extra", "delete": true })]).unwrap();
        assert_eq!(back.root.children.len(), spec.root.children.len());
        let moved = apply(&done, None, &[json!({ "id": "extra", "move": first })]).unwrap();
        assert_eq!(moved.root.children[0].children.last().unwrap().id, "extra");
    }

    #[test]
    fn mistakes_change_nothing_and_say_why() {
        let spec = KITS[0].build(&StyleProfile::default());
        let root = spec.root.id.clone();
        for (change, why) in [
            (json!({ "id": "nope", "delete": true }), "no node"), (json!({ "id": root, "delete": true }), "root cannot"), (json!({ "id": root, "props": {} }), "set.props"),
            (json!({ "id": root, "set": { "children": [] } }), "use add"), (json!({ "id": root, "move": root }), "no node"), (json!({}), "needs the id"),
        ] {
            let error = apply(&spec, None, &[change]).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }
}
