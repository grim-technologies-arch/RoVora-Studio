//! Scrolling with the middle mouse button, as browsers do it: click and move away to keep
//! scrolling until the next click, or hold, drag and let go.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui_kit::*;

use super::{theme::*, Studio};

/// How far the pointer moves from the start before anything scrolls.
const REST: f32 = 12.0;

pub struct Glide {
    at: Point<Pixels>,
    to: Point<Pixels>,
    /// Whether the window had focus at the start.
    active: bool,
    last: Instant,
    /// True only while one of our own scroll events is being delivered.
    feeding: Rc<Cell<bool>>,
}

/// Pixels per second for a distance from the start. Gentle nearby, very fast far away.
fn speed(distance: f32) -> f32 {
    let past = (distance.abs() - REST).max(0.0);
    distance.signum() * past.powf(1.5) * 1.2
}

impl Studio {
    pub fn stop_glide(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.glide.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// Listens ahead of everything else in the window, so it works over menus and dialogs too.
    pub fn glide_input(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        canvas(|_, _, _| (), move |_, _, window, _| {
            window.on_mouse_event({
                let entity = entity.clone();
                move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if entity.update(cx, |this, cx| this.stop_glide(cx)) {
                        return cx.stop_propagation();
                    }
                    if e.button == MouseButton::Middle {
                        cx.stop_propagation();
                        let active = window.is_window_active();
                        entity.update(cx, |this, cx| {
                            this.glide = Some(Glide { at: e.position, to: e.position, active, last: Instant::now(), feeding: Rc::default() });
                            cx.notify();
                        });
                        tick(entity.downgrade(), window);
                    }
                }
            });
            window.on_mouse_event({
                let entity = entity.clone();
                move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && entity.update(cx, |this, _| this.glide.as_mut().map(|g| g.to = e.position).is_some()) {
                        cx.stop_propagation();
                    }
                }
            });
            window.on_mouse_event({
                let entity = entity.clone();
                move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Middle {
                        return;
                    }
                    entity.update(cx, |this, cx| {
                        let Some(g) = &this.glide else { return };
                        cx.stop_propagation();
                        // Letting go after a drag ends it. Letting go on the spot leaves it running.
                        if speed(f32::from(e.position.x - g.at.x)) != 0.0 || speed(f32::from(e.position.y - g.at.y)) != 0.0 {
                            this.stop_glide(cx);
                        }
                    });
                }
            });
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    entity.update(cx, |this, cx| {
                        if this.glide.as_ref().is_some_and(|g| !g.feeding.get()) {
                            this.stop_glide(cx);
                        }
                    });
                }
            });
        })
        .absolute()
        .size_0()
    }

    /// The mark left where scrolling started.
    pub fn glide_mark(&self) -> Option<impl IntoElement + use<>> {
        const SIDE: f32 = 30.0;
        let at = self.glide.as_ref()?.at;
        let mark = canvas(|_, _, _| (), |b, _, window, _| {
            window.set_window_cursor_style(CursorStyle::ResizeUpDown);
            let c = b.center();
            window.paint_quad(fill(Bounds::centered_at(c, size(px(4.0), px(4.0))), text()).corner_radii(px(2.0)));
            for way in [-1.0, 1.0] {
                let mut p = PathBuilder::fill();
                p.move_to(c + point(px(0.0), px(10.0 * way)));
                p.line_to(c + point(px(-4.0), px(5.5 * way)));
                p.line_to(c + point(px(4.0), px(5.5 * way)));
                p.close();
                if let Ok(path) = p.build() {
                    window.paint_path(path, text());
                }
            }
        })
        .size_full();
        Some(
            deferred(div().absolute().left(at.x - px(SIDE / 2.0)).top(at.y - px(SIDE / 2.0)).size(px(SIDE)).rounded_full().bg(hex(POP, 0.92)).border_1().border_color(veil(0.22)).child(mark))
                .with_priority(9),
        )
    }
}

/// Sends one scroll step per frame to whatever was under the pointer at the start.
fn tick(studio: WeakEntity<Studio>, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let active = window.is_window_active();
        let step = studio.update(cx, |this, cx| {
            // Another window took over, so the click that ends this would never arrive.
            if !active && this.glide.as_ref().is_some_and(|g| g.active) {
                this.stop_glide(cx);
            }
            let g = this.glide.as_mut()?;
            let passed = g.last.elapsed().as_secs_f32().min(0.05);
            g.last = Instant::now();
            let away = g.to - g.at;
            Some((g.at, -speed(f32::from(away.x)) * passed, -speed(f32::from(away.y)) * passed, g.feeding.clone()))
        });
        let Ok(Some((position, x, y, feeding))) = step else { return };
        if x != 0.0 || y != 0.0 {
            // A list that only goes up and down would take a purely sideways step as its own.
            let y = if y == 0.0 { 0.001 } else { y };
            feeding.set(true);
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(x), px(y))), ..Default::default() }), cx);
            feeding.set(false);
        }
        tick(studio, window);
    });
}

#[cfg(test)]
mod tests {
    use super::speed;

    #[test]
    fn rests_near_the_start_and_speeds_up_away_from_it() {
        assert_eq!(speed(10.0), 0.0);
        assert!(speed(60.0) > 100.0 && speed(300.0) > 5.0 * speed(60.0));
        assert_eq!(speed(-80.0), -speed(80.0));
    }
}
