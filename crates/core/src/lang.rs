//! The language of everything the app says. English is in the code; the others are in `lang/`, one file each, with the
//! English text as the key. What a file does not have stays English. Only the app chooses a language: the MCP server and
//! the tests speak English.

use std::{collections::HashMap, sync::atomic::{AtomicUsize, Ordering::Relaxed}, sync::OnceLock};


pub struct Lang {
    /// As the system and web pages name it.
    pub code: &'static str,
    /// As its speakers call it.
    pub name: &'static str,
    files: &'static [&'static str],
    forms: fn(i64) -> usize,
}

fn one_or_more(n: i64) -> usize { (n != 1) as usize }
/// Zero counts as one.
fn up_to_one(n: i64) -> usize { (n > 1) as usize }
fn always(_: i64) -> usize { 0 }

const fn l(code: &'static str, name: &'static str, files: &'static [&'static str], forms: fn(i64) -> usize) -> Lang { Lang { code, name, files, forms } }
/// Later files go over earlier ones, so a variant only holds what differs.
pub const ALL: &[Lang] = &[
    l("en", "English", &[], one_or_more),
    l("es-419", "Español (Latinoamérica)", &[include_str!("../lang/es.json")], one_or_more),
    l("es-ES", "Español (España)", &[include_str!("../lang/es.json"), include_str!("../lang/es-ES.json")], one_or_more),
    l("pt-BR", "Português (Brasil)", &[include_str!("../lang/pt-BR.json")], up_to_one),
    l("fr", "Français", &[include_str!("../lang/fr.json")], up_to_one),
    l("de", "Deutsch", &[include_str!("../lang/de.json")], one_or_more),
    l("it", "Italiano", &[include_str!("../lang/it.json")], one_or_more),
    l("zh-Hans", "简体中文", &[include_str!("../lang/zh-Hans.json")], always),
    l("zh-Hant", "繁體中文", &[include_str!("../lang/zh-Hant.json")], always),
    l("ja", "日本語", &[include_str!("../lang/ja.json")], always),
    l("ko", "한국어", &[include_str!("../lang/ko.json")], always),
];

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Said { One(String), Many(Vec<String>) }
type Texts = HashMap<String, Said>;

static NOW: AtomicUsize = AtomicUsize::new(0);
/// Read once and kept, so that its texts can be handed out as they are.
static READ: [OnceLock<Texts>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];

fn texts(i: usize) -> &'static Texts {
    READ[i].get_or_init(|| ALL[i].files.iter().flat_map(|f| serde_json::from_str::<Texts>(f).expect("tested")).collect())
}

pub fn now() -> &'static Lang { &ALL[NOW.load(Relaxed)] }
pub fn is_english() -> bool { NOW.load(Relaxed) == 0 }
/// Takes one of [`ALL`] by its code; anything else is English.
pub fn choose(code: &str) { NOW.store(ALL.iter().position(|l| l.code == code).unwrap_or(0), Relaxed) }

/// The best of ours for what a system asks for, in its order: "es-MX", "zh_TW.UTF-8", "pt".
pub fn fitting<S: AsRef<str>>(wanted: &[S]) -> &'static str {
    wanted.iter().find_map(|w| {
        let w = w.as_ref().split(['.', '@']).next().unwrap_or("").replace('_', "-").to_lowercase();
        let has = |p: &str| w.split('-').skip(1).any(|x| x == p);
        Some(match w.split('-').next().unwrap_or("") {
            "en" => "en",
            "es" if w == "es" || has("es") => "es-ES",
            "es" => "es-419",
            "zh" if has("hant") || !has("hans") && (has("tw") || has("hk") || has("mo")) => "zh-Hant",
            "zh" => "zh-Hans",
            "pt" => "pt-BR",
            other => ALL.iter().find(|l| l.code == other)?.code,
        })
    }).unwrap_or("en")
}

/// Without the note for translators.
fn bare(s: &'static str) -> &'static str { s.split_once("||").map_or(s, |x| x.0) }

/// For texts from a table, which are marked there with [`mark`].
pub fn tr(english: &'static str) -> &'static str {
    match NOW.load(Relaxed) { 0 => bare(english), i => match texts(i).get(english) { Some(Said::One(s)) => s, _ => bare(english) } }
}
/// The same for a text that may also be a name somebody gave, which stays as it is.
pub fn any(english: &str) -> String {
    match NOW.load(Relaxed) { 0 => english.split_once("||").map_or(english, |x| x.0).into(), i => match texts(i).get(english) { Some(Said::One(s)) => s.clone(), _ => english.into() } }
}
/// Only says that this text is shown, so that the translations have to have it.
pub const fn mark(english: &'static str) -> &'static str { english }

pub fn fill(english: &'static str, values: &[(&str, String)]) -> String { put(tr(english), values) }

pub fn count(n: i64, one: &'static str, many: &'static str, values: &[(&str, String)]) -> String {
    let i = NOW.load(Relaxed);
    let said = if i == 0 { None } else { match texts(i).get(many) { Some(Said::Many(v)) => v.get((ALL[i].forms)(n)).or(v.last()).map(String::as_str), Some(Said::One(s)) => Some(s.as_str()), None => None } };
    put(said.unwrap_or(if n == 1 { bare(one) } else { bare(many) }), values)
}

fn put(text: &str, values: &[(&str, String)]) -> String {
    let (mut out, mut rest, mut next) = (String::with_capacity(text.len() + 24), text, 0);
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") { out.push_str(&rest[..1]); rest = &rest[2..]; continue }
        let Some(j) = rest.find('}') else { break };
        let name = rest[1..j.max(1)].split(':').next().unwrap_or("");
        let number = next.to_string();
        let name = if name.is_empty() { next += 1; number.as_str() } else { name };
        if let Some((_, v)) = values.iter().find(|v| v.0 == name) { out.push_str(v) }
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_language_of_the_system() {
        for (w, want) in [("es-MX", "es-419"), ("es_ES.UTF-8", "es-ES"), ("es-419", "es-419"), ("zh-Hant-HK", "zh-Hant"), ("zh_TW", "zh-Hant"), ("zh-CN", "zh-Hans"), ("zh-Hans-HK", "zh-Hans"), ("pt-PT", "pt-BR"), ("de-AT", "de"), ("en-GB", "en"), ("C", "en"), ("", "en")] { assert_eq!(fitting(&[w]), want, "{w}") }
        assert_eq!(fitting(&["eo", "ko-KR", "en"]), "ko");
        assert_eq!(fitting::<&str>(&[]), "en");
    }
    #[test]
    fn filling_in() {
        let v = [("0", "a{b}".to_string()), ("1", "c".into()), ("name", "Zoë".into())];
        assert_eq!(put("{} and {}, {name}", &v), "a{b} and c, Zoë");
        assert_eq!(put("{name}: {1}, {0} {{x}}", &v), "Zoë: c, a{b} {x}");
        assert_eq!(put("odd { and }", &v), "odd ");
    }
}
