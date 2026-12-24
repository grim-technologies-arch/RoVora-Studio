//! The native Roblox UI classes and properties RoVora manages.
//!
//! This is an allow-list: anything absent is rejected instead of being passed through.

#[derive(Clone, Debug)]
pub enum Kind {
    Bool,
    Number { min: f64, max: f64 },
    Text,
    UDim,
    UDim2,
    Vector2,
    Rect,
    Color,
    Asset,
    Enum { name: &'static str, items: &'static [&'static str] },
    Colors,
    Numbers,
}

impl Kind {
    pub fn describe(&self) -> String {
        match self {
            Kind::Bool => "true or false".into(),
            Kind::Number { min, max } => format!("a number {min}..{max}"),
            Kind::Text => "a string".into(),
            Kind::UDim => "[scale, offset] or an offset".into(),
            Kind::UDim2 => "[xScale, xOffset, yScale, yOffset]".into(),
            Kind::Vector2 => "[x, y]".into(),
            Kind::Rect => "[minX, minY, maxX, maxY]".into(),
            Kind::Color => "\"#RRGGBB\"".into(),
            Kind::Asset => "\"rbxassetid://…\"".into(),
            Kind::Enum { items, .. } => format!("one of {}", items.join(", ")),
            Kind::Colors => "a list of 2 to 20 \"#RRGGBB\"".into(),
            Kind::Numbers => "a list of 2 to 20 numbers".into(),
        }
    }
}

const ANY: Kind = Kind::Number { min: -1e6, max: 1e6 };
const UNIT: Kind = Kind::Number { min: 0.0, max: 1.0 };
const H: Kind = Kind::Enum { name: "HorizontalAlignment", items: &["Left", "Center", "Right"] };
const V: Kind = Kind::Enum { name: "VerticalAlignment", items: &["Top", "Center", "Bottom"] };
const SORT: Kind = Kind::Enum { name: "SortOrder", items: &["LayoutOrder", "Name"] };
const FILL: Kind = Kind::Enum { name: "FillDirection", items: &["Vertical", "Horizontal"] };
const AUTO: Kind = Kind::Enum { name: "AutomaticSize", items: &["None", "X", "Y", "XY"] };
pub const FONTS: &[&str] = &[
    "BuilderSans", "BuilderSansMedium", "BuilderSansBold", "BuilderSansExtraBold", "Gotham", "GothamMedium", "GothamBold",
    "GothamBlack", "Montserrat", "MontserratMedium", "MontserratBold", "MontserratBlack", "FredokaOne", "LuckiestGuy", "Bangers", "Nunito", "Ubuntu", "Roboto",
    "RobotoMono", "RobotoCondensed", "SourceSans", "SourceSansSemibold", "SourceSansBold", "Oswald", "PermanentMarker", "TitilliumWeb", "Arcade", "Cartoon", "Creepster",
    "DenkOne", "Kalam", "Michroma", "PatrickHand", "Sarpanch", "Jura", "JosefinSans",
];

type Prop = (&'static str, Kind);

const SCREEN: &[Prop] = &[
    ("Enabled", Kind::Bool),
    ("DisplayOrder", ANY),
    ("ResetOnSpawn", Kind::Bool),
    ("ZIndexBehavior", Kind::Enum { name: "ZIndexBehavior", items: &["Sibling", "Global"] }),
    ("ScreenInsets", Kind::Enum { name: "ScreenInsets", items: &["None", "DeviceSafeInsets", "CoreUISafeInsets", "TopbarSafeInsets"] }),
];
const GUI: &[Prop] = &[
    ("Active", Kind::Bool),
    ("AnchorPoint", Kind::Vector2),
    ("AutomaticSize", AUTO),
    ("BackgroundColor3", Kind::Color),
    ("BackgroundTransparency", UNIT),
    ("BorderSizePixel", Kind::Number { min: 0.0, max: 64.0 }),
    ("ClipsDescendants", Kind::Bool),
    ("LayoutOrder", ANY),
    ("Position", Kind::UDim2),
    ("Rotation", Kind::Number { min: -360.0, max: 360.0 }),
    ("Selectable", Kind::Bool),
    ("Size", Kind::UDim2),
    ("Visible", Kind::Bool),
    ("ZIndex", ANY),
];
const TEXT: &[Prop] = &[
    ("Font", Kind::Enum { name: "Font", items: FONTS }),
    ("LineHeight", Kind::Number { min: 1.0, max: 3.0 }),
    ("RichText", Kind::Bool),
    ("Text", Kind::Text),
    ("TextColor3", Kind::Color),
    ("TextScaled", Kind::Bool),
    ("TextSize", Kind::Number { min: 1.0, max: 100.0 }),
    ("TextTransparency", UNIT),
    ("TextTruncate", Kind::Enum { name: "TextTruncate", items: &["None", "AtEnd", "SplitWord"] }),
    ("TextWrapped", Kind::Bool),
    ("TextXAlignment", Kind::Enum { name: "TextXAlignment", items: &["Left", "Center", "Right"] }),
    ("TextYAlignment", Kind::Enum { name: "TextYAlignment", items: &["Top", "Center", "Bottom"] }),
];
const IMAGE: &[Prop] = &[
    ("Image", Kind::Asset),
    ("ImageColor3", Kind::Color),
    ("ImageTransparency", UNIT),
    ("ScaleType", Kind::Enum { name: "ScaleType", items: &["Stretch", "Slice", "Tile", "Fit", "Crop"] }),
    ("SliceCenter", Kind::Rect),
    ("SliceScale", Kind::Number { min: 0.0, max: 100.0 }),
    ("TileSize", Kind::UDim2),
    ("ResampleMode", Kind::Enum { name: "ResamplerMode", items: &["Default", "Pixelated"] }),
];
const BUTTON: &[Prop] = &[("AutoButtonColor", Kind::Bool), ("Modal", Kind::Bool)];
const SCROLL: &[Prop] = &[
    ("AutomaticCanvasSize", AUTO),
    ("CanvasSize", Kind::UDim2),
    ("ScrollBarImageColor3", Kind::Color),
    ("ScrollBarThickness", Kind::Number { min: 0.0, max: 64.0 }),
    ("ScrollingDirection", Kind::Enum { name: "ScrollingDirection", items: &["X", "Y", "XY"] }),
];
const CORNER: &[Prop] = &[("CornerRadius", Kind::UDim)];
const STROKE: &[Prop] = &[
    ("ApplyStrokeMode", Kind::Enum { name: "ApplyStrokeMode", items: &["Contextual", "Border"] }),
    ("Color", Kind::Color),
    ("LineJoinMode", Kind::Enum { name: "LineJoinMode", items: &["Round", "Bevel", "Miter"] }),
    ("Thickness", Kind::Number { min: 0.0, max: 64.0 }),
    ("Transparency", UNIT),
];
const GRADIENT: &[Prop] = &[("Color", Kind::Colors), ("Offset", Kind::Vector2), ("Rotation", ANY), ("Transparency", Kind::Numbers), ("Enabled", Kind::Bool)];
const LIST: &[Prop] = &[
    ("FillDirection", FILL),
    ("HorizontalAlignment", H),
    ("Padding", Kind::UDim),
    ("SortOrder", SORT),
    ("VerticalAlignment", V),
    ("Wraps", Kind::Bool),
];
const GRID: &[Prop] = &[
    ("CellPadding", Kind::UDim2),
    ("CellSize", Kind::UDim2),
    ("FillDirection", FILL),
    ("FillDirectionMaxCells", Kind::Number { min: 0.0, max: 1000.0 }),
    ("HorizontalAlignment", H),
    ("SortOrder", SORT),
    ("VerticalAlignment", V),
];
const PADDING: &[Prop] =
    &[("PaddingBottom", Kind::UDim), ("PaddingLeft", Kind::UDim), ("PaddingRight", Kind::UDim), ("PaddingTop", Kind::UDim)];
const ASPECT: &[Prop] = &[
    ("AspectRatio", Kind::Number { min: 0.01, max: 100.0 }),
    ("AspectType", Kind::Enum { name: "AspectType", items: &["FitWithinMaxSize", "ScaleWithParentSize"] }),
    ("DominantAxis", Kind::Enum { name: "DominantAxis", items: &["Width", "Height"] }),
];
const SIZE_LIMIT: &[Prop] = &[("MaxSize", Kind::Vector2), ("MinSize", Kind::Vector2)];
const TEXT_LIMIT: &[Prop] =
    &[("MaxTextSize", Kind::Number { min: 1.0, max: 100.0 }), ("MinTextSize", Kind::Number { min: 1.0, max: 100.0 })];
const SCALE: &[Prop] = &[("Scale", Kind::Number { min: 0.0, max: 100.0 })];
/// Only the compiler emits scripts; a ScreenSpec cannot contain one.
const SCRIPT: &[Prop] = &[("Source", Kind::Text), ("Enabled", Kind::Bool)];

/// Property groups for a class, or `None` when the class is not supported.
pub fn groups(class: &str) -> Option<&'static [&'static [Prop]]> {
    Some(match class {
        "ScreenGui" => &[SCREEN],
        "Frame" | "CanvasGroup" => &[GUI],
        "ScrollingFrame" => &[GUI, SCROLL],
        "TextLabel" => &[GUI, TEXT],
        "TextButton" => &[GUI, TEXT, BUTTON],
        "ImageLabel" => &[GUI, IMAGE],
        "ImageButton" => &[GUI, IMAGE, BUTTON],
        "UICorner" => &[CORNER],
        "UIStroke" => &[STROKE],
        "UIGradient" => &[GRADIENT],
        "UIListLayout" => &[LIST],
        "UIGridLayout" => &[GRID],
        "UIPadding" => &[PADDING],
        "UIAspectRatioConstraint" => &[ASPECT],
        "UISizeConstraint" => &[SIZE_LIMIT],
        "UITextSizeConstraint" => &[TEXT_LIMIT],
        "UIScale" => &[SCALE],
        "LocalScript" => &[SCRIPT],
        _ => return None,
    })
}

pub const CLASSES: &[&str] = &[
    "ScreenGui", "Frame", "CanvasGroup", "ScrollingFrame", "TextLabel", "TextButton", "ImageLabel", "ImageButton", "UICorner",
    "UIStroke", "UIGradient", "UIListLayout", "UIGridLayout", "UIPadding", "UIAspectRatioConstraint", "UISizeConstraint",
    "UITextSizeConstraint", "UIScale",
];

pub fn prop(class: &str, name: &str) -> Option<&'static Kind> {
    groups(class)?.iter().flat_map(|g| g.iter()).find(|(n, _)| *n == name).map(|(_, k)| k)
}

pub fn prop_names(class: &str) -> Vec<&'static str> {
    groups(class).into_iter().flatten().flat_map(|g| g.iter()).map(|(n, _)| *n).collect()
}

pub fn is_gui_object(class: &str) -> bool {
    matches!(class, "Frame" | "CanvasGroup" | "ScrollingFrame" | "TextLabel" | "TextButton" | "ImageLabel" | "ImageButton")
}

pub fn is_button(class: &str) -> bool {
    matches!(class, "TextButton" | "ImageButton")
}

pub fn has_text(class: &str) -> bool {
    matches!(class, "TextLabel" | "TextButton")
}
