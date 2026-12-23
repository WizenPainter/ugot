//! The light marks of the composer: `**bold**`, `_italic_`, `[text](https://…)`,
//! and lines that start with `- `, `1. ` or `> `. The text stays readable as it
//! is, so it is also the plain part of the message. The HTML is made here from
//! nothing but escaped text, so nothing pasted or written by a model gets in.

use crate::escape_html;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Look { Bold, Italic, Link, Quote, /// The signs themselves.
    Mark }

enum Node { Text(Range<usize>), Mark(Range<usize>), Bold(Vec<Node>), Italic(Vec<Node>), Link(Vec<Node>, Range<usize>) }

fn is_url(s: &str) -> bool { ["https://", "http://", "mailto:"].iter().any(|p| s.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)) && s.len() > p.len()) }

/// The marks within `t[r]`, which is one line. `bold` and `italic`: already inside of one, so nothing nests deeply.
fn inline(t: &str, r: Range<usize>, bold: bool, italic: bool) -> Vec<Node> {
    let (mut out, mut i, mut plain) = (vec![], r.start, r.start);
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    // Once nothing closes, nothing further on does.
    let (mut bold, mut italic) = (bold, italic);
    while i < r.end {
        let s = &t[i..r.end];
        let found = if s.starts_with("http://") || s.starts_with("https://") {
            let url = s.split(char::is_whitespace).next().unwrap_or(s);
            // Inside a mark the closing sign is not part of the address.
            let url = url.split("**").next().unwrap_or(url).trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\'', '!', '?']);
            is_url(url).then(|| (vec![Node::Link(vec![Node::Text(i..i + url.len())], i..i + url.len())], url.len()))
        } else if s.starts_with("**") && !bold {
            let inner = &s[2..];
            let end = inner.match_indices("**").map(|m| m.0).find(|e| *e > 0 && !inner[..*e].ends_with(char::is_whitespace));
            if end.is_none() { bold = true }
            end.filter(|_| !inner.starts_with(char::is_whitespace)).map(|e| (vec![Node::Mark(i..i + 2), Node::Bold(inline(t, i + 2..i + 2 + e, true, italic)), Node::Mark(i + 2 + e..i + 4 + e)], e + 4))
        } else if s.starts_with('_') && !italic && !word(t[r.start..i].chars().next_back()) {
            let inner = &s[1..];
            let end = inner.match_indices('_').map(|m| m.0).find(|e| *e > 0 && !inner[..*e].ends_with(char::is_whitespace) && !word(inner[e + 1..].chars().next()));
            if end.is_none() { italic = true }
            end.filter(|_| !inner.starts_with(|c: char| c.is_whitespace() || c == '_')).map(|e| (vec![Node::Mark(i..i + 1), Node::Italic(inline(t, i + 1..i + 1 + e, bold, true)), Node::Mark(i + 1 + e..i + 2 + e)], e + 2))
        } else if s.starts_with('[') {
            s.find("](").filter(|e| *e > 1 && !s[1..*e].contains('[')).and_then(|e| {
                let n = s[e + 2..].find(')')?;
                let url = &s[e + 2..e + 2 + n];
                (is_url(url) && !url.contains(char::is_whitespace)).then(|| (vec![Node::Mark(i..i + 1), Node::Link(vec![Node::Text(i + 1..i + e)], i + e + 2..i + e + 2 + n), Node::Mark(i + e..i + e + 3 + n)], e + 3 + n))
            })
        } else { None };
        match found {
            Some((nodes, len)) => { if plain < i { out.push(Node::Text(plain..i)) } out.extend(nodes); i += len; plain = i }
            None => i += s.chars().next().map_or(1, char::len_utf8),
        }
    }
    if plain < r.end { out.push(Node::Text(plain..r.end)) }
    out
}

fn lines(t: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut at = 0;
    t.split('\n').map(move |l| { let r = at..at + l.strip_suffix('\r').unwrap_or(l).len(); at += l.len() + 1; r })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Line { Text, Bullet, Number(u32), Quote }
/// What kind of line it is and how long its sign is.
pub fn line(l: &str) -> (Line, usize) {
    if l.starts_with("- ") { return (Line::Bullet, 2) }
    if l.starts_with("> ") { return (Line::Quote, 2) }
    if l == ">" { return (Line::Quote, 1) }
    let n = l.bytes().take_while(u8::is_ascii_digit).count();
    match l[..n].parse() { Ok(v) if n <= 3 && l[n..].starts_with(". ") => (Line::Number(v), n + 2), _ => (Line::Text, 0) }
}

/// Where the text looks different, for showing it while it is written.
pub fn looks(t: &str) -> Vec<(Range<usize>, Look)> {
    fn walk(nodes: &[Node], out: &mut Vec<(Range<usize>, Look)>) -> Option<Range<usize>> {
        let mut all: Option<Range<usize>> = None;
        for n in nodes {
            let r = match n {
                Node::Text(r) => Some(r.clone()),
                Node::Mark(r) => { out.push((r.clone(), Look::Mark)); Some(r.clone()) }
                Node::Bold(v) => { let r = walk(v, out); out.extend(r.clone().map(|r| (r, Look::Bold))); r }
                Node::Italic(v) => { let r = walk(v, out); out.extend(r.clone().map(|r| (r, Look::Italic))); r }
                Node::Link(v, _) => { let r = walk(v, out); out.extend(r.clone().map(|r| (r, Look::Link))); r }
            };
            all = match (all, r) { (Some(a), Some(b)) => Some(a.start.min(b.start)..a.end.max(b.end)), (a, b) => a.or(b) };
        }
        all
    }
    let mut out = vec![];
    for r in lines(t) {
        let (kind, n) = line(&t[r.clone()]);
        if n > 0 { out.push((r.start..r.start + n, Look::Mark)) }
        if kind == Line::Quote && r.len() > n { out.push((r.start + n..r.end, Look::Quote)) }
        walk(&inline(t, r.start + n..r.end, false, false), &mut out);
    }
    out
}

pub fn html(t: &str) -> String {
    fn put(t: &str, nodes: &[Node], o: &mut String) {
        for n in nodes {
            match n {
                Node::Text(r) => o.push_str(&escape_html(&t[r.clone()])),
                Node::Mark(_) => {}
                Node::Bold(v) => { o.push_str("<b>"); put(t, v, o); o.push_str("</b>") }
                Node::Italic(v) => { o.push_str("<i>"); put(t, v, o); o.push_str("</i>") }
                Node::Link(v, url) => { *o += &format!("<a href=\"{}\">", escape_html(&t[url.clone()])); put(t, v, o); o.push_str("</a>") }
            }
        }
    }
    let all: Vec<(Range<usize>, Line, usize)> = lines(t).map(|r| { let (k, n) = line(&t[r.clone()]); (r, k, n) }).collect();
    let same = |a: Line, b: Line| matches!((a, b), (Line::Text, Line::Text) | (Line::Bullet, Line::Bullet) | (Line::Number(_), Line::Number(_)) | (Line::Quote, Line::Quote));
    let (mut o, mut i) = (String::new(), 0);
    while i < all.len() {
        let mut j = i + 1;
        while j < all.len() && same(all[i].1, all[j].1) { j += 1 }
        // A single "- Ana" is a signature more often than a list.
        let kind = if j - i < 2 && matches!(all[i].1, Line::Bullet | Line::Number(_)) { Line::Text } else { all[i].1 };
        let (open, close, before, after) = match kind {
            Line::Text => ("<div>".into(), "</div>", "", "<br>"),
            Line::Bullet => ("<ul>".into(), "</ul>", "<li>", "</li>"),
            Line::Number(n) => (format!("<ol start=\"{n}\">"), "</ol>", "<li>", "</li>"),
            Line::Quote => ("<blockquote style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex\">".into(), "</blockquote>", "", "<br>"),
        };
        o.push_str(&open);
        for (at, (r, _, n)) in all[i..j].iter().enumerate() {
            o.push_str(before);
            put(t, &inline(t, r.start + if kind == Line::Text { 0 } else { *n }..r.end, false, false), &mut o);
            if after != "<br>" || at + 1 < j - i { o.push_str(after) }
        }
        // An empty last line would take no height.
        if kind == Line::Text && all[j - 1].0.is_empty() { o.push_str("<br>") }
        o.push_str(close);
        i = j;
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marks_become_html() {
        assert_eq!(html("Hi **Ana**, _really_ **now _or_ never**"), "<div>Hi <b>Ana</b>, <i>really</i> <b>now <i>or</i> never</b></div>");
        assert_eq!(html("a\n\n- one\n- **two**\n1. x\n2. y\n> said\nbye"), "<div>a<br><br></div><ul><li>one</li><li><b>two</b></li></ul><ol start=\"1\"><li>x</li><li>y</li></ol><blockquote style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex\">said</blockquote><div>bye</div>");
        assert_eq!(html("see [the plan](https://x.io/a?b=1&c=2) or https://y.io/_a_/b."), "<div>see <a href=\"https://x.io/a?b=1&amp;c=2\">the plan</a> or <a href=\"https://y.io/_a_/b\">https://y.io/_a_/b</a>.</div>");
        assert_eq!(html("- Ana"), "<div>- Ana</div>");
    }
    #[test]
    fn ordinary_text_stays_as_it_is() {
        for t in ["2 ** 3 ** 4", "snake_case_name and _x", "**", "a ** b", "[1] (see below)", "5*3*2", "__init__", "[x](javascript:alert)", "2026. A year", "é_ü_ñ"] { assert_eq!(html(t), format!("<div>{}</div>", escape_html(t)), "{t}"); }
        assert_eq!(html("<img src=x onerror=a> **<b>** [\"><i>](https://x.io/\"><script>)"), "<div>&lt;img src=x onerror=a&gt; <b>&lt;b&gt;</b> <a href=\"https://x.io/&quot;&gt;&lt;script&gt;\">&quot;&gt;&lt;i&gt;</a></div>");
    }
    #[test]
    fn looks_stay_on_characters_and_time() {
        let t = "é **ñ _ü_** https://x.io\n> **q**";
        for (r, _) in looks(t) { assert!(t.get(r.clone()).is_some(), "{r:?}") }
        assert!(looks(t).contains(&(5..12, Look::Bold)), "{:?}", looks(t));
        let started = std::time::Instant::now();
        for unit in ["**a", "_a ", "[", "[a](", "** _", "https://", "> ", "**a**_b_"] { let t = unit.repeat(20_000); html(&t); looks(&t); }
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
