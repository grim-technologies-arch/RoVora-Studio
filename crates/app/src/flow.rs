//! The apply, verify and undo steps shared by the window and the command line.

use std::{collections::BTreeMap, time::{Duration, Instant}};

use rovora_design::{
    Action, Binding, ChangeSet, Device, Finding, Resolution, ScreenSpec, Thresholds, View, compile,
    compiler::{plan, undo_plan, verify},
    qa::{Measured, check_measured},
    spec::AssetMap,
    StyleProfile,
};
use rovora_project::{Store, store::Checkpoint};
use rovora_studio_gateway::{ApplyReport, Gateway};

pub type Choices = BTreeMap<(String, String), Resolution>;

/// Compares a design with what is in Studio now. Reads only.
pub fn preview(gateway: &Gateway, store: &Store, project: &str, spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap, choices: &Choices) -> Result<ChangeSet, String> {
    let desired = compile(spec, style, assets).map_err(|e| e.join("\n"))?;
    let target = gateway.verified()?;
    let base = store.base(project, &target, &spec.screen_id)?;
    plan(&desired, &gateway.observe(spec)?, base.as_ref(), choices)
}

#[derive(Debug)]
pub struct Applied {
    pub report: ApplyReport,
    /// Differences found when reading Studio back. Empty means every change was confirmed.
    pub unconfirmed: Vec<String>,
}

/// Applies an approved change, reads it back, and records how to undo it.
pub fn apply(gateway: &Gateway, store: &mut Store, project: &str, spec: &ScreenSpec, change: &ChangeSet) -> Result<Applied, String> {
    let target = gateway.verified()?;
    let base = store.base(project, &target, &spec.screen_id)?;
    let label = format!("{} rev {}", spec.title, spec.revision);
    let report = gateway.apply(&spec.screen_id, &change.ops, false, &label)?;
    if !report.ok {
        let why = report.skipped.iter().map(|(id, why)| format!("{id}: {why}")).collect::<Vec<_>>().join("\n");
        return Err(format!("Nothing was changed, because Studio no longer matches the preview. Preview again.\n{why}"));
    }
    // Record before reading back, so a failed read never loses the way to undo.
    store.record(project, &target, &label, &change.ops, base.as_ref(), &change.desired)?;
    let unconfirmed = match gateway.observe(spec) {
        Ok(now) => verify(&change.ops, &now),
        Err(e) => vec![format!("Studio could not be read back: {e}")],
    };
    Ok(Applied { report, unconfirmed })
}

/// Reverses one change. Anything edited since then is kept and listed.
pub fn undo(gateway: &Gateway, store: &mut Store, project: &str, point: &Checkpoint) -> Result<ApplyReport, String> {
    let target = gateway.verified()?;
    let newest = store.checkpoints(project, &target)?.into_iter().find(|c| c.screen == point.screen && !c.undone);
    if newest.as_ref().map(|c| c.id) != Some(point.id) {
        return Err("Undo the newer change to this screen first.".into());
    }
    let report = gateway.apply(&point.screen, &undo_plan(&point.ops), true, &format!("Undo {}", point.label))?;
    store.mark_undone(project, &target, point)?;
    Ok(report)
}

pub type Measurements = Vec<(String, String, Vec<Measured>)>;

/// Roblox's own layout of every reachable state on every device.
pub fn measure(gateway: &Gateway, spec: &ScreenSpec, devices: &[Device], limits: &Thresholds) -> Result<(Measurements, Vec<Finding>), String> {
    let (mut rows, mut findings) = (vec![], vec![]);
    for view in View::reachable(spec) {
        let show: Vec<String> = view.show.iter().cloned().collect();
        for (name, measured) in gateway.measure(&spec.screen_id, spec.insets(), devices, &show)? {
            if let Some(device) = devices.iter().find(|d| d.name == name) {
                findings.extend(check_measured(spec, device, &view.label, &measured, limits));
            }
            rows.push((name, view.label.clone(), measured));
        }
    }
    Ok((rows, findings))
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Step {
    pub ok: bool,
    pub text: String,
}

/// Presses every bound control in a running playtest and checks what changed.
pub fn interact(gateway: &Gateway, spec: &ScreenSpec, mut save: impl FnMut(&str, Vec<u8>) -> Result<(), String>) -> Result<Vec<Step>, String> {
    let deadline = Instant::now() + Duration::from_secs(40);
    while let Err(e) = gateway.read_live(&spec.screen_id, &spec.root.id, "Enabled", false) {
        if Instant::now() > deadline {
            return Err(format!("The playtest never became ready: {e}"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    // Open first, change values next, close last, so each control is on screen when pressed.
    let mut bindings: Vec<&Binding> = spec.bindings.iter().collect();
    bindings.sort_by_key(|b| match b.action {
        Action::Show { .. } => 0,
        Action::ToggleVisible { .. } => 1,
        Action::ToggleValue { .. } => 2,
        Action::Controller => 3,
        Action::Hide { .. } => 4,
    });
    let mut steps = vec![];
    for binding in bindings {
        let (node, field, attribute, want) = match &binding.action {
            Action::Show { target } => (target.as_str(), "Visible", false, true),
            Action::Hide { target } => (target.as_str(), "Visible", false, false),
            Action::ToggleVisible { target } => (target.as_str(), "Visible", false, gateway.read_live(&spec.screen_id, target, "Visible", false)?["v"] != true),
            Action::ToggleValue { key, default, .. } => (spec.root.id.as_str(), key.as_str(), true, !default),
            Action::Controller => {
                steps.push(Step { ok: true, text: format!("{}: skipped, handled by the game's own controller", binding.name) });
                continue;
            }
        };
        let path = gateway.read_live(&spec.screen_id, &binding.node, "Visible", false)?["path"].as_str().unwrap_or_default().to_string();
        gateway.click(&path)?;
        let got = gateway.read_live(&spec.screen_id, node, field, attribute)?["v"].clone();
        steps.push(Step { ok: got == want, text: format!("Click {}: {node}.{field} is {got}, expected {want}", binding.node) });
        if let Ok(bytes) = gateway.capture(&format!("rovora_{}", binding.node).replace('-', "_"), true) {
            save(&binding.node, bytes)?;
        }
    }
    Ok(steps)
}

/// Pictures for previews. Roblox's own are kept next to RoVora's history.
pub fn art(library: Option<&rovora_assets::Library>) -> rovora_render::Art {
    rovora_render::Art::new(library, pictures())
}

pub fn pictures() -> std::path::PathBuf {
    Store::default_path().with_file_name("pictures")
}

/// Loads the fonts Roblox draws with, from the installed Studio.
pub fn use_fonts() {
    if let Some(folder) = rovora_design::fonts::installed() {
        rovora_design::fonts::use_folder(folder);
    }
    rovora_design::fonts::use_spare(include_bytes!("../../../assets/fonts/geist.ttf"));
}
