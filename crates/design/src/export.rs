//! Rojo `.model.json` export, the documented text format for instance trees.

use serde_json::{Map, Value as Json, json};

use crate::{compiler::Snapshot, value::PropValue};

fn value(v: &PropValue) -> Json {
    use PropValue::*;
    let unit = |c: u8| c as f64 / 255.0;
    match v {
        Bool(b) => json!(b),
        Number(n) => json!(n),
        Text(s) => json!(s),
        UDim(v) => json!({ "UDim": v }),
        UDim2(v) => json!({ "UDim2": [[v[0], v[1]], [v[2], v[3]]] }),
        Vector2(v) => json!({ "Vector2": v }),
        Color(c) => json!({ "Color3": c.map(unit) }),
        Enum(e) => json!(e.split_once('.').map_or(e.as_str(), |(_, i)| i)),
        Rect(v) => json!({ "Rect": [[v[0], v[1]], [v[2], v[3]]] }),
        Colors(k) => json!({ "ColorSequence": { "keypoints": k.iter().map(|k| json!({ "time": k.0, "color": [unit(k.1), unit(k.2), unit(k.3)] })).collect::<Vec<_>>() } }),
        Numbers(k) => json!({ "NumberSequence": { "keypoints": k.iter().map(|k| json!({ "time": k.0, "value": k.1, "envelope": 0.0 })).collect::<Vec<_>>() } }),
    }
}

pub fn rojo_model(snapshot: &Snapshot) -> Json {
    fn node(snapshot: &Snapshot, id: &str) -> Json {
        let i = &snapshot.instances[id];
        let mut attributes = json!({ "RoVoraId": id });
        if i.parent.is_none() {
            attributes["RoVoraScreen"] = json!(snapshot.screen_id);
        }
        let children: Vec<Json> =
            snapshot.instances.iter().filter(|(_, c)| c.parent.as_deref() == Some(id)).map(|(id, _)| node(snapshot, id)).collect();
        let props: Map<String, Json> = i.props.iter().map(|(k, v)| (k.clone(), value(v))).collect();
        json!({ "name": i.name, "className": i.class, "properties": props, "attributes": attributes, "children": children })
    }
    snapshot.instances.iter().find(|(_, i)| i.parent.is_none()).map_or(Json::Null, |(id, _)| node(snapshot, id))
}
