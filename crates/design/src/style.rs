//! The versioned, user-editable style shared by every design workflow.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::value::parse_hex;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    pub name: String,
    pub source: String,
    pub usage_rights: String,
    pub relevance: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Motion {
    pub open_seconds: f64,
    pub press_seconds: f64,
    pub easing: String,
}

impl Default for Motion {
    fn default() -> Self {
        Self { open_seconds: 0.22, press_seconds: 0.09, easing: "Back".into() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleProfile {
    pub schema_version: u32,
    pub id: String,
    pub revision: u32,
    pub name: String,
    pub genre: String,
    pub audience: String,
    pub art_direction: String,
    pub colors: BTreeMap<String, String>,
    pub fonts: BTreeMap<String, String>,
    pub text: BTreeMap<String, f64>,
    pub space: BTreeMap<String, f64>,
    pub radius: BTreeMap<String, f64>,
    pub stroke: BTreeMap<String, f64>,
    pub motion: Motion,
    pub icon_style: String,
    pub mobile_rules: Vec<String>,
    pub references: Vec<Reference>,
}

fn map<V: Clone>(items: &[(&str, V)]) -> BTreeMap<String, V> {
    items.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

impl Default for StyleProfile {
    fn default() -> Self {
        Self::presets().remove(0)
    }
}

impl StyleProfile {
    fn preset(id: &str, name: &str, direction: &str, colors: [&str; 10], display: &str, body: &str, radius: f64, stroke: f64) -> Self {
        let keys = ["background", "surface", "raised", "primary", "primaryText", "accent", "text", "muted", "outline", "danger"];
        Self {
            schema_version: 1,
            id: id.into(),
            revision: 1,
            name: name.into(),
            genre: "Simulator".into(),
            audience: "All ages".into(),
            art_direction: direction.into(),
            colors: keys.iter().zip(colors).map(|(k, c)| (k.to_string(), c.to_string())).collect(),
            fonts: map(&[("heading", display.to_string()), ("body", body.to_string())]),
            text: map(&[("title", 30.0), ("heading", 22.0), ("body", 18.0), ("caption", 14.0)]),
            space: map(&[("xs", 4.0), ("sm", 8.0), ("md", 14.0), ("lg", 22.0)]),
            radius: map(&[("sm", radius * 0.5), ("md", radius), ("lg", radius * 1.6), ("pill", 999.0)]),
            stroke: map(&[("thin", (stroke * 0.5).max(1.0)), ("thick", stroke)]),
            motion: Motion::default(),
            icon_style: "Filled, single weight".into(),
            mobile_rules: vec![
                "Touch targets are at least 44 px".into(),
                "Keep controls clear of the thumbstick and jump button".into(),
            ],
            references: vec![],
        }
    }

    pub fn presets() -> Vec<Self> {
        vec![
            Self::preset(
                "midnight-arcade", "Midnight Arcade", "Deep navy panels, one electric accent, soft depth",
                ["#0E1220", "#171D31", "#232B47", "#6C5CFF", "#FFFFFF", "#35E0B8", "#F3F5FF", "#A3ACCB", "#3A4468", "#D93A57"],
                "BuilderSansExtraBold", "BuilderSansMedium", 14.0, 2.0,
            ),
            Self::preset(
                "candy-pop", "Candy Pop", "Bright toy-like surfaces, chunky outlines, playful type",
                ["#FFF4DC", "#FFFFFF", "#FFE3F1", "#D6246E", "#FFFFFF", "#0B7FC2", "#2A1636", "#6D5A78", "#2A1636", "#C62828"],
                "FredokaOne", "BuilderSansBold", 20.0, 4.0,
            ),
            Self::preset(
                "ember-forge", "Ember Forge", "Dark iron, warm ember light, squared corners",
                ["#16110E", "#231B16", "#33271F", "#F08A24", "#1B1108", "#FFD166", "#FFF3E2", "#C2AD98", "#594536", "#D8432F"],
                "Oswald", "BuilderSansMedium", 6.0, 2.0,
            ),
        ]
    }

    /// Expands `$group.name`. `None` means the string is not a token reference.
    pub fn token(&self, text: &str) -> Option<Result<Json, String>> {
        let path = text.strip_prefix('$')?;
        let found = path.split_once('.').and_then(|(group, name)| match group {
            "color" => self.colors.get(name).map(|c| json!(c)),
            "font" => self.fonts.get(name).map(|f| json!(f)),
            "text" => self.text.get(name).map(|n| json!(n)),
            "space" => self.space.get(name).map(|n| json!(n)),
            "radius" => self.radius.get(name).map(|n| json!(n)),
            "stroke" => self.stroke.get(name).map(|n| json!(n)),
            _ => None,
        });
        Some(found.ok_or_else(|| format!("unknown style token {text}")))
    }

    /// Resolves tokens anywhere inside a value, including inside lists.
    pub fn resolve(&self, json: &Json) -> Result<Json, String> {
        match json {
            Json::String(s) => self.token(s).unwrap_or_else(|| Ok(json.clone())),
            Json::Array(items) => items.iter().map(|i| self.resolve(i)).collect::<Result<Vec<_>, _>>().map(Json::Array),
            other => Ok(other.clone()),
        }
    }

    pub fn validate(&self) -> Vec<String> {
        let mut errors = vec![];
        if self.schema_version != 1 {
            errors.push(format!("unsupported StyleProfile schemaVersion {}", self.schema_version));
        }
        for (name, color) in &self.colors {
            if parse_hex(color).is_none() {
                errors.push(format!("color {name}: {color:?} is not #RRGGBB"));
            }
        }
        for (name, font) in &self.fonts {
            if !crate::schema::FONTS.contains(&font.as_str()) {
                errors.push(format!("font {name}: {font:?} is not supported"));
            }
        }
        for (group, values) in [("text", &self.text), ("space", &self.space), ("radius", &self.radius), ("stroke", &self.stroke)] {
            for (name, n) in values {
                if !n.is_finite() || *n < 0.0 {
                    errors.push(format!("{group} {name}: {n} must be zero or more"));
                }
            }
        }
        errors
    }

    /// A compact token listing for an agent's context.
    pub fn brief(&self) -> String {
        let list = |g: &str, m: &BTreeMap<String, f64>| m.iter().map(|(k, v)| format!("${g}.{k}={v}")).collect::<Vec<_>>().join(" ");
        let strings = |g: &str, m: &BTreeMap<String, String>| m.iter().map(|(k, v)| format!("${g}.{k}={v}")).collect::<Vec<_>>().join(" ");
        format!(
            "{} (id {}, rev {}): {}. Genre {}, audience {}.\n{}\n{}\n{}\n{}\n{}\n{}\nMobile: {}",
            self.name, self.id, self.revision, self.art_direction, self.genre, self.audience,
            strings("color", &self.colors), strings("font", &self.fonts), list("text", &self.text), list("space", &self.space),
            list("radius", &self.radius), list("stroke", &self.stroke), self.mobile_rules.join("; "),
        )
    }
}
