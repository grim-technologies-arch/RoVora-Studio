//! The Properties tab: every Roblox property an element has, and what is attached to it.

use gpui_kit::{component::{Sizable as _, input::{Input, InputEvent, InputState}}, prelude::FluentBuilder as _, *};
use rovora_design::{Node, PropValue, inspect, schema::{self, Kind as Of}, spec::{MotionKind, resolve_prop}};
use serde_json::{Value, json};

use super::super::{Studio, theme::*};

/// What can be attached to an element, with the look it starts with.
const PARTS: [(&str, &str); 6] = [("UICorner", "Corner"), ("UIGradient", "Gradient"), ("UIStroke", "Stroke"), ("UIPadding", "Padding"), ("UIListLayout", "List layout"), ("UIScale", "Scale")];

pub struct Field {
    pub(super) prop: &'static str,
    /// Which colour of a gradient this edits.
    pub(super) stop: Option<usize>,
    kind: &'static Of,
    /// Set by the design, rather than Roblox's default.
    own: bool,
    value: Value,
    /// Text the input was last filled with. Anything else was typed.
    pub(super) shown: String,
    input: Entity<InputState>,
    _changes: Subscription,
}

fn started(class: &str, id: String) -> Node {
    let node = Node::new(&id, class);
    match class {
        "UICorner" => node.set("CornerRadius", json!([0, 12])),
        "UIGradient" => node.set("Color", json!(["#FFFFFF", "#8C8C99"])).set("Rotation", 90),
        "UIStroke" => node.set("Color", "#000000").set("Thickness", 2),
        "UIPadding" => ["PaddingBottom", "PaddingLeft", "PaddingRight", "PaddingTop"].into_iter().fold(node, |n, p| n.set(p, json!([0, 8]))),
        "UIListLayout" => node.set("Padding", json!([0, 8])),
        _ => node.set("Scale", 1),
    }
}

impl Studio {
    /// The colours of one property, with style tokens looked up.
    fn hues(&self, class: &str, prop: &str, value: &Value) -> Vec<[u8; 3]> {
        match resolve_prop(class, prop, value, &self.style, &Default::default()) {
            Ok(PropValue::Color(c)) => vec![c],
            Ok(PropValue::Colors(list)) => list.into_iter().map(|(_, r, g, b)| [r, g, b]).collect(),
            _ => vec![],
        }
    }

    fn ramp(hues: &[[u8; 3]]) -> Div {
        div().flex().overflow_hidden().children(hues.windows(2).map(|w| {
            div().flex_1().h_full().bg(linear_gradient(90.0, linear_color_stop(rgb8(w[0], 1.0), 0.0), linear_color_stop(rgb8(w[1], 1.0), 1.0)))
        }))
    }

    /// What a gradient or outline looks like, small enough for a row.
    pub(super) fn swatch(&self, node: &Node) -> Option<AnyElement> {
        let hues = node.props.get("Color").map(|v| self.hues(&node.class, "Color", v)).unwrap_or_default();
        match node.class.as_str() {
            "UIGradient" if hues.len() > 1 => Some(Self::ramp(&hues).flex_none().w(px(30.0)).h(px(9.0)).into_any_element()),
            "UIStroke" => Some(div().flex_none().size(px(11.0)).rounded(px(3.0)).border_2().border_color(rgb8(hues.first().copied().unwrap_or([0; 3]), 1.0)).bg(veil(0.16)).into_any_element()),
            _ => None,
        }
    }

    /// Rebuilds inspector inputs after the selection or the design changed.
    pub fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.design.stale_fields) {
            return;
        }
        let mut rows: Vec<(&'static str, Option<usize>, &'static Of, bool, Value)> = vec![];
        if let Some(spec) = &self.design.open {
            let nodes: Vec<&Node> = self.design.selected.iter().filter_map(|id| spec.root.find(id)).collect();
            if let Some(first) = nodes.first() {
                for name in inspect::sections(&first.class).into_iter().flat_map(|(_, names)| names).filter(|p| nodes.iter().all(|n| schema::prop(&n.class, p).is_some())) {
                    let Some(kind) = schema::prop(&first.class, name) else { continue };
                    let own = first.props.get(name);
                    let value = own.cloned().unwrap_or_else(|| inspect::default(first, name));
                    if let (Of::Colors, Value::Array(stops)) = (kind, &value) {
                        rows.extend(stops.iter().enumerate().map(|(i, v)| (name, Some(i), kind, own.is_some(), v.clone())));
                    } else {
                        rows.push((name, None, kind, own.is_some(), value));
                    }
                }
            }
        }
        // Keep the inputs when only values changed, so typing is not interrupted.
        if self.design.fields.iter().map(|f| (f.prop, f.stop)).eq(rows.iter().map(|r| (r.0, r.1))) {
            for (field, (_, _, kind, own, value)) in self.design.fields.iter_mut().zip(rows) {
                let text = inspect::write(kind, &value);
                if field.input.read(cx).value().as_ref() != text {
                    field.input.update(cx, |i, cx| i.set_value(text.clone(), window, cx));
                }
                (field.kind, field.own, field.value, field.shown) = (kind, own, value, text);
            }
            return;
        }
        self.design.fields = rows
            .into_iter()
            .map(|(prop, stop, kind, own, value)| {
                let shown = inspect::write(kind, &value);
                let input = cx.new(|cx| InputState::new(window, cx).default_value(shown.clone()));
                let changes = cx.subscribe(&input, move |this: &mut Self, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let text = input.read(cx).value().to_string();
                        this.typed(prop, stop, &text, cx);
                    }
                });
                Field { prop, stop, kind, own, value, shown, input, _changes: changes }
            })
            .collect();
    }

    fn typed(&mut self, prop: &'static str, stop: Option<usize>, text: &str, cx: &mut Context<Self>) {
        let Some(field) = self.design.fields.iter().find(|f| f.prop == prop && f.stop == stop) else { return };
        // Leaving a field alone must not copy its value to everything that is selected.
        if field.shown == text {
            return;
        }
        let kind = field.kind;
        match stop {
            Some(at) => self.stops(prop, cx, |list| list[at] = json!(text.trim())),
            None if text.trim().is_empty() && !matches!(kind, Of::Text | Of::Asset) => self.put(prop, None, cx),
            None => self.put(prop, Some(inspect::read(kind, text)), cx),
        }
    }

    /// Sets a property on everything selected. `None` goes back to Roblox's default.
    pub(super) fn put(&mut self, prop: &str, value: Option<Value>, cx: &mut Context<Self>) {
        let ids = self.design.selected.clone();
        self.edit(cx, |spec| {
            for id in &ids {
                let Some(node) = spec.root.find_mut(id) else { continue };
                match &value {
                    Some(v) => drop(node.props.insert(prop.into(), v.clone())),
                    None => drop(node.props.remove(prop)),
                }
            }
        });
    }

    /// Changes the list of colours in a gradient.
    pub(super) fn stops(&mut self, prop: &'static str, cx: &mut Context<Self>, act: impl FnOnce(&mut Vec<Value>)) {
        let mut list: Vec<Value> = self.design.fields.iter().filter(|f| f.prop == prop).map(|f| f.value.clone()).collect();
        act(&mut list);
        self.put(prop, Some(Value::Array(list)), cx);
    }

    fn attach(&mut self, class: &'static str, cx: &mut Context<Self>) {
        let ids = self.design.selected.clone();
        let mut made = None;
        self.edit(cx, |spec| {
            for id in &ids {
                let base: String = format!("{}-{}", id.chars().take(44).collect::<String>(), class[2..].to_lowercase());
                let new = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}-{n}"))).find(|n| spec.root.find(n).is_none()).unwrap_or_default();
                if let Some(node) = spec.root.find_mut(id).filter(|n| !n.children.iter().any(|c| c.class == class)) {
                    node.children.push(started(class, new.clone()));
                    made = Some(new);
                }
            }
        });
        // Straight to its colours and numbers.
        if ids.len() == 1 && let Some(id) = made.filter(|id| self.design.open.as_ref().is_some_and(|s| s.root.find(id).is_some())) {
            self.select(Some(id), false, cx);
        }
    }

    pub(super) fn properties(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(spec) = &self.design.open else { return div().into_any_element() };
        let nodes: Vec<&Node> = self.design.selected.iter().filter_map(|id| spec.root.find(id)).collect();
        let Some(first) = nodes.first() else {
            return v_flex().pt(px(30.0)).items_center().gap(px(6.0)).child(icon("cursor-click", 20.0, faint())).child(small("Select something on the canvas")).into_any_element();
        };
        let many = nodes.len() > 1;
        let gui = schema::is_gui_object(&first.class);
        let mut owner: Option<(String, String)> = None;
        if first.class.starts_with("UI") {
            spec.root.walk(&mut |n, parent| {
                if n.id == first.id {
                    owner = parent.map(|p| (p.id.clone(), p.instance_name()));
                }
            });
        }
        let bound = spec.bindings.iter().filter(|b| b.node == first.id).map(|b| b.name.clone()).collect::<Vec<_>>();
        v_flex()
            .gap(px(12.0))
            .child(
                h_flex()
                    .gap(px(9.0))
                    .child(self.pages.classes.show(&first.class, 20.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(if many { format!("{} selected", nodes.len()) } else { first.instance_name() }))
                            .child(small(if many { "Edits apply to all of them".to_string() } else { first.class.clone() })),
                    ),
            )
            .when_some(owner.filter(|_| !many), |d, (id, name)| {
                d.child(
                    h_flex()
                        .id("owner")
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Select what this belongs to")
                        .gap(px(6.0))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(muted())
                        .hover(|s| s.text_color(text()))
                        .child(icon("caret-left", 11.0, faint()))
                        .child(div().min_w_0().truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), false, cx))),
                )
            })
            .when(!bound.is_empty(), |d| d.child(h_flex().flex_wrap().gap(px(5.0)).children(bound.into_iter().map(|b| chip(Some("lightning"), b, hex(self.accent(), 1.0))))))
            .when(gui, |d| {
                let place = |name: &'static str, tip: &'static str, across: bool, to: f64, cx: &mut Context<Self>| icon_button(name, name, tip, false, Box::new(cx.listener(move |this, _, _, cx| this.align(across, to, cx))));
                d.child(
                    h_flex()
                        .gap(px(2.0))
                        .child(place("align-left", "Align left", true, 0.0, cx))
                        .child(place("align-center", "Align centre", true, 0.5, cx))
                        .child(place("align-right", "Align right", true, 1.0, cx))
                        .child(place("align-top", "Align top", false, 0.0, cx))
                        .child(place("align-middle", "Align middle", false, 0.5, cx))
                        .child(place("align-bottom", "Align bottom", false, 1.0, cx))
                        .child(div().flex_1())
                        .child(icon_button("duplicate", "copy-simple", "Duplicate", false, Box::new(cx.listener(|this, _, _, cx| this.duplicate_nodes(cx))))),
                )
            })
            .when(gui, |d| d.child(self.attached(first, many, cx)))
            .children(inspect::sections(&first.class).into_iter().filter_map(|(title, names)| {
                let rows: Vec<AnyElement> = names.into_iter().filter_map(|name| self.row(first, name, cx)).collect();
                (!rows.is_empty()).then(|| v_flex().gap(px(3.0)).child(label(title)).children(rows))
            }))
            .children(self.motions(first, cx))
            .into_any_element()
    }

    /// Corners, gradients, outlines and layouts, which Roblox keeps as objects inside the element.
    fn attached(&self, node: &Node, many: bool, cx: &mut Context<Self>) -> Div {
        let parts = node.children.iter().filter(|c| c.class.starts_with("UI") && !many);
        let missing = PARTS.iter().filter(|(class, _)| !node.children.iter().any(|c| c.class == *class));
        v_flex()
            .gap(px(3.0))
            .child(label("Attached"))
            .children(parts.map(|part| {
                let id = part.id.clone();
                h_flex()
                    .id(SharedString::from(format!("part-{id}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(SharedString::from(part.class.clone()))
                    .h(px(28.0))
                    .px(px(8.0))
                    .gap(px(8.0))
                    .rounded(px(8.0))
                    .bg(veil(0.04))
                    .cursor_pointer()
                    .hover(|s| s.bg(veil(0.09)))
                    .child(self.pages.classes.show(&part.class, 15.0))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).child(part.class.clone()))
                    .children(self.swatch(part))
                    .child(icon("caret-right", 11.0, faint()))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), false, cx)))
            }))
            .child(h_flex().pt(px(2.0)).flex_wrap().gap(px(4.0)).children(missing.map(|(class, name)| {
                h_flex()
                    .id(*class)
                    .test_support()
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Add {class}")))
                    .h(px(22.0))
                    .px(px(7.0))
                    .gap(px(4.0))
                    .rounded(px(7.0))
                    .bg(veil(0.05))
                    .text_size(px(11.5))
                    .text_color(muted())
                    .cursor_pointer()
                    .hover(|s| s.bg(veil(0.11)).text_color(text()))
                    .child(icon("plus", 9.0, faint()))
                    .child(*name)
                    .on_click(cx.listener(move |this, _, _, cx| this.attach(class, cx)))
            })))
    }

    /// RoVora's own loops. They are not Roblox properties, so they stand apart from them.
    fn motions(&self, node: &Node, cx: &mut Context<Self>) -> Option<Div> {
        let kinds: &[(&'static str, MotionKind)] = if node.class == "UIGradient" {
            &[("Turn", MotionKind::Turn), ("Shine", MotionKind::Shine)]
        } else if schema::is_gui_object(&node.class) {
            &[("Spin", MotionKind::Spin), ("Float", MotionKind::Float), ("Wiggle", MotionKind::Wiggle), ("Pulse", MotionKind::Pulse)]
        } else {
            return None;
        };
        Some(
            v_flex()
                .gap(px(6.0))
                .child(label("Animation"))
                .child(h_flex().gap(px(4.0)).children(kinds.iter().map(|(name, kind)| {
                    let (on, kind) = (node.motion.iter().any(|m| m.kind == *kind), *kind);
                    self.choice(name, on).on_click(cx.listener(move |this, _, _, cx| this.toggle_motion(kind, cx)))
                })))
                .child(div().text_size(px(11.5)).text_color(faint()).child("Not a Roblox property. RoVora's script plays it.")),
        )
    }

    fn choice(&self, name: &'static str, on: bool) -> Stateful<Div> {
        div()
            .id(name)
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .text_size(px(11.5))
            .bg(if on { hex(self.accent(), 0.24) } else { veil(0.06) })
            .text_color(if on { text() } else { muted() })
            .hover(|s| s.bg(veil(0.12)))
            .child(name)
    }

    fn row(&self, node: &Node, name: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let fields: Vec<&Field> = self.design.fields.iter().filter(|f| f.prop == name).collect();
        let field = *fields.first()?;
        let open = self.design.row == Some((name, None));
        let unfold = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            this.design.row = (this.design.row != Some((name, None))).then_some((name, None));
            cx.notify();
        });
        let entry = |f: &Field| Input::new(&f.input).small();
        let tile = |hues: &[[u8; 3]]| div().flex_none().size(px(22.0)).rounded(px(6.0)).border_1().border_color(veil(0.2)).when_some(hues.first().copied(), |d, c| d.bg(rgb8(c, 1.0)));
        let control = match field.kind {
            Of::Bool => {
                let on = field.value.as_bool().unwrap_or(false);
                h_flex().h(px(26.0)).child(switch(name, on, self.accent(), Box::new(cx.listener(move |this, _, _, cx| this.put(name, Some(json!(!on)), cx))))).into_any_element()
            }
            Of::Enum { .. } => h_flex()
                .id(name)
                .test_support()
                .role(Role::Button)
                .aria_label(name)
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(veil(if open { 0.11 } else { 0.05 }))
                .cursor_pointer()
                .hover(|s| s.bg(veil(0.11)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).child(field.shown.clone()))
                .child(icon("caret-down", 10.0, faint()))
                .on_click(unfold)
                .into_any_element(),
            Of::Color => {
                let hues = self.hues(&node.class, name, &field.value);
                h_flex().gap(px(6.0)).child(tile(&hues).id(name).test_support().role(Role::Button).aria_label(name).cursor_pointer().on_click(unfold)).child(div().flex_1().min_w_0().child(entry(field))).into_any_element()
            }
            Of::Colors => {
                let list = Value::Array(fields.iter().map(|f| f.value.clone()).collect());
                Self::ramp(&self.hues(&node.class, name, &list)).h(px(22.0)).border_1().border_color(veil(0.2)).into_any_element()
            }
            _ => entry(field).into_any_element(),
        };
        let below = match field.kind {
            Of::Enum { items, .. } if open => Some(h_flex().flex_wrap().gap(px(4.0)).py(px(4.0)).children(items.iter().map(|item| {
                self.choice(item, field.shown == *item).on_click(cx.listener(move |this, _, _, cx| {
                    this.design.row = None;
                    this.put(name, Some(json!(item)), cx);
                    cx.notify();
                }))
            }))),
            Of::Color if open => Some(self.picker(name, None, self.hues(&node.class, name, &field.value).first().copied().unwrap_or_default(), cx)),
            Of::Colors => {
                let count = fields.len();
                Some(
                    v_flex()
                        .gap(px(4.0))
                        .py(px(4.0))
                        .children(fields.iter().enumerate().map(|(at, f)| {
                            let hues = self.hues("Frame", "BackgroundColor3", &f.value);
                            let this_one = Some((name, Some(at)));
                            let row = h_flex()
                                .gap(px(6.0))
                                .child(tile(&hues).id(("stop", at)).test_support().role(Role::Button).aria_label(SharedString::from(format!("Color {}", at + 1))).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                    this.design.row = if this.design.row == this_one { None } else { this_one };
                                    cx.notify();
                                })))
                                .child(div().flex_1().min_w_0().child(entry(f)))
                                .child(div().w(px(34.0)).flex_none().text_size(px(11.5)).text_color(faint()).child(format!("{:.0}%", at as f32 * 100.0 / (count - 1).max(1) as f32)))
                                .child(
                                    div()
                                        .id(("stop-x", at))
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label("Remove color")
                                        .size(px(14.0))
                                        .when(count > 2, |d| d.cursor_pointer().child(icon("x", 11.0, faint())).on_click(cx.listener(move |this, _, _, cx| {
                                            this.design.row = None;
                                            this.stops(name, cx, |l| drop(l.remove(at)));
                                        }))),
                                );
                            v_flex().child(row).children((self.design.row == this_one).then(|| self.picker(name, Some(at), hues.first().copied().unwrap_or_default(), cx)))
                        }))
                        .when(count < 20, |d| {
                            d.child(h_flex().child(button("stop-add", Some("plus"), "Add color", Kind::Ghost, true, Box::new(cx.listener(move |this, _, _, cx| {
                                this.stops(name, cx, |l| l.extend(l.last().cloned()));
                            })))))
                        }),
                )
            }
            _ => None,
        };
        let reset = div()
            .id(SharedString::from(format!("reset-{name}")))
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Reset {name}")))
            .size(px(12.0))
            .flex_none()
            .cursor_pointer()
            .child(icon("arrow-counter-clockwise", 11.0, faint()))
            .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Back to the default").build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.put(name, None, cx)))
            .into_any_element();
        Some(
            v_flex()
                .child(
                    h_flex()
                        .min_h(px(28.0))
                        .gap(px(6.0))
                        .child(div().id(SharedString::from(format!("name-{name}"))).w(px(144.0)).flex_none().truncate().text_size(px(12.0)).text_color(if field.own { text() } else { faint() }).child(name))
                        .child(div().flex_1().min_w_0().child(control))
                        .child(if field.own { reset } else { div().size(px(12.0)).flex_none().into_any_element() }),
                )
                .children(below)
                .into_any_element(),
        )
    }
}
