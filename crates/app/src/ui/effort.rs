//! The reasoning slider. Motion grows with the level: calm at the low end, alive at the top.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui_kit::{prelude::FluentBuilder as _, *};
use rovora_contracts::Provider;

use super::theme::*;

/// Where the thumb is now, separate from where it should be.
#[derive(Clone)]
pub struct Motion {
    pub at: Rc<Cell<f32>>,
    speed: Rc<Cell<f32>>,
    last: Rc<Cell<Option<Instant>>>,
    /// Where the pointer holds the thumb, from 0 to 1, while it is being dragged.
    drag: Rc<Cell<Option<f32>>>,
    born: Instant,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Default for Motion {
    fn default() -> Self {
        Self { at: Rc::new(Cell::new(0.5)), speed: Rc::default(), last: Rc::default(), drag: Rc::default(), born: Instant::now(), bounds: Rc::default() }
    }
}

impl Motion {
    /// Moves toward `target` with a slightly under-damped spring. True while it is still moving.
    fn step(&self, target: f32, still: bool) -> bool {
        let now = Instant::now();
        let dt = self.last.replace(Some(now)).map_or(0.0, |l| (now - l).as_secs_f32()).min(0.05);
        if still {
            self.at.set(target);
            return false;
        }
        let (mut x, mut v) = (self.at.get(), self.speed.get());
        // Follow the pointer closely, then settle softly on a stop.
        let (pull, damp) = if self.drag.get().is_some() { (1800.0, 80.0) } else { (420.0, 30.0) };
        // Small fixed steps keep the spring stable when a frame is late.
        for _ in 0..4 {
            let h = dt / 4.0;
            v += ((target - x) * pull - v * damp) * h;
            x += v * h;
        }
        let moving = (target - x).abs() > 0.0005 || v.abs() > 0.002;
        self.at.set(if moving { x } else { target });
        self.speed.set(if moving { v } else { 0.0 });
        moving
    }

    pub fn dragging(&self) -> bool {
        self.drag.get().is_some()
    }

    pub fn release(&self) {
        self.drag.set(None);
    }

    /// Moves the thumb to the pointer, even beyond the ends, and returns the nearest stop.
    pub fn hold(&self, x: Pixels, stops: usize) -> usize {
        let b = self.bounds.get();
        let inner = f32::from(b.size.width) - 2.0 * EDGE;
        let t = (f32::from(x - b.origin.x) - EDGE) / inner.max(1.0);
        let t = t.clamp(0.0, 1.0);
        self.drag.set(Some(t));
        (t * (stops.max(2) - 1) as f32).round() as usize
    }
}

const HEIGHT: f32 = 26.0;
/// Half the height, so the thumb has the same gap on every side at the ends.
const EDGE: f32 = HEIGHT / 2.0;
const THUMB: f32 = 22.0;

/// Cool at the low end, the provider's own colour at the top.
pub fn color(t: f32, provider: Provider) -> u32 {
    let ramp: [u32; 5] = match provider {
        Provider::Claude => [0xBDB7B2, 0xD6B39F, 0xE3A283, 0xE08A68, 0xD97757],
        Provider::Codex => [0xA9B4C6, 0x9CC0F2, 0x74A9FA, 0x4F8DFB, 0x2F6BFF],
        Provider::Opencode => [0xA6A3C4, 0x9C93E8, 0x8A7DF0, 0x7765EE, 0x6950E8],
    };
    let x = t.clamp(0.0, 1.0) * (ramp.len() - 1) as f32;
    let i = (x as usize).min(ramp.len() - 2);
    mix(ramp[i], ramp[i + 1], x - i as f32)
}

/// The provider's colours as an endless loop. Whole numbers of `t` give the same colour.
fn flow(t: f32, provider: Provider) -> u32 {
    let loop_: [u32; 4] = match provider {
        Provider::Claude => [0xD97757, 0xEDA17E, 0xF5D3BC, 0xC6613F],
        Provider::Codex => [0x2F6BFF, 0x6AA5FF, 0xC4DEFF, 0x3D55E8],
        Provider::Opencode => [0x6950E8, 0x8A7DF0, 0xB3AAF8, 0x5540D8],
    };
    let x = t.rem_euclid(1.0) * loop_.len() as f32;
    let i = x as usize % loop_.len();
    let k = x.fract();
    mix(loop_[i], loop_[(i + 1) % loop_.len()], k * k * (3.0 - 2.0 * k))
}

/// How much of the flowing colours shows: none up to 60%, all of it at the top.
fn flowing(level: f32) -> f32 {
    let t = ((level - 0.6) / 0.4).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn title(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra high".into(),
        "minimal" => "Minimal".into(),
        "none" => "Off".into(),
        other => {
            let mut c = other.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
        }
    }
}

fn hash(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

/// The effort name. At the top levels a gradient flows through the letters.
pub fn name(effort: &str, level: f32, provider: Provider, cx: &App) -> AnyElement {
    let text = title(effort);
    let tint = mix(TEXT, color(level, provider), 0.35 + 0.65 * level);
    let row = h_flex().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(tint, 1.0));
    let share = flowing(level);
    if share == 0.0 {
        return enter(SharedString::from(format!("effort-{effort}")), row.child(text), cx);
    }
    let letters = move |t: f32| {
        text.chars()
            .enumerate()
            .map(|(i, c)| {
                let c = if c == ' ' { '\u{a0}' } else { c };
                // Lifted a little toward white, so the darkest colour still reads as text.
                let lit = mix(flow(i as f32 * 0.07 - t, provider), 0xFFFFFF, 0.14);
                div().text_color(hex(mix(tint, lit, share), 1.0)).child(c.to_string())
            })
            .collect::<Vec<_>>()
    };
    if cx.reduce_motion() {
        return row.children(letters(0.0)).into_any_element();
    }
    row.with_animation(SharedString::from(format!("flow-{effort}")), Animation::new(std::time::Duration::from_millis(3600)).repeat(), move |el, t| el.children(letters(t))).into_any_element()
}

/// `pick` receives each stop the thumb passes while it is dragged.
pub fn slider(stops: usize, index: usize, motion: &Motion, provider: Provider, pick: impl Fn(usize, &mut App) + 'static, cx: &App) -> impl IntoElement {
    let target = if stops > 1 { index as f32 / (stops - 1) as f32 } else { 1.0 };
    let (motion, still, pick) = (motion.clone(), cx.reduce_motion(), Rc::new(pick));
    canvas(
        {
            let motion = motion.clone();
            move |b, _, _| motion.bounds.set(b)
        },
        move |b, _, window, _| {
            // Listening on the window keeps the drag alive wherever the pointer goes.
            window.on_mouse_event({
                let (motion, pick) = (motion.clone(), pick.clone());
                move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !motion.dragging() {
                        return;
                    }
                    if e.pressed_button == Some(MouseButton::Left) {
                        pick(motion.hold(e.position.x, stops), cx);
                        cx.stop_propagation();
                    } else {
                        // The button was released outside the window.
                        motion.drag.set(None);
                    }
                    window.refresh();
                }
            });
            window.on_mouse_event({
                let motion = motion.clone();
                move |_: &MouseUpEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture && motion.drag.take().is_some() {
                        window.refresh();
                    }
                }
            });

            let moving = motion.step(motion.drag.get().unwrap_or(target), still);
            let at = motion.at.get().clamp(0.0, 1.0);
            // Whole device pixels, or the thumb and its dot round to different centres.
            let scale = window.scale_factor();
            let snap = |v: f32| (v * scale).round() / scale;
            let b = Bounds::new(point(px(snap(f32::from(b.origin.x))), px(snap(f32::from(b.origin.y)))), b.size);
            let level = at.clamp(0.0, 1.0);
            let time = if still { 0.0 } else { motion.born.elapsed().as_secs_f32() };
            let (w, h) = (f32::from(b.size.width), HEIGHT);
            let rect = |x: f32, y: f32, w: f32, h: f32| Bounds::new(b.origin + point(px(x), px(y)), size(px(w.max(0.0)), px(h.max(0.0))));
            let radius = px(h / 2.0);
            let share = flowing(level);
            let drift = |x: f32| flow(x / w * 0.85 - time / 3.6, provider);
            let hot = mix(color(level, provider), drift(EDGE + at * (w - 2.0 * EDGE)), share);
            let x = snap(EDGE + at * (w - 2.0 * EDGE));
            let filled = snap((x + EDGE).clamp(h, w));

            window.paint_quad(fill(rect(0.0, 0.0, w, h), veil(0.055)).corner_radii(radius));
            // Glow appears only in the upper half and breathes slowly.
            if level > 0.45 {
                let strength = (level - 0.45) / 0.55;
                let breath = 0.85 + 0.15 * (time * 2.2).sin();
                window.paint_drop_shadows(rect(0.0, 0.0, filled, h), radius.into(), &[BoxShadow {
                    color: hex(hot, 0.42 * strength * breath), offset: point(px(0.0), px(0.0)), blur_radius: px(8.0 + 14.0 * strength), spread_radius: px(0.0), inset: false,
                }]);
            }
            let start = mix(0x2A2D34, color(level * 0.35, provider), 0.35 + 0.4 * level);
            if share == 0.0 {
                window.paint_quad(fill(rect(0.0, 0.0, filled, h), linear_gradient(90.0, linear_color_stop(hex(start, 1.0), 0.0), linear_color_stop(hex(hot, 1.0), 1.0))).corner_radii(radius));
            } else {
                // A gradient here has two colours, so the flow is a row of short ones that meet exactly.
                let top = color(level, provider);
                let at = |x: f32| hex(mix(mix(start, top, x / filled), drift(x), share), 1.0);
                let pieces = ((filled - 2.0 * h) / 8.0).ceil().max(1.0) as usize;
                let edge = |i: usize| if i == 0 { 0.0 } else if i > pieces + 1 { filled } else { snap(h + (filled - 2.0 * h) * (i - 1) as f32 / pieces as f32) };
                for i in 0..pieces + 2 {
                    let (l, r) = (edge(i), edge(i + 1));
                    let (left, right) = (if i == 0 { radius } else { px(0.0) }, if i == pieces + 1 { radius } else { px(0.0) });
                    let corners = Corners { top_left: left, bottom_left: left, top_right: right, bottom_right: right };
                    window.paint_quad(fill(rect(l, 0.0, r - l, h), linear_gradient(90.0, linear_color_stop(at(l), 0.0), linear_color_stop(at(r), 1.0))).corner_radii(corners));
                }
            }

            for i in 0..stops {
                let sx = EDGE + i as f32 / (stops.max(2) - 1) as f32 * (w - 2.0 * EDGE);
                if (sx - x).abs() > 14.0 {
                    let inside = sx < x;
                    window.paint_quad(fill(rect(sx - 2.0, h / 2.0 - 2.0, 4.0, 4.0), if inside { hex(0x0B0B0C, 0.35) } else { veil(0.22) }).corner_radii(px(2.0)));
                }
            }

            // Sparks drift toward the thumb: more, faster and brighter as effort rises.
            let count = (level * level * 34.0) as usize;
            for i in 0..count {
                let speed = (0.05 + 0.22 * level) * (0.5 + hash(i, 1));
                let phase = (hash(i, 2) + time * speed).fract();
                let px_ = 10.0 + phase * (filled - 30.0);
                let y = h / 2.0 + (hash(i, 3) - 0.5) * (h - 9.0) + (time * (1.0 + 2.0 * hash(i, 4)) + i as f32).sin() * 2.0 * level;
                let s = 0.9 + 1.2 * hash(i, 5) * level;
                let fade = (phase * std::f32::consts::PI).sin() * (0.55 + 0.45 * (time * 3.0 + i as f32).sin());
                window.paint_quad(fill(rect(px_, y - s / 2.0, s, s), veil(0.75 * fade.max(0.0))).corner_radii(px(s / 2.0)));
            }
            if level > 0.78 && !still {
                let ring = (time * 0.8).fract();
                let size = THUMB + ring * 14.0;
                window.paint_quad(quad(rect(x - size / 2.0, (h - size) / 2.0, size, size), px(size / 2.0), veil(0.0), px(1.5), hex(hot, 0.5 * (1.0 - ring)), BorderStyle::Solid));
            }

            // The thumb stretches along its direction of travel.
            let stretch = (motion.speed.get().abs() * 3.2).min(9.0);
            let (tw, th) = (2.0 * snap((THUMB + stretch) / 2.0), 2.0 * snap((THUMB - stretch * 0.45) / 2.0));
            let dot = snap(3.0);
            let thumb = rect(x - tw / 2.0, (h - th) / 2.0, tw, th);
            window.paint_drop_shadows(thumb, px(th / 2.0).into(), &[BoxShadow { color: hex(0, 0.4), offset: point(px(0.0), px(0.0)), blur_radius: px(6.0), spread_radius: px(0.0), inset: false }]);
            window.paint_quad(fill(thumb, hex(0xFFFFFF, 1.0)).corner_radii(px(th / 2.0)));
            window.paint_quad(fill(rect(x - dot, h / 2.0 - dot, dot * 2.0, dot * 2.0), hex(hot, 1.0)).corner_radii(px(dot)));

            if moving || (level > 0.3 && !still) {
                window.request_animation_frame();
            }
        },
    )
    .w_full()
    .h(px(HEIGHT))
}

/// Tiny bars for the composer button.
pub fn meter(index: usize, stops: usize, provider: Provider) -> Div {
    let bars = 4usize;
    let lit = if stops > 1 { ((index as f32 / (stops - 1) as f32) * bars as f32).ceil().max(1.0) as usize } else { bars };
    let tint = color(if stops > 1 { index as f32 / (stops - 1) as f32 } else { 0.0 }, provider);
    div().flex().items_end().gap(px(1.5)).h(px(11.0)).flex_none().children((0..bars).map(move |i| {
        div().w(px(2.5)).h(px(4.0 + i as f32 * 2.2)).rounded(px(1.0)).map(|d| if i < lit { d.bg(hex(tint, 1.0)) } else { d.bg(veil(0.18)) })
    }))
}
