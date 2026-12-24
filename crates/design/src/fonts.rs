//! Roblox's own fonts, read from the Studio installed on this computer. They are never shipped.
//!
//! Without Studio a spare font takes over, and without one the layout falls back to an estimate.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

use rustybuzz::{Face, UnicodeBuffer, ttf_parser::GlyphId};

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static SPARE: OnceLock<Font> = OnceLock::new();

pub struct Font {
    pub face: Face<'static>,
    /// Text pixels per font unit at `TextSize` 1. Roblox fits a whole line into `TextSize`.
    unit: f64,
    /// Baseline below the top of a line, as a share of `TextSize`.
    pub baseline: f64,
    /// Line widths by text and size.
    widths: Mutex<HashMap<(String, u32), f64>>,
}

/// Chooses the folder with Studio's font files. Only the first call counts.
pub fn use_folder(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The font used when Studio's cannot be read.
pub fn use_spare(data: &'static [u8]) {
    if let Some(font) = Font::new(data) {
        let _ = SPARE.set(font);
    }
}

/// The font folder of the newest installed Studio.
pub fn installed() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from("/Applications/RobloxStudio.app/Contents/Resources/content/fonts")).filter(|p| p.is_dir());
    }
    let versions = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Roblox").join("Versions");
    let folders = std::fs::read_dir(versions).ok()?.flatten().map(|e| e.path().join("content/fonts"));
    folders.filter(|p| p.join("Montserrat-Black.ttf").is_file()).max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// The file behind each `Enum.Font` item. Gotham is drawn with Montserrat since Roblox replaced it.
fn file(font: &str) -> &'static str {
    match font {
        "BuilderSans" => "BuilderSans-Regular.otf",
        "BuilderSansMedium" => "BuilderSans-Medium.otf",
        "BuilderSansBold" => "BuilderSans-Bold.otf",
        "BuilderSansExtraBold" => "BuilderSans-ExtraBold.otf",
        "Gotham" | "Montserrat" => "Montserrat-Regular.ttf",
        "GothamMedium" | "MontserratMedium" => "Montserrat-Medium.ttf",
        "GothamBold" | "MontserratBold" => "Montserrat-Bold.ttf",
        "GothamBlack" | "MontserratBlack" => "Montserrat-Black.ttf",
        "FredokaOne" => "FredokaOne-Regular.ttf",
        "LuckiestGuy" => "LuckiestGuy-Regular.ttf",
        "Bangers" => "Bangers-Regular.ttf",
        "Nunito" => "Nunito-Regular.ttf",
        "Ubuntu" => "Ubuntu-Regular.ttf",
        "Roboto" => "Roboto-Regular.ttf",
        "RobotoCondensed" => "RobotoCondensed-Regular.ttf",
        "RobotoMono" => "RobotoMono-Regular.ttf",
        "SourceSansSemibold" => "SourceSansPro-Semibold.ttf",
        "SourceSansBold" => "SourceSansPro-Bold.ttf",
        "Oswald" => "Oswald-Regular.ttf",
        "PermanentMarker" => "PermanentMarker-Regular.ttf",
        "TitilliumWeb" => "TitilliumWeb-Regular.ttf",
        "Arcade" => "PressStart2P-Regular.ttf",
        "Cartoon" => "ComicNeue-Angular-Bold.ttf",
        "Creepster" => "Creepster-Regular.ttf",
        "DenkOne" => "DenkOne-Regular.ttf",
        "Kalam" => "Kalam-Regular.ttf",
        "Michroma" => "Michroma-Regular.ttf",
        "PatrickHand" => "PatrickHand-Regular.ttf",
        "Sarpanch" => "Sarpanch-Regular.ttf",
        "Jura" => "Jura-Regular.ttf",
        "JosefinSans" => "JosefinSans-Regular.ttf",
        _ => "SourceSansPro-Regular.ttf",
    }
}

/// The font for an `Enum.Font` item, loaded once and kept.
pub fn get(font: &str) -> Option<&'static Font> {
    static LOADED: Mutex<Option<HashMap<&'static str, Option<&'static Font>>>> = Mutex::new(None);
    let Some(folder) = FOLDER.get() else { return SPARE.get() };
    let name = file(font);
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let found = *loaded.get_or_insert_default().entry(name).or_insert_with(|| {
        let data: &'static [u8] = std::fs::read(folder.join(name)).ok()?.leak();
        Font::new(data).map(|f| &*Box::leak(Box::new(f)))
    });
    found.or_else(|| SPARE.get())
}

impl Font {
    fn new(data: &'static [u8]) -> Option<Self> {
        let face = Face::from_slice(data, 0)?;
        let (up, down) = (face.ascender() as f64, -face.descender() as f64);
        let line = up + down + face.line_gap() as f64;
        Some(Self { unit: 1.0 / line, baseline: up / line, widths: Mutex::default(), face })
    }

    pub fn has(&self, c: char) -> bool {
        self.face.glyph_index(c).is_some()
    }

    /// Pixels per font unit at a text size.
    pub fn scale(&self, size: f64) -> f64 {
        self.unit * size
    }

    /// Each glyph with its left edge and height above the baseline in pixels, and the whole width.
    pub fn run(&self, text: &str, size: f64) -> (Vec<(GlyphId, f64, f64)>, f64) {
        let k = self.scale(size);
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = rustybuzz::shape(&self.face, &[], buffer);
        let mut x = 0.0;
        let glyphs = shaped.glyph_infos().iter().zip(shaped.glyph_positions()).map(|(info, at)| {
            let here = (GlyphId(info.glyph_id as u16), x + at.x_offset as f64 * k, at.y_offset as f64 * k);
            // Studio moves on by whole pixels, rounded up, which widens small text noticeably.
            x += (at.x_advance as f64 * k - 0.01).ceil();
            here
        });
        (glyphs.collect(), x)
    }

    pub fn width(&self, text: &str, size: f64) -> f64 {
        let key = (text.to_string(), (size * 16.0).round() as u32);
        let mut widths = self.widths.lock().unwrap_or_else(|e| e.into_inner());
        if widths.len() > 40_000 {
            widths.clear();
        }
        *widths.entry(key).or_insert_with(|| self.run(text, size).1)
    }
}

#[cfg(test)]
mod tests {
    /// Widths Studio 2026-12 reports for `TextSize` 100.
    const STUDIO: &[(&str, [f64; 4])] = &[
        ("MontserratBlack", [253.0, 595.0, 510.0, 162.0]), ("MontserratBold", [250.0, 577.0, 484.0, 150.0]), ("Montserrat", [247.0, 555.0, 453.0, 134.0]),
        ("FredokaOne", [224.0, 524.0, 447.0, 128.0]), ("LuckiestGuy", [241.0, 633.0, 487.0, 178.0]), ("BuilderSans", [206.0, 478.0, 374.0, 109.0]),
        ("BuilderSansExtraBold", [217.0, 509.0, 417.0, 139.0]), ("SourceSans", [194.0, 444.0, 347.0, 119.0]), ("Roboto", [226.0, 508.0, 432.0, 126.0]),
        ("RobotoMono", [184.0, 551.0, 414.0, 276.0]), ("Bangers", [166.0, 438.0, 325.0, 115.0]), ("Oswald", [140.0, 320.0, 266.0, 94.0]),
        ("Nunito", [206.0, 441.0, 390.0, 103.0]), ("Ubuntu", [231.0, 527.0, 438.0, 133.0]), ("TitilliumWeb", [164.0, 363.0, 304.0, 87.0]),
        ("PermanentMarker", [183.0, 439.0, 364.0, 133.0]),
    ];

    const SMALL: &[(&str, [f64; 7])] = &[
        ("MontserratBold", [57.0, 74.0, 91.0, 109.0, 131.0, 211.0, 349.0]), ("BuilderSans", [47.0, 62.0, 76.0, 90.0, 109.0, 175.0, 289.0]),
        ("FredokaOne", [52.0, 67.0, 83.0, 98.0, 119.0, 192.0, 316.0]), ("SourceSans", [44.0, 57.0, 70.0, 84.0, 101.0, 163.0, 268.0]),
    ];

    /// Needs Studio's font folder in `ROVORA_FONTS`; skipped elsewhere.
    #[test]
    fn widths_match_studio() {
        let Some(folder) = std::env::var_os("ROVORA_FONTS") else { return };
        super::use_folder(folder.into());
        for (name, want) in STUDIO {
            let font = super::get(name).unwrap();
            let got = ["SHOP", "Double Coins", "AVAVAV To", "iiiiii"].map(|t| font.width(t, 100.0).round());
            for (got, want) in got.iter().zip(want) {
                assert!((got - want).abs() <= 6.0, "{name}: {got} here, {want} in Studio");
            }
        }
        for (name, want) in SMALL {
            let font = super::get(name).unwrap();
            let got = [9.0, 12.0, 15.0, 18.0, 22.0, 36.0, 60.0].map(|s| font.width("Double Coins", s));
            println!("{name} {got:?} {want:?}");
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 3.5), "{name}: {got:?} here, {want:?} in Studio");
        }
    }
}
