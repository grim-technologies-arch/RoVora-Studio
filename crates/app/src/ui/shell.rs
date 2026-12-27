//! The frame around every page: sidebar, title bar, command palette, dialogs and toasts.

use gpui_kit::{component::input::{Input, InputEvent, InputState}, prelude::FluentBuilder as _, *};
use std::path::Path;

use rovora_contracts::Provider;
use rovora_project::Ownership;

use super::{theme::*, *};

pub const SIDEBAR: f32 = 226.0;

type Run = Box<dyn Fn(&mut Studio, &mut Window, &mut Context<Studio>)>;

struct Command {
    icon: &'static str,
    title: String,
    hint: String,
    run: Run,
}

/// The spine and branches that tie chats to their project.
fn branches(count: usize, active: Option<usize>, accent: u32) -> impl IntoElement {
    const ROW: f32 = 30.0;
    canvas(|_, _, _| (), move |b, _, window, _| {
        let branch = |to: usize| {
            let mut p = PathBuilder::stroke(px(1.4));
            let x = b.origin.x + px(1.0);
            let y = b.origin.y + px(ROW * to as f32 + ROW / 2.0);
            p.move_to(point(x, b.origin.y - px(6.0)));
            p.line_to(point(x, y - px(9.0)));
            p.curve_to(point(x + px(9.0), y), point(x, y));
            p.line_to(point(x + px(13.0), y));
            p.build()
        };
        for i in 0..count {
            if let Ok(path) = branch(i) {
                window.paint_path(path, veil(0.10));
            }
        }
        if let Some(path) = active.and_then(|i| branch(i).ok()) {
            window.paint_path(path, hex(accent, 0.95));
        }
    })
    .absolute()
    .left(px(18.0))
    .top_0()
    .w(px(16.0))
    .h(px(ROW * count as f32))
}

impl Studio {
    pub fn need_project(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .child(div().child(empty("folder-open", "Open a project", "Choose a folder for your game. RoVora keeps its designs and assets in a .rovora folder inside it.")))
            .child(button("open-project", Some("folder-open"), "Open folder", Kind::Primary, true, Box::new(cx.listener(|this, _, _, cx| this.choose_project(cx)))))
            .into_any_element()
    }

    fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let recent: Vec<_> = self.projects.iter().take(6).cloned().collect();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(20.0))
            .child(enter("home-title", v_flex().items_center().gap(px(6.0)).child(div().text_size(px(28.0)).font_weight(FontWeight::SEMIBOLD).child("Build your Roblox game")).child(div().text_size(px(14.0)).text_color(muted()).child("Describe it, design it, then test it in Studio.")), cx))
            .child(button("open-first", Some("folder-open"), "Open folder", Kind::Primary, true, Box::new(cx.listener(|this, _, _, cx| this.choose_project(cx)))))
            .when(!recent.is_empty(), |d| {
                d.child(v_flex().w(px(440.0)).gap(px(2.0)).child(div().px(px(10.0)).pb(px(4.0)).child(label("Recent"))).children(recent.into_iter().map(|(path, name)| {
                    let open = path.clone();
                    h_flex()
                        .id(SharedString::from(path.clone()))
                        .px(px(10.0))
                        .py(px(8.0))
                        .gap(px(10.0))
                        .rounded(px(10.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(veil(0.07)))
                        .child(icon("folder", 16.0, muted()))
                        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().min_w_0().flex_1().truncate().text_size(px(12.0)).text_color(faint()).child(path))
                        .on_click(cx.listener(move |this, _, _, cx| match PathBuf::from(&open) {
                            p if p.is_dir() => this.open_project(&p, cx),
                            _ => {
                                let _ = this.store.lock().unwrap().forget_project(&open);
                                this.projects.retain(|(p, _)| *p != open);
                                this.toast("That folder no longer exists, so it was removed from the list", true, cx);
                            }
                        }))
                })))
            })
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent = self.accent();
        let nav_at = Page::NAV.iter().position(|p| *p == self.page);
        const ROW: f32 = 33.0;
        let shown: Vec<_> = self.sessions.iter().take(40).cloned().collect();
        let active = self.active.filter(|_| self.page == Page::Chat).and_then(|id| shown.iter().position(|s| s.id == id));
        let nav = div()
            .relative()
            .child(
                div().absolute().left_0().right_0().h(px(ROW - 2.0)).rounded(px(10.0)).with_spring(
                    "nav-highlight",
                    SpringAnimation::new(SpringConfig::new(460.0, 36.0, 1.0)).to(nav_at.unwrap_or(0) as f32 * ROW),
                    { let on = nav_at.is_some(); move |el, y: f32| el.top(px(y + 1.0)).bg(veil(if on { 0.10 } else { 0.0 })) },
                ),
            )
            .children(Page::NAV.iter().enumerate().map(|(i, page)| {
                let (page, on) = (*page, nav_at == Some(i));
                let badge = match page {
                    Page::Design if !self.drafts.is_empty() => Some(self.drafts.len()),
                    _ => None,
                };
                h_flex()
                    .id(page.label())
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(page.label())
                    .relative()
                    .h(px(ROW))
                    .px(px(10.0))
                    .gap(px(10.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .text_size(px(13.5))
                    .text_color(if on { text() } else { muted() })
                    .hover(|s| s.text_color(text()))
                    .child(icon(page.icon(), 17.0, if on { text() } else { muted() }))
                    .child(div().flex_1().when(on, |d| d.font_weight(FontWeight::MEDIUM)).child(page.label()))
                    .when_some(badge, |d, n| d.child(div().px(px(6.0)).rounded_full().bg(hex(accent, 0.18)).text_size(px(11.0)).text_color(hex(accent, 1.0)).child(n.to_string())))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
            }));
        let chats = div().relative().when(!shown.is_empty(), |d| d.child(branches(shown.len(), active, accent))).children(shown.iter().map(|s| {
            let id = s.id;
            let on = self.active == Some(id) && self.page == Page::Chat;
            let state = self.chats.get(&id);
            let busy = state.is_some_and(|c| c.busy.is_some());
            let waiting = state.is_some_and(|c| c.items.iter().any(|i| matches!(i, Item::Gate { answer: None, .. } | Item::Ask { state: super::cloud::AskState::Waiting, .. })));
            let tasking = state.is_some_and(|c| c.tasking());
            let group = SharedString::from(format!("chat-{id}"));
            h_flex()
                .id(("chat", id as usize))
                .group(group.clone())
                .h(px(30.0))
                .ml(px(34.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .gap(px(6.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .when(on, |d| d.bg(veil(0.08)))
                .hover(|s| s.bg(veil(0.06)))
                .text_size(px(13.0))
                .text_color(if on { text() } else { muted() })
                .child(div().flex_1().min_w_0().truncate().child(s.title.clone()))
                .when(waiting, |d| d.child(icon("shield-check", 13.0, hex(WARN, 1.0))))
                .when(busy && !waiting, |d| d.child(if tasking { blocks(SharedString::from(format!("chat-task-{id}")), hex(accent, 1.0), cx) } else { lattice(SharedString::from(format!("chat-busy-{id}")), hex(accent, 1.0), cx) }))
                .when(!busy, |d| {
                    d.child(div().id(("delete", id as usize)).test_support().role(Role::Button).aria_label("Delete chat").opacity(0.0).group_hover(group, |s| s.opacity(1.0)).p(px(4.0)).rounded(px(6.0)).hover(|s| s.bg(veil(0.1))).child(icon("trash", 12.0, faint())).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_chat(id, cx);
                    })))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.open_chat(id, cx)))
        }));

        let project = self.project.as_ref().map(|p| p.name());
        let body = v_flex()
            .w(px(SIDEBAR))
            .h_full()
            .px(px(10.0))
            .pb(px(10.0))
            .child(
                h_flex().h(px(46.0)).flex_none().px(px(8.0)).gap(px(9.0)).window_control_area(WindowControlArea::Drag).child(mark(18.0, accent)).child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child("RoVora Studio")),
            )
            .child(
                h_flex()
                    .id("project")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Switch project")
                    .h(px(36.0))
                    .flex_none()
                    .px(px(10.0))
                    .gap(px(9.0))
                    .mb(px(8.0))
                    .rounded(px(11.0))
                    .bg(veil(0.05))
                    .cursor_pointer()
                    .hover(|s| s.bg(veil(0.09)))
                    .child(icon("folder", 16.0, muted()))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(project.clone().unwrap_or_else(|| "Open a project".into())))
                    .child(icon("caret-down", 11.0, faint()))
                    .on_click(self.toggle_popover(Popover::Projects, cx)),
            )
            .child(nav)
            .child(
                h_flex().mt(px(16.0)).mb(px(4.0)).pl(px(10.0)).pr(px(2.0)).justify_between().child(label("Chats")).child(icon_button("new-chat", "plus", "New chat", false, Box::new(cx.listener(|this, _, _, cx| this.new_chat(cx))))),
            )
            .child(div().id("chats").flex_1().min_h_0().overflow_y_scroll().child(if shown.is_empty() { div().px(px(10.0)).child(small(if project.is_some() { "No chats yet" } else { "" })).into_any_element() } else { chats.into_any_element() }))
            .child(self.sidebar_footer(cx));
        body.into_any_element()
    }

    fn sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let job = self.jobs.values().next_back().cloned();
        let on = self.page == Page::Settings;
        v_flex()
            .flex_none()
            .gap(px(4.0))
            .pt(px(8.0))
            .when_some(job, |d, j| d.child(h_flex().px(px(10.0)).h(px(26.0)).gap(px(9.0)).text_size(px(12.0)).text_color(faint()).child(blocks("job", faint(), cx)).child(div().truncate().child(j))))
            .child(
                h_flex()
                    .id("settings")
                    .test_support()
                    .role(Role::Tab)
                    .aria_label("Settings")
                    .h(px(33.0))
                    .px(px(10.0))
                    .gap(px(10.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .text_size(px(13.5))
                    .text_color(if on { text() } else { muted() })
                    .when(on, |d| d.bg(veil(0.10)))
                    .hover(|s| s.bg(veil(0.07)).text_color(text()))
                    .child(icon("gear-six", 17.0, muted()))
                    .child("Settings")
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Settings, cx))),
            )
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tint, name) = match (&self.target, &self.gateway) {
            (Some(t), _) => (GOOD, t.place_name.clone()),
            (None, Some(_)) if !self.studios.is_empty() => (WARN, "Choose a Studio place".into()),
            _ => (FAINT, "Studio not connected".into()),
        };
        let maximized = window.is_maximized();
        let control = |id: &'static str, area: WindowControlArea, glyph: &'static str, name: &'static str, close: bool| {
            h_flex().id(id).group(id).test_support().role(Role::Button).aria_label(name).w(px(42.0)).h_full().justify_center().window_control_area(area).child(icon(glyph, 12.0, muted()).group_hover(id, move |s| s.text_color(if close { hex(0xFF5A52, 1.0) } else { text() })))
        };
        h_flex()
            .flex_none()
            .h(px(46.0))
            .pl(px(10.0))
            .gap(px(6.0))
            .child(icon_button("sidebar", "sidebar-simple", "Toggle sidebar", false, Box::new(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(muted()).child(match self.page {
                Page::Chat => self.active.and_then(|id| self.chats.get(&id)).map_or("New chat".to_string(), |c| c.session.title.clone()),
                p => p.label().to_string(),
            }))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            .child(
                h_flex()
                    .id("studio-status")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Studio connection")
                    .h(px(28.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(veil(0.045))
                    .hover(|s| s.bg(veil(0.09)))
                    .text_size(px(12.5))
                    .text_color(muted())
                    .child(div().size(px(7.0)).rounded_full().bg(hex(tint, 1.0)))
                    .child(div().max_w(px(220.0)).truncate().child(name))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.popover = if this.popover == Some(Popover::Studios) { None } else { Some(Popover::Studios) };
                        if this.popover.is_some() {
                            this.connect_studio(false, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(icon_button("search", "magnifying-glass", "Command palette", false, Box::new(cx.listener(|this, _, window, cx| this.open_palette(window, cx)))))
            .when(cfg!(windows), |d| {
                d.child(
                    div()
                        .flex()
                        .h_full()
                        .ml(px(4.0))
                        .child(control("min", WindowControlArea::Min, "minus", "Minimize", false))
                        .child(control("max", WindowControlArea::Max, if maximized { "copy-simple" } else { "maximize" }, "Maximize", false))
                        .child(control("close", WindowControlArea::Close, "x", "Close", true)),
                )
            })
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.prefs.sidebar = !self.prefs.sidebar;
        self.save_prefs();
        cx.notify();
    }

    fn drop_menu(&self, which: Popover, at: Point<Pixels>, from_right: bool, body: Div, cx: &mut Context<Self>) -> AnyElement {
        let menu = pop().absolute().top(at.y).map(|d| if from_right { d.right(at.x) } else { d.left(at.x) }).w(px(320.0)).p(px(6.0)).child(body).on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            if this.popover == Some(which) {
                this.popover = None;
                cx.notify();
            }
        }));
        if cx.reduce_motion() {
            return deferred(menu).with_priority(3).into_any_element();
        }
        let y = at.y;
        deferred(menu.with_animation(SharedString::from(format!("drop-{which:?}")), Animation::new(Duration::from_millis(180)).with_easing(ease()), move |el, t| el.opacity(t).top(y - px(6.0 * (1.0 - t))))).with_priority(3).into_any_element()
    }

    fn project_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let key = self.key();
        let body = v_flex()
            .children(self.projects.iter().take(8).map(|(path, name)| {
                let open = path.clone();
                h_flex().id(SharedString::from(format!("p-{path}"))).px(px(10.0)).h(px(34.0)).gap(px(9.0)).rounded(px(9.0)).cursor_pointer().hover(|s| s.bg(veil(0.08))).child(icon("folder", 15.0, muted())).child(div().flex_1().min_w_0().truncate().child(name.clone())).when(*path == key, |d| d.child(icon("check", 12.0, hex(self.accent(), 1.0)))).on_click(cx.listener(move |this, _, _, cx| this.open_project(Path::new(&open), cx)))
            }))
            .child(h_flex().id("other").px(px(10.0)).h(px(34.0)).gap(px(9.0)).rounded(px(9.0)).cursor_pointer().hover(|s| s.bg(veil(0.08))).child(icon("folder-open", 15.0, muted())).child("Open another folder").on_click(cx.listener(|this, _, _, cx| {
                this.popover = None;
                this.choose_project(cx);
            })));
        self.drop_menu(Popover::Projects, point(px(10.0), px(88.0)), false, body, cx)
    }

    fn studio_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let looking = self.working("Looking for Studio");
        let pinned = self.target.as_ref().map(|t| t.studio_id.clone());
        let body = v_flex()
            .child(h_flex().px(px(10.0)).pt(px(6.0)).pb(px(4.0)).justify_between().child(label("Studio windows")).child(icon_button("rescan", "arrow-clockwise", "Look again", false, Box::new(cx.listener(|this, _, _, cx| this.connect_studio(true, cx))))))
            .children(self.studios.iter().map(|s| {
                let (studio, on) = (s.clone(), pinned.as_ref() == Some(&s.id));
                h_flex().id(SharedString::from(format!("st-{}", s.id))).px(px(10.0)).h(px(36.0)).gap(px(9.0)).rounded(px(9.0)).cursor_pointer().hover(|s| s.bg(veil(0.08))).child(icon("cube", 15.0, muted())).child(div().flex_1().min_w_0().truncate().child(s.name.clone())).when(on, |d| d.child(chip(None, "Connected", hex(GOOD, 1.0)))).on_click(cx.listener(move |this, _, _, cx| this.pin_studio(studio.clone(), cx)))
            }))
            .when(self.studios.is_empty(), |d| {
                d.child(div().px(px(10.0)).pb(px(10.0)).child(small(match (&self.studio_error, looking) {
                    (_, true) => "Looking for open Studio windows".to_string(),
                    (Some(e), _) => e.clone(),
                    _ => "Open a place in Roblox Studio and turn on its MCP server in Assistant settings.".into(),
                })))
            })
            .when(pinned.is_some(), |d| {
                d.child(h_flex().id("disconnect").px(px(10.0)).h(px(34.0)).gap(px(9.0)).rounded(px(9.0)).cursor_pointer().hover(|s| s.bg(veil(0.08))).child(icon("plugs", 15.0, muted())).child("Disconnect").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(g) = &this.gateway {
                        g.unpin();
                    }
                    this.target = None;
                    this.popover = None;
                    this.pages.tree.clear();
                    this.publish_target();
                    this.refresh_checkpoints();
                    cx.notify();
                })))
            });
        self.drop_menu(Popover::Studios, point(px(170.0), px(44.0)), true, body, cx)
    }

    pub fn modal(&self, id: &'static str, body: Div, cx: &mut Context<Self>) -> AnyElement {
        let _ = cx.entity();
        let shade = h_flex().absolute().size_full().occlude().justify_center().bg(hex(0, 0.45));
        if cx.reduce_motion() {
            return deferred(shade.child(body)).with_priority(5).into_any_element();
        }
        deferred(shade.child(body.relative().with_animation(id, Animation::new(Duration::from_millis(220)).with_easing(ease()), |el, t| el.opacity(t).top(px(14.0 * (1.0 - t)))))).with_priority(5).into_any_element()
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search commands, screens, chats and Luau symbols"));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.palette_at = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let at = this.palette_at;
                this.run_command(at, window, cx);
            }
            _ => {}
        })
        .detach();
        self.palette = Some(input);
        self.palette_at = 0;
        self.popover = None;
        self.refresh_index(cx);
        cx.notify();
    }

    fn run_command(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.commands(cx).into_iter().nth(at);
        self.palette = None;
        self.focus.focus(window, cx);
        if let Some(c) = command {
            (c.run)(self, window, cx);
        }
        cx.notify();
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        let query = self.palette.as_ref().map(|i| i.read(cx).value().trim().to_lowercase()).unwrap_or_default();
        let mut out: Vec<Command> = vec![];
        let mut add = |icon: &'static str, title: String, hint: String, run: Run| out.push(Command { icon, title, hint, run });
        for p in Page::NAV.into_iter().chain([Page::Settings]) {
            add(p.icon(), format!("Go to {}", p.label()), String::new(), Box::new(move |this, _, cx| this.go(p, cx)));
        }
        add("plus", "New chat".into(), "Ctrl N".into(), Box::new(|this, _, cx| this.new_chat(cx)));
        add("folder-open", "Open folder".into(), String::new(), Box::new(|this, _, cx| this.choose_project(cx)));
        add("sidebar-simple", "Toggle sidebar".into(), "Ctrl B".into(), Box::new(|this, _, cx| this.toggle_sidebar(cx)));
        add("brain", "Raise reasoning".into(), "Ctrl Shift Up".into(), Box::new(|this, _, cx| this.nudge_effort(true, cx)));
        add("brain", "Lower reasoning".into(), "Ctrl Shift Down".into(), Box::new(|this, _, cx| this.nudge_effort(false, cx)));
        add("cube", "Look for Studio".into(), String::new(), Box::new(|this, _, cx| this.connect_studio(true, cx)));
        for p in Provider::ALL {
            add("robot", format!("Use {}", p.label()), String::new(), Box::new(move |this, _, cx| this.pick_provider(p, cx)));
        }
        for s in self.drafts.iter().chain(&self.screens) {
            let id = s.screen_id.clone();
            add("frame-corners", format!("Open {}", s.title), "Screen".into(), Box::new(move |this, _, cx| this.open_screen(&id, cx)));
        }
        for s in self.sessions.iter().take(60) {
            let id = s.id;
            add("chat-circle-dots", s.title.clone(), "Chat".into(), Box::new(move |this, _, cx| this.open_chat(id, cx)));
        }
        out.retain(|c| query.split_whitespace().all(|w| c.title.to_lowercase().contains(w)));
        if query.len() > 1
            && let (Some(project), Ok(index)) = (&self.project, self.index.try_lock())
        {
            for (path, s) in index.find(&query, 12) {
                let (file, line) = (path.to_path_buf(), s.line);
                let place = path.strip_prefix(&project.root).unwrap_or(path).display().to_string();
                out.push(Command { icon: "code", title: s.name.clone(), hint: format!("{place}:{line}"), run: Box::new(move |this, _, cx| this.open_file(file.clone(), line, cx)) });
            }
        }
        out.truncate(40);
        out
    }

    fn palette_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.palette.as_ref()?;
        let commands = self.commands(cx);
        let at = self.palette_at.min(commands.len().saturating_sub(1));
        let body = pop()
            .w(px(600.0))
            .overflow_hidden()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.palette = None;
                this.focus.focus(window, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                match e.keystroke.key.as_str() {
                    "down" => this.palette_at += 1,
                    "up" => this.palette_at = this.palette_at.saturating_sub(1),
                    _ => return,
                }
                let count = this.commands(cx).len();
                this.palette_at = this.palette_at.min(count.saturating_sub(1));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(h_flex().px(px(14.0)).h(px(50.0)).gap(px(10.0)).border_b_1().border_color(line()).child(icon("magnifying-glass", 17.0, faint())).child(div().flex_1().text_size(px(15.0)).child(Input::new(input).appearance(false))))
            .child(div().id("commands").max_h(px(380.0)).overflow_y_scroll().p(px(6.0)).children(commands.into_iter().enumerate().map(|(i, c)| {
                h_flex()
                    .id(("command", i))
                    .h(px(36.0))
                    .px(px(10.0))
                    .gap(px(11.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .when(i == at, |d| d.bg(veil(0.09)))
                    .hover(|s| s.bg(veil(0.09)))
                    .child(icon(c.icon, 16.0, muted()))
                    .child(div().flex_1().min_w_0().truncate().child(c.title))
                    .child(div().max_w(px(240.0)).truncate().text_size(px(12.0)).text_color(faint()).child(c.hint))
                    .on_click(cx.listener(move |this, _, window, cx| this.run_command(i, window, cx)))
            })));
        Some(self.modal("palette", body, cx))
    }

    fn toast_stack(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().absolute().bottom(px(20.0)).right(px(20.0)).w(px(360.0)).gap(px(8.0)).children(self.toasts.iter().map(|t| {
            let id = t.id;
            let el = pop().flex_row().items_start().p(px(13.0)).gap(px(10.0)).rounded(px(13.0)).text_size(px(13.0)).child(lead(icon(if t.bad { "warning-circle" } else { "check-circle" }, 16.0, hex(if t.bad { BAD } else { GOOD }, 1.0)))).child(div().flex_1().min_w_0().child(pick(format!("toast-text-{id}"), t.text.clone()))).child(
                div().id(("toast-x", id)).test_support().role(Role::Button).aria_label("Dismiss").cursor_pointer().child(lead(icon("x", 12.0, faint()))).on_click(cx.listener(move |this, _, _, cx| {
                    this.toasts.retain(|t| t.id != id);
                    cx.notify();
                })),
            );
            enter(("toast", id), el, cx)
        }))
    }

    pub fn ownership_note(&self) -> Option<(String, bool)> {
        match self.project.as_ref()?.ownership() {
            Ownership::Rojo(file) => Some((format!("Rojo project ({}). Rojo owns the instances it syncs; RoVora screens live in StarterGui, so exclude them from the sync or export them as files.", file.file_name().unwrap_or_default().to_string_lossy()), true)),
            Ownership::Studio => None,
        }
    }
}

/// The RoVora mark: a hexagonal R notch drawn as paths so it stays sharp at any size.
pub fn mark(size_: f32, accent: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, window, _| {
        let s = f32::from(b.size.width) / 20.0;
        let at = |x: f32, y: f32| b.origin + point(px(x * s), px(y * s));
        let shape = |points: &[(f32, f32)]| {
            let mut p = PathBuilder::fill();
            for (i, (x, y)) in points.iter().enumerate() {
                if i == 0 { p.move_to(at(*x, *y)) } else { p.line_to(at(*x, *y)) }
            }
            p.close();
            p.build()
        };
        if let Ok(path) = shape(&[(3.0, 1.0), (13.5, 1.0), (18.0, 5.5), (18.0, 9.0), (14.0, 12.5), (3.0, 12.5)]) {
            window.paint_path(path, hex(TEXT, 1.0));
        }
        if let Ok(path) = shape(&[(3.0, 14.0), (8.5, 14.0), (8.5, 19.0), (3.0, 19.0)]) {
            window.paint_path(path, hex(TEXT, 1.0));
        }
        if let Ok(path) = shape(&[(10.0, 14.0), (14.0, 14.0), (18.5, 19.0), (13.6, 19.0)]) {
            window.paint_path(path, hex(accent, 1.0));
        }
    })
    .size(px(size_))
    .flex_none()
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "driver")]
        let began = Instant::now();
        self.stage.sharpness.set(window.scale_factor());
        for act in std::mem::take(&mut self.fill) {
            act(self, window, cx);
        }
        // One steady redraw a second keeps elapsed times honest while an agent works.
        if self.active.and_then(|id| self.chats.get(&id)).is_some_and(|c| c.busy.is_some()) && !self.pages.ticking {
            self.pages.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    this.pages.ticking = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let page = match self.page {
            Page::Home => self.home(cx),
            Page::Chat if self.project.is_none() => self.home(cx),
            Page::Chat => self.chat_page(window, cx),
            Page::Design => self.design_page(window, cx),
            Page::Assets => self.assets_page(window, cx),
            Page::Code => self.code_page(cx),
            Page::Live => self.live_page(cx),
            Page::Changes => self.changes_page(cx),
            Page::Tests => self.tests_page(cx),
            Page::Skills => self.skills_page(cx),
            Page::Settings => self.settings_page(cx),
        };
        let glass = self.glass;
        let sidebar = self.sidebar(cx);
        let open = if self.prefs.sidebar { SIDEBAR } else { 0.0 };
        let maximized = window.is_maximized();
        div()
            .id("root")
            .key_context("RoVora")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .font_family(SANS)
            .text_size(px(13.5))
            .text_color(text())
            // The desktop shows through here; the slider in Settings controls how much.
            .bg(hex(0x0B0B0C, 1.0 - glass * 0.62))
            .on_action(cx.listener(|this, _: &Palette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &NewChat, _, cx| this.new_chat(cx)))
            .on_action(cx.listener(|this, _: &AddFiles, _, cx| this.choose_files(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.go(Page::Settings, cx)))
            .on_action(cx.listener(|this, _: &EffortUp, _, cx| this.nudge_effort(true, cx)))
            .on_action(cx.listener(|this, _: &EffortDown, _, cx| this.nudge_effort(false, cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo_edit(false, cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.undo_edit(true, cx)))
            .on_action(cx.listener(|this, _: &DeleteNode, _, cx| this.delete_nodes(cx)))
            .on_action(cx.listener(|this, _: &DuplicateNode, _, cx| this.duplicate_nodes(cx)))
            .on_action(cx.listener(|this, _: &NudgeLeft, _, cx| this.nudge(-1.0, 0.0, cx)))
            .on_action(cx.listener(|this, _: &NudgeRight, _, cx| this.nudge(1.0, 0.0, cx)))
            .on_action(cx.listener(|this, _: &NudgeUp, _, cx| this.nudge(0.0, -1.0, cx)))
            .on_action(cx.listener(|this, _: &NudgeDown, _, cx| this.nudge(0.0, 1.0, cx)))
            .on_action(cx.listener(|this, _: &Save, _, cx| match this.page {
                Page::Design => { this.save_design(cx); }
                Page::Code => this.save_file(cx),
                _ => {}
            }))
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.stop_glide(cx) {
                } else if this.palette.take().is_some() {
                    this.focus.focus(window, cx);
                } else if this.close_cloud(cx) {
                } else if this.popover.take().is_none() {
                    this.design.pending = None;
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.turn_model(e, cx);
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, _| {
                this.viewers.turning = None;
            }))
            .child(self.glide_input(cx))
            .child(
                div().h_full().flex_none().overflow_hidden().child(sidebar).with_spring("sidebar", SpringAnimation::new(SpringConfig::new(420.0, 40.0, 1.0)).to(open), |el, w: f32| el.w(px(w.max(0.0)))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.top_bar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .when(!self.prefs.sidebar, |d| d.ml(px(8.0)))
                            .mr(px(if maximized { 0.0 } else { 8.0 }))
                            .mb(px(if maximized { 0.0 } else { 8.0 }))
                            .rounded(px(16.0))
                            .overflow_hidden()
                            .bg(hex(0x131315, 1.0 - glass * 0.30))
                            .border_1()
                            .border_color(veil(0.06))
                            .child(page),
                    ),
            )
            .when(self.popover == Some(Popover::Projects), |d| d.child(self.project_menu(cx)))
            .when(self.popover == Some(Popover::Studios), |d| d.child(self.studio_menu(cx)))
            .children(self.pending_sheet(cx))
            .children(self.cloud_sheets(window, cx))
            .children(self.palette_view(cx))
            .child(deferred(self.toast_stack(cx)).with_priority(6))
            .children(self.glide_mark())
            .map(|d| {
                #[cfg(feature = "driver")]
                let d = d.child(deferred(super::pace::meter(began)).with_priority(99));
                d
            })
    }
}
