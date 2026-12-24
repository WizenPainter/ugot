//! The page that shows mail where the window library cannot hold a web view. A web engine draws it out of sight; the
//! window shows its pictures and passes the mouse on. This is what the two say to each other, and our own script.
//!
//! On Windows the engine is WebView2 on a thread of its own, on Linux WebKitGTK in the program `ugot-page`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Runs once in every page, as the app and never as the mail.
pub const SCRIPT: &str = include_str!("page.js");
/// How wide a page is that goes on paper.
pub const PAPER: (u32, u32) = (720, 960);
/// Images and frames of a page for paper get this long to appear, in milliseconds.
pub const SETTLE: u64 = 1200;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Mouse { Move, Down, Up, Leave }
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Pointer { #[default] Arrow, Hand, Text }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Ask {
    Load(String),
    /// In real pixels, and how many of them make one of the window's.
    Size { w: u32, h: u32, scale: f64 },
    /// 1 is normal.
    Zoom(f64),
    Background([u8; 3]),
    /// In real pixels from the top left.
    Mouse { kind: Mouse, x: f64, y: f64, down: bool, clicks: u32 },
    /// How far to go, in real pixels: down and right are positive.
    Wheel { x: f64, y: f64, dx: f64, dy: f64 },
    /// Our own script. What it ends with comes back.
    Run { id: u32, js: String },
    /// Shows the print dialog, or without it writes a PDF file.
    Paper { html: String, to: Option<PathBuf> },
    /// The last picture was taken over, so the next may come.
    Seen,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Told {
    /// A new picture, four bytes for each pixel: blue, green, red and one that says nothing.
    Picture { w: u32, h: u32 },
    Loaded,
    Answer { id: u32, text: String },
    /// A link was clicked, and not followed. `ours` is one of the page around the mail.
    Link { url: String, ours: bool },
    /// The link under the mouse.
    Over(Option<String>),
    Pointer(Pointer),
    /// Done, or what went wrong.
    Paper(Option<String>),
    /// The engine is gone, and why.
    Gone(String),
}

/// One line each. JSON has no line breaks of its own.
pub fn line<T: Serialize>(t: &T) -> String { serde_json::to_string(t).unwrap_or_default() + "\n" }

/// Whether this page may load pictures from the internet: its own policy says so, at the very beginning.
pub fn wants_images(html: &str) -> bool { html.get(..html.floor_char_boundary(600)).is_some_and(|h| h.contains("img-src data: https: http:")) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_message_is_one_line() {
        let a = Ask::Load("<p>one\ntwo\u{2028}\"é\"</p>".into());
        let l = line(&a);
        assert_eq!((l.matches('\n').count(), serde_json::from_str::<Ask>(&l).unwrap()), (1, a));
    }
    #[test]
    fn only_the_policy_of_the_page_allows_pictures() {
        assert!(wants_images("<meta content=\"img-src data: https: http:;\">"));
        assert!(!wants_images(&format!("<meta content=\"img-src data:;\">{}img-src data: https: http:", "é".repeat(400))));
    }
}
