//! Files added to a message: the + menu, the cards above the text, and dropping files on the chat.

use std::path::{Path, PathBuf};

use gpui_kit::{prelude::FluentBuilder as _, *};
use rovora_attach::{Attachment, Kind as What};
use rovora_project::packs;

use super::{Page, Popover, Studio, theme::*};

/// A file waiting to be sent.
pub struct Held {
    id: usize,
    name: String,
    folder: PathBuf,
    /// `None` while it is being opened.
    file: Option<Attachment>,
}

pub fn home() -> PathBuf {
    packs::home().join("attachments")
}

fn new_folder(id: usize) -> PathBuf {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis());
    home().join(format!("{stamp}-{id}"))
}

/// Deletes RoVora's own copy of an attachment. The user's file is somewhere else and stays.
pub fn discard(folder: &Path) {
    if folder.parent() == Some(home().as_path()) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

fn glyph(kind: What) -> &'static str {
    match kind {
        What::Image => "image",
        What::Video => "film-strip",
        What::Audio => "music-notes",
        What::Archive => "file-zip",
        What::Document => "file-text",
        What::Roblox => "cube",
        What::Text => "file-code",
        What::Folder => "folder-simple",
        What::Other => "file-text",
        What::Pasted => "text-t",
    }
}

fn about(file: &Attachment) -> String {
    if file.kind == What::Pasted {
        return format!("Pasted text · {}", rovora_attach::size(file.size));
    }
    let kind = match Path::new(&file.name).extension() {
        Some(e) if file.kind != What::Folder && e.len() < 6 => e.to_string_lossy().to_uppercase(),
        _ => file.kind.label().to_string(),
    };
    format!("{kind} · {}", rovora_attach::size(file.size))
}

/// A picture for anything that can be looked at, or an icon with a name.
fn face(name: &str, file: Option<&Attachment>, cx: &App) -> Div {
    let look = file.filter(|f| f.kind == What::Image).and_then(|f| f.views.first());
    if let Some(picture) = look {
        return div().size(px(58.0)).rounded(px(12.0)).border_1().border_color(veil(0.12)).bg(veil(0.05)).child(super::pictures::pic(picture.clone(), 116.0).size_full().rounded(px(11.0)).object_fit(ObjectFit::Cover));
    }
    // A video or page shows its first picture in place of the icon.
    let small = file.and_then(|f| matches!(f.kind, What::Video | What::Document).then(|| f.views.first()).flatten());
    let tile = h_flex().size(px(40.0)).flex_none().justify_center().rounded(px(9.0)).bg(veil(0.08)).map(|d| match (file, small) {
        (None, _) => d.child(blocks(SharedString::from(format!("opening-{name}")), muted(), cx)),
        (_, Some(picture)) => d.child(super::pictures::pic(picture.clone(), 80.0).size_full().rounded(px(9.0)).object_fit(ObjectFit::Cover)),
        (Some(f), None) => d.child(icon(glyph(f.kind), 19.0, muted())),
    });
    h_flex()
        .h(px(58.0))
        .w(px(214.0))
        .pl(px(8.0))
        .pr(px(12.0))
        .gap(px(10.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(veil(0.10))
        .bg(veil(0.05))
        .child(tile)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(px(13.0)).text_color(text()).child(name.to_string()))
                .child(div().truncate().text_size(px(11.5)).text_color(faint()).child(file.map_or("Opening".to_string(), about))),
        )
}

impl Studio {
    /// Copies and opens files in the background, so sending is instant.
    pub fn attach_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        const MOST: usize = 20;
        if self.attached.len() + paths.len() > MOST {
            self.toast(format!("A message can hold {MOST} files. Put more in a folder or a zip."), true, cx);
        }
        let room = MOST.saturating_sub(self.attached.len());
        for source in paths.into_iter().take(room) {
            self.next_id += 1;
            let id = self.next_id;
            let folder = new_folder(id);
            let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.attached.push(Held { id, name: name.clone(), folder: folder.clone(), file: None });
            let to = folder.clone();
            self.job(&format!("Opening {name}"), cx, move || rovora_attach::open_apart(&source, &to), move |this, result, cx| {
                let held = this.attached.iter().position(|h| h.id == id);
                match (result, held) {
                    (Ok(file), Some(at)) => this.attached[at].file = Some(file),
                    (Err(e), at) => {
                        at.map(|at| this.attached.remove(at));
                        discard(&folder);
                        this.toast(e, true, cx);
                    }
                    // Removed while it was still opening.
                    (Ok(_), None) => discard(&folder),
                }
            });
        }
        self.go(Page::Chat, cx);
        self.later(cx, |this, window, cx| this.composer.update(cx, |c, cx| c.focus(window, cx)));
    }

    pub fn choose_files(&mut self, folders: bool, cx: &mut Context<Self>) {
        self.popover = None;
        let paths = cx.prompt_for_paths(PathPromptOptions { files: !folders, directories: folders, multiple: true, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| this.attach_files(paths, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// Takes files and pictures from the clipboard. Text is left to the text box.
    pub fn paste_files(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let (mut paths, mut long) = (vec![], None);
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(files) => paths.extend(files.paths().iter().cloned()),
                ClipboardEntry::Image(picture) => {
                    let end = picture.format().mime_type().rsplit('/').next().unwrap_or("png").split('+').next().unwrap_or("png").to_string();
                    self.next_id += 1;
                    let folder = home().join("pasted");
                    let file = folder.join(format!("Pasted image {}.{end}", self.next_id));
                    if std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, picture.bytes())).is_ok() {
                        paths.push(file);
                    }
                }
                // Long text becomes a card, so the message stays easy to read. The agent still gets all of it.
                ClipboardEntry::String(words) if words.text().len() > 3000 || words.text().lines().count() > 60 => long = Some(words.text().clone()),
                ClipboardEntry::String(_) => {}
            }
        }
        let any = !paths.is_empty();
        if any {
            self.attach_files(paths, cx);
            return true;
        }
        let Some(words) = long else { return false };
        self.next_id += 1;
        match rovora_attach::paste(&words, &new_folder(self.next_id)) {
            Ok(file) => self.return_files(vec![file]),
            Err(e) => self.toast(e, true, cx),
        }
        cx.notify();
        true
    }

    pub fn files_ready(&self) -> bool {
        self.attached.iter().all(|h| h.file.is_some())
    }

    pub fn take_files(&mut self) -> Vec<Attachment> {
        std::mem::take(&mut self.attached).into_iter().filter_map(|h| h.file).collect()
    }

    /// Puts files back after a message could not be sent.
    pub fn return_files(&mut self, files: Vec<Attachment>) {
        for file in files {
            self.next_id += 1;
            let folder = file.path.parent().map(Path::to_path_buf).unwrap_or_default();
            self.attached.push(Held { id: self.next_id, name: file.name.clone(), folder, file: Some(file) });
        }
    }

    /// The files above the text being written.
    pub fn held_files(&self, cx: &mut Context<Self>) -> Option<Div> {
        (!self.attached.is_empty()).then(|| {
            h_flex().flex_wrap().gap(px(8.0)).px(px(12.0)).pt(px(12.0)).children(self.attached.iter().map(|h| {
                let id = h.id;
                div().relative().child(face(&h.name, h.file.as_ref(), cx)).child(
                    h_flex()
                        .id(("detach", id))
                        .test_support()
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("Remove {}", h.name)))
                        .absolute()
                        .top(px(-6.0))
                        .right(px(-6.0))
                        .size(px(19.0))
                        .justify_center()
                        .rounded_full()
                        .bg(hex(0x3A3A3F, 1.0))
                        .border_1()
                        .border_color(veil(0.16))
                        .cursor_pointer()
                        .hover(|s| s.bg(hex(0x55555C, 1.0)))
                        .child(icon("x", 9.0, text()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(at) = this.attached.iter().position(|h| h.id == id) {
                                let held = this.attached.remove(at);
                                // One still being opened is cleaned up when that ends.
                                if held.file.is_some() {
                                    discard(&held.folder);
                                }
                            }
                            cx.notify();
                        })),
                )
            }))
        })
    }

    /// The files of a message already sent. A click shows the file in its folder and never runs it.
    pub fn sent_files(&self, key: &str, files: &[Attachment], cx: &mut Context<Self>) -> Div {
        h_flex().flex_wrap().justify_end().gap(px(8.0)).max_w(px(600.0)).children(files.iter().enumerate().map(|(i, file)| {
            let path = file.path.clone();
            div()
                .id(SharedString::from(format!("{key}-file-{i}")))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Show {}", file.name)))
                .cursor_pointer()
                .rounded(px(12.0))
                .hover(|s| s.opacity(0.85))
                .child(face(&file.name, Some(file), cx))
                .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&path)))
        }))
    }

    pub fn add_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: &'static str, glyph: &'static str, keys: &'static str| {
            h_flex()
                .id(id)
                .test_support()
                .role(Role::MenuItem)
                .aria_label(id)
                .h(px(34.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .text_size(px(13.5))
                .hover(|s| s.bg(veil(0.08)))
                .child(icon(glyph, 16.0, muted()))
                .child(div().flex_1().child(id))
                .child(div().text_size(px(12.0)).text_color(faint()).child(keys))
        };
        let body = v_flex()
            .p(px(5.0))
            .child(row("Add files or photos", "paperclip", "Ctrl+U").on_click(cx.listener(|this, _, _, cx| this.choose_files(false, cx))))
            .child(row("Add folder", "folder-simple", "").on_click(cx.listener(|this, _, _, cx| this.choose_files(true, cx))))
            .child(row("Slash commands", "slash", "/").on_click(cx.listener(|this, _, window, cx| {
                let gap = if this.composer_text.is_empty() || this.composer_text.ends_with([' ', '\n']) { "" } else { " " };
                let text = format!("{}{gap}/", this.composer_text);
                this.fill_composer(text, window, cx);
            })));
        self.menu(Popover::Add, 236.0, -1.0, body, cx)
    }

    /// Lets files be dropped anywhere on the chat, and says so while they hover.
    pub fn drop_zone(&self, inside: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("chat-drop")
            .group("chat-drop")
            .relative()
            .size_full()
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| this.attach_files(files.paths().to_vec(), cx)))
            // GPUI ignores hover after a key press until the mouse moves, and a drag from Explorer
            // does not count as the mouse. Without this, dropping a file after typing does nothing.
            .child(
                canvas(|_, _, _| {}, |_, _, window, _| {
                    window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && cx.has_active_drag() && window.last_input_was_keyboard() {
                            let event = event.clone();
                            window.defer(cx, move |window, cx| {
                                window.dispatch_event(PlatformInput::MouseMove(event), cx);
                            });
                        }
                    });
                })
                .absolute()
                .size_0(),
            )
            .child(inside)
            .child(
                // The empty `drag_over` is needed: GPUI only looks at the group style of elements that track the mouse.
                div().absolute().inset_0().p(px(12.0)).opacity(0.0).drag_over::<ExternalPaths>(|s, _, _, _| s).group_drag_over::<ExternalPaths>("chat-drop", |s| s.opacity(1.0)).child(
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .rounded(px(18.0))
                        .border_2()
                        .border_dashed()
                        .border_color(hex(self.accent(), 0.7))
                        .bg(hex(0x0E0E10, 0.88))
                        .child(icon("paperclip", 30.0, hex(self.accent(), 1.0)))
                        .child(div().text_size(px(16.0)).font_weight(FontWeight::MEDIUM).text_color(text()).child("Drop to add to your message")),
                ),
            )
            .into_any_element()
    }
}
