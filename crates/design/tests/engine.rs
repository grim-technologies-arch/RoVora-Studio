//! Runs the exact Luau that RoVora sends to Studio against a mock object tree.
//! This proves the generated code's logic. It does not prove Studio compatibility.

use std::collections::BTreeMap;

use mlua::{Lua, LuaSerdeExt, SerializeOptions, Value as LuaValue};
use rovora_contracts::StudioTarget;
use rovora_design::{compiler::*, kits::KITS, luau, spec::*, style::StyleProfile, *};
use serde_json::{Value as Json, json};

struct Studio {
    lua: Lua,
    place: StudioTarget,
}

impl Studio {
    fn new() -> Self {
        let lua = Lua::new();
        let options = SerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false);
        let g = lua.globals();
        g.set("DECODE", lua.create_function(move |lua, s: String| lua.to_value_with(&serde_json::from_str::<Json>(&s).unwrap(), options)).unwrap()).unwrap();
        // Roblox encodes an empty table as [], so the mock must too.
        fn list_empties(v: &mut Json) {
            match v {
                Json::Object(m) if m.is_empty() => *v = json!([]),
                Json::Object(m) => m.values_mut().for_each(list_empties),
                Json::Array(a) => a.iter_mut().for_each(list_empties),
                _ => {}
            }
        }
        g.set("ENCODE", lua.create_function(|lua, v: LuaValue| {
            let mut json: Json = lua.from_value(v)?;
            list_empties(&mut json);
            Ok(json.to_string())
        }).unwrap()).unwrap();
        g.set("DEFAULTS", lua.create_function(|lua, class: String| {
            use schema::Kind;
            let t = lua.create_table()?;
            for name in schema::prop_names(&class) {
                let code = match schema::prop(&class, name).unwrap() {
                    Kind::Bool => (name == "Visible" || name == "Enabled").to_string(),
                    Kind::Number { .. } => "0".into(),
                    Kind::Text | Kind::Asset => "''".into(),
                    Kind::UDim => "UDim.new(0,0)".into(),
                    Kind::UDim2 => "UDim2.new(0,0,0,0)".into(),
                    Kind::Vector2 if name == "MaxSize" => "Vector2.new(math.huge,math.huge)".into(),
                    Kind::Vector2 => "Vector2.new(0,0)".into(),
                    Kind::Rect => "Rect.new(0,0,0,0)".into(),
                    Kind::Color => "Color3.fromRGB(163,162,165)".into(),
                    Kind::Enum { name, items } => format!("Enum.{name}.{}", items[0]),
                    Kind::Colors => "ColorSequence.new({ColorSequenceKeypoint.new(0,Color3.fromRGB(255,255,255)),ColorSequenceKeypoint.new(1,Color3.fromRGB(255,255,255))})".into(),
                    Kind::Numbers => "NumberSequence.new({NumberSequenceKeypoint.new(0,0),NumberSequenceKeypoint.new(1,0)})".into(),
                };
                t.set(name, lua.load(format!("return {code}")).eval::<LuaValue>()?)?;
            }
            if class == "UIScale" { t.set("Scale", 1)?; }
            Ok(t)
        }).unwrap()).unwrap();
        lua.load(include_str!("mock.luau")).set_name("mock").exec().unwrap();
        let place = StudioTarget { studio_id: "s".into(), studio_name: "Test".into(), place_id: 7, game_id: 9, place_name: "Test".into() };
        Self { lua, place }
    }
    fn run(&self, code: &str) -> Result<Json, String> {
        let text: String = self.lua.load(code).eval().map_err(|e| e.to_string())?;
        let Some((key, count)) = luau::pieces(&text) else { return luau::reply(&text) };
        let mut whole = String::new();
        for i in 1..=count {
            let part: String = self.lua.load(luau::piece(&key, i)).eval().map_err(|e| e.to_string())?;
            whole.push_str(luau::inside(&part)?);
        }
        luau::decode(&whole)
    }
    fn exec(&self, code: &str) {
        self.lua.load(code).exec().unwrap();
    }
    fn eval(&self, code: &str) -> String {
        self.lua.load(format!("return tostring({code})")).eval().unwrap()
    }
    fn observe(&self, spec: &ScreenSpec) -> Observed {
        let json = self.run(&luau::observe(&spec.screen_id, &spec.root.instance_name(), Some(&self.place))).unwrap();
        luau::parse_observed(&spec.screen_id, json).unwrap()
    }
    fn apply(&self, screen: &str, ops: &[Op], soft: bool) -> Json {
        self.run(&luau::apply(screen, ops, soft, "test", &self.place)).unwrap()
    }
    fn install(&self, spec: &ScreenSpec, style: &StyleProfile, base: Option<&Snapshot>) -> ChangeSet {
        let desired = compile(spec, style, &AssetMap::new()).unwrap();
        let change = plan(&desired, &self.observe(spec), base, &BTreeMap::new()).unwrap();
        let reply = self.apply(&spec.screen_id, &change.ops, false);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(verify(&change.ops, &self.observe(spec)), Vec::<String>::new());
        change
    }
}

fn settings() -> (ScreenSpec, StyleProfile) {
    let style = StyleProfile::default();
    (KITS[0].build(&style), style)
}

#[test]
fn every_kit_is_valid_in_every_style_and_has_no_errors() {
    for style in StyleProfile::presets() {
        assert_eq!(style.validate(), Vec::<String>::new());
        for kit in KITS {
            let spec = kit.build(&style);
            assert_eq!(spec.validate(&style, &AssetMap::new()), Vec::<String>::new(), "{}", kit.id);
            let bad: Vec<String> = check(&spec, &style, &AssetMap::new(), &Device::presets(), &Thresholds::default())
                .into_iter().filter(|f| f.severity >= Severity::Warning)
                .map(|f| format!("{} {} {} [{} / {}] {}", kit.id, f.rule, f.node, f.device, f.state, f.observed)).collect();
            assert!(bad.is_empty(), "{} in {}:\n{}", kit.id, style.id, bad.join("\n"));
        }
    }
}

#[test]
fn compiling_is_deterministic_and_survives_a_json_round_trip() {
    let (spec, style) = settings();
    let again = ScreenSpec::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
    assert_eq!(spec, again);
    let hash = compile(&spec, &style, &AssetMap::new()).unwrap().hash();
    assert_eq!(hash, compile(&again, &style, &AssetMap::new()).unwrap().hash());
}

#[test]
fn installs_reads_back_and_is_idempotent() {
    for kit in KITS {
        let studio = Studio::new();
        let style = StyleProfile::default();
        let spec = kit.build(&style);
        let first = studio.install(&spec, &style, None);
        let again = plan(&first.desired, &studio.observe(&spec), Some(&first.desired), &BTreeMap::new()).unwrap();
        assert_eq!((again.ops, again.conflicts), (vec![], vec![]), "{}", kit.id);
    }
}

#[test]
fn style_change_updates_in_place_without_recreating() {
    let studio = Studio::new();
    let (spec, style) = settings();
    let first = studio.install(&spec, &style, None);
    studio.exec("KEEP = byId('music-row')");
    let mut candy = style.clone();
    candy.colors.insert("surface".into(), "#334455".into());
    let second = studio.install(&spec, &candy, Some(&first.desired));
    assert!(!second.ops.is_empty() && second.ops.iter().all(|op| matches!(op, Op::Set { .. })));
    assert_eq!(studio.eval("KEEP == byId('music-row')"), "true");
}

#[test]
fn manual_edits_become_conflicts_and_are_kept_by_default() {
    let studio = Studio::new();
    let (mut spec, style) = settings();
    let first = studio.install(&spec, &style, None);
    studio.exec("byId('music-label').Text = 'Tunes'");
    spec.root.find_mut("music-label").unwrap().props.insert("Text".into(), json!("Soundtrack"));
    let desired = compile(&spec, &style, &AssetMap::new()).unwrap();
    let kept = plan(&desired, &studio.observe(&spec), Some(&first.desired), &BTreeMap::new()).unwrap();
    assert_eq!(kept.conflicts.len(), 1);
    assert!(kept.ops.is_empty());
    let choice = BTreeMap::from([(("music-label".to_string(), "Text".to_string()), Resolution::UseDesign)]);
    let forced = plan(&desired, &studio.observe(&spec), Some(&first.desired), &choice).unwrap();
    assert_eq!(forced.ops.len(), 1);
}

#[test]
fn undo_removes_the_install_but_keeps_later_manual_edits() {
    let studio = Studio::new();
    let (spec, style) = settings();
    let change = studio.install(&spec, &style, None);
    studio.exec("byId('music-label').Text = 'Tunes'; local n = Instance.new('Frame'); n.Name = 'Mine'; n.Parent = byId('effects-row')");
    let reply = studio.apply(&spec.screen_id, &undo_plan(&change.ops), true);
    assert_eq!(reply["ok"], true);
    assert_eq!(studio.eval("byId('music-label').Text"), "Tunes");
    assert_eq!(studio.eval("byId('effects-row'):FindFirstChild('Mine') ~= nil"), "true");
    assert_eq!(studio.eval("byId('shake-row')"), "nil");
    assert!(reply["skipped"].as_array().unwrap().iter().any(|s| s["id"] == "music-label"));
}

#[test]
fn undo_of_an_untouched_install_leaves_nothing() {
    let studio = Studio::new();
    let (spec, style) = settings();
    let change = studio.install(&spec, &style, None);
    let reply = studio.apply(&spec.screen_id, &undo_plan(&change.ops), true);
    assert_eq!(reply["skipped"], json!([]));
    assert_eq!(studio.eval("#STARTER:GetChildren()"), "0");
}

#[test]
fn a_stale_plan_writes_nothing() {
    let studio = Studio::new();
    let (spec, style) = settings();
    let first = studio.install(&spec, &style, None);
    let mut candy = style.clone();
    candy.colors.insert("surface".into(), "#334455".into());
    let desired = compile(&spec, &candy, &AssetMap::new()).unwrap();
    let change = plan(&desired, &studio.observe(&spec), Some(&first.desired), &BTreeMap::new()).unwrap();
    studio.exec("byId('music-row').BackgroundColor3 = Color3.fromRGB(1,2,3)");
    let reply = studio.apply(&spec.screen_id, &change.ops, false);
    assert_eq!((reply["ok"].clone(), reply["applied"].clone()), (json!(false), json!(0)));
    assert_eq!(studio.eval("math.round(byId('effects-row').BackgroundColor3.R * 255)"), "23");
}

#[test]
fn refuses_the_wrong_place_and_unmanaged_names() {
    let studio = Studio::new();
    let (spec, style) = settings();
    let wrong = StudioTarget { place_id: 8, ..studio.place.clone() };
    let desired = compile(&spec, &style, &AssetMap::new()).unwrap();
    let change = plan(&desired, &studio.observe(&spec), None, &BTreeMap::new()).unwrap();
    assert!(studio.run(&luau::apply(&spec.screen_id, &change.ops, false, "x", &wrong)).unwrap_err().contains("RV_WRONG_PLACE"));
    studio.exec("local g = Instance.new('ScreenGui'); g.Name = 'Settings'; g.Parent = STARTER");
    assert!(plan(&desired, &studio.observe(&spec), None, &BTreeMap::new()).is_err());
}

#[test]
fn removing_a_property_resets_it_and_removing_a_node_deletes_it() {
    let studio = Studio::new();
    let (mut spec, style) = settings();
    let first = studio.install(&spec, &style, None);
    spec.root.find_mut("settings-body").unwrap().children.retain(|c| c.id != "shake-row");
    spec.bindings.retain(|b| b.node != "shake-switch");
    spec.root.find_mut("music-row").unwrap().props.remove("BackgroundColor3");
    studio.install(&spec, &style, Some(&first.desired));
    assert_eq!(studio.eval("byId('shake-row')"), "nil");
    assert_eq!(studio.eval("math.round(byId('music-row').BackgroundColor3.R * 255)"), "163");
}

#[test]
fn the_controller_opens_closes_and_toggles() {
    let studio = Studio::new();
    let (spec, style) = settings();
    studio.install(&spec, &style, None);
    studio.exec("script = byId('rovora-controller'); FIRED = 0; local f = loadstring or load; CONTROLLER = script.Source");
    let source: String = studio.lua.globals().get("CONTROLLER").unwrap();
    studio.lua.load(&source).set_name("controller").exec().unwrap();
    let press = |id: &str| studio.exec(&format!("byId('{id}').Activated:Fire()"));
    assert_eq!(studio.eval("byId('settings-panel').Visible"), "false");
    press("settings-open");
    assert_eq!(studio.eval("byId('settings-panel').Visible"), "true");
    assert_eq!(studio.eval("byId('settings'):GetAttribute('MusicEnabled')"), "true");
    press("music-switch");
    assert_eq!(studio.eval("byId('settings'):GetAttribute('MusicEnabled')"), "false");
    assert_eq!(studio.eval("byId('music-knob').AnchorPoint.X"), "0");
    // A hover ends on the toggled colour, not the one from before the click.
    studio.exec("byId('music-switch').MouseEnter:Fire(); byId('music-switch').MouseLeave:Fire()");
    assert_eq!(studio.eval("math.round(byId('music-switch').BackgroundColor3.R * 255)"), "35");
    studio.exec("byId('shake-switch'):SetAttribute('Disabled', true)");
    press("shake-switch");
    assert_eq!(studio.eval("byId('settings'):GetAttribute('CameraShakeEnabled')"), "false");
    press("settings-close");
    assert_eq!(studio.eval("byId('settings-panel').Visible"), "false");
}

#[test]
fn invalid_specs_are_rejected_with_reasons() {
    let (spec, style) = settings();
    let cases: Vec<(Box<dyn Fn(&mut ScreenSpec)>, &str)> = vec![
        (Box::new(|s| s.schema_version = 9), "schemaVersion"),
        (Box::new(|s| s.root.children[0].class = "Script".into()), "unsupported type"),
        (Box::new(|s| { s.root.children[0].props.insert("Parent".into(), json!("x")); }), "no supported property"),
        (Box::new(|s| { s.root.children[0].props.insert("Size".into(), json!([1, 2])); }), "Size"),
        (Box::new(|s| { s.root.children[0].props.insert("BackgroundColor3".into(), json!("$color.nope")); }), "unknown style token"),
        (Box::new(|s| s.root.children[1].id = "settings-open".into()), "duplicate id"),
        (Box::new(|s| s.bindings[0].node = "ghost".into()), "does not exist"),
        (Box::new(|s| s.target = "ServerStorage".into()), "not allowed"),
    ];
    for (edit, reason) in cases {
        let mut bad = spec.clone();
        edit(&mut bad);
        assert!(bad.validate(&style, &AssetMap::new()).iter().any(|e| e.contains(reason)), "{reason}");
    }
    assert!(ScreenSpec::from_json("{\"schemaVersion\":1}").is_err());
}

#[test]
fn hostile_text_stays_data() {
    let studio = Studio::new();
    let (mut spec, style) = settings();
    let evil = "]]=] ]==] \"..error('x')..\" \\ \n%s";
    spec.root.find_mut("music-label").unwrap().props.insert("Text".into(), json!(evil));
    studio.install(&spec, &style, None);
    assert_eq!(studio.eval("byId('music-label').Text"), evil);
}

#[test]
fn qa_reports_real_problems() {
    let (mut spec, style) = settings();
    let node = spec.root.find_mut("settings-open").unwrap();
    node.props.insert("Size".into(), json!([0, 20, 0, 20]));
    node.props.insert("Position".into(), json!([1, 40, 0.4, 0]));
    node.props.insert("TextColor3".into(), json!("$color.primary"));
    let found = check(&spec, &style, &AssetMap::new(), &Device::presets(), &Thresholds::default());
    for rule in ["RV-TOUCH-TARGET", "RV-OFFSCREEN", "RV-TEXT-OVERFLOW", "RV-CONTRAST"] {
        assert!(found.iter().any(|f| f.rule == rule && f.node == "settings-open"), "{rule}");
    }
}

#[test]
fn rojo_export_keeps_ids() {
    let (spec, style) = settings();
    let model = export::rojo_model(&compile(&spec, &style, &AssetMap::new()).unwrap());
    assert_eq!(model["className"], "ScreenGui");
    assert_eq!(model["attributes"]["RoVoraScreen"], "settings");
}

#[test]
fn long_replies_arrive_in_pieces() {
    let studio = Studio::new();
    let code = format!("{}\nreturn reply({{ text = string.rep('né漢', 60000), last = 'end' }})", luau::REPLY);
    let json = studio.run(&code).unwrap();
    assert_eq!(json["last"], "end");
    assert_eq!(json["text"].as_str().unwrap().chars().count(), 180_000);
    assert_eq!(studio.eval("_G.RoVoraReply"), "nil");
}

#[test]
fn motion_and_button_growth_run_from_the_controller() {
    let style = StyleProfile::presets().remove(0);
    let spec: ScreenSpec = serde_json::from_value(json!({
        "schemaVersion": 1, "screenId": "rays", "styleProfile": style.id,
        "root": { "id": "rays", "type": "ScreenGui", "children": [
            { "id": "sun", "type": "ImageLabel", "props": { "Rotation": 15, "ScaleType": "Tile", "Image": "rbxassetid://3014551673" }, "motion": [{ "kind": "spin", "seconds": 10 }, { "kind": "float", "amount": 8 }] },
            { "id": "buy", "type": "TextButton", "props": {}, "children": [{ "id": "buy-scale", "type": "UIScale", "props": { "Scale": 1 } }] }
        ] }
    })).unwrap();
    assert_eq!(spec.validate(&style, &AssetMap::new()), Vec::<String>::new());
    let snapshot = compile(&spec, &style, &AssetMap::new()).unwrap();
    assert_eq!(snapshot.instances["sun"].props["TileSize"], PropValue::UDim2([0.0, 48.0, 0.0, 48.0]));
    let Some(PropValue::Text(source)) = snapshot.instances["rovora-controller"].props.get("Source") else { panic!("no controller") };
    assert!(source.contains("kind = \"spin\", amount = 360, seconds = 10") && source.contains("GROW = { \"buy\" }"));
    Lua::new().load(source).into_function().expect("the controller is valid Luau");
    // The preview uses the same maths: a quarter turn after 2.5 of 10 seconds.
    let view = rovora_design::View { time: Some(2.5), ..Default::default() };
    let placed = rovora_design::solve(&spec, &style, &AssetMap::new(), &Device::presets()[0], &view);
    let sun = placed.iter().find(|p| p.id == "sun").unwrap();
    assert!((sun.number("Rotation", 0.0) - 105.0).abs() < 1e-6);

    let mut bad = spec.clone();
    bad.root.children[1].motion = serde_json::from_value(json!([{ "kind": "turn" }, { "kind": "drift" }])).unwrap();
    assert_eq!(bad.validate(&style, &AssetMap::new()).len(), 2);
}

#[test]
fn screen_insets_match_roblox() {
    // Measured in a play session on a 1695×764 window.
    let device = Device { name: "Studio".into(), width: 1695.0, height: 764.0, insets: [0.0, 58.0, 0.0, 0.0], touch: false };
    let got = |v: &str| { let a = device.area(v); [a.x, a.y, a.w, a.h] };
    assert_eq!(got("None"), [0.0, 0.0, 1695.0, 764.0]);
    assert_eq!(got("DeviceSafeInsets"), [0.0, 0.0, 1695.0, 764.0]);
    assert_eq!(got("CoreUISafeInsets"), [0.0, 58.0, 1695.0, 706.0]);
    assert_eq!(got("TopbarSafeInsets"), [164.0, 0.0, 1531.0, 58.0]);
}

#[test]
fn a_tint_over_the_whole_game_is_reported() {
    let found = |clear: f64, size: serde_json::Value| {
        let spec: ScreenSpec = serde_json::from_value(json!({
            "schemaVersion": 1, "screenId": "s", "title": "S", "styleProfile": "default",
            "root": { "id": "s", "type": "ScreenGui", "props": {}, "children": [
                { "id": "holder", "type": "Frame", "props": { "BackgroundTransparency": clear, "Size": size } }
            ] }
        })).unwrap();
        check(&spec, &StyleProfile::default(), &AssetMap::new(), &Device::presets(), &Thresholds::default()).iter().any(|f| f.rule == "RV-DIM-LAYER")
    };
    assert!(found(0.42, json!([1, 0, 1, 0])));
    assert!(!found(1.0, json!([1, 0, 1, 0])) && !found(0.0, json!([1, 0, 1, 0])));
    assert!(!found(0.42, json!([0.8, 0, 0.8, 0])));
}
