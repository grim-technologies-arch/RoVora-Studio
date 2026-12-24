//! Draws a solved screen the way Roblox does: its fonts, outlines, tiles, slices, tints and rotation.
//!
//! The app, the agent's preview and the command line all use this one renderer.
//! The result is still RoVora's own drawing, never presented as a Studio capture.

mod art;

use std::collections::HashMap;

use rovora_design::{
    Device, Placed, PropValue, fonts,
    layout::{Rect, Stroke as Outline},
};
use rustybuzz::ttf_parser;
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, Point, Shader, SpreadMode,
    Stroke, Transform,
};

pub use art::{Art, neighbours};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Backdrop {
    /// Sky and ground, so a screen is judged against something like a game.
    #[default]
    World,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    pub backdrop: Backdrop,
    /// Marks where Roblox puts its own menu and touch controls.
    pub controls: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self { backdrop: Backdrop::World, controls: true }
    }
}

fn color(rgb: [u8; 3], alpha: f64) -> Color {
    Color::from_rgba8(rgb[0], rgb[1], rgb[2], (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn solid(c: Color) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(c), anti_alias: true, ..Default::default() }
}

/// A rounded rectangle, or `None` when there is nothing to draw.
fn rounded(r: Rect, radius: f64) -> Option<Path> {
    let (x, y, right, bottom) = (r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32);
    if right - x < 0.01 || bottom - y < 0.01 {
        return None;
    }
    let q = (radius as f32).min((right - x) / 2.0).min((bottom - y) / 2.0);
    let mut b = PathBuilder::new();
    if q < 0.05 {
        b.push_rect(tiny_skia::Rect::from_ltrb(x, y, right, bottom)?);
        return b.finish();
    }
    // Distance of a cubic's handles from the corner that makes a quarter circle.
    let k = q * 0.447_715;
    b.move_to(x + q, y);
    b.line_to(right - q, y);
    b.cubic_to(right - k, y, right, y + k, right, y + q);
    b.line_to(right, bottom - q);
    b.cubic_to(right, bottom - k, right - k, bottom, right - q, bottom);
    b.line_to(x + q, bottom);
    b.cubic_to(x + k, bottom, x, bottom - k, x, bottom - q);
    b.line_to(x, y + q);
    b.cubic_to(x, y + k, x + k, y, x + q, y);
    b.close();
    b.finish()
}

fn sample(stops: &[(f64, f64)], at: f64) -> f64 {
    let Some(next) = stops.iter().position(|s| s.0 >= at) else { return stops.last().map_or(0.0, |s| s.1) };
    if next == 0 {
        return stops[0].1;
    }
    let (a, b) = (stops[next - 1], stops[next]);
    a.1 + (b.1 - a.1) * ((at - a.0) / (b.0 - a.0).max(1e-9))
}

/// A UIGradient multiplied into a base colour, in the element's own space.
fn gradient(p: &Placed, base: [u8; 3], alpha: f64) -> Option<Shader<'static>> {
    let (stops, rotation) = p.gradient.as_ref()?;
    let (fade, offset) = &p.fade;
    let mut times: Vec<f64> = stops.iter().map(|s| s.0).chain(fade.iter().map(|s| s.0)).collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    let channel = |at: f64, pick: fn(&(f64, u8, u8, u8)) -> u8| sample(&stops.iter().map(|s| (s.0, pick(s) as f64)).collect::<Vec<_>>(), at);
    let made = times.iter().map(|t| {
        let rgb = [channel(*t, |s| s.1), channel(*t, |s| s.2), channel(*t, |s| s.3)];
        let rgb = [0, 1, 2].map(|i| (rgb[i] * base[i] as f64 / 255.0).round() as u8);
        GradientStop::new(*t as f32, color(rgb, alpha * (1.0 - sample(fade, *t))))
    });
    let (sin, cos) = rotation.to_radians().sin_cos();
    let half = ((p.rect.w * cos).abs() + (p.rect.h * sin).abs()) / 2.0;
    let (cx, cy) = (p.rect.x + p.rect.w * (0.5 + offset[0]), p.rect.y + p.rect.h * (0.5 + offset[1]));
    let at = |d: f64| Point::from_xy((cx + cos * d) as f32, (cy + sin * d) as f32);
    LinearGradient::new(at(-half), at(half), made.collect(), SpreadMode::Pad, Transform::identity())
}

fn fill(p: &Placed, base: [u8; 3], alpha: f64) -> Paint<'static> {
    let shader = gradient(p, base, alpha).unwrap_or(Shader::SolidColor(color(base, alpha)));
    Paint { shader, anti_alias: true, ..Default::default() }
}

fn pen(width: f64, join: &str) -> Stroke {
    let line_join = match join {
        "Bevel" => LineJoin::Bevel,
        "Miter" => LineJoin::Miter,
        _ => LineJoin::Round,
    };
    Stroke { width: width as f32, line_join, line_cap: LineCap::Butt, ..Default::default() }
}

struct Outliner<'a> {
    to: &'a mut PathBuilder,
    x: f32,
    y: f32,
    k: f32,
}

impl ttf_parser::OutlineBuilder for Outliner<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.to.move_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.to.line_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.to.quad_to(self.x + a * self.k, self.y - b * self.k, self.x + x * self.k, self.y - y * self.k);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.to.cubic_to(self.x + a * self.k, self.y - b * self.k, self.x + c * self.k, self.y - d * self.k, self.x + x * self.k, self.y - y * self.k);
    }
    fn close(&mut self) {
        self.to.close();
    }
}

struct Painter<'a> {
    to: Pixmap,
    k: f32,
    art: &'a Art,
    masks: HashMap<[i32; 4], Option<Mask>>,
}

impl Painter<'_> {
    /// Prepares the clip of an element that draws up to `reach` past its box.
    fn clip(&mut self, p: &Placed, reach: f64) -> [i32; 4] {
        let w = p.window;
        let inside = !p.turned() && p.rect.x - reach >= w.x && p.rect.y - reach >= w.y && p.rect.right() + reach <= w.right() && p.rect.bottom() + reach <= w.bottom();
        let whole = w.x <= 0.0 && w.y <= 0.0 && w.right() * self.k as f64 >= self.to.width() as f64 - 1.0 && w.bottom() * self.k as f64 >= self.to.height() as f64 - 1.0;
        if inside || whole {
            return [0; 4];
        }
        let key = [w.x, w.y, w.right(), w.bottom()].map(|v| (v * self.k as f64 * 4.0).round() as i32);
        let (width, height, k) = (self.to.width(), self.to.height(), self.k);
        self.masks.entry(key).or_insert_with(|| {
            let mut mask = Mask::new(width, height)?;
            if let Some(path) = rounded(w, 0.0) {
                mask.fill_path(&path, FillRule::Winding, true, Transform::from_scale(k, k));
            }
            Some(mask)
        });
        key
    }

    fn at(&self, p: &Placed) -> Transform {
        let [a, b, c, d, e, f] = p.turn.map(|v| v as f32);
        Transform::from_row(a, b, c, d, e, f).post_scale(self.k, self.k)
    }

    fn fill(&mut self, path: &Path, paint: &Paint, at: Transform, clip: [i32; 4]) {
        self.to.fill_path(path, paint, FillRule::Winding, at, self.masks.get(&clip).and_then(Option::as_ref));
    }

    fn stroke(&mut self, path: &Path, paint: &Paint, pen: &Stroke, at: Transform, clip: [i32; 4]) {
        self.to.stroke_path(path, paint, pen, at, self.masks.get(&clip).and_then(Option::as_ref));
    }

    fn element(&mut self, p: &Placed) {
        let reach = p.strokes.iter().map(|s| s.width).fold(0.0, f64::max);
        if p.rect.area() <= 0.0 || p.window.area() <= 0.0 {
            return;
        }
        let r = p.rect;
        let outside = r.right() + reach < p.window.x || r.bottom() + reach < p.window.y || r.x - reach > p.window.right() || r.y - reach > p.window.bottom();
        if outside && !p.turned() {
            return;
        }
        let (at, clip) = (self.at(p), self.clip(p, reach));
        let shape = rounded(r, p.corner);
        let alpha = 1.0 - p.number("BackgroundTransparency", 0.0);
        if alpha > 0.002 && let Some(shape) = &shape {
            self.fill(shape, &fill(p, p.color("BackgroundColor3").unwrap_or([163, 162, 165]), alpha), at, clip);
        }
        for s in p.strokes.iter().filter(|s| !s.text && s.width > 0.0 && s.clear < 1.0) {
            let paint = solid(color(s.color, 1.0 - s.clear));
            let half = s.width / 2.0;
            if p.corner > 0.0 && matches!(s.join.as_str(), "Bevel" | "Miter") {
                // Studio squares off the outside of a rounded box with these joins.
                let mut b = PathBuilder::new();
                for (r, corner) in [(Rect::new(r.x - s.width, r.y - s.width, r.w + s.width * 2.0, r.h + s.width * 2.0), 0.0), (r, p.corner)] {
                    rounded(r, corner).into_iter().for_each(|path| b.push_path(&path));
                }
                if let Some(path) = b.finish() {
                    self.to.fill_path(&path, &paint, FillRule::EvenOdd, at, self.masks.get(&clip).and_then(Option::as_ref));
                }
                continue;
            }
            let corner = if p.corner > 0.0 { p.corner + half } else { 0.0 };
            if let Some(path) = rounded(Rect::new(r.x - half, r.y - half, r.w + s.width, r.h + s.width), corner) {
                self.stroke(&path, &paint, &pen(s.width, &s.join), at, clip);
            }
        }
        if !p.string("Image").is_empty() {
            self.image(p, at, clip);
        } else if p.class.starts_with("Image") && alpha <= 0.002 {
            self.stand_in(p, at, clip);
        }
        if p.text.is_some() {
            self.text(p, at, clip);
        }
        if let Some((_, height)) = p.canvas.filter(|c| c.1 > r.h + 1.0) {
            let wide = p.number("ScrollBarThickness", 12.0);
            let bar = Rect::new(r.right() - wide, r.y, wide, r.h * r.h / height);
            if let Some(path) = rounded(bar, wide / 2.0).filter(|_| wide > 0.0) {
                self.fill(&path, &solid(color(p.color("ScrollBarImageColor3").unwrap_or([0; 3]), 1.0)), at, clip);
            }
        }
    }

    /// Marks a picture that cannot be shown here. It is never replaced with other art.
    fn stand_in(&mut self, p: &Placed, at: Transform, clip: [i32; 4]) {
        let side = (p.rect.w.min(p.rect.h) * 0.62).min(120.0);
        let (cx, cy) = (p.rect.x + p.rect.w / 2.0, p.rect.y + p.rect.h / 2.0);
        let r = Rect::new(cx - side / 2.0, cy - side / 2.0, side, side);
        let Some(shape) = rounded(r, side * 0.18) else { return };
        self.fill(&shape, &solid(color([120, 126, 140], 0.28)), at, clip);
        let ink = solid(color([235, 238, 245], 0.75));
        self.stroke(&shape, &ink, &pen((side * 0.035).max(1.0), "Round"), at, clip);
        let mut b = PathBuilder::new();
        let to = |x: f64, y: f64| ((r.x + x * side) as f32, (r.y + y * side) as f32);
        for (i, (x, y)) in [(0.18, 0.74), (0.4, 0.46), (0.56, 0.64), (0.68, 0.52), (0.84, 0.74)].into_iter().enumerate() {
            let (x, y) = to(x, y);
            if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
        }
        if let Some(path) = b.finish() {
            self.stroke(&path, &ink, &pen((side * 0.05).max(1.0), "Round"), at, clip);
        }
    }

    fn image(&mut self, p: &Placed, at: Transform, clip: [i32; 4]) {
        let content = p.string("Image");
        let alpha = 1.0 - p.number("ImageTransparency", 0.0);
        if alpha <= 0.002 {
            return;
        }
        let Some(full) = self.art.picture(content, 0, [255; 3]) else { return self.stand_in(p, at, clip) };
        let (iw, ih) = (full.width() as f64, full.height() as f64);
        let r = p.rect;
        let tint = p.color("ImageColor3").unwrap_or([255; 3]);
        let tile = match p.props.get("TileSize") {
            Some(PropValue::UDim2(t)) => (t[0] * r.w + t[1] * p.scale, t[2] * r.h + t[3] * p.scale),
            _ => (r.w, r.h),
        };
        // Where the whole picture lands, and the part of the element it covers.
        let centred = |k: f64| Rect::new(r.x + (r.w - iw * k) / 2.0, r.y + (r.h - ih * k) / 2.0, iw * k, ih * k);
        let (lands, shape) = match p.item("ScaleType") {
            "Fit" => {
                let lands = centred((r.w / iw).min(r.h / ih));
                (lands, rounded(lands, if p.corner > 0.0 { p.corner } else { 0.0 }))
            }
            "Crop" => (centred((r.w / iw).max(r.h / ih)), rounded(r, p.corner)),
            "Tile" if tile.0 >= 0.5 && tile.1 >= 0.5 => (Rect::new(r.x, r.y, tile.0, tile.1), rounded(r, p.corner)),
            "Slice" => return self.slice(p, (iw, ih), tint, alpha, at, clip),
            _ => (r, rounded(r, p.corner)),
        };
        if let Some(shape) = shape {
            self.pattern(p, &shape, Rect::new(0.0, 0.0, iw, ih), lands, tint, alpha, at, clip);
        }
    }

    /// Fills `shape` with the part `from` of the picture placed on `lands`, repeating beyond it.
    #[allow(clippy::too_many_arguments)]
    fn pattern(&mut self, p: &Placed, shape: &Path, from: Rect, lands: Rect, tint: [u8; 3], alpha: f64, at: Transform, clip: [i32; 4]) {
        let (sx, sy) = (lands.w / from.w, lands.h / from.h);
        let pixelated = p.item("ResampleMode") == "Pixelated";
        let shrink = 1.0 / (sx.max(sy) * self.k as f64).max(1e-6);
        let level = if pixelated { 0 } else { shrink.log2().floor().clamp(0.0, 6.0) as u8 };
        let content = p.string("Image");
        let (Some(full), Some(picture)) = (self.art.picture(content, 0, [255; 3]), self.art.picture(content, level, tint)) else { return };
        let (lx, ly) = (full.width() as f64 / picture.width() as f64, full.height() as f64 / picture.height() as f64);
        let place = Transform::from_row((sx * lx) as f32, 0.0, 0.0, (sy * ly) as f32, (lands.x - from.x * sx) as f32, (lands.y - from.y * sy) as f32);
        let quality = if pixelated { FilterQuality::Nearest } else { FilterQuality::Bilinear };
        let repeat = if p.item("ScaleType") == "Tile" { SpreadMode::Repeat } else { SpreadMode::Pad };
        let shader = Pattern::new(picture.as_ref().as_ref(), repeat, quality, alpha as f32, place);
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        self.to.fill_path(shape, &paint, FillRule::Winding, at, self.masks.get(&clip).and_then(Option::as_ref));
    }

    fn slice(&mut self, p: &Placed, (iw, ih): (f64, f64), tint: [u8; 3], alpha: f64, at: Transform, clip: [i32; 4]) {
        let r = p.rect;
        let c = match p.props.get("SliceCenter") {
            Some(PropValue::Rect(c)) if c[2] > c[0] && c[3] > c[1] => [c[0].min(iw), c[1].min(ih), c[2].min(iw), c[3].min(ih)],
            _ => [iw / 3.0, ih / 3.0, iw * 2.0 / 3.0, ih * 2.0 / 3.0],
        };
        let k = p.number("SliceScale", 1.0) * p.scale;
        // Corners shrink together when the element is smaller than they are.
        let k = k.min(r.w / (c[0] + iw - c[2]).max(1.0)).min(r.h / (c[1] + ih - c[3]).max(1.0));
        let (fx, fy) = ([0.0, c[0], c[2], iw], [0.0, c[1], c[3], ih]);
        let (tx, ty) = ([r.x, r.x + c[0] * k, r.right() - (iw - c[2]) * k, r.right()], [r.y, r.y + c[1] * k, r.bottom() - (ih - c[3]) * k, r.bottom()]);
        for y in 0..3 {
            for x in 0..3 {
                let from = Rect::new(fx[x], fy[y], fx[x + 1] - fx[x], fy[y + 1] - fy[y]);
                let lands = Rect::new(tx[x], ty[y], tx[x + 1] - tx[x], ty[y + 1] - ty[y]);
                if from.area() > 0.0 && let Some(shape) = rounded(lands, 0.0) {
                    self.pattern(p, &shape, from, lands, tint, alpha, at, clip);
                }
            }
        }
    }

    fn text(&mut self, p: &Placed, at: Transform, clip: [i32; 4]) {
        let Some(fit) = &p.text else { return };
        let Some(own) = fonts::get(p.item("Font")) else { return };
        let step = fit.size * p.number("LineHeight", 1.0).max(1.0);
        let tall = step * fit.lines.len() as f64;
        let r = p.rect;
        let top = r.y + match p.item("TextYAlignment") { "Top" => 0.0, "Bottom" => r.h - tall, _ => (r.h - tall) / 2.0 };
        let mut b = PathBuilder::new();
        for (i, line) in fit.lines.iter().enumerate() {
            // A line with characters the font lacks is drawn in one that has more of them.
            let font = if line.chars().all(|c| c == ' ' || own.has(c)) { own } else { fonts::get("SourceSans").unwrap_or(own) };
            let (glyphs, width) = font.run(line, fit.size);
            let x = r.x + match p.item("TextXAlignment") { "Left" => 0.0, "Right" => r.w - width, _ => (r.w - width) / 2.0 };
            let y = top + step * i as f64 + font.baseline * fit.size;
            for (glyph, dx, dy) in glyphs {
                let mut pen = Outliner { to: &mut b, x: (x + dx) as f32, y: (y - dy) as f32, k: font.scale(fit.size) as f32 };
                font.face.outline_glyph(glyph, &mut pen);
            }
        }
        let Some(path) = b.finish() else { return };
        let clear = p.number("TextTransparency", 0.0);
        for Outline { color: c, width, clear, join, .. } in p.strokes.iter().filter(|s| s.text && s.width > 0.0 && s.clear < 1.0) {
            self.stroke(&path, &solid(color(*c, 1.0 - clear)), &pen(width * 2.0, join), at, clip);
        }
        if clear < 1.0 {
            self.fill(&path, &fill(p, p.color("TextColor3").unwrap_or([27, 42, 53]), 1.0 - clear), at, clip);
        }
    }

    fn backdrop(&mut self, device: &Device, scene: Scene) {
        let (w, h) = (device.width, device.height);
        let bands: &[(f64, [u8; 3])] = match scene.backdrop {
            Backdrop::World => &[(0.0, [96, 160, 222]), (0.5, [186, 218, 240]), (0.565, [206, 226, 236]), (0.57, [104, 146, 92]), (1.0, [70, 112, 66])],
            Backdrop::Dark => &[(0.0, [59, 74, 94]), (1.0, [32, 38, 47])],
            Backdrop::Light => &[(0.0, [236, 239, 243]), (1.0, [214, 219, 226])],
        };
        let stops = bands.iter().map(|(t, c)| GradientStop::new(*t as f32, color(*c, 1.0))).collect();
        let (Some(shader), Some(path)) = (LinearGradient::new(Point::from_xy(0.0, 0.0), Point::from_xy(0.0, h as f32), stops, SpreadMode::Pad, Transform::identity()), rounded(Rect::new(0.0, 0.0, w, h), 0.0)) else { return };
        let at = Transform::from_scale(self.k, self.k);
        self.fill(&path, &Paint { shader, anti_alias: false, ..Default::default() }, at, [0; 4]);
        if !scene.controls {
            return;
        }
        let safe = device.safe_area();
        let mut marks = vec![(Rect::new(safe.x + 16.0, 8.0, 44.0, 44.0), 22.0), (Rect::new(safe.x + 68.0, 8.0, 44.0, 44.0), 22.0)];
        if device.touch {
            let bottom = h - device.insets[3];
            marks.push((Rect::new(safe.x + 40.0, bottom - 150.0, 110.0, 110.0), 55.0));
            marks.push((Rect::new(safe.right() - 95.0, bottom - 90.0, 70.0, 70.0), 35.0));
        }
        for (r, corner) in marks {
            if let Some(path) = rounded(r, corner) {
                self.fill(&path, &solid(color([16, 18, 22], 0.3)), at, [0; 4]);
            }
        }
    }
}

/// Draws a solved screen at `scale` device pixels per Roblox pixel.
pub fn paint(placed: &[Placed], device: &Device, scale: f32, art: &Art, scene: Scene) -> Option<Pixmap> {
    let size = |v: f64| ((v as f32 * scale).round() as u32).clamp(1, 8192);
    let to = Pixmap::new(size(device.width), size(device.height))?;
    let mut painter = Painter { to, k: scale, art, masks: HashMap::new() };
    painter.backdrop(device, scene);
    placed.iter().for_each(|p| painter.element(p));
    Some(painter.to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rovora_design::{Node, ScreenSpec, StyleProfile, View, solve};
    use serde_json::json;

    fn draw(node: Node, art: &Art) -> Pixmap {
        let style = StyleProfile::presets().remove(0);
        let root = Node::new("screen", "ScreenGui").set("ScreenInsets", "None").child(node);
        let device = Device { name: "Test".into(), width: 100.0, height: 100.0, insets: [0.0; 4], touch: false };
        let placed = solve(&ScreenSpec::new("screen", "Screen", &style, root), &style, art.assets(), &device, &View::default());
        paint(&placed, &device, 1.0, art, Scene { backdrop: Backdrop::Light, controls: false }).unwrap()
    }
    fn at(p: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let c = p.pixel(x, y).unwrap();
        [c.red(), c.green(), c.blue()]
    }
    /// A 2 by 1 picture, red then blue, under a Roblox number.
    fn art(dir: &std::path::Path) -> Art {
        let mut picture = image::RgbaImage::new(2, 1);
        picture.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        picture.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));
        picture.save(dir.join("12345678.png")).unwrap();
        Art::new(None, dir.into())
    }

    #[test]
    fn tiles_repeat_and_turned_boxes_turn() {
        let dir = tempfile::tempdir().unwrap();
        let art = art(dir.path());
        let tile = Node::new("tile", "ImageLabel")
            .set("Size", json!([1, 0, 1, 0]))
            .set("Image", "rbxassetid://12345678")
            .set("ScaleType", "Tile")
            .set("TileSize", json!([0, 20, 0, 20]))
            .set("ResampleMode", "Pixelated");
        let p = draw(tile, &art);
        for x in [5, 25, 85] {
            assert_eq!(at(&p, x, 50), [255, 0, 0]);
            assert_eq!(at(&p, x + 10, 50), [0, 0, 255]);
        }
        let bar = Node::new("bar", "Frame")
            .set("AnchorPoint", json!([0.5, 0.5]))
            .set("Position", json!([0.5, 0, 0.5, 0]))
            .set("Size", json!([0, 80, 0, 10]))
            .set("BackgroundColor3", "#FF0000")
            .set("Rotation", 90);
        let p = draw(bar, &art);
        assert_eq!(at(&p, 50, 15), [255, 0, 0]);
        assert_ne!(at(&p, 15, 50), [255, 0, 0]);
    }

    #[test]
    fn outlines_sit_outside_and_scrollers_cut_them() {
        let art = Art::default();
        let ink = |id: &str| Node::new(id, "UIStroke").set("Color", "#00FF00").set("Thickness", 6);
        let inner = Node::new("card", "Frame").set("Size", json!([0, 40, 0, 40])).set("BackgroundColor3", "#FF0000").child(ink("ink"));
        let scroller = Node::new("list", "ScrollingFrame").set("Position", json!([0, 20, 0, 20])).set("Size", json!([0, 60, 0, 60])).set("BackgroundTransparency", 1).set("CanvasSize", json!([0, 0, 0, 0])).child(inner);
        let p = draw(scroller, &art);
        assert_eq!(at(&p, 22, 22), [255, 0, 0]);
        assert_eq!(at(&p, 62, 30), [0, 255, 0]);
        assert_ne!(at(&p, 17, 30), [0, 255, 0], "the scroller cuts the outline on its edge");
    }

    #[test]
    fn notes_connect_an_image_to_its_decal() {
        let notes = ["| Rays | 222222222222222 | 111111111111111 | tile 48 |\nother 99999999999".to_string()];
        assert_eq!(neighbours(&notes, 111111111111111), [222222222222222]);
    }
}
