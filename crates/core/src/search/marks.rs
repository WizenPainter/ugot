//! Finds the words of a search again in a text, by the same rules as the search index.

use super::{Query, What};
use crate::script::stands_alone;
use std::ops::Range;

/// Of a text only so much is looked through, and shown.
const LOOKED: usize = 200_000;
const BEFORE: usize = 50;
const SHOWN: usize = 180;

/// Small and without its accent.
fn fold(c: char, out: &mut String) {
    if c.is_ascii() { out.push(c.to_ascii_lowercase()); return }
    for c in c.to_lowercase() {
        out.push(match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => 'a', 'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c', 'ď' => 'd', 'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g', 'ĥ' => 'h', 'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ỉ' | 'ị' => 'i', 'ĵ' => 'j', 'ķ' => 'k', 'ĺ' | 'ļ' | 'ľ' => 'l', 'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o', 'ŕ' | 'ŗ' | 'ř' => 'r', 'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's', 'ţ' | 'ť' | 'ț' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ụ' | 'ủ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u', 'ŵ' => 'w', 'ý' | 'ÿ' | 'ŷ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => 'y', 'ź' | 'ż' | 'ž' => 'z',
            '\u{300}'..='\u{36f}' => continue,
            c => c,
        });
    }
}
pub(super) fn folded(s: &str) -> String { let mut out = String::with_capacity(s.len()); for c in s.chars() { fold(c, &mut out) } out }

/// The words of a text with where they are. A sign that stands alone is a word.
fn words(s: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    let mut it = s.char_indices().peekable();
    std::iter::from_fn(move || {
        let inside = |c: char| c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c);
        while it.peek().is_some_and(|(_, c)| !inside(*c)) { it.next(); }
        let (start, c) = it.next()?;
        let (mut end, mut w) = (start + c.len_utf8(), String::new());
        fold(c, &mut w);
        if !stands_alone(c) { while let Some((i, c)) = it.next_if(|(_, c)| inside(*c) && !stands_alone(*c)) { fold(c, &mut w); end = i + c.len_utf8(); } }
        Some((start..end, w))
    })
}

/// What to look for: words in a row, of which the last may go on.
pub(super) struct Wanted(Vec<Vec<String>>);
impl Wanted {
    pub fn new(q: &Query, subject: bool) -> Wanted {
        Wanted(q.parts.iter().filter(|p| !p.not).filter_map(|p| match &p.what { What::Word(v) => Some(v), What::Subject(v) if subject => Some(v), _ => None }).map(|v| words(v).map(|w| w.1).collect::<Vec<_>>()).filter(|v| !v.is_empty()).collect())
    }
    fn at(&self, all: &[(Range<usize>, String)], i: usize) -> Option<Range<usize>> {
        self.0.iter().filter_map(|p| {
            let part = all.get(i..i + p.len())?;
            let last = p.len() - 1;
            (part.iter().zip(p).enumerate().all(|(k, (a, b))| if k == last { a.1.starts_with(b.as_str()) } else { a.1 == *b })).then(|| part[0].0.start..part[last].0.end)
        }).max_by_key(|r| r.end)
    }
    /// All places, in order and apart from each other.
    pub fn marks(&self, s: &str) -> Vec<Range<usize>> {
        if self.0.is_empty() { return vec![] }
        let all: Vec<_> = words(s).collect();
        let mut out: Vec<Range<usize>> = vec![];
        for i in 0..all.len() {
            let Some(r) = self.at(&all, i) else { continue };
            match out.last_mut() { Some(l) if r.start < l.end => l.end = l.end.max(r.end), _ => out.push(r) }
        }
        out
    }
    /// Pieces of the text around the first place, with whether each is what was looked for.
    pub fn excerpt(&self, text: &str) -> Option<Vec<(String, bool)>> {
        if self.0.is_empty() { return None }
        let text = &text[..floor(text, LOOKED)];
        let most = self.0.iter().map(Vec::len).max()?;
        // Mostly it is near the beginning, so not the whole text at once.
        let (mut near, mut it, mut at) = (std::collections::VecDeque::with_capacity(most), words(text), None);
        loop {
            while near.len() < most { match it.next() { Some(w) => near.push_back(w), None => break } }
            if near.is_empty() { break }
            if let Some(r) = self.at(near.make_contiguous(), 0) { at = Some(r); break }
            near.pop_front();
        }
        let at = at?;
        let from = text[..at.start].char_indices().rev().take(BEFORE).last().map_or(at.start, |x| x.0);
        // Not in the middle of a word, if there is a gap.
        let from = if from == 0 { 0 } else { text[from..at.start].find(char::is_whitespace).map_or(from, |i| from + i) };
        let end = text[from..].char_indices().nth(SHOWN).map_or(text.len(), |x| from + x.0).max(at.end);
        let end = if end == text.len() { end } else { text[at.end..end].rfind(char::is_whitespace).map_or(end, |i| at.end + i) };
        let shown = format!("{}{}{}", if from > 0 { "… " } else { "" }, text[from..end].split_whitespace().collect::<Vec<_>>().join(" "), if end < text.len() { " …" } else { "" });
        let (mut out, mut done) = (vec![], 0);
        for r in self.marks(&shown) {
            if r.start > done { out.push((shown[done..r.start].to_string(), false)) }
            out.push((shown[r.clone()].to_string(), true));
            done = r.end;
        }
        if done < shown.len() { out.push((shown[done..].to_string(), false)) }
        Some(out)
    }
}
fn floor(s: &str, mut i: usize) -> usize { if i >= s.len() { return s.len() } while !s.is_char_boundary(i) { i -= 1 } i }

impl Query {
    /// Where the words are in a subject, so that a list can show them.
    pub fn marks(&self, subject: &str) -> Vec<Range<usize>> { Wanted::new(self, true).marks(subject) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ex(q: &str, text: &str) -> String { Wanted::new(&Query::read(q), false).excerpt(text).map_or("-".into(), |v| v.into_iter().map(|(s, m)| if m { format!("[{s}]") } else { s }).collect()) }

    #[test]
    fn shows_where_it_was_found() {
        assert_eq!(ex("cafe", "Meet at the Café\r\n\r\n tomorrow. CAFES are open"), "Meet at the [Café] tomorrow. [CAFES] are open");
        assert_eq!(ex("\"next plan\" -the", "the plan, next: planning"), "the plan, [next: planning]");
        assert_eq!(ex("发票", "请查收十二月发票，谢谢"), "请查收十二月[发票]，谢谢");
        assert_eq!((ex("absent", "text"), ex("from:ana", "ana"), ex("te", "")), ("-".into(), "-".into(), "-".into()));
        let long = format!("{}needle in it {}", "hay ".repeat(5000), "straw ".repeat(500));
        let e = ex("needle", &long);
        assert!(e.starts_with("… hay") && e.contains("hay [needle] in it straw") && e.ends_with("straw …") && e.chars().count() < 200, "{e}");
        // No gaps at all, and signs of several bytes at every edge.
        for n in 0..5 { let s = format!("{}é{}", "ü".repeat(300 + n), "日".repeat(300)); ex("日", &s); ex("u", &s); }
        ex("x", &format!("{}x", "é".repeat(150_000)));
    }
    #[test]
    fn marks_a_subject() {
        let s = "Zürich: Rechnung für März";
        assert_eq!(Query::read("zur subject:marz bo").marks(s).into_iter().map(|r| &s[r]).collect::<Vec<_>>(), ["Zürich", "März"]);
    }
}
