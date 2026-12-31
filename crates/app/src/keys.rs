//! Which key does what, now. The usual keys stand in `COMMANDS` and in the
//! `bind` of each view; a ready set replaces some of them, and the user's own
//! changes come on top. Every place that shows a key asks `label` or `of`.
//!
//! Shortcuts are written and kept as on the Mac everywhere, so that a file of them works on every system: `cmd-` is
//! the ⌘ of a Mac and the Ctrl of other keyboards. `native` and `stroke` are the only places that know the difference.

use crate::commands::{Cmd, Do, COMMANDS, EVERYWHERE, SHEET};
use ugot_core::{lang::mark, Store};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

const SETTING: &str = "keys";
/// Strokes in one shortcut, such as the two of "g i".
pub const LONGEST: usize = 3;

/// What is kept: a ready set, and for each changed command all of its keys.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved { pub set: String, pub own: BTreeMap<String, Vec<String>> }
impl Saved {
    /// With the names of today: some began with `courier::` once.
    fn renamed(mut self) -> Self { self.own = self.own.into_iter().map(|(id, k)| (id.strip_prefix("courier::").map(|r| format!("ugot::{r}")).unwrap_or(id), k)).collect(); self }
}

/// Something from the command palette by its id: a script, a folder, an account, a time to snooze to.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = ugot, no_json)]
pub struct DoEntry(pub String);
/// Like `Do`, but the web view may use the key first, to scroll or to select text.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = ugot, no_json)]
pub struct DoAfterPage(pub Cmd);

#[derive(Clone)]
enum What { Cmd(Cmd), Bound(Rc<dyn Action>, Vec<Option<Rc<KeyBindingContextPredicate>>>), Entry }

/// Something that can have keys.
#[derive(Clone)]
pub struct Row { pub id: String, pub group: SharedString, pub label: SharedString, pub words: SharedString, usual: Vec<String>, what: What }

pub type Map = BTreeMap<String, Vec<String>>;

struct Live { saved: Saved, rows: Vec<Row>, map: Map, base: Vec<KeyBinding>, layout: HashMap<char, char>, store: Option<Store> }
impl Default for Live {
    fn default() -> Self { let rows = commands(); let map = resolve(&rows, &Saved::default(), &HashMap::new()); Self { saved: Saved::default(), rows, map, base: vec![], layout: HashMap::new(), store: None } }
}
thread_local! { static LIVE: RefCell<Live> = RefCell::default(); }

// ---------------------------------------------------------------- the rows

/// `ReplyAll` is kept as "reply-all".
pub fn id(cmd: Cmd) -> String {
    if let Cmd::Scope(n) = cmd { return format!("line-{}", n + 1) }
    if let Cmd::Days(n) = cmd { return format!("days-{n}") }
    let mut out = String::new();
    for c in format!("{cmd:?}").chars() { if c.is_uppercase() && !out.is_empty() { out.push('-') } out.push(c.to_ascii_lowercase()) }
    out
}

fn commands() -> Vec<Row> {
    // The palette first: it leads to everything else.
    let mut order: Vec<&crate::commands::Command> = COMMANDS.iter().collect();
    order.sort_by_key(|c| (c.cmd != Cmd::Palette, SHEET.iter().position(|s| s.1.contains(&c.cmd)).map_or(SHEET.len(), |i| if SHEET[i].0 == "Ugot" { 0 } else { i + 1 })));
    let mut out: Vec<Row> = order.iter().map(|c| Row {
        id: id(c.cmd), group: SHEET.iter().find(|s| s.1.contains(&c.cmd)).map_or(mark("More commands"), |s| s.0).into(), label: c.label.into(), words: c.words.into(),
        usual: c.keys.iter().map(|k| k.to_string()).collect(), what: What::Cmd(c.cmd),
    }).collect();
    let at = out.iter().rposition(|r| r.group == "Go to").map_or(out.len(), |i| i + 1);
    out.splice(at..at, (0..9u8).map(|n| Row { id: id(Cmd::Scope(n)), group: "Go to".into(), label: t!("Line {} under Accounts", n + 1).into(), words: "switch account group sidebar".into(), usual: vec![format!("cmd-{}", n + 1)], what: What::Cmd(Cmd::Scope(n)) }));
    out.extend((1..=9u8).map(|n| Row { id: id(Cmd::Days(n)), group: "Calendar".into(), label: n!(n, "Show {n} day side by side", "Show {n} days side by side").into(), words: "calendar view".into(), usual: vec![crate::commands::DAYS[n as usize - 1].into()], what: What::Cmd(Cmd::Days(n)) }));
    out
}

/// Better names than those in the code. An action that is not here is listed all the same.
const NAMES: &[(&str, &str)] = &[
    ("ugot::Quit", mark("Quit Ugot")), ("ugot::Hide", mark("Hide Ugot")), ("ugot::Minimize", mark("Minimise the window")), ("ugot::CloseWindow", mark("Close the window")), ("ugot::Zoom", mark("Zoom the window")), ("ugot::FullScreen", mark("Full screen")),
    ("composer::SendNow", mark("Send")), ("composer::SendArchive", mark("Send and archive")), ("composer::Leave", mark("Save as a draft and close")), ("composer::MakeLink", mark("Link")), ("composer::Bullets", mark("List")), ("composer::Numbers", mark("Numbered list")), ("composer::QuoteLines", mark("Quote")), ("composer::NewLine", mark("Go on with the list on a new line")),
    ("palette::Up", mark("Line above")), ("palette::Down", mark("Line below")), ("palette::Choose", mark("Do it")), ("palette::Back", mark("One step back, or close")), ("palette::Erase", mark("One step back, when nothing is typed")),
    ("recipients::Up", mark("Name above")), ("recipients::Down", mark("Name below")), ("recipients::Take", mark("Take this name")), ("recipients::Next", mark("Take this name and go on")), ("recipients::Erase", mark("Remove the last one, when nothing is typed")), ("recipients::Shut", mark("Close the list of names")),
    ("searching::Up", mark("Suggestion above")), ("searching::Down", mark("Suggestion below")), ("searching::Take", mark("Take the suggestion, or search now")), ("searching::Fill", mark("Take the first suggestion")), ("searching::Erase", mark("Remove the last filter, when nothing is typed")), ("searching::Before", mark("Filter to the left, when nothing is typed")), ("searching::After", mark("Filter to the right")), ("searching::Shut", mark("One step back, or close")),
    ("person::Close", mark("Close the card")), ("connect::Back", mark("One step back, or close")), ("phone::Back", mark("One step back, or close")), ("settings::Leave", mark("Close")), ("sidebar::Cancel", mark("Leave the name as it was")), ("find::CloseFind", mark("Close")), ("naming::Forget", mark("Leave without an event")), ("naming::More", mark("All details")), ("find::Do", mark("Find previous")),
];
const GROUPS: &[(&str, &str)] = &[("ugot", mark("Window")), ("composer", mark("While writing")), ("naming", mark("While naming an event")), ("palette", mark("In the command palette")), ("person", mark("On a person’s card")), ("recipients", mark("In To, Cc and Bcc")), ("searching", mark("In the search field")), ("find", mark("In the find field")), ("settings", mark("In Settings")), ("sidebar", mark("While renaming in the sidebar")), ("connect", mark("While adding an account")), ("phone", mark("While setting up a phone"))];

/// What the views have bound themselves. New ones need nothing here.
fn bound(base: &[KeyBinding]) -> Vec<Row> {
    let mut out: Vec<Row> = vec![];
    for b in base {
        let on = context(b);
        let spot = area(&on);
        let name = b.action().name();
        if b.action().as_any().is::<Do>() && matches!(spot, "Mail" | "Ugot" | "Calendar") || name == "palette::Leave" { continue }
        let id = if b.action().as_any().is::<Do>() { format!("{}::Do", spot.to_lowercase()) } else { name.to_string() };
        let key = b.keystrokes().iter().map(|k| write(k.modifiers(), k.key())).collect::<Vec<_>>().join(" ");
        let i = out.iter().position(|r| r.id == id).unwrap_or_else(|| {
            let (space, plain) = id.split_once("::").unwrap_or(("", &id));
            let label = NAMES.iter().find(|n| n.0 == id).map_or_else(|| words(plain), |n| n.1.to_string());
            let group = GROUPS.iter().find(|g| g.0 == space).map_or_else(|| words(space), |g| g.1.to_string());
            out.push(Row { id: id.clone(), group: group.into(), label: label.into(), words: "".into(), usual: vec![], what: What::Bound(b.action().boxed_clone().into(), vec![]) });
            out.len() - 1
        });
        if !out[i].usual.contains(&key) { out[i].usual.push(key) }
        if let What::Bound(_, on) = &mut out[i].what { if !on.iter().any(|p| p.as_deref().map(|p| p.to_string()).unwrap_or_default() == context(b)) { on.push(b.predicate()) } }
    }
    for a in [Box::new(crate::commands::Zoom) as Box<dyn Action>, Box::new(crate::commands::FullScreen)] {
        let id = a.name().to_string();
        out.push(Row { group: mark("Window").into(), label: NAMES.iter().find(|n| n.0 == id).map_or("", |n| n.1).into(), words: "".into(), usual: vec![], what: What::Bound(a.into(), vec![None]), id });
    }
    out.sort_by_key(|r| GROUPS.iter().position(|g| r.group == g.1).unwrap_or(GROUPS.len()));
    out
}
fn words(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() { if c.is_uppercase() && !out.is_empty() { out.push(' '); out.push(c.to_ascii_lowercase()) } else if out.is_empty() { out.extend(c.to_uppercase()) } else { out.push(c) } }
    out
}
fn context(b: &KeyBinding) -> String { b.predicate().map(|p| p.to_string()).unwrap_or_default() }
/// The part of the window a context stands for. The text of a message is part of the composer.
fn area(context: &str) -> &str { match context.split([' ', '>']).next().unwrap_or("") { "ComposerBody" => "Composer", a => a } }

impl Row {
    /// In the language of the app; `label` and `group` themselves are English, to be compared.
    pub fn shown(&self) -> SharedString { ugot_core::lang::any(&self.label).into() }
    /// Something the palette offers by its id.
    pub fn entry(id: impl Into<String>, group: impl Into<SharedString>, label: impl Into<SharedString>) -> Self { Self { id: id.into(), group: group.into(), label: label.into(), words: "".into(), usual: vec![], what: What::Entry } }
    fn everywhere(&self) -> bool {
        match &self.what { What::Cmd(c) => EVERYWHERE.contains(c) || matches!(c, Cmd::Scope(_)), What::Entry => ["scope ", "folder ", "Settings: "].iter().any(|p| self.id.starts_with(p)), What::Bound(..) => false }
    }
    /// Where this key works. One that types something must not work in text fields.
    fn spots(&self, key: &str) -> Vec<&str> {
        match &self.what { What::Bound(_, on) => { let mut v: Vec<&str> = vec![]; for p in on { let a = p.as_deref().map_or("", first); if !v.contains(&a) { v.push(a) } } v } _ if self.everywhere() && !types(key) => vec!["Ugot"], What::Cmd(c) => crate::commands::spots(*c, key).to_vec(), What::Entry => vec!["Mail"] }
    }
    fn in_text(&self) -> bool { matches!(&self.what, What::Bound(_, on) if on.iter().any(|p| p.as_deref().is_some_and(|p| !matches!(first(p), "Person" | "Settings" | "Connect")))) }
    /// A command or an entry, and not a key of one field or panel.
    pub fn only_in_list(&self) -> bool { matches!(self.what, What::Cmd(_) | What::Entry) }
}
fn first(p: &KeyBindingContextPredicate) -> &str {
    match p { KeyBindingContextPredicate::Identifier(n) => if n.as_ref() == "ComposerBody" { "Composer" } else { n.as_ref() }, KeyBindingContextPredicate::Descendant(a, _) | KeyBindingContextPredicate::And(a, _) => first(a), _ => "" }
}
/// Can both be meant by one press? In a field inside the composer the inner one wins, on purpose.
fn meet(a: &str, b: &str) -> bool { a == b || a.is_empty() || b.is_empty() || matches!((a, b), ("Ugot", "Mail" | "Calendar" | "Composer" | "Find") | ("Mail" | "Calendar" | "Composer" | "Find", "Ugot")) }

// ---------------------------------------------------------------- the keys

const NAMED: &[(&str, &str)] = &[("enter", "↩"), ("escape", "esc"), ("backspace", "⌫"), ("delete", "⌦"), ("tab", "⇥"), ("space", "Space"), ("up", "↑"), ("down", "↓"), ("left", "←"), ("right", "→"), ("home", "↖"), ("end", "↘"), ("pageup", "⇞"), ("pagedown", "⇟"), ("insert", "Insert")];
const PLAIN: &[(&str, &str)] = &[("enter", "Enter"), ("escape", "Esc"), ("backspace", "Backspace"), ("delete", "Del"), ("tab", "Tab"), ("space", "Space"), ("up", "↑"), ("down", "↓"), ("left", "←"), ("right", "→"), ("home", "Home"), ("end", "End"), ("pageup", "PgUp"), ("pagedown", "PgDn"), ("insert", "Insert")];
fn f_key(k: &str) -> bool { k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=35).contains(&n)) }

fn write(m: &Modifiers, key: &str) -> String {
    [(m.platform, "cmd-"), (m.control, "ctrl-"), (m.alt, "alt-"), (m.shift, "shift-"), (m.function, "fn-")].iter().filter(|x| x.0).map(|x| x.1).collect::<String>() + key
}
const MAC: bool = cfg!(target_os = "macos");
/// The strokes to listen for on this keyboard.
fn native(keys: &str) -> Vec<String> {
    if MAC { return vec![keys.into()] }
    let mut out = vec![keys.replace("cmd-", "ctrl-")];
    // Linux tells which sign was typed and not which key was pressed. These are the signs of an American keyboard.
    if cfg!(target_os = "linux") {
        let signs = out[0].split(' ').map(|s| { let (m, k) = split(s); match "1234567890".find(k).filter(|_| m.contains("shift-") && k.len() == 1) { Some(i) => format!("{}{}", m.replace("shift-", ""), &"!@#$%^&*()"[i..=i]), None => s.into() } }).collect::<Vec<_>>().join(" ");
        if signs != out[0] { out.push(signs) }
    }
    out
}
/// How a key just pressed is kept. A sign that needs ⌥ on this keyboard is kept as the sign.
pub fn stroke(k: &Keystroke) -> Option<String> {
    if k.is_modifier_key() || k.key.is_empty() { return None }
    let m = &if MAC { k.modifiers } else { Modifiers { platform: k.modifiers.control, control: k.modifiers.platform, ..k.modifiers } };
    // AltGr on Windows is Ctrl and Alt.
    if let Some(c) = k.key_char.as_deref().filter(|c| m.alt && (!m.platform || !MAC) && !m.control && c.len() == 1 && c.chars().all(|c| c.is_ascii_punctuation())) { return Some(c.to_string()) }
    Some(write(m, &k.key.to_lowercase()))
}
/// The one way to write a shortcut, or `None` if it is not one.
pub fn tidy(keys: &str) -> Option<String> {
    if keys.len() > 80 { return None }
    let strokes: Option<Vec<String>> = keys.split_whitespace().map(|s| {
        let k = Keystroke::parse_with_os(s, OperatingSystem::Mac).ok()?;
        let known = k.key.chars().count() == 1 && !k.key.chars().any(char::is_control) || NAMED.iter().any(|n| n.0 == k.key) || f_key(&k.key);
        known.then(|| write(&k.modifiers, &k.key.to_lowercase()))
    }).collect();
    strokes.filter(|s| !s.is_empty() && s.len() <= LONGEST).map(|s| s.join(" "))
}
fn split(stroke: &str) -> (&str, &str) { let last = stroke.char_indices().last().map_or(0, |c| c.0); let at = stroke[..last].rfind('-').map_or(0, |i| i + 1); stroke.split_at(at) }
/// It writes or moves something in a text field.
fn types(keys: &str) -> bool { let (m, k) = split(keys.split(' ').next().unwrap_or("")); !m.contains("cmd-") && !m.contains("ctrl-") && !f_key(k) }

/// One is the other, or the beginning of it.
pub fn overlap(a: &str, b: &str) -> bool { a.split(' ').zip(b.split(' ')).all(|(a, b)| a == b) }

/// As a Mac writes it: ⌃⌥⇧⌘K. Elsewhere: Ctrl+Alt+Shift+K.
pub fn pretty(keys: &str) -> String {
    keys.split(' ').filter(|k| !k.is_empty()).map(|s| {
        let (m, k) = split(s);
        if !MAC {
            let mods: String = [("ctrl-", if cfg!(windows) { "Win+" } else { "Super+" }), ("cmd-", "Ctrl+"), ("alt-", "Alt+"), ("shift-", "Shift+")].iter().filter(|x| m.contains(x.0)).map(|x| x.1).collect();
            return mods + &PLAIN.iter().find(|n| n.0 == k).map_or_else(|| k.to_uppercase(), |n| n.1.to_string())
        }
        let mods: String = [("fn-", "fn "), ("ctrl-", "⌃"), ("alt-", "⌥"), ("shift-", "⇧"), ("cmd-", "⌘")].iter().filter(|x| m.contains(x.0)).map(|x| x.1).collect();
        mods + &NAMED.iter().find(|n| n.0 == k).map_or_else(|| k.to_uppercase(), |n| n.1.to_string())
    }).collect::<Vec<_>>().join(" then ")
}

pub enum Verdict { Fine, /// Possible, but this happens.
    Warn(&'static str), No(&'static str) }

/// Whether a key can be used for this at all.
pub fn judge(row: &Row, keys: &str) -> Verdict {
    let one = keys.split(' ').next().unwrap_or("");
    let (m, k) = split(one);
    let plain = |s: &str| m == s;
    const MACOS: &[&str] = &["cmd-tab", "cmd-shift-tab", "cmd-space", "cmd-alt-space", "ctrl-space", "cmd-ctrl-space", "cmd-`", "cmd-shift-3", "cmd-shift-4", "cmd-shift-5", "cmd-ctrl-q", "cmd-shift-q", "cmd-alt-escape", "cmd-alt-d", "ctrl-up", "ctrl-down", "ctrl-left", "ctrl-right"];
    if MAC && keys.split(' ').any(|k| MACOS.contains(&k)) { return Verdict::No(t!("macOS keeps this key for itself, so Ugot would never get it.")) }
    const OTHERS: &[&str] = &["alt-tab", "alt-shift-tab", "alt-escape", "alt-space", "alt-f4", "cmd-escape", "cmd-shift-escape", "cmd-alt-delete"];
    if !MAC && keys.split(' ').any(|k| OTHERS.contains(&k) || split(k).0.contains("ctrl-")) { return Verdict::No(t!("Usually this system keeps this key for itself, so Ugot would never get it.")) }
    // On the calendar they copy, cut and paste events.
    if !row.usual.iter().any(|u| u == keys) && keys.split(' ').any(|k| ["cmd-c", "cmd-x", "cmd-v"].contains(&k)) { return Verdict::No(t!("This key copies, cuts or pastes.")) }
    let usual = row.usual.iter().any(|u| u == keys);
    let text = row.in_text();
    let wide = row.spots(keys).contains(&"Ugot") || row.spots(keys).contains(&"") || text;
    if wide && !usual {
        if ["cmd-a", "cmd-z", "cmd-shift-z"].contains(&one) { return Verdict::No(t!("This key selects or undoes text while you write.")) }
        if ["left", "right", "up", "down", "backspace", "delete", "home", "end"].contains(&k) { return Verdict::No(t!("This key moves through text or deletes it while you write.")) }
        if text && !f_key(k) && (plain("") || plain("shift-") || plain("alt-") || plain("alt-shift-")) && !["enter", "escape", "tab"].contains(&k) { return Verdict::No(if MAC { t!("You could no longer type this. Add ⌘ or ⌃.") } else { t!("You could no longer type this. Add Ctrl.") }) }
        if plain("ctrl-") && k.len() == 1 && "abdefhknptvwy".contains(k) { return Verdict::Warn(t!("macOS uses this key to move or delete in text fields. That would no longer work.")) }
        if row.spots(keys).contains(&"") && types(keys) { return Verdict::No(if MAC { t!("This works everywhere, also while you write. Add ⌘ or ⌃.") } else { t!("This works everywhere, also while you write. Add Ctrl.") }) }
    }
    if !MAC && wide && !usual && m.contains("cmd-alt-") && !f_key(k) { return Verdict::Warn(t!("On some keyboards this key types a sign.")) }
    if text && k == "tab" && !usual { return Verdict::Warn(t!("Tab would no longer go to the next field.")) }
    Verdict::Fine
}

// ----------------------------------------------------------------- the sets

pub struct Set { pub name: &'static str, pub label: &'static str, pub about: &'static str, keys: &'static [(Cmd, &'static [&'static str])] }
/// What each app documents for the same thing. The rest keeps Ugot's keys.
pub const SETS: &[Set] = &[
    Set { name: "", label: "Ugot", about: mark("The usual keys."), keys: &[] },
    Set { name: "superhuman", label: "Superhuman", about: mark("As Superhuman has them."), keys: &[
        (Cmd::MoveToInbox, &["shift-e"]), (Cmd::Zero, &[]), (Cmd::Label, &["l"]), (Cmd::Categorize, &["t"]), (Cmd::Trash, &["#", "backspace", "delete", "cmd-backspace"]),
        (Cmd::GoSpam, &["g !"]), (Cmd::GoTrash, &["g #"]), (Cmd::First, &["cmd-up", "g g", "home"]), (Cmd::Last, &["cmd-down", "shift-g", "end"]),
        (Cmd::Scope(0), &["ctrl-1", "cmd-1"]), (Cmd::Scope(1), &["ctrl-2", "cmd-2"]), (Cmd::Scope(2), &["ctrl-3", "cmd-3"]), (Cmd::Scope(3), &["ctrl-4", "cmd-4"]), (Cmd::Scope(4), &["ctrl-5", "cmd-5"]),
        (Cmd::Scope(5), &["ctrl-6", "cmd-6"]), (Cmd::Scope(6), &["ctrl-7", "cmd-7"]), (Cmd::Scope(7), &["ctrl-8", "cmd-8"]), (Cmd::Scope(8), &["ctrl-9", "cmd-9"]),
    ] },
    Set { name: "gmail", label: "Gmail", about: mark("As Gmail has them."), keys: &[
        (Cmd::Trash, &["#", "backspace", "delete", "cmd-backspace"]), (Cmd::Snooze, &["b"]), (Cmd::Mute, &["m"]), (Cmd::Label, &["l"]), (Cmd::Categorize, &["t"]), (Cmd::Summarize, &["shift-m"]),
        (Cmd::ToggleRead, &[]), (Cmd::MarkRead, &["shift-i"]), (Cmd::MarkUnread, &["shift-u"]), (Cmd::MoveToInbox, &[]), (Cmd::Unread, &[]), (Cmd::Back, &["u", "escape"]),
        (Cmd::MarkAll, &["* a", "cmd-a"]), (Cmd::GoSnoozed, &["g b"]), (Cmd::GoArchive, &["g a", "g e"]), (Cmd::GoTrash, &["g #"]), (Cmd::GoSpam, &["g !"]),
    ] },
];
pub fn set(name: &str) -> &'static Set { SETS.iter().find(|s| s.name == name).unwrap_or(&SETS[0]) }

/// The keys a row has while the user changes nothing. A sign that this keyboard has no
/// key for moves to where macOS puts it in menus; without ⌘ it is found by what is typed.
fn given(row: &Row, name: &str, layout: &HashMap<char, char>) -> Vec<String> {
    let raw = match row.what { What::Cmd(c) => set(name).keys.iter().find(|k| k.0 == c).map(|k| k.1.iter().map(|k| k.to_string()).collect()), _ => None }.unwrap_or_else(|| row.usual.clone());
    raw.iter().filter_map(|k| tidy(k)).filter(|k| MAC || !k.contains("ctrl-")).map(|k| {
        let (m, c) = split(&k);
        match c.chars().next().filter(|_| c.chars().count() == 1 && m.contains("cmd-") && !k.contains(' ')).and_then(|c| layout.get(&c)) { Some(to) => format!("{m}{to}"), None => k }
    }).collect()
}

/// Every key as it is now. The user's own win; a usual key is only there while it is free,
/// so that a command added by a new version takes nothing away.
pub fn resolve(rows: &[Row], saved: &Saved, layout: &HashMap<char, char>) -> Map {
    let mut taken: Vec<(String, String)> = vec![];
    let mut out = Map::new();
    let mut take = |row: &Row, keys: Vec<String>| -> Vec<String> {
        let mut kept: Vec<String> = vec![];
        for k in keys {
            let spots = row.spots(&k);
            if kept.contains(&k) || matches!(judge(row, &k), Verdict::No(_)) || taken.iter().any(|t| overlap(&t.1, &k) && spots.iter().any(|s| meet(s, &t.0))) { continue }
            kept.push(k);
        }
        for k in &kept { for s in row.spots(k) { taken.push((s.to_string(), k.clone())) } }
        kept
    };
    let known = |id: &str| rows.iter().find(|r| r.id == id).cloned().unwrap_or_else(|| Row::entry(id, "", ""));
    for (id, keys) in &saved.own { let r = known(id); let k = take(&r, keys.iter().filter_map(|k| tidy(k)).collect()); out.insert(id.clone(), k); }
    for r in rows.iter().filter(|r| !saved.own.contains_key(&r.id)) { let k = take(r, given(r, &saved.set, layout)); out.insert(r.id.clone(), k); }
    out
}

// ------------------------------------------------------------ what is asked

pub fn of(id: &str) -> Vec<String> { LIVE.with_borrow(|l| l.map.get(id).cloned().unwrap_or_default()) }
/// The first key of something, as it is shown, or nothing.
pub fn label(id: &str) -> String { of(id).first().map(|k| pretty(k)).unwrap_or_default() }
/// "Bold  ⌘B", or only "Bold".
pub fn tip(text: &str, id: &str) -> String { let k = label(id); if k.is_empty() { text.to_string() } else { format!("{text}  {k}") } }
pub fn saved() -> Saved { LIVE.with_borrow(|l| l.saved.clone()) }
pub fn rows() -> Vec<Row> { LIVE.with_borrow(|l| l.rows.clone()) }
#[cfg(target_os = "macos")]
/// What a menu of macOS wants to know: the sign, and ⌘, ⌃, ⌥, ⇧. A sequence cannot be shown there.
pub fn for_menu(cmd: Cmd) -> Option<(String, [bool; 4])> {
    let k = of(&id(cmd)).into_iter().find(|k| !k.contains(' '))?;
    let (m, c) = split(&k);
    let sign = match c { "backspace" => "\u{8}", "delete" => "\u{7f}", "enter" => "\r", "escape" => "\u{1b}", "tab" => "\t", "space" => " ", "up" => "\u{f700}", "down" => "\u{f701}", "left" => "\u{f702}", "right" => "\u{f703}", c if c.chars().count() == 1 => c, _ => return None };
    Some((sign.to_string(), ["cmd-", "ctrl-", "alt-", "shift-"].map(|x| m.contains(x))))
}

/// Who else has a key that would answer to this one, with that key.
pub fn others(row: &Row, keys: &str) -> Vec<(String, String)> {
    let (all, map) = LIVE.with_borrow(|l| (l.rows.clone(), l.map.clone()));
    let spots = row.spots(keys);
    map.iter().filter(|(id, _)| **id != row.id).flat_map(|(id, ks)| {
        let r = all.iter().find(|r| r.id == *id).cloned().unwrap_or_else(|| Row::entry(id.clone(), "", ""));
        ks.iter().filter(|k| overlap(k, keys) && r.spots(k).iter().any(|a| spots.iter().any(|b| meet(a, b)))).map(|k| (id.clone(), k.clone())).collect::<Vec<_>>()
    }).collect()
}

/// What would be different, as (id, keys now, keys then). Another order is not.
pub fn differences(to: &Saved) -> Vec<(String, Vec<String>, Vec<String>)> {
    LIVE.with_borrow(|l| {
        let then = resolve(&l.rows, to, &l.layout);
        let mut ids: Vec<&String> = l.map.keys().chain(then.keys()).collect();
        ids.sort_by_key(|id| (l.rows.iter().position(|r| r.id == **id).unwrap_or(usize::MAX), id.to_string()));
        ids.dedup();
        ids.into_iter().map(|id| (id.clone(), l.map.get(id).cloned().unwrap_or_default(), then.get(id).cloned().unwrap_or_default())).filter(|x| x.1.len() != x.2.len() || x.1.iter().any(|k| !x.2.contains(k))).collect()
    })
}
pub fn usual(row: &Row) -> Vec<String> { LIVE.with_borrow(|l| given(row, &l.saved.set, &l.layout)) }

/// This command gets exactly these keys, and whoever had them loses them.
pub fn give(row: &Row, keys: Vec<String>) -> Saved {
    let mut s = saved();
    s.own.remove(&row.id);
    for (id, had) in s.own.iter_mut() {
        let spots = LIVE.with_borrow(|l| l.rows.iter().find(|r| r.id == *id).cloned()).unwrap_or_else(|| Row::entry(id.clone(), "", ""));
        had.retain(|h| !keys.iter().any(|k| overlap(h, k) && spots.spots(h).iter().any(|a| row.spots(k).iter().any(|b| meet(a, b)))));
    }
    if keys != usual(row) { s.own.insert(row.id.clone(), keys); }
    s
}

// ---------------------------------------------------------------- at work

/// Call once, after the views have bound their keys. `theirs` were there before those.
pub fn start(theirs: usize, store: Store, cx: &mut App) {
    let base: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
    // What cannot be read counts as unchanged, and is only replaced once the user changes something.
    let saved = store.setting::<Saved>(SETTING).unwrap_or_else(|e| { log::warn!("the shortcuts could not be read: {e}"); None }).unwrap_or_default().renamed();
    let (theirs, ours) = base.split_at(theirs.min(base.len()));
    let mut rows = commands();
    rows.extend(bound(ours));
    let base = theirs.iter().chain(ours.iter().filter(|b| b.action().name() == "palette::Leave")).cloned().collect();
    LIVE.with_borrow_mut(|l| *l = Live { saved, rows, base, store: Some(store), ..Default::default() });
    use_now(cx);
    cx.on_keyboard_layout_change(use_now).detach();
}

pub fn change(to: Saved, cx: &mut App) -> ugot_core::Result<()> {
    let store = LIVE.with_borrow(|l| l.store.clone());
    if let Some(s) = store { s.set_setting(SETTING, &to)? }
    LIVE.with_borrow_mut(|l| l.saved = to);
    use_now(cx);
    Ok(())
}

fn use_now(cx: &mut App) {
    let layout = cx.keyboard_mapper().get_key_equivalents().map(|m| m.iter().map(|(a, b)| (*a, *b)).collect()).unwrap_or_default();
    let keys = LIVE.with_borrow_mut(|l| {
        l.layout = layout;
        l.map = resolve(&l.rows, &l.saved, &l.layout);
        let mut keys: Vec<KeyBinding> = l.base.clone();
        let mut add = |key: &str, action: Box<dyn Action>, on: Option<Rc<KeyBindingContextPredicate>>| for key in native(key) { match KeyBinding::load(&key, action.boxed_clone(), on.clone(), false, None, cx) { Ok(b) => keys.push(b), Err(e) => log::warn!("shortcut left out: {e}") } };
        let at = |s: &str| KeyBindingContextPredicate::parse(s).ok().map(Rc::new);
        for (id, of) in &l.map {
            let row = l.rows.iter().find(|r| r.id == *id).cloned().unwrap_or_else(|| Row::entry(id.clone(), "", ""));
            for k in of {
                match &row.what {
                    What::Cmd(c) => for on in row.spots(k) { add(k, if page_first(*c, k) { Box::new(DoAfterPage(*c)) } else { Box::new(Do(*c)) }, at(on)) },
                    What::Entry => add(k, Box::new(DoEntry(id.clone())), at(row.spots(k)[0])),
                    What::Bound(a, on) => for p in on { add(k, a.boxed_clone(), p.clone()) },
                }
            }
        }
        // The key that opened the palette closes it.
        for k in l.map.get("palette").into_iter().flatten().filter(|k| !types(k)) { add(k, Box::new(crate::views::palette::Leave), at("Palette > Input")) }
        keys
    });
    cx.clear_key_bindings();
    cx.bind_keys(keys);
    crate::menus(cx);
    cx.refresh_windows();
}
/// Scrolling and selecting text in a message are the page's own, if it wants the key.
fn page_first(cmd: Cmd, key: &str) -> bool {
    matches!((cmd, key), (Cmd::MarkAll, "cmd-a") | (Cmd::PageDown, "space") | (Cmd::PageUp, "shift-space") | (Cmd::MarkUp, "shift-up") | (Cmd::MarkDown, "shift-down") | (Cmd::First, "home") | (Cmd::Last, "end"))
}

// ----------------------------------------------------------------- as a file

#[derive(Serialize, Deserialize)]
struct File { #[serde(alias = "courier_shortcuts")] ugot_shortcuts: u32, #[serde(flatten)] saved: Saved }
pub fn export() -> String { serde_json::to_string_pretty(&File { ugot_shortcuts: 1, saved: saved() }).unwrap_or_default() }
/// What a file says, and how many of its keys can not be used here.
pub fn import(text: &str) -> Result<(Saved, usize), String> {
    let f: File = serde_json::from_str(text).map_err(|_| t!("This is not a file with Ugot shortcuts.").to_string())?;
    let f = File { saved: f.saved.renamed(), ..f };
    if f.ugot_shortcuts != 1 { return Err(t!("This file is from a newer Ugot.").into()) }
    if !f.saved.set.is_empty() && set(&f.saved.set).name != f.saved.set || f.saved.own.len() > 2000 { return Err(t!("This file names a set of shortcuts that is not known here.").into()) }
    let asked: usize = f.saved.own.values().map(|k| k.len()).sum();
    let map = LIVE.with_borrow(|l| resolve(&l.rows, &f.saved, &l.layout));
    let own: BTreeMap<_, _> = f.saved.own.keys().map(|id| (id.clone(), map.get(id).cloned().unwrap_or_default())).collect();
    let used: usize = own.values().map(|k| k.len()).sum();
    Ok((Saved { set: f.saved.set, own }, asked - used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn row(id: &str) -> Row { commands().into_iter().find(|r| r.id == id).unwrap() }
    fn own(o: &[(&str, &[&str])]) -> Saved { Saved { set: String::new(), own: o.iter().map(|(i, k)| (i.to_string(), k.iter().map(|k| k.to_string()).collect())).collect() } }

    #[test]
    fn no_key_of_a_set_does_two_things_or_is_lost() {
        let rows = commands();
        for s in SETS {
            let map = resolve(&rows, &Saved { set: s.name.into(), ..Default::default() }, &HashMap::new());
            for r in &rows { assert_eq!(map[&r.id], given(r, s.name, &HashMap::new()), "{} in {}", r.id, s.label) }
            for (c, k) in s.keys { assert_eq!(k.iter().filter_map(|k| tidy(k)).count(), k.len(), "{c:?}"); assert!(rows.iter().any(|r| r.id == id(*c))) }
        }
        let mut ids: Vec<_> = rows.iter().map(|r| &r.id).collect();
        ids.sort(); ids.dedup();
        assert_eq!(ids.len(), rows.len());
    }
    #[test]
    fn own_keys_win_and_new_ones_only_take_what_is_free() {
        let rows = commands();
        let map = |s: &Saved| resolve(&rows, s, &HashMap::new());
        let m = map(&own(&[("archive", &["y", "e"]), ("script Tidy", &["cmd-shift-t"])]));
        assert_eq!((m["archive"].join(), m["switch"].len(), m["script Tidy"].join()), ("y,e".into(), 0, "cmd-shift-t".into()));
        // "g" alone would never let "g i" begin.
        let m = map(&own(&[("snooze", &["g"])]));
        assert!(m["go-inbox"].is_empty() && m["first"] == ["home"] && m["last"] == ["shift-g", "end"]);
        // Nonsense, by hand or from a newer version, is left out.
        let m = map(&own(&[("archive", &["hyper-q", "", "a b c d", "cmd-c", "ctrl-space", "w"]), ("star", &["w"])]));
        assert_eq!((m["archive"].join(), m["star"].len()), ("w".into(), 0));
        assert_eq!(map(&own(&[("nothing-such", &["q"])]))["archive"], ["e"]);
    }
    trait Join { fn join(&self) -> String; }
    impl Join for Vec<String> { fn join(&self) -> String { self.as_slice().join(",") } }

    #[test]
    fn keys_are_written_one_way() {
        assert_eq!(tidy("shift-cmd-K").as_deref(), Some("cmd-shift-k"));
        assert_eq!((tidy("G i").as_deref(), tidy("cmd--").as_deref(), tidy("ñ").as_deref()), (Some("shift-g i"), Some("cmd--"), Some("ñ")));
        assert_eq!([tidy("cmd-"), tidy("shift"), tidy("cmd-foo"), tidy("")], [None, None, None, None]);
        if !MAC { assert_eq!((pretty("cmd-shift-k"), pretty("g i"), pretty("cmd--"), pretty("cmd-alt-f5"), pretty("ñ")), ("Ctrl+Shift+K".into(), "G then I".into(), "Ctrl+-".into(), "Ctrl+Alt+F5".into(), "Ñ".into())) } else { assert_eq!((pretty("cmd-shift-k"), pretty("g i"), pretty("cmd--"), pretty("ctrl-alt-f5"), pretty("ñ")), ("⇧⌘K".into(), "G then I".into(), "⌘-".into(), "⌃⌥F5".into(), "Ñ".into())) }
        let k = |key: &str, ch: Option<&str>, alt: bool| stroke(&Keystroke { modifiers: Modifiers { alt, ..Default::default() }, key: key.into(), key_char: ch.map(Into::into) });
        // # on a Spanish keyboard, and the ⌥S that types ß.
        assert_eq!((k("3", Some("#"), true).as_deref(), k("s", Some("ß"), true).as_deref(), k("shift", None, false)), (Some("#"), Some("alt-s"), None));
    }
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn ctrl_stands_for_command() {
        let k = |key: &str, control, platform| stroke(&Keystroke { modifiers: Modifiers { control, platform, ..Default::default() }, key: key.into(), key_char: None });
        assert_eq!((k("K", true, false).as_deref(), k("k", false, true).as_deref()), (Some("cmd-k"), Some("ctrl-k")));
        assert_eq!(native("cmd-shift-k")[0], "ctrl-shift-k");
        assert_eq!(native("cmd-shift-7").len(), if cfg!(target_os = "linux") { 2 } else { 1 });
        // AltGr and 2 on a Spanish keyboard.
        assert_eq!(stroke(&Keystroke { modifiers: Modifiers { control: true, alt: true, ..Default::default() }, key: "2".into(), key_char: Some("@".into()) }).as_deref(), Some("@"));
    }
    #[test]
    fn a_spanish_keyboard_reaches_every_key() {
        let layout: HashMap<char, char> = [('\\', '¿'), ('/', '\''), ('=', '*')].into();
        let m = resolve(&commands(), &Saved::default(), &layout);
        assert_eq!((&m["sidebar"], &m["search"], m["larger"][1].as_str()), (&vec!["cmd-¿".to_string()], &row("search").usual, "cmd-+"));
        // What the user pressed on it stays what they pressed.
        assert_eq!(resolve(&commands(), &own(&[("sidebar", &["cmd-/"])]), &layout)["sidebar"], ["cmd-/"]);
    }
    #[test]
    fn keys_that_would_break_typing_are_refused() {
        let no = |id: &str, k: &str| matches!(judge(&row(id), k), Verdict::No(_));
        assert!(no("archive", "cmd-c") && no("palette", "cmd-z") && no("palette", "cmd-left") && no("archive", if MAC { "cmd-tab" } else { "alt-tab" }) && no("archive", if MAC { "g cmd-space" } else { "g ctrl-l" }));
        assert!(!no("archive", "w") && !no("mark-all", "cmd-a") && !no("undo", "cmd-z") && !no("trash", "cmd-backspace"));
        // A letter for a command that works everywhere only works in the list.
        assert_eq!((row("palette").spots("w"), row("palette").spots("cmd-w"), row("archive").spots("cmd-e")), (vec!["Mail", "Calendar"], vec!["Ugot"], vec!["Mail"]));
        assert!(matches!(judge(&row("palette"), if MAC { "ctrl-k" } else { "cmd-alt-q" }), Verdict::Warn(_)));
    }
    #[test]
    fn a_file_is_read_with_care() {
        let (s, bad) = import(r#"{"ugot_shortcuts":1,"set":"gmail","own":{"archive":["y","cmd-c","nonsense-key"]}}"#).unwrap();
        assert_eq!((s.set.as_str(), &s.own["archive"], bad), ("gmail", &vec!["y".to_string()], 2));
        let (old, _) = import(r#"{"courier_shortcuts":1,"set":"gmail","own":{"courier::Quit":[]}}"#).unwrap();
        assert!(old.own.contains_key("ugot::Quit"));
        assert!(import("{}").is_err() && import("[1]").is_err() && import(r#"{"ugot_shortcuts":2}"#).is_err() && import(r#"{"ugot_shortcuts":1,"set":"vim"}"#).is_err());
    }
    #[gpui_kit::test]
    fn everything_bound_is_listed_and_changes_at_once(cx: &mut TestAppContext) {
        let store = Store::open_in_memory().unwrap();
        store.set_setting(SETTING, &vec![1, 2, 3]).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            let theirs = cx.key_bindings().borrow().bindings().len();
            crate::bind_all(cx);
            let before = cx.key_bindings().borrow().bindings().len();
            start(theirs, store.clone(), cx);
            // A broken setting means the usual keys, and none of them got lost.
            assert_eq!(saved(), Saved::default());
            let after = cx.key_bindings().borrow().bindings().len();
            assert!(after >= before, "{after} of {before}");
            let all = rows();
            for r in &all { assert_eq!(of(&r.id), given(r, "", &HashMap::new()), "{}", r.id); assert!(!r.label.is_empty()) }
            for id in ["composer::Bold", "composer::SendNow", "palette::Down", "person::Close", "recipients::Take", "find::Do", "ugot::Quit", "line-9"] { assert!(all.iter().any(|r| r.id == id), "{id}") }
            let bold = all.iter().find(|r| r.id == "composer::Bold").unwrap();
            assert!(matches!(judge(bold, "b"), Verdict::No(_)) && matches!(judge(bold, "cmd-e"), Verdict::Fine));
            assert_eq!(others(bold, "cmd-k"), [("palette".to_string(), "cmd-k".to_string())]);
            // Taking a key, and giving it back.
            let archive = all.iter().find(|r| r.id == "archive").unwrap();
            change(give(archive, vec!["y".into()]), cx).unwrap();
            assert_eq!((label("archive"), label("switch")), ("Y".into(), "".into()));
            assert_eq!(store.setting::<Saved>(SETTING).unwrap(), Some(saved()));
            assert!(cx.key_bindings().borrow().bindings_for_action(&Do(Cmd::Archive)).all(|b| b.keystrokes()[0].key() == "y"));
            change(give(archive, usual(archive)), cx).unwrap();
            assert_eq!((saved(), label("switch")), (Saved::default(), "Y".into()));
            for s in SETS { assert_eq!(differences(&Saved { set: s.name.into(), ..Default::default() }).is_empty(), s.keys.is_empty()) }
        });
    }
}
