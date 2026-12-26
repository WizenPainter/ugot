//! Every text in the source against every language file.
//! `UGOT_KEYS=keys.json cargo test -p ugot-core --test lang` also writes down all texts, with where they are.

use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
        if e.is_dir() { if !["tests", "target"].iter().any(|n| e.ends_with(n)) { sources(&e, out) } } else if e.extension().is_some_and(|x| x == "rs") { out.push(e) }
    }
}
/// The literal that begins here, as the program sees it, and what follows.
fn literal(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start().strip_prefix('"')?;
    let (mut out, mut it) = (String::new(), s.char_indices());
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => match it.next()?.1 { 'n' => out.push('\n'), 't' => out.push('\t'), c @ ('"' | '\\') => out.push(c), c => panic!("a \\{c} in a text: {}", &s[..i.min(80)]) },
            c => out.push(c),
        }
    }
    None
}
/// After the first argument.
fn second(s: &str) -> Option<&str> {
    let mut deep = 0;
    for (i, c) in s.char_indices() { match c { '(' | '[' | '{' => deep += 1, ')' | ']' | '}' => { deep -= 1; if deep < 0 { return None } } ',' if deep == 0 => return Some(&s[i + 1..]), _ => {} } }
    None
}
/// Text to whether it depends on a number, and where it is.
fn texts() -> BTreeMap<String, (bool, String)> {
    let (mut files, mut all) = (vec![], BTreeMap::new());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for c in ["core", "mail", "app", "ai"] { sources(&root.join(c).join("src"), &mut files) }
    for f in files {
        let name = f.strip_prefix(root).unwrap().display().to_string();
        let s = std::fs::read_to_string(&f).unwrap();
        // The tests stand at the end.
        let s = &s[..s.find("#[cfg(test)]\nmod").or(s.find("#[cfg(test)]\npub mod")).unwrap_or(s.len())];
        let mut add = |t: String, many| { let e = all.entry(t).or_insert((many, name.clone())); e.0 |= many; };
        for (mark, commands) in [("t!(", false), ("mark(", false), ("key!(", false), ("n!(", false), (" c(Cmd::", true)] {
            for (i, _) in s.match_indices(mark) {
                if !commands && s[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') { continue }
                // Not what stands in a comment. "https://" is none.
                let line = s[s[..i].rfind('\n').map_or(0, |n| n + 1)..i].trim_start();
                if line.starts_with("//") || line.contains(" // ") { continue }
                let rest = &s[i + mark.len()..];
                if commands { if let Some((t, _)) = second(rest).and_then(literal) { add(t, false) } }
                else if mark == "n!(" { let Some((_, r)) = second(rest).and_then(literal) else { continue }; add(literal(r.trim_start().strip_prefix(',').unwrap()).unwrap().0, true) }
                else if let Some((t, _)) = literal(rest) { add(t, false) }
            }
        }
    }
    all
}
/// "{}", "{name}" and the like, without how they are written, and dates.
fn holes(s: &str) -> Vec<String> {
    let s = s.split("||").next().unwrap().replace("{{", "").replace("}}", "");
    let mut v: Vec<String> = s.split('{').skip(1).filter_map(|x| x.split('}').next()).map(|x| x.split(':').next().unwrap().to_string()).collect();
    // "{}" by its place, which a translation may then name: "{1} … {0}".
    let mut n = 0;
    for h in &mut v { if h.is_empty() { *h = n.to_string(); n += 1 } }
    v.sort(); v.dedup();
    v
}

#[test]
fn every_language_says_everything() {
    let all = texts();
    assert!(all.len() > 1000, "only {} texts were found", all.len());
    if let Some(p) = std::env::var_os("UGOT_KEYS") { std::fs::write(p, serde_json::to_string_pretty(&all).unwrap()).unwrap() }
    let mut wrong = vec![];
    for f in ["es", "es-ES", "pt-BR", "fr", "de", "it", "zh-Hans", "zh-Hant", "ja", "ko"] {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("lang/{f}.json"));
        let said: BTreeMap<String, serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap_or_else(|e| panic!("{f}: {e}"));
        let has: BTreeSet<&String> = said.keys().collect();
        // Spain's file only holds what is said otherwise there.
        if f != "es-ES" { for k in all.keys().filter(|k| !has.contains(k)) { wrong.push(format!("{f} lacks {k:?}")) } }
        let forms = if ["zh-Hans", "zh-Hant", "ja", "ko"].contains(&f) { 1 } else { 2 };
        for (k, v) in &said {
            let Some((many, _)) = all.get(k) else { wrong.push(format!("{f}: nobody says {k:?}")); continue };
            let said: Vec<&str> = match v { serde_json::Value::String(s) => vec![s], serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect(), _ => vec![] };
            if said.len() != if *many { forms } else { 1 } && !(*many && said.len() == 1 && v.is_string()) || !many && !v.is_string() { wrong.push(format!("{f}: the wrong number of forms for {k:?}")) }
            for (i, s) in said.iter().enumerate() {
                let (a, b) = (holes(k), holes(s));
                // For one, the number may be left out: "Delete this message?"
                let fine = a == b || *many && i == 0 && forms == 2 && b.iter().all(|h| a.contains(h)) && a.iter().all(|h| h == "n" || b.contains(h));
                if !fine { wrong.push(format!("{f}: {k:?} has {a:?}, its translation {b:?}")) }
                // Dates are written by chrono, which stops the app at a pattern that it does not know.
                if k.starts_with('%') && chrono::format::StrftimeItems::new(s).any(|i| matches!(i, chrono::format::Item::Error)) { wrong.push(format!("{f}: no date pattern: {s:?}")) }
                if s.trim().is_empty() || k.starts_with(' ') != s.starts_with(' ') && forms == 2 || s.contains("||") { wrong.push(format!("{f}: {k:?} → {s:?}")) }
            }
        }
    }
    assert!(wrong.is_empty(), "{} are wrong:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}
