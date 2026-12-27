//! Loads GLB, glTF and OBJ, and renders them on the CPU for the model viewer.

use std::{path::Path, sync::{Mutex, atomic::{AtomicUsize, Ordering}}};

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// One base colour per triangle.
    pub colors: Vec<[f32; 3]>,
    /// Where each triangle's corners sit on its picture, and which picture. Empty when nothing has one.
    pub corners: Vec<Option<(usize, [[f32; 2]; 3])>>,
    pub pictures: Vec<Picture>,
    pub meshes: usize,
    pub size: [f32; 3],
    pub clips: Vec<Clip>,
    room: Room,
}

/// One animation as finished vertex positions, so bones, moving parts and morphs all play the same way.
#[derive(Clone, Debug, Default)]
pub struct Clip {
    pub name: String,
    pub fps: f32,
    /// Positions while loading. `pack` turns them into `packed`.
    frames: Vec<Vec<[f32; 3]>>,
    /// Half the size of plain numbers: each is a share of `span`, which is finer than a pixel.
    packed: Vec<Vec<[i16; 3]>>,
    span: f32,
    /// The end meets the start, so it can repeat without a jump.
    pub loops: bool,
    room: Room,
}

impl Clip {
    fn pack(&mut self) {
        self.span = self.frames.iter().flatten().flatten().fold(1e-6f32, |m, v| m.max(v.abs()));
        let share = i16::MAX as f32 / self.span;
        self.packed = std::mem::take(&mut self.frames).into_iter().map(|f| f.into_iter().map(|p| p.map(|v| (v * share).round() as i16)).collect()).collect();
    }

    pub fn seconds(&self) -> f32 {
        self.packed.len() as f32 / self.fps.max(1.0)
    }

    /// The positions at a moment, blended between the two nearest frames.
    pub fn at(&self, seconds: f32) -> Vec<[f32; 3]> {
        let count = self.packed.len();
        let share = self.span / i16::MAX as f32;
        let place = (seconds * self.fps).rem_euclid(count.max(1) as f32);
        let (i, t) = (place as usize % count.max(1), place.fract());
        let next = if i + 1 < count { i + 1 } else if self.loops { 0 } else { i };
        self.packed[i].iter().zip(&self.packed[next]).map(|(a, b)| [0, 1, 2].map(|k| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t) * share)).collect()
    }
}

/// The outline of everything the model does, spun around its upright axis. A view that fits this fits every turn and every frame.
#[derive(Clone, Debug, Default)]
struct Room {
    centre: [f32; 3],
    radius: f32,
    half: f32,
    /// Height and radius of thin slices.
    outline: Vec<[f32; 2]>,
}

impl Room {
    fn around<'a>(sets: impl Iterator<Item = &'a Vec<[f32; 3]>> + Clone) -> Self {
        let (lo, hi) = bounds(sets.clone().flatten());
        let centre = [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0);
        let half = ((hi[1] - lo[1]) / 2.0).max(1e-3);
        const SLICES: usize = 48;
        let mut widest = [-1.0f32; SLICES];
        for p in sets.flatten() {
            let slice = (((p[1] - lo[1]) / (half * 2.0) * SLICES as f32) as usize).min(SLICES - 1);
            widest[slice] = widest[slice].max((p[0] - centre[0]).hypot(p[2] - centre[2]));
        }
        // Both faces of a slice count, so nothing inside it is missed.
        let level = |i: usize| (i as f32 / SLICES as f32 * 2.0 - 1.0) * half;
        let outline = widest.iter().enumerate().filter(|(_, r)| **r >= 0.0).flat_map(|(i, r)| [[level(i), *r], [level(i + 1), *r]]).collect();
        Self { centre, radius: widest.into_iter().fold(1e-3, f32::max), half, outline }
    }

    /// How far a view tilted by `pitch` reaches sideways, up and down, for a camera at `distance`.
    /// A shadow lies on the `ground` as wide as the widest part.
    fn reach(&self, pitch: f32, distance: f32, ground: Option<f32>) -> (f32, f32, f32) {
        let (sp, cp) = pitch.sin_cos();
        let shadow = ground.map(|y| [y - self.centre[1], self.radius]);
        self.outline.iter().chain(shadow.as_ref()).fold((1e-3f32, f32::MIN, f32::MIN), |(wide, up, down), [y, r]| {
            // The nearest point of the slice looks biggest; the far one can only matter where it is off centre.
            let look = |z: f32| distance / (distance - z);
            let (front, back) = (y * sp + r * cp.abs(), y * sp - r * cp.abs());
            let rim = |sign: f32| [(y * cp + sign * r * sp.abs()) * look(front), (y * cp + sign * r * sp.abs()) * look(back)];
            let (top, low) = (rim(1.0), rim(-1.0));
            (wide.max(r * look(front)), up.max(top[0].max(top[1])), down.max(-low[0].min(low[1])))
        })
    }
}

fn bounds<'a>(points: impl Iterator<Item = &'a [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    points.fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| ([0, 1, 2].map(|i| lo[i].min(p[i])), [0, 1, 2].map(|i| hi[i].max(p[i]))))
}

/// A colour texture.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 3]>,
}

impl Picture {
    fn new(data: &gltf::image::Data) -> Option<Self> {
        use gltf::image::Format;
        let step = match data.format {
            Format::R8G8B8 => 3,
            Format::R8G8B8A8 => 4,
            Format::R8 => 1,
            _ => return None,
        };
        let pixels = data.pixels.chunks_exact(step).map(|p| if step == 1 { [p[0]; 3] } else { [p[0], p[1], p[2]] }).collect();
        Some(Self { width: data.width as usize, height: data.height as usize, pixels })
    }

    fn at(&self, u: f32, v: f32) -> [u8; 3] {
        let wrap = |t: f32, n: usize| (((t - t.floor()) * n as f32) as usize).min(n.saturating_sub(1));
        self.pixels.get(wrap(v, self.height) * self.width + wrap(u, self.width)).copied().unwrap_or([255; 3])
    }
}

/// Animations are kept as positions, so their total is limited.
const MAX_POINTS: usize = 12_000_000;
const MAX_FRAMES: usize = 600;
const MAX_TRIANGLES: usize = 500_000;

impl Model {
    /// Centres the model and scales its largest side to 2 for viewing.
    fn finish(mut self) -> Result<Self, String> {
        if self.triangles.is_empty() {
            return Err("This file has no triangles".into());
        }
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(format!("{} triangles is over the viewer's limit of {MAX_TRIANGLES}", self.triangles.len()));
        }
        let count = self.positions.len() as u32;
        if self.triangles.iter().flatten().any(|i| *i >= count) || self.positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err("This file contains invalid geometry".into());
        }
        self.clips.retain(|c| c.frames.len() > 1 && c.frames.iter().all(|f| f.len() == count as usize && f.iter().flatten().all(|v| v.is_finite())));
        let (lo, hi) = bounds(self.positions.iter());
        self.size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        let scale = 2.0 / self.size.iter().fold(1e-6f32, |a, b| a.max(*b));
        for p in self.positions.iter_mut().chain(self.clips.iter_mut().flat_map(|c| c.frames.iter_mut().flatten())) {
            for i in 0..3 {
                p[i] = (p[i] - (lo[i] + hi[i]) / 2.0) * scale;
            }
        }
        self.room = Room::around(std::iter::once(&self.positions));
        for c in &mut self.clips {
            c.room = Room::around(std::iter::once(&self.positions).chain(&c.frames));
            let (first, last) = (&c.frames[0], &c.frames[c.frames.len() - 1]);
            c.loops = first.iter().zip(last).all(|(a, b)| (0..3).all(|i| (a[i] - b[i]).abs() < 0.03));
            // The same pose twice in a row would look like a stutter.
            if c.loops && c.frames.len() > 2 {
                c.frames.pop();
            }
            c.pack();
        }
        Ok(self)
    }
}

pub fn load(path: &Path) -> Result<Model, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if ext == "obj" { obj(&crate::files::text(path)?.0) } else { gltf_file(path) }
}

fn obj(text: &str) -> Result<Model, String> {
    let mut m = Model { meshes: 1, ..Default::default() };
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => {
                let v: Vec<f32> = words.take(3).filter_map(|w| w.parse().ok()).collect();
                m.positions.push(v.try_into().map_err(|_| format!("Bad vertex: {line}"))?);
            }
            Some("f") => {
                let count = m.positions.len() as i64;
                let index = |w: &str| {
                    let i: i64 = w.split('/').next()?.parse().ok()?;
                    u32::try_from(if i < 0 { count + i } else { i - 1 }).ok()
                };
                let face: Vec<u32> = words.map(index).collect::<Option<_>>().ok_or_else(|| format!("Bad face: {line}"))?;
                for i in 1..face.len().saturating_sub(1) {
                    m.triangles.push([face[0], face[i], face[i + 1]]);
                    m.colors.push([0.72, 0.74, 0.80]);
                }
            }
            _ => {}
        }
    }
    m.finish()
}

type Matrix = [[f32; 4]; 4];
const IDENTITY: Matrix = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];

fn times(a: &Matrix, b: &Matrix) -> Matrix {
    [0, 1, 2, 3].map(|c| [0, 1, 2, 3].map(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

fn moved(m: &Matrix, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

/// Vertices that follow one node, or the bones of a skin.
struct Part {
    node: usize,
    points: Vec<[f32; 3]>,
    skin: Option<(usize, Vec<([u16; 4], [f32; 4])>)>,
}

struct Skin {
    joints: Vec<usize>,
    inverse: Vec<Matrix>,
}

enum Values {
    Move(Vec<[f32; 3]>),
    Turn(Vec<[f32; 4]>),
    Scale(Vec<[f32; 3]>),
}

struct Channel {
    node: usize,
    times: Vec<f32>,
    step: bool,
    values: Values,
}

/// Where every vertex is, given each node's own transform.
fn pose(document: &gltf::Document, parts: &[Part], skins: &[Skin], locals: &[Matrix]) -> Vec<[f32; 3]> {
    let mut world = vec![IDENTITY; locals.len()];
    let mut stack: Vec<(gltf::Node, Matrix)> = document.scenes().flat_map(|s| s.nodes().map(|n| (n, IDENTITY)).collect::<Vec<_>>()).collect();
    while let Some((node, parent)) = stack.pop() {
        let here = times(&parent, &locals[node.index()]);
        world[node.index()] = here;
        stack.extend(node.children().map(|c| (c, here)));
    }
    let mut out = vec![];
    for part in parts {
        match &part.skin {
            Some((skin, bound)) => {
                let bones: Vec<Matrix> = skins[*skin].joints.iter().zip(&skins[*skin].inverse).map(|(j, inverse)| times(&world[*j], inverse)).collect();
                out.extend(part.points.iter().zip(bound).map(|(p, (joints, weights))| {
                    let total = weights.iter().sum::<f32>().max(1e-6);
                    let mut at = [0.0; 3];
                    for (j, w) in joints.iter().zip(weights).filter(|(_, w)| **w > 0.0) {
                        let q = bones.get(*j as usize).map_or(*p, |m| moved(m, *p));
                        (0..3).for_each(|i| at[i] += q[i] * w / total);
                    }
                    at
                }));
            }
            None => out.extend(part.points.iter().map(|p| moved(&world[part.node], *p))),
        }
    }
    out
}

fn mix<const N: usize>(list: &[[f32; N]], i: usize, t: f32, turn: bool) -> Option<[f32; N]> {
    let (a, b) = (list.get(i)?, list.get(i + 1).or(list.get(i))?);
    // The shorter way round.
    let sign = if turn && a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    let mut out = [0.0; N];
    (0..N).for_each(|k| out[k] = a[k] + (b[k] * sign - a[k]) * t);
    if turn {
        let length = out.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        out.iter_mut().for_each(|v| *v /= length);
    }
    Some(out)
}

fn gltf_file(path: &Path) -> Result<Model, String> {
    let (document, buffers, images) = gltf::import(path).map_err(|e| format!("This model could not be read: {e}"))?;
    let mut m = Model { pictures: images.iter().map(|i| Picture::new(i).unwrap_or_default()).collect(), ..Default::default() };
    let scene = document.default_scene().or_else(|| document.scenes().next()).ok_or("This file has no scene")?;
    let bytes = |b: gltf::Buffer| buffers.get(b.index()).map(|d| d.0.as_slice());
    let skins: Vec<Skin> = document.skins().map(|s| {
        let joints: Vec<usize> = s.joints().map(|j| j.index()).collect();
        let mut inverse: Vec<Matrix> = s.reader(bytes).read_inverse_bind_matrices().map(|i| i.collect()).unwrap_or_default();
        inverse.resize(joints.len(), IDENTITY);
        Skin { joints, inverse }
    }).collect();
    let mut parts: Vec<Part> = vec![];
    let mut count = 0u32;
    let mut stack: Vec<gltf::Node> = scene.nodes().collect();
    while let Some(node) = stack.pop() {
        for primitive in node.mesh().into_iter().flat_map(|m| m.primitives().collect::<Vec<_>>()) {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = primitive.reader(bytes);
            let Some(points) = reader.read_positions().map(|p| p.collect::<Vec<_>>()) else { continue };
            let start = count;
            count += points.len() as u32;
            let color = primitive.material().pbr_metallic_roughness().base_color_factor();
            let texture = primitive.material().pbr_metallic_roughness().base_color_texture().map(|t| (t.texture().source().index(), t.tex_coord()));
            let places: Option<(usize, Vec<[f32; 2]>)> = texture.and_then(|(i, set)| Some((i, reader.read_tex_coords(set)?.into_f32().collect())));
            let indices: Vec<u32> = match reader.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..points.len() as u32).collect(),
            };
            for t in indices.chunks_exact(3) {
                m.triangles.push([t[0], t[1], t[2]].map(|i| start.saturating_add(i)));
                m.colors.push([color[0], color[1], color[2]]);
                m.corners.push(places.as_ref().and_then(|(i, uv)| Some((*i, [*uv.get(t[0] as usize)?, *uv.get(t[1] as usize)?, *uv.get(t[2] as usize)?]))));
            }
            let skin = node.skin().and_then(|s| {
                let bound: Vec<_> = reader.read_joints(0)?.into_u16().zip(reader.read_weights(0)?.into_f32()).collect();
                (bound.len() == points.len()).then_some((s.index(), bound))
            });
            parts.push(Part { node: node.index(), points, skin });
            m.meshes += 1;
        }
        stack.extend(node.children());
    }
    let rest: Vec<Matrix> = document.nodes().map(|n| n.transform().matrix()).collect();
    m.positions = pose(&document, &parts, &skins, &rest);

    let mut left = MAX_POINTS;
    for (n, animation) in document.animations().enumerate() {
        let channels: Vec<Channel> = animation.channels().filter_map(|c| {
            use gltf::animation::{Interpolation, util::ReadOutputs};
            let reader = c.reader(bytes);
            let kind = c.sampler().interpolation();
            // A cubic key is three values; the middle one is the pose itself.
            let (skip, every) = if kind == Interpolation::CubicSpline { (1, 3) } else { (0, 1) };
            let values = match reader.read_outputs()? {
                ReadOutputs::Translations(v) => Values::Move(v.skip(skip).step_by(every).collect()),
                ReadOutputs::Rotations(v) => Values::Turn(v.into_f32().skip(skip).step_by(every).collect()),
                ReadOutputs::Scales(v) => Values::Scale(v.skip(skip).step_by(every).collect()),
                ReadOutputs::MorphTargetWeights(_) => return None,
            };
            Some(Channel { node: c.target().node().index(), times: reader.read_inputs()?.collect(), step: kind == Interpolation::Step, values })
        }).collect();
        let length = channels.iter().filter_map(|c| c.times.last()).fold(0.0f32, |a, b| a.max(*b));
        const FPS: f32 = 30.0;
        let frames = ((length * FPS).round() as usize + 1).min(MAX_FRAMES);
        if frames < 2 || frames * m.positions.len() > left {
            continue;
        }
        left -= frames * m.positions.len();
        let frames = (0..frames).map(|f| {
            let now = f as f32 / FPS;
            let mut moves: Vec<_> = document.nodes().map(|n| n.transform().decomposed()).collect();
            let mut locals = rest.clone();
            for c in &channels {
                let i = c.times.partition_point(|t| *t <= now).saturating_sub(1);
                let t = match (c.times.get(i), c.times.get(i + 1)) {
                    (Some(a), Some(b)) if !c.step && b > a => ((now - a) / (b - a)).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                let own = &mut moves[c.node];
                match &c.values {
                    Values::Move(v) => own.0 = mix(v, i, t, false).unwrap_or(own.0),
                    Values::Turn(v) => own.1 = mix(v, i, t, true).unwrap_or(own.1),
                    Values::Scale(v) => own.2 = mix(v, i, t, false).unwrap_or(own.2),
                }
                locals[c.node] = gltf::scene::Transform::Decomposed { translation: own.0, rotation: own.1, scale: own.2 }.matrix();
            }
            pose(&document, &parts, &skins, &locals)
        }).collect();
        m.clips.push(Clip { name: animation.name().map_or_else(|| format!("Clip {}", n + 1), String::from), fps: FPS, frames, ..Default::default() });
    }
    m.finish()
}

/// Loads a model with the animations RoVora recorded next to it: a length, a JSON header, then plain numbers.
pub fn load_moving(file: &Path, motion: &Path) -> Result<Model, String> {
    let still = load(file)?;
    if !motion.is_file() {
        return Ok(still);
    }
    let data = std::fs::read(motion).map_err(|e| format!("The animation could not be read: {e}"))?;
    let bad = || "The animation file is damaged".to_string();
    let head = u32::from_le_bytes(data.get(..4).ok_or_else(bad)?.try_into().map_err(|_| bad())?) as usize;
    let about: serde_json::Value = serde_json::from_slice(data.get(4..head.saturating_add(4)).ok_or_else(bad)?).map_err(|_| bad())?;
    let mut words = data[4 + head..].chunks_exact(4).map(|w| [w[0], w[1], w[2], w[3]]);
    let number = |v: &serde_json::Value| v.as_u64().map(|n| n as usize);
    let (points, triangles) = (number(&about["points"]).ok_or_else(bad)?, number(&about["triangles"]).ok_or_else(bad)?);
    if points > data.len() || triangles > data.len() {
        return Err(bad());
    }
    let mut m = Model { pictures: still.pictures, meshes: still.meshes, colors: vec![[1.0; 3]; triangles], ..Default::default() };
    for _ in 0..triangles {
        let mut corner = || words.next().map(u32::from_le_bytes).ok_or_else(bad);
        m.triangles.push([corner()?, corner()?, corner()?]);
    }
    let mut numbers = words.map(f32::from_le_bytes);
    let mut three = || Some([numbers.next()?, numbers.next()?, numbers.next()?]);
    for _ in 0..triangles {
        let (a, b) = (three().ok_or_else(bad)?, three().ok_or_else(bad)?);
        m.corners.push(Some((0, [[a[0], a[1]], [a[2], b[0]], [b[1], b[2]]])));
    }
    let mut set = || (0..points).map(|_| three().ok_or_else(bad)).collect::<Result<Vec<_>, _>>();
    m.positions = set()?;
    for c in about["clips"].as_array().into_iter().flatten() {
        let frames = (0..number(&c["frames"]).unwrap_or(0).min(MAX_FRAMES)).map(|_| set()).collect::<Result<Vec<_>, _>>()?;
        m.clips.push(Clip { name: c["name"].as_str().unwrap_or("Clip").into(), fps: c["fps"].as_f64().unwrap_or(30.0) as f32, frames, ..Default::default() });
    }
    m.finish()
}

/// How to look at a model. Angles are radians; `zoom` 1.0 fits it with a small margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub wire: bool,
    pub shadow: bool,
    /// Which clip, and how many seconds in.
    pub clip: Option<(usize, f32)>,
}

impl Default for Look {
    fn default() -> Self {
        Self { yaw: 0.6, pitch: 0.3, zoom: 1.0, wire: false, shadow: false, clip: None }
    }
}

/// A value that changes evenly across the picture: at the origin, per pixel right, per pixel down.
#[derive(Clone, Copy)]
struct Slope(f32, f32, f32);

impl Slope {
    fn at(self, x: f32, y: f32) -> f32 {
        self.0 + self.1 * x + self.2 * y
    }
}

struct Face<'a> {
    top: f32,
    bottom: f32,
    edges: [Slope; 3],
    /// One over the distance, which stays even across a flat face.
    near: Slope,
    skin: Option<(&'a Picture, Slope, Slope)>,
    gain: [f32; 3],
    shadow: bool,
}

fn face(t: [[f32; 3]; 3], skin: Option<(&Picture, [[f32; 2]; 3])>, gain: [f32; 3], shadow: bool) -> Option<Face<'_>> {
    let [a, b, c] = t;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-6 || !area.is_finite() {
        return None;
    }
    let edge = |p: [f32; 3], q: [f32; 3]| Slope((p[0] * q[1] - p[1] * q[0]) / area, (p[1] - q[1]) / area, (q[0] - p[0]) / area);
    let edges = [edge(b, c), edge(c, a), edge(a, b)];
    let blend = |v: [f32; 3]| {
        let sum = |f: fn(&Slope) -> f32| edges.iter().zip(v).map(|(e, v)| f(e) * v).sum();
        Slope(sum(|e| e.0), sum(|e| e.1), sum(|e| e.2))
    };
    let skin = skin.map(|(p, uv)| (p, blend([0, 1, 2].map(|i| uv[i][0] * t[i][2])), blend([0, 1, 2].map(|i| uv[i][1] * t[i][2]))));
    Some(Face { top: a[1].min(b[1]).min(c[1]), bottom: a[1].max(b[1]).max(c[1]), edges, near: blend([a[2], b[2], c[2]]), skin, gain, shadow })
}

/// Draws to straight-alpha RGBA, on several threads.
pub fn draw(model: &Model, look: &Look, width: usize, height: usize) -> Vec<u8> {
    let clip = look.clip.and_then(|(i, t)| Some((model.clips.get(i)?, t)));
    let posed = clip.map(|(c, t)| c.at(t));
    let points = posed.as_ref().unwrap_or(&model.positions);
    let room = clip.map_or(&model.room, |(c, _)| &c.room);
    if width == 0 || height == 0 || points.is_empty() {
        return vec![0; width * height * 4];
    }
    // Twice the size, then averaged, for smooth edges.
    let fine = if width * height <= 1_600_000 { 2 } else { 1 };
    let (w, h) = (width * fine, height * fine);
    let ((sy, cy), (sp, cp)) = (look.yaw.sin_cos(), look.pitch.sin_cos());
    let distance = 4.0 * room.radius.hypot(room.half);
    let ground = model.room.centre[1] - model.room.half;
    let shadow = look.shadow && look.pitch > 0.03 && model.triangles.len() <= 100_000;
    let (wide, up, down) = room.reach(look.pitch, distance, shadow.then_some(ground));
    let scale = (w as f32 / (2.0 * wide)).min(h as f32 / (up + down)) * 0.92 * look.zoom;
    let middle = h as f32 / 2.0 + (up - down) / 2.0 * scale;
    let place = |p: &[f32; 3]| {
        let [x, y, z] = [0, 1, 2].map(|i| p[i] - room.centre[i]);
        let (x, z) = (x * cy + z * sy, z * cy - x * sy);
        let v = [x, y * cp - z * sp, y * sp + z * cp];
        let near = 1.0 / (distance - v[2]).max(distance * 0.02);
        let k = distance * near * scale;
        (v, [w as f32 / 2.0 + v[0] * k, middle - v[1] * k, near])
    };
    let seen: Vec<_> = points.iter().map(place).collect();
    let mut faces: Vec<Face> = Vec::with_capacity(model.triangles.len());
    if shadow {
        let flat: Vec<_> = points.iter().map(|p| place(&[p[0], ground, p[2]]).1).collect();
        faces.extend(model.triangles.iter().filter_map(|t| face(t.map(|i| flat[i as usize]), None, [0.0; 3], true)));
    }
    for (i, (triangle, color)) in model.triangles.iter().zip(&model.colors).enumerate() {
        let [p, q, r] = triangle.map(|i| seen[i as usize].0);
        let (u, v) = ([q[0] - p[0], q[1] - p[1], q[2] - p[2]], [r[0] - p[0], r[1] - p[1], r[2] - p[2]]);
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-9);
        // Two-sided shading: many game meshes rely on it.
        let facing = if n[2] < 0.0 { -1.0 } else { 1.0 };
        let key = ((n[0] * -0.45 + n[1] * 0.65 + n[2] * 0.62) / length * facing).max(0.0);
        let light = 0.42 + 0.72 * key;
        let gain = color.map(|c| (c.clamp(0.0, 1.0) * light).powf(1.0 / 2.2));
        let skin = model.corners.get(i).and_then(|c| c.as_ref()).and_then(|(i, uv)| Some((model.pictures.get(*i).filter(|p| !p.pixels.is_empty())?, *uv)));
        faces.extend(face(triangle.map(|i| seen[i as usize].1), skin, gain, false));
    }

    let mut out = vec![0u8; width * height * 4];
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(1, 8);
    let rows = height.div_ceil(threads * 3);
    let strips: Vec<_> = out.chunks_mut(rows * width * 4).map(Mutex::new).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(strip) = strips.get(i) else { break };
            if let Ok(mut strip) = strip.lock() {
                fill(&faces, look.wire, w, i * rows * fine, fine, &mut strip);
            }
        }
    };
    std::thread::scope(|s| {
        (1..threads).for_each(|_| { s.spawn(work); });
        work();
    });
    drop(strips);
    out
}

/// Draws the rows of one strip, starting at fine row `first`.
fn fill(faces: &[Face], wire: bool, w: usize, first: usize, fine: usize, strip: &mut [u8]) {
    let width = w / fine;
    let h = strip.len() / (width * 4) * fine;
    let mut near = vec![0.0f32; w * h];
    let mut pixels = vec![[0u8; 4]; w * h];
    for f in faces {
        let from = (f.top.floor().max(first as f32)) as usize;
        let to = (f.bottom.ceil().max(0.0) as usize).min(first + h);
        for y in from..to {
            let py = y as f32 + 0.5;
            // The part of this row that is inside all three edges.
            let (mut lo, mut hi) = (0.0f32, w as f32);
            for e in &f.edges {
                let v = e.at(0.5, py);
                if e.1 > 0.0 {
                    lo = lo.max((-v / e.1).ceil());
                } else if e.1 < 0.0 {
                    hi = hi.min((-v / e.1).floor() + 1.0);
                } else if v < 0.0 {
                    hi = 0.0;
                }
            }
            if lo >= hi {
                continue;
            }
            let row = (y - first) * w;
            for x in lo as usize..(hi as usize).min(w) {
                let px = x as f32 + 0.5;
                if f.shadow {
                    pixels[row + x] = [0, 0, 0, 120];
                    continue;
                }
                let n = f.near.at(px, py);
                if n <= near[row + x] {
                    continue;
                }
                near[row + x] = n;
                let base = match &f.skin {
                    Some((picture, u, v)) => picture.at(u.at(px, py) / n, v.at(px, py) / n),
                    None => [255; 3],
                };
                let [r, g, b] = [0, 1, 2].map(|i| (base[i] as f32 * f.gain[i]).min(255.0) as u8);
                pixels[row + x] = if wire && f.edges.iter().any(|e| e.at(px, py) < 0.03) { [120, 200, 255, 255] } else { [r, g, b, 255] };
            }
        }
    }
    for (i, out) in strip.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % width * fine, i / width * fine);
        let (mut sum, mut alpha) = ([0u32; 3], 0u32);
        for p in (0..fine).flat_map(|dy| &pixels[(y + dy) * w + x..][..fine]) {
            (0..3).for_each(|k| sum[k] += p[k] as u32 * p[3] as u32);
            alpha += p[3] as u32;
        }
        if alpha > 0 {
            out.copy_from_slice(&[(sum[0] / alpha) as u8, (sum[1] / alpha) as u8, (sum[2] / alpha) as u8, (alpha / (fine * fine) as u32) as u8]);
        }
    }
}

/// A PNG of the model.
pub fn picture(model: &Model, width: u32, height: u32, yaw: f32, pitch: f32) -> Result<Vec<u8>, String> {
    let pixels = draw(model, &Look { yaw, pitch, ..Default::default() }, width as usize, height as usize);
    crate::encode(&image::RgbaImage::from_raw(width, height, pixels).ok_or("The model could not be drawn")?)
}

/// Moments of one clip side by side, so an agent can see the movement.
pub fn moments(model: &Model, clip: usize, count: u32, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let length = model.clips.get(clip).ok_or("There is no such clip")?.seconds();
    let mut sheet = image::RgbaImage::new(width * count, height);
    for i in 0..count {
        let look = Look { shadow: true, clip: Some((clip, length * i as f32 / count as f32)), ..Default::default() };
        let one = image::RgbaImage::from_raw(width, height, draw(model, &look, width as usize, height as usize)).ok_or("The model could not be drawn")?;
        image::imageops::replace(&mut sheet, &one, (i * width) as i64, 0);
    }
    crate::encode(&sheet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_loads_and_renders() {
        let cube = "v -1 -1 -1\nv 1 -1 -1\nv 1 1 -1\nv -1 1 -1\nv -1 -1 1\nv 1 -1 1\nv 1 1 1\nv -1 1 1\nf 1 2 3 4\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";
        let m = obj(cube).unwrap();
        assert_eq!((m.triangles.len(), m.size), (12, [2.0, 2.0, 2.0]));
        let image = draw(&m, &Look::default(), 64, 64);
        let filled = image.chunks(4).filter(|p| p[3] == 255).count();
        assert!((600..3000).contains(&filled), "{filled}");
        assert_eq!(image[3], 0);
    }

    #[test]
    fn nothing_leaves_the_frame() {
        let mut m = obj("v -1 0 -4\nv 1 0 -4\nv 1 9 4\nv -1 0 4\nf 1 2 3\nf 1 3 4\n").unwrap();
        let up = m.positions.iter().map(|p| [p[0], p[1] + 1.5, p[2]]).collect();
        m.clips.push(Clip { name: "Jump".into(), fps: 1.0, frames: vec![m.positions.clone(), up], ..Default::default() });
        m.clips[0].room = Room::around(m.clips[0].frames.iter());
        m.clips[0].pack();
        // Stored positions are rounded, by far less than a pixel.
        assert!((m.clips[0].at(0.5)[0][1] - (m.positions[0][1] + 0.75)).abs() < 1e-4);
        for (w, h) in [(120, 60), (50, 110)] {
            for step in 0..40 {
                let look = Look { yaw: step as f32 * 0.4, pitch: (step as f32 * 0.7).sin() * 1.5, clip: Some((0, step as f32 / 20.0)), shadow: step % 2 == 0, ..Default::default() };
                let image = draw(&m, &look, w, h);
                let filled = |x: usize, y: usize| image[(y * w + x) * 4 + 3] > 0;
                assert!(!(0..w).any(|x| filled(x, 0) || filled(x, h - 1)) && !(0..h).any(|y| filled(0, y) || filled(w - 1, y)), "{w}x{h} step {step}");
                assert!((0..w * h).any(|i| image[i * 4 + 3] == 255));
            }
        }
    }

    #[test]
    fn bad_geometry_is_rejected() {
        assert!(obj("v 0 0 0\nf 1 2 3\n").is_err());
        assert!(obj("").is_err());
    }
}
