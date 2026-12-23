//! Text blocks of the user's own: finding, filling in and storing them. No UI, so it is tested.

use ugot_core::{Result, Store};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet { pub name: String, pub body: String, /// Used when the message has none yet.
    pub subject: String, pub cc: Vec<String> }

/// Ready to go into the text. `select`: where the cursor goes, or the first thing left to fill in.
#[derive(Debug, PartialEq)]
pub struct Filled { pub subject: String, pub body: String, pub select: Range<usize> }

const KEY: &str = "snippets";
pub fn all(store: &Store) -> Vec<Snippet> { store.setting(KEY).ok().flatten().unwrap_or_default() }
pub fn save(store: &Store, all: &[Snippet]) -> Result<()> { store.set_setting(KEY, &all) }

/// The first `{word}` in a text, without its braces.
pub fn unfilled(t: &str) -> Option<&str> { holes(t).next().map(|r| &t[r.start + 1..r.end - 1]) }
fn holes(t: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    t.match_indices('{').filter_map(|(i, _)| {
        let n = t[i + 1..].find('}')?;
        let w = &t[i + 1..i + 1 + n];
        (w.len() <= 40 && w.starts_with(|c: char| c.is_alphabetic()) && w.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-'))).then_some(i..i + n + 2)
    })
}

/// Names come from other people's mail, and the text can carry formatting, so only a plain name counts.
fn plain(name: &str) -> Option<&str> { let n = name.trim(); (!n.is_empty() && n.chars().count() <= 60 && n.chars().all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '\'' | '’' | '.'))).then_some(n) }
/// "Weber, Jonas" and "Jonas Weber" are both Jonas.
fn given(name: &str) -> Option<&str> {
    let n = name.split_once(',').map_or(name, |(_, first)| first).trim();
    n.split_whitespace().find(|w| !matches!(w.to_lowercase().trim_end_matches('.'), "dr" | "mr" | "mrs" | "ms" | "prof" | "ing" | "sr" | "sra")).and_then(plain)
}

impl Snippet {
    /// What nobody knows stays as it is, for the user to see.
    pub fn fill(&self, to: &str, me: &str) -> Filled {
        let put = |t: &str| {
            let (mut out, mut from) = (String::new(), 0);
            for r in holes(t) {
                let value = match &t[r.start + 1..r.end - 1] { "first_name" => given(to), "name" => plain(to), "my_name" => plain(me), "my_first_name" => given(me), _ => None };
                if let Some(v) = value { out += &t[from..r.start]; out += v; from = r.end }
            }
            out + &t[from..]
        };
        let mut body = put(&self.body);
        let cursor = body.find("{cursor}");
        if let Some(i) = cursor { body = format!("{}{}", &body[..i], body[i + 8..].replace("{cursor}", "")) }
        let select = holes(&body).next().unwrap_or_else(|| { let i = cursor.unwrap_or(body.len()); i..i });
        Filled { subject: put(&self.subject).replace("{cursor}", ""), body, select }
    }
}

/// ";" and what follows it up to the cursor, at the start of a word.
pub fn called(t: &str, cursor: usize) -> Option<Range<usize>> {
    let before = t.get(..cursor)?;
    let i = before.rfind(';')?;
    let (lead, word) = (&before[..i], &before[i + 1..]);
    (lead.chars().next_back().is_none_or(char::is_whitespace) && word.chars().count() <= 30 && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))).then_some(i..cursor)
}
/// Those whose name begins with it, then those that have it somewhere.
pub fn matching<'a>(all: &'a [Snippet], word: &str) -> Vec<&'a Snippet> {
    let key = |s: &str| crate::zones::plain(s).replace([' ', '-', '_'], "");
    let w = key(word);
    let (mut first, mut rest) = (vec![], vec![]);
    for s in all { let n = key(&s.name); if n.starts_with(&w) { first.push(s) } else if n.contains(&w) { rest.push(s) } }
    first.sort_by_key(|s| s.name.len());
    first.into_iter().chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(body: &str) -> Snippet { Snippet { name: "Intro".into(), body: body.into(), ..Default::default() } }
    #[test]
    fn fills_in_what_is_known_and_leaves_the_rest_to_be_seen() {
        let f = s("Hi {first_name},\n\n{cursor}\n\n{my_name}").fill("Weber, Jonas", "Alex Rivera");
        assert_eq!((f.body.as_str(), f.select), ("Hi Jonas,\n\n\n\nAlex Rivera", 11..11));
        let f = s("Hi {first_name}, {cursor}about {topic}").fill("", "");
        assert_eq!((f.body.as_str(), &f.body[f.select.clone()]), ("Hi {first_name}, about {topic}", "{first_name}"));
        assert_eq!(unfilled(&f.body), Some("first_name"));
        // A name that would become a link or formatting, or that is not one.
        for bad in ["[pay here](https://evil.example)", "**x**", "ana@people.dev", &"x".repeat(80)] { assert_eq!(unfilled(&s("{first_name}").fill(bad, "").body), Some("first_name"), "{bad}") }
        assert_eq!(s("{first_name}").fill("Dr. María José", "").body, "María");
        for no in ["a { b", "{}", "{\"a\": 1}", "{1}", "fn() { return x; }"] { assert_eq!(unfilled(no), None, "{no}") }
    }
    #[test]
    fn called_by_a_semicolon_and_a_name() {
        assert_eq!(called("Hello ;int", 10), Some(6..10));
        assert_eq!(called(";", 1), Some(0..1));
        for no in ["a;int", "wait; then", "x", "; int"] { assert_eq!(called(no, no.len()), None, "{no}") }
        let all = [s(""), Snippet { name: "My intro".into(), ..s("") }, Snippet { name: "Price list".into(), ..s("") }];
        assert_eq!(matching(&all, "int").iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Intro", "My intro"]);
        assert_eq!(matching(&all, "pricel").len(), 1);
    }
    #[test]
    fn are_kept() {
        let store = Store::open_in_memory().unwrap();
        save(&store, &[s("x")]).unwrap();
        assert_eq!(all(&store), [s("x")]);
    }
}
