//! Command-line entry points: the agent tool server and headless checks.

use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

use rovora_agents::{Access, Agent, Config, Tools, Turn};
use rovora_contracts::{AgentEvent, Decision, Provider};
use rovora_design::{Action, Device, Op, PropValue, ScreenSpec, StyleProfile, Thresholds, View, kits::KITS, spec::AssetMap};
use rovora_project::{Store, Workspace, packs, skills};
use rovora_studio_gateway::Gateway;

use crate::flow;

const HELP: &str = "RoVora Studio

  rovora-studio                          Open the app
  rovora-studio --project <folder>       Open the app on a project
  rovora-studio mcp --project <folder>   Serve RoVora's tools to an agent over stdio
  rovora-studio add <pack> [<pack>...]    Add skills and icon packs from .zip, .skill or folders, turned on
  rovora-studio doctor                   Check providers and Studio
  rovora-studio ask --project <folder> --provider codex|claude|opencode [--model M] [--effort E] [--attach <file>]... [--paste <text file>] <prompt>
  rovora-studio render --project <folder> --screen <id> --out <folder> [--device <name or 1280x720>] [--time <seconds>]
                                         Draw a screen or draft on every device, or on one
  rovora-studio verify --project <folder> [--studio <window name>] [--place <file.rbxlx>] [--screen <id>] [--out <folder>]
                                         Install, test and undo a settings menu in a disposable place
";

pub fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

pub fn tools(project: &Path, lookup: bool) -> Option<Tools> {
    Some(Tools { command: std::env::current_exe().ok()?, args: vec!["mcp".into(), "--project".into(), project.to_string_lossy().into_owned(), "--library".into(), packs::home().to_string_lossy().into_owned(), "--pictures".into(), if lookup { "look-up" } else { "kept-only" }.into()] })
}

/// Runs a subcommand, or returns `None` to open the window.
pub fn run(args: &[String]) -> Option<i32> {
    let project = option(args, "--project").map(PathBuf::from);
    let need = || project.clone().filter(|p| p.is_dir()).ok_or_else(|| "--project must name an existing folder".to_string());
    let result = match args.first().map(String::as_str) {
        Some("mcp") => need().and_then(|p| rovora_bridge::Bridge::new(&p).with_library(option(args, "--library").map_or_else(packs::home, PathBuf::from)).with_previews(flow::pictures(), option(args, "--pictures") == Some("look-up")).serve(std::io::stdin().lock(), std::io::stdout().lock()).map_err(|e| e.to_string())),
        // Used by the window itself, so that a damaged file can only end this process.
        Some("read-attachment") => match args {
            [_, source, folder] => rovora_attach::open(Path::new(source), Path::new(folder)).map(|a| println!("{}", serde_json::to_string(&a).unwrap_or_default())),
            _ => Err("read-attachment needs a file and a folder".into()),
        },
        Some("add") => add(&args[1..]),
        Some("doctor") => doctor(),
        Some("ask") => need().and_then(|p| ask(&p, args)),
        Some("render") => need().and_then(|p| render(&p, args)),
        Some("verify") => need().and_then(|p| verify(&p, args)),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(())
        }
        _ => return None,
    };
    let code = match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    };
    if matches!(args[0].as_str(), "mcp" | "read-attachment") {
        rovora_attach::leave(code);
    }
    Some(code)
}

fn doctor() -> Result<(), String> {
    for provider in Provider::ALL {
        let Some(install) = rovora_agents::find(provider, None) else {
            println!("{}: not found", provider.label());
            continue;
        };
        println!("{} {} ({}) {}", provider.label(), install.version, install.origin, install.path.display());
        let config = Config { provider, install, cwd: std::env::temp_dir(), resume: None, instructions: String::new(), tools: None, folders: vec![], access: Access::ReadOnly, compact: Default::default() };
        match Agent::connect(config) {
            Ok((_agent, events)) => match events.recv_blocking() {
                Ok(AgentEvent::Ready { account, billing, models, .. }) => {
                    println!("  {account} · {billing}");
                    for m in models {
                        println!("  {} [{}]{}", m.name, m.efforts.join(" "), if m.is_default { " default" } else { "" });
                    }
                }
                other => println!("  {other:?}"),
            },
            Err(e) => println!("  {e}"),
        }
    }
    match Gateway::connect() {
        Ok(g) => {
            println!("Studio MCP: {}", g.server_version());
            let studios = g.studios()?;
            println!("  {}", if studios.is_empty() { "no Studio window connected".into() } else { studios.iter().map(|s| format!("{} ({})", s.name, s.id)).collect::<Vec<_>>().join(", ") });
        }
        Err(e) => println!("Studio MCP: {e}"),
    }
    Ok(())
}

fn ask(project: &Path, args: &[String]) -> Result<(), String> {
    let provider = option(args, "--provider").and_then(Provider::from_key).ok_or("--provider must be codex, claude or opencode")?;
    let prompt = args.last().filter(|p| !p.starts_with("--") && args.len() > 5).ok_or("Add a prompt at the end")?;
    let library = packs::home();
    let (all, on) = (skills::discover(&skills::roots(Some(project), &library)), Workspace::new(project).enabled_skills(&library));
    Workspace::new(project).note_called(skills::called(&all, &on, prompt).into_iter().flat_map(|s| skills::companions(&all, &on, s).into_iter().chain([s])).map(|s| s.id.clone()))?;
    let prompt = format!("{prompt}{}", skills::note(&all, &on, prompt, true));
    let mut files = vec![];
    for (i, pair) in args.windows(2).filter(|w| w[0] == "--attach").enumerate() {
        files.push(rovora_attach::open_apart(Path::new(&pair[1]), &packs::home().join("attachments").join(format!("ask-{}-{i}", std::process::id())))?);
    }
    if let Some(path) = option(args, "--paste") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        files.push(rovora_attach::paste(&text, &packs::home().join("attachments").join(format!("ask-{}-paste", std::process::id())))?);
    }
    let (brief, images) = rovora_attach::brief(&files);
    let opening = if option(args, "--resume").is_none() { rovora_bridge::opening(project) } else { String::new() };
    let prompt = format!("{opening}{prompt}{brief}");
    let install = rovora_agents::find(provider, None).ok_or_else(|| format!("{} is not installed", provider.label()))?;
    let config = Config {
        provider, install, cwd: project.into(), resume: option(args, "--resume").map(Into::into),
        instructions: rovora_bridge::INSTRUCTIONS.into(), tools: tools(project, true), folders: vec![rovora_project::packs::home()], access: Access::ReadOnly, compact: Default::default(),
    };
    let (agent, events) = Agent::connect(config)?;
    let started = Instant::now();
    // OpenCode re-announces its models whenever the catalog changes; the turn is sent once.
    let mut sent = false;
    while let Ok(event) = events.recv_blocking() {
        match event {
            AgentEvent::Ready { version, billing, .. } => {
                println!("[{:.1}s] ready {version} · {billing}", started.elapsed().as_secs_f32());
                if !sent {
                    sent = true;
                    agent.turn(Turn { text: prompt.clone(), images: images.clone(), model: option(args, "--model").map(Into::into), effort: option(args, "--effort").map(Into::into), compact: false });
                }
            }
            AgentEvent::PermissionRequested { request_id, title, detail, .. } => {
                // Headless runs may use RoVora's own draft tools and nothing else.
                let ours = title.contains("rovora");
                println!("[{:.1}s] permission: {title} {detail} -> {}", started.elapsed().as_secs_f32(), if ours { "allow" } else { "deny" });
                agent.decide(&request_id, if ours { Decision::AllowOnce } else { Decision::Deny });
            }
            AgentEvent::MessageDelta { .. } | AgentEvent::ReasoningDelta { .. } => {}
            AgentEvent::TurnCompleted { turn_id } => {
                println!("[{:.1}s] completed {turn_id}", started.elapsed().as_secs_f32());
                return Ok(());
            }
            AgentEvent::TurnFailed { message, .. } => return Err(message),
            AgentEvent::Disconnected { reason } => return Err(reason),
            other => {
                let text = format!("{other:?}");
                println!("[{:.1}s] {}", started.elapsed().as_secs_f32(), text.chars().take(700).collect::<String>());
            }
        }
    }
    Err("The provider closed without finishing".into())
}

fn render(project: &Path, args: &[String]) -> Result<(), String> {
    let workspace = Workspace::new(project);
    let id = option(args, "--screen").ok_or("--screen is required")?;
    let draft = workspace.drafts().into_iter().find(|d| d.screen_id == id);
    let spec = match draft { Some(d) => d, None => workspace.screen(id)?.ok_or("That screen does not exist")? };
    let out = PathBuf::from(option(args, "--out").ok_or("--out is required")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let style = workspace.style()?;
    let art = flow::art(rovora_assets::Library::open(project).ok().as_ref());
    let notes = skills::notes(Some(project), &packs::home());
    match art.fetch(&art.wanted(&spec), |id| rovora_render::neighbours(&notes, id)) {
        Ok(n) => println!("{n} Roblox pictures loaded"),
        Err(e) => println!("{e}"),
    }
    let only = option(args, "--device");
    let time = option(args, "--time").and_then(|t| t.parse().ok());
    let custom = only.and_then(|o| o.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    let devices = match custom {
        Some((width, height)) => vec![Device { name: "Custom".into(), width, height, insets: [0.0, 58.0, 0.0, 0.0], touch: false }],
        None => Device::presets().into_iter().filter(|d| only.is_none_or(|o| o == d.name)).collect(),
    };
    for device in devices {
        for view in View::reachable(&spec) {
            let view = View { time, ..view };
            let started = Instant::now();
            let placed = rovora_design::solve(&spec, &style, art.assets(), &device, &view);
            let solved = started.elapsed();
            let picture = rovora_render::paint(&placed, &device, 1.0, &art, Default::default()).ok_or("The picture is too large")?;
            let name = format!("{id}-{}-{}.png", device.name, view.label).to_lowercase().replace(' ', "-");
            println!("{name}: laid out in {} ms, drawn in {} ms", solved.as_millis(), (started.elapsed() - solved).as_millis());
            picture.save_png(out.join(name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn add(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("Name at least one .zip, .skill or folder".into());
    }
    let home = packs::home();
    let mut failed = 0;
    for path in paths {
        match packs::import(Path::new(path), &home) {
            Ok(done) => {
                let mut choices = packs::Choices::load(&home);
                let on = choices.skills.get_or_insert_default();
                on.extend(done.skills.iter().map(|n| format!("rovora/{n}")));
                on.sort();
                on.dedup();
                choices.save(&home)?;
                println!("{path}: {}", done.summary());
            }
            Err(e) => {
                failed += 1;
                println!("{path}: {e}");
            }
        }
    }
    if failed == 0 { Ok(()) } else { Err(format!("{failed} of {} could not be added", paths.len())) }
}

/// The first vertical slice, end to end, against a real Studio.
fn verify(project: &Path, args: &[String]) -> Result<(), String> {
    let step = |n: u32, text: &str| println!("[{n}] {text}");
    let out = option(args, "--out").map_or_else(|| project.join(".rovora").join("evidence"), PathBuf::from);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let gateway = Gateway::connect()?;
    step(1, &format!("Connected to {}", gateway.server_version()));
    let deadline = Instant::now() + Duration::from_secs(50);
    let studios = loop {
        let mut found = gateway.studios()?;
        if let Some(name) = option(args, "--studio") {
            found.retain(|s| s.name.contains(name));
        }
        if !found.is_empty() || Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    let [studio] = studios.as_slice() else {
        return Err(format!("Expected exactly one Studio window, found {}. Verification never guesses which place to change.", studios.len()));
    };
    if let Some(place) = option(args, "--place") {
        step(2, &format!("open_place: {}", gateway.open_file(studio, Path::new(place))?.chars().take(200).collect::<String>()));
    }
    let studio = gateway.studios()?.into_iter().find(|s| s.id == studio.id).ok_or("Studio closed")?;
    let target = gateway.pin(&studio)?;
    if target.place_id != 0 {
        return Err(format!("{} is a published place. Verification only runs on an unpublished local file.", target.place_name));
    }
    step(3, &format!("Pinned {} (place {}, game {})", target.place_name, target.place_id, target.game_id));

    let workspace = Workspace::new(project);
    let style = workspace.style()?;
    let spec = match option(args, "--screen") {
        Some(id) => workspace.screen(id)?.or_else(|| workspace.drafts().into_iter().find(|d| d.screen_id == id)).ok_or("That screen does not exist")?,
        None => KITS[0].build(&style),
    };
    let assets = workspace.asset_map();
    let mut store = Store::in_memory()?;
    let key = project.to_string_lossy().into_owned();
    let change = flow::preview(&gateway, &store, &key, &spec, &style, &assets, &Default::default())?;
    step(4, &format!("Preview: {} operations, {} conflicts, hash {}", change.ops.len(), change.conflicts.len(), &change.hash[..12]));
    let applied = flow::apply(&gateway, &mut store, &key, &spec, &change)?;
    step(5, &format!("Applied {}; Studio undo recorded: {}; unconfirmed: {:?}", applied.report.applied, applied.report.recorded, applied.unconfirmed));
    let again = flow::preview(&gateway, &store, &key, &spec, &style, &assets, &Default::default())?;
    step(6, &format!("Second preview: {} operations, {} conflicts (expected 0, 0)", again.ops.len(), again.conflicts.len()));

    let mut problems: Vec<String> = applied.unconfirmed;
    if !again.ops.is_empty() || !again.conflicts.is_empty() {
        problems.push(format!("not idempotent: {:?} {:?}", again.ops.first(), again.conflicts.first()));
    }
    match flow::measure(&gateway, &spec, &Device::presets(), &Thresholds::default()) {
        Ok((rows, findings)) => {
            step(7, &format!("Studio layout: {} device/state runs, {} elements, {} findings", rows.len(), rows.iter().map(|r| r.2.len()).sum::<usize>(), findings.len()));
            let deviation = compare(&spec, &style, &assets, &rows);
            println!("    largest synthetic-vs-Studio difference: {deviation}");
            for f in &findings {
                println!("    {} {} [{} / {}] {}", f.rule, f.node, f.device, f.state, f.observed);
            }
            std::fs::write(out.join("layout.json"), serde_json::to_string_pretty(&rows).unwrap_or_default()).map_err(|e| e.to_string())?;
        }
        Err(e) => problems.push(format!("Studio layout: {e}")),
    }

    println!("    play: {}", gateway.play(true)?.chars().take(120).collect::<String>());
    let tested = flow::interact(&gateway, &spec, |name, bytes| std::fs::write(out.join(format!("{}-{name}.png", spec.screen_id)), bytes).map_err(|e| e.to_string()));
    let stopped = gateway.play(false);
    for step in tested? {
        println!("    {} {}", if step.ok { "PASS" } else { "FAIL" }, step.text);
        if !step.ok {
            problems.push(step.text);
        }
    }
    stopped?;
    step(8, "Playtest finished");

    // Somebody edits a label by hand, then the change is undone. Their edit must survive.
    let label = change.desired.instances.iter().find(|(_, i)| i.class == "TextLabel" && i.props.contains_key("Text"));
    let edit = label.map(|(id, i)| {
        let after = PropValue::Text("Edited by hand".into());
        (Op::Set { id: id.clone(), prop: "Text".into(), before: i.props["Text"].clone(), after: after.clone() }, Op::Set { id: id.clone(), prop: "Text".into(), before: after, after: i.props["Text"].clone() })
    });
    if let Some((edit, _)) = &edit {
        gateway.apply(&spec.screen_id, std::slice::from_ref(edit), false, "Manual edit")?;
        let again = flow::preview(&gateway, &store, &key, &spec, &style, &assets, &Default::default())?;
        step(9, &format!("After a manual edit to {}: {} operations would run, so the edit is kept", edit.id(), again.ops.len()));
        if !again.ops.is_empty() {
            problems.push("a manual edit would have been overwritten".into());
        }
    }
    let point = store.checkpoints(&key, &target)?.remove(0);
    let undone = flow::undo(&gateway, &mut store, &key, &point)?;
    let left = gateway.observe(&spec)?.snapshot.instances;
    step(10, &format!("Undo: {} applied, {} kept because of the edit: {:?}", undone.applied, undone.skipped.len(), left.keys().collect::<Vec<_>>()));
    if let Some((edit, revert)) = edit {
        if !left.contains_key(edit.id()) {
            problems.push("undo removed the manual edit".into());
        }
        // Leave the disposable place as it was found.
        gateway.apply(&spec.screen_id, &[revert], false, "Remove manual edit")?;
        gateway.apply(&spec.screen_id, &rovora_design::undo_plan(&point.ops), true, "Clean up")?;
    }
    let left = gateway.observe(&spec)?.snapshot.instances.len();
    if left != 0 {
        problems.push(format!("{left} instances left after cleaning up"));
    }
    if problems.is_empty() {
        println!("PASS");
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Compares RoVora's preview with Roblox's own numbers.
fn compare(spec: &ScreenSpec, style: &StyleProfile, assets: &AssetMap, rows: &flow::Measurements) -> String {
    // Studio measures the edit-time copy, where toggles have not been restyled yet.
    let mut still = spec.clone();
    still.bindings.retain(|b| !matches!(b.action, Action::ToggleValue { .. }));
    let spec = &still;
    let mut worst = (0.0f64, String::from("none"));
    for (device, label, measured) in rows {
        let Some(device) = Device::presets().into_iter().find(|d| d.name == *device) else { continue };
        let Some(view) = View::reachable(spec).into_iter().find(|v| v.label == *label) else { continue };
        let area = device.area(spec.insets());
        for p in rovora_design::solve(spec, style, assets, &device, &view) {
            if let Some(m) = measured.iter().find(|m| m.id == p.id) {
                let gap = [(p.rect.x - area.x - m.x).abs(), (p.rect.y - area.y - m.y).abs(), (p.rect.w - m.w).abs(), (p.rect.h - m.h).abs()].into_iter().fold(0.0, f64::max);
                if gap > worst.0 {
                    worst = (gap, format!("{gap:.1} px at {} on {} ({label})", p.id, device.name));
                }
            }
        }
    }
    worst.1
}
