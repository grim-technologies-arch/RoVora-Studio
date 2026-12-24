//! Where a preview's pictures come from: the project's library, or Roblox's public thumbnails.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use rovora_assets::{Library, files};
use rovora_design::{ScreenSpec, spec::AssetMap};
use tiny_skia::{IntSize, Pixmap};

#[derive(Clone, Debug, Default)]
pub struct Art {
    /// Library pictures by the content id a solved screen names.
    files: BTreeMap<String, PathBuf>,
    drawn: AssetMap,
    /// Thumbnails of Roblox pictures, by number.
    cache: PathBuf,
}

fn number(content: &str) -> Option<u64> {
    content.strip_prefix("rbxassetid://")?.parse().ok()
}

type Memo = Mutex<Option<HashMap<(PathBuf, u8, [u8; 3]), Option<Arc<Pixmap>>>>>;
static MEMO: Memo = Mutex::new(None);

impl Art {
    pub fn new(library: Option<&Library>, cache: PathBuf) -> Self {
        let (mut files, mut drawn) = (BTreeMap::new(), AssetMap::new());
        for a in library.into_iter().flat_map(|l| l.assets.values().map(move |a| (l, a))) {
            let (library, a) = a;
            // Art without a Roblox id gets a stand-in name that only previews understand.
            let key = a.roblox_id.clone().unwrap_or_else(|| format!("local:{}", a.id));
            files.insert(key.clone(), library.path(a));
            drawn.insert(a.id.clone(), Some(key));
        }
        Self { files, drawn, cache }
    }

    /// For drawing only. Never compile with this map: its stand-ins mean nothing to Roblox.
    pub fn assets(&self) -> &AssetMap {
        &self.drawn
    }

    fn cached(&self, id: u64) -> PathBuf {
        self.cache.join(format!("{id}.png"))
    }

    fn path(&self, content: &str) -> Option<PathBuf> {
        self.files.get(content).cloned().or_else(|| Some(self.cached(number(content)?)).filter(|p| p.is_file()))
    }

    /// A picture halved `level` times and tinted. Shrinking first keeps small icons smooth.
    pub fn picture(&self, content: &str, level: u8, tint: [u8; 3]) -> Option<Arc<Pixmap>> {
        let path = self.path(content)?;
        let key = (path, level, tint);
        if let Some(hit) = MEMO.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(&key) {
            return hit.clone();
        }
        let made = if tint != [255; 3] {
            self.picture(content, level, [255; 3]).map(|p| Arc::new(tinted(&p, tint)))
        } else if level > 0 {
            self.picture(content, level - 1, tint).map(|p| Arc::new(halved(&p)))
        } else {
            load(&key.0).map(Arc::new)
        };
        let mut memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        let memo = memo.get_or_insert_default();
        if memo.len() > 400 {
            memo.clear();
        }
        memo.insert(key, made.clone());
        made
    }

    /// Roblox pictures in a screen that have not been looked up yet.
    pub fn wanted(&self, spec: &ScreenSpec) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        spec.root.walk(&mut |node, _| {
            let shown = node.props.iter().chain(node.states.values().flatten()).filter(|(k, _)| *k == "Image");
            out.extend(shown.filter_map(|(_, v)| v.as_str()).filter(|c| !self.files.contains_key(*c)).filter_map(number));
        });
        out.retain(|id| !self.cached(*id).is_file() && !self.refused(*id));
        out
    }

    fn refused(&self, id: u64) -> bool {
        let age = |p: PathBuf| SystemTime::now().duration_since(p.metadata().ok()?.modified().ok()?).ok();
        age(self.cache.join(format!("{id}.none"))).is_some_and(|age| age < Duration::from_secs(6 * 3600))
    }

    /// Downloads thumbnails. `also` offers other ids for the same picture, such as its decal.
    /// Only asset numbers leave this computer. Returns how many pictures arrived.
    pub fn fetch(&self, ids: &BTreeSet<u64>, also: impl Fn(u64) -> Vec<u64>) -> Result<usize, String> {
        if ids.is_empty() {
            return Ok(0);
        }
        files::folder(&self.cache)?;
        let first: Vec<u64> = ids.iter().copied().collect();
        let mut found = rovora_cloud::thumbnails(&first)?;
        let others: BTreeMap<u64, Vec<u64>> = first.iter().filter(|id| !found.contains_key(id)).map(|id| (*id, also(*id))).collect();
        let ask: Vec<u64> = others.values().flatten().copied().collect();
        if !ask.is_empty() {
            let more = rovora_cloud::thumbnails(&ask)?;
            for (id, list) in &others {
                if let Some(bytes) = list.iter().find_map(|o| more.get(o)) {
                    found.insert(*id, bytes.clone());
                }
            }
        }
        for id in &first {
            match found.get(id) {
                Some(bytes) => files::write(&self.cached(*id), bytes)?,
                None => files::write(&self.cache.join(format!("{id}.none")), b"")?,
            }
        }
        // A failed look-up may have been remembered for these paths.
        MEMO.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().retain(|(path, ..), made| made.is_some() || !path.starts_with(&self.cache));
        Ok(found.len())
    }
}

/// Other long numbers on the lines of a skill's notes that mention an id. Notes often list a decal beside its image.
pub fn neighbours(notes: &[String], id: u64) -> Vec<u64> {
    let id_text = id.to_string();
    let mut out = vec![];
    for line in notes.iter().flat_map(|n| n.lines()) {
        let numbers: Vec<&str> = line.split(|c: char| !c.is_ascii_digit()).filter(|n| (8..=18).contains(&n.len())).collect();
        if numbers.contains(&id_text.as_str()) {
            out.extend(numbers.iter().filter_map(|n| n.parse::<u64>().ok()).filter(|n| *n != id));
        }
    }
    out.sort_unstable();
    out.dedup();
    out.truncate(4);
    out
}

fn load(path: &Path) -> Option<Pixmap> {
    let bytes = files::read(path).ok()?;
    let mut picture = image::load_from_memory(&bytes).ok()?;
    if picture.width().max(picture.height()) > 2048 {
        picture = picture.thumbnail(2048, 2048);
    }
    let mut picture = picture.to_rgba8();
    for p in picture.pixels_mut() {
        let a = p[3] as u16;
        for c in 0..3 {
            p[c] = (p[c] as u16 * a / 255) as u8;
        }
    }
    let size = IntSize::from_wh(picture.width(), picture.height())?;
    Pixmap::from_vec(picture.into_raw(), size)
}

fn halved(from: &Pixmap) -> Pixmap {
    let (w, h) = (from.width(), from.height());
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let data = from.data();
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            for c in 0..4 {
                let at = |x: u32, y: u32| data[((y.min(h - 1) * w + x.min(w - 1)) * 4 + c) as usize] as u16;
                out.push(((at(x * 2, y * 2) + at(x * 2 + 1, y * 2) + at(x * 2, y * 2 + 1) + at(x * 2 + 1, y * 2 + 1) + 2) / 4) as u8);
            }
        }
    }
    IntSize::from_wh(nw, nh).and_then(|s| Pixmap::from_vec(out, s)).unwrap_or_else(|| from.clone())
}

fn tinted(from: &Pixmap, tint: [u8; 3]) -> Pixmap {
    let mut out = from.clone();
    for p in out.data_mut().chunks_exact_mut(4) {
        for c in 0..3 {
            p[c] = (p[c] as u16 * tint[c] as u16 / 255) as u8;
        }
    }
    out
}
