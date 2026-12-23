//! What the formatting buttons and keys do to the text: they put in or take out
//! the signs that `ugot_mail::rich` turns into formatting. No UI, so it is tested.

use ugot_mail::rich::{line, Line};
use std::ops::Range;

/// `with` goes in place of `range`, then `select` is selected.
#[derive(Debug, PartialEq)]
pub struct Edit { pub range: Range<usize>, pub with: String, pub select: Range<usize> }

/// Bold with `**`, italic with `_`, or back.
pub fn wrap(t: &str, sel: Range<usize>, m: &str) -> Edit {
    let n = m.len();
    if sel.is_empty() {
        if t[..sel.start].ends_with(m) && t[sel.end..].starts_with(m) { return Edit { range: sel.start - n..sel.end + n, with: String::new(), select: sel.start - n..sel.start - n } }
        return Edit { with: format!("{m}{m}"), select: sel.start + n..sel.start + n, range: sel };
    }
    let s = &t[sel.clone()];
    let start = sel.start + (s.len() - s.trim_start().len());
    let sel = start..(start + s.trim().len()).max(start);
    let s = &t[sel.clone()];
    if s.is_empty() { return Edit { range: sel.clone(), with: String::new(), select: sel } }
    if t[..sel.start].ends_with(m) && t[sel.end..].starts_with(m) { return Edit { range: sel.start - n..sel.end + n, with: s.into(), select: sel.start - n..sel.end - n } }
    if s.len() > 2 * n && s.starts_with(m) && s.ends_with(m) && !s.contains('\n') { let s = &s[n..s.len() - n]; return Edit { with: s.into(), select: sel.start..sel.start + s.len(), range: sel } }
    // A mark ends with its line.
    let with = s.split('\n').map(|l| { let (_, k) = line(l); if l[k..].trim().is_empty() { l.to_string() } else { format!("{}{m}{}{m}", &l[..k], l[k..].trim()) } }).collect::<Vec<_>>().join("\n");
    let select = if s.contains('\n') { sel.start..sel.start + with.len() } else { let k = line(s).1; sel.start + k + n..sel.start + with.len() - n };
    Edit { range: sel, with, select }
}

/// The lines of the selection as a list or quote, or back to plain ones.
pub fn lines(t: &str, sel: Range<usize>, kind: Line) -> Edit {
    let start = t[..sel.start].rfind('\n').map_or(0, |i| i + 1);
    let end = t[sel.end..].find('\n').map_or(t.len(), |i| sel.end + i);
    let is = |l: &str| matches!((line(l).0, kind), (Line::Bullet, Line::Bullet) | (Line::Number(_), Line::Number(_)) | (Line::Quote, Line::Quote));
    let all: Vec<&str> = t[start..end].split('\n').collect();
    let off = all.iter().all(|l| is(l) || l.is_empty()) && all.iter().any(|l| is(l));
    let mut n = 0;
    let with = all.iter().map(|l| {
        let rest = &l[line(l).1..];
        if off || rest.is_empty() && all.len() > 1 { return rest.to_string() }
        n += 1;
        match kind { Line::Bullet => format!("- {rest}"), Line::Number(_) => format!("{n}. {rest}"), Line::Quote => format!("> {rest}"), Line::Text => rest.into() }
    }).collect::<Vec<_>>().join("\n");
    let to = start + with.len();
    Edit { range: start..end, with, select: if sel.is_empty() { to..to } else { start..to } }
}

/// `clip`: what was copied, used when it is a web address.
pub fn link(t: &str, sel: Range<usize>, clip: Option<&str>) -> Edit {
    let url = clip.map(str::trim).filter(|c| (c.starts_with("https://") || c.starts_with("http://")) && !c.contains(|c: char| c.is_whitespace() || c == ')'));
    let s = &t[sel.clone()];
    let text = if s.is_empty() || s.contains(['\n', '[', ']']) { "text" } else { s };
    let with = format!("[{text}]({})", url.unwrap_or("https://"));
    let at = sel.start;
    // Next to be typed: the address, or else the words.
    let select = if url.is_none() && text != "text" { at + with.len() - 1..at + with.len() - 1 } else if text == "text" { at + 1..at + 5 } else { at + with.len()..at + with.len() };
    Edit { range: sel, with, select }
}

/// Return within a list or quote goes on with it; on an empty item it ends it.
pub fn enter(t: &str, at: usize) -> Option<Edit> {
    let start = t[..at].rfind('\n').map_or(0, |i| i + 1);
    let l = &t[start..t[start..].find('\n').map_or(t.len(), |i| start + i)];
    let (kind, n) = line(l);
    if kind == Line::Text || at < start + n { return None }
    if l[n..].trim().is_empty() { return Some(Edit { range: start..start + l.len(), with: String::new(), select: start..start }) }
    let next = match kind { Line::Number(v) => format!("\n{}. ", v + 1), Line::Quote => "\n> ".into(), _ => "\n- ".into() };
    let to = at + next.len();
    Some(Edit { range: at..at, with: next, select: to..to })
}

/// Does the text promise a file? Not in what it quotes.
pub fn promises_file(t: &str) -> bool {
    let words = ["attach", "enclosed", "adjunt", "anexo", "anexa", "anexé", "anexe", "anhang", "angehängt", "ci-joint", "jointe"];
    t.lines().filter(|l| !l.starts_with('>')).flat_map(|l| l.split(|c: char| !c.is_alphabetic() && c != '-')).any(|w| { let w = w.to_lowercase(); words.iter().any(|p| w.starts_with(p)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The text after it, with the selection in ⟨⟩.
    fn done(t: &str, e: Edit) -> String {
        let s = format!("{}{}{}", &t[..e.range.start], e.with, &t[e.range.end..]);
        format!("{}⟨{}⟩{}", &s[..e.select.start], &s[e.select.clone()], &s[e.select.end..])
    }
    #[test]
    fn marks_go_on_and_off() {
        let t = "say it now";
        assert_eq!(done(t, wrap(t, 4..7, "**")), "say **⟨it⟩** now");
        let t = "say **it** now";
        assert_eq!([done(t, wrap(t, 6..8, "**")), done(t, wrap(t, 4..10, "**"))], ["say ⟨it⟩ now", "say ⟨it⟩ now"]);
        assert_eq!([done("ab", wrap("ab", 1..1, "_")), done("a__b", wrap("a__b", 2..2, "_"))], ["a_⟨⟩_b", "a⟨⟩b"]);
        assert_eq!(done("é\n- ñ\n", wrap("é\n- ñ\n", 0..7, "**")), "⟨**é**\n- **ñ**⟩\n");
        assert_eq!(done("a  b", wrap("a  b", 1..3, "_")).replace(['⟨', '⟩'], ""), "a  b");
    }
    #[test]
    fn lists_go_on_and_off() {
        let t = "one\ntwo\nthree";
        assert_eq!(done(t, lines(t, 1..5, Line::Number(1))), "⟨1. one\n2. two⟩\nthree");
        let t = "1. one\n2. two";
        assert_eq!([done(t, lines(t, 0..t.len(), Line::Number(1))), done(t, lines(t, 0..t.len(), Line::Bullet))], ["⟨one\ntwo⟩", "⟨- one\n- two⟩"]);
        assert_eq!(done("", lines("", 0..0, Line::Bullet)), "- ⟨⟩");
    }
    #[test]
    fn return_in_a_list() {
        assert_eq!(done("9. a", enter("9. a", 4).unwrap()), "9. a\n10. ⟨⟩");
        assert_eq!(done("- a\n- ", enter("- a\n- ", 6).unwrap()), "- a\n⟨⟩");
        assert!(enter("plain", 3).is_none() && enter("- a", 0).is_none());
    }
    #[test]
    fn links() {
        assert_eq!(done("see plan", link("see plan", 4..8, Some("https://x.io/a"))), "see [plan](https://x.io/a)⟨⟩");
        assert_eq!(done("see plan", link("see plan", 4..8, Some("words"))), "see [plan](https://⟨⟩)");
        assert_eq!(done("", link("", 0..0, None)), "[⟨text⟩](https://)");
    }
    #[test]
    fn promised_files() {
        for t in ["I attached the plan", "Te mando adjunto el plano", "See attachment."] { assert!(promises_file(t), "{t}") }
        for t in ["See you", "> I attached it\nThanks", "reattach"] { assert!(!promises_file(t), "{t}") }
    }
}
