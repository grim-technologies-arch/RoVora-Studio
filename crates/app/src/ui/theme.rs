//! Colours, type and the small controls every page shares.

use std::borrow::Cow;

use gpui_kit::{prelude::FluentBuilder as _, *};

#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/*.svg"]
#[include = "fonts/*.ttf"]
struct Files;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match Files::get(path) {
            Some(file) => Ok(Some(file.data)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    ["fonts/geist.ttf", "fonts/geist-mono.ttf"].iter().filter_map(|f| Files::get(f)).map(|f| f.data).collect()
}

pub const SANS: &str = "Geist";
pub const MONO: &str = "Geist Mono";

pub const ACCENTS: [(&str, u32); 5] = [("Ice", 0x8FB8FF), ("Mint", 0x6FE0B7), ("Amber", 0xFFC26B), ("Rose", 0xFF8FA3), ("Paper", 0xEDEDED)];

pub fn hex(rgb: u32, alpha: f32) -> Hsla {
    rgba((rgb << 8) | (alpha.clamp(0.0, 1.0) * 255.0) as u32).into()
}
pub fn rgb8(c: [u8; 3], alpha: f32) -> Hsla {
    hex(u32::from_be_bytes([0, c[0], c[1], c[2]]), alpha)
}
/// White at a given strength. Surfaces are layered from this so the glass stays visible.
pub fn veil(alpha: f32) -> Hsla {
    hex(0xFFFFFF, alpha)
}

pub const TEXT: u32 = 0xEDEDEE;
pub const MUTED: u32 = 0x9A9AA2;
pub const FAINT: u32 = 0x6C6C75;
pub const GOOD: u32 = 0x63D297;
pub const WARN: u32 = 0xF2B45C;
pub const BAD: u32 = 0xF4737F;
/// Opaque surface for anything floating above content.
pub const POP: u32 = 0x1A1A1D;

pub fn text() -> Hsla {
    hex(TEXT, 1.0)
}
pub fn muted() -> Hsla {
    hex(MUTED, 1.0)
}
pub fn faint() -> Hsla {
    hex(FAINT, 1.0)
}
pub fn line() -> Hsla {
    veil(0.07)
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 255) as f32, ((b >> shift) & 255) as f32);
        ((x + (y - x) * t.clamp(0.0, 1.0)).round() as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

pub fn setup(cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    let _ = cx.text_system().add_fonts(fonts());
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = SANS.into();
    theme.font_size = px(13.5);
    theme.mono_font_family = MONO.into();
    theme.mono_font_size = px(12.5);
    theme.radius = px(9.0);
    theme.radius_lg = px(14.0);
    theme.background = hex(0x121214, 1.0);
    // The library paints this behind the whole window, which would hide the acrylic.
    theme.tokens.background = hex(0x121214, 0.0).into();
    theme.foreground = text();
    theme.border = veil(0.09);
    theme.input = veil(0.10);
    theme.ring = veil(0.28);
    theme.selection = hex(0x5B8DEF, 0.45);
    theme.muted_foreground = faint();
    theme.popover = hex(POP, 1.0);
    super::luau::setup(theme);
}

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(color)
}

/// Centres a mark on the first line of the text beside it, for rows whose text can wrap.
/// The empty text gives the box the exact line height of the inherited font size.
pub fn lead(mark: impl IntoElement) -> Div {
    h_flex().flex_none().child(mark).child(div().w(px(0.0)).overflow_hidden().child("\u{200b}"))
}

pub fn ease() -> impl Fn(f32) -> f32 {
    ease_out_quint()
}

/// Fades and lifts an element in when it first appears.
pub fn enter<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return el.into_any_element();
    }
    el.relative()
        .with_animation(id, Animation::new(std::time::Duration::from_millis(240)).with_easing(ease()), |el, t| el.opacity(t).top(px(8.0 * (1.0 - t))))
        .into_any_element()
}

/// Text that can be highlighted with the mouse and copied. The id must be unique among its siblings.
pub fn pick(id: impl Into<SharedString>, t: impl Into<SharedString>) -> gpui_kit::base::SelectableText {
    gpui_kit::base::SelectableText::new(id.into(), t).in_paint_order()
}

/// Floating surface for menus and dialogs.
pub fn pop() -> Div {
    v_flex().occlude().bg(hex(POP, 1.0)).border_1().border_color(veil(0.10)).rounded(px(16.0)).shadow(vec![
        BoxShadow { color: hex(0, 0.45), offset: point(px(0.), px(18.)), blur_radius: px(48.), spread_radius: px(-8.), inset: false },
        BoxShadow { color: hex(0, 0.30), offset: point(px(0.), px(2.)), blur_radius: px(8.), spread_radius: px(0.), inset: false },
    ])
}

pub fn v_flex() -> Div {
    div().flex().flex_col()
}
pub fn h_flex() -> Div {
    div().flex().flex_row().items_center()
}

pub fn card() -> Div {
    v_flex().bg(veil(0.035)).border_1().border_color(line()).rounded(px(14.0))
}

/// A card of rows with a line between each two. The last row has none, since the card's own edge is there.
pub fn rows<E: IntoElement>(rows: impl IntoIterator<Item = E>) -> Div {
    card().children(rows.into_iter().enumerate().map(|(i, row)| div().when(i > 0, |d| d.border_t_1().border_color(line())).child(row)))
}

pub fn heading(title: impl Into<SharedString>, about: impl Into<SharedString>) -> Div {
    let about = about.into();
    v_flex()
        .gap(px(3.0))
        .child(div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(text()).child(title.into()))
        .when(!about.is_empty(), |d| d.child(div().text_size(px(13.0)).text_color(muted()).child(about)))
}

pub fn label(t: impl Into<SharedString>) -> Div {
    div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(faint()).child(t.into())
}

pub fn small(t: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).text_color(muted()).child(t.into())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Primary,
    Plain,
    Ghost,
    Danger,
}

pub type Click = dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static;

/// A button whose label stays the same through the whole flow it starts.
pub fn button(id: impl Into<ElementId>, icon_name: Option<&str>, title: impl Into<SharedString>, kind: Kind, enabled: bool, click: Box<Click>) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    let title = title.into();
    let (bg, hover, fg) = match kind {
        Kind::Primary => (hex(0xF4F4F5, 1.0), hex(0xFFFFFF, 1.0), hex(0x101012, 1.0)),
        Kind::Plain => (veil(0.075), veil(0.13), text()),
        Kind::Ghost => (veil(0.0), veil(0.08), muted()),
        Kind::Danger => (hex(BAD, 0.16), hex(BAD, 0.26), hex(0xFFB3BB, 1.0)),
    };
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(title.clone())
        .h(px(30.0))
        .px(px(if title.is_empty() { 7.0 } else { 11.0 }))
        .gap(px(6.0))
        .justify_center()
        .flex_none()
        .rounded(px(9.0))
        .bg(bg)
        .text_color(fg)
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .when_some(icon_name, |d, i| d.child(icon(i, 15.0, fg)))
        .when(!title.is_empty(), |d| d.child(title))
        .map(|d| match enabled {
            true => d.tab_index(0).cursor_pointer().hover(move |s| s.bg(hover)).active(|s| s.opacity(0.8)).focus_visible(|s| s.border_1().border_color(veil(0.5))).on_click(click),
            false => d.opacity(0.4),
        })
}

pub fn icon_button(id: impl Into<ElementId>, icon_name: &str, name: &'static str, active: bool, click: Box<Click>) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(name)
        .size(px(30.0))
        .justify_center()
        .flex_none()
        .rounded(px(9.0))
        .cursor_pointer()
        .tab_index(0)
        .when(active, |d| d.bg(veil(0.10)))
        .hover(|s| s.bg(veil(0.09)))
        .active(|s| s.bg(veil(0.14)))
        .child(icon(icon_name, 16.0, if active { text() } else { muted() }))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx))
        .on_click(click)
}

/// An on/off switch with a sprung knob.
pub fn switch(id: impl Into<SharedString>, on: bool, accent: u32, click: Box<Click>) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    let id: SharedString = id.into();
    h_flex()
        .id(id.clone())
        .test_support()
        .role(Role::Switch)
        .aria_label(id.clone())
        .w(px(36.0))
        .h(px(21.0))
        .p(px(2.5))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .tab_index(0)
        .bg(if on { hex(accent, 0.95) } else { veil(0.13) })
        .child(
            div().size(px(16.0)).rounded_full().bg(if on { hex(0x101012, 1.0) } else { hex(0xD4D4D8, 1.0) }).relative().with_spring(
                SharedString::from(format!("{id}-knob")),
                SpringAnimation::new(SpringConfig::new(520.0, 34.0, 1.0)).to(if on { 15.0 } else { 0.0 }),
                |el, x: f32| el.left(px(x)),
            ),
        )
        .on_click(click)
}

/// A row of exclusive choices with a sliding highlight.
pub fn segments(id: &'static str, options: &[&str], selected: usize, width: f32, pick: impl Fn(usize, &mut Window, &mut App) + Clone + 'static) -> Div {
    let each = width / options.len() as f32;
    div()
        .relative()
        .flex()
        .flex_none()
        .w(px(width + 6.0))
        .h(px(30.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(veil(0.055))
        .child(
            div().absolute().top(px(3.0)).w(px(each)).h(px(24.0)).rounded(px(7.5)).bg(veil(0.12)).with_spring(
                id,
                SpringAnimation::new(SpringConfig::new(480.0, 38.0, 1.0)).to(3.0 + each * selected as f32),
                |el, x: f32| el.left(px(x)),
            ),
        )
        .children(options.iter().enumerate().map(|(i, name)| {
            let pick = pick.clone();
            h_flex()
                .id((id, i))
                .test_support()
                .role(Role::Tab)
                .aria_label(SharedString::from(name.to_string()))
                .w(px(each))
                .h_full()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(if i == selected { text() } else { muted() })
                .hover(|s| s.text_color(text()))
                .child(name.to_string())
                .on_click(move |_, window, cx| pick(i, window, cx))
        }))
}

pub fn chip(icon_name: Option<&str>, t: impl Into<SharedString>, color: Hsla) -> Div {
    h_flex()
        .h(px(22.0))
        .px(px(8.0))
        .gap(px(5.0))
        .flex_none()
        .rounded_full()
        .bg(Hsla { a: 0.13, ..color })
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .whitespace_nowrap()
        .when_some(icon_name, |d, i| d.child(icon(i, 12.0, color)))
        .child(t.into())
}

/// What a page shows when there is nothing in it yet, and the way forward.
pub fn empty(icon_name: &str, title: impl Into<SharedString>, about: impl Into<SharedString>) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .p(px(24.0))
        .child(h_flex().size(px(52.0)).mb(px(8.0)).justify_center().rounded(px(16.0)).bg(veil(0.05)).child(icon(icon_name, 24.0, muted())))
        .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(text()).child(title.into()))
        .child(div().max_w(px(380.0)).text_center().text_size(px(13.0)).text_color(muted()).child(about.into()))
}

/// Nine dots with a travelling wave: an agent is thinking.
pub fn lattice(id: impl Into<ElementId>, color: Hsla, cx: &App) -> AnyElement {
    let dots = move |t: f32| {
        canvas(|_, _, _| (), move |b, _, window, _| {
            for i in 0..9 {
                let (col, row) = ((i % 3) as f32, (i / 3) as f32);
                let wave = ((t * std::f32::consts::TAU) - (col + row) * 0.9).sin() * 0.5 + 0.5;
                let size = 2.2 + wave * 1.4;
                let center = b.origin + point(px(3.0 + col * 5.0), px(3.0 + row * 5.0));
                let dot = Bounds::centered_at(center, gpui_kit::size(px(size), px(size)));
                window.paint_quad(fill(dot, Hsla { a: color.a * (0.22 + 0.78 * wave), ..color }).corner_radii(px(size / 2.0)));
            }
        })
        .size(px(16.0))
        .flex_none()
    };
    if cx.reduce_motion() {
        return dots(0.3).into_any_element();
    }
    div().size(px(16.0)).flex_none().with_animation(id, Animation::new(std::time::Duration::from_millis(1100)).repeat(), move |el, t| el.child(dots(t))).into_any_element()
}

/// Three blocks sliding around a square of four places: a task is running.
pub fn blocks(id: impl Into<ElementId>, color: Hsla, cx: &App) -> AnyElement {
    const PLACES: [(f32, f32); 4] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
    let frame = move |t: f32| {
        canvas(|_, _, _| (), move |b, _, window, _| {
            let step = (t * 4.0).min(3.999);
            // The free place walks backwards as each block moves forwards into it.
            let free = 3 - step as usize;
            let mover = (free + 3) % 4;
            let slide = (step.fract() * 1.5).min(1.0);
            let slide = slide * slide * (3.0 - 2.0 * slide);
            for (place, (x, y)) in PLACES.iter().enumerate().filter(|(place, _)| *place != free) {
                let (tx, ty) = PLACES[free];
                let (x, y, alpha) = if place == mover { (x + (tx - x) * slide, y + (ty - y) * slide, 1.0) } else { (*x, *y, 0.5) };
                let at = Bounds::new(b.origin + point(px(1.5 + x * 7.0), px(1.5 + y * 7.0)), gpui_kit::size(px(6.0), px(6.0)));
                window.paint_quad(fill(at, Hsla { a: color.a * alpha, ..color }).corner_radii(px(1.8)));
            }
        })
        .size(px(16.0))
        .flex_none()
    };
    if cx.reduce_motion() {
        return frame(0.0).into_any_element();
    }
    div().size(px(16.0)).flex_none().with_animation(id, Animation::new(std::time::Duration::from_millis(1700)).repeat(), move |el, t| el.child(frame(t))).into_any_element()
}

/// A field of blocks with waves rolling through it: a picture is being made.
pub fn waves(id: impl Into<ElementId>, side: f32, color: Hsla, cx: &App) -> AnyElement {
    const COUNT: usize = 12;
    let frame = move |t: f32| {
        canvas(|_, _, _| (), move |b, _, window, _| {
            use std::f32::consts::TAU;
            let pitch = side / COUNT as f32;
            for i in 0..COUNT * COUNT {
                let (x, y) = ((i % COUNT) as f32, (i / COUNT) as f32);
                // Whole turns per loop, so the last frame meets the first.
                let roll = (TAU * t * 2.0 - x * 0.42 - y * 0.62 + (y * 0.55 + TAU * t).sin() * 0.9).sin();
                let cross = (TAU * t + x * 0.5 - y * 0.27).sin();
                let level = ((roll * 0.68 + cross * 0.32) * 0.5 + 0.5).clamp(0.0, 1.0);
                let level = level * level * (3.0 - 2.0 * level);
                let size = pitch * (0.34 + 0.5 * level);
                let center = b.origin + point(px((x + 0.5) * pitch), px((y + 0.5) * pitch - level * 2.0));
                let tint = Hsla { h: (color.h + cross * 0.045).rem_euclid(1.0), a: color.a * (0.07 + 0.83 * level), ..color };
                window.paint_quad(fill(Bounds::centered_at(center, gpui_kit::size(px(size), px(size))), tint).corner_radii(px(size * 0.26)));
            }
        })
        .size(px(side))
        .flex_none()
    };
    if cx.reduce_motion() {
        return frame(0.1).into_any_element();
    }
    div().size(px(side)).flex_none().with_animation(id, Animation::new(std::time::Duration::from_millis(5200)).repeat(), move |el, t| el.child(frame(t))).into_any_element()
}
