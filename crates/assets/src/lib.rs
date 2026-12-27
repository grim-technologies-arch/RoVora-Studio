//! Local asset library: import, inspection, trimming, atlas slicing, 9-slice and provenance.
//!
//! Nothing here uploads. A Roblox id is recorded when Roblox returned it or a person entered it.

pub mod files;
pub mod model;
pub mod rig;

use std::{collections::BTreeMap, fs, io::Cursor, path::{Path, PathBuf}};

use image::{DynamicImage, GenericImageView, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Frame,
    Icon,
    ItemRender,
    StoreArt,
    Texture,
    Model,
    /// A Roblox `KeyframeSequence` file.
    Animation,
    Audio,
    Video,
    /// A Roblox model file that is not an animation.
    Package,
}

impl Category {
    pub fn is_picture(self) -> bool {
        matches!(self, Self::Frame | Self::Icon | Self::ItemRender | Self::StoreArt | Self::Texture)
    }

    pub fn noun(self) -> &'static str {
        match self {
            Self::Model => "3D model",
            Self::Animation => "Animation",
            Self::Audio => "Sound",
            Self::Video => "Video",
            Self::Package => "Roblox model",
            _ => "Picture",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UploadState {
    #[default]
    Local,
    /// A person entered the id. RoVora has not confirmed it loads.
    IdEntered,
    /// Roblox returned the id for this exact file.
    Uploaded,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub source: String,
    pub creator: String,
    pub usage_rights: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    /// Path inside the library folder.
    pub file: String,
    /// The asset this was derived from, and how.
    pub parent: Option<String>,
    pub recipe: String,
    /// Left, top, right, bottom insets in pixels.
    pub slice: Option<[u32; 4]>,
    pub roblox_id: Option<String>,
    pub upload: UploadState,
    /// Roblox's moderation word at upload time, such as `Approved`.
    #[serde(default)]
    pub moderation: String,
    /// Height a 3D model should have in Studio, in studs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studs: Option<f64>,
    /// Library ids of the animations that belong to a 3D model. They go to Roblox with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<String>,
    /// Seconds since 1970.
    #[serde(default)]
    pub added: u64,
}

/// A file ready to send to Roblox.
pub struct Outgoing {
    pub what: Category,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inspection {
    pub has_alpha: bool,
    /// Share of fully transparent pixels, 0 to 1.
    pub transparent: f32,
    /// Semi-transparent pixels whose hidden colour differs sharply from the art: visible halos.
    pub fringe: f32,
    pub content: [u32; 4],
    pub warnings: Vec<String>,
}

pub struct Library {
    root: PathBuf,
    pub assets: BTreeMap<String, Asset>,
}

const MAX_FILE: u64 = 64 << 20;
const MAX_SIDE: u32 = 8192;

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(40).collect();
    if out.starts_with(|c: char| c.is_ascii_lowercase()) { out } else { format!("asset-{out}").trim_end_matches('-').to_string() }
}

fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("This image could not be read: {e}"))
}

fn encode(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(vec![]);
    image.write_to(&mut out, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// A picture small enough to show an agent.
pub fn preview(file: &Path, side: u32) -> Result<Vec<u8>, String> {
    let image = decode(&files::read(file)?)?;
    encode(&if image.width().max(image.height()) > side { image.thumbnail(side, side) } else { image }.to_rgba8())
}

/// A picture decoded for a box whose longest side is `side`, never larger than the file.
pub fn small(file: &Path, side: u32) -> Result<RgbaImage, String> {
    let mut image = decode(&files::read(file)?)?.into_rgba8();
    let (w, h) = image.dimensions();
    let scale = side as f32 / w.max(h).max(1) as f32;
    if scale >= 1.0 {
        return Ok(image);
    }
    // Clear pixels often hide black, which would show as a dark rim once mixed in.
    image.pixels_mut().for_each(|p| for i in 0..3 { p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8 });
    let mut out = image::imageops::thumbnail(&image, ((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
    out.pixels_mut().filter(|p| p[3] > 0).for_each(|p| for i in 0..3 { p[i] = (p[i] as u16 * 255 / p[3] as u16).min(255) as u8 });
    Ok(out)
}

/// Pictures side by side on a mid grey, so light and dark art both show. Unreadable files leave a gap.
pub fn contact_sheet(files: &[PathBuf], columns: u32, cell: u32) -> Result<Vec<u8>, String> {
    let rows = (files.len() as u32).div_ceil(columns).max(1);
    let mut sheet = RgbaImage::from_pixel(columns * cell, rows * cell, image::Rgba([92, 96, 106, 255]));
    for (i, file) in files.iter().enumerate() {
        let Some(picture) = fs::read(file).ok().and_then(|b| decode(&b).ok()) else { continue };
        let small = picture.thumbnail(cell - 12, cell - 12).to_rgba8();
        let (x, y) = (i as u32 % columns * cell + (cell - small.width()) / 2, i as u32 / columns * cell + (cell - small.height()) / 2);
        image::imageops::overlay(&mut sheet, &small, x.into(), y.into());
    }
    encode(&sheet)
}

impl Library {
    /// Opens the library at `<project>/.rovora/assets`.
    pub fn open(project: &Path) -> Result<Self, String> {
        let root = project.join(".rovora").join("assets");
        let assets = match files::retry(|| fs::read(root.join("manifest.json"))) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("The asset manifest is damaged: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(files::explain(&root.join("manifest.json"), &e)),
        };
        Ok(Self { root, assets })
    }

    /// Reads the manifest again. An agent's tool server may have added something.
    pub fn refresh(&mut self) -> Result<(), String> {
        let project = self.root.ancestors().nth(2).unwrap_or(&self.root).to_path_buf();
        self.assets = Self::open(&project)?.assets;
        Ok(())
    }

    pub fn changed(&self) -> Option<std::time::SystemTime> {
        fs::metadata(self.root.join("manifest.json")).and_then(|m| m.modified()).ok()
    }

    fn save(&self) -> Result<(), String> {
        files::write(&self.root.join("manifest.json"), serde_json::to_string_pretty(&self.assets).map_err(|e| e.to_string())?.as_bytes())
    }

    pub fn path(&self, asset: &Asset) -> PathBuf {
        self.root.join(&asset.file)
    }

    /// Something to show for an asset: the picture itself, or a drawing of a 3D model.
    pub fn picture(&self, asset: &Asset) -> Option<PathBuf> {
        if asset.category.is_picture() {
            return Some(self.path(asset));
        }
        Some(self.root.join("previews").join(format!("{}.png", asset.id))).filter(|p| p.is_file())
    }

    /// The animations recorded for a model.
    pub fn motion(&self, asset: &Asset) -> PathBuf {
        self.root.join("previews").join(format!("{}.motion", asset.id))
    }

    /// Draws a model once, for cards and lists.
    fn draw(&self, id: &str, model: &model::Model) -> Result<(), String> {
        files::write(&self.root.join("previews").join(format!("{id}.png")), &model::picture(model, 1080, 810, 0.6, 0.3)?)
    }

    /// Draws the models that were added before previews existed.
    pub fn draw_missing(&self) {
        for asset in self.assets.values().filter(|a| a.category == Category::Model && self.picture(a).is_none()) {
            if let Ok(model) = model::load(&self.path(asset)) {
                let _ = self.draw(&asset.id, &model);
            }
        }
    }

    /// Adds a model an agent made in Blender. The same model again only updates its height.
    pub fn modelled(&mut self, name: &str, file: &Path, motion: Option<&Path>, rig: Option<&Path>, maker: &str, height: f64) -> Result<Asset, String> {
        let drawn = model::load(file)?;
        let bytes = files::read(file)?;
        let id = self.add(name, Category::Model, &bytes, "glb", (0, 0), &format!("Made by {maker} in Blender from your prompt"), maker, None, "made in Blender")?.id;
        let mut clips = vec![];
        if let Some(rig) = rig {
            for clip in rig::sequences(&files::read(rig)?, name)? {
                clips.push(self.add(&format!("{name} {}", clip.name), Category::Animation, clip.xml.as_bytes(), "rbxmx", (0, 0), &format!("Made by {maker} in Blender from your prompt"), maker, None, &format!("clip: {}", clip.name))?.id);
            }
        }
        let asset = self.assets.get_mut(&id).ok_or("The model was not kept")?;
        (asset.studs, asset.clips) = (Some(height), clips);
        let asset = asset.clone();
        self.save()?;
        self.draw(&id, &drawn)?;
        match motion {
            Some(m) => files::write(&self.motion(&asset), &fs::read(m).map_err(|e| files::explain(m, &e))?)?,
            None => drop(fs::remove_file(self.motion(&asset))),
        }
        Ok(asset)
    }

    fn free_id(&self, name: &str) -> String {
        let base = slug(name);
        (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|id| !self.assets.contains_key(id)).expect("the range is endless")
    }

    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, name: &str, category: Category, bytes: &[u8], ext: &str, size: (u32, u32), rights: &str, source: &str, parent: Option<&Asset>, recipe: &str) -> Result<Asset, String> {
        self.refresh()?;
        let sha256: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        if let Some(same) = self.assets.values().find(|a| a.sha256 == sha256) {
            return Ok(same.clone());
        }
        let id = self.free_id(name);
        let folder = if parent.is_some() { "derived" } else { "original" };
        let file = format!("{folder}/{id}.{ext}");
        files::write(&self.root.join(&file), bytes)?;
        let asset = Asset {
            id: id.clone(), name: name.into(), category, source: source.into(),
            creator: parent.map_or(String::new(), |p| p.creator.clone()), usage_rights: rights.into(), sha256,
            width: size.0, height: size.1, format: ext.into(), file, parent: parent.map(|p| p.id.clone()), recipe: recipe.into(),
            slice: None, roblox_id: None, upload: UploadState::Local, moderation: String::new(), studs: None, clips: vec![],
            added: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        };
        self.assets.insert(id, asset.clone());
        self.save()?;
        Ok(asset)
    }

    /// Copies a file in. The original bytes are kept untouched.
    pub fn import(&mut self, file: &Path, category: Category, rights: &str) -> Result<Asset, String> {
        if rights.trim().is_empty() {
            return Err("Say where this came from and what you may use it for.".into());
        }
        let size = files::retry(|| fs::metadata(file)).map_err(|e| files::explain(file, &e))?.len();
        if size > MAX_FILE {
            return Err(format!("{} MB is over the 64 MB limit", size >> 20));
        }
        let bytes = files::read(file)?;
        let name = file.file_stem().and_then(|s| s.to_str()).unwrap_or("asset").to_string();
        let ext = file.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        let source = file.file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        if matches!(ext.as_str(), "glb" | "gltf" | "obj") {
            let drawn = model::load(file)?;
            let asset = self.add(&name, Category::Model, &bytes, &ext, (0, 0), rights, &source, None, "imported")?;
            self.draw(&asset.id, &drawn)?;
            return Ok(asset);
        }
        if let Some(category) = sort(&ext, &bytes)? {
            return self.add(&name, category, &bytes, &ext, (0, 0), rights, &source, None, "imported");
        }
        let (w, h) = decode(&bytes)?.dimensions();
        self.add(&name, category, &bytes, &ext, (w, h), rights, &source, None, "imported")
    }

    /// Keeps an image an agent generated, with its prompt as the recipe.
    pub fn generated(&mut self, name: &str, bytes: &[u8], maker: &str, prompt: &str) -> Result<Asset, String> {
        if bytes.len() as u64 > MAX_FILE {
            return Err("The generated image is over the 64 MB limit".into());
        }
        let kind = image::guess_format(bytes).map_err(|_| "The generated file is not an image")?;
        let ext = kind.extensions_str().first().copied().unwrap_or("png");
        let size = decode(bytes)?.dimensions();
        let recipe = format!("generated: {}", prompt.chars().take(500).collect::<String>());
        self.add(name, Category::Icon, bytes, ext, size, &format!("Generated by {maker} from your prompt"), maker, None, &recipe)
    }

    /// The file in a form Roblox accepts.
    pub fn outgoing(&self, id: &str) -> Result<Outgoing, String> {
        let asset = self.assets.get(id).ok_or_else(|| format!("{id} is not in the asset library"))?;
        let bytes = files::read(&self.path(asset))?;
        // Uploading something other than what was recorded would break the provenance trail.
        if Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>() != asset.sha256 {
            return Err(format!("{} changed on disk since it was added. Import it again.", asset.name));
        }
        let what = asset.category;
        if !what.is_picture() && what != Category::Model {
            let mime = match asset.format.as_str() {
                "mp3" => "audio/mpeg",
                "ogg" => "audio/ogg",
                "wav" => "audio/wav",
                "flac" => "audio/flac",
                "mp4" => "video/mp4",
                "mov" => "video/mov",
                _ => "model/x-rbxm",
            };
            return Ok(Outgoing { what, mime, bytes });
        }
        if what == Category::Model {
            return if asset.format == "glb" { Ok(Outgoing { what, mime: "model/gltf-binary", bytes }) } else { Err(format!("Roblox needs {} as a .glb file. Export it as glTF Binary and import that.", asset.name)) };
        }
        if asset.width >= 8000 || asset.height >= 8000 {
            return Err(format!("{} is {} x {}. Roblox needs both sides under 8000 pixels.", asset.name, asset.width, asset.height));
        }
        // Sent as PNG so WebP works and nothing hidden in the original file leaves this computer.
        Ok(Outgoing { what, mime: "image/png", bytes: encode(&decode(&bytes)?.to_rgba8())? })
    }

    /// Records the id Roblox returned for an upload.
    pub fn uploaded(&mut self, id: &str, roblox: &str, moderation: &str) -> Result<(), String> {
        self.refresh()?;
        let asset = self.assets.get_mut(id).ok_or("That asset is no longer in the library")?;
        (asset.roblox_id, asset.upload, asset.moderation) = (Some(format!("rbxassetid://{roblox}")), UploadState::Uploaded, moderation.into());
        self.save()
    }

    /// These assets, each 3D model followed by its animations.
    pub fn with_clips(&self, ids: &[String]) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for id in ids {
            let clips = self.assets.get(id).map(|a| a.clips.clone()).unwrap_or_default();
            for id in std::iter::once(id.clone()).chain(clips) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// The animations of a model: their clip name and Roblox id.
    pub fn clips(&self, asset: &Asset) -> Vec<(String, Option<String>)> {
        asset.clips.iter().filter_map(|id| self.assets.get(id)).map(|c| (c.recipe.strip_prefix("clip: ").unwrap_or(&c.name).to_string(), c.roblox_id.clone())).collect()
    }

    pub fn image(&self, id: &str) -> Result<RgbaImage, String> {
        let asset = self.assets.get(id).ok_or("That asset is no longer in the library")?;
        Ok(decode(&files::read(&self.path(asset))?)?.to_rgba8())
    }

    fn derive(&mut self, id: &str, name: &str, image: &RgbaImage, recipe: &str) -> Result<Asset, String> {
        let parent = self.assets.get(id).cloned().ok_or("That asset is no longer in the library")?;
        self.add(name, parent.category, &encode(image)?, "png", image.dimensions(), &parent.usage_rights, &parent.source, Some(&parent), recipe)
    }

    /// Removes fully transparent borders into a new derived asset.
    pub fn trim(&mut self, id: &str) -> Result<Asset, String> {
        let image = self.image(id)?;
        let [x, y, w, h] = inspect(&image).content;
        if w == 0 || h == 0 {
            return Err("This image is completely transparent".into());
        }
        if (w, h) == image.dimensions() {
            return Err("There is no transparent border to trim".into());
        }
        let cut = image::imageops::crop_imm(&image, x, y, w, h).to_image();
        self.derive(id, &format!("{id}-trimmed"), &cut, &format!("trim {x},{y} {w}x{h}"))
    }

    /// Splits a sheet into its separate transparent-bounded pieces.
    pub fn split(&mut self, id: &str) -> Result<Vec<Asset>, String> {
        let image = self.image(id)?;
        let parts = islands(&image, 8);
        if parts.len() < 2 {
            return Err("No separate pieces were found. Pieces need transparent space between them.".into());
        }
        if parts.len() > 256 {
            return Err(format!("{} pieces is more than the limit of 256", parts.len()));
        }
        let cut = |(i, [x, y, w, h]): (usize, &[u32; 4])| {
            let piece = image::imageops::crop_imm(&image, *x, *y, *w, *h).to_image();
            self.derive(id, &format!("{id}-{}", i + 1), &piece, &format!("slice {x},{y} {w}x{h}"))
        };
        parts.iter().enumerate().map(cut).collect()
    }

    pub fn set_slice(&mut self, id: &str, insets: [u32; 4]) -> Result<[u32; 4], String> {
        let asset = self.assets.get_mut(id).ok_or("That asset is no longer in the library")?;
        let center = slice_center(asset.width, asset.height, insets)?;
        asset.slice = Some(insets);
        self.save()?;
        Ok(center)
    }

    /// Records an id the user already owns. RoVora never makes one up.
    pub fn set_roblox_id(&mut self, id: &str, text: &str) -> Result<(), String> {
        self.refresh()?;
        let digits = text.trim().trim_start_matches("rbxassetid://");
        let asset = self.assets.get_mut(id).ok_or("That asset is no longer in the library")?;
        if digits.is_empty() {
            (asset.roblox_id, asset.upload) = (None, UploadState::Local);
        } else if digits.len() >= 5 && digits.len() <= 20 && digits.bytes().all(|b| b.is_ascii_digit()) {
            (asset.roblox_id, asset.upload) = (Some(format!("rbxassetid://{digits}")), UploadState::IdEntered);
        } else {
            return Err("A Roblox asset id is a number, such as 123456789012345".into());
        }
        self.save()
    }

    /// Copies the chosen assets and their manifest entries into a folder.
    pub fn export(&self, ids: &[String], folder: &Path) -> Result<usize, String> {
        files::folder(folder)?;
        let chosen: Vec<&Asset> = ids.iter().filter_map(|id| self.assets.get(id)).collect();
        for asset in &chosen {
            files::copy(&self.path(asset), &folder.join(format!("{}.{}", asset.id, asset.format)))?;
        }
        files::write(&folder.join("manifest.json"), serde_json::to_string_pretty(&chosen).map_err(|e| e.to_string())?.as_bytes())?;
        Ok(chosen.len())
    }
}

/// What a sound, video or Roblox file is. `None` for everything else.
fn sort(ext: &str, bytes: &[u8]) -> Result<Option<Category>, String> {
    let has = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
    let (category, real) = match ext {
        "mp3" => (Category::Audio, bytes.starts_with(b"ID3") || matches!(bytes, [0xFF, b, ..] if b & 0xE0 == 0xE0)),
        "ogg" => (Category::Audio, bytes.starts_with(b"OggS")),
        "wav" => (Category::Audio, bytes.starts_with(b"RIFF")),
        "flac" => (Category::Audio, bytes.starts_with(b"fLaC")),
        "mp4" | "mov" => (Category::Video, bytes.get(4..8).is_some_and(|t| [b"ftyp", b"moov", b"mdat", b"wide", b"free"].iter().any(|k| t == *k))),
        "rbxm" | "rbxmx" => {
            let moves = (has(b"KeyframeSequence") || has(b"CurveAnimation")) && !has(b"MeshPart") && !has(b"Humanoid");
            (if moves { Category::Animation } else { Category::Package }, bytes.starts_with(b"<roblox"))
        }
        _ => return Ok(None),
    };
    if real { Ok(Some(category)) } else { Err(format!("This is not a real .{ext} file")) }
}

/// Roblox's SliceCenter for the given border insets: a Rect of (left, top) to (right, bottom).
pub fn slice_center(width: u32, height: u32, [l, t, r, b]: [u32; 4]) -> Result<[u32; 4], String> {
    if l + r >= width || t + b >= height {
        return Err(format!("The borders leave no centre in a {width}×{height} image"));
    }
    Ok([l, t, width - r, height - b])
}

/// Destination rectangles of the nine parts when drawn at `w`×`h`: (source, destination).
pub fn nine_slice(image: (u32, u32), insets: [u32; 4], scale: f32, w: f32, h: f32) -> Vec<([f32; 4], [f32; 4])> {
    let [l, t, r, b] = insets.map(|v| v as f32);
    let (iw, ih) = (image.0 as f32, image.1 as f32);
    // When the target is smaller than both borders, Roblox shrinks the borders to fit.
    let k = scale.min(w / (l + r).max(1.0)).min(h / (t + b).max(1.0));
    let (sx, sy) = ([0.0, l, iw - r, iw], [0.0, t, ih - b, ih]);
    let (dx, dy) = ([0.0, l * k, w - r * k, w], [0.0, t * k, h - b * k, h]);
    let mut out = Vec::with_capacity(9);
    for row in 0..3 {
        for col in 0..3 {
            out.push((
                [sx[col], sy[row], sx[col + 1] - sx[col], sy[row + 1] - sy[row]],
                [dx[col], dy[row], dx[col + 1] - dx[col], dy[row + 1] - dy[row]],
            ));
        }
    }
    out
}

pub fn inspect(image: &RgbaImage) -> Inspection {
    let (w, h) = image.dimensions();
    let (mut clear, mut soft, mut halo) = (0u64, 0u64, 0u64);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        match p[3] {
            0 => clear += 1,
            a => {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                if a < 250 {
                    soft += 1;
                    let solid = [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)].iter().find_map(|(dx, dy)| {
                        let q = image.get_pixel_checked(x.checked_add_signed(*dx)?, y.checked_add_signed(*dy)?)?;
                        (q[3] >= 250).then_some(q)
                    });
                    let far = |q: &image::Rgba<u8>| (0..3).map(|i| p[i].abs_diff(q[i]) as u32).sum::<u32>() > 240;
                    halo += u64::from(solid.is_some_and(far));
                }
            }
        }
    }
    let total = (w as u64 * h as u64).max(1) as f32;
    let content = if x1 > x0 { [x0, y0, x1 - x0, y1 - y0] } else { [0; 4] };
    let mut out = Inspection {
        has_alpha: clear + soft > 0, transparent: clear as f32 / total, fringe: halo as f32 / soft.max(1) as f32, content, warnings: vec![],
    };
    if w > 1024 || h > 1024 {
        out.warnings.push(format!("{w}×{h} is larger than the 1024 px Roblox shows; it will be scaled down"));
    }
    if out.has_alpha && (content[2] < w || content[3] < h) {
        out.warnings.push("Transparent border can be trimmed".into());
    }
    if out.fringe > 0.25 && soft > 16 {
        out.warnings.push("Edges contain a different background colour and may show a halo".into());
    }
    if !out.has_alpha {
        out.warnings.push("No transparency".into());
    }
    out
}

/// Bounding boxes of connected non-transparent areas, top to bottom then left to right.
fn islands(image: &RgbaImage, min: u32) -> Vec<[u32; 4]> {
    let (w, h) = image.dimensions();
    let mut seen = vec![false; (w * h) as usize];
    let mut out = vec![];
    for start in 0..w * h {
        if seen[start as usize] || image.get_pixel(start % w, start / w)[3] < 8 {
            continue;
        }
        seen[start as usize] = true;
        let mut stack = vec![(start % w, start / w)];
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        while let Some((x, y)) = stack.pop() {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let i = (ny * w + nx) as usize;
                    if !seen[i] && image.get_pixel(nx, ny)[3] >= 8 {
                        seen[i] = true;
                        stack.push((nx, ny));
                    }
                }
            }
        }
        if x1 - x0 >= min && y1 - y0 >= min {
            out.push([x0, y0, x1 - x0, y1 - y0]);
        }
    }
    out.sort_by_key(|r| (r[1] / 32, r[0]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn sheet() -> RgbaImage {
        RgbaImage::from_fn(100, 40, |x, y| {
            let inside = (10..30).contains(&y) && ((10..30).contains(&x) || (60..90).contains(&x));
            if inside { Rgba([200, 40, 40, 255]) } else { Rgba([0, 0, 0, 0]) }
        })
    }

    #[test]
    fn import_trim_split_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("My Sheet!.png");
        sheet().save(&file).unwrap();
        let mut lib = Library::open(dir.path()).unwrap();
        assert!(lib.import(&file, Category::Icon, " ").is_err());
        let a = lib.import(&file, Category::Icon, "Made by me").unwrap();
        assert_eq!(a.id, "my-sheet");
        assert_eq!(lib.import(&file, Category::Icon, "Made by me").unwrap().id, a.id);
        let trimmed = lib.trim(&a.id).unwrap();
        assert_eq!((trimmed.width, trimmed.height, trimmed.parent.as_deref()), (80, 20, Some("my-sheet")));
        let parts = lib.split(&a.id).unwrap();
        assert_eq!(parts.iter().map(|p| p.width).collect::<Vec<_>>(), [20, 30]);
        assert_eq!(Library::open(dir.path()).unwrap().assets, lib.assets);
    }

    #[test]
    fn roblox_ids_are_checked_not_invented() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        sheet().save(&file).unwrap();
        let mut lib = Library::open(dir.path()).unwrap();
        let id = lib.import(&file, Category::Icon, "Mine").unwrap().id;
        assert_eq!(lib.assets[&id].roblox_id, None);
        assert!(lib.set_roblox_id(&id, "abc").is_err());
        lib.set_roblox_id(&id, "rbxassetid://123456789012345").unwrap();
        assert_eq!(lib.assets[&id].upload, UploadState::IdEntered);
    }

    #[test]
    fn nine_slice_math() {
        assert_eq!(slice_center(100, 60, [20, 10, 30, 15]).unwrap(), [20, 10, 70, 45]);
        assert!(slice_center(40, 40, [20, 0, 20, 0]).is_err());
        let parts = nine_slice((100, 60), [20, 10, 30, 15], 1.0, 300.0, 200.0);
        assert_eq!(parts[4].1, [20.0, 10.0, 250.0, 175.0]);
        assert_eq!(parts.iter().map(|p| p.1[2] * p.1[3]).sum::<f32>(), 300.0 * 200.0);
    }

    #[test]
    fn generated_art_is_kept_and_sent_as_a_clean_png() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Library::open(dir.path()).unwrap();
        let mut b = Library::open(dir.path()).unwrap();
        let coin = a.generated("Gold coin", &encode(&sheet()).unwrap(), "Codex", "a gold coin").unwrap();
        assert!(coin.recipe.contains("a gold coin") && coin.usage_rights.contains("Codex"));
        // Two processes share the library, so neither may lose the other's entry.
        let mut other = sheet();
        other.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
        b.generated("Gem", &encode(&other).unwrap(), "Codex", "a gem").unwrap();
        a.uploaded(&coin.id, "123456", "Approved").unwrap();
        let c = Library::open(dir.path()).unwrap();
        assert_eq!(c.assets.len(), 2);
        assert_eq!((c.assets[&coin.id].roblox_id.as_deref(), c.assets[&coin.id].upload), (Some("rbxassetid://123456"), UploadState::Uploaded));
        let out = c.outgoing(&coin.id).unwrap();
        assert!(out.what.is_picture() && out.bytes.starts_with(b"\x89PNG"));
        fs::write(c.path(&c.assets[&coin.id]), b"swapped").unwrap();
        assert!(c.outgoing(&coin.id).err().unwrap().contains("changed on disk"));
        assert!(a.generated("x", b"not an image", "Codex", "").is_err());
    }

    #[test]
    fn damaged_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bad.png");
        fs::write(&file, b"not an image").unwrap();
        assert!(Library::open(dir.path()).unwrap().import(&file, Category::Icon, "Mine").is_err());
    }
}
