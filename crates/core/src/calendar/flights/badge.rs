//! What stands for an airline beside its flight: a tile with its two characters in its colour, drawn by Ugot, or the small picture
//! from the user's own boarding pass. No logos come with Ugot and none are fetched: they are trademarks, and whoever is asked for one
//! would learn where the user flies.

use super::airports;
use base64::{prelude::BASE64_STANDARD, Engine};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{io::Cursor, sync::Arc};

/// Colours as 0xRRGGBB. The text always has a contrast of 4.5 or more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile { pub code: String, pub back: u32, pub text: u32 }
/// Of a flight number, or of what is typed of one so far.
pub fn tile(number: &str) -> Option<Tile> {
    let code = number.get(..2).filter(|c| c.bytes().all(|b| b.is_ascii_alphanumeric()) && c.bytes().any(|b| b.is_ascii_alphabetic()))?.to_ascii_uppercase();
    let back = airports::colour(&code).unwrap_or_else(|| quiet(&code));
    Some(Tile { text: if contrast(back, 0xffffff) >= 4.5 { 0xffffff } else { 0 }, back, code })
}
/// Where no colour is known: a muted one, always the same for the same airline.
fn quiet(code: &str) -> u32 {
    let hue = code.bytes().fold(0u32, |h, b| h * 47 + u32::from(b)) % 360;
    let (l, s) = (0.36f32, 0.28f32);
    [0u32, 8, 4].iter().fold(0, |c, n| { let k = ((n * 30 + hue) % 360) as f32 / 30.; c << 8 | ((l - s * l * (k - 3.).min(9. - k).clamp(-1., 1.)) * 255.).round() as u32 })
}
fn light(c: u32) -> f32 {
    let of = |shift: u32, part: f32| { let v = (c >> shift & 0xff) as f32 / 255.; part * if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
    of(16, 0.2126) + of(8, 0.7152) + of(0, 0.0722)
}
pub fn contrast(a: u32, b: u32) -> f32 { let (a, b) = (light(a), light(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) }

/// A small PNG that Ugot made from the picture on a boarding pass. Empty: there is none.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Logo(Arc<[u8]>);
impl std::fmt::Debug for Logo { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Logo({})", self.0.len()) } }
impl Serialize for Logo { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(&BASE64_STANDARD.encode(&self.0)) } }
impl<'de> Deserialize<'de> for Logo { fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { Ok(Self(BASE64_STANDARD.decode(String::deserialize(d)?).unwrap_or_default().into())) } }

/// The longer side of what is kept, and the shorter one of what is worth keeping.
const SIDE: usize = 64;
const LEAST: usize = 24;
/// Of a picture from outside, before anything of it is unpacked.
pub(super) const MOST: usize = 512 << 10;
const MOST_SIDE: u32 = 1024;
impl Logo {
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
    pub fn png(&self) -> &[u8] { &self.0 }
    /// None for what is no PNG, too large, broken, too wide for a tile, or hardly to be seen on a light or a dark window.
    pub(super) fn read(file: &[u8]) -> Option<Self> {
        if file.len() > MOST { return None }
        let mut d = png::Decoder::new_with_limits(Cursor::new(file), png::Limits { bytes: 8 << 20 });
        d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
        let (w, h) = d.read_header_info().ok()?.size();
        // Nearly square: the wide ones are the name of the airline, and nobody could read that in a tile.
        if w.max(h) > MOST_SIDE || w.max(h) * 4 > w.min(h) * 5 || (w.min(h) as usize) < LEAST { return None }
        let mut r = d.read_info().ok()?;
        let mut raw = vec![0; r.output_buffer_size()?];
        let info = r.next_frame(&mut raw).ok()?;
        let each = info.color_type.samples();
        if info.bit_depth != png::BitDepth::Eight || !matches!(each, 2 | 4) { return None }
        let (w, h) = (w as usize, h as usize);
        let at = |x: usize, y: usize| -> Option<[u32; 4]> {
            let p = raw.get(y * info.line_size + x * each..)?.get(..each)?;
            Some(if each == 2 { [p[0], p[0], p[0], p[1]] } else { [p[0], p[1], p[2], p[3]] }.map(u32::from))
        };
        let long = w.max(h).min(SIDE);
        let (nw, nh) = ((w * long / w.max(h)).max(1), (h * long / w.max(h)).max(1));
        let mut out = Vec::with_capacity(nw * nh * 4);
        for y in 0..nh { for x in 0..nw {
            // The mean of all that falls into it, where what is not seen has no colour.
            let (mut sum, mut n) = ([0u64; 4], 0u64);
            for sy in y * h / nh..((y + 1) * h).div_ceil(nh) { for sx in x * w / nw..((x + 1) * w).div_ceil(nw) {
                let p = at(sx, sy)?;
                for i in 0..3 { sum[i] += u64::from(p[i] * p[3]) }
                sum[3] += u64::from(p[3]); n += 1;
            } }
            out.extend((0..3).map(|i| (sum[i] / sum[3].max(1)) as u8));
            out.push((sum[3] / n.max(1)) as u8);
        } }
        if ![0xffffff, 0x15171b].into_iter().all(|on| seen(&out, on)) { return None }
        let mut png = vec![];
        let mut e = png::Encoder::new(&mut png, nw as u32, nh as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut e = e.write_header().ok()?;
        e.write_image_data(&out).ok()?;
        e.finish().ok()?;
        Some(Self(png.into()))
    }
}
/// Whether enough of it stands out from what is behind it, and it is more than one plain area.
fn seen(pixels: &[u8], on: u32) -> bool {
    let all: Vec<u32> = pixels.chunks_exact(4).map(|p| [16u32, 8, 0].iter().zip(p).fold(0, |c, (s, v)| { let a = u32::from(p[3]); c | ((u32::from(*v) * a + (on >> s & 0xff) * (255 - a)) / 255) << s })).collect();
    let mut kinds = std::collections::HashMap::new();
    for c in &all { *kinds.entry(c & 0xf0f0f0).or_insert(0usize) += 1 }
    let plain = kinds.into_values().max().unwrap_or(0);
    all.iter().filter(|c| contrast(**c, on) >= 1.5).count() * 20 >= all.len() && plain * 25 <= all.len() * 24
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    /// A made-up picture: `f` gives the colour at a place.
    pub fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba); e.set_depth(png::BitDepth::Eight);
        let data: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect();
        e.write_header().unwrap().write_image_data(&data).unwrap();
        out
    }
    pub fn mark(x: u32, y: u32) -> [u8; 4] { if (20..60).contains(&x) && (20..60).contains(&y) { [255, 255, 255, 255] } else { [0, 90, 170, 255] } }

    #[test]
    fn every_tile_can_be_read() {
        let one = |c: u8| if c < 26 { (b'A' + c) as char } else { (b'0' + c - 26) as char };
        for a in 0..36 { for b in 0..36 {
            let code = format!("{}{}", one(a), one(b));
            let Some(t) = tile(&code) else { assert!(a > 25 && b > 25); continue };
            assert!(contrast(t.back, t.text) >= 4.5, "{t:?}");
            assert_eq!(tile(&format!("{}77", code.to_lowercase())), Some(t));
        } }
        assert_eq!((tile("LH506").unwrap().back, tile("L"), tile("Zürich"), tile("")), (0x05164d, None, None, None));
        assert!(airports::colour("ZZ").is_none() && tile("ZZ1") != tile("QQ1"));
    }
    #[test]
    fn a_picture_is_made_small_once() {
        let l = Logo::read(&picture(87, 87, mark)).unwrap();
        let r = png::Decoder::new(Cursor::new(l.png())).read_info().unwrap();
        assert_eq!(r.info().size(), (64, 64));
        assert!(l.png().len() < 4000);
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Logo>(&json).unwrap(), l);
        assert!(serde_json::from_str::<Logo>("\"%%\"").unwrap().is_empty());
    }
    #[test]
    fn what_does_not_do_as_a_tile() {
        let clear = |c: [u8; 4]| move |x: u32, y: u32| if mark(x, y)[0] == 255 { c } else { [0, 0, 0, 0] };
        for (what, file) in [("wide", picture(320, 100, mark)), ("tiny", picture(16, 16, mark)), ("large", picture(1500, 1500, mark)), ("white on nothing", picture(80, 80, clear([255, 255, 255, 255]))), ("black on nothing", picture(80, 80, clear([0, 0, 0, 255]))),
            ("one colour", picture(80, 80, |_, _| [0, 90, 170, 255])), ("nothing", picture(80, 80, |_, _| [0; 4])), ("no picture", b"GIF89a".to_vec()), ("empty", vec![]), ("long", vec![0; MOST + 1])] { assert!(Logo::read(&file).is_none(), "{what}") }
        assert!(Logo::read(&picture(80, 80, clear([200, 30, 40, 255]))).is_some());
    }
    #[test]
    fn a_broken_picture_does_no_harm() {
        let good = picture(40, 40, mark);
        for i in 0..good.len() {
            let _ = Logo::read(&good[..i]);
            for x in [0, 1, 0x7f, 0xff] { let mut b = good.clone(); b[i] = x; let _ = Logo::read(&b); }
        }
        // It says that it is far larger than it is, with the sum that belongs to that.
        let mut big = good.clone();
        big[16..24].copy_from_slice(&[0, 0, 4, 0, 0, 0, 4, 0]);
        let mut crc = flate2::Crc::new(); crc.update(&big[12..29]);
        big[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        assert!(Logo::read(&big).is_none());
    }
}
