//! Properties as Studio's Properties window shows them: grouped, with Roblox's defaults,
//! and written the way Studio writes them.

use serde_json::{Value as Json, json};

use crate::{schema::{self, Kind}, spec::Node};

/// Shown for a property RoVora works out itself when the design leaves it out.
pub const AUTO: &str = "Auto";

/// Roblox's own category for a property.
pub fn category(class: &str, name: &str) -> &'static str {
    match name {
        "Selectable" => "Selection",
        "ClipsDescendants" => "Behavior",
        "ScreenInsets" => "Appearance",
        "HorizontalAlignment" | "VerticalAlignment" => "Alignment",
        "Padding" | "CellPadding" | "CellSize" => "Appearance",
        _ if matches!(class, "UICorner" | "UIStroke" | "UIGradient") => "Appearance",
        _ if class.starts_with("UI") => "Behavior",
        _ if name.starts_with("Text") || matches!(name, "Font" | "LineHeight" | "RichText") => "Text",
        _ if name.starts_with("Image") || matches!(name, "ScaleType" | "SliceCenter" | "SliceScale" | "TileSize" | "ResampleMode") => "Image",
        _ if name.starts_with("Scroll") || matches!(name, "AutomaticCanvasSize" | "CanvasSize") => "Scrolling",
        _ => "Data",
    }
}

/// Every property of a class in Studio's grouping, with what makes the class special first.
pub fn sections(class: &str) -> Vec<(&'static str, Vec<&'static str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = vec![];
    for wanted in ["Text", "Image", "Scrolling", "Appearance", "Data", "Alignment", "Behavior", "Selection"] {
        let mut names: Vec<&str> = schema::prop_names(class).into_iter().filter(|n| category(class, n) == wanted).collect();
        names.sort_unstable();
        if !names.is_empty() {
            out.push((wanted, names));
        }
    }
    out
}

/// What an element has when the design says nothing, including what the compiler fills in.
pub fn default(node: &Node, name: &str) -> Json {
    let class = node.class.as_str();
    match name {
        "LayoutOrder" | "ZIndex" => json!(AUTO),
        "Enabled" | "Visible" => json!(true),
        "AutoButtonColor" => json!(node.states.is_empty()),
        "Active" => json!(schema::is_button(class) || class == "ScrollingFrame"),
        "Selectable" => json!(schema::is_button(class) || class == "ScrollingFrame"),
        "ClipsDescendants" => json!(matches!(class, "ScrollingFrame" | "CanvasGroup")),
        "ResetOnSpawn" | "RichText" | "TextScaled" | "TextWrapped" | "Modal" | "Wraps" => json!(false),
        "DisplayOrder" | "BackgroundTransparency" | "BorderSizePixel" | "TextTransparency" | "ImageTransparency" | "FillDirectionMaxCells" => json!(0),
        "Rotation" => json!(0),
        "ZIndexBehavior" => json!("Sibling"),
        "ScreenInsets" => json!("CoreUISafeInsets"),
        "AutomaticSize" | "AutomaticCanvasSize" | "TextTruncate" => json!("None"),
        "BackgroundColor3" => json!("#A3A2A5"),
        "TextColor3" => json!("#1B2A35"),
        "ImageColor3" | "ScrollBarImageColor3" => json!("#FFFFFF"),
        "AnchorPoint" | "Offset" | "MinSize" => json!([0, 0]),
        "MaxSize" => json!("inf, inf"),
        "Position" | "Size" => json!([0, 0, 0, 0]),
        "Text" => json!(if class == "TextButton" { "Button" } else { "Label" }),
        "Font" => json!("Legacy"),
        "TextSize" => json!(8),
        "LineHeight" | "SliceScale" | "Scale" | "Thickness" | "AspectRatio" | "MinTextSize" => json!(1),
        "TextXAlignment" | "TextYAlignment" => json!("Center"),
        "Image" => json!(""),
        "ScaleType" => json!("Stretch"),
        "SliceCenter" => json!([0, 0, 0, 0]),
        "TileSize" if node.props.get("ScaleType").and_then(Json::as_str) == Some("Tile") => json!([0, 48, 0, 48]),
        "TileSize" => json!([1, 0, 1, 0]),
        "ResampleMode" => json!("Default"),
        "CanvasSize" => json!([0, 0, 2, 0]),
        "ScrollBarThickness" => json!(12),
        "ScrollingDirection" => json!("XY"),
        "CornerRadius" => json!([0, 8]),
        "ApplyStrokeMode" => json!("Contextual"),
        "Color" if class == "UIGradient" => json!(["#FFFFFF", "#FFFFFF"]),
        "Color" => json!("#000000"),
        "LineJoinMode" => json!("Round"),
        "Transparency" if class == "UIGradient" => json!([0, 0]),
        "Transparency" => json!(0),
        "FillDirection" => json!(if class == "UIGridLayout" { "Horizontal" } else { "Vertical" }),
        "HorizontalAlignment" => json!("Left"),
        "VerticalAlignment" => json!("Top"),
        "SortOrder" => json!("LayoutOrder"),
        "CellPadding" => json!([0, 5, 0, 5]),
        "CellSize" => json!([0, 100, 0, 100]),
        "AspectType" => json!("FitWithinMaxSize"),
        "DominantAxis" => json!("Width"),
        "MaxTextSize" => json!(100),
        n if n.starts_with("Padding") => json!([0, 0]),
        _ => Json::Null,
    }
}

/// A value in Studio's notation. Style tokens stay as they are.
pub fn write(kind: &Kind, value: &Json) -> String {
    fn one(v: &Json) -> String {
        match v {
            Json::String(s) => s.clone(),
            Json::Number(n) => match n.as_f64() {
                // Six digits is more than Studio shows, and hides rounding noise such as 0.30000000000000004.
                Some(f) => ((f * 1e6).round() / 1e6).to_string(),
                None => n.to_string(),
            },
            other => other.to_string(),
        }
    }
    let Json::Array(items) = value else {
        return if matches!(kind, Kind::UDim) && value.is_number() { format!("0, {}", one(value)) } else { one(value) };
    };
    let parts: Vec<String> = items.iter().map(one).collect();
    match (kind, parts.as_slice()) {
        (Kind::UDim2, [a, b, c, d]) => format!("{{{a}, {b}}}, {{{c}, {d}}}"),
        _ => parts.join(", "),
    }
}

/// Reads what a person typed: Studio's notation, JSON, or a style token. The result is still checked by the schema.
pub fn read(kind: &Kind, text: &str) -> Json {
    let one = |t: &str| match t.trim().trim_matches('"') {
        t if t.starts_with(['$', '#']) => json!(t),
        t => serde_json::from_str::<serde_json::Number>(t).map(Json::Number).or_else(|_| t.parse::<f64>().map(|n| json!(n))).unwrap_or_else(|_| json!(t)),
    };
    let trimmed = text.trim();
    match kind {
        Kind::Text => json!(text),
        Kind::Bool => json!(trimmed.eq_ignore_ascii_case("true")),
        Kind::Color | Kind::Enum { .. } => json!(trimmed),
        // Studio accepts a bare asset number too.
        Kind::Asset if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) => json!(format!("rbxassetid://{trimmed}")),
        Kind::Asset => json!(trimmed),
        Kind::Number { .. } => one(trimmed),
        _ => {
            let bare = trimmed.replace(['{', '}', '[', ']'], " ");
            let mut parts: Vec<Json> = bare.split(',').map(one).collect();
            if matches!(kind, Kind::UDim | Kind::UDim2) && parts.len() == 1 { parts.remove(0) } else { Json::Array(parts) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{spec::resolve_prop, style::StyleProfile};

    #[test]
    fn every_property_has_one_place_and_a_real_default() {
        for class in schema::CLASSES {
            let node = Node::new("n", class);
            let listed: Vec<&str> = sections(class).into_iter().flat_map(|(_, n)| n).collect();
            assert_eq!(listed.len(), schema::prop_names(class).len(), "{class}");
            for name in listed {
                let value = default(&node, name);
                if value == AUTO || name == "MaxSize" || name == "Font" {
                    continue;
                }
                resolve_prop(class, name, &value, &StyleProfile::default(), &Default::default()).unwrap_or_else(|e| panic!("{class}: {e}"));
                // What is shown reads back as the same value.
                let kind = schema::prop(class, name).unwrap();
                assert_eq!(write(kind, &read(kind, &write(kind, &value))), write(kind, &value), "{class}.{name}");
            }
        }
    }

    #[test]
    fn values_use_studio_notation() {
        assert_eq!(write(&Kind::UDim2, &json!([0.77, 0, 0.5, 0])), "{0.77, 0}, {0.5, 0}");
        assert_eq!(read(&Kind::UDim2, "{0.77, 0}, {0.5, 0}"), json!([0.77, 0, 0.5, 0]));
        assert_eq!(read(&Kind::UDim2, "[0,470,0,470]"), json!([0, 470, 0, 470]));
        assert_eq!(read(&Kind::UDim, "0, $radius.md"), json!([0, "$radius.md"]));
        assert_eq!(write(&Kind::UDim, &json!("$radius.md")), "$radius.md");
        assert_eq!(read(&Kind::UDim, "$radius.md"), json!("$radius.md"));
        assert_eq!(read(&Kind::Asset, "111111111111111"), json!("rbxassetid://111111111111111"));
        assert_eq!(read(&Kind::Text, " 12 "), json!(" 12 "));
    }
}
