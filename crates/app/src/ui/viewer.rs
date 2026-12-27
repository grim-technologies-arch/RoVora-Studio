//! The live 3D view of a model, used in the chat and in Assets.
//!
//! Each view is its own entity, so a finished frame only redraws that one view instead of the
//! whole window. Drawing happens off the interface thread at most two frames at a time, at a
//! smaller size than the card, and a view that stays off screen lets go of its model and picture.

use std::{
    collections::BTreeMap,
    future::poll_fn,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Poll, Waker},
    time::{Duration, Instant},
};

use gpui_kit::{prelude::FluentBuilder as _, *};
use rovora_assets::{Asset, model::{self, Look, Model}};
use smallvec::smallvec;

use super::{Studio, theme::*};

/// Models are large, so only the last few stay loaded.
const KEPT: usize = 6;
/// The internal picture is rendered smaller than the card and scaled up when painted.
const COARSE: f32 = 0.72;
/// No preview renders wider or taller than this, however large its card is.
const MAX_SIDE: u32 = 1024;
/// Frames being rendered at once across every preview.
const PARALLEL: usize = 2;
/// A preview that stays off screen this long lets go of its model and its last picture.
const IDLE: Duration = Duration::from_secs(8);

struct Gate {
    active: AtomicUsize,
    waiters: Mutex<Vec<Waker>>,
}

fn gate() -> Arc<Gate> {
    static GATE: OnceLock<Arc<Gate>> = OnceLock::new();
    GATE.get_or_init(|| {
        Arc::new(Gate {
            active: AtomicUsize::new(0),
            waiters: Mutex::new(Vec::new()),
        })
    })
    .clone()
}

struct Permit(Arc<Gate>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
        let waiters = std::mem::take(&mut *self.0.waiters.lock().unwrap_or_else(|e| e.into_inner()));
        for waker in waiters {
            waker.wake();
        }
    }
}

/// Waits for a render slot without holding up a worker thread.
async fn permit() -> Permit {
    let gate = gate();
    poll_fn(move |cx| {
        let mut active = gate.active.load(Ordering::Acquire);
        loop {
            if active >= PARALLEL {
                gate.waiters.lock().unwrap_or_else(|e| e.into_inner()).push(cx.waker().clone());
                // A slot may have opened before the waker was recorded; check once more.
                active = gate.active.load(Ordering::Acquire);
                if active >= PARALLEL {
                    return Poll::Pending;
                }
                continue;
            }
            match gate.active.compare_exchange_weak(active, active + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Poll::Ready(Permit(gate.clone())),
                Err(now) => active = now,
            }
        }
    })
    .await
}

pub struct ModelView {
    file: PathBuf,
    motion: PathBuf,
    model: Option<Arc<Model>>,
    error: Option<String>,
    look: Look,
    playing: bool,
    /// Seconds into the clip.
    at: f32,
    /// When the clip was last moved on. `None` after a pause.
    ticked: Option<Instant>,
    drawn: Option<(Look, u32, u32)>,
    picture: Option<Arc<RenderImage>>,
    drawing: bool,
    loading: bool,
    /// When this view was last on screen.
    used: Instant,
    idle_check: bool,
    radius: f32,
    full_corners: bool,
    studio: WeakEntity<Studio>,
}

impl ModelView {
    fn new(file: PathBuf, motion: PathBuf, radius: f32, full_corners: bool, studio: WeakEntity<Studio>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            file,
            motion,
            model: None,
            error: None,
            look: Look { shadow: true, ..Default::default() },
            playing: true,
            at: 0.0,
            ticked: None,
            drawn: None,
            picture: None,
            drawing: false,
            loading: false,
            used: Instant::now(),
            idle_check: false,
            radius,
            full_corners,
            studio,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        let (file, motion) = (self.file.clone(), self.motion.clone());
        let studio = self.studio.clone();
        let work = cx.background_executor().spawn(async move { model::load_moving(&file, &motion) });
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match loaded {
                    Ok(m) => {
                        this.look.clip = first_clip(&m).map(|c| (c, 0.0));
                        this.model = Some(Arc::new(m));
                        this.drawn = None;
                        this.used = Instant::now();
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
                // The card around the view grows its clip row and size once the model is in.
                if let Some(studio) = studio.upgrade() {
                    studio.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }

    /// Called by the canvas every time this view is painted or laid out.
    fn seen(&mut self, shown: bool, room: Size<Pixels>, sharp: f32, cx: &mut Context<Self>) {
        if shown {
            self.used = Instant::now();
            if self.model.is_none() && !self.loading && self.error.is_none() {
                self.load(cx);
            }
            self.draw(room, sharp, cx);
        } else if !self.idle_check && !self.drawing && !self.loading && (self.model.is_some() || self.picture.is_some()) {
            self.idle_check = true;
            let wait = IDLE.saturating_sub(self.used.elapsed());
            let timer = cx.background_executor().timer(wait);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.idle_check = false;
                    if this.used.elapsed() >= IDLE && !this.drawing && !this.loading {
                        this.release(cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.picture.take() {
            cx.drop_image(old, None);
        }
        self.model = None;
        self.drawn = None;
        self.ticked = None;
        self.at = 0.0;
        self.look.clip = None;
    }

    fn draw(&mut self, room: Size<Pixels>, sharp: f32, cx: &mut Context<Self>) {
        if self.drawing {
            return;
        }
        let Some(model) = self.model.clone() else { return };
        if let Some((i, clip)) = self.look.clip.and_then(|(i, _)| Some((i, model.clips.get(i)?))) {
            if self.playing {
                // After a pause or a long stall it goes on from where it was.
                self.at += self.ticked.map_or(0.0, |t| t.elapsed().as_secs_f32()).min(0.1);
                self.at %= clip.seconds().max(0.01);
                self.ticked = Some(Instant::now());
            } else {
                self.ticked = None;
            }
            self.look.clip = Some((i, self.at));
        }
        let side = |p: Pixels| ((f32::from(p) * sharp * COARSE).round() as u32).clamp(1, MAX_SIDE);
        let want = (self.look, side(room.width), side(room.height));
        if self.drawn == Some(want) {
            return;
        }
        self.drawing = true;
        let (look, w, h) = want;
        let source = model.clone();
        let work = cx.background_executor().spawn(async move {
            let _slot = permit().await;
            #[cfg(feature = "driver")]
            let began = Instant::now();
            let mut pixels = model::draw(&source, &look, w as usize, h as usize);
            // The renderer makes RGBA; the window wants BGRA.
            pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            #[cfg(feature = "driver")]
            pace(began.elapsed());
            image::RgbaImage::from_raw(w, h, pixels).map(|i| Arc::new(RenderImage::new(smallvec![image::Frame::new(i)])))
        });
        cx.spawn(async move |this, cx| {
            let picture = work.await;
            let _ = this.update(cx, |this, cx| {
                this.drawing = false;
                if this.model.as_ref().is_some_and(|now| Arc::ptr_eq(now, &model)) {
                    this.drawn = Some(want);
                    this.used = Instant::now();
                    if let Some(old) = std::mem::replace(&mut this.picture, picture) {
                        cx.drop_image(old, None);
                    }
                } else if let Some(picture) = picture {
                    cx.drop_image(picture, None);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ModelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prepaint_view = cx.entity();
        let paint_view = prepaint_view.clone();
        let (radius, full) = (self.radius, self.full_corners);
        div().size_full().child(
            canvas(
                move |bounds, window, cx| {
                    let shown = window.content_mask().bounds.intersect(&bounds);
                    let visible = shown.size.width > px(0.0) && shown.size.height > px(0.0);
                    let sharp = window.scale_factor();
                    prepaint_view.update(cx, |this, cx| this.seen(visible, bounds.size, sharp, cx));
                },
                move |bounds, _, window, cx| {
                    let corners = if full { Corners::all(px(radius)) } else { Corners { top_left: px(radius), top_right: px(radius), ..Default::default() } };
                    let picture = paint_view.read(cx).picture.clone();
                    if let Some(p) = picture {
                        let _ = window.paint_image(bounds, bounds, corners, p, 0, false);
                    }
                },
            )
            .size_full(),
        )
    }
}

struct ViewerHandle {
    view: Entity<ModelView>,
}

#[derive(Default)]
pub struct Viewers {
    open: BTreeMap<String, ViewerHandle>,
    /// The model under the pressed mouse, and where the mouse last was.
    pub turning: Option<(String, Point<Pixels>)>,
}

#[cfg(feature = "driver")]
fn pace(drawing: std::time::Duration) {
    use std::sync::Mutex;
    static PAST: Mutex<Vec<(Instant, f32)>> = Mutex::new(vec![]);
    let Ok(mut past) = PAST.lock() else { return };
    past.push((Instant::now(), drawing.as_secs_f32() * 1000.0));
    if past.len() > 180 {
        let mut gaps: Vec<f32> = past.windows(2).map(|w| (w[1].0 - w[0].0).as_secs_f32() * 1000.0).collect();
        gaps.sort_by(f32::total_cmp);
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        eprintln!("viewer: {:.0} fps, gap median {:.1} ms, 99% {:.1} ms, drawing {:.1} ms", 1000.0 / mean, gaps[gaps.len() / 2], gaps[gaps.len() * 99 / 100], past.iter().map(|p| p.1).sum::<f32>() / past.len() as f32);
        past.clear();
    }
}

impl Viewers {
    pub fn clear(&mut self, cx: &mut App) {
        for id in self.open.keys().cloned().collect::<Vec<_>>() {
            self.forget(&id, cx);
        }
        self.turning = None;
    }

    pub fn forget(&mut self, id: &str, cx: &mut App) {
        if let Some(entry) = self.open.remove(id) {
            entry.view.update(cx, |view, cx| {
                if let Some(old) = view.picture.take() {
                    cx.drop_image(old, None);
                }
                view.model = None;
            });
        }
    }

    pub fn size(&self, id: &str, cx: &App) -> Option<[f32; 3]> {
        Some(self.open.get(id)?.view.read(cx).model.as_ref()?.size)
    }
}

/// The clip people want to see first: anything but standing around.
fn first_clip(model: &Model) -> Option<usize> {
    (!model.clips.is_empty()).then(|| model.clips.iter().position(|c| !c.name.to_lowercase().contains("idle")).unwrap_or(0))
}

impl Studio {
    fn open_viewer(&mut self, id: &str, file: PathBuf, motion: PathBuf, radius: f32, full: bool, cx: &mut Context<Self>) {
        if self.viewers.open.contains_key(id) {
            return;
        }
        if self.viewers.open.len() >= KEPT {
            let oldest = {
                let app: &App = cx;
                self.viewers.open.iter().min_by_key(|(_, e)| e.view.read(app).used).map(|(id, _)| id.clone())
            };
            if let Some(oldest) = oldest {
                self.viewers.forget(&oldest, cx);
            }
        }
        let studio = cx.entity().downgrade();
        let view = cx.new(|cx| ModelView::new(file, motion, radius, full, studio, cx));
        self.viewers.open.insert(id.to_string(), ViewerHandle { view });
    }

    pub fn turn_model(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((id, last)) = self.viewers.turning.take() else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let d = e.position - last;
        if let Some(entry) = self.viewers.open.get(&id) {
            entry.view.update(cx, |v, cx| {
                v.look.yaw += f32::from(d.x) * 0.01;
                v.look.pitch = (v.look.pitch + f32::from(d.y) * 0.01).clamp(-1.5, 1.5);
                v.used = Instant::now();
                cx.notify();
            });
        }
        self.viewers.turning = Some((id, e.position));
    }

    /// The view itself. Dragging turns the model. The wheel zooms only where nothing else needs it to scroll.
    pub fn viewer(&self, a: &Asset, height: f32, radius: f32, zoom: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = self.library.as_ref().map(|l| (l.path(a), l.motion(a)));
        let (has_picture, error) = match self.viewers.open.get(&a.id) {
            Some(e) => {
                let v = e.view.read(cx);
                (v.picture.is_some(), v.error.clone())
            }
            None => (false, None),
        };
        // Until the first live picture is there, the saved one fills the same place.
        let saved = self.library.as_ref().and_then(|l| l.picture(a)).filter(|_| !has_picture && error.is_none());
        let (press, wheel) = (a.id.clone(), a.id.clone());
        let live: AnyElement = match self.viewers.open.get(&a.id) {
            Some(entry) => entry.view.clone().into_any_element(),
            None => {
                let (id, studio, files) = (a.id.clone(), cx.entity(), files.clone());
                canvas(
                    move |bounds, window, cx| {
                        let shown = window.content_mask().bounds.intersect(&bounds);
                        if shown.size.width > px(0.0) && shown.size.height > px(0.0) {
                            if let Some((file, motion)) = files.clone() {
                                studio.update(cx, |this, cx| {
                                    this.open_viewer(&id, file, motion, radius, zoom, cx);
                                    cx.notify();
                                });
                            }
                        }
                    },
                    |_, _, _, _| {},
                )
                .size_full()
                .into_any_element()
            }
        };
        div()
            .id(SharedString::from(format!("model-{}", a.id)))
            .test_support()
            .role(Role::Image)
            .aria_label(SharedString::from(format!("3D view of {}", a.name)))
            .relative()
            .w_full()
            .h(px(height))
            .map(|d| if zoom { d.rounded(px(radius)) } else { d.rounded_t(px(radius)) })
            .bg(linear_gradient(180.0, linear_color_stop(hex(0x3A3E46, 1.0), 0.0), linear_color_stop(hex(0x24262B, 1.0), 1.0)))
            .cursor_grab()
            .children(saved.map(|p| super::pictures::pic(p, height * 4.0 / 3.0).absolute().inset_0().size_full().object_fit(ObjectFit::Contain)))
            .children(error.map(|e| h_flex().absolute().inset_0().justify_center().p(px(16.0)).child(small(e))))
            .child(div().absolute().inset_0().size_full().child(live))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| this.viewers.turning = Some((press.clone(), e.position))))
            .when(zoom, |d| {
                d.on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                    let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                    if let Some(entry) = this.viewers.open.get(&wheel) {
                        entry.view.update(cx, |v, cx| {
                            v.look.zoom = (v.look.zoom * (dy * 0.004).exp()).clamp(0.4, 5.0);
                            v.used = Instant::now();
                            cx.notify();
                        });
                    }
                    cx.stop_propagation();
                }))
            })
    }

    /// Play or pause, and the clips to choose from. Nothing for a still model.
    pub fn clip_row(&self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let entry = self.viewers.open.get(id)?;
        let (names, chosen, playing) = {
            let v = entry.view.read(cx);
            let model = v.model.as_ref()?;
            (model.clips.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), v.look.clip?.0, v.playing)
        };
        let toggle = id.to_string();
        let pills = names.into_iter().enumerate().map(|(i, name)| {
            let (id, on) = (id.to_string(), i == chosen);
            div()
                .id(SharedString::from(format!("clip-{id}-{i}")))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Play {name}")))
                .px(px(10.0))
                .h(px(26.0))
                .flex()
                .items_center()
                .rounded_full()
                .text_size(px(12.0))
                .cursor_pointer()
                .text_color(if on { text() } else { muted() })
                .bg(veil(if on { 0.13 } else { 0.0 }))
                .hover(|s| s.bg(veil(0.1)))
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(entry) = this.viewers.open.get(&id) {
                        entry.view.update(cx, |v, cx| {
                            (v.look.clip, v.at, v.playing, v.ticked) = (Some((i, 0.0)), 0.0, true, None);
                            v.used = Instant::now();
                            cx.notify();
                        });
                    }
                    cx.notify();
                }))
        });
        let press = icon_button(SharedString::from(format!("play-{id}")), if playing { "pause" } else { "play" }, if playing { "Pause" } else { "Play" }, false, Box::new(cx.listener(move |this, _, _, cx| {
            if let Some(entry) = this.viewers.open.get(&toggle) {
                entry.view.update(cx, |v, cx| {
                    (v.playing, v.ticked, v.used) = (!v.playing, None, Instant::now());
                    cx.notify();
                });
            }
            cx.notify();
        })));
        Some(h_flex().flex_wrap().gap(px(4.0)).child(press).children(pills))
    }

    /// What the model is made of, and the solid or wire switch.
    pub fn model_facts(&self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let entry = self.viewers.open.get(id)?;
        let (triangles, meshes, wire) = {
            let v = entry.view.read(cx);
            let m = v.model.as_ref()?;
            (m.triangles.len(), m.meshes, v.look.wire)
        };
        let (id, entity) = (id.to_string(), cx.entity());
        Some(h_flex().justify_between().child(small(format!("{} triangles × {} meshes", triangles, meshes))).child(segments("shading", &["Solid", "Wire"], wire as usize, 110.0, move |i, _, cx| {
            entity.update(cx, |this, cx| {
                if let Some(entry) = this.viewers.open.get(&id) {
                    entry.view.update(cx, |v, cx| {
                        v.look.wire = i == 1;
                        v.used = Instant::now();
                        cx.notify();
                    });
                }
                cx.notify();
            })
        })))
    }
}
