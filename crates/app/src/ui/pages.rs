//! Assets, Code, Live Studio, Changes, Tests, Skills and Settings.

use std::{path::Path, sync::Arc, time::SystemTime};

use gpui_kit::{component::input::{Editor, EditorState, Input, InputEvent, InputState}, prelude::FluentBuilder as _, *};
use rovora_assets::{Asset, Category, Inspection, UploadState, inspect, nine_slice, slice_center};
use rovora_contracts::{Evidence, Provider};
use rovora_design::{Device, Finding, ScreenSpec, Severity, Thresholds, check};
use rovora_project::{files, index, packs, requests::Ask, skills};
use rovora_studio_gateway::{Child, Details, Step};

use super::{theme::*, *};
use crate::flow;

type Path_ = Vec<Step>;

const SIGNING_IN: &str = "Signing in to Claude Code";

pub struct Pages {
    pub stage_focus: FocusHandle,
    pub ticking: bool,

    asset: Option<String>,
    inspection: Option<Inspection>,
    rights: Entity<InputState>,
    roblox_id: Entity<InputState>,
    borders: Entity<InputState>,

    files: Vec<PathBuf>,
    file_filter: Entity<InputState>,
    file: Option<PathBuf>,
    file_time: Option<SystemTime>,
    pub code_saved: Option<String>,
    pub code_dirty: bool,

    pub tree: BTreeMap<Path_, Vec<(usize, Child)>>,
    pub classes: super::classes::ClassIcons,
    at: Option<Path_>,
    details: Option<Details>,
    console: Option<String>,
    capture: Option<Arc<Image>>,
    playing: bool,

    git: Result<Vec<(String, String)>, String>,
    diff: Option<(String, String)>,

    runs: Vec<(String, String, String, i64)>,
    results: Vec<Finding>,
    steps: Vec<flow::Step>,
    result_of: Option<(String, Evidence)>,

    skill_filter: Entity<InputState>,
    codex_path: Entity<InputState>,
    claude_path: Entity<InputState>,
    opencode_path: Entity<InputState>,
    pub(super) compact_at: Entity<InputState>,
    /// "Custom" is chosen, even while its size is also one of the fixed ones.
    pub(super) compact_custom: bool,
    _subscriptions: Vec<Subscription>,
}

impl Pages {
    pub fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut input = |hint: &'static str, cx: &mut Context<Studio>| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let rights = input("Where it came from and what you may use it for", cx);
        let roblox_id = input("Asset ID you own", cx);
        let borders = input("left, top, right, bottom", cx);
        let file_filter = input("Filter files", cx);
        let skill_filter = input("Search skills", cx);
        let codex_path = input("Found automatically", cx);
        let claude_path = input("Found automatically", cx);
        let opencode_path = input("Found automatically", cx);
        let compact_at = input("Such as 250k", cx);
        let redraw = |i: &Entity<InputState>, cx: &mut Context<Studio>| cx.subscribe(i, |_: &mut Studio, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { cx.notify() });
        let mut subscriptions = vec![redraw(&rights, cx), redraw(&file_filter, cx), redraw(&skill_filter, cx)];
        subscriptions.push(cx.subscribe(&roblox_id, |this: &mut Studio, i, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let text = i.read(cx).value().to_string();
                this.set_roblox_id(&text, cx);
            }
        }));
        subscriptions.push(cx.subscribe(&borders, |this: &mut Studio, i, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let text = i.read(cx).value().to_string();
                this.set_borders(&text, cx);
            }
        }));
        subscriptions.push(cx.subscribe(&compact_at, |this: &mut Studio, i, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let text = i.read(cx).value().to_string();
                this.set_compact_size(&text, matches!(e, InputEvent::PressEnter { .. }), cx);
            }
        }));
        for (provider, state) in [(Provider::Codex, &codex_path), (Provider::Claude, &claude_path), (Provider::Opencode, &opencode_path)] {
            subscriptions.push(cx.subscribe(state, move |this: &mut Studio, i, e: &InputEvent, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    let text = i.read(cx).value().trim().to_string();
                    if text.is_empty() { this.prefs.paths.remove(provider.key()); } else { this.prefs.paths.insert(provider.key().into(), text); }
                    this.save_prefs();
                    this.check_provider(provider, cx);
                }
            }));
        }
        Self {
            stage_focus: cx.focus_handle(), ticking: false, asset: None, inspection: None, rights, roblox_id, borders,
            files: vec![], file_filter, file: None, file_time: None, code_saved: None, code_dirty: false,
            tree: BTreeMap::new(), classes: Default::default(), at: None, details: None, console: None, capture: None, playing: false, git: Ok(vec![]), diff: None, runs: vec![],
            results: vec![], steps: vec![], result_of: None, skill_filter, codex_path, claude_path, opencode_path, compact_at, compact_custom: false, _subscriptions: subscriptions,
        }
    }

    pub fn selected_asset(&self) -> Option<String> {
        self.asset.clone()
    }

    pub fn reset(&mut self) {
        (self.asset, self.inspection) = (None, None);
        (self.files, self.file, self.code_saved, self.code_dirty) = (vec![], None, None, false);
        (self.git, self.diff, self.runs, self.results, self.steps, self.result_of) = (Ok(vec![]), None, vec![], vec![], vec![], None);
    }
}

fn ago(unix: i64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    match (now - unix).max(0) {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86400),
    }
}

fn scroll_page(id: &'static str, body: Div) -> AnyElement {
    div().id(id).size_full().overflow_y_scroll().child(body.p(px(28.0)).gap(px(16.0)).max_w(px(980.0)).w_full().mx_auto()).into_any_element()
}

fn code_block(id: impl Into<ElementId>, body: String) -> Stateful<Div> {
    div().id(id).overflow_scroll().rounded(px(12.0)).bg(hex(0, 0.28)).p(px(12.0)).font_family(MONO).text_size(px(12.0)).line_height(px(18.0)).text_color(muted()).child(pick("body", body))
}

/// Where the cursor is, how long the script is, and its language, like the bar under VS Code's editor.
fn editor_bar(state: &Entity<EditorState>, language: &'static str, note: Option<&'static str>, cx: &App) -> Div {
    let state = state.read(cx);
    let (at, lines) = (state.cursor_position(), state.value().split('\n').count());
    h_flex()
        .h(px(26.0))
        .flex_none()
        .px(px(14.0))
        .gap(px(16.0))
        .border_t_1()
        .border_color(line())
        .text_size(px(11.5))
        .text_color(faint())
        .child(format!("Ln {}, Col {}", at.line + 1, at.character + 1))
        .child(if lines == 1 { "1 line".into() } else { format!("{lines} lines") })
        .child(div().flex_1())
        .children(note)
        .child(match language { "luau" => "Luau", "json" => "JSON", _ => "Plain text" })
}

impl Studio {
    // Assets

    fn import_assets(&mut self, cx: &mut Context<Self>) {
        let rights = self.pages.rights.read(cx).value().to_string();
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Import".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(library) = &mut this.library else { return };
                let (mut last, mut errors) = (None, vec![]);
                for path in &paths {
                    match library.import(path, Category::Icon, &rights) {
                        Ok(asset) => last = Some(asset.id),
                        Err(e) => errors.push(e),
                    }
                }
                if let Some(id) = last {
                    this.select_asset(&id, cx);
                    this.toast(format!("Imported {} of {} files", paths.len() - errors.len(), paths.len()), false, cx);
                }
                if let Some(e) = errors.first() {
                    this.toast(e.clone(), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn select_asset(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        let Some(asset) = library.assets.get(id).cloned() else { return };
        self.pages.asset = Some(id.into());
        self.pages.inspection = None;
        if asset.category.is_picture() {
            match library.image(id) {
                Ok(image) => self.pages.inspection = Some(inspect(&image)),
                Err(e) => return self.toast(e, true, cx),
            }
        }
        let (rid, borders) = (asset.roblox_id.clone().unwrap_or_default(), asset.slice.map(|s| s.map(|v| v.to_string()).join(", ")).unwrap_or_default());
        self.later(cx, move |this, window, cx| {
            this.pages.roblox_id.update(cx, |i, cx| i.set_value(rid, window, cx));
            this.pages.borders.update(cx, |i, cx| i.set_value(borders, window, cx));
        });
    }

    fn set_roblox_id(&mut self, text: &str, cx: &mut Context<Self>) {
        let (Some(library), Some(id)) = (&mut self.library, &self.pages.asset) else { return };
        if library.assets.get(id).is_some_and(|a| a.roblox_id.as_deref().unwrap_or_default() == text) {
            return;
        }
        match library.set_roblox_id(id, text) {
            Ok(()) => self.toast(if text.is_empty() { "Asset ID removed" } else { "Asset ID recorded. RoVora has not checked that it loads." }, false, cx),
            Err(e) => self.toast(e, true, cx),
        }
    }

    fn set_borders(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        let parts: Vec<u32> = text.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        let Ok(insets) = <[u32; 4]>::try_from(parts) else { return self.toast("Enter four whole numbers: left, top, right, bottom", true, cx) };
        let (Some(library), Some(id)) = (&mut self.library, &self.pages.asset) else { return };
        if let Err(e) = library.set_slice(id, insets) {
            self.toast(e, true, cx);
        }
        cx.notify();
    }

    fn export_assets(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let folder = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Export here".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = folder.await else { return };
            let _ = this.update(cx, |this, cx| {
                let (Some(library), Some(path)) = (&this.library, paths.first()) else { return };
                match library.export(&ids, path) {
                    Ok(n) => this.toast(format!("Exported {n} files with their manifest"), false, cx),
                    Err(e) => this.toast(e, true, cx),
                }
            });
        })
        .detach();
    }

    pub fn assets_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        const CARD: f32 = 138.0;
        const GAP: f32 = 10.0;
        let Some(library) = &self.library else { return self.need_project(cx) };
        let owned: std::collections::BTreeSet<&String> = library.assets.values().flat_map(|a| &a.clips).collect();
        // Animations of a model are listed with the model.
        let ids: Vec<String> = library.assets.keys().filter(|id| !owned.contains(id)).cloned().collect();
        let allowed = !self.pages.rights.read(cx).value().trim().is_empty();
        let some = !library.assets.is_empty();
        let chosen = self.pages.asset.as_ref().and_then(|id| library.assets.get(id)).cloned();
        // What the sidebar, the panel and the margins leave for the cards.
        let taken = 60.0 + if self.prefs.sidebar { super::shell::SIDEBAR } else { 8.0 } + if chosen.is_some() { 310.0 } else { 0.0 };
        let columns = (((f32::from(window.viewport_size().width) - taken + GAP) / (CARD + GAP)) as usize).max(1);
        let grid = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(24.0))
            .gap(px(14.0))
            .child(h_flex().items_start().gap(px(12.0)).child(heading("Assets", "Files stay on this computer until they are uploaded.").flex_1().min_w_0()).child(button("export-all", Some("download-simple"), "Export all", Kind::Plain, some, Box::new(cx.listener(|this, _, _, cx| {
                let ids = this.library.as_ref().map(|l| l.assets.keys().cloned().collect()).unwrap_or_default();
                this.export_assets(ids, cx)
            })))))
            .child(h_flex().gap(px(8.0)).child(div().flex_1().child(Input::new(&self.pages.rights))).child(button("import", Some("upload-simple"), "Import files", Kind::Primary, allowed, Box::new(cx.listener(|this, _, _, cx| this.import_assets(cx))))))
            .child(if ids.is_empty() {
                empty("images", "No assets yet", "Say where your files came from, then import pictures, 3D models, sounds, videos or Roblox files.").into_any_element()
            } else {
                // Only the lines on screen are built, and only their pictures are read.
                uniform_list("assets", ids.len().div_ceil(columns), cx.processor(move |this: &mut Self, lines: std::ops::Range<usize>, _, cx| {
                    lines.map(|line| {
                        let cards = ids[line * columns..].iter().take(columns).filter_map(|id| Some(this.asset_card(this.library.as_ref()?.assets.get(id)?, CARD, cx))).collect::<Vec<_>>();
                        h_flex().items_start().gap(px(GAP)).pb(px(GAP)).children(cards)
                    }).collect::<Vec<_>>()
                }))
                .flex_1()
                .min_h_0()
                .into_any_element()
            });
        let side = chosen.map(|a| self.asset_panel(&a, cx));
        div().flex().size_full().child(grid).children(side).into_any_element()
    }

    fn asset_card(&self, a: &Asset, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, on) = (a.id.clone(), self.pages.asset.as_ref() == Some(&a.id));
        let face = match self.library.as_ref().and_then(|l| l.picture(a)) {
            None => icon(super::cloud::glyph(a.category), 34.0, muted()).into_any_element(),
            Some(p) => super::pictures::pic(p, 126.0).max_w(px(126.0)).max_h(px(if a.category == Category::Model { 100.0 } else { 84.0 })).object_fit(ObjectFit::Contain).into_any_element(),
        };
        card()
            .id(SharedString::from(format!("asset-{}", a.id)))
            .w(px(width))
            .flex_none()
            .overflow_hidden()
            .cursor_pointer()
            .when(on, |d| d.border_color(hex(self.accent(), 0.9)))
            .hover(|s| s.bg(veil(0.07)))
            .child(h_flex().h(px(104.0)).justify_center().rounded_t(px(13.0)).bg(hex(0, 0.2)).child(face))
            .child(v_flex().p(px(9.0)).child(div().truncate().text_size(px(12.5)).child(a.name.clone())).child(div().truncate().text_size(px(11.0)).text_color(faint()).child(if a.upload == UploadState::Uploaded { "On Roblox" } else if a.roblox_id.is_some() { "Has Roblox ID" } else { "Local" })))
            .on_click(cx.listener(move |this, _, _, cx| this.select_asset(&id, cx)))
    }

    fn asset_panel(&self, a: &Asset, cx: &mut Context<Self>) -> AnyElement {
        let path = self.library.as_ref().map(|l| l.path(a)).unwrap_or_default();
        let (id, trim, split) = (a.id.clone(), a.id.clone(), a.id.clone());
        let row = |k: &'static str, v: String| h_flex().items_start().gap(px(10.0)).text_size(px(12.5)).child(div().w(px(76.0)).flex_none().text_color(faint()).child(k)).child(div().min_w_0().child(v));
        let mut body = v_flex().gap(px(12.0));
        if a.category == Category::Model {
            body = body.child(self.viewer(a, 250.0, 12.0, true, cx)).children(self.clip_row(&a.id, cx)).children(self.model_facts(&a.id, cx)).children(self.viewers.size(&a.id, cx).map(|s| row("Size", format!("{:.2} × {:.2} × {:.2}", s[0], s[1], s[2]))));
        } else if !a.category.is_picture() {
            let open = path.clone();
            body = body
                .child(h_flex().h(px(150.0)).justify_center().rounded(px(12.0)).bg(hex(0, 0.2)).child(icon(super::cloud::glyph(a.category), 44.0, muted())))
                .child(row("Kind", format!("{} (.{})", a.category.noun(), a.format)))
                .when(matches!(a.category, Category::Audio | Category::Video), |d| d.child(button("play-asset", Some("play"), "Play", Kind::Plain, true, Box::new(cx.listener(move |_, _, _, cx| cx.open_with_system(&open))))));
        } else {
            body = body.child(h_flex().h(px(190.0)).justify_center().rounded(px(12.0)).bg(checker()).overflow_hidden().child(super::pictures::pic(path.clone(), 240.0).max_w(px(240.0)).max_h(px(170.0)).object_fit(ObjectFit::Contain))).child(row("Size", format!("{} × {}", a.width, a.height)));
        }
        body = body
            .child(row("Source", a.source.clone()))
            .child(row("Rights", a.usage_rights.clone()))
            .when_some(a.parent.clone(), |d, p| d.child(row("Made from", format!("{p} ({})", a.recipe))))
            .child(row("SHA-256", format!("{}…", &a.sha256[..16])));
        if let Some(i) = &self.pages.inspection {
            body = body.children(i.warnings.iter().map(|w| h_flex().items_start().gap(px(7.0)).text_size(px(12.5)).text_color(muted()).child(lead(icon("info", 13.0, faint()))).child(div().min_w_0().child(w.clone()))));
            body = body
                .child(h_flex().gap(px(6.0)).child(button("trim", Some("corners-out"), "Trim edges", Kind::Plain, i.has_alpha, Box::new(cx.listener(move |this, _, _, cx| {
                    match this.library.as_mut().map(|l| l.trim(&trim)) {
                        Some(Ok(a)) => this.select_asset(&a.id, cx),
                        Some(Err(e)) => this.toast(e, true, cx),
                        None => {}
                    }
                })))).child(button("split", Some("squares-four"), "Split sheet", Kind::Plain, i.has_alpha, Box::new(cx.listener(move |this, _, _, cx| {
                    match this.library.as_mut().map(|l| l.split(&split)) {
                        Some(Ok(parts)) => this.toast(format!("Made {} separate assets", parts.len()), false, cx),
                        Some(Err(e)) => this.toast(e, true, cx),
                        None => {}
                    }
                })))))
                .child(label("9-slice borders"))
                .child(Input::new(&self.pages.borders))
                .when_some(a.slice, |d, s| d.child(slice_preview(a, path.clone(), s)).when_some(slice_center(a.width, a.height, s).ok(), |d, c| d.child(div().font_family(MONO).text_size(px(11.5)).text_color(muted()).child(format!("SliceCenter = Rect.new({}, {}, {}, {})", c[0], c[1], c[2], c[3])))));
        }
        let clips = self.library.as_ref().map(|l| l.clips(a)).unwrap_or_default();
        let unsent = a.roblox_id.is_some() && clips.iter().any(|(_, id)| id.is_none());
        if !clips.is_empty() {
            let rest = a.id.clone();
            body = body
                .child(label("Animations"))
                .children(clips.into_iter().map(|(name, id)| h_flex().gap(px(10.0)).justify_between().text_size(px(12.5)).child(div().min_w_0().truncate().child(name)).child(div().flex_none().text_color(faint()).child(id.map_or("Local".into(), |i| i.trim_start_matches("rbxassetid://").to_string())))))
                .when(unsent, |d| d.child(button("upload-clips", Some("upload-simple"), "Upload animations", Kind::Primary, true, Box::new(cx.listener(move |this, _, _, cx| this.ask_myself(Ask::Upload, &rest, cx))))));
        }
        body = body
            .child(label("Roblox"))
            .map(|d| {
                let (up, put) = (a.id.clone(), a.id.clone());
                if a.roblox_id.is_none() {
                    d.child(button("upload-asset", Some("upload-simple"), "Upload to Roblox", Kind::Primary, true, Box::new(cx.listener(move |this, _, _, cx| this.ask_myself(Ask::Upload, &up, cx)))))
                        .child(small("Already on Roblox? Paste its ID instead."))
                } else {
                    d.when(a.upload == UploadState::Uploaded, |d| d.child(small(if a.moderation.is_empty() { "Uploaded by RoVora".to_string() } else { format!("Uploaded by RoVora. Moderation: {}", a.moderation) })))
                        .child(button("insert-asset", Some("cube"), "Insert in Studio", Kind::Primary, self.target.is_some(), Box::new(cx.listener(move |this, _, _, cx| this.ask_myself(Ask::Insert, &put, cx)))))
                }
            })
            .child(Input::new(&self.pages.roblox_id))
            .child(button("export-one", Some("download-simple"), "Export", Kind::Plain, true, Box::new(cx.listener(move |this, _, _, cx| this.export_assets(vec![id.clone()], cx)))));
        v_flex()
            .id("asset-panel")
            .w(px(310.0))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(line())
            .overflow_y_scroll()
            .child(v_flex().p(px(16.0)).gap(px(12.0)).child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(a.name.clone())).child(body))
            .into_any_element()
    }

    // Code

    pub fn refresh_index(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let index = self.index.clone();
        self.job("Indexing Luau", cx, move || Ok(index.lock().map_err(|e| e.to_string())?.refresh(&root)), |_, _, _| {});
    }

    pub fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        self.refresh_index(cx);
        self.job("Reading files", cx, move || {
            let keep = |p: &Path| index::is_luau(p) || p.extension().is_some_and(|e| matches!(e.to_str(), Some("json" | "toml" | "md" | "txt")));
            Ok(index::walk(&root, keep, 20_000))
        }, |this, files, _| this.pages.files = files.unwrap_or_default());
    }

    pub fn open_file(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        if self.pages.code_dirty && self.pages.file.as_ref() != Some(&path) {
            self.page = Page::Code;
            return self.toast("Save this file first (Ctrl S), or undo your edits", true, cx);
        }
        let read = files::retry(|| std::fs::metadata(&path)).map_err(|e| files::explain(&path, &e)).and_then(|m| if m.len() > 2 << 20 { Err(format!("{} is over 2 MB, which is too large to edit here.", path.display())) } else { files::text(&path).map(|t| (t, m.modified().ok())) });
        let ((content, converted), time) = match read {
            Ok(r) => r,
            Err(e) => return self.toast(e, true, cx),
        };
        if converted {
            self.toast("This file uses an old text encoding. Saving writes it as UTF-8, which Studio and Rojo expect.", false, cx);
        }
        self.page = Page::Code;
        (self.pages.file, self.pages.file_time, self.pages.code_saved, self.pages.code_dirty) = (Some(path), time, Some(content.clone()), false);
        let language = self.pages.file.as_deref().map_or("text", super::luau::language);
        self.later(cx, move |this, window, cx| {
            this.editor.update(cx, |e, cx| {
                e.set_highlighter(language, cx);
                e.set_value(content, window, cx);
                e.set_cursor_position(gpui_kit::component::input::Position::new(line.saturating_sub(1) as u32, 0), window, cx);
            })
        });
    }

    pub fn save_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.pages.file.clone() else { return };
        let now = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if now != self.pages.file_time {
            // An agent, Rojo or another editor may have written it since it was opened.
            self.pages.file_time = now;
            return self.toast("This file changed on disk after you opened it. Save again to replace it, or reopen it to load the new version.", true, cx);
        }
        let content = self.editor.read(cx).value().to_string();
        match rovora_project::write_atomic(&path, content.as_bytes()) {
            Ok(()) => {
                self.pages.file_time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                (self.pages.code_saved, self.pages.code_dirty) = (Some(content), false);
                self.toast("Saved", false, cx);
            }
            Err(e) => self.toast(e, true, cx),
        }
    }

    pub fn code_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return self.need_project(cx) };
        let filter = self.pages.file_filter.read(cx).value().to_lowercase();
        let shown: Vec<(PathBuf, String)> = self.pages.files.iter().map(|p| (p.clone(), p.strip_prefix(&root).unwrap_or(p).display().to_string().replace('\\', "/"))).filter(|(_, n)| n.to_lowercase().contains(&filter)).collect();
        let count = shown.len();
        let current = self.pages.file.clone();
        let accent = self.accent();
        let entity = cx.entity();
        let list = uniform_list("files", count, move |range, _, _| {
            range
                .map(|i| {
                    let (path, name) = shown[i].clone();
                    let on = current.as_ref() == Some(&path);
                    let (dir, file) = name.rsplit_once('/').unwrap_or(("", &name));
                    let entity = entity.clone();
                    h_flex()
                        .id(("file", i))
                        .w_full()
                        .h(px(28.0))
                        .px(px(9.0))
                        .gap(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(on, |d| d.bg(hex(accent, 0.16)))
                        .hover(|s| s.bg(veil(0.07)))
                        .text_size(px(12.5))
                        .child(icon(if index::is_luau(&path) { "file-code" } else { "file-text" }, 14.0, faint()))
                        .child(div().flex_none().child(file.to_string()))
                        .child(div().min_w_0().truncate().text_size(px(11.0)).text_color(faint()).child(dir.to_string()))
                        .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.open_file(path.clone(), 1, cx)))
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0();
        let title = self.pages.file.as_ref().map(|p| p.strip_prefix(&root).unwrap_or(p).display().to_string());
        div()
            .flex()
            .size_full()
            .child(
                v_flex()
                    .w(px(264.0))
                    .flex_none()
                    .h_full()
                    .p(px(10.0))
                    .gap(px(8.0))
                    .border_r_1()
                    .border_color(line())
                    .child(Input::new(&self.pages.file_filter))
                    .when_some(self.ownership_note(), |d, (n, _)| d.child(div().p(px(9.0)).rounded(px(10.0)).bg(hex(WARN, 0.09)).text_size(px(12.0)).text_color(muted()).child(n)))
                    .child(if count == 0 { div().p(px(10.0)).child(small("No Luau, JSON or text files here")).into_any_element() } else { list.into_any_element() }),
            )
            .child(match title {
                None => div().flex_1().child(empty("file-code", "Open a file", "Pick one on the left, or press Ctrl K and type a function name.")).into_any_element(),
                Some(title) => v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(h_flex().h(px(42.0)).flex_none().px(px(14.0)).gap(px(8.0)).border_b_1().border_color(line()).child(div().flex_1().min_w_0().truncate().font_family(MONO).text_size(px(12.0)).text_color(muted()).child(title)).when(self.pages.code_dirty, |d| d.child(small("Edited"))).child(button("save-file", None, "Save", Kind::Plain, self.pages.code_dirty, Box::new(cx.listener(|this, _, _, cx| this.save_file(cx))))))
                    .child(div().flex_1().min_h_0().font_family(MONO).child(Editor::new(&self.editor).appearance(false).h_full()))
                    .child(editor_bar(&self.editor, self.pages.file.as_deref().map_or("text", super::luau::language), None, cx))
                    .into_any_element(),
            })
            .into_any_element()
    }

    // Live Studio

    /// Drops what the explorer remembers after RoVora itself changed the place.
    pub fn reload_tree(&mut self, cx: &mut Context<Self>) {
        self.pages.tree.clear();
        self.load_tree(vec![], cx);
    }

    pub fn load_tree(&mut self, path: Path_, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.target.is_some()) else { return };
        let at = path.clone();
        self.job("Reading Studio", cx, move || gateway.children(&at), move |this, result, cx| match result {
            Ok(rows) => drop(this.pages.tree.insert(path, rows)),
            Err(e) => {
                this.pages.tree.clear();
                this.toast(e, true, cx);
            }
        });
    }

    fn load_details(&mut self, path: Path_, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        self.pages.at = Some(path.clone());
        self.job("Reading Studio", cx, { let path = path.clone(); move || gateway.details(&path) }, move |this, result, cx| match result {
            // A slower answer for something chosen earlier must not replace the current one.
            Ok(_) if this.pages.at.as_ref() != Some(&path) => {}
            Ok(d) => {
                let source = d.source.clone().unwrap_or_default();
                this.pages.details = Some(d);
                this.later(cx, move |this, window, cx| {
                    this.viewer.update(cx, |e, cx| {
                        e.set_value(source, window, cx);
                        e.set_cursor_position(gpui_kit::component::input::Position::new(0, 0), window, cx);
                    })
                });
            }
            Err(e) => this.toast(e, true, cx),
        });
    }

    fn live_action(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        let (playing, project) = (self.pages.playing, self.project.clone());
        match what {
            "play" => self.job(if playing { "Stopping playtest" } else { "Starting playtest" }, cx, move || gateway.play(!playing), move |this, r, cx| match r {
                Ok(_) => this.pages.playing = !playing,
                Err(e) => this.toast(e, true, cx),
            }),
            "output" => self.job("Reading output", cx, move || gateway.read("get_console_output", serde_json::json!({})), |this, r, cx| match r {
                Ok(t) => this.pages.console = Some(if t.trim().is_empty() { "Studio's output is empty".into() } else { t }),
                Err(e) => this.toast(e, true, cx),
            }),
            _ => self.job("Capturing Studio", cx, move || {
                let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let bytes = gateway.capture(&format!("rovora_{stamp}"), playing)?;
                if let Some(w) = project {
                    rovora_project::write_atomic(&w.root.join(".rovora/evidence").join(format!("capture-{stamp}.png")), &bytes)?;
                }
                Ok(bytes)
            }, |this, r, cx| match r {
                Ok(bytes) => {
                    let format = if bytes.starts_with(&[0xFF, 0xD8]) { ImageFormat::Jpeg } else { ImageFormat::Png };
                    this.pages.capture = Some(Arc::new(Image::from_bytes(format, bytes)));
                }
                Err(e) => this.toast(e, true, cx),
            }),
        }
    }

    pub fn live_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self.target.clone() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(14.0))
                .child(div().child(empty("cube", "Connect Roblox Studio", "Open a place, turn on Studio's MCP server in its Assistant settings, then choose the window here.")))
                .child(button("find-studio", Some("plugs-connected"), "Choose a Studio place", Kind::Primary, true, Box::new(cx.listener(|this, _, _, cx| {
                    this.popover = Some(Popover::Studios);
                    this.connect_studio(true, cx);
                }))))
                .into_any_element();
        };
        let mut rows: Vec<(Path_, Child)> = vec![];
        fn flatten(tree: &BTreeMap<Path_, Vec<(usize, Child)>>, at: &Path_, rows: &mut Vec<(Path_, Child)>) {
            for (i, child) in tree.get(at).into_iter().flatten() {
                let mut path = at.clone();
                path.push((child.name.clone(), *i));
                rows.push((path.clone(), child.clone()));
                flatten(tree, &path, rows);
            }
        }
        flatten(&self.pages.tree, &vec![], &mut rows);
        let open: BTreeSet<Path_> = self.pages.tree.keys().cloned().collect();
        let (chosen, accent, entity, count, classes) = (self.pages.at.clone(), self.accent(), cx.entity(), rows.len(), self.pages.classes.clone());
        let list = uniform_list("explorer", count, move |range, _, _| {
            range
                .map(|i| {
                    let (path, child) = rows[i].clone();
                    let (expanded, on) = (open.contains(&path), chosen.as_ref() == Some(&path));
                    let entity = entity.clone();
                    h_flex()
                        .id(("node", i))
                        .w_full()
                        .h(px(25.0))
                        .pl(px(8.0 + (path.len() - 1) as f32 * 16.0))
                        .pr(px(6.0))
                        .gap(px(8.0))
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .when(on, |d| d.bg(hex(accent, 0.16)))
                        .hover(|s| s.bg(veil(0.07)))
                        .text_size(px(12.5))
                        .child(classes.show(&child.class, 16.0))
                        .child(div().flex_1().min_w_0().truncate().child(child.name.clone()))
                        .child(div().flex_none().text_size(px(11.0)).text_color(faint()).when(child.class != child.name, |d| d.child(child.class.clone())))
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                if expanded {
                                    this.pages.tree.retain(|p, _| !p.starts_with(&path));
                                } else if child.children > 0 {
                                    this.load_tree(path.clone(), cx);
                                }
                                this.load_details(path.clone(), cx);
                            })
                        })
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0();
        let act = |what: &'static str| Box::new(cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| this.live_action(what, cx)));
        let bar = h_flex()
            .h(px(48.0))
            .flex_none()
            .px(px(14.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(line())
            .child(div().font_weight(FontWeight::SEMIBOLD).child(target.place_name.clone()))
            .child(small(if target.place_id == 0 { "Unpublished place".to_string() } else { format!("Place {}", target.place_id) }))
            .child(div().flex_1())
            .child(button("output", Some("terminal-window"), "Read output", Kind::Plain, true, act("output")))
            .child(button("capture", Some("image"), "Capture", Kind::Plain, true, act("capture")))
            .child(button("play", Some(if self.pages.playing { "stop" } else { "play" }), if self.pages.playing { "Stop" } else { "Play" }, Kind::Primary, true, act("play")));
        // A script on its own fills the page. Below a capture or output it gets a fixed height.
        let has_source = self.pages.details.as_ref().is_some_and(|d| d.source.is_some());
        let fill = has_source && self.pages.capture.is_none() && self.pages.console.is_none();
        let details = self.pages.details.as_ref().map(|d| {
            v_flex()
                .gap(px(12.0))
                .when(fill, |x| x.flex_1().min_h_0())
                .child(card().p(px(12.0)).gap(px(5.0)).children(d.props.iter().map(|(k, v)| h_flex().items_start().gap(px(12.0)).text_size(px(12.5)).child(div().w(px(130.0)).flex_none().text_color(faint()).child(k.clone())).child(div().min_w_0().child(pick(format!("value-{k}"), v.clone()))))))
                .when(has_source, |x| {
                    x.child(
                        v_flex()
                            .map(|b| if fill { b.flex_1().min_h_0() } else { b.h(px(460.0)) })
                            .rounded(px(12.0))
                            .overflow_hidden()
                            .bg(hex(0, 0.28))
                            .child(div().flex_1().min_h_0().pt(px(6.0)).font_family(MONO).child(Editor::new(&self.viewer).appearance(false).readonly(true).h_full()))
                            .child(editor_bar(&self.viewer, "luau", Some("Read only"), cx)),
                    )
                })
        });
        v_flex()
            .size_full()
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .w(px(320.0))
                            .flex_none()
                            .h_full()
                            .p(px(8.0))
                            .border_r_1()
                            .border_color(line())
                            .child(h_flex().px(px(6.0)).pb(px(4.0)).justify_between().child(label("Explorer")).child(icon_button("refresh-tree", "arrow-clockwise", "Refresh", false, Box::new(cx.listener(|this, _, _, cx| {
                                this.pages.tree.clear();
                                this.load_tree(vec![], cx);
                            })))))
                            .child(if count == 0 { small("Loading").px(px(8.0)).into_any_element() } else { list.into_any_element() }),
                    )
                    .child(
                        div().id("live-body").flex_1().min_w_0().h_full().overflow_y_scroll().child(
                            v_flex()
                                .when(fill, |d| d.h_full())
                                .p(px(18.0))
                                .gap(px(14.0))
                                .when_some(self.pages.capture.clone(), |d, i| d.child(v_flex().gap(px(6.0)).child(label("Studio capture")).child(img(ImageSource::Image(i)).w_full().max_h(px(420.0)).rounded(px(12.0)).object_fit(ObjectFit::Contain))))
                                .when_some(self.pages.console.clone(), |d, t| d.child(v_flex().gap(px(6.0)).child(label("Output")).child(code_block("console", t).max_h(px(300.0)))))
                                .children(details)
                                .when(self.pages.capture.is_none() && self.pages.console.is_none() && self.pages.details.is_none(), |d| d.child(small("Select something in the explorer to see its properties and source. This view only reads."))),
                        ),
                    ),
            )
            .into_any_element()
    }

    // Changes

    pub fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.refresh_checkpoints();
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        self.job("Reading Git", cx, move || {
            let git = rovora_process::on_path("git").ok_or("Git is not installed")?;
            let out = rovora_process::command(git).current_dir(&root).args(["status", "--porcelain=v1", "-z", "--untracked-files=normal", "--", "."]).output().map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err("This folder is not a Git repository".to_string());
            }
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            Ok(text.split('\0').filter(|l| l.len() > 3 && l.is_char_boundary(3)).map(|l| (l[..2].trim().to_string(), l[3..].to_string())).take(500).collect())
        }, |this, r, _| this.pages.git = r);
    }

    fn show_diff(&mut self, file: String, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let name = file.clone();
        self.job("Reading Git", cx, move || {
            let git = rovora_process::on_path("git").ok_or("Git is not installed")?;
            let run = |args: &[&str]| rovora_process::command(&git).current_dir(&root).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            // Status paths are relative to the repository, which may be above this folder.
            let path = format!(":/{file}");
            let mut text = run(&["diff", "--no-color", "--no-ext-diff", "HEAD", "--", &path]);
            if text.is_empty() {
                text = "New file: nothing to compare with yet.".into();
            }
            text.truncate((0..=200_000.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0));
            Ok(text)
        }, move |this, r, _| this.pages.diff = Some((name, r.unwrap_or_else(|e| e))));
    }

    fn undo_point(&mut self, id: i64, cx: &mut Context<Self>) {
        let (Some(gateway), Some(point)) = (self.gateway.clone(), self.checkpoints.iter().find(|c| c.id == id).cloned()) else { return };
        let key = self.key();
        self.job("Undoing in Studio", cx, move || {
            let mut store = Store::open(&Store::default_path())?;
            flow::undo(&gateway, &mut store, &key, &point)
        }, |this, r, cx| {
            match r {
                Ok(done) if done.skipped.is_empty() => this.toast(format!("Undid {} changes", done.applied), false, cx),
                Ok(done) => this.toast(format!("Undid {} changes. Kept {} that were edited in Studio: {}", done.applied, done.skipped.len(), done.skipped.iter().take(4).map(|(i, w)| format!("{i} {w}")).collect::<Vec<_>>().join("; ")), false, cx),
                Err(e) => this.toast(e, true, cx),
            }
            this.refresh_checkpoints();
            this.reload_tree(cx);
        });
    }

    /// One run of text, so a selection can cross lines, with each line coloured by what it does.
    fn diff_text(&self, body: &str) -> gpui_kit::base::SelectableText {
        let (mut text, mut marks) = (String::new(), vec![]);
        for l in body.lines().take(2500) {
            let tint = match l.as_bytes().first() { Some(b'+') => Some(GOOD), Some(b'-') => Some(BAD), Some(b'@') => Some(self.accent()), _ => None };
            let from = text.len();
            text.push_str(l);
            marks.extend(tint.map(|t| (from..text.len(), HighlightStyle { color: Some(hex(t, 1.0)), ..Default::default() })));
            text.push('\n');
        }
        pick("diff-text", text.trim_end_matches('\n').to_string()).highlights(marks)
    }

    pub fn changes_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.project.is_none() {
            return self.need_project(cx);
        }
        let mut newest = BTreeSet::new();
        let points: Vec<AnyElement> = self
            .checkpoints
            .iter()
            .map(|c| {
                // Only the newest change to a screen can be undone; older ones sit underneath it.
                let can = !c.undone && newest.insert(c.screen.clone());
                let id = c.id;
                h_flex()
                    .p(px(12.0))
                    .gap(px(12.0))
                    .child(icon(if c.undone { "arrow-counter-clockwise" } else { "check-circle" }, 16.0, if c.undone { faint() } else { hex(GOOD, 1.0) }))
                    .child(v_flex().flex_1().min_w_0().child(div().when(c.undone, |d| d.text_color(faint()).line_through()).child(c.label.clone())).child(small(format!("{} operations · {}", c.ops.len(), ago(c.created)))))
                    .child(if c.undone { small("Undone").into_any_element() } else { button(("undo-point", id as usize), None, "Undo in Studio", Kind::Plain, can, Box::new(cx.listener(move |this, _, _, cx| this.undo_point(id, cx)))).into_any_element() })
                    .into_any_element()
            })
            .collect();
        let git: AnyElement = match &self.pages.git {
            Err(e) => small(e.clone()).into_any_element(),
            Ok(files) if files.is_empty() => small("No uncommitted changes").into_any_element(),
            Ok(files) => card()
                .p(px(6.0))
                .children(files.iter().enumerate().map(|(i, (state, file))| {
                    let open = file.clone();
                    h_flex().id(("git", i)).h(px(29.0)).px(px(8.0)).gap(px(10.0)).rounded(px(8.0)).cursor_pointer().hover(|s| s.bg(veil(0.07))).child(div().w(px(20.0)).font_family(MONO).text_size(px(12.0)).text_color(hex(if state.contains('D') { BAD } else if state.contains(['A', '?']) { GOOD } else { WARN }, 1.0)).child(state.clone())).child(div().min_w_0().truncate().text_size(px(12.5)).child(file.clone())).on_click(cx.listener(move |this, _, _, cx| this.show_diff(open.clone(), cx)))
                }))
                .into_any_element(),
        };
        let diff = self.pages.diff.clone().map(|(file, body)| {
            v_flex().gap(px(6.0)).child(label(file)).child(div().id("diff").max_h(px(420.0)).overflow_scroll().rounded(px(12.0)).bg(hex(0, 0.28)).p(px(12.0)).font_family(MONO).text_size(px(12.0)).line_height(px(18.0)).whitespace_nowrap().text_color(muted()).child(self.diff_text(&body)))
        });
        scroll_page(
            "changes",
            v_flex()
                .child(heading("Changes", "What RoVora applied to Studio, and what changed in your files."))
                .child(label("Applied to Studio"))
                .child(if self.target.is_none() { small("Connect the place to see and undo changes made to it").into_any_element() } else if points.is_empty() { small("Nothing applied to this place yet").into_any_element() } else { rows(points).into_any_element() })
                .child(h_flex().justify_between().child(label("Files")).child(icon_button("git-refresh", "arrow-clockwise", "Refresh", false, Box::new(cx.listener(|this, _, _, cx| this.refresh_changes(cx))))))
                .child(git)
                .children(diff),
        )
    }

    // Tests

    pub fn refresh_runs(&mut self) {
        self.pages.runs = self.store.lock().unwrap().runs(&self.key()).unwrap_or_default();
    }

    fn record_run(&mut self, screen: &str, kind: Evidence, summary: &str) {
        let _ = self.store.lock().unwrap().add_run(&self.key(), screen, kind.label(), summary, &(&self.pages.results, &self.pages.steps));
        self.pages.result_of = Some((screen.into(), kind));
        self.refresh_runs();
    }

    fn run_test(&mut self, spec: ScreenSpec, kind: Evidence, cx: &mut Context<Self>) {
        let limits = Thresholds::default();
        let screen = spec.screen_id.clone();
        let summary = |f: &[Finding]| {
            let errors = f.iter().filter(|f| f.severity == Severity::Error).count();
            let warnings = f.iter().filter(|f| f.severity == Severity::Warning).count();
            if errors + warnings == 0 { "No problems found".to_string() } else { format!("{errors} errors, {warnings} warnings") }
        };
        if kind == Evidence::StaticAnalysis {
            self.pages.results = check(&spec, &self.style, &super::stage::assets(self.library.as_ref()), &Device::presets(), &limits);
            self.pages.steps.clear();
            let text = summary(&self.pages.results);
            self.record_run(&screen, kind, &text);
            cx.notify();
            return;
        }
        let Some(gateway) = self.gateway.clone().filter(|_| self.target.is_some()) else {
            self.popover = Some(Popover::Studios);
            return self.toast("Connect a Studio place first", true, cx);
        };
        if kind == Evidence::StudioLayout {
            self.job("Measuring in Studio", cx, move || flow::measure(&gateway, &spec, &Device::presets(), &limits), move |this, r, cx| match r {
                Ok((rows, findings)) => {
                    let text = format!("{} · {} layouts", summary(&findings), rows.len());
                    this.pages.results = findings;
                    this.pages.steps.clear();
                    this.record_run(&screen, kind, &text);
                }
                Err(e) => this.toast(e, true, cx),
            });
            return;
        }
        let folder = self.project.as_ref().map(|p| p.root.join(".rovora/evidence")).unwrap_or_default();
        self.job("Playtesting", cx, move || {
            gateway.play(true)?;
            let result = flow::interact(&gateway, &spec, |name, bytes| rovora_project::write_atomic(&folder.join(format!("{}-{name}.png", spec.screen_id)), &bytes));
            // Always leave the playtest, even when a step failed.
            let stopped = gateway.play(false);
            let steps = result?;
            stopped?;
            Ok(steps)
        }, move |this, r, cx| match r {
            Ok(steps) => {
                let bad = steps.iter().filter(|s| !s.ok).count();
                let text = if bad == 0 { format!("{} steps worked", steps.len()) } else { format!("{bad} of {} steps failed", steps.len()) };
                this.pages.steps = steps;
                this.pages.results.clear();
                this.record_run(&screen, kind, &text);
            }
            Err(e) => this.toast(e, true, cx),
        });
    }

    pub fn tests_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.project.is_none() {
            return self.need_project(cx);
        }
        let busy = self.working("Playtesting") || self.working("Measuring in Studio");
        let rows: Vec<AnyElement> = self
            .screens
            .iter()
            .map(|s| {
                let run = |id: &'static str, name: &'static str, glyph: &'static str, kind: Evidence| {
                    let spec = s.clone();
                    button(SharedString::from(format!("{id}-{}", s.screen_id)), Some(glyph), name, Kind::Plain, !busy, Box::new(cx.listener(move |this, _, _, cx| this.run_test(spec.clone(), kind, cx))))
                };
                h_flex()
                    .p(px(12.0))
                    .gap(px(8.0))
                    .child(icon("frame-corners", 16.0, muted()))
                    .child(v_flex().flex_1().min_w_0().child(div().child(s.title.clone())).child(small(format!("Revision {}", s.revision))))
                    .child(run("static", "Static check", "list-bullets", Evidence::StaticAnalysis))
                    .child(run("layout", "Measure in Studio", "selection-all", Evidence::StudioLayout))
                    .child(run("play", "Playtest", "play", Evidence::Interaction))
                    .into_any_element()
            })
            .collect();
        let result = self.pages.result_of.clone().map(|(screen, kind)| {
            let mut seen: Vec<(&Finding, usize)> = vec![];
            for f in &self.pages.results {
                match seen.iter_mut().find(|(g, _)| g.rule == f.rule && g.node == f.node && g.observed == f.observed) {
                    Some((_, n)) => *n += 1,
                    None => seen.push((f, 1)),
                }
            }
            v_flex()
                .gap(px(8.0))
                .child(h_flex().gap(px(8.0)).child(label(format!("Latest result: {screen}"))).child(chip(None, kind.label(), hex(self.accent(), 1.0))))
                .child(
                    card()
                        .p(px(8.0))
                        .children(self.pages.steps.iter().enumerate().map(|(i, s)| h_flex().p(px(6.0)).gap(px(9.0)).child(icon(if s.ok { "check-circle" } else { "x-circle" }, 15.0, hex(if s.ok { GOOD } else { BAD }, 1.0))).child(div().min_w_0().text_size(px(13.0)).child(pick(format!("step-{i}"), s.text.clone())))))
                        .children(seen.into_iter().take(80).enumerate().map(|(i, (f, n))| {
                            h_flex()
                                .items_start()
                                .p(px(7.0))
                                .gap(px(9.0))
                                .text_size(px(13.0))
                                .child(lead(div().size(px(6.0)).flex_none().rounded_full().bg(hex(match f.severity { Severity::Error => BAD, Severity::Warning => WARN, _ => FAINT }, 1.0))))
                                .child(v_flex().flex_1().min_w_0().child(div().text_size(px(13.0)).child(pick(format!("seen-{i}"), format!("{}: {}", f.node, f.observed)))).child(small("").child(pick(format!("fix-{i}"), f.fix.clone()))))
                                .child(div().flex_none().font_family(MONO).text_size(px(11.0)).text_color(faint()).child(if n > 1 { format!("{} · {n} cases", f.rule) } else { format!("{} · {}", f.rule, f.device) }))
                        }))
                        .when(self.pages.results.is_empty() && self.pages.steps.is_empty(), |d| d.child(div().p(px(6.0)).child(small("No problems found")))),
                )
        });
        scroll_page(
            "tests",
            v_flex()
                .child(heading("Tests", "Each result says how it was obtained. A static check is not a playtest."))
                .child(if rows.is_empty() { small("Save a screen in Design to test it").into_any_element() } else { super::theme::rows(rows).into_any_element() })
                .children(result)
                .child(label("Not tested by RoVora"))
                .children(Self::not_covered().map(|(n, w)| h_flex().gap(px(9.0)).text_size(px(12.5)).child(icon("minus", 12.0, faint())).child(div().w(px(150.0)).child(n)).child(div().text_color(faint()).child(w))))
                .when(!self.pages.runs.is_empty(), |d| {
                    d.child(label("History")).child(card().p(px(6.0)).children(self.pages.runs.iter().take(30).map(|(s, k, t, at)| h_flex().h(px(29.0)).px(px(8.0)).gap(px(12.0)).text_size(px(12.5)).child(div().w(px(140.0)).truncate().child(s.clone())).child(div().w(px(120.0)).text_color(muted()).child(k.clone())).child(div().flex_1().truncate().child(t.clone())).child(div().text_color(faint()).child(ago(*at))))))
                }),
        )
    }

    // Skills

    fn save_choices(&mut self, cx: &mut Context<Self>) {
        let choices = packs::Choices { skills: Some(self.enabled_skills.clone()), icon_packs_off: self.icon_packs_off.clone() };
        if let Err(e) = choices.save(&packs::home()) {
            self.toast(e, true, cx);
        }
        cx.notify();
    }

    /// Adds packs from files or folders. New skills start turned on.
    fn add_packs(&mut self, folders: bool, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: !folders, directories: folders, multiple: true, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.toast("Adding. Large packs can take a minute.", false, cx);
                let work = move || {
                    let home = packs::home();
                    Ok(paths.iter().map(|p| packs::import(p, &home)).collect::<Vec<_>>())
                };
                this.job("Adding skills", cx, work, |this, results, cx| {
                    for result in results.unwrap_or_default() {
                        match result {
                            Ok(done) => {
                                let new: Vec<String> = done.skills.iter().map(|n| format!("rovora/{n}")).filter(|id| !this.enabled_skills.contains(id)).collect();
                                this.enabled_skills.extend(new);
                                this.toast(done.summary(), false, cx);
                            }
                            Err(e) => this.toast(e, true, cx),
                        }
                    }
                    this.save_choices(cx);
                    this.refresh_skills(cx);
                });
            });
        })
        .detach();
    }

    pub fn skills_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.project.is_none() {
            return self.need_project(cx);
        }
        let query = self.pages.skill_filter.read(cx).value().to_string();
        let on = self.skills.iter().filter(|s| self.enabled_skills.contains(&s.id)).count();
        let found = skills::search(&self.skills, &query);
        let row = |s: &Skill, cx: &mut Context<Self>| {
            let (id, enabled) = (s.id.clone(), self.enabled_skills.contains(&s.id));
            let note = |t: String, c: u32| div().text_size(px(12.0)).text_color(hex(c, 1.0)).child(t);
            h_flex()
                .items_start()
                .p(px(13.0))
                .gap(px(12.0))
                .child(lead(icon("puzzle-piece", 17.0, if enabled { hex(self.accent(), 1.0) } else { faint() })))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(h_flex().gap(px(8.0)).child(div().font_weight(FontWeight::MEDIUM).child(s.name.clone())).child(div().text_size(px(11.5)).text_color(faint()).child(s.source.clone())))
                        .child(small(s.description.clone()).line_clamp(2).text_ellipsis())
                        .when(s.manual, |d| d.child(div().text_size(px(12.0)).text_color(faint()).child(format!("Only runs when you type /{} in chat", skills::slug(&s.name)))))
                        .when(!s.duplicates.is_empty(), |d| d.child(note(format!("Also installed for {}. Turn on only one.", s.duplicates.join(", ")), WARN)))
                        .when_some(s.incompatible.clone(), |d, w| d.child(note(w, BAD))),
                )
                .when(s.incompatible.is_none(), |d| {
                    d.child(switch(format!("skill-{}", s.id), enabled, self.accent(), Box::new(cx.listener(move |this, _, _, cx| {
                        match this.enabled_skills.iter().position(|e| *e == id) {
                            Some(i) => drop(this.enabled_skills.remove(i)),
                            None => this.enabled_skills.push(id.clone()),
                        }
                        this.save_choices(cx);
                    }))))
                })
        };
        let list: Vec<_> = found.iter().map(|s| row(s, cx)).collect();
        // One copy of each name, so turning everything on never doubles a skill.
        let shown: Vec<String> = found.iter().filter(|s| skills::resolve(&self.skills, &self.enabled_skills, &s.name).is_some_and(|r| r.id == s.id)).map(|s| s.id.clone()).collect();
        let all_on = !shown.is_empty() && shown.iter().all(|id| self.enabled_skills.contains(id));
        let every = if all_on { "Turn off all" } else { "Turn on all" };
        let packs_card = (!self.icon_packs.is_empty()).then(|| {
            card().mb(px(14.0)).children(self.icon_packs.iter().map(|(name, count)| {
                let (id, enabled) = (name.clone(), !self.icon_packs_off.contains(name));
                h_flex()
                    .p(px(13.0))
                    .gap(px(12.0))
                    .child(icon("image", 17.0, if enabled { hex(self.accent(), 1.0) } else { faint() }))
                    .child(v_flex().flex_1().min_w_0().gap(px(3.0)).child(div().font_weight(FontWeight::MEDIUM).child(name.clone())).child(small(format!("{count} icons your agent searches when a screen needs them"))))
                    .child(switch(format!("icons-{name}"), enabled, self.accent(), Box::new(cx.listener(move |this, _, _, cx| {
                        match this.icon_packs_off.iter().position(|e| *e == id) {
                            Some(i) => drop(this.icon_packs_off.remove(i)),
                            None => this.icon_packs_off.push(id.clone()),
                        }
                        this.save_choices(cx);
                    }))))
            }))
        });
        scroll_page(
            "skills",
            v_flex()
                .child(heading("Skills", "Turn on what you like. Your agent picks the best skill for each task. Type / in chat to call one yourself."))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .mb(px(12.0))
                        .child(button("add-packs", Some("plus"), "Add files", Kind::Primary, true, Box::new(cx.listener(|this, _, _, cx| this.add_packs(false, cx)))))
                        .child(button("add-pack-folder", Some("folder"), "Add folder", Kind::Plain, true, Box::new(cx.listener(|this, _, _, cx| this.add_packs(true, cx)))))
                        .child(small("Takes .zip, .skill and icon packs").min_w_0().truncate()),
                )
                .children(packs_card)
                .child(
                    h_flex()
                        .gap(px(12.0))
                        .child(div().flex_1().child(Input::new(&self.pages.skill_filter)))
                        .child(small(format!("{on} on, {} found", self.skills.len())))
                        .child(button("all-skills", None, every, Kind::Plain, !shown.is_empty(), Box::new(cx.listener(move |this, _, _, cx| {
                            this.enabled_skills.retain(|id| !shown.contains(id));
                            if !all_on {
                                this.enabled_skills.extend(shown.iter().cloned());
                            }
                            this.save_choices(cx);
                        })))),
                )
                .child(if list.is_empty() { small(if self.skills.is_empty() { "No skills yet. Add a pack to start." } else { "Nothing matches" }).into_any_element() } else { rows(list).into_any_element() }),
        )
    }

    // Settings

    fn claude_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(install) = self.providers.get(&Provider::Claude).and_then(|p| p.install.clone()) else { return };
        if self.working(SIGNING_IN) {
            return;
        }
        self.job(SIGNING_IN, cx, move || rovora_agents::claude_login(&install), |this, result, cx| {
            match result {
                Ok(()) => this.toast("Signed in to Claude Code", false, cx),
                Err(e) => this.toast(e, true, cx),
            }
            this.check_provider(Provider::Claude, cx);
        });
        cx.notify();
    }

    fn hand_off(&mut self, cx: &mut Context<Self>) {
        let (Some(install), Some(project)) = (self.providers.get(&Provider::Claude).and_then(|p| p.install.clone()), self.project.clone()) else {
            return self.toast("Open a project first", true, cx);
        };
        let Some(tools) = crate::cli::tools(&project.root, self.prefs.roblox_pictures) else { return };
        match rovora_agents::claude_handoff(&install, &project.root, &tools) {
            Ok(()) => self.toast("Claude Code opened in its own window with RoVora's tools", false, cx),
            Err(e) => self.toast(e, true, cx),
        }
    }

    pub fn settings_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row = |title: &'static str, about: &str, control: AnyElement| h_flex().p(px(14.0)).gap(px(16.0)).child(v_flex().flex_1().min_w_0().child(div().child(title)).child(small(about.to_string()))).child(control);
        let entity = cx.entity();
        let glass = self.prefs.glass;
        let accents = h_flex().gap(px(8.0)).children(ACCENTS.iter().enumerate().map(|(i, (name, rgb))| {
            div().id(*name).test_support().role(Role::RadioButton).aria_label(*name).size(px(24.0)).rounded_full().cursor_pointer().border_2().border_color(if i == self.prefs.accent { veil(0.95) } else { veil(0.0) }).p(px(2.0)).child(div().size_full().rounded_full().bg(hex(*rgb, 1.0))).on_click(cx.listener(move |this, _, _, cx| {
                this.prefs.accent = i;
                this.save_prefs();
                cx.notify();
            }))
        }));
        let still = self.prefs.reduce_motion;
        let providers: Vec<AnyElement> = Provider::ALL
            .into_iter()
            .map(|p| {
                let blank = ProviderState::default();
                let s = self.providers.get(&p).unwrap_or(&blank);
                let (tint, status) = if s.checking { (FAINT, "Checking".to_string()) } else if let Some(e) = &s.error { (BAD, e.clone()) } else if s.ready(p) { (GOOD, format!("{} · {}", s.account, s.billing)) } else { (WARN, format!("{} · {}", s.account, s.billing)) };
                let path = match p { Provider::Codex => &self.pages.codex_path, Provider::Claude => &self.pages.claude_path, Provider::Opencode => &self.pages.opencode_path };
                v_flex()
                    .p(px(14.0))
                    .gap(px(10.0))
                    .child(
                        h_flex()
                            .gap(px(12.0))
                            .child(icon("robot", 19.0, muted()))
                            .child(v_flex().flex_1().min_w_0().child(h_flex().gap(px(8.0)).child(div().font_weight(FontWeight::MEDIUM).child(p.label())).when_some(s.install.as_ref(), |d, i| d.child(small(format!("{} from {}", i.version, i.origin))))).child(h_flex().gap(px(7.0)).child(div().size(px(7.0)).flex_none().rounded_full().bg(hex(tint, 1.0))).child(small(status).min_w_0())))
                            .when(p == Provider::Claude && s.install.is_some() && !s.checking, |d| {
                                if s.account.starts_with("Not signed in") {
                                    let waiting = self.working(SIGNING_IN);
                                    d.when(waiting, |d| d.child(blocks("signing-in", hex(self.accent(), 1.0), cx)))
                                        .child(button("claude-login", None, if waiting { "Finish in the other window" } else { "Sign in" }, Kind::Primary, !waiting, Box::new(cx.listener(|this, _, _, cx| this.claude_sign_in(cx)))))
                                } else {
                                    d.child(button("handoff", Some("arrow-square-out"), "Open in terminal", Kind::Plain, self.project.is_some(), Box::new(cx.listener(|this, _, _, cx| this.hand_off(cx)))))
                                }
                            })
                            .child(button(SharedString::from(format!("check-{}", p.key())), None, "Check again", Kind::Plain, !s.checking, Box::new(cx.listener(move |this, _, _, cx| this.check_provider(p, cx))))),
                    )
                    .child(h_flex().gap(px(10.0)).child(div().w(px(90.0)).child(small("Program path"))).child(div().flex_1().child(Input::new(path))))
                    .when(p == Provider::Claude && !s.checking && !s.ready(p), |d| d.child(small("The Claude app and Claude Code have separate sign-ins, so being signed in to the app is not enough. Sign in once with your Claude account in Claude Code's own window. RoVora never sees or stores that sign-in. An Anthropic API key or cloud provider in your environment also works.")))
                    .into_any_element()
            })
            .collect();
        let compact_at = cx.entity();
        let sizes = super::compact::SIZES;
        let size_at = sizes.iter().position(|s| *s == self.prefs.compact_window && !self.pages.compact_custom).unwrap_or(sizes.len());
        let shortcuts = [("Command palette", "Ctrl K"), ("New chat", "Ctrl N"), ("Add files to a message", "Ctrl U"), ("Toggle sidebar", "Ctrl B"), ("Raise or lower reasoning", "Ctrl Shift Up / Down"), ("Save", "Ctrl S"), ("Undo or redo a design edit", "Ctrl Z / Ctrl Shift Z"), ("Move selection 1 px", "Arrow keys")];
        scroll_page(
            "settings-page",
            v_flex()
                .child(heading("Settings", ""))
                .child(label("Appearance"))
                .child(
                    rows([
                        row("Glass", if glass >= 0.1 && self.glass == 0.0 { "Off while Windows has transparency effects switched off" } else { "How much of the desktop shows through" }, segments("glass", &["Solid", "Low", "Medium", "High"], match glass { g if g < 0.1 => 0, g if g < 0.5 => 1, g if g < 0.8 => 2, _ => 3 }, 260.0, move |i, window, cx| {
                            entity.update(cx, |this, cx| {
                                this.prefs.glass = [0.0, 0.34, 0.62, 1.0][i];
                                this.glass = super::glass::apply(this.prefs.glass, window);
                                this.save_prefs();
                                cx.notify();
                            })
                        }).into_any_element()),
                        row("Accent", "Used for selection and progress", accents.into_any_element()),
                        row("Reduce motion", "Turns off springs, waves and particles", switch("reduce-motion", still, self.accent(), Box::new(cx.listener(|this, _, _, cx| {
                            this.prefs.reduce_motion = !this.prefs.reduce_motion;
                            cx.set_reduce_motion(this.prefs.reduce_motion);
                            this.save_prefs();
                            cx.notify();
                        }))).into_any_element()),
                    ]),
                )
                .child(label("Agents"))
                .child(rows(providers))
                .child(label("Long chats"))
                .child(rows([
                    row("Auto-compact", "Before a chat fills the model's context, the provider replaces it with a summary and carries on. You still see every message. Codex always does this when its window is full.", switch("auto-compact", self.prefs.auto_compact, self.accent(), Box::new(cx.listener(|this, _, _, cx| {
                        let now = this.prefs.compacting();
                        this.set_auto_compact(rovora_agents::AutoCompact { on: !now.on, ..now }, cx);
                    }))).into_any_element()),
                    row("Compact at", &match self.prefs.compact_window {
                        Some(n) => format!("{} tokens in context. Smaller uses less of your plan, larger remembers more.", super::compact::size(n)),
                        None => "The size that suits the model. Smaller uses less of your plan, larger remembers more.".to_string(),
                    }, h_flex().flex_none().gap(px(10.0))
                        .when(size_at == sizes.len(), |d| d.child(div().w(px(120.0)).child(Input::new(&self.pages.compact_at))))
                        .child(segments("compact-at", &["Auto", "100k", "200k", "400k", "Custom"], size_at, 320.0, move |i, _, cx| {
                            compact_at.update(cx, |this, cx| this.pick_compact_size(sizes.get(i).copied(), cx))
                        })).into_any_element()),
                ]))
                .child(label("Roblox uploads"))
                .child(self.cloud_settings(cx))
                .child(label("Safety and privacy"))
                .child(
                    rows([
                        row("Auto accept everything", "Nothing asks any more: commands, Blender scripts, file edits, uploads and Studio changes go ahead with your own rights. Use it only for work you trust.", switch("auto-all", self.prefs.auto_all, self.accent(), Box::new(cx.listener(|this, _, _, cx| this.set_auto_all(!this.prefs.auto_all, cx)))).into_any_element()),
                        row("Let agents edit files", "Applies to the open project's folder only. Studio changes and uploads have their own switches.", switch("can-edit", self.prefs.can_edit || self.prefs.auto_all, self.accent(), Box::new(cx.listener(|this, _, _, cx| {
                            let on = !(this.prefs.can_edit || this.prefs.auto_all);
                            this.prefs.split_all();
                            this.prefs.can_edit = on;
                            this.save_prefs();
                            cx.notify();
                        }))).into_any_element()),
                        row("Add screens to Studio without asking", "Adds each finished screen to the connected place. It still asks when you changed the same thing in Studio. Undo any of them in Changes.", switch("auto-studio", self.prefs.may_studio(), self.accent(), Box::new(cx.listener(|this, _, _, cx| this.set_auto_studio(!this.prefs.may_studio(), cx)))).into_any_element()),
                        row("Run Blender scripts without asking", "An agent's script starts as soon as it is written. It runs with your own rights and can reach your files.", switch("auto-blender", self.prefs.may_blender(), self.accent(), Box::new(cx.listener(|this, _, _, cx| this.set_auto_blender(!this.prefs.may_blender(), cx)))).into_any_element()),
                        row("Upload and insert 3D models without asking", "Models and their animations go to your Roblox account and into the connected place straight away.", switch("auto-models", self.prefs.may_models(), self.accent(), Box::new(cx.listener(|this, _, _, cx| this.set_auto_models(!this.prefs.may_models(), cx)))).into_any_element()),
                        row("Roblox pictures in previews", "Asks Roblox's public thumbnail service for them. Only asset numbers are sent.", switch("roblox-pictures", self.prefs.roblox_pictures, self.accent(), Box::new(cx.listener(|this, _, _, cx| {
                            this.prefs.roblox_pictures = !this.prefs.roblox_pictures;
                            this.save_prefs();
                            this.fetch_pictures(cx);
                            cx.notify();
                        }))).into_any_element()),
                        h_flex().p(px(14.0)).child(small("RoVora sends no analytics. Messages go to the provider you choose. Files go to Roblox only when you approve an upload or turn on automatic uploads. Chats, designs and change history are stored on this computer. Dictation uses Windows speech recognition, which may send audio to Microsoft depending on your Windows privacy settings.").min_w_0()),
                    ]),
                )
                .child(label("Shortcuts"))
                .child(card().p(px(8.0)).children(shortcuts.into_iter().map(|(n, k)| h_flex().h(px(30.0)).px(px(8.0)).justify_between().text_size(px(13.0)).child(div().text_color(muted()).child(n)).child(div().font_family(MONO).text_size(px(11.5)).text_color(faint()).child(k)))))
                .child(h_flex().gap(px(10.0)).text_size(px(12.5)).text_color(faint()).child(super::shell::mark(15.0, self.accent())).child(format!("RoVora Studio {}", env!("CARGO_PKG_VERSION")))),
        )
    }
}

fn checker() -> Background {
    pattern_slash(veil(0.035), 6.0, 6.0)
}

/// The image drawn as Roblox would stretch it with these borders.
fn slice_preview(a: &Asset, path: PathBuf, insets: [u32; 4]) -> Div {
    let (w, h) = (278.0f32, 110.0f32);
    div().relative().w(px(w)).h(px(h)).rounded(px(8.0)).overflow_hidden().children(nine_slice((a.width, a.height), insets, 1.0, w, h).into_iter().filter(|(s, d)| s[2] > 0.0 && s[3] > 0.0 && d[2] > 0.0 && d[3] > 0.0).map(|(s, d)| {
        // Scale the whole image so this part fills its cell, then clip to the cell.
        let (kx, ky) = (d[2] / s[2], d[3] / s[3]);
        div().absolute().overflow_hidden().left(px(d[0])).top(px(d[1])).w(px(d[2])).h(px(d[3])).child(super::pictures::pic(path.clone(), a.width.max(a.height) as f32).absolute().left(px(-s[0] * kx)).top(px(-s[1] * ky)).w(px(a.width as f32 * kx)).h(px(a.height as f32 * ky)).object_fit(ObjectFit::Fill))
    }))
}

