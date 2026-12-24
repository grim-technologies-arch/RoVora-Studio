//! Studio's own explorer icons, in white.
//!
//! They are read from the Roblox Studio installed on this computer. RoVora does not ship them.

use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::*;
use smallvec::smallvec;

use super::theme::*;

#[derive(Clone)]
pub struct ClassIcons {
    folder: Option<PathBuf>,
    made: Rc<RefCell<BTreeMap<String, Option<Arc<RenderImage>>>>>,
}

impl Default for ClassIcons {
    fn default() -> Self {
        Self { folder: folder(), made: Rc::default() }
    }
}

/// The icon folder of the newest installed Studio.
fn folder() -> Option<PathBuf> {
    let versions = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Roblox").join("Versions");
    let icons = |version: PathBuf| version.join("content/studio_svg_textures/Shared/InsertableObjects/Dark/Standard");
    std::fs::read_dir(versions)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("version-") && icons(e.path()).is_dir())
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| icons(e.path()))
}

/// Turns colour into shades of white. A plain silhouette would hide everything drawn inside the shape.
fn whiten(picture: &mut image::RgbaImage) {
    let light = |p: &image::Rgba<u8>| (0.30 * p[0] as f32 + 0.59 * p[1] as f32 + 0.11 * p[2] as f32) / 255.0;
    let (mut low, mut high) = (1.0f32, 0.0f32);
    // Faint edge pixels carry unreliable colour.
    for p in picture.pixels().filter(|p| p[3] > 128) {
        (low, high) = (low.min(light(p)), high.max(light(p)));
    }
    let range = high - low;
    for p in picture.pixels_mut() {
        let shade = if range < 0.08 { 1.0 } else { 0.38 + 0.62 * ((light(p) - low) / range).clamp(0.0, 1.0) };
        *p = image::Rgba([255, 255, 255, (p[3] as f32 * shade) as u8]);
    }
}

impl ClassIcons {
    fn picture(&self, class: &str) -> Option<Arc<RenderImage>> {
        if let Some(made) = self.made.borrow().get(class) {
            return made.clone();
        }
        // The name comes from the open place, so it must be a plain class name before it becomes a path.
        let plain = !class.is_empty() && class.chars().all(|c| c.is_ascii_alphanumeric());
        let made = self.folder.as_ref().filter(|_| plain).and_then(|f| {
            let bytes = std::fs::read(f.join(format!("{class}@3x.png"))).or_else(|_| std::fs::read(f.join(format!("{class}.png")))).ok()?;
            let mut picture = image::load_from_memory(&bytes).ok()?.to_rgba8();
            whiten(&mut picture);
            Some(Arc::new(RenderImage::new(smallvec![image::Frame::new(picture)])))
        });
        self.made.borrow_mut().insert(class.into(), made.clone());
        made
    }

    pub fn show(&self, class: &str, size: f32) -> AnyElement {
        if let Some(picture) = self.picture(class) {
            return img(ImageSource::Render(picture)).size(px(size)).flex_none().into_any_element();
        }
        let ours = match class {
            "Script" | "LocalScript" | "ModuleScript" => "file-code",
            "Folder" => "folder",
            "Model" | "Part" | "MeshPart" | "Workspace" => "cube",
            c if c.ends_with("Gui") || c == "Frame" => "frame-corners",
            _ => "square",
        };
        icon(ours, size - 2.0, text()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ClassIcons, Rc, whiten};

    #[test]
    fn inner_shapes_survive_and_flat_icons_stay_solid() {
        let mut two = image::RgbaImage::from_pixel(2, 1, image::Rgba([20, 60, 200, 255]));
        two.put_pixel(1, 0, image::Rgba([255, 255, 255, 255]));
        whiten(&mut two);
        assert!(two.get_pixel(0, 0)[3] < 110 && two.get_pixel(1, 0)[3] == 255);
        let mut one = image::RgbaImage::from_pixel(2, 1, image::Rgba([20, 60, 200, 255]));
        whiten(&mut one);
        assert_eq!(one.get_pixel(0, 0).0, [255; 4]);
    }

    #[test]
    fn odd_class_names_never_become_paths() {
        let icons = ClassIcons { folder: Some(std::env::temp_dir()), made: Rc::default() };
        assert!(icons.picture("../secret").is_none() && icons.picture("").is_none());
    }
}
