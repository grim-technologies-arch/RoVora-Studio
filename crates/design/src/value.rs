//! Property values with one canonical form, so equal designs compare equal.

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::schema::Kind;

/// The tagged JSON form is also the wire format used by the generated Luau.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v")]
pub enum PropValue {
    Bool(bool),
    Number(f64),
    Text(String),
    /// scale, offset
    UDim([f64; 2]),
    /// x scale, x offset, y scale, y offset
    UDim2([f64; 4]),
    Vector2([f64; 2]),
    /// 8-bit channels, matching Color3.fromRGB
    Color([u8; 3]),
    /// "EnumType.Item"
    Enum(String),
    /// min x, min y, max x, max y
    Rect([f64; 4]),
    /// time, r, g, b
    Colors(Vec<(f64, u8, u8, u8)>),
    /// time, value
    Numbers(Vec<(f64, f64)>),
}

fn round(n: f64) -> f64 {
    let r = (n * 10_000.0).round() / 10_000.0;
    if r == 0.0 { 0.0 } else { r }
}

impl PropValue {
    /// Roblox stores most numbers as f32. Rounding makes round-trips compare equal.
    pub fn canonical(self) -> Self {
        use PropValue::*;
        match self {
            Number(n) => Number(round(n)),
            UDim(v) => UDim([round(v[0]), v[1].round()]),
            UDim2(v) => UDim2([round(v[0]), v[1].round(), round(v[2]), v[3].round()]),
            Vector2(v) => Vector2(v.map(round)),
            Rect(v) => Rect(v.map(round)),
            Colors(v) => Colors(v.into_iter().map(|(t, r, g, b)| (round(t), r, g, b)).collect()),
            Numbers(v) => Numbers(v.into_iter().map(|(t, n)| (round(t), round(n))).collect()),
            Text(s) => Text(s.replace("\r\n", "\n")),
            // Studio reads the Montserrat fonts back under their older Gotham names.
            Enum(e) => Enum(match e.strip_prefix("Font.Montserrat") {
                Some(weight) => format!("Font.Gotham{weight}"),
                None => e,
            }),
            other => other,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        if let PropValue::Number(n) = self { Some(*n) } else { None }
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let PropValue::Bool(b) = self { Some(*b) } else { None }
    }
    pub fn as_text(&self) -> Option<&str> {
        if let PropValue::Text(s) = self { Some(s) } else { None }
    }
    pub fn as_color(&self) -> Option<[u8; 3]> {
        if let PropValue::Color(c) = self { Some(*c) } else { None }
    }
    /// The item part of an enum value.
    pub fn enum_item(&self) -> Option<&str> {
        if let PropValue::Enum(s) = self { s.split_once('.').map(|(_, i)| i) } else { None }
    }

    /// Short human-readable form for diffs and inspectors.
    pub fn display(&self) -> String {
        use PropValue::*;
        match self {
            Bool(b) => b.to_string(),
            Number(n) => n.to_string(),
            Text(s) if s.chars().count() > 48 => format!("\"{}…\"", s.chars().take(46).collect::<String>()),
            Text(s) => format!("\"{s}\""),
            UDim(v) => format!("{{{}, {}}}", v[0], v[1]),
            UDim2(v) => format!("{{{}, {}}}, {{{}, {}}}", v[0], v[1], v[2], v[3]),
            Vector2(v) => format!("{}, {}", v[0], v[1]),
            Color(c) => format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
            Enum(e) => e.split_once('.').map_or(e.clone(), |(_, i)| i.to_string()),
            Rect(v) => format!("{}, {} – {}, {}", v[0], v[1], v[2], v[3]),
            Colors(v) => v.iter().map(|c| format!("#{:02X}{:02X}{:02X}", c.1, c.2, c.3)).collect::<Vec<_>>().join(" → "),
            Numbers(v) => v.iter().map(|n| n.1.to_string()).collect::<Vec<_>>().join(" → "),
        }
    }
}

pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn numbers<const N: usize>(json: &Json) -> Option<[f64; N]> {
    let list = json.as_array()?;
    if list.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(list) {
        *slot = item.as_f64().filter(|n| n.is_finite())?;
    }
    Some(out)
}

/// Parses the friendly authoring form (`"#FF0000"`, `[0, 12]`, `"Center"`) for a property kind.
pub fn parse(kind: &Kind, json: &Json) -> Result<PropValue, String> {
    let fail = || format!("expected {}, got {json}", kind.describe());
    let value = match kind {
        Kind::Bool => PropValue::Bool(json.as_bool().ok_or_else(fail)?),
        Kind::Number { min, max } => {
            let n = json.as_f64().ok_or_else(fail)?;
            if n < *min || n > *max {
                return Err(format!("{n} is outside {min}..{max}"));
            }
            PropValue::Number(n)
        }
        Kind::Text => PropValue::Text(json.as_str().ok_or_else(fail)?.to_string()),
        Kind::UDim => match json.as_f64() {
            Some(offset) => PropValue::UDim([0.0, offset]),
            None => PropValue::UDim(numbers(json).ok_or_else(fail)?),
        },
        Kind::UDim2 => PropValue::UDim2(numbers(json).ok_or_else(fail)?),
        Kind::Vector2 => PropValue::Vector2(numbers(json).ok_or_else(fail)?),
        Kind::Rect => PropValue::Rect(numbers(json).ok_or_else(fail)?),
        Kind::Color => PropValue::Color(json.as_str().and_then(parse_hex).ok_or_else(fail)?),
        Kind::Asset => {
            let text = json.as_str().ok_or_else(fail)?;
            let ok = text.is_empty()
                || text.starts_with("rbxasset://")
                || text.strip_prefix("rbxassetid://").is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
            if !ok {
                return Err(format!("{text:?} is not a Roblox content id; use \"asset:<local id>\" for local art"));
            }
            PropValue::Text(text.to_string())
        }
        Kind::Enum { name, items } => {
            let item = json.as_str().ok_or_else(fail)?;
            let item = item.rsplit('.').next().unwrap_or(item);
            if !items.contains(&item) {
                return Err(format!("{item:?} is not in {}", items.join(", ")));
            }
            PropValue::Enum(format!("{name}.{item}"))
        }
        Kind::Colors => {
            let list = json.as_array().filter(|l| (2..=20).contains(&l.len())).ok_or_else(fail)?;
            let last = (list.len() - 1) as f64;
            let colors = list
                .iter()
                .enumerate()
                .map(|(i, c)| c.as_str().and_then(parse_hex).map(|c| (i as f64 / last, c[0], c[1], c[2])))
                .collect::<Option<Vec<_>>>();
            PropValue::Colors(colors.ok_or_else(fail)?)
        }
        Kind::Numbers => {
            let list = json.as_array().filter(|l| (2..=20).contains(&l.len())).ok_or_else(fail)?;
            let last = (list.len() - 1) as f64;
            let values = list.iter().enumerate().map(|(i, n)| n.as_f64().map(|n| (i as f64 / last, n))).collect::<Option<Vec<_>>>();
            PropValue::Numbers(values.ok_or_else(fail)?)
        }
    };
    Ok(value.canonical())
}
