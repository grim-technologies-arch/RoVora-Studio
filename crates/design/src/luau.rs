//! Generates the only Luau RoVora runs: fixed templates plus a JSON payload.
//! Agent text never becomes code here; it only ever travels as data.

use std::fmt::Write;

use rovora_contracts::StudioTarget;
use serde_json::{Value as Json, json};

use crate::{
    compiler::{Observed, Op},
    layout::Device,
    schema,
    spec::{Action, AssetMap, MotionKind, Patch, Props, ScreenSpec, resolve_prop},
    style::StyleProfile,
    value::PropValue,
};

const VALUES: &str = include_str!("lua/values.luau");
const OBSERVE: &str = include_str!("lua/observe.luau");
const APPLY: &str = include_str!("lua/apply.luau");
const MEASURE: &str = include_str!("lua/measure.luau");
/// Defines `reply`, which every script that returns data uses.
pub const REPLY: &str = include_str!("lua/reply.luau");
const CONTROLLER: &str = include_str!("lua/controller.luau");

/// A long string whose closing bracket cannot appear in the text.
fn long_string(text: &str) -> String {
    let mut level = 1;
    while text.contains(&format!("]{}]", "=".repeat(level))) || text.ends_with(&format!("]{}", "=".repeat(level))) {
        level += 1;
    }
    let eq = "=".repeat(level);
    format!("[{eq}[{text}]{eq}]")
}

fn script(body: &str, payload: &Json) -> String {
    format!("local PAYLOAD = {}\n{REPLY}\n{VALUES}\n{body}", long_string(&payload.to_string()))
}

pub fn observe(screen_id: &str, root_name: &str, place: Option<&StudioTarget>) -> String {
    let classes = schema::CLASSES.iter().chain(&["LocalScript"]);
    let table: serde_json::Map<String, Json> = classes.map(|c| (c.to_string(), json!(schema::prop_names(c)))).collect();
    script(OBSERVE, &json!({ "screenId": screen_id, "rootName": root_name, "schema": table, "place": place }))
}

pub fn apply(screen_id: &str, ops: &[Op], soft: bool, label: &str, place: &StudioTarget) -> String {
    script(APPLY, &json!({ "screenId": screen_id, "ops": ops, "soft": soft, "label": label, "place": place }))
}

pub fn measure(screen_id: &str, insets: &str, devices: &[Device], show: &[String], place: &StudioTarget) -> String {
    let devices: Vec<Json> = devices
        .iter()
        .map(|d| {
            let area = d.area(insets);
            json!({ "name": d.name, "width": area.w, "height": area.h })
        })
        .collect();
    script(MEASURE, &json!({ "screenId": screen_id, "devices": devices, "show": show, "place": place }))
}

/// The key and number of pieces when a reply was too long to send at once.
pub fn pieces(text: &str) -> Option<(String, usize)> {
    let rest = &text[text.find("<<RVP>>")? + 7..];
    let (key, count) = rest[..rest.find("<</RVP>>")?].split_once('|')?;
    let plain = key.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | '-' | '+'));
    Some((key.to_string(), count.parse().ok().filter(|n| plain && (1..=400).contains(n))?))
}

/// Reads one piece, counted from 1, and forgets the reply after the last.
pub fn piece(key: &str, index: usize) -> String {
    format!(
        "local held = (_G :: any).RoVoraReply\nif not held or held.key ~= {} then error('RV_REPLY_LOST: another task used Studio at the same time', 0) end\n\
         local text = held.pieces[{index}]\nif {index} == #held.pieces then (_G :: any).RoVoraReply = nil end\nreturn '<<RV>>' .. text .. '<</RV>>'",
        quote(key)
    )
}

/// The text between the markers.
pub fn inside(text: &str) -> Result<&str, String> {
    let start = text.find("<<RV>>").ok_or_else(|| format!("Studio returned no result: {}", text.chars().take(400).collect::<String>()))?;
    let rest = &text[start + 6..];
    Ok(&rest[..rest.rfind("<</RV>>").ok_or("Studio's reply was cut off")?])
}

/// Extracts the marked JSON reply from a tool result.
pub fn reply(text: &str) -> Result<Json, String> {
    decode(inside(text)?)
}

pub fn decode(body: &str) -> Result<Json, String> {
    serde_json::from_str(body)
        .or_else(|_| serde_json::from_str::<String>(&format!("\"{body}\"")).and_then(|s| serde_json::from_str(&s)))
        .map_err(|e| format!("Studio returned malformed JSON: {e}"))
}

pub fn parse_observed(screen_id: &str, mut json: Json) -> Result<Observed, String> {
    // Luau cannot tell an empty map from an empty list.
    fn fix(value: &mut Json) {
        if value.as_array().is_some_and(Vec::is_empty) {
            *value = json!({});
        }
    }
    for key in ["instances", "foreign", "defaults"] {
        if let Some(value) = json.get_mut(key) {
            fix(value);
        }
    }
    let instances = json.get_mut("instances").and_then(Json::as_object_mut).ok_or("Studio's reply has no instances")?;
    for instance in instances.values_mut() {
        if let Some(props) = instance.get_mut("props") {
            fix(props);
        }
    }
    let read = |e: serde_json::Error| format!("Studio's reply did not match the expected shape: {e}");
    let mut observed = Observed {
        foreign: serde_json::from_value(json["foreign"].take()).map_err(read)?,
        defaults: serde_json::from_value(json["defaults"].take()).map_err(read)?,
        name_taken: json["nameTaken"].as_bool().unwrap_or(false),
        duplicates: serde_json::from_value(json["duplicates"].take()).unwrap_or_default(),
        ..Default::default()
    };
    observed.snapshot.screen_id = screen_id.into();
    observed.snapshot.instances = serde_json::from_value(json["instances"].take()).map_err(read)?;
    for values in observed.snapshot.instances.values_mut().map(|i| &mut i.props).chain(observed.defaults.values_mut()) {
        for value in values.values_mut() {
            *value = value.clone().canonical();
        }
    }
    Ok(observed)
}

pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn literal(value: &PropValue) -> String {
    use PropValue::*;
    match value {
        Bool(b) => b.to_string(),
        Number(n) => n.to_string(),
        Text(s) => quote(s),
        UDim(v) => format!("UDim.new({}, {})", v[0], v[1]),
        UDim2(v) => format!("UDim2.new({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
        Vector2(v) => format!("Vector2.new({}, {})", v[0], v[1]),
        Color(c) => format!("Color3.fromRGB({}, {}, {})", c[0], c[1], c[2]),
        Enum(e) => format!("Enum.{e}"),
        Rect(v) => format!("Rect.new({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
        Colors(v) => format!(
            "ColorSequence.new({{{}}})",
            v.iter().map(|k| format!("ColorSequenceKeypoint.new({}, Color3.fromRGB({}, {}, {}))", k.0, k.1, k.2, k.3)).collect::<Vec<_>>().join(", ")
        ),
        Numbers(v) => format!(
            "NumberSequence.new({{{}}})",
            v.iter().map(|k| format!("NumberSequenceKeypoint.new({}, {})", k.0, k.1)).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The LocalScript that makes the screen interactive, or `None` when nothing needs one.
/// Callers must have validated the spec.
pub fn controller(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap) -> Option<String> {
    let table = |id: &str, props: &Props| -> String {
        let class = spec.root.find(id).map_or("", |n| n.class.as_str());
        let items = props.iter().filter_map(|(k, v)| resolve_prop(class, k, v, style, assets).ok().map(|v| format!("{k} = {}", literal(&v))));
        format!("{{ {} }}", items.collect::<Vec<_>>().join(", "))
    };
    let patches = |list: &[Patch]| -> String {
        let items = list.iter().map(|p| format!("\t\t\t{{ node = {}, props = {} }},\n", quote(&p.node), table(&p.node, &p.props)));
        format!("{{\n{}\t\t}}", items.collect::<String>())
    };
    let mut states = String::new();
    spec.root.walk(&mut |node, _| {
        if !node.states.is_empty() {
            let _ = writeln!(states, "\t[{}] = {{", quote(&node.id));
            for (state, props) in &node.states {
                let _ = writeln!(states, "\t\t{state} = {},", table(&node.id, props));
            }
            states.push_str("\t},\n");
        }
    });
    let (mut motions, mut grow) = (String::new(), vec![]);
    spec.root.walk(&mut |node, _| {
        for m in &node.motion {
            let (amount, seconds) = m.settings();
            let kind = format!("{:?}", m.kind).to_lowercase();
            let _ = writeln!(
                motions, "\t{{ node = {}, kind = \"{kind}\", amount = {amount}, seconds = {seconds}, delay = {}, x = {}, y = {} }},",
                quote(&node.id), m.delay.unwrap_or(0.0), m.x.unwrap_or(0.0), m.y.unwrap_or(0.0),
            );
        }
        let pulses = node.motion.iter().any(|m| m.kind == MotionKind::Pulse);
        if crate::schema::is_button(&node.class) && !pulses && node.children.iter().any(|c| c.class == "UIScale") && !spec.bindings.iter().any(|b| b.action.opens(&node.id)) {
            grow.push(quote(&node.id));
        }
    });
    if states.is_empty() && spec.bindings.is_empty() && motions.is_empty() && grow.is_empty() {
        return None;
    }
    let mut bindings = String::new();
    for b in &spec.bindings {
        let (kind, extra) = match &b.action {
            Action::Show { target } => ("show", format!(", target = {}", quote(target))),
            Action::Hide { target } => ("hide", format!(", target = {}", quote(target))),
            Action::ToggleVisible { target } => ("toggleVisible", format!(", target = {}", quote(target))),
            Action::ToggleValue { key, default, on, off } => (
                "toggleValue",
                format!(", key = {}, default = {default},\n\t\ton = {},\n\t\toff = {}", quote(key), patches(on), patches(off)),
            ),
            Action::Controller => ("controller", String::new()),
        };
        let _ = writeln!(bindings, "\t{{ name = {}, node = {}, kind = \"{kind}\"{extra} }},", quote(&b.name), quote(&b.node));
    }
    let easing = match style.motion.easing.as_str() {
        e @ ("Back" | "Quad" | "Quint" | "Sine" | "Cubic" | "Exponential" | "Elastic" | "Bounce" | "Linear") => e,
        _ => "Quad",
    };
    Some(format!(
        "-- Generated by RoVora Studio for screen {id}. Manual edits are kept and reported as conflicts.\n\
         -- Listen from game code: gui.RoVoraEvents.<binding>.Event:Connect(...)\n\
         local OPEN, PRESS, EASING = {open}, {press}, Enum.EasingStyle.{easing}\n\
         local STATES: {{ [string]: {{ [string]: {{ [string]: any }} }} }} = {{\n{states}}}\n\
         local BINDINGS: {{ any }} = {{\n{bindings}}}\n\
         local GROW = {{ {grow} }}\n\
         local MOTIONS: {{ any }} = {{\n{motions}}}\n\n{CONTROLLER}",
        grow = grow.join(", "),
        id = quote(&spec.screen_id), open = style.motion.open_seconds, press = style.motion.press_seconds,
    ))
}
