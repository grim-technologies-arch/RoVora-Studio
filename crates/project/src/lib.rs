//! Projects on disk, local history, skills and the Luau index.

pub mod index;
pub mod packs;
pub mod requests;
pub mod skills;
pub mod source;
pub mod store;

use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}};

pub use rovora_assets::files;
use rovora_assets::Library;
use rovora_contracts::StudioTarget;
use rovora_design::{ScreenSpec, StyleProfile, spec::{AssetMap, valid_id}};
use serde::{Serialize, de::DeserializeOwned};

pub use index::Index;
pub use skills::Skill;
pub use store::Store;

/// Who owns the truth for instances and scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ownership {
    Studio,
    /// The Rojo project file that owns managed instances.
    Rojo(PathBuf),
}

/// Design files inside a project's `.rovora` folder.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub root: PathBuf,
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    files::write(path, bytes)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    write_atomic(path, serde_json::to_string_pretty(value).map_err(|e| e.to_string())?.as_bytes())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match files::retry(|| fs::read(path)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("{} is damaged: {e}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(files::explain(path, &e)),
    }
}

impl Workspace {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn name(&self) -> String {
        self.root.file_name().map_or_else(|| self.root.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    fn data(&self, path: &str) -> PathBuf {
        self.root.join(".rovora").join(path)
    }

    pub fn style(&self) -> Result<StyleProfile, String> {
        Ok(read_json(&self.data("style.json"))?.unwrap_or_default())
    }

    pub fn save_style(&self, style: &StyleProfile) -> Result<(), String> {
        let errors = style.validate();
        if errors.is_empty() { write_json(&self.data("style.json"), style) } else { Err(errors.join("\n")) }
    }

    fn specs(&self, folder: &str) -> Vec<ScreenSpec> {
        let entries = fs::read_dir(self.data(folder)).into_iter().flatten().flatten().map(|e| e.path());
        let mut specs: Vec<ScreenSpec> = entries.filter(|p| p.extension().is_some_and(|e| e == "json")).filter_map(|p| read_json(&p).ok().flatten()).collect();
        specs.sort_by(|a, b| a.screen_id.cmp(&b.screen_id));
        specs
    }

    fn spec_path(&self, folder: &str, id: &str) -> Result<PathBuf, String> {
        // Ids come from agents, so they must not be able to name another path.
        if valid_id(id) { Ok(self.data(folder).join(format!("{id}.json"))) } else { Err(format!("{id:?} is not a valid screen id")) }
    }

    pub fn screens(&self) -> Vec<ScreenSpec> {
        self.specs("screens")
    }

    /// Screens proposed by an agent and not yet accepted.
    pub fn drafts(&self) -> Vec<ScreenSpec> {
        self.specs("drafts")
    }

    pub fn screen(&self, id: &str) -> Result<Option<ScreenSpec>, String> {
        read_json(&self.spec_path("screens", id)?)
    }

    /// Saves a new revision and keeps the previous one in history.
    pub fn save_screen(&self, spec: &mut ScreenSpec) -> Result<(), String> {
        let path = self.spec_path("screens", &spec.screen_id)?;
        if let Some(old) = read_json::<ScreenSpec>(&path)? {
            spec.revision = old.revision;
            if old == *spec {
                return Ok(());
            }
            write_json(&self.data("history").join(&old.screen_id).join(format!("{:05}.json", old.revision)), &old)?;
            spec.revision = old.revision + 1;
        }
        write_json(&path, spec)
    }

    pub fn history(&self, id: &str) -> Vec<ScreenSpec> {
        if !valid_id(id) {
            return vec![];
        }
        let mut specs = self.specs(&format!("history/{id}"));
        specs.sort_by_key(|s| std::cmp::Reverse(s.revision));
        specs
    }

    pub fn save_draft(&self, spec: &ScreenSpec) -> Result<(), String> {
        write_json(&self.spec_path("drafts", &spec.screen_id)?, spec)
    }

    pub fn discard_draft(&self, id: &str) -> Result<(), String> {
        files::remove(&self.spec_path("drafts", id)?)
    }

    pub fn accept_draft(&self, id: &str) -> Result<ScreenSpec, String> {
        let mut spec: ScreenSpec = read_json(&self.spec_path("drafts", id)?)?.ok_or("That draft no longer exists")?;
        self.save_screen(&mut spec)?;
        self.discard_draft(id)?;
        Ok(spec)
    }

    pub fn target(&self) -> Option<StudioTarget> {
        read_json(&self.data("target.json")).ok().flatten()
    }

    pub fn save_target(&self, target: Option<&StudioTarget>) -> Result<(), String> {
        write_json(&self.data("target.json"), &target)
    }

    pub fn asset_map(&self) -> AssetMap {
        let library = Library::open(&self.root).map(|l| l.assets).unwrap_or_default();
        library.into_iter().map(|(id, a)| (id, a.roblox_id)).collect::<BTreeMap<_, _>>()
    }

    /// Skill ids the user turned on. The choice is shared by every project; older versions kept one per project.
    pub fn enabled_skills(&self, library: &Path) -> Vec<String> {
        packs::Choices::load(library).skills.or_else(|| read_json(&self.data("skills.json")).ok().flatten()).unwrap_or_default()
    }

    /// Skills the user called by name. An agent may read these even while they are off.
    pub fn called_skills(&self) -> Vec<String> {
        read_json(&self.data("called-skills.json")).ok().flatten().unwrap_or_default()
    }

    pub fn note_called(&self, ids: impl IntoIterator<Item = String>) -> Result<(), String> {
        let mut all = self.called_skills();
        let before = all.len();
        all.extend(ids.into_iter().collect::<std::collections::BTreeSet<_>>());
        all = all.iter().enumerate().filter(|(i, id)| !all[..*i].contains(id)).map(|(_, id)| id.clone()).collect();
        if all.len() == before { Ok(()) } else { write_json(&self.data("called-skills.json"), &all) }
    }

    pub fn ownership(&self) -> Ownership {
        let entries = fs::read_dir(&self.root).into_iter().flatten().flatten().map(|e| e.path());
        let mut files: Vec<PathBuf> = entries.filter(|p| p.to_string_lossy().ends_with(".project.json")).collect();
        files.sort_by_key(|p| (!p.ends_with("default.project.json"), p.clone()));
        files.into_iter().next().map_or(Ownership::Studio, Ownership::Rojo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rovora_design::kits::KITS;

    #[test]
    fn drafts_become_revisions_with_history() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::new(dir.path());
        let mut spec = KITS[0].build(&w.style().unwrap());
        w.save_draft(&spec).unwrap();
        assert_eq!((w.drafts().len(), w.screens().len()), (1, 0));
        assert_eq!(w.accept_draft("settings").unwrap().revision, 1);
        spec.title = "Options".into();
        w.save_screen(&mut spec).unwrap();
        w.save_screen(&mut spec).unwrap();
        assert_eq!((w.screen("settings").unwrap().unwrap().revision, w.history("settings").len()), (2, 1));
    }

    #[test]
    fn hostile_ids_cannot_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::new(dir.path());
        let mut spec = KITS[0].build(&StyleProfile::default());
        for id in ["../../evil", "a/b", "C:\\x", "", "con.json"] {
            spec.screen_id = id.into();
            assert!(w.save_draft(&spec).is_err(), "{id}");
        }
    }

    #[test]
    fn rojo_projects_are_detected() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::new(dir.path());
        assert_eq!(w.ownership(), Ownership::Studio);
        fs::write(dir.path().join("default.project.json"), "{}").unwrap();
        assert!(matches!(w.ownership(), Ownership::Rojo(_)));
    }
}
