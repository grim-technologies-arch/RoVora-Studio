//! The live 3D view of a model, used in the chat and in Assets.
//!
//! Drawing happens off the interface thread. Each finished picture asks the window for a new frame,
//! and each frame asks for the next picture, so movement keeps the pace of the screen. A view that
//! is scrolled away or stands still asks for nothing.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Instant};

use gpui_kit::{prelude::FluentBuilder as _, *};
use rovora_assets::{Asset, model::{self, Look, Model}};
use smallvec::smallvec;

use super::{Studio, theme::*};

/// Models are large, so only the last few stay loaded.
const KEPT: usize = 6;

struct Viewer {
    /// `None` while it loads, or when it could not be read.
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
    used: Instant,
}

#[derive(Default)]
pub struct Viewers {
    open: BTreeMap<String, Viewer>,
    /// The model under the pressed mouse, and where the mouse last was.
    pub turning: Option<(String, Point<Pixels>)>,
}

impl Viewers {
    pub fn clear(&mut self, cx: &mut App) {
        for id in self.open.keys().cloned().collect::<Vec<_>>() {
            self.forget(&id, cx);
        }
        self.turning = None;
    }

    pub fn forget(&mut self, id: &str, cx: &mut App) {
        if let Some(picture) = self.open.remove(id).and_then(|v| v.picture) {
            cx.drop_image(picture, None);
        }
    }

    pub fn size(&self, id: &str) -> Option<[f32; 3]> {
        Some(self.open.get(id)?.model.as_ref()?.size)
    }
}

/// The clip people want to see first: anything but standing around.
fn first_clip(model: &Model) -> Option<usize> {
    (!model.clips.is_empty()).then(|| model.clips.iter().position(|c| !c.name.to_lowercase().contains("idle")).unwrap_or(0))
}

/// Prints how smooth the live view is, for test builds only.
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

impl Studio {
    fn open_viewer(&mut self, id: &str, file: PathBuf, motion: PathBuf, cx: &mut Context<Self>) {
        if self.viewers.open.len() >= KEPT {
            let oldest = self.viewers.open.iter().filter(|(_, v)| !v.drawing).min_by_key(|(_, v)| v.used).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.viewers.forget(&oldest, cx);
            }
        }
        let started = Instant::now();
        self.viewers.open.insert(id.into(), Viewer { model: None, error: None, look: Look { shadow: true, ..Default::default() }, playing: true, at: 0.0, ticked: None, drawn: None, picture: None, drawing: false, used: started });
        let work = cx.background_executor().spawn(async move { model::load_moving(&file, &motion) });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            let _ = this.update(cx, |this, cx| {
                // The same id may have been reopened meanwhile with a newer file.
                let Some(v) = this.viewers.open.get_mut(&id).filter(|v| v.used >= started && v.model.is_none()) else { return };
                match loaded {
                    Ok(m) => {
                        v.look.clip = first_clip(&m).map(|c| (c, 0.0));
                        v.model = Some(Arc::new(m));
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Called for every window frame that shows the view. Starts the next picture when one is needed.
    fn draw_viewer(&mut self, id: &str, room: Size<Pixels>, sharp: f32, cx: &mut Context<Self>) {
        let Some(v) = self.viewers.open.get_mut(id) else { return };
        let Some(m) = v.model.clone() else { return };
        v.used = Instant::now();
        if v.drawing {
            return;
        }
        let clip = v.look.clip.and_then(|(i, _)| Some((i, m.clips.get(i)?)));
        if let Some((i, clip)) = clip {
            if v.playing {
                // After a pause or a long stall it goes on from where it was.
                v.at += v.ticked.map_or(0.0, |t| t.elapsed().as_secs_f32()).min(0.1);
                v.at %= clip.seconds().max(0.01);
                v.ticked = Some(Instant::now());
            } else {
                v.ticked = None;
            }
            v.look.clip = Some((i, v.at));
        }
        let side = |p: Pixels| ((f32::from(p) * sharp).round() as u32).clamp(1, 2400);
        let want = (v.look, side(room.width), side(room.height));
        if v.drawn == Some(want) {
            return;
        }
        v.drawing = true;
        let model = m.clone();
        let work = cx.background_executor().spawn(async move {
            #[cfg(feature = "driver")]
            let began = Instant::now();
            let (look, w, h) = want;
            let mut pixels = model::draw(&model, &look, w as usize, h as usize);
            // The renderer makes RGBA; the window wants BGRA.
            pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            #[cfg(feature = "driver")]
            pace(began.elapsed());
            image::RgbaImage::from_raw(w, h, pixels).map(|i| Arc::new(RenderImage::new(smallvec![image::Frame::new(i)])))
        });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let picture = work.await;
            let _ = this.update(cx, |this, cx| {
                let old = match this.viewers.open.get_mut(&id).filter(|v| v.model.as_ref().is_some_and(|now| Arc::ptr_eq(now, &m))) {
                    Some(v) => {
                        (v.drawing, v.drawn) = (false, Some(want));
                        std::mem::replace(&mut v.picture, picture)
                    }
                    None => picture,
                };
                if let Some(old) = old {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn turn_model(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((id, last)) = self.viewers.turning.take() else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let d = e.position - last;
        if let Some(v) = self.viewers.open.get_mut(&id) {
            v.look.yaw += f32::from(d.x) * 0.01;
            v.look.pitch = (v.look.pitch + f32::from(d.y) * 0.01).clamp(-1.5, 1.5);
        }
        self.viewers.turning = Some((id, e.position));
        cx.notify();
    }

    /// The view itself. Dragging turns the model. The wheel zooms only where nothing else needs it to scroll.
    pub fn viewer(&self, a: &Asset, height: f32, radius: f32, zoom: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = self.library.as_ref().map(|l| (l.path(a), l.motion(a)));
        let v = self.viewers.open.get(&a.id);
        let (picture, error) = (v.and_then(|v| v.picture.clone()), v.and_then(|v| v.error.clone()));
        // Until the first live picture is there, the saved one fills the same place.
        let saved = self.library.as_ref().and_then(|l| l.picture(a)).filter(|_| picture.is_none() && error.is_none());
        let (id, press, wheel, studio) = (a.id.clone(), a.id.clone(), a.id.clone(), cx.entity());
        let corners = if zoom { Corners::all(px(radius)) } else { Corners { top_left: px(radius), top_right: px(radius), ..Default::default() } };
        let live = canvas(
            move |bounds, window, cx| {
                let shown = window.content_mask().bounds.intersect(&bounds);
                if shown.size.width > px(0.0) && shown.size.height > px(0.0) {
                    let sharp = window.scale_factor();
                    studio.update(cx, |this, cx| {
                        // Only a model that is on screen gets loaded.
                        if let Some((file, motion)) = files.filter(|_| !this.viewers.open.contains_key(&id)) {
                            this.open_viewer(&id, file, motion, cx);
                        }
                        this.draw_viewer(&id, bounds.size, sharp, cx)
                    });
                }
            },
            move |bounds, _, window, _| {
                if let Some(p) = picture {
                    let _ = window.paint_image(bounds, bounds, corners, p, 0, false);
                }
            },
        );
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
            .children(saved.map(|p| img(p).absolute().inset_0().size_full().object_fit(ObjectFit::Contain)))
            .children(error.map(|e| h_flex().absolute().inset_0().justify_center().p(px(16.0)).child(small(e))))
            .child(live.absolute().inset_0().size_full())
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| this.viewers.turning = Some((press.clone(), e.position))))
            .when(zoom, |d| {
                d.on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                    let dy = f32::from(e.delta.pixel_delta(window.line_height()).y);
                    if let Some(v) = this.viewers.open.get_mut(&wheel) {
                        v.look.zoom = (v.look.zoom * (dy * 0.004).exp()).clamp(0.4, 5.0);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
            })
    }

    /// Play or pause, and the clips to choose from. Nothing for a still model.
    pub fn clip_row(&self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let v = self.viewers.open.get(id)?;
        let clips = &v.model.as_ref()?.clips;
        let (chosen, _) = v.look.clip?;
        let playing = v.playing;
        let toggle = id.to_string();
        let pills = clips.iter().enumerate().map(|(i, c)| {
            let (id, on) = (id.to_string(), i == chosen);
            div()
                .id(SharedString::from(format!("clip-{id}-{i}")))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Play {}", c.name)))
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
                .child(c.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(v) = this.viewers.open.get_mut(&id) {
                        (v.look.clip, v.at, v.playing, v.ticked) = (Some((i, 0.0)), 0.0, true, None);
                    }
                    cx.notify();
                }))
        });
        let press = icon_button(SharedString::from(format!("play-{id}")), if playing { "pause" } else { "play" }, if playing { "Pause" } else { "Play" }, false, Box::new(cx.listener(move |this, _, _, cx| {
            if let Some(v) = this.viewers.open.get_mut(&toggle) {
                (v.playing, v.ticked) = (!v.playing, None);
            }
            cx.notify();
        })));
        Some(h_flex().flex_wrap().gap(px(4.0)).child(press).children(pills))
    }

    /// What the model is made of, and the solid or wire switch.
    pub fn model_facts(&self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let v = self.viewers.open.get(id)?;
        let m = v.model.as_ref()?;
        let (id, entity) = (id.to_string(), cx.entity());
        Some(h_flex().justify_between().child(small(format!("{} triangles · {} meshes", m.triangles.len(), m.meshes))).child(segments("shading", &["Solid", "Wire"], v.look.wire as usize, 110.0, move |i, _, cx| {
            entity.update(cx, |this, cx| {
                if let Some(v) = this.viewers.open.get_mut(&id) {
                    v.look.wire = i == 1;
                }
                cx.notify();
            })
        })))
    }
}
