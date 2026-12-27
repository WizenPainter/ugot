//! How Ugot looks: the palettes, the user's changes to them, light and dark,
//! and the size of everything. The palettes are Shuffle's, so both apps match.

use ugot_core::Store;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;

/// Ten colors the rest is made from, as 0xRRGGBB.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette { pub bg: u32, pub sidebar: u32, pub surface: u32, pub hover: u32, pub selected: u32, pub border: u32, pub strong: u32, pub text: u32, pub muted: u32, pub accent: u32 }

const fn p(c: [u32; 10]) -> Palette { Palette { bg: c[0], sidebar: c[1], surface: c[2], hover: c[3], selected: c[4], border: c[5], strong: c[6], text: c[7], muted: c[8], accent: c[9] } }
/// Every channel times `n` percent.
const fn scale(c: u32, n: u32) -> u32 {
    const fn one(x: u32, n: u32) -> u32 { let v = x * n / 100; if v > 255 { 255 } else { v } }
    one(c >> 16, n) << 16 | one(c >> 8 & 255, n) << 8 | one(c & 255, n)
}
const fn dark(bg: u32, text: u32, accent: u32) -> Palette {
    p([bg, scale(bg, 80), scale(bg, 150), scale(bg, 130), scale(bg, 190), scale(bg, 140), scale(bg, 200), text, scale(text, 70), accent])
}
const fn light(bg: u32, text: u32, accent: u32) -> Palette {
    p([bg, scale(bg, 95), scale(bg, 90), scale(bg, 93), scale(bg, 84), scale(bg, 88), scale(bg, 80), text, scale(text, 130), accent])
}

pub const PRESETS: &[(&str, Palette)] = &[
    // Ink and paper with one warm accent; the accent only ever means "unread",
    // "selected" or "the main thing to press".
    ("Ugot Light", p([0xFFFFFF, 0xF6F5F2, 0xF1F1EF, 0xF1F1EF, 0xE9E7E1, 0xE6E5E1, 0xD9D8D3, 0x1B1D21, 0x6D7178, 0xC8502B])),
    ("Ugot Dark", p([0x17181B, 0x121315, 0x1E2023, 0x222428, 0x26282D, 0x2A2C31, 0x36393F, 0xE7E8EA, 0x8F949C, 0xE8734C])),
    ("Shuffle Dark", p([0x1E1E22, 0x17171A, 0x2F2F3A, 0x2A2A30, 0x33334A, 0x303036, 0x3A3A44, 0xF0F0F4, 0x8A8A92, 0x7AA2F7])),
    ("Catppuccin Mocha", p([0x1E1E2E, 0x181825, 0x313244, 0x2A2B3C, 0x45475A, 0x313244, 0x45475A, 0xCDD6F4, 0xA6ADC8, 0x89B4FA])),
    ("Catppuccin Macchiato", p([0x24273A, 0x1E2030, 0x363A4F, 0x2E3148, 0x494D64, 0x363A4F, 0x494D64, 0xCAD3F5, 0xA5ADCB, 0x8AADF4])),
    ("Catppuccin Frappé", p([0x303446, 0x292C3C, 0x414559, 0x3A3E52, 0x51576D, 0x414559, 0x51576D, 0xC6D0F5, 0xA5ADCE, 0x8CAAEE])),
    ("Catppuccin Latte", p([0xEFF1F5, 0xE6E9EF, 0xCCD0DA, 0xDCE0E8, 0xBCC0CC, 0xCCD0DA, 0xBCC0CC, 0x4C4F69, 0x6C6F85, 0x1E66F5])),
    ("Finder Dark", p([0x1E1E1E, 0x262626, 0x323232, 0x2A2A2A, 0x3A3A3C, 0x333333, 0x454545, 0xDFDFDF, 0x9A9A9A, 0x3B9CF5])),
    ("Dracula", dark(0x282A36, 0xF8F8F2, 0xBD93F9)),
    ("Nord", dark(0x2E3440, 0xE5E9F0, 0x88C0D0)),
    ("Tokyo Night", dark(0x1A1B26, 0xC0CAF5, 0x7AA2F7)),
    ("Gruvbox Dark", dark(0x282828, 0xEBDBB2, 0xFE8019)),
    ("One Dark", dark(0x282C34, 0xABB2BF, 0x61AFEF)),
    ("Solarized Dark", dark(0x002B36, 0x93A1A1, 0x268BD2)),
    ("Monokai", dark(0x272822, 0xF8F8F2, 0xA6E22E)),
    ("Everforest", dark(0x2D353B, 0xD3C6AA, 0xA7C080)),
    ("Rosé Pine", dark(0x191724, 0xE0DEF4, 0xEB6F92)),
    ("Forest", dark(0x10211A, 0xD6F5E3, 0x4ADE80)),
    ("Crimson", dark(0x211315, 0xF8DCDC, 0xF87171)),
    ("Ocean", dark(0x0E1A26, 0xD6ECFF, 0x38BDF8)),
    ("Grape", dark(0x1A1326, 0xECE0F8, 0xC084FC)),
    ("Amber", dark(0x221A10, 0xF8ECD6, 0xFBBF24)),
    ("Rose", dark(0x241620, 0xF8DCEE, 0xF472B6)),
    ("Teal", dark(0x0E201E, 0xD6F5F0, 0x2DD4BF)),
    ("Sunset", dark(0x241712, 0xFAE5D8, 0xFB7185)),
    ("Finder Light", p([0xFFFFFF, 0xF0F0F0, 0xE8E8E8, 0xF2F2F2, 0xCCE2FC, 0xE2E2E2, 0xCACACA, 0x1D1D1F, 0x6E6E73, 0x1F8FF0])),
    ("Solarized Light", light(0xFDF6E3, 0x586E75, 0x268BD2)),
    ("GitHub Light", light(0xFFFFFF, 0x24292F, 0x0969DA)),
    ("Rosé Pine Dawn", light(0xFAF4ED, 0x575279, 0xD7827E)),
    ("Mint", light(0xF0FAF4, 0x14532D, 0x16A34A)),
    ("Sky", light(0xEFF6FF, 0x1E3A5F, 0x2563EB)),
    ("Lavender", light(0xF6F2FE, 0x4C3A66, 0x8B5CF6)),
];

/// The colors a user can change, each on top of the chosen palette.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part { Background, Text, Accent, Hover, Menu, MenuText }
impl Part { pub const ALL: [Part; 6] = [Part::Background, Part::Text, Part::Accent, Part::Hover, Part::Menu, Part::MenuText]; }

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Edits { background: Option<u32>, text: Option<u32>, accent: Option<u32>, hover: Option<u32>, menu: Option<u32>, menu_text: Option<u32> }
impl Edits {
    pub fn at(&mut self, part: Part) -> &mut Option<u32> {
        match part { Part::Background => &mut self.background, Part::Text => &mut self.text, Part::Accent => &mut self.accent, Part::Hover => &mut self.hover, Part::Menu => &mut self.menu, Part::MenuText => &mut self.menu_text }
    }
}

/// What the user chose. There is always one palette for light and one for dark.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Looks {
    pub light: String,
    pub dark: String,
    /// Changed colors, by palette, so going back to a palette brings them back.
    pub edits: BTreeMap<String, Edits>,
    /// Size of everything, in percent.
    pub size: u32,
    /// Always dark or always light; `None` follows macOS. Kept under its own key, which is older.
    #[serde(skip)]
    pub mode: Option<bool>,
}
impl Default for Looks {
    fn default() -> Self { Self { light: PRESETS[0].0.into(), dark: PRESETS[1].0.into(), edits: BTreeMap::new(), size: 100, mode: None } }
}

pub const SIZES: std::ops::RangeInclusive<u32> = 80..=130;

impl Looks {
    pub fn load(store: &Store) -> Self {
        let mut l: Self = store.setting("looks").ok().flatten().unwrap_or_default();
        // Our own two were called differently once.
        let now = |n: &str| n.replace("Courier ", "Ugot ");
        (l.light, l.dark) = (now(&l.light), now(&l.dark));
        l.edits = l.edits.into_iter().map(|(n, e)| (now(&n), e)).collect();
        l.size = l.size.clamp(*SIZES.start(), *SIZES.end());
        l.mode = match store.setting::<String>("theme").ok().flatten().as_deref() { Some("dark") => Some(true), Some("light") => Some(false), _ => None };
        l
    }
    fn save(&self, store: &Store) -> ugot_core::Result<()> {
        store.set_setting("looks", self)?;
        store.set_setting("theme", &match self.mode { Some(true) => "dark", Some(false) => "light", None => "system" })
    }
    /// The name of the palette for dark or light, if it still exists.
    pub fn name(&self, dark: bool) -> &'static str {
        let want = if dark { &self.dark } else { &self.light };
        PRESETS.iter().find(|(n, p)| n == want && is_dark(p.bg) == dark).map_or(PRESETS[dark as usize].0, |x| x.0)
    }
    /// Use a palette for the mode its background suits; without following macOS, right now.
    pub fn choose(&mut self, name: &str) {
        let Some((_, p)) = PRESETS.iter().find(|x| x.0 == name) else { return };
        let dark = is_dark(p.bg);
        *(if dark { &mut self.dark } else { &mut self.light }) = name.into();
        if self.mode.is_some() { self.mode = Some(dark) }
    }
    pub fn paint(&self, dark: bool) -> Paint {
        let name = self.name(dark);
        let p = PRESETS.iter().find(|x| x.0 == name).map_or(PRESETS[0].1, |x| x.1);
        Paint::new(p, self.edits.get(name).copied().unwrap_or_default())
    }
}

// ------------------------------------------------------------------ colors

fn channels(c: u32) -> [f32; 3] { [16, 8, 0].map(|s| (c >> s & 255) as f32) }
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    (0..3).fold(0, |o, i| o << 8 | (a[i] + (b[i] - a[i]) * t).round() as u32)
}
fn is_dark(c: u32) -> bool { let [r, g, b] = channels(c); 0.299 * r + 0.587 * g + 0.114 * b < 128. }
fn luminance(c: u32) -> f32 {
    let [r, g, b] = channels(c).map(|v| { let v = v / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
/// 1 for the same color, 21 for black on white.
fn contrast(a: u32, b: u32) -> f32 { let (a, b) = (luminance(a), luminance(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) }

/// `c`, moved toward black or white only as far as needed to be read on every one of `on`.
fn readable(c: u32, on: &[u32], least: f32) -> u32 {
    let worst = |c| on.iter().map(|b| contrast(c, *b)).fold(f32::MAX, f32::min);
    let end = if worst(0xFFFFFF) > worst(0) { 0xFFFFFF } else { 0 };
    (0..=20).map(|i| mix(c, end, i as f32 / 20.)).find(|c| worst(*c) >= least).unwrap_or(end)
}
/// Black or white for a label on `c`; white when both can be read.
fn label(c: u32) -> u32 { if contrast(0xFFFFFF, c) >= 4. || contrast(0xFFFFFF, c) > contrast(0x111111, c) { 0xFFFFFF } else { 0x111111 } }

/// How an event is drawn in the color of its calendar. Words can be read on all of it, also on what is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone { pub bar: Hsla, pub wash: Hsla, pub hover: Hsla, pub text: Hsla, pub small: Hsla, /// Not answered yet.
    pub open: Hsla, pub old: Hsla, pub old_text: Hsla, /// Chosen or held, with white on it.
    pub full: Hsla }
pub fn tone(c: u32, cx: &App) -> Tone {
    let [wash, hover, open, old, text, small, old_text, full] = shades(c, &looks(cx).paint(dark_now(cx))).map(|c| Hsla::from(rgb(c)));
    Tone { bar: rgb(c).into(), wash, hover, text, small, open, old, old_text, full }
}
fn shades(c: u32, p: &Paint) -> [u32; 8] {
    let [wash, hover, open, old] = [0.17, 0.26, 0.08, 0.09].map(|t| mix(p.bg, c, t));
    let on = [wash, hover, open];
    [wash, hover, open, old, readable(p.text, &on, 4.5), readable(mix(p.text, wash, 0.3), &on, 4.5), readable(mix(p.text, old, 0.4), &[old, wash], 4.5), readable(c, &[0xFFFFFF], 4.5)]
}

/// Every color that is drawn, made readable.
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub struct Paint {
    pub bg: u32, pub sidebar: u32, pub surface: u32, pub hover: u32, pub selected: u32, pub border: u32, pub strong: u32,
    pub text: u32, pub muted: u32, pub accent: u32, pub on_accent: u32, pub link: u32, pub danger: u32, pub on_danger: u32,
    pub menu: u32, pub menu_text: u32,
}

impl Paint {
    fn new(mut p: Palette, e: Edits) -> Self {
        // The other shades belong to the background, so they move with it.
        if let Some(bg) = e.background { p = if is_dark(bg) { dark(bg, p.text, p.accent) } else { light(bg, p.text, p.accent) }; }
        let text = e.text.unwrap_or(p.text);
        if e.text.is_some() || e.background.is_some() { p.muted = mix(text, p.bg, 0.35) }
        p.hover = e.hover.unwrap_or(p.hover);
        let accent = e.accent.unwrap_or(p.accent);
        let on = [p.bg, p.sidebar, p.surface, p.hover, p.selected];
        let danger = readable(if is_dark(p.bg) { 0xF2716B } else { 0xC42B1C }, &on[..2], 4.5);
        let menu = e.menu.unwrap_or(if is_dark(p.bg) { p.surface } else { p.bg });
        Self {
            text: readable(text, &on, 4.5), muted: readable(readable(p.muted, &on[..4], 4.5), &on, 3.5), accent, on_accent: label(accent), link: readable(accent, &on[..2], 4.5),
            danger, on_danger: label(danger), menu, menu_text: readable(e.menu_text.unwrap_or(text), &[menu], 4.5),
            bg: p.bg, sidebar: p.sidebar, surface: p.surface, hover: p.hover, selected: p.selected, border: p.border, strong: p.strong,
        }
    }
    pub fn part(&self, part: Part) -> u32 {
        match part { Part::Background => self.bg, Part::Text => self.text, Part::Accent => self.accent, Part::Hover => self.hover, Part::Menu => self.menu, Part::MenuText => self.menu_text }
    }
}

// ---------------------------------------------------------------- applying

struct Current { looks: Looks, store: Store }
impl Global for Current {}

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.) };
    static ROOM: Cell<f32> = const { Cell::new(1.) };
    static STAMP: Cell<u64> = const { Cell::new(0) };
}

/// Pixels at the size the user chose. The views import this over the kit's own `px`.
pub fn px(v: f32) -> Pixels { gpui_kit::px(v * SCALE.get()) }
/// The width of a column: it grows with the size only while the window leaves the message enough room.
pub fn column(v: f32) -> Pixels { gpui_kit::px(v * SCALE.get().min(ROOM.get())) }
pub fn fit(window: &Window) { ROOM.set((f32::from(window.viewport_size().width) / 1100.).max(1.)) }
pub fn zoom() -> f32 { SCALE.get() }
/// Changes with any color, so what was drawn with the old ones can be told apart.
pub fn stamp() -> u64 { STAMP.get() }

pub fn start(store: Store, cx: &mut App) {
    cx.set_global(Current { looks: Looks::load(&store), store });
    apply(cx);
}
pub fn looks(cx: &App) -> Looks { cx.try_global::<Current>().map(|c| c.looks.clone()).unwrap_or_default() }
/// Which of the two palettes is on now.
pub fn dark_now(cx: &App) -> bool { looks(cx).mode.unwrap_or_else(|| ThemeMode::from(cx.window_appearance()).is_dark()) }

/// Change how things look, now and for the next launch.
pub fn change(cx: &mut App, edit: impl FnOnce(&mut Looks)) {
    if !cx.has_global::<Current>() { return }
    let c = cx.global_mut::<Current>();
    edit(&mut c.looks);
    c.looks.size = c.looks.size.clamp(*SIZES.start(), *SIZES.end());
    if let Err(e) = c.looks.save(&c.store) { log::warn!("appearance not saved: {e}") }
    apply(cx);
}

/// Try a look on without keeping it.
pub fn preview(cx: &mut App, looks: Looks) {
    if !cx.has_global::<Current>() { return }
    cx.global_mut::<Current>().looks = looks;
    apply(cx);
}

pub fn apply(cx: &mut App) {
    let l = looks(cx);
    let paint = l.paint(dark_now(cx));
    SCALE.set(l.size as f32 / 100.);
    STAMP.set({ use std::hash::{Hash, Hasher}; let mut h = std::hash::DefaultHasher::new(); (paint, l.size).hash(&mut h); h.finish() });
    // The kit draws on its own dark or light base, whatever the slot is called.
    Theme::change(if is_dark(paint.bg) { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |t| {
        let h = |c: u32| -> Hsla { rgb(c).into() };
        // Pressed and hovered buttons move away from their label, never toward it.
        let press = |c: u32, on: u32, by: f32| h(mix(c, if on == 0xFFFFFF { 0 } else { 0xFFFFFF }, by));
        let (bg, text, muted, border, selected, hover) = (h(paint.bg), h(paint.text), h(paint.muted), h(paint.border), h(paint.selected), h(paint.hover));
        let c = &mut t.colors;
        (c.background, c.foreground, c.muted, c.muted_foreground, c.border, c.input) = (bg, text, hover, muted, border, h(paint.strong));
        (c.sidebar, c.sidebar_foreground, c.sidebar_border, c.sidebar_accent, c.sidebar_accent_foreground) = (h(paint.sidebar), text, border, selected, text);
        (c.accent, c.accent_foreground) = (selected, text);
        (c.primary, c.primary_foreground) = (h(paint.accent), h(paint.on_accent));
        (c.primary_hover, c.primary_active) = (press(paint.accent, paint.on_accent, 0.1), press(paint.accent, paint.on_accent, 0.2));
        (c.button_primary, c.button_primary_hover, c.button_primary_active, c.button_primary_foreground) = (c.primary, c.primary_hover, c.primary_active, c.primary_foreground);
        (c.sidebar_primary, c.sidebar_primary_foreground) = (c.primary, c.primary_foreground);
        (c.danger, c.danger_foreground) = (h(paint.danger), h(paint.on_danger));
        (c.danger_hover, c.danger_active) = (press(paint.danger, paint.on_danger, 0.1), press(paint.danger, paint.on_danger, 0.2));
        (c.ring, c.caret, c.progress_bar, c.slider_bar) = (c.primary, c.primary, c.primary, c.primary);
        (c.link, c.link_hover, c.link_active) = (h(paint.link), h(paint.link), h(paint.link));
        c.selection = c.primary.opacity(0.3);
        (c.button, c.button_hover, c.button_active, c.button_foreground) = (bg, hover, selected, text);
        (c.secondary, c.secondary_hover, c.secondary_active, c.secondary_foreground) = (h(paint.surface), hover, selected, text);
        (c.button_secondary, c.button_secondary_hover, c.button_secondary_active, c.button_secondary_foreground) = (c.secondary, c.secondary_hover, c.secondary_active, text);
        (c.popover, c.popover_foreground) = (h(paint.menu), h(paint.menu_text));
        (c.list, c.list_hover, c.list_active, c.list_active_border, c.list_even, c.list_head) = (bg, hover, selected, c.primary, bg, bg);
        (c.tab, c.tab_bar, c.tab_active, c.tab_foreground, c.tab_active_foreground, c.tab_bar_segmented) = (bg, bg, bg, muted, text, hover);
        (c.title_bar, c.title_bar_border, c.group_box, c.group_box_foreground, c.window_border) = (bg, border, hover, text, border);
        (c.switch, c.skeleton) = (h(paint.strong), hover);
        (c.scrollbar_thumb, c.scrollbar_thumb_hover) = (text.opacity(0.25), text.opacity(0.4));
        t.radius = gpui_kit::px(7.);
        t.radius_lg = gpui_kit::px(10.);
        // The kit's own controls are measured from this.
        t.font_size = px(16.);
        t.mono_font_size = px(13.);
    });
}

pub fn css(c: Hsla) -> String {
    let r = Rgba::from(c);
    format!("rgba({},{},{},{:.3})", (r.r * 255.).round(), (r.g * 255.).round(), (r.b * 255.).round(), r.a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn check(name: &str, p: &Paint) {
        let least = |what: &str, a: u32, b: u32, n: f32| assert!(contrast(a, b) >= n, "{name}: {what} {a:06x} on {b:06x} is {:.2}", contrast(a, b));
        for on in [p.bg, p.sidebar, p.surface, p.hover, p.selected] { least("text", p.text, on, 4.5) }
        for on in [p.bg, p.sidebar, p.surface, p.hover] { least("small text", p.muted, on, 4.5) }
        least("small text in the selected row", p.muted, p.selected, 3.5);
        // A row that is part of a selection has some accent over the background.
        least("text in a marked row", p.text, mix(p.bg, p.accent, 0.12), 4.5);
        least("button", p.on_accent, p.accent, 4.);
        for on in [p.bg, p.sidebar] { least("link", p.link, on, 4.5); least("error", p.danger, on, 4.5) }
        least("error message", p.on_danger, p.danger, 4.);
        least("menu", p.menu_text, p.menu, 4.5);
        // The message at the bottom is drawn the other way round.
        least("toast", p.bg, p.text, 4.5);
    }

    #[test]
    fn every_palette_can_be_read() {
        for (name, p) in PRESETS { check(name, &Paint::new(*p, Edits::default())) }
    }
    #[test]
    fn events_can_be_read_in_every_color() {
        for (name, p) in PRESETS {
            let p = Paint::new(*p, Edits::default());
            let mut least = f32::MAX;
            for c in [0x4A90E2, 0x34A877, 0xE2694A, 0x9B6BDF, 0xD99A2B, 0xD8568F, 0x3AA6B9, 0x7A8794, 0xFFFF00, 0x000000, 0xFFFFFF, 0x3B82F6] {
                let [wash, hover, open, old, text, small, old_text, full] = shades(c, &p);
                for (what, a, b) in [("title", text, wash), ("title", text, hover), ("time", small, wash), ("time", small, hover), ("time", small, open), ("over", old_text, old), ("over", old_text, wash), ("chosen", 0xFFFFFF, full)] {
                    assert!(contrast(a, b) >= 4.5, "{name} {c:06x}: {what} is {:.2}", contrast(a, b));
                    least = least.min(contrast(a, b));
                }
            }
            println!("{name}: {least:.2}");
        }
    }
    #[test]
    fn changed_colors_can_still_be_read() {
        for bg in [0x000000, 0xFFFFFF, 0x102040, 0xFFE0A0] {
            for text in [bg, 0xFF0000, 0x808080] {
                for (name, p) in PRESETS {
                    let e = Edits { background: Some(bg), text: Some(text), accent: Some(0xFFFF00), menu: Some(text), menu_text: Some(text), ..Default::default() };
                    let p = Paint::new(*p, e);
                    for on in [p.bg, p.sidebar, p.selected] { assert!(contrast(p.text, on) >= 4.5, "{name} {bg:06x} {text:06x}") }
                    assert!(contrast(p.menu_text, p.menu) >= 4.5, "{name} menu {text:06x}");
                }
            }
        }
    }
    #[test]
    fn choices_from_before_the_new_name_are_kept() {
        let s = Store::open_in_memory().unwrap();
        s.set_setting("looks", &serde_json::json!({ "light": "Courier Light", "dark": "Nord", "edits": { "Courier Light": { "accent": 1 } } })).unwrap();
        let l = Looks::load(&s);
        assert_eq!((l.light.as_str(), l.dark.as_str(), l.edits.keys().map(|k| k.as_str()).collect::<Vec<_>>()), ("Ugot Light", "Nord", vec!["Ugot Light"]));
    }
    #[test]
    fn choices_are_kept_and_damage_is_ignored() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(Looks::load(&s), Looks::default());
        let mut l = Looks::default();
        l.choose("Nord");
        assert_eq!((l.name(true), l.name(false), l.mode), ("Nord", "Ugot Light", None));
        l.mode = Some(true);
        l.choose("Mint");
        assert_eq!((l.name(false), l.mode), ("Mint", Some(false)));
        *l.edits.entry("Mint".into()).or_default().at(Part::Accent) = Some(0x123456);
        l.save(&s).unwrap();
        assert_eq!(Looks::load(&s), l);
        assert_eq!(l.paint(false).accent, 0x123456);
        assert_ne!(l.paint(true).accent, 0x123456, "only the palette it was changed in");
        s.set_setting("looks", &serde_json::json!({ "dark": "Mint", "light": "Gone", "size": 900 })).unwrap();
        let l = Looks::load(&s);
        assert_eq!((l.name(true), l.name(false), l.size), ("Ugot Dark", "Ugot Light", 130));
        s.set_setting("looks", &"nonsense").unwrap();
        assert_eq!(Looks::load(&s).size, 100);
    }
}
