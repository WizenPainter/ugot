//! Turning mail into text that is safe to hand to a model: what a reader would
//! see, without the invisible text and characters used to smuggle instructions.

use ugot_core::{Address, Message};
use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node, Selector};

/// Parsing cost can grow faster than size, and the sender chooses the size.
const MAX_HTML: usize = 300_000;
const MAX_DEPTH: i32 = 1000;
const MAX_NODES: usize = 100_000;

/// Drops characters a reader cannot see: zero-width, bidirectional overrides,
/// Unicode tags and control characters. Joiners stay; scripts and emoji need them.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| match *c {
            '\n' | '\t' => true,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}' => false,
            '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}' => false,
            c => !c.is_control(),
        })
        .collect()
}

/// [`clean`], on one line, at most `max` characters.
pub fn line(s: &str, max: usize) -> String {
    let s = clean(s).split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s,
    }
}

/// The start of `s`, and how many characters were left out.
pub fn cut(s: &str, max: usize) -> (&str, usize) {
    match s.char_indices().nth(max) {
        Some((i, _)) => (&s[..i], s[i..].chars().count()),
        None => (s, 0),
    }
}

/// What the reader sees. The HTML part wins over the plain one, because that is
/// what the app shows and the two need not agree.
pub fn body_text(m: &Message) -> String {
    let html = html_to_text(&m.html);
    if html.is_empty() { tidy(&clean(&m.text)) } else { html }
}

pub fn address(a: &Address) -> String {
    let email = line(&a.email, 200);
    if a.name.is_empty() { email } else { format!("{} <{email}>", line(&a.name, 100)) }
}

pub fn addresses(list: &[Address]) -> String {
    let mut s = list.iter().take(20).map(address).collect::<Vec<_>>().join(", ");
    if list.len() > 20 { s += &format!(" and {} more", list.len() - 20); }
    s
}

/// Local time with its offset, such as `Tue 2026-12-22 14:03 -06:00`.
pub fn date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(|| "unknown".into(), |d| d.with_timezone(&chrono::Local).format("%a %Y-%m-%d %H:%M %:z").to_string())
}

/// No trailing spaces and no runs of blank lines.
fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for l in s.lines().map(str::trim) {
        if l.is_empty() { blank += 1; continue; }
        if !out.is_empty() { out.push_str(if blank > 0 { "\n\n" } else { "\n" }); }
        blank = 0;
        out.push_str(l);
    }
    out
}

/// What a CSS declaration block says about whether text shows.
#[derive(Default, Clone, Copy)]
struct Style { gone: Option<bool>, hidden: Option<bool>, tiny: Option<bool>, off_page: bool }

impl Style {
    fn parse(css: &str) -> Self {
        let mut s = Style::default();
        let (mut color, mut background) = (None, None);
        for d in css.split(';') {
            let Some((k, v)) = d.split_once(':') else { continue };
            let v = v.trim().to_ascii_lowercase();
            let v = v.trim_end_matches("!important").trim_end();
            let n = number(v);
            match k.trim().to_ascii_lowercase().as_str() {
                "display" => s.gone = Some(v == "none"),
                "visibility" => s.hidden = Some(v != "visible"),
                "font-size" => s.tiny = Some(n.is_some_and(|n| n <= 1.0 && !v.ends_with("em") || n <= 0.1)),
                "opacity" => s.off_page |= n.is_some_and(|n| n < 0.1),
                "max-height" | "max-width" => s.off_page |= n == Some(0.0),
                "text-indent" | "left" | "top" | "margin-left" | "margin-top" => s.off_page |= n.is_some_and(|n| n <= -500.0),
                "color" => color = Some(v.replace(' ', "")),
                "background" | "background-color" => background = Some(v.replace(' ', "")),
                _ => {}
            }
        }
        s.off_page |= color.as_deref() == Some("transparent") || color.is_some() && color == background;
        s
    }
    fn matters(&self) -> bool { self.gone.is_some() || self.hidden.is_some() || self.tiny.is_some() || self.off_page }
    fn then(self, o: Style) -> Style {
        Style { gone: o.gone.or(self.gone), hidden: o.hidden.or(self.hidden), tiny: o.tiny.or(self.tiny), off_page: self.off_page || o.off_page }
    }
}

fn number(v: &str) -> Option<f32> {
    let end = v.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(v.len());
    v[..end].parse().ok()
}

/// Rules with a plain selector (`.x`, `#x`, `td.x`), outside conditional blocks.
/// Those inside `@media (…)` only apply to some screens, so they prove nothing.
fn rules(css: &str) -> Vec<(Selector, Style)> {
    let mut css = css;
    let mut plain = String::new();
    while let Some((before, rest)) = css.split_once("/*") {
        plain += before;
        css = rest.split_once("*/").map_or("", |r| r.1);
    }
    plain += css;
    let mut out = vec![];
    let mut rest = plain.as_str();
    while let Some((prelude, after)) = rest.split_once('{') {
        let prelude = prelude.trim_start_matches(|c: char| c == '}' || c.is_whitespace()).trim();
        // "@import …;" and friends end at the semicolon; the selector follows.
        let prelude = prelude.rsplit(';').next().unwrap_or("").trim();
        if prelude.starts_with('@') {
            if prelude.starts_with("@media") && !prelude.contains('(') && !prelude.contains("print") { rest = after; continue; }
            let mut depth = 1;
            let end = after.find(|c| { depth += match c { '{' => 1, '}' => -1, _ => 0 }; depth == 0 });
            rest = end.map_or("", |i| &after[i + 1..]);
            continue;
        }
        let (body, next) = after.split_once('}').unwrap_or((after, ""));
        rest = next;
        let style = Style::parse(body);
        if !style.matters() { continue; }
        for sel in prelude.split(',').map(str::trim).filter(|s| s.len() <= 80 && !s.contains([' ', '>', '+', '~', ':'])) {
            if let Ok(sel) = Selector::parse(sel) { out.push((sel, style)); }
            if out.len() >= 300 { return out; }
        }
    }
    out
}

const SKIP: &[&str] = &["head", "script", "style", "title", "template", "noscript", "svg", "object", "iframe", "select", "textarea", "canvas", "audio", "video"];
const BLOCK: &[&str] = &["p", "div", "tr", "li", "ul", "ol", "table", "blockquote", "hr", "pre", "section", "article", "header", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "dt", "dd", "center"];
const PARAGRAPH: &[&str] = &["p", "ul", "ol", "table", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6"];

/// The visible text of an HTML mail. Text hidden by inline styles, simple style
/// sheet rules or the `hidden` attribute is dropped. This cannot catch every
/// trick (matching colours set in different places, say), so what comes out is
/// still untrusted.
pub fn html_to_text(html: &str) -> String {
    let html = sane_part(html);
    if html.trim().is_empty() { return String::new(); }
    let doc = Html::parse_document(html);
    let rules = rules(&style_sheets(&doc));

    let mut out = String::new();
    // (font-size is zero, visibility is hidden) for each open element; both inherit.
    let mut state = vec![(false, false)];
    let mut skip = 0usize;
    for edge in doc.tree.root().traverse().take(MAX_NODES) {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(e) => {
                    if skip > 0 { skip += 1; continue; }
                    let mut style = Style::default();
                    if let Some(el) = ElementRef::wrap(node) {
                        for (sel, s) in &rules { if sel.matches(&el) { style = style.then(*s); } }
                    }
                    if let Some(s) = e.attr("style") { style = style.then(Style::parse(s)); }
                    if SKIP.contains(&e.name()) || e.attr("hidden").is_some() || style.gone == Some(true) || style.off_page { skip = 1; continue; }
                    let (tiny, hidden) = *state.last().unwrap_or(&(false, false));
                    state.push((style.tiny.unwrap_or(tiny), style.hidden.unwrap_or(hidden)));
                    match e.name() {
                        "br" => out.push('\n'),
                        n if PARAGRAPH.contains(&n) => out.push_str("\n\n"),
                        n if BLOCK.contains(&n) && !out.ends_with('\n') => out.push('\n'),
                        _ => {}
                    }
                    if e.name() == "li" { out.push_str("- "); }
                }
                Node::Text(t) if skip == 0 && state.last() == Some(&(false, false)) => {
                    let pre = out.is_empty() || out.ends_with(char::is_whitespace);
                    let t = clean(&t.replace(['\n', '\r', '\t'], " "));
                    if t.starts_with(' ') && !pre { out.push(' '); }
                    out.push_str(&t.split_whitespace().collect::<Vec<_>>().join(" "));
                    if t.ends_with(' ') && !out.ends_with(char::is_whitespace) { out.push(' '); }
                }
                _ => {}
            },
            Edge::Close(node) => if let Node::Element(e) = node.value() {
                if skip > 0 { skip -= 1; continue; }
                let shown = state.pop() == Some((false, false));
                match e.name() {
                    // Long addresses are tracking links: noise, and worth nothing in an answer.
                    "a" if shown => if let Some(h) = e.attr("href").map(|h| line(h, 200)).filter(|h| h.len() <= 120 && h.starts_with("http") && !out.trim_end().ends_with(h.trim_end_matches('/'))) {
                        out.push_str(&format!(" ({h})"));
                    },
                    "td" | "th" => out.push(' '),
                    n if PARAGRAPH.contains(&n) => out.push_str("\n\n"),
                    n if BLOCK.contains(&n) && !out.ends_with('\n') => out.push('\n'),
                    _ => {}
                }
            },
        }
    }
    tidy(&out)
}

/// The parser's work grows with nesting times length, so stop where a mail
/// nests as no real one does. Tags that close by themselves do not nest.
fn sane_part(html: &str) -> &str {
    const FLAT: &[&str] = &["p", "li", "td", "th", "tr", "tbody", "br", "img", "hr", "meta", "link", "input", "col", "area", "base", "wbr", "source", "dt", "dd", "option"];
    let mut end = html.len().min(MAX_HTML);
    while !html.is_char_boundary(end) { end -= 1; }
    let html = &html[..end];
    let mut depth = 0i32;
    for (i, _) in html.match_indices('<') {
        let tag = &html[i + 1..];
        let name = |t: &str| t.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("").to_ascii_lowercase();
        match tag.strip_prefix('/') {
            Some(t) if !FLAT.contains(&&*name(t)) => depth = (depth - 1).max(0),
            None if tag.starts_with(|c: char| c.is_ascii_alphabetic()) && !FLAT.contains(&&*name(tag)) => depth += 1,
            _ => {}
        }
        if depth > MAX_DEPTH { return &html[..i]; }
    }
    html
}

fn style_sheets(doc: &Html) -> String {
    let Ok(sel) = Selector::parse("style") else { return String::new() };
    doc.select(&sel).flat_map(|s| s.text()).collect::<Vec<_>>().join("\n")
}
