//! Turns the bone movement recorded in Blender into Roblox animations.
//!
//! The result is Roblox's own XML for a `KeyframeSequence`, the class behind every animation asset.

use std::fmt::Write;

use serde::Deserialize;

#[derive(Deserialize)]
struct Rig {
    fps: f64,
    clips: Vec<Span>,
    bones: Vec<Bone>,
}

#[derive(Deserialize)]
struct Span {
    name: String,
    frames: usize,
    start: usize,
}

#[derive(Deserialize)]
struct Bone {
    name: String,
    /// A move and a row-major turn for each frame, about the bone's resting place.
    steps: Vec<[f64; 12]>,
}

pub struct Sequence {
    pub name: String,
    pub xml: String,
}

fn safe(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn pose(out: &mut String, id: &mut u32, name: &str, [x, y, z, turn @ ..]: &[f64; 12]) {
    *id += 1;
    let _ = write!(out, "<Item class=\"Pose\" referent=\"R{id}\"><Properties><string name=\"Name\">{}</string><CoordinateFrame name=\"CFrame\"><X>{x}</X><Y>{y}</Y><Z>{z}</Z>", safe(name));
    for (i, v) in turn.iter().enumerate() {
        let _ = write!(out, "<R{0}{1}>{v}</R{0}{1}>", i / 3, i % 3);
    }
    out.push_str("</CoordinateFrame><token name=\"EasingDirection\">0</token><token name=\"EasingStyle\">0</token><float name=\"Weight\">1</float></Properties>");
}

/// One animation for each clip. `mesh` is the name of the MeshPart that holds the bones.
pub fn sequences(json: &[u8], mesh: &str) -> Result<Vec<Sequence>, String> {
    let rig: Rig = serde_json::from_slice(json).map_err(|e| format!("The recorded movement could not be read: {e}"))?;
    const STILL: [f64; 12] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    let (root, parts): (Vec<&Bone>, Vec<&Bone>) = rig.bones.iter().partition(|b| b.name == "Root");
    if root.len() != 1 || !(rig.fps > 0.0) || rig.clips.iter().any(|c| c.frames == 0 || rig.bones.iter().any(|b| b.steps.len() < c.start + c.frames)) {
        return Err("The recorded movement is not complete".into());
    }
    let same = |a: &[f64; 12], b: &[f64; 12]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
    Ok(rig.clips.iter().map(|clip| {
        let (first, last) = (clip.start, clip.start + clip.frames - 1);
        let loops = parts.iter().all(|b| same(&b.steps[first], &b.steps[last]));
        let lower = clip.name.to_lowercase();
        // Roblox's order: Idle 0, Movement 1, Action 2.
        let priority = if lower.contains("idle") { 0 } else if ["walk", "run", "swim", "fly", "climb"].iter().any(|w| lower.contains(w)) { 1 } else { 2 };
        let (mut xml, mut id) = (String::from("<roblox version=\"4\">"), 0);
        let _ = write!(xml, "<Item class=\"KeyframeSequence\" referent=\"R0\"><Properties><string name=\"Name\">{}</string><bool name=\"Loop\">{loops}</bool><token name=\"Priority\">{priority}</token></Properties>", safe(&clip.name));
        for frame in first..=last {
            id += 1;
            let _ = write!(xml, "<Item class=\"Keyframe\" referent=\"R{id}\"><Properties><string name=\"Name\">Keyframe</string><float name=\"Time\">{:.5}</float></Properties>", (frame - first) as f64 / rig.fps);
            pose(&mut xml, &mut id, mesh, &STILL);
            pose(&mut xml, &mut id, "Root", &STILL);
            for bone in &parts {
                pose(&mut xml, &mut id, &bone.name, &bone.steps[frame]);
                xml.push_str("</Item>");
            }
            xml.push_str("</Item></Item></Item>");
        }
        xml.push_str("</Item></roblox>");
        Sequence { name: clip.name.clone(), xml }
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_becomes_a_keyframe() {
        let json = br#"{"fps":30,"clips":[{"name":"Hop <1>","frames":3,"start":0},{"name":"Idle","frames":2,"start":3}],"bones":[
            {"name":"Root","at":[0,0,0],"steps":[[0,0,0,1,0,0,0,1,0,0,0,1],[0,0,0,1,0,0,0,1,0,0,0,1],[0,0,0,1,0,0,0,1,0,0,0,1],[0,0,0,1,0,0,0,1,0,0,0,1],[0,0,0,1,0,0,0,1,0,0,0,1]]},
            {"name":"leg","at":[0,1,0],"steps":[[0,0,0,1,0,0,0,1,0,0,0,1],[0,2.5,0,1,0,0,0,0,-1,0,1,0],[0,0,0,1,0,0,0,1,0,0,0,1],[0,0,0,1,0,0,0,1,0,0,0,1],[0,1,0,1,0,0,0,1,0,0,0,1]]}]}"#;
        let made = sequences(json, "Frog").unwrap();
        let (hop, idle) = (&made[0].xml, &made[1].xml);
        assert_eq!((made.len(), hop.matches("\"Keyframe\"").count(), idle.matches("\"Keyframe\"").count()), (2, 3, 2));
        assert_eq!(hop.matches("<Item ").count(), hop.matches("</Item>").count());
        assert!(hop.contains("Hop &lt;1&gt;") && hop.contains("<bool name=\"Loop\">true") && hop.contains("<token name=\"Priority\">2"));
        assert!(hop.contains("<Y>2.5</Y>") && hop.contains("<R12>-1</R12><R20>0</R20><R21>1</R21>") && hop.contains(">0.03333<"));
        assert!(idle.contains("<bool name=\"Loop\">false") && idle.contains("<token name=\"Priority\">0"));
        assert!(sequences(b"{}", "Frog").is_err());
    }
}
