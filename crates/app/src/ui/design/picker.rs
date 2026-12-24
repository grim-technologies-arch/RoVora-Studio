//! The colour picker: a square of shades above a bar of hues, both draggable.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{component::h_flex, *};

use super::super::{Studio, theme::*};

const SQUARE: usize = 0;
const HUES: usize = 1;

#[derive(Clone, Default)]
pub struct Picker {
    /// Hue, saturation and brightness from 0 to 1. Kept because grey and black have no hue of their own.
    hsv: Rc<Cell<[f32; 3]>>,
    held: Rc<Cell<Option<usize>>>,
    areas: [Rc<Cell<Bounds<Pixels>>>; 2],
}

pub fn to_rgb([h, s, v]: [f32; 3]) -> [u8; 3] {
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + h * 6.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    })
}

/// `old` supplies whatever the colour itself cannot say.
pub fn to_hsv(rgb: [u8; 3], old: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    let (top, low) = (r.max(g).max(b), r.min(g).min(b));
    let span = top - low;
    if top == 0.0 {
        return [old[0], old[1], 0.0];
    }
    if span == 0.0 {
        return [old[0], 0.0, top];
    }
    let h = if top == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if top == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    [h / 6.0, span / top, top]
}

impl Picker {
    /// The colour under the pointer, held to the edge when the pointer leaves the picker.
    fn at(&self, part: usize, p: Point<Pixels>) -> [u8; 3] {
        let b = self.areas[part].get();
        let share = |v: Pixels, from: Pixels, size: Pixels| (f32::from(v - from) / f32::from(size).max(1.0)).clamp(0.0, 1.0);
        let (x, y) = (share(p.x, b.origin.x, b.size.width), share(p.y, b.origin.y, b.size.height));
        let [h, s, v] = self.hsv.get();
        self.hsv.set(if part == SQUARE { [h, x, 1.0 - y] } else { [x, s, v] });
        to_rgb(self.hsv.get())
    }
}

fn knob(window: &mut Window, at: Point<Pixels>, color: Hsla) {
    let disc = |r: f32| Bounds::new(at - point(px(r), px(r)), size(px(r * 2.0), px(r * 2.0)));
    window.paint_quad(fill(disc(8.0), hex(0x000000, 0.35)).corner_radii(px(8.0)));
    window.paint_quad(fill(disc(7.0), hex(0xFFFFFF, 1.0)).corner_radii(px(7.0)));
    window.paint_quad(fill(disc(5.0), color).corner_radii(px(5.0)));
}

impl Studio {
    pub(super) fn picker(&self, prop: &'static str, stop: Option<usize>, color: [u8; 3], cx: &mut Context<Self>) -> Div {
        let state = self.design.picker.clone();
        if to_rgb(state.hsv.get()) != color {
            state.hsv.set(to_hsv(color, state.hsv.get()));
        }
        let part = |part: usize, name: &'static str, height: f32, cx: &mut Context<Self>| {
            let studio = cx.entity().downgrade();
            let state = state.clone();
            div()
                .id(name)
                .test_support()
                .role(Role::Slider)
                .aria_label(name)
                .w_full()
                .h(px(height))
                .cursor(if part == SQUARE { CursorStyle::Crosshair } else { CursorStyle::PointingHand })
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let picker = this.design.picker.clone();
                    picker.held.set(Some(part));
                    this.design.stroke = Some(false);
                    this.paint_color(prop, stop, picker.at(part, e.position), cx);
                }))
                .child(
                    canvas(
                        {
                            let area = state.areas[part].clone();
                            move |b, _, _| area.set(b)
                        },
                        move |b, _, window, _| {
                            // Listening on the window keeps the drag alive wherever the pointer goes.
                            window.on_mouse_event({
                                let (state, studio) = (state.clone(), studio.clone());
                                move |e: &MouseMoveEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture || state.held.get() != Some(part) {
                                        return;
                                    }
                                    let held = e.pressed_button == Some(MouseButton::Left);
                                    let _ = studio.update(cx, |this, cx| if held { this.paint_color(prop, stop, state.at(part, e.position), cx) } else { this.end_stroke(cx) });
                                    cx.stop_propagation();
                                }
                            });
                            window.on_mouse_event({
                                let (state, studio) = (state.clone(), studio.clone());
                                move |_: &MouseUpEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Capture && state.held.get() == Some(part) {
                                        let _ = studio.update(cx, |this, cx| this.end_stroke(cx));
                                    }
                                }
                            });
                            let [h, s, v] = state.hsv.get();
                            let pure = |h: f32| rgb8(to_rgb([h, 1.0, 1.0]), 1.0);
                            let (w, tall) = (f32::from(b.size.width), f32::from(b.size.height));
                            if part == SQUARE {
                                let shade = |angle: f32, from: Hsla, to: Hsla| fill(b, linear_gradient(angle, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))).corner_radii(px(8.0));
                                window.paint_quad(shade(90.0, hex(0xFFFFFF, 1.0), pure(h)));
                                window.paint_quad(shade(180.0, hex(0x000000, 0.0), hex(0x000000, 1.0)));
                                // The knob stays whole at the edges.
                                let at = point(px((s * w).clamp(8.0, w - 8.0)), px(((1.0 - v) * tall).clamp(8.0, tall - 8.0)));
                                knob(window, b.origin + at, rgb8(to_rgb([h, s, v]), 1.0));
                            } else {
                                let scale = window.scale_factor();
                                let edge = |i: usize| (w * i as f32 / 6.0 * scale).round() / scale;
                                for i in 0..6 {
                                    let piece = Bounds::new(b.origin + point(px(edge(i)), px(0.0)), size(px(edge(i + 1) - edge(i)), b.size.height));
                                    let round = |on: bool| if on { px(tall / 2.0) } else { px(0.0) };
                                    let (first, last) = (round(i == 0), round(i == 5));
                                    let colors = linear_gradient(90.0, linear_color_stop(pure(i as f32 / 6.0), 0.0), linear_color_stop(pure((i + 1) as f32 / 6.0), 1.0));
                                    window.paint_quad(fill(piece, colors).corner_radii(Corners { top_left: first, bottom_left: first, top_right: last, bottom_right: last }));
                                }
                                knob(window, b.origin + point(px((h * w).clamp(8.0, w - 8.0)), px(tall / 2.0)), pure(h));
                            }
                        },
                    )
                    .size_full(),
                )
        };
        div().flex().flex_col().gap(px(9.0)).py(px(6.0)).child(part(SQUARE, "Shade", 136.0, cx)).child(part(HUES, "Hue", 12.0, cx)).child(self.palette(prop, stop, cx))
    }

    /// The style's own colours. Picking one keeps the link to the style.
    fn palette(&self, prop: &'static str, stop: Option<usize>, cx: &mut Context<Self>) -> Div {
        let now = self.design.fields.iter().find(|f| f.prop == prop && f.stop == stop).map(|f| f.shown.clone()).unwrap_or_default();
        h_flex().flex_wrap().gap(px(4.0)).children(self.style.colors.iter().filter_map(|(token, value)| {
            let rgb = rovora_design::value::parse_hex(value)?;
            let token = format!("$color.{token}");
            let (on, pick) = (now == token, token.clone());
            Some(
                div()
                    .id(SharedString::from(format!("{prop}-{token}")))
                    .size(px(18.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .bg(rgb8(rgb, 1.0))
                    .border_1()
                    .border_color(if on { veil(0.95) } else { veil(0.16) })
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(token.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.color(prop, stop, pick.clone(), cx))),
            )
        }))
    }

    fn color(&mut self, prop: &'static str, stop: Option<usize>, value: String, cx: &mut Context<Self>) {
        match stop {
            Some(at) => self.stops(prop, cx, |list| {
                if let Some(v) = list.get_mut(at) {
                    *v = value.into();
                }
            }),
            None => self.put(prop, Some(value.into()), cx),
        }
    }

    fn paint_color(&mut self, prop: &'static str, stop: Option<usize>, [r, g, b]: [u8; 3], cx: &mut Context<Self>) {
        self.color(prop, stop, format!("#{r:02X}{g:02X}{b:02X}"), cx);
        cx.notify();
    }

    fn end_stroke(&mut self, cx: &mut Context<Self>) {
        self.design.picker.held.set(None);
        self.design.stroke = None;
        self.recheck();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{to_hsv, to_rgb};

    #[test]
    fn colours_survive_the_round_trip() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let rgb = [r as u8, g as u8, b as u8];
                    assert_eq!(to_rgb(to_hsv(rgb, [0.3, 0.4, 0.5])), rgb);
                }
            }
        }
        // Black and grey keep the hue that was chosen.
        assert_eq!(to_hsv([0, 0, 0], [0.6, 0.7, 0.8]), [0.6, 0.7, 0.0]);
        assert_eq!(to_hsv([128, 128, 128], [0.6, 0.7, 0.8])[0], 0.6);
    }
}
