//! Makes 3D models with the person's own Blender.
//!
//! A model script is a program with the person's own rights, so this runs only after they agreed
//! in the app, and only the app starts it. An agent cannot start Blender through here by itself.

use std::{ffi::OsString, fs, path::{Path, PathBuf}, process::Stdio, time::{Duration, Instant}};

use rovora_project::requests::Job;
use serde_json::{Value, json};

const WRAPPER: &str = include_str!("blender.py");
const PATIENCE: Duration = Duration::from_secs(240);

/// The newest installed Blender.
pub fn find() -> Option<PathBuf> {
    if let Some(chosen) = std::env::var_os("BLENDER_EXE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(chosen);
    }
    if cfg!(windows) {
        let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()));
        let mut found: Vec<PathBuf> = fs::read_dir(programs.join("Blender Foundation")).into_iter().flatten().flatten().map(|d| d.path().join("blender.exe")).filter(|p| p.is_file()).collect();
        found.sort_by_key(|p| version(p));
        let steam = std::env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join(r"Steam\steamapps\common\Blender\blender.exe")).filter(|p| p.is_file());
        if let Some(best) = found.pop().or(steam) {
            return Some(best);
        }
    }
    let name: OsString = if cfg!(windows) { "blender.exe" } else { "blender" }.into();
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&name)).find(|p| p.is_file())
}

/// `Blender 5.3` sorts after `Blender 4.10`, which sorts after `Blender 4.2`.
fn version(exe: &Path) -> Vec<u32> {
    let folder = exe.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
    folder.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

#[derive(Debug)]
pub struct Made {
    pub file: PathBuf,
    pub triangles: u64,
    /// Width, depth and height in studs.
    pub size: [f64; 3],
    /// The recorded animations, when it has any.
    pub motion: Option<PathBuf>,
    /// How its bones move, for the Roblox animations.
    pub rig: Option<PathBuf>,
    /// Name and length in seconds.
    pub clips: Vec<(String, f64)>,
    /// The largest error of the Roblox animation, as a share of the model's size.
    pub off: f64,
}

/// Runs one script and returns the model it made. The files stay in the project under `.rovora/models`.
pub fn run(project: &Path, job: &Job) -> Result<Made, String> {
    let exe = find().ok_or("Blender was not found. Install it from blender.org, then try again.")?;
    let slug: String = job.name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(40).collect();
    let folder = project.join(".rovora").join("models").join(slug.trim_matches('-'));
    fs::create_dir_all(&folder).map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    let at = |name: &str| folder.join(name);
    // A result from an earlier run must not pass for this one.
    for old in ["answer.json", "model.glb", "motion.bin", "rig.json"] {
        let _ = fs::remove_file(at(old));
    }
    let details = json!({
        "script": at("build.py"), "runner": job.runner, "args": job.args, "name": job.name, "height": job.height, "texture": 1024,
        "answer": at("answer.json"), "model": at("model.glb"), "motion": at("motion.bin"), "rig": at("rig.json"),
    });
    for (name, text) in [("build.py", job.script.as_str()), ("rovora.py", WRAPPER), ("job.json", &details.to_string())] {
        fs::write(at(name), text).map_err(|e| format!("Could not write {name}: {e}"))?;
    }
    let log = fs::File::create(at("log.txt")).map_err(|e| e.to_string())?;
    let mut child = rovora_process::command(exe)
        .args(["-b", "--factory-startup", "--disable-autoexec", "--python"])
        .arg(at("rovora.py"))
        .arg("--")
        .arg(at("job.json"))
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Blender could not be started: {e}"))?;
    let started = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if started.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Blender was stopped after 4 minutes. Make the model simpler.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let said: Value = fs::read(at("answer.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| format!("Blender closed without a result.\n{}", tail(&at("log.txt"))))?;
    if said["ok"] != true {
        return Err(format!("{}\n{}", said["error"].as_str().unwrap_or("The script failed"), said["trace"].as_str().unwrap_or_default()));
    }
    let clips = said["clips"].as_array().into_iter().flatten().map(|c| (c["name"].as_str().unwrap_or("Clip").to_string(), c["seconds"].as_f64().unwrap_or(0.0))).collect();
    let n = |i: usize| said["size"][i].as_f64().unwrap_or(0.0);
    Ok(Made { file: at("model.glb"), triangles: said["triangles"].as_u64().unwrap_or(0), size: [n(0), n(1), n(2)], motion: Some(at("motion.bin")).filter(|m| m.is_file()), rig: Some(at("rig.json")).filter(|m| m.is_file()), clips, off: said["off"].as_f64().unwrap_or(0.0) })
}

fn tail(log: &Path) -> String {
    let text = fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(8)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_blender_wins() {
        let v = |name: &str| version(&Path::new(name).join("blender.exe"));
        assert!(v("Blender 5.3") > v("Blender 4.10") && v("Blender 4.10") > v("Blender 4.2"));
    }

    /// Needs Blender, so it passes without checking anything where there is none.
    #[test]
    fn colours_survive_the_way_to_roblox() {
        if find().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let script = "import bpy\nfor x, c in ((-1, (1, 0, 0, 1)), (1, (0, 0, 1, 1))):\n    bpy.ops.mesh.primitive_cube_add(size=2, location=(x, 0, 0))\n    m = bpy.data.materials.new('c')\n    m.use_nodes = True\n    m.node_tree.nodes['Principled BSDF'].inputs['Base Color'].default_value = c\n    bpy.context.object.data.materials.append(m)\n";
        let job = |script: &str| Job { name: "Two Cubes".into(), script: script.into(), runner: None, args: vec![], height: 4.0 };
        let made = run(dir.path(), &job(script)).unwrap();
        assert_eq!((made.triangles, made.size.map(|s| s.round())), (24, [8.0, 4.0, 4.0]));
        let model = rovora_assets::model::load(&made.file).unwrap();
        let pixels = rovora_assets::model::draw(&model, &rovora_assets::model::Look { yaw: 0.0, pitch: 0.0, ..Default::default() }, 200, 200);
        let at = |x: usize| { let i = (100 * 200 + x) * 4; [pixels[i], pixels[i + 1], pixels[i + 2]] };
        let (left, right) = (at(60), at(140));
        assert!(left[0] > 150 && left[2] < 60 && right[2] > 150 && right[0] < 60, "{left:?} {right:?}");
        assert!(made.clips.is_empty() && made.motion.is_none());
        // One box hops, the other stands still.
        let hop = format!("{script}o = bpy.data.objects['Cube']\nfor f, z in ((1, 0), (16, 3), (31, 0)):\n    o.location.z = z\n    o.keyframe_insert('location', frame=f)\n");
        let made = run(dir.path(), &job(&hop)).unwrap();
        assert_eq!((made.clips.len(), made.clips[0].0.as_str(), made.size.map(|s| s.round())), (1, "Animation", [8.0, 4.0, 4.0]));
        let model = rovora_assets::model::load_moving(&made.file, made.motion.as_ref().unwrap()).unwrap();
        let clip = &model.clips[0];
        let highest = |at: f32| clip.at(at).iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        assert!(clip.loops && (clip.seconds() - 1.0).abs() < 0.05, "{} {}", clip.loops, clip.seconds());
        assert!(highest(0.5) > highest(0.0) + 1.0);
        // The bones Roblox gets do the same.
        let moves = &rovora_assets::rig::sequences(&fs::read(made.rig.as_ref().unwrap()).unwrap(), "Two Cubes").unwrap()[0].xml;
        assert!(made.off < 0.001 && moves.matches("\"Keyframe\"").count() == 31 && moves.contains("\">Cube</string>") && moves.contains("<Y>6</Y>"), "{}", made.off);
        // So does a stretch, which one bone cannot do.
        let squash = format!("{script}o = bpy.data.objects['Cube']\nfor f, z in ((1, 1), (16, 0.5), (31, 1)):\n    o.scale.z = z\n    o.keyframe_insert('scale', frame=f)\n");
        let made = run(dir.path(), &job(&squash)).unwrap();
        assert!(made.off < 0.001 && rovora_assets::model::load(&made.file).is_ok(), "{}", made.off);
        assert!(run(dir.path(), &job("raise ValueError('bad legs')")).unwrap_err().contains("bad legs"));
        assert!(run(dir.path(), &job("import bpy")).unwrap_err().contains("no mesh"));
    }
}
