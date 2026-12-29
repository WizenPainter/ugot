//! Colors by numbers, 0xRRGGBB: mixed, and made readable. The same on every device.

use crate::lang::mark;

/// Those to choose from for a calendar.
pub const COLORS: [(&str, u32); 8] = [(mark("Blue"), 0x4A90E2), (mark("Green"), 0x34A877), (mark("Red"), 0xE2694A), (mark("Purple"), 0x9B6BDF), (mark("Yellow"), 0xD99A2B), (mark("Pink"), 0xD8568F), (mark("Turquoise"), 0x3AA6B9), (mark("Grey"), 0x7A8794)];

/// Those of one event at Google, which keeps a number from 1 to 11 for them.
pub const GOOGLE: [(&str, u32); 11] = [(mark("Lavender||a color"), 0x7986CB), (mark("Sage||a color"), 0x33B679), (mark("Grape||a color"), 0x8E24AA), (mark("Flamingo||a color"), 0xE67C73), (mark("Banana||a color"), 0xF6BF26), (mark("Tangerine||a color"), 0xF4511E),
    (mark("Peacock||a color"), 0x039BE5), (mark("Graphite||a color"), 0x616161), (mark("Blueberry||a color"), 0x3F51B5), (mark("Basil||a color"), 0x0B8043), (mark("Tomato||a color"), 0xD50000)];
/// The one that looks most like it.
pub fn nearest(all: &[(&str, u32)], c: u32) -> usize {
    let far = |o: u32| { let (a, b) = (channels(o), channels(c)); (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() };
    (0..all.len()).min_by(|a, b| far(all[*a].1).total_cmp(&far(all[*b].1))).unwrap_or(0)
}
/// Calendar files name colors as web pages do (RFC 7986). What each of [`COLORS`] is there, first the name that is written.
const NAMES: [&[&str]; 8] = [&["dodgerblue", "blue", "royalblue", "navy", "steelblue", "cornflowerblue"], &["mediumseagreen", "green", "seagreen", "limegreen", "lime", "forestgreen"], &["tomato", "red", "crimson", "orangered", "firebrick", "darkred"],
    &["mediumpurple", "purple", "indigo", "blueviolet", "darkorchid"], &["goldenrod", "yellow", "gold", "orange", "darkorange"], &["palevioletred", "pink", "hotpink", "deeppink", "magenta", "fuchsia"], &["darkturquoise", "turquoise", "teal", "cyan", "aqua"], &["slategray", "gray", "grey", "silver", "black"]];
pub fn name(c: u32) -> &'static str { NAMES[nearest(&COLORS, c)][0] }
pub fn by_name(name: &str) -> Option<u32> { let n = name.trim().to_ascii_lowercase(); NAMES.iter().position(|all| all.contains(&n.as_str())).map(|i| COLORS[i].1) }

pub fn channels(c: u32) -> [f32; 3] { [16, 8, 0].map(|s| (c >> s & 255) as f32) }
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    (0..3).fold(0, |o, i| o << 8 | (a[i] + (b[i] - a[i]) * t).round() as u32)
}
pub fn is_dark(c: u32) -> bool { let [r, g, b] = channels(c); 0.299 * r + 0.587 * g + 0.114 * b < 128. }
pub fn luminance(c: u32) -> f32 {
    let [r, g, b] = channels(c).map(|v| { let v = v / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
/// 1 for the same color, 21 for black on white.
pub fn contrast(a: u32, b: u32) -> f32 { let (a, b) = (luminance(a), luminance(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) }

/// `c`, moved toward black or white only as far as needed to be read on every one of `on`.
pub fn readable(c: u32, on: &[u32], least: f32) -> u32 {
    let worst = |c| on.iter().map(|b| contrast(c, *b)).fold(f32::MAX, f32::min);
    let end = if worst(0xFFFFFF) > worst(0) { 0xFFFFFF } else { 0 };
    (0..=20).map(|i| mix(c, end, i as f32 / 20.)).find(|c| worst(*c) >= least).unwrap_or(end)
}

/// How an event is drawn in the color of its calendar on this ground: the wash, under the pointer, not answered yet, over; then the
/// words, the small ones and those of what is over; and the full color with white on it. Words can be read on all of it.
pub fn event_shades(c: u32, bg: u32, ink: u32) -> [u32; 8] {
    let [wash, hover, open, old] = [0.17, 0.26, 0.08, 0.09].map(|t| mix(bg, c, t));
    let on = [wash, hover, open];
    [wash, hover, open, old, readable(ink, &on, 4.5), readable(mix(ink, wash, 0.3), &on, 4.5), readable(mix(ink, old, 0.4), &[old, wash], 4.5), readable(c, &[0xFFFFFF], 4.5)]
}
