//! Pictures of screens. Each is drawn off the window's thread with Roblox's fonts, outlines and tiles, then kept.
//! These are RoVora's own previews, not Studio captures.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use gpui_kit::*;
use rovora_assets::Library;
use rovora_design::{Device, ScreenSpec, View, solve, spec::AssetMap};
use rovora_render::Scene;
use smallvec::smallvec;

use super::{Studio, theme::*};
use crate::flow;

struct Shot {
    stamp: u64,
    picture: Option<Arc<RenderImage>>,
    drawing: bool,
}

#[derive(Default)]
pub struct Stage {
    shots: RefCell<HashMap<String, Shot>>,
    /// Counts arrivals of Roblox pictures, which make older drawings stale.
    arrivals: u64,
    fetching: bool,
    /// Device pixels per window pixel, from the last frame.
    pub sharpness: Cell<f32>,
}

/// What a screen may use when it is compiled: only pictures that are on Roblox have an id.
pub fn assets(library: Option<&Library>) -> AssetMap {
    library.map(|l| l.assets.iter().map(|(id, a)| (id.clone(), a.roblox_id.clone())).collect()).unwrap_or_default()
}

impl Studio {
    /// A drawing `width` window pixels wide. `slot` names the place it is shown; its last drawing stays up until a new one is ready.
    /// The picture rounds its own corners, because a parent always clips to a square.
    #[allow(clippy::too_many_arguments)]
    pub fn shot(&self, slot: String, spec: &ScreenSpec, device: &Device, view: &View, width: f32, radius: f32, scene: Scene, cx: &mut Context<Self>) -> Div {
        let height = width * (device.height / device.width) as f32;
        let sharp = self.stage.sharpness.get().max(1.0);
        // Steps keep a slow zoom from redrawing on every pixel.
        let pixels = ((width * sharp / 8.0).ceil() * 8.0).min(device.width as f32 * 3.0);
        let mut hash = DefaultHasher::new();
        for part in [serde_json::to_string(&(spec, view)), serde_json::to_string(&(&self.style, device))].into_iter().flatten() {
            part.hash(&mut hash);
        }
        for a in self.library.iter().flat_map(|l| l.assets.values()) {
            (&a.id, &a.roblox_id).hash(&mut hash);
        }
        (pixels as u32, self.stage.arrivals, scene.backdrop, scene.controls).hash(&mut hash);
        let stamp = hash.finish();

        let mut shots = self.stage.shots.borrow_mut();
        if shots.len() > 90 && !shots.contains_key(&slot) {
            for (_, old) in shots.extract_if(|_, s| !s.drawing) {
                old.picture.into_iter().for_each(|p| cx.drop_image(p, None));
            }
        }
        let shot = shots.entry(slot.clone()).or_insert(Shot { stamp: 0, picture: None, drawing: false });
        if shot.stamp != stamp && !shot.drawing {
            shot.drawing = true;
            let (spec, style, device, view, art) = (spec.clone(), self.style.clone(), device.clone(), view.clone(), flow::art(self.library.as_ref()));
            let work = cx.background_executor().spawn(async move {
                let placed = solve(&spec, &style, art.assets(), &device, &view);
                let drawn = rovora_render::paint(&placed, &device, pixels / device.width as f32, &art, scene)?;
                let (w, h) = (drawn.width(), drawn.height());
                let mut bytes = drawn.take();
                bytes.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
                image::RgbaImage::from_raw(w, h, bytes).map(|i| Arc::new(RenderImage::new(smallvec![image::Frame::new(i)])))
            });
            cx.spawn(async move |this, cx| {
                let picture = work.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(shot) = this.stage.shots.borrow_mut().get_mut(&slot) {
                        (shot.stamp, shot.drawing) = (stamp, false);
                        if let Some(old) = std::mem::replace(&mut shot.picture, picture) {
                            cx.drop_image(old, None);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let frame = div().flex_none().w(px(width)).h(px(height)).rounded(px(radius)).bg(veil(0.05));
        match &shot.picture {
            Some(p) => frame.child(img(ImageSource::Render(p.clone())).size_full().rounded(px(radius)).object_fit(ObjectFit::Fill)),
            None => frame,
        }
    }

    /// A small picture of a screen with its last panel open.
    pub fn preview(&self, slot: String, spec: &ScreenSpec, width: f32, cx: &mut Context<Self>) -> Div {
        let device = Device::presets().into_iter().find(|d| d.name == "Large phone").unwrap_or_else(|| Device::presets().remove(0));
        let view = View::reachable(spec).into_iter().next_back().unwrap_or_default();
        self.shot(slot, spec, &device, &view, width, 10.0, Scene { controls: false, ..Default::default() }, cx)
    }

    /// Looks up Roblox pictures the project's screens use and this computer does not have yet.
    pub fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.roblox_pictures || self.stage.fetching {
            return;
        }
        let art = flow::art(self.library.as_ref());
        let wanted: std::collections::BTreeSet<u64> = self.screens.iter().chain(&self.drafts).chain(&self.design.open).flat_map(|s| art.wanted(s)).collect();
        if wanted.is_empty() {
            return;
        }
        self.stage.fetching = true;
        let root = self.project.as_ref().map(|p| p.root.clone());
        self.job(
            "Loading Roblox pictures",
            cx,
            move || {
                let notes = rovora_project::skills::notes(root.as_deref(), &rovora_project::packs::home());
                art.fetch(&wanted, |id| rovora_render::neighbours(&notes, id))
            },
            |this, result, _| {
                this.stage.fetching = false;
                // Offline is fine: the stand-ins stay and the next reload tries again.
                if result.is_ok_and(|n| n > 0) {
                    this.stage.arrivals += 1;
                }
            },
        );
    }
}
