//! Original starter screens. All styling goes through tokens, so a style change updates them.

use serde_json::{Value as Json, json};

use crate::{
    spec::{Action, Binding, Node, Patch, ScreenSpec},
    style::StyleProfile,
};

pub struct Kit {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub icon: &'static str,
    build: fn(&StyleProfile) -> ScreenSpec,
}

impl Kit {
    pub fn build(&self, style: &StyleProfile) -> ScreenSpec {
        (self.build)(style)
    }
}

pub const KITS: &[Kit] = &[
    Kit { id: "settings", title: "Settings menu", about: "Three working toggles in a panel", icon: "gear-six", build: settings },
    Kit { id: "shop", title: "Shop", about: "Product grid with buy buttons", icon: "storefront", build: shop },
    Kit { id: "inventory", title: "Inventory", about: "Item grid with a details pane", icon: "backpack", build: inventory },
    Kit { id: "hud", title: "HUD", about: "Currency, level bar and menu rail", icon: "game-controller", build: hud },
    Kit { id: "quests", title: "Quests", about: "Quest rows with progress and claim", icon: "scroll", build: quests },
    Kit { id: "confirm", title: "Confirm dialog", about: "A question with two answers", icon: "seal-question", build: confirm },
    Kit { id: "rewards", title: "Daily rewards", about: "Seven day reward track", icon: "sparkle", build: rewards },
    Kit { id: "toast", title: "Notification", about: "Dismissible message", icon: "bell", build: toast },
];

fn corner(id: &str, token: &str) -> Node {
    Node::new(format!("{id}-corner"), "UICorner").name("Corner").set("CornerRadius", json!([0, token]))
}
fn stroke(id: &str, color: &str, token: &str) -> Node {
    Node::new(format!("{id}-stroke"), "UIStroke").name("Stroke").set("Color", color).set("Thickness", token).set("ApplyStrokeMode", "Border")
}
fn pad(id: &str, x: Json, y: Json) -> Node {
    let mut n = Node::new(format!("{id}-padding"), "UIPadding").name("Padding");
    for (side, v) in [("Left", &x), ("Right", &x), ("Top", &y), ("Bottom", &y)] {
        n = n.set(&format!("Padding{side}"), json!([0, v]));
    }
    n
}
fn limit(id: &str, min: [i32; 2], max: [i32; 2]) -> Node {
    Node::new(format!("{id}-limits"), "UISizeConstraint").name("Limits").set("MinSize", json!(min)).set("MaxSize", json!(max))
}
fn list(id: &str, direction: &str, gap: &str) -> Node {
    Node::new(format!("{id}-list"), "UIListLayout").name("List").set("FillDirection", direction).set("Padding", json!([0, gap]))
}
fn frame(id: &str, color: &str) -> Node {
    Node::new(id, "Frame").set("BackgroundColor3", color)
}
fn clear(id: &str) -> Node {
    Node::new(id, "Frame").set("BackgroundTransparency", 1)
}
fn label(id: &str, text: &str, font: &str, size: &str, color: &str) -> Node {
    Node::new(id, "TextLabel")
        .set("BackgroundTransparency", 1)
        .set("Text", text)
        .set("Font", font)
        .set("TextSize", size)
        .set("TextColor3", color)
        .set("TextXAlignment", "Left")
        .set("TextTruncate", "AtEnd")
}
fn button(id: &str, text: &str) -> Node {
    Node::new(id, "TextButton")
        .set("BackgroundColor3", "$color.primary")
        .set("Text", text)
        .set("Font", "$font.heading")
        .set("TextSize", "$text.body")
        .set("TextColor3", "$color.primaryText")
        .state("hover", &[("BackgroundTransparency", json!(0.12))])
        .state("pressed", &[("BackgroundTransparency", json!(0.3))])
        .state("disabled", &[("BackgroundTransparency", json!(0.6)), ("TextTransparency", json!(0.4))])
        .child(corner(id, "$radius.md"))
}

impl Node {
    fn name(mut self, name: &str) -> Self {
        self.name = Some(name.into());
        self
    }
    fn size(self, v: [f64; 4]) -> Self {
        self.set("Size", json!(v))
    }
    fn at(self, v: [f64; 4], anchor: [f64; 2]) -> Self {
        self.set("Position", json!(v)).set("AnchorPoint", json!(anchor))
    }
}

fn bind(name: &str, node: &str, action: Action) -> Binding {
    Binding { name: name.into(), node: node.into(), action }
}

/// "Camera shake" → "CameraShake"
fn pascal(text: &str) -> String {
    let word = |w: &str| w.chars().filter(char::is_ascii_alphanumeric).enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c }).collect::<String>();
    text.split_whitespace().map(word).collect()
}

fn root(id: &str) -> Node {
    Node::new(id, "ScreenGui").set("ScreenInsets", "CoreUISafeInsets")
}

/// A centred panel with a title, a close button, and a button that opens it.
fn panel(id: &str, title: &str, max: [i32; 2], body: Node) -> (Node, Vec<Binding>) {
    let p = format!("{id}-panel");
    let open = format!("{id}-open");
    let close = format!("{id}-close");
    let node = root(id)
        .child(
            button(&open, title)
                .size([0.0, 132.0, 0.0, 48.0])
                .at([0.0, 16.0, 0.42, 0.0], [0.0, 0.5])
                .child(stroke(&open, "$color.outline", "$stroke.thick")),
        )
        .child(
            frame(&p, "$color.background")
                .set("Visible", false)
                .set("Active", true)
                .size([0.92, 0.0, 0.92, 0.0])
                .at([0.5, 0.0, 0.5, 0.0], [0.5, 0.5])
                .child(corner(&p, "$radius.lg"))
                .child(stroke(&p, "$color.outline", "$stroke.thick"))
                .child(limit(&p, [280, 220], max))
                .child(
                    clear(&format!("{id}-header"))
                        .name("Header")
                        .size([1.0, 0.0, 0.0, 60.0])
                        .child(
                            label(&format!("{id}-title"), title, "$font.heading", "$text.title", "$color.text")
                                .name("Title")
                                .size([1.0, -92.0, 1.0, 0.0])
                                .at([0.0, 22.0, 0.0, 0.0], [0.0, 0.0]),
                        )
                        .child(
                            button(&close, "X")
                                .name("Close")
                                .set("BackgroundColor3", "$color.raised")
                                .set("TextColor3", "$color.text")
                                .size([0.0, 44.0, 0.0, 44.0])
                                .at([1.0, -10.0, 0.5, 0.0], [1.0, 0.5]),
                        ),
                )
                .child(body.size([1.0, 0.0, 1.0, -60.0]).at([0.0, 0.0, 0.0, 60.0], [0.0, 0.0])),
        );
    let name = pascal(title);
    let bindings = vec![
        bind(&format!("Toggle{name}"), &open, Action::ToggleVisible { target: p.clone() }),
        bind(&format!("Close{name}"), &close, Action::Hide { target: p }),
    ];
    (node, bindings)
}

fn scroller(id: &str) -> Node {
    Node::new(id, "ScrollingFrame")
        .set("BackgroundTransparency", 1)
        .set("CanvasSize", json!([0, 0, 0, 0]))
        .set("AutomaticCanvasSize", "Y")
        .set("ScrollingDirection", "Y")
        .set("ScrollBarThickness", 6)
        .set("ScrollBarImageColor3", "$color.muted")
        .child(pad(id, json!("$space.md"), json!("$space.sm")))
}

fn screen(id: &str, title: &str, style: &StyleProfile, root: Node, bindings: Vec<Binding>) -> ScreenSpec {
    let mut spec = ScreenSpec::new(id, title, style, root);
    spec.bindings = bindings;
    spec
}

fn settings(style: &StyleProfile) -> ScreenSpec {
    let mut body = scroller("settings-body").name("Body").child(list("settings-body", "Vertical", "$space.sm"));
    let mut toggles = vec![];
    for (id, title, hint, on) in [
        ("music", "Music", "Background tracks", true),
        ("effects", "Sound effects", "Hits, coins and clicks", true),
        ("shake", "Camera shake", "Turn off if it feels uncomfortable", false),
    ] {
        let (row, switch, knob) = (format!("{id}-row"), format!("{id}-switch"), format!("{id}-knob"));
        body = body.child(
            frame(&row, "$color.surface")
                .size([1.0, 0.0, 0.0, 68.0])
                .child(corner(&row, "$radius.md"))
                .child(
                    label(&format!("{id}-label"), title, "$font.heading", "$text.body", "$color.text")
                        .name("Label").size([1.0, -120.0, 0.0, 24.0]).at([0.0, 16.0, 0.0, 11.0], [0.0, 0.0]),
                )
                .child(
                    label(&format!("{id}-hint"), hint, "$font.body", "$text.caption", "$color.muted")
                        .name("Hint").size([1.0, -120.0, 0.0, 20.0]).at([0.0, 16.0, 0.0, 36.0], [0.0, 0.0]),
                )
                .child(
                    Node::new(&switch, "TextButton")
                        .name("Switch")
                        .set("Text", "")
                        .set("BackgroundColor3", "$color.raised")
                        .size([0.0, 78.0, 0.0, 44.0])
                        .at([1.0, -14.0, 0.5, 0.0], [1.0, 0.5])
                        .state("hover", &[("BackgroundTransparency", json!(0.1))])
                        .state("pressed", &[("BackgroundTransparency", json!(0.25))])
                        .child(corner(&switch, "$radius.pill"))
                        .child(stroke(&switch, "$color.outline", "$stroke.thin"))
                        .child(
                            frame(&knob, "$color.text").name("Knob").size([0.0, 32.0, 0.0, 32.0]).at([0.0, 6.0, 0.5, 0.0], [0.0, 0.5])
                                .child(corner(&knob, "$radius.pill")),
                        ),
                ),
        );
        let patch = |color: &str, knob_color: &str, x: [f64; 4], anchor: [f64; 2]| {
            vec![
                Patch { node: switch.clone(), props: [("BackgroundColor3".to_string(), json!(color))].into() },
                Patch {
                    node: knob.clone(),
                    props: [
                        ("Position".to_string(), json!(x)),
                        ("AnchorPoint".to_string(), json!(anchor)),
                        ("BackgroundColor3".to_string(), json!(knob_color)),
                    ].into(),
                },
            ]
        };
        let key = format!("{}Enabled", pascal(title));
        toggles.push(bind(&format!("Toggle{}", pascal(title)), &switch, Action::ToggleValue {
            key,
            default: on,
            on: patch("$color.primary", "$color.primaryText", [1.0, -6.0, 0.5, 0.0], [1.0, 0.5]),
            off: patch("$color.raised", "$color.muted", [0.0, 6.0, 0.5, 0.0], [0.0, 0.5]),
        }));
    }
    let (root, mut bindings) = panel("settings", "Settings", [520, 330], body);
    bindings.extend(toggles);
    screen("settings", "Settings", style, root, bindings)
}

fn shop(style: &StyleProfile) -> ScreenSpec {
    let mut body = scroller("shop-body").name("Body").child(
        Node::new("shop-grid", "UIGridLayout").name("Grid").set("CellSize", json!([0, 168, 0, 176])).set("CellPadding", json!([0, 12, 0, 12]))
            .set("HorizontalAlignment", "Center"),
    );
    let mut buys = vec![];
    for (i, (name, detail)) in
        [("Starter pack", "Pet and 500 coins"), ("Double coins", "Forever"), ("Speed boost", "30 minutes"), ("Extra slots", "Backpack +20"), ("Lucky charm", "Better drops"), ("Trail", "Comet style")]
            .into_iter().enumerate()
    {
        let id = format!("product-{}", i + 1);
        let buy = format!("{id}-buy");
        body = body.child(
            frame(&id, "$color.surface")
                .child(corner(&id, "$radius.md"))
                .child(stroke(&id, "$color.outline", "$stroke.thin"))
                .child(
                    frame(&format!("{id}-art"), "$color.raised").name("Art").size([1.0, -20.0, 0.0, 56.0]).at([0.5, 0.0, 0.0, 10.0], [0.5, 0.0])
                        .child(corner(&format!("{id}-art"), "$radius.sm")),
                )
                .child(label(&format!("{id}-name"), name, "$font.heading", "$text.body", "$color.text").name("Title").set("TextXAlignment", "Center").size([1.0, -16.0, 0.0, 22.0]).at([0.5, 0.0, 0.0, 72.0], [0.5, 0.0]))
                .child(label(&format!("{id}-detail"), detail, "$font.body", "$text.caption", "$color.muted").name("Detail").set("TextXAlignment", "Center").size([1.0, -16.0, 0.0, 18.0]).at([0.5, 0.0, 0.0, 95.0], [0.5, 0.0]))
                .child(button(&buy, "View").name("Buy").size([1.0, -20.0, 0.0, 44.0]).at([0.5, 0.0, 1.0, -10.0], [0.5, 1.0])),
        );
        // Prices and purchases belong to the game's server, so this only raises an event.
        buys.push(bind(&format!("Product{}", i + 1), &buy, Action::Controller));
    }
    let (root, mut bindings) = panel("shop", "Shop", [600, 470], body);
    bindings.extend(buys);
    screen("shop", "Shop", style, root, bindings)
}

fn inventory(style: &StyleProfile) -> ScreenSpec {
    let mut grid = scroller("inventory-grid").name("Items").set("Size", json!([0.6, 0, 1, 0])).child(
        Node::new("inventory-cells", "UIGridLayout").name("Grid").set("CellSize", json!([0, 72, 0, 72])).set("CellPadding", json!([0, 8, 0, 8])),
    );
    let mut bindings = vec![];
    for i in 1..=12 {
        let id = format!("slot-{i}");
        grid = grid.child(
            button(&id, &i.to_string()).set("BackgroundColor3", "$color.surface").set("TextColor3", "$color.muted")
                .state("selected", &[("BackgroundColor3", json!("$color.primary")), ("TextColor3", json!("$color.primaryText"))]),
        );
        bindings.push(bind(&format!("Slot{i}"), &id, Action::Controller));
    }
    let details = frame("inventory-details", "$color.surface").name("Details").size([0.4, -14.0, 1.0, -14.0]).at([0.6, 0.0, 0.0, 0.0], [0.0, 0.0])
        .child(corner("inventory-details", "$radius.md"))
        .child(pad("inventory-details", json!("$space.md"), json!("$space.md")))
        .child(label("item-name", "Select an item", "$font.heading", "$text.body", "$color.text").size([1.0, 0.0, 0.0, 46.0]).set("TextWrapped", true))
        .child(label("item-about", "Its details show here.", "$font.body", "$text.caption", "$color.muted").set("TextWrapped", true).set("TextYAlignment", "Top").size([1.0, 0.0, 1.0, -106.0]).at([0.0, 0.0, 0.0, 50.0], [0.0, 0.0]))
        .child(button("item-use", "Use").size([1.0, 0.0, 0.0, 46.0]).at([0.0, 0.0, 1.0, 0.0], [0.0, 1.0]));
    bindings.push(bind("UseItem", "item-use", Action::Controller));
    let (root, mut all) = panel("inventory", "Inventory", [620, 440], clear("inventory-body").name("Body").child(grid).child(details));
    all.extend(bindings);
    screen("inventory", "Inventory", style, root, all)
}

fn hud(style: &StyleProfile) -> ScreenSpec {
    let mut top = clear("hud-currency").size([0.0, 340.0, 0.0, 44.0]).at([0.5, 0.0, 0.0, 10.0], [0.5, 0.0])
        .child(list("hud-currency", "Horizontal", "$space.sm").set("HorizontalAlignment", "Center"));
    for (id, name, amount, color) in [("coins", "Coins", "1,250", "$color.accent"), ("gems", "Gems", "48", "$color.primary")] {
        top = top.child(
            frame(id, "$color.background").size([0.0, 160.0, 1.0, 0.0])
                .child(corner(id, "$radius.pill"))
                .child(stroke(id, "$color.outline", "$stroke.thick"))
                .child(frame(&format!("{id}-dot"), color).name("Icon").size([0.0, 24.0, 0.0, 24.0]).at([0.0, 12.0, 0.5, 0.0], [0.0, 0.5]).child(corner(&format!("{id}-dot"), "$radius.pill")))
                .child(label(&format!("{id}-amount"), amount, "$font.heading", "$text.body", "$color.text").name(&format!("{name}Amount")).size([1.0, -56.0, 1.0, 0.0]).at([0.0, 44.0, 0.0, 0.0], [0.0, 0.0])),
        );
    }
    let mut rail = clear("hud-rail").size([0.0, 116.0, 0.0, 164.0]).at([0.0, 12.0, 0.27, 0.0], [0.0, 0.5])
        .child(list("hud-rail", "Vertical", "$space.sm"));
    let mut bindings = vec![];
    for (id, name) in [("rail-shop", "Shop"), ("rail-pets", "Pets"), ("rail-quests", "Quests")] {
        rail = rail.child(button(id, name).size([1.0, 0.0, 0.0, 48.0]).child(stroke(id, "$color.outline", "$stroke.thick")));
        bindings.push(bind(&format!("Open{name}"), id, Action::Controller));
    }
    let level = frame("hud-level", "$color.background").size([0.4, 0.0, 0.0, 30.0]).at([0.5, 0.0, 1.0, -12.0], [0.5, 1.0])
        .child(limit("hud-level", [180, 30], [460, 30]))
        .child(corner("hud-level", "$radius.pill"))
        .child(stroke("hud-level", "$color.outline", "$stroke.thick"))
        .child(frame("hud-level-fill", "$color.primary").name("Fill").size([0.62, 0.0, 1.0, 0.0]).child(corner("hud-level-fill", "$radius.pill"))
            .child(label("hud-level-text", "Level 12", "$font.heading", "$text.caption", "$color.primaryText").name("Text").set("TextXAlignment", "Center").size([1.0, 0.0, 1.0, 0.0])));
    screen("hud", "HUD", style, root("hud").child(top).child(rail).child(level), bindings)
}

fn quests(style: &StyleProfile) -> ScreenSpec {
    let mut body = scroller("quests-body").name("Body").child(list("quests-body", "Vertical", "$space.sm"));
    let mut claims = vec![];
    for (i, (name, done)) in [("Collect 100 coins", 0.7), ("Hatch 3 pets", 0.34), ("Visit the volcano", 1.0)].into_iter().enumerate() {
        let id = format!("quest-{}", i + 1);
        let claim = format!("{id}-claim");
        body = body.child(
            frame(&id, "$color.surface").size([1.0, 0.0, 0.0, 74.0])
                .child(corner(&id, "$radius.md"))
                .child(label(&format!("{id}-name"), name, "$font.heading", "$text.body", "$color.text").name("Title").size([1.0, -140.0, 0.0, 24.0]).at([0.0, 16.0, 0.0, 12.0], [0.0, 0.0]))
                .child(
                    frame(&format!("{id}-bar"), "$color.raised").name("Bar").size([1.0, -140.0, 0.0, 12.0]).at([0.0, 16.0, 0.0, 46.0], [0.0, 0.0])
                        .child(corner(&format!("{id}-bar"), "$radius.pill"))
                        .child(frame(&format!("{id}-fill"), "$color.accent").name("Fill").size([done, 0.0, 1.0, 0.0]).child(corner(&format!("{id}-fill"), "$radius.pill"))),
                )
                .child(button(&claim, "Claim").name("Claim").size([0.0, 98.0, 0.0, 46.0]).at([1.0, -14.0, 0.5, 0.0], [1.0, 0.5])),
        );
        claims.push(bind(&format!("ClaimQuest{}", i + 1), &claim, Action::Controller));
    }
    let (root, mut bindings) = panel("quests", "Quests", [540, 350], body);
    bindings.extend(claims);
    screen("quests", "Quests", style, root, bindings)
}

fn confirm(style: &StyleProfile) -> ScreenSpec {
    let body = clear("confirm-body").name("Body").child(pad("confirm-body", json!("$space.lg"), json!("$space.md")))
        .child(label("confirm-message", "This cannot be undone. Do you want to continue?", "$font.body", "$text.body", "$color.muted").name("Message").set("TextWrapped", true).set("TextYAlignment", "Top").size([1.0, 0.0, 1.0, -58.0]))
        .child(button("confirm-no", "Cancel").set("BackgroundColor3", "$color.raised").set("TextColor3", "$color.text").size([0.5, -6.0, 0.0, 48.0]).at([0.0, 0.0, 1.0, 0.0], [0.0, 1.0]))
        .child(button("confirm-yes", "Continue").size([0.5, -6.0, 0.0, 48.0]).at([1.0, 0.0, 1.0, 0.0], [1.0, 1.0]));
    let (root, mut bindings) = panel("confirm", "Are you sure?", [420, 240], body);
    bindings.push(bind("Cancel", "confirm-no", Action::Hide { target: "confirm-panel".into() }));
    bindings.push(bind("Continue", "confirm-yes", Action::Hide { target: "confirm-panel".into() }));
    let mut spec = screen("confirm", "Confirm", style, root, bindings);
    if let Some(open) = spec.root.find_mut("confirm-open") {
        open.props.insert("Text".into(), json!("Reset"));
    }
    spec
}

fn rewards(style: &StyleProfile) -> ScreenSpec {
    let mut body = scroller("rewards-body").name("Body").child(
        Node::new("rewards-grid", "UIGridLayout").name("Grid").set("CellSize", json!([0, 124, 0, 112])).set("CellPadding", json!([0, 10, 0, 10])).set("HorizontalAlignment", "Center"),
    );
    let mut claims = vec![];
    for day in 1..=7 {
        let id = format!("day-{day}");
        let claim = format!("{id}-claim");
        body = body.child(
            frame(&id, if day == 7 { "$color.raised" } else { "$color.surface" })
                .child(corner(&id, "$radius.md"))
                .child(label(&format!("{id}-label"), &format!("Day {day}"), "$font.heading", "$text.body", "$color.text").name("Label").set("TextXAlignment", "Center").size([1.0, 0.0, 0.0, 44.0]))
                .child(button(&claim, "Claim").name("Claim").size([1.0, -16.0, 0.0, 46.0]).at([0.5, 0.0, 1.0, -8.0], [0.5, 1.0])),
        );
        claims.push(bind(&format!("ClaimDay{day}"), &claim, Action::Controller));
    }
    let (root, mut bindings) = panel("rewards", "Rewards", [600, 340], body);
    bindings.extend(claims);
    screen("rewards", "Daily rewards", style, root, bindings)
}

fn toast(style: &StyleProfile) -> ScreenSpec {
    let node = root("toast").child(
        frame("toast-card", "$color.background").size([0.9, 0.0, 0.0, 64.0]).at([0.5, 0.0, 0.0, 12.0], [0.5, 0.0])
            .child(limit("toast-card", [260, 64], [420, 64]))
            .child(corner("toast-card", "$radius.md"))
            .child(stroke("toast-card", "$color.outline", "$stroke.thick"))
            .child(frame("toast-mark", "$color.accent").size([0.0, 6.0, 1.0, -24.0]).at([0.0, 14.0, 0.5, 0.0], [0.0, 0.5]).child(corner("toast-mark", "$radius.pill")))
            .child(label("toast-text", "Your base is ready", "$font.heading", "$text.body", "$color.text").size([1.0, -96.0, 1.0, 0.0]).at([0.0, 32.0, 0.0, 0.0], [0.0, 0.0]))
            .child(button("toast-close", "X").set("BackgroundColor3", "$color.raised").set("TextColor3", "$color.text").size([0.0, 44.0, 0.0, 44.0]).at([1.0, -10.0, 0.5, 0.0], [1.0, 0.5])),
    );
    screen("toast", "Notification", style, node, vec![bind("DismissToast", "toast-close", Action::Hide { target: "toast-card".into() })])
}
