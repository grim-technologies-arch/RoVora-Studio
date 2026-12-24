//! Finds skills on this computer and picks the right ones for a task. Bodies are only read when needed.

use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

use crate::files;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    /// `<source>/<name>`, unique on this computer.
    pub id: String,
    pub name: String,
    pub description: String,
    pub source: String,
    pub folder: PathBuf,
    /// Its author wants it used only when the user calls it by name.
    pub manual: bool,
    /// Why this skill cannot be used here, if it cannot.
    pub incompatible: Option<String>,
    /// Other sources offering a skill with the same name.
    pub duplicates: Vec<String>,
}

pub struct Front {
    pub name: String,
    pub description: String,
    pub manual: bool,
}

/// The text of the notes in every skill that is on or was called, for looking things up in them.
pub fn notes(project: Option<&Path>, library: &Path) -> Vec<String> {
    let mut wanted = vec![];
    if let Some(root) = project {
        let w = crate::Workspace::new(root);
        wanted = w.enabled_skills(library);
        wanted.extend(w.called_skills());
    }
    let mut out = vec![];
    for skill in discover(&roots(project, library)).into_iter().filter(|s| wanted.contains(&s.id)) {
        let folders = [skill.folder.clone(), skill.folder.join("references")];
        let notes = folders.iter().filter_map(|f| fs::read_dir(f).ok()).flat_map(|d| d.flatten()).map(|e| e.path());
        out.extend(notes.filter(|p| p.extension().is_some_and(|e| e == "md")).take(12).filter_map(|p| files::text(&p).ok()).map(|t| t.0));
    }
    out
}

/// Reads YAML front matter, including folded blocks.
pub fn front_matter(text: &str) -> Option<Front> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let body = text.strip_prefix("---\n")?;
    let head = &body[..body.find("\n---")?];
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut current = String::new();
    for line in head.lines() {
        match line.split_once(':').filter(|_| !line.starts_with([' ', '\t', '-'])) {
            Some((key, value)) => {
                current = key.trim().to_string();
                let value = value.trim();
                let block = matches!(value, ">" | ">-" | "|" | "|-" | ">+" | "|+");
                fields.insert(current.clone(), if block { String::new() } else { value.trim_matches(['"', '\'']).to_string() });
            }
            None => {
                if let Some(value) = fields.get_mut(&current) {
                    if !value.is_empty() {
                        value.push(' ');
                    }
                    value.push_str(line.trim());
                }
            }
        }
    }
    let description = fields.remove("description").unwrap_or_default().replace("\\\"", "\"");
    let about = description.to_lowercase();
    let manual = fields.get("disable-model-invocation").is_some_and(|v| v == "true") || about.contains("only when the user invokes") || about.contains("only when the user calls");
    Some(Front { name: fields.remove("name").filter(|n| !n.is_empty())?, description, manual })
}

/// The form of a name that can be typed after "/".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "skill".into() } else { out }
}

fn incompatible(description: &str) -> Option<String> {
    let text = description.to_lowercase();
    ["executor", "connected roblox client", "live game client"]
        .iter()
        .any(|w| text.contains(w))
        .then(|| "Controls a live game client. RoVora Studio only works with Roblox Studio.".into())
}

pub fn roots(project: Option<&Path>, library: &Path) -> Vec<(String, PathBuf)> {
    let mut roots = vec![("RoVora".to_string(), library.join("skills"))];
    for (base, prefix) in [(project.map(Path::to_path_buf), "Project "), (std::env::home_dir(), "")] {
        let Some(base) = base else { continue };
        for (folder, label) in [(".codex", "Codex"), (".claude", "Claude"), (".agents", "Agents")] {
            roots.push((format!("{prefix}{label}"), base.join(folder).join("skills")));
        }
    }
    roots
}

pub fn discover(roots: &[(String, PathBuf)]) -> Vec<Skill> {
    let mut skills = vec![];
    for (source, root) in roots {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let folder = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let page = folder.join("SKILL.md");
            let Some((text, _)) = Some(&page).filter(|p| p.is_file()).and_then(|p| files::text(p).ok()) else { continue };
            let Some(front) = front_matter(&text) else { continue };
            skills.push(Skill {
                id: format!("{}/{}", source.to_lowercase().replace(' ', "-"), front.name), incompatible: incompatible(&front.description),
                name: front.name, description: front.description, manual: front.manual, source: source.clone(), folder, duplicates: vec![],
            });
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.source.cmp(&b.source)));
    let all: Vec<(String, String)> = skills.iter().map(|s| (s.name.clone(), s.source.clone())).collect();
    for skill in &mut skills {
        skill.duplicates = all.iter().filter(|(n, s)| *n == skill.name && *s != skill.source).map(|(_, s)| s.clone()).collect();
    }
    skills
}

/// Two words are close when they are equal or share a long start, as in "animate" and "animation".
fn close(a: &str, b: &str) -> bool {
    let shared = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    a == b || (shared >= 4 && shared + 3 >= a.chars().count().min(b.chars().count()) && shared + 5 >= a.chars().count().max(b.chars().count()))
}

fn tokens(text: &str) -> Vec<String> {
    const COMMON: [&str; 34] = [
        "the", "and", "for", "with", "that", "this", "from", "into", "when", "use", "make", "can", "you", "your", "are", "not", "all", "any", "please", "want", "need", "like", "just", "how", "what", "its", "also",
        "roblox", "skill", "skills", "using", "should", "one", "add",
    ];
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2 || matches!(*w, "ui" | "3d")).filter(|w| !COMMON.contains(w)).map(Into::into).collect()
}

/// Ranks skills by the words they share with a task. Rare words and words in a name count for more.
pub fn search<'a>(skills: impl IntoIterator<Item = &'a Skill>, query: &str) -> Vec<&'a Skill> {
    let skills: Vec<(&Skill, Vec<String>, Vec<String>)> = skills.into_iter().map(|s| (s, tokens(&s.name), tokens(&s.description))).collect();
    let mut asked = tokens(query);
    asked.sort();
    asked.dedup();
    if query.trim().is_empty() {
        return skills.into_iter().map(|(s, ..)| s).collect();
    }
    let has = |words: &[String], w: &str| words.iter().any(|n| close(n, w));
    let mut scores = vec![0.0f32; skills.len()];
    for w in &asked {
        let hits: Vec<(usize, f32)> = skills.iter().enumerate().filter_map(|(i, (_, name, about))| match (has(name, w), has(about, w)) {
            (true, _) => Some((i, 2.5)),
            (_, true) => Some((i, 1.0)),
            _ => None,
        }).collect();
        let rare = (1.0 + skills.len() as f32 / hits.len().max(1) as f32).ln();
        for (i, weight) in hits {
            scores[i] += weight * rare;
        }
    }
    // A search box also matches part of a name that is still being typed.
    let part = slug(query);
    let mut hits: Vec<(f32, &Skill)> = skills.iter().zip(scores).map(|((s, ..), score)| (score + if part.len() > 1 && slug(&s.name).contains(&part) { 50.0 } else { 0.0 }, *s)).filter(|(n, _)| *n > 0.0).collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().map(|(_, s)| s).collect()
}

/// The skill a name stands for. With several copies, one that is on wins, then RoVora's own.
pub fn resolve<'a>(skills: &'a [Skill], enabled: &[String], name: &str) -> Option<&'a Skill> {
    let name = slug(name);
    skills.iter().filter(|s| s.incompatible.is_none() && slug(&s.name) == name).min_by_key(|s| (!enabled.contains(&s.id), s.source != "RoVora"))
}

/// The skills that are on and usable, one per name.
pub fn active<'a>(skills: &'a [Skill], enabled: &[String]) -> Vec<&'a Skill> {
    let mut out: Vec<&Skill> = vec![];
    for s in skills.iter().filter(|s| enabled.contains(&s.id)) {
        if let Some(best) = resolve(skills, enabled, &s.name).filter(|b| !out.iter().any(|o| o.id == b.id)) {
            out.push(best);
        }
    }
    out
}

/// Skills called with "/name" in a message, in order.
pub fn called<'a>(skills: &'a [Skill], enabled: &[String], text: &str) -> Vec<&'a Skill> {
    let mut out: Vec<&Skill> = vec![];
    for word in text.split_whitespace() {
        let Some(name) = word.strip_prefix('/').map(|n| n.trim_end_matches(['.', ',', ':', ';', '!', '?', ')'])).filter(|n| !n.is_empty() && !n.contains(['/', '\\'])) else { continue };
        if let Some(s) = resolve(skills, enabled, name).filter(|s| !out.iter().any(|o| o.id == s.id)) {
            out.push(s);
        }
    }
    out
}

fn short(s: &Skill, limit: usize) -> String {
    let about: String = s.description.chars().take(limit).collect();
    format!("- {}: {}{}", s.name, about.trim_end(), if about.len() < s.description.len() { "…" } else { "" })
}

/// The note RoVora adds under a message so the agent uses the right skills. Empty when none apply.
///
/// `all_names` lists every skill that is on. It is needed once per conversation and after a change.
pub fn note(skills: &[Skill], enabled: &[String], text: &str, all_names: bool) -> String {
    let called = called(skills, enabled, text);
    let choice: Vec<&Skill> = active(skills, enabled).into_iter().filter(|s| !s.manual && !called.iter().any(|c| c.id == s.id)).collect();
    let best = search(choice.iter().copied(), text);
    let mut out = String::new();
    for (i, s) in called.iter().enumerate() {
        // Long pages would crowd out the task, so only the first ones are included whole.
        match load(s, None).ok().filter(|_| i < 2) {
            Some(body) => out.push_str(&format!("The user called the skill \"{}\". Follow it for this message.\n<skill name=\"{}\">\n{body}\n</skill>\n", s.name, s.name)),
            None => out.push_str(&format!("The user called the skill \"{}\". Read it with the rovora skills tool (name: {}) and follow it.\n", s.name, s.name)),
        }
    }
    if !choice.is_empty() {
        out.push_str(if called.is_empty() {
            "The user turned skills on. Before you start, choose the skill that fits this task best, read it with the rovora skills tool (name: <skill>) and follow it. Combine two if the task needs both. If none fits, or this is only a question or small talk, work without one. Start your answer by naming the skill you used in a few words.\n"
        } else {
            "Other skills are on too. Read one with the rovora skills tool only if the called skill does not cover part of the task.\n"
        });
        if !best.is_empty() {
            out.push_str("Closest matches by wording, which may be wrong:\n");
            out.push_str(&best.iter().take(8).map(|s| short(s, 200)).collect::<Vec<_>>().join("\n"));
            out.push('\n');
        }
        if all_names {
            out.push_str(&format!("All skills that are on: {}\n", choice.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    if out.is_empty() { out } else { format!("\n\n<rovora-skills>\n{out}</rovora-skills>") }
}

/// Installed skills that the page of `skill` points to, such as a shared base mode.
pub fn companions<'a>(skills: &'a [Skill], enabled: &[String], skill: &Skill) -> Vec<&'a Skill> {
    let text = files::text(&skill.folder.join("SKILL.md")).map(|t| t.0).unwrap_or_default();
    skills.iter().filter(|s| s.name != skill.name && text.contains(&format!("skills/{}/", s.name))).filter_map(|s| resolve(skills, enabled, &s.name)).collect()
}

/// Every file in the skill as a path from its folder, with forward slashes.
fn contents(folder: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::packs::listing(folder).iter().filter_map(|p| p.strip_prefix(folder).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).collect();
    out.sort();
    out
}

/// A file or folder inside the skill's own folder.
///
/// Agents write paths in many ways: with the skill's folder in front, only the file's name, or other letter case.
pub fn locate(skill: &Skill, file: &str) -> Result<PathBuf, String> {
    let root = files::retry(|| skill.folder.canonicalize()).map_err(|e| files::explain(&skill.folder, &e))?;
    let asked = file.trim().trim_matches(['"', '\'', '`']).replace('\\', "/");
    let asked = asked.rsplit_once(&format!("skills/{}/", skill.name)).map_or(asked.as_str(), |(_, rest)| rest).trim_start_matches("./").trim_end_matches('/');
    if let Ok(path) = root.join(asked).canonicalize() {
        return if path.starts_with(&root) { Ok(path) } else { Err("That file is outside the skill. Give a path inside it.".into()) };
    }
    let all = contents(&root);
    let (low, name) = (asked.to_lowercase(), asked.rsplit('/').next().unwrap_or(asked).to_lowercase());
    let ends: Vec<&String> = all.iter().filter(|p| p.to_lowercase() == low || p.to_lowercase().ends_with(&format!("/{name}"))).collect();
    // One match is what was meant. Several would be a guess.
    if let [only] = ends.as_slice() {
        return Ok(root.join(only));
    }
    let shown = if ends.is_empty() { all.iter().collect() } else { ends };
    let more = if shown.len() > 60 { format!("\n[{} more]", shown.len() - 60) } else { String::new() };
    Err(format!("{} has no file {asked}. It has:\n{}{more}", skill.name, shown.into_iter().take(60).cloned().collect::<Vec<_>>().join("\n")))
}

/// Reads SKILL.md, with where its files are, or one file inside the skill's own folder.
pub fn load(skill: &Skill, file: Option<&str>) -> Result<String, String> {
    let path = locate(skill, file.unwrap_or("SKILL.md"))?;
    if path.is_dir() {
        let all = contents(&path);
        let more = if all.len() > 200 { format!("\n[{} more]", all.len() - 200) } else { String::new() };
        return Ok(format!("{} is a folder. Read one of its files by path:\n{}{more}", file.unwrap_or_default(), all.into_iter().take(200).collect::<Vec<_>>().join("\n")));
    }
    let (text, _) = files::text(&path)?;
    const LIMIT: usize = 40_000;
    let text = if text.len() <= LIMIT {
        text
    } else {
        let end = (0..=LIMIT).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        format!("{}\n\n[Cut at {LIMIT} of {} bytes]", &text[..end], text.len())
    };
    if file.is_some() {
        return Ok(text);
    }
    let mut entries: Vec<String> = fs::read_dir(&skill.folder).into_iter().flatten().flatten().filter(|e| e.file_name() != "SKILL.md").map(|e| format!("{}{}", e.file_name().to_string_lossy(), if e.path().is_dir() { "/" } else { "" })).collect();
    entries.sort();
    entries.truncate(40);
    Ok(format!(
        "[Skill folder: {}\nPaths in this skill start there. Contents: {}. Read its texts and pictures with the rovora skills tool (name: {}, file: <path>). \
Where it points to ~/.claude/skills/<other>, read skill <other> the same way. It may be written for another app: use the tools you have, and keep RoVora's own rules on approvals, uploads and Studio.]\n\n{text}",
        skill.folder.display(), if entries.is_empty() { "SKILL.md only".into() } else { entries.join(", ") }, skill.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, Vec<Skill>) {
        let dir = tempfile::tempdir().unwrap();
        let make = |folder: &str, text: &str| {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
            fs::write(dir.path().join(folder).join("SKILL.md"), text).unwrap();
        };
        make("rovora/a", "---\nname: stud-ui\ndescription: >-\n  Build chunky\n  menus: fast\n---\nBody of stud");
        make("rovora/b", "---\r\nname: live\r\ndescription: Uses roblox-executor-mcp\r\n---\r\n");
        make("rovora/c", "no front matter");
        make("rovora/d", "---\nname: combat-animation\ndescription: Sword attacks and walk cycles\n---\nSwing");
        make("rovora/e", "---\nname: copy-mode\ndescription: Copies a menu. Use only when the user invokes /copy-mode.\n---\nRead ~/.claude/skills/stud-ui/SKILL.md");
        make("codex/a", "---\nname: stud-ui\ndescription: Older menus\n---\nOld");
        fs::write(dir.path().join("rovora/secret.txt"), "x").unwrap();
        let skills = discover(&[("Codex".into(), dir.path().join("codex")), ("RoVora".into(), dir.path().join("rovora"))]);
        (dir, skills)
    }

    #[test]
    fn reads_folded_descriptions_flags_executors_and_stays_inside() {
        let (_dir, skills) = library();
        assert_eq!(skills.len(), 5);
        let get = |id: &str| skills.iter().find(|s| s.id == id).unwrap();
        assert!(get("rovora/live").incompatible.is_some());
        assert_eq!(get("rovora/stud-ui").description, "Build chunky menus: fast");
        assert_eq!(get("rovora/stud-ui").duplicates, ["Codex"]);
        assert!(get("rovora/copy-mode").manual && !get("rovora/stud-ui").manual);
        assert_eq!(search(&skills, "animate a sword attack")[0].name, "combat-animation");
        assert_eq!(search(&skills, "comb")[0].name, "combat-animation");
        assert!(load(get("rovora/stud-ui"), None).unwrap().ends_with("Body of stud"));
        assert!(load(get("rovora/stud-ui"), Some("../secret.txt")).is_err());
        assert!(load(get("rovora/stud-ui"), Some("../../rovora/secret.txt")).is_err());
    }

    #[test]
    fn a_skill_path_can_be_a_folder_or_written_loosely() {
        let (dir, skills) = library();
        let skill = skills.iter().find(|s| s.id == "rovora/stud-ui").unwrap();
        let folder = dir.path().join("rovora/a/references/images");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Shop.PNG"), "x").unwrap();
        fs::write(dir.path().join("rovora/a/references/rules.md"), "Rules").unwrap();
        // Windows calls reading a folder "access denied". The agent gets its contents instead.
        assert!(load(skill, Some("references/images")).unwrap().ends_with("Shop.PNG"));
        assert!(load(skill, Some("references\\images\\")).unwrap().ends_with("Shop.PNG"));
        for path in ["references/rules.md", "./references/rules.md", "~/.claude/skills/stud-ui/references/rules.md", "rules.md", "`RULES.md`"] {
            assert_eq!(load(skill, Some(path)).unwrap(), "Rules", "{path}");
        }
        assert!(load(skill, Some("colours.md")).unwrap_err().contains("references/rules.md"));
        assert!(load(skill, Some("")).unwrap().contains("SKILL.md"));
    }

    #[test]
    fn a_called_skill_is_included_and_others_are_offered() {
        let (_dir, skills) = library();
        let on: Vec<String> = ["codex/stud-ui", "rovora/combat-animation", "rovora/copy-mode"].map(Into::into).into();

        // The copy that is on wins. RoVora's copy wins when none is.
        assert_eq!(called(&skills, &on, "Use /stud-ui, please")[0].id, "codex/stud-ui");
        assert_eq!(called(&skills, &[], "/STUD-UI")[0].id, "rovora/stud-ui");
        assert!(called(&skills, &on, "open C:/stud-ui or /live or and/or").is_empty());

        let note_for = |text: &str| note(&skills, &on, text, true);
        let picked = note_for("make a sword attack");
        assert!(picked.contains("- combat-animation") && picked.contains("All skills that are on: combat-animation, stud-ui"));
        // A skill that waits to be called is never suggested.
        assert!(!note_for("copies a menu").contains("copy-mode"));
        // It still works when it is called, even while it is off.
        assert!(note(&skills, &[], "/copy-mode this", true).contains("Read ~/.claude/skills/stud-ui"));
        assert_eq!(companions(&skills, &on, skills.iter().find(|s| s.name == "copy-mode").unwrap())[0].id, "codex/stud-ui");
        assert!(note(&skills, &[], "hello", true).is_empty());
    }
}
