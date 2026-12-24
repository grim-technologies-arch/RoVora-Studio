//! The shared library in `~/.rovora`: imported skills and icon packs, used by every project and agent.
//!
//! Importing only copies files. Nothing inside a pack is ever run here.

use std::{collections::{BTreeMap, BTreeSet}, fs, io, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};

use crate::{files, read_json, skills, write_json};

const MAX_FILES: usize = 30_000;
const MAX_BYTES: u64 = 4 << 30;
const MAX_DEPTH: usize = 12;

/// `~/.rovora`, or `ROVORA_LIBRARY` when set.
pub fn home() -> PathBuf {
    std::env::var_os("ROVORA_LIBRARY").map(PathBuf::from).unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".rovora"))
}

/// What the user turned on. It applies to every project, so a choice is made once.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Choices {
    /// `None` until the first choice, so an older per-project choice can be carried over.
    pub skills: Option<Vec<String>>,
    /// Icon packs are used unless they are listed here.
    pub icon_packs_off: Vec<String>,
}

impl Choices {
    pub fn load(home: &Path) -> Self {
        read_json(&home.join("choices.json")).ok().flatten().unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        write_json(&home.join("choices.json"), self)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// Names of the skills that were added or updated.
    pub skills: Vec<String>,
    /// Icon packs and how many pictures each holds.
    pub icons: Vec<(String, usize)>,
}

impl Imported {
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        match self.skills.as_slice() {
            [] => {}
            [one] => parts.push(format!("the {one} skill")),
            many => parts.push(format!("{} skills", many.len())),
        }
        parts.extend(self.icons.iter().map(|(name, n)| format!("{name} with {n} icons")));
        format!("Added {}", parts.join(" and "))
    }
}

/// Imports a `.zip`, a `.skill` or a folder. Skills already in the library are updated.
pub fn import(path: &Path, home: &Path) -> Result<Imported, String> {
    let title = clean_title(path.file_stem().and_then(|s| s.to_str()).unwrap_or("Pack"));
    if path.is_dir() {
        let title = clean_title(path.file_name().and_then(|s| s.to_str()).unwrap_or("Pack"));
        return adopt(path, &title, home);
    }
    let temp = home.join(format!("incoming-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    let result = unpack(path, &temp).and_then(|()| adopt(&temp, &title, home));
    let _ = fs::remove_dir_all(&temp);
    result
}

/// "FOLK Icon Pack (1) (1)" is a browser's name for a repeated download of "FOLK Icon Pack".
fn clean_title(name: &str) -> String {
    let mut name = name.trim();
    while let Some((before, number)) = name.strip_suffix(')').and_then(|n| n.rsplit_once('(')) {
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        name = before.trim_end();
    }
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " -_.+".contains(c) { c } else { ' ' }).collect();
    let safe = safe.trim().trim_matches('.').to_string();
    if safe.is_empty() { "Pack".into() } else { safe }
}

fn unpack(file: &Path, to: &Path) -> Result<(), String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let bad = |e: &dyn std::fmt::Display| format!("{name} could not be opened: {e}");
    let mut archive = zip::ZipArchive::new(io::BufReader::new(files::retry(|| fs::File::open(file)).map_err(|e| files::explain(file, &e))?)).map_err(|e| bad(&e))?;
    if archive.len() > MAX_FILES {
        return Err(format!("{name} holds more than {MAX_FILES} files"));
    }
    let mut left = MAX_BYTES;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| bad(&e))?;
        // A path that climbs out of the folder, or a link, has no place in a pack.
        let Some(relative) = entry.enclosed_name() else { return Err(format!("{name} has an unsafe file path inside, so it was not imported")) };
        if entry.is_dir() || entry.is_symlink() || skipped(&relative) {
            continue;
        }
        let target = to.join(relative);
        files::folder(target.parent().unwrap_or(to))?;
        let mut out = files::retry(|| fs::File::create(&target)).map_err(|e| files::explain(&target, &e))?;
        // Counts what really comes out, not the size the archive claims.
        let written = io::copy(&mut io::Read::take(&mut entry, left + 1), &mut out).map_err(|e| bad(&e))?;
        left = left.checked_sub(written).ok_or_else(|| format!("{name} unpacks to more than {} GB", MAX_BYTES >> 30))?;
    }
    Ok(())
}

fn skipped(path: &Path) -> bool {
    path.components().any(|c| matches!(c.as_os_str().to_str(), Some("__MACOSX" | "__pycache__" | ".git" | "node_modules" | ".DS_Store" | "desktop.ini")))
}

/// Every file below `root`, without following links.
pub(crate) fn listing(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((folder, depth)) = stack.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if skipped(Path::new(&entry.file_name())) || out.len() >= MAX_FILES {
                continue;
            }
            if kind.is_dir() && depth < MAX_DEPTH {
                stack.push((path, depth + 1));
            } else if kind.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn has_extension(path: &Path, any: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| any.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_picture(path: &Path) -> bool {
    has_extension(path, &["png", "jpg", "jpeg", "webp"])
}

/// Decides what a folder holds and copies it into the library.
fn adopt(root: &Path, title: &str, home: &Path) -> Result<Imported, String> {
    let all = listing(root);
    // A SKILL.md inside another skill is that skill's own material.
    let mut folders: Vec<PathBuf> = all.iter().filter(|p| p.file_name().is_some_and(|n| n == "SKILL.md")).filter_map(|p| p.parent().map(Into::into)).collect();
    folders.sort_by_key(|p| p.components().count());
    let mut tops: Vec<PathBuf> = vec![];
    for folder in folders {
        if !tops.iter().any(|t| folder.starts_with(t)) {
            tops.push(folder);
        }
    }
    let mut done = Imported::default();
    for folder in &tops {
        let text = files::text(&folder.join("SKILL.md"))?.0;
        let Some(front) = skills::front_matter(&text) else { continue };
        install(folder, &skills::slug(&front.name), None, home)?;
        done.skills.push(front.name);
    }
    if !done.skills.is_empty() {
        done.skills.sort();
        return Ok(done);
    }
    let code = all.iter().any(|p| has_extension(p, &["py", "lua", "luau", "js", "ps1", "sh", "blend", "rbxm", "rbxmx"]));
    let readme = all.iter().filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("readme.md"))).min_by_key(|p| p.components().count());
    if let (true, Some(readme)) = (code, readme) {
        // A toolkit without a SKILL.md: write the page agents need to find it.
        let text = files::text(readme)?.0;
        let name = skills::slug(title);
        install(readme.parent().unwrap_or(root), &name, Some(&page_for(&name, &text)), home)?;
        done.skills.push(name);
        return Ok(done);
    }
    let pictures: Vec<&PathBuf> = all.iter().filter(|p| is_picture(p)).collect();
    if pictures.len() < 5 {
        return Err(format!("{title} holds no skill and no icon pack"));
    }
    let target = home.join("icons").join(title);
    let fresh = home.join("icons").join(format!(".{title}.new"));
    let _ = fs::remove_dir_all(&fresh);
    for file in all.iter().filter(|p| is_picture(p) || has_extension(p, &["txt", "md"])) {
        files::copy(file, &fresh.join(file.strip_prefix(root).unwrap_or(file)))?;
    }
    swap(&fresh, &target, home)?;
    done.icons.push((title.into(), pictures.len()));
    Ok(done)
}

fn install(folder: &Path, name: &str, page: Option<&str>, home: &Path) -> Result<(), String> {
    let fresh = home.join("skills").join(format!(".{name}.new"));
    let _ = fs::remove_dir_all(&fresh);
    for file in listing(folder) {
        files::copy(&file, &fresh.join(file.strip_prefix(folder).unwrap_or(&file)))?;
    }
    if let Some(page) = page {
        files::write(&fresh.join("SKILL.md"), page.as_bytes())?;
    }
    swap(&fresh, &home.join("skills").join(name), home)
}

/// Puts a finished copy in place. The version it replaces is kept once, in case it was edited.
fn swap(fresh: &Path, target: &Path, home: &Path) -> Result<(), String> {
    if target.exists() {
        let old = home.join("replaced").join(target.file_name().unwrap_or_default());
        files::folder(&home.join("replaced"))?;
        let _ = fs::remove_dir_all(&old);
        files::rename(target, &old)?;
    }
    files::rename(fresh, target)
}

fn page_for(name: &str, readme: &str) -> String {
    let plain = |s: &str| s.replace(['*', '`', '"', '#'], "").trim().to_string();
    let title = readme.lines().find_map(|l| l.strip_prefix("# ")).map(plain).unwrap_or_default();
    let about: Vec<&str> = readme.lines().skip_while(|l| l.starts_with('#') || l.trim().is_empty()).take_while(|l| !l.trim().is_empty()).collect();
    let about: String = plain(&about.join(" ")).chars().take(400).collect();
    format!("---\nname: {name}\ndescription: \"{title}. {about}\"\n---\n\nThis pack came without a SKILL.md, so RoVora Studio wrote this page. Read README.md in this folder first and follow it.\n")
}

/// One picture in an icon pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    /// `<pack>/<path inside the pack>`.
    pub id: String,
    pub pack: String,
    pub file: PathBuf,
}

/// Installed icon packs with their pictures.
pub fn icon_packs(home: &Path) -> BTreeMap<String, Vec<Icon>> {
    let mut packs = BTreeMap::new();
    for entry in fs::read_dir(home.join("icons")).into_iter().flatten().flatten() {
        let (root, pack) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if pack.starts_with('.') || !root.is_dir() {
            continue;
        }
        let icons = listing(&root).into_iter().filter(|p| is_picture(p)).map(|file| Icon {
            id: format!("{pack}/{}", file.strip_prefix(&root).unwrap_or(&file).to_string_lossy().replace('\\', "/")), pack: pack.clone(), file,
        });
        packs.insert(pack.clone(), icons.collect());
    }
    packs
}

/// Splits a file name into lower-case words: `Coin_BlueFlat 256px` gives coin, blue, flat.
fn words(name: &str) -> Vec<String> {
    let (mut out, mut word, mut lower) = (vec![], String::new(), false);
    for c in name.chars().chain([' ']) {
        if !c.is_alphabetic() || (c.is_uppercase() && lower) {
            if word.len() > 1 {
                out.push(std::mem::take(&mut word));
            }
            word.clear();
        }
        if c.is_alphabetic() {
            word.extend(c.to_lowercase());
        }
        lower = c.is_lowercase();
    }
    out
}

/// Words people use for things icon packs name differently.
const SAME: [&[&str]; 16] = [
    &["settings", "gear", "cog", "options"],
    &["shop", "store", "cart", "basket", "shopping", "buy"],
    &["close", "cross", "exit"],
    &["money", "cash", "coin", "currency", "coins"],
    &["gem", "diamond", "crystal", "gems"],
    &["inventory", "backpack", "bag"],
    &["codes", "ticket"],
    &["search", "magnifying"],
    &["delete", "trash", "bin"],
    &["pets", "pet", "paw"],
    &["home", "house", "lobby"],
    &["check", "checkmark", "confirm", "tick", "accept"],
    &["leaderboard", "trophy", "stats", "rank"],
    &["reward", "gift", "present", "daily"],
    &["lightning", "lighting", "energy", "boost", "speed"],
    &["luck", "clover", "lucky"],
];

/// How a file is drawn, not what it shows.
const STYLE: [&str; 16] = ["px", "outline", "nooutline", "no", "st", "nd", "regular", "flat", "bold", "glossy", "sim", "white", "black", "button", "of", "the"];

/// The best matches first, with at most three drawings of the same thing so choices stay varied.
pub fn find_icons<'a>(icons: impl IntoIterator<Item = &'a Icon>, query: &str, limit: usize) -> Vec<&'a Icon> {
    let asked: Vec<String> = words(query).into_iter().filter(|w| !matches!(w.as_str(), "icon" | "icons" | "for" | "and" | "the" | "a" | "with")).collect();
    let mut hits: Vec<(u32, String, &Icon)> = icons
        .into_iter()
        .filter_map(|icon| {
            let path = Path::new(&icon.id);
            let name = words(path.file_stem()?.to_str()?);
            let folder = words(path.parent()?.file_name()?.to_str()?);
            let one = |w: &String| {
                let is = |n: &String, w: &str| n == w || n.strip_suffix('s') == Some(w) || w.strip_suffix('s') == Some(n);
                if name.iter().any(|n| is(n, w)) {
                    6
                } else if SAME.iter().any(|set| set.contains(&w.as_str()) && name.iter().any(|n| set.contains(&n.as_str()))) {
                    4
                } else if w.len() > 3 && name.iter().any(|n| n.starts_with(w.as_str())) {
                    3
                } else {
                    folder.iter().any(|n| is(n, w)) as u32
                }
            };
            let score: u32 = asked.iter().map(one).sum();
            if score < 2 && !asked.is_empty() {
                return None;
            }
            // Of two equal matches, the plainer name is closer to what was asked.
            let subject: BTreeSet<&str> = name.iter().map(String::as_str).filter(|n| !STYLE.contains(n)).collect();
            let extra = subject.iter().filter(|n| !asked.iter().any(|w| w == *n)).count().min(5) as u32;
            Some((score * 10 + 5 - extra, subject.into_iter().collect::<Vec<_>>().join(" "), icon))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.id.cmp(&b.2.id)));
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    hits.retain(|(_, subject, _)| {
        let n = seen.entry(subject.clone()).or_default();
        *n += 1;
        *n <= 3
    });
    hits.into_iter().take(limit).map(|(_, _, icon)| icon).collect()
}

/// What the pack says about using this picture, from the licence nearest to it.
pub fn rights(home: &Path, icon: &Icon) -> String {
    let root = home.join("icons").join(&icon.pack);
    let mut folder = icon.file.parent();
    while let Some(here) = folder.filter(|f| f.starts_with(&root)) {
        let licence = fs::read_dir(here).into_iter().flatten().flatten().find(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.starts_with("license") || name.starts_with("licence")
        });
        if let Some(text) = licence.and_then(|e| fs::read_to_string(e.path()).ok()) {
            let short: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
            return format!("{}. Its license file says: {short}", icon.pack);
        }
        folder = here.parent();
    }
    format!("{}. This part has no license file. Check its terms before releasing a game with it.", icon.pack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(path: &Path, entries: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn imports_skills_toolkits_and_icon_packs() {
        let dir = tempfile::tempdir().unwrap();
        let (home, file) = (dir.path().join("home"), dir.path().join("pack (1) (2).zip"));
        let skill = "---\nname: Map Maker\ndescription: Makes maps\n---\nv1";
        archive(&file, &[("a/SKILL.md", skill), ("a/data/old/SKILL.md", skill), ("a/x.py", "1"), ("b/SKILL.md", "---\nname: two\n---\n"), ("__MACOSX/a/SKILL.md", skill)]);
        assert_eq!(import(&file, &home).unwrap().skills, ["Map Maker", "two"]);
        assert!(home.join("skills/map-maker/data/old/SKILL.md").is_file());

        // A second import updates the skill and keeps the version it replaced.
        archive(&file, &[("a/SKILL.md", &skill.replace("v1", "v2"))]);
        import(&file, &home).unwrap();
        assert!(fs::read_to_string(home.join("skills/map-maker/SKILL.md")).unwrap().ends_with("v2"));
        assert!(fs::read_to_string(home.join("replaced/map-maker/SKILL.md")).unwrap().ends_with("v1"));

        archive(&file, &[("kit/README.md", "# Mesh kit\n\nBuilds \"meshes\" in\nBlender.\n\nMore"), ("kit/mesh.py", "")]);
        assert_eq!(import(&file, &home).unwrap().skills, ["pack"]);
        let found = skills::discover(&[("RoVora".into(), home.join("skills"))]);
        assert_eq!(found.iter().find(|s| s.name == "pack").unwrap().description, "Mesh kit. Builds meshes in Blender.");

        let names = ["Ui/Coin_Blue_Flat.png", "Ui/Coin 256px.png", "Ui/Settings.png", "Ui/Close Button.png", "Ui/Purple Coin.png", "Ui/readme.txt", "Ui/Coin.svg"];
        archive(&file, &names.map(|n| (n, "x")));
        assert_eq!(import(&file, &home).unwrap().icons, [("pack".to_string(), 5)]);
        let icons = icon_packs(&home).remove("pack").unwrap();
        assert_eq!(find_icons(&icons, "coin", 9)[0].id, "pack/Ui/Coin 256px.png");
        assert_eq!(find_icons(&icons, "gear icon", 9)[0].id, "pack/Ui/Settings.png");
        assert!(find_icons(&icons, "dragon", 9).is_empty());
        assert!(rights(&home, &icons[0]).contains("no license file"));
        assert!(!fs::read_dir(&home).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("incoming")));
    }

    #[test]
    fn refuses_unsafe_and_empty_archives() {
        let dir = tempfile::tempdir().unwrap();
        let (home, file) = (dir.path().join("home"), dir.path().join("bad.zip"));
        archive(&file, &[("../../evil/SKILL.md", "---\nname: evil\n---\n")]);
        assert!(import(&file, &home).unwrap_err().contains("unsafe"));
        archive(&file, &[("notes.txt", "hi")]);
        assert!(import(&file, &home).unwrap_err().contains("no skill"));
        fs::write(&file, "not a zip").unwrap();
        assert!(import(&file, &home).is_err());
    }
}
