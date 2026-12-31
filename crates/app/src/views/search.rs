//! The search field: chips for what is set, suggestions, the filters, and what the list says around the mail that was found.
//!
//! Typed operators and chips are the same: `Hunt::chips` and the words in the field together are `Ugot::query`.
//! What is only on a mail server is in `far.rs`.

use super::far::Far;
use super::menu::item;
use crate::app::{Place, Scope, Ugot};
use crate::commands::Cmd;
use crate::theme::px;
use chrono::Datelike;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use ugot_core::actions::Action as Act;
use ugot_core::format;
use ugot_core::lang::mark;
use ugot_core::search::{Ago, Counts, Date, Hit, Kind, Look, Part, Place as In, Query, Unit, What};
use ugot_core::{now_ms, when, Role, ThreadSummary, View};

actions!(searching, [Up, Down, Take, Fill, Erase, Before, After, Shut]);
pub fn bind(cx: &mut App) {
    let c = Some("SearchField > Input");
    cx.bind_keys([KeyBinding::new("up", Up, c), KeyBinding::new("down", Down, c), KeyBinding::new("enter", Take, c), KeyBinding::new("tab", Fill, c), KeyBinding::new("backspace", Erase, c),
        KeyBinding::new("left", Before, c), KeyBinding::new("right", After, c), KeyBinding::new("escape", Shut, c), KeyBinding::new("escape", Shut, Some("Filters")), KeyBinding::new("escape", Shut, Some("Filters > Input"))]);
}

/// How many conversations are listed at first.
const STEP: usize = 200;
/// So many get the text around what was found.
const EXCERPTS: usize = 30;
/// Searches that are remembered. Only here: no other device is told.
const KEPT: usize = 8;
const RECENT: &str = "searches";

/// Where something was found, for its line.
pub struct Spot { pub view: View, place: Role, name: String, excerpt: Option<(SharedString, Vec<Range<usize>>)>, in_trash: usize, /// Opened from elsewhere, and not found by this search.
    guest: bool }
impl Spot {
    pub fn of(h: Hit) -> (ThreadSummary, Self) {
        let excerpt = h.excerpt.map(|pieces| {
            let (mut text, mut marks) = (String::new(), vec![]);
            for (piece, hit) in pieces { let from = text.len(); text.push_str(&piece); if hit { marks.push(from..text.len()) } }
            (text.into(), marks)
        });
        (h.thread, Self { view: h.view, place: h.place, name: h.place_name, excerpt, in_trash: h.in_trash, guest: false })
    }
    pub fn guest(view: View) -> Self { Self { guest: true, ..Self::now_in(view) } }
    /// Just moved there.
    pub fn now_in(view: View) -> Self {
        let place = match view { View::Trash => Role::Trash, View::Spam => Role::Spam, _ => Role::Inbox };
        Self { view, place, name: place.name().unwrap_or_default().into(), excerpt: None, in_trash: 0, guest: false }
    }
}

#[derive(Default)]
pub struct Hunt {
    chips: Vec<Part>,
    /// The chip that the arrow keys have come to.
    on: Option<usize>,
    /// All of the query.
    pub asked: Query,
    /// Everywhere, although it was started in a folder or an account.
    pub wide: bool,
    /// The account counts but the place does not: a command asks for somebody's mail, and the user happens to be in Trash.
    pub anywhere: bool,
    pub spots: HashMap<i64, Spot>,
    pub counts: Counts,
    /// Listed because they were unread, and read since.
    pub kept: HashSet<i64>,
    most: usize,
    ideas: Vec<Idea>, at: Option<usize>, open: bool,
    panel: Option<Panel>,
    pub(super) far: Far,
}
impl Hunt {
    /// Another question. Asking the servers for the last one ends.
    pub fn again(&mut self) { self.kept.clear(); self.most = 0; self.far = Far::default(); }
    pub fn leave(&mut self) { *self = Self { panel: self.panel.take(), ..Self::default() } }
    pub fn wants_unread(&self) -> bool { self.asked.parts.iter().any(|p| !p.not && p.what == What::Unread) }
    pub fn count(&mut self, view: View, by: isize) { let n = match view { View::Trash => &mut self.counts.trash, View::Spam => &mut self.counts.spam, _ => &mut self.counts.mail }; *n = n.saturating_add_signed(by) }
}
/// Whether a query looks there at all.
pub fn reaches(q: &Query, view: View) -> bool {
    let mut places = q.places().filter(|p| !matches!(p, In::Folder(_))).peekable();
    places.peek().is_none() || places.any(|p| match p { In::Anywhere => true, In::Trash => view == View::Trash, In::Spam => view == View::Spam, _ => view == View::Archive })
}

/// A line of the list in a search. What is no mail is low, see [`Ugot::tall`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Line { Row(usize), /// Above what was found in Trash or Spam.
    Head(View), /// More was found there than is listed.
    More(View), /// So many are in Spam, and not listed.
    Spam, /// Only one folder or account was searched.
    Narrow, /// Nothing is here, but the servers were asked too.
    Nothing, /// The servers can be asked.
    Ask, /// How it goes with one of them, a message found there, and that there are more.
    Server(usize), Far(usize, usize), FarMore(usize), /// Those that found nothing.
    Quiet }
/// A line that only says something, and one with a reason under it.
const LOW: f32 = 30.;
const REASON: f32 = 46.;

/// Something to choose under the field.
#[derive(Clone)]
struct Idea { icon: IconName, label: String, hint: String, does: Does }
#[derive(Clone)]
enum Does { /// In place of the word being typed.
    Add(Part), Write(&'static str), /// A search from before.
    All(String), Forget, Filters }

/// The filters that are typed. The others are read from the chips.
struct Panel { fields: Vec<(Field, Entity<InputState>)>, _subs: Vec<Subscription> }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Field { From, To, Subject, Without, Since, Until }
const FIELDS: [Field; 6] = [Field::From, Field::To, Field::Subject, Field::Without, Field::Since, Field::Until];
impl Field {
    fn label(self) -> &'static str { match self { Field::From => t!("From"), Field::To => t!("To"), Field::Subject => t!("Subject"), Field::Without => t!("Without the words"), Field::Since => t!("Since||a day"), Field::Until => t!("Before||a day") } }
    fn id(self) -> &'static str { match self { Field::From => "filter-from", Field::To => "filter-to", Field::Subject => "filter-subject", Field::Without => "filter-without", Field::Since => "filter-since", Field::Until => "filter-before" } }
    fn owns(self, p: &Part) -> bool { match (self, &p.what) { (Field::From, What::From(_)) | (Field::To, What::To(_)) | (Field::Subject, What::Subject(_)) | (Field::Since, What::After(_)) | (Field::Until, What::Before(_)) => true, (Field::Without, What::Word(_)) => p.not, _ => false } }
    /// What is typed here, as parts. `None` if it makes no sense.
    fn read(self, v: &str) -> Option<Vec<Part>> {
        let v = v.trim();
        if v.is_empty() { return Some(vec![]) }
        if self == Field::Without { return Some(Query::read(v).parts.into_iter().filter_map(|p| match p.what { What::Word(w) => Part::new(true, What::Word(w)), _ => None }).collect()) }
        let (not, text) = match v.strip_prefix('-') { Some(r) => (true, r.trim()), None => (false, v) };
        let what = match self {
            Field::From => What::From(text.into()), Field::To => What::To(text.into()), Field::Subject => What::Subject(text.into()),
            _ => { let d = date(text)?; if self == Field::Since { What::After(d) } else { What::Before(d) } }
        };
        Some(Part::new(not, what).into_iter().collect())
    }
    /// As it would be typed. A field holds one of its kind; what was typed beside it stays a chip.
    fn write(self, chips: &[Part]) -> String {
        let not = |p: &Part| if p.not { "-" } else { "" };
        let mut mine = chips.iter().filter(|p| self.owns(p));
        if self == Field::Without { return mine.map(|p| Part { not: false, what: p.what.clone() }.to_string()).collect::<Vec<_>>().join(" ") }
        mine.next_back().map_or(String::new(), |p| match &p.what { What::From(v) | What::To(v) | What::Subject(v) => format!("{}{v}", not(p)), What::After(d) | What::Before(d) => format!("{}{d}", not(p)), _ => String::new() })
    }
}
/// As after `before:`, or as people write a day.
fn date(v: &str) -> Option<Date> {
    match Query::read(&format!("on:{}", v.replace(' ', "-"))).parts.pop().map(|p| p.what) { Some(What::On(d)) => Some(d), _ => when::day(v, now_ms(), when::Where::Field).map(Date::Day) }
}

fn is_quote(c: char) -> bool { matches!(c, '"' | '“' | '”' | '„' | '«' | '»') }
/// Where the word begins that is still being typed, or the end.
fn unfinished(s: &str) -> usize {
    let mut i = 0;
    loop {
        let start = s.len() - s[i..].trim_start().len();
        let t = &s[start..];
        if t.is_empty() { return start }
        let body = t.strip_prefix('-').unwrap_or(t);
        let value = body.find(|c: char| matches!(c, ':' | '：') || c.is_whitespace() || is_quote(c)).and_then(|k| body[k..].strip_prefix([':', '：'])).unwrap_or(body);
        let rest = match value.strip_prefix(is_quote) { Some(r) => r.split_once(is_quote).map(|x| x.1), None => value.find(char::is_whitespace).map(|k| &value[k..]) };
        match rest { Some(r) => i = s.len() - r.len(), None => return start }
    }
}
/// Everything but the words that are looked for.
fn is_chip(p: &Part) -> bool { p.not || !matches!(p.what, What::Word(_)) }
fn apart(q: &str) -> (Vec<Part>, String) { let (chips, words) = Query::read(q).parts.into_iter().partition(is_chip); (chips, Query { parts: words }.to_string()) }
/// What is typed out becomes a chip, and the rest stays. `None` if nothing does.
fn take_chips(typed: &str) -> Option<(Vec<Part>, String)> {
    let cut = unfinished(typed);
    let (chips, mut left) = apart(&typed[..cut]);
    if chips.is_empty() { return None }
    if !left.is_empty() { left.push(' ') }
    Some((chips, left + &typed[cut..]))
}
/// Whether it is left out, and the operator with its value, if it is one.
fn operator(token: &str) -> (bool, Option<(&str, &str)>) {
    let (not, t) = match token.strip_prefix('-') { Some(r) => (true, r), None => (false, token) };
    (not, t.split_once([':', '：']).map(|(op, v)| (op, v.trim_matches(is_quote))))
}
/// What follows the operator, such as `trash` of `in:trash`.
fn value(w: &What) -> String { let s = Part { not: false, what: w.clone() }.to_string(); s.split_once(':').map_or(s.clone(), |x| x.1.trim_matches('"').to_string()) }

fn kinds() -> [(Kind, &'static str); 9] {
    [(Kind::Pdf, "PDF"), (Kind::Image, t!("Pictures")), (Kind::Document, t!("Documents")), (Kind::Sheet, t!("Spreadsheets")), (Kind::Slides, t!("Slides||a presentation")), (Kind::Video, t!("Videos")), (Kind::Audio, t!("Sound files")), (Kind::Archive, t!("Zip files")), (Kind::Invitation, t!("Invitations"))]
}
const PLACES: [(In, Role); 5] = [(In::Inbox, Role::Inbox), (In::Sent, Role::Sent), (In::Archive, Role::Archive), (In::Trash, Role::Trash), (In::Spam, Role::Spam)];
const SIZES: [u64; 4] = [1 << 20, 5 << 20, 10 << 20, 25 << 20];
/// Offered while a word is typed, with what it is called.
const OPERATORS: &[(&str, &str)] = &[("from:", mark("Mail from…")), ("to:", mark("Mail to…")), ("with:", mark("Mail with somebody…")), ("subject:", mark("Words in the subject…")), ("in:", mark("In a folder…")), ("has:", mark("Attachments of a kind…")), ("filename:", mark("Name of a file…")),
    ("before:", mark("Before a day…")), ("after:", mark("Since a day…")), ("on:", mark("On a day, in a month or year…")), ("older:", mark("Older than…")), ("newer:", mark("Newer than…")), ("larger:", mark("Larger than…")), ("is:", mark("Unread, starred or from VIPs…")), ("account:", mark("In one account…"))];
fn ranges() -> Vec<(String, What)> {
    let year = format::local(now_ms()).year();
    let newer = |n, unit| { let a = Ago { n, unit }; (last(a), What::Newer(a)) };
    vec![(t!("Today").into(), What::On(Date::Today)), newer(7, Unit::Days), newer(30, Unit::Days), newer(6, Unit::Months), (year.to_string(), What::On(Date::Year(year))), ((year - 1).to_string(), What::On(Date::Year(year - 1)))]
}
fn is_date(w: &What) -> bool { matches!(w, What::Before(_) | What::After(_) | What::On(_) | What::Older(_) | What::Newer(_)) }
fn is_size(w: &What) -> bool { matches!(w, What::Larger(_)) }
fn is_folder(w: &What) -> bool { matches!(w, What::In(In::Folder(_))) }
fn last(a: Ago) -> String { match a.unit { Unit::Days => n!(a.n as usize, "Last day", "Last {n} days"), Unit::Weeks => n!(a.n as usize, "Last week", "Last {n} weeks"), Unit::Months => n!(a.n as usize, "Last month", "Last {n} months"), Unit::Years => n!(a.n as usize, "Last 12 months", "Last {n} years") } }
fn older(a: Ago) -> String { match a.unit { Unit::Days => n!(a.n as usize, "Older than a day", "Older than {n} days"), Unit::Weeks => n!(a.n as usize, "Older than a week", "Older than {n} weeks"), Unit::Months => n!(a.n as usize, "Older than a month", "Older than {n} months"), Unit::Years => n!(a.n as usize, "Older than a year", "Older than {n} years") } }
fn date_text(d: Date) -> String {
    let at = |d: chrono::NaiveDate, how| format::write_there(d.into(), how);
    match d { Date::Year(y) => y.to_string(), Date::Month(y, m) => chrono::NaiveDate::from_ymd_opt(y, m, 1).map_or(d.to_string(), |d| at(d, format::MONTH_AND_YEAR)), Date::Day(d) => at(d, format::DAY_AND_YEAR), Date::Today => t!("Today").into(), Date::Yesterday => t!("Yesterday").into() }
}

impl Ugot {
    // ------------------------------------------------------- what is asked

    fn bin_here(&self) -> Option<In> {
        match self.place { Place::Mail(View::Trash) => Some(In::Trash), Place::Mail(View::Spam) => Some(In::Spam), Place::Mail(View::Sent) => Some(In::Sent), _ => None }.filter(|_| !self.hunt.anywhere)
    }
    fn folder_here(&self) -> Option<&ugot_core::UserFolder> { self.folder().filter(|_| !self.hunt.anywhere) }
    /// The folder or the account a search was started in. What was typed goes before it.
    pub(crate) fn narrow(&self) -> Option<String> {
        let place = if self.hunt.asked.places().next().is_some() { None } else { self.folder_here().map(|f| f.leaf().to_string()).or_else(|| { let p = self.bin_here()?; PLACES.iter().find(|x| x.0 == p)?.1.name().map(Into::into) }) };
        let account = if self.accounts.len() < 2 || self.names_account() { None } else {
            match self.scope { Scope::All => None, Scope::Group(g) => self.group(g).map(|g| g.name.clone()), Scope::Account(id) => self.accounts.iter().find(|a| a.id == id).map(|a| a.title().to_string()) }
        };
        // A folder is in one account anyway.
        match (place, account) { (Some(p), Some(a)) if self.folder_here().is_none() => Some(format!("{p} · {a}")), (p, a) => p.or(a) }
    }
    fn names_account(&self) -> bool { self.hunt.asked.parts.iter().any(|p| !p.not && matches!(p.what, What::Account(_))) }
    /// The question with all that narrows it, but the folder as its number.
    fn within(&self) -> (Query, Option<Vec<i64>>, Option<&ugot_core::UserFolder>) {
        let mut q = self.hunt.asked.clone();
        if self.hunt.wide { return (q, None, None) }
        let accounts = if self.names_account() { None } else { self.ids(&self.scope) };
        if q.places().next().is_some() || q.is_empty() { return (q, accounts, None) }
        q.parts.extend(self.bin_here().map(|p| Part { not: false, what: What::In(p) }));
        (q, accounts, self.folder_here())
    }
    pub(crate) fn question(&self) -> Look {
        let (mut query, accounts, folder) = self.within();
        // As with the button: what is read now stays in the list until another question.
        if self.hunt.wants_unread() {
            query.parts.retain(|p| p.not || p.what != What::Unread);
            if query.is_empty() { query.parts.push(Part { not: true, what: What::In(In::Spam) }) }
        }
        Look { query, accounts, folder: folder.map(|f| f.id), unread: self.kept(), limit: STEP + self.hunt.most, excerpts: EXCERPTS }
    }
    /// The same for a mail server, which knows folders by their names.
    pub(super) fn far_look(&self) -> (Query, Option<Vec<i64>>) {
        let (mut q, accounts, folder) = self.within();
        q.parts.extend(folder.map(|f| Part { not: false, what: What::In(In::Folder(f.name.clone())) }));
        if self.only_unread.is_some() && !self.hunt.wants_unread() { q.parts.push(Part { not: false, what: What::Unread }) }
        (q, accounts)
    }
    pub(crate) fn placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match self.narrow().filter(|_| !self.hunt.wide) { Some(n) => t!("Search in {}", n), None => t!("Search all mail").into() };
        self.search.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
    }
    fn whole(&self, cx: &App) -> String {
        let words = self.search.read(cx).value().trim().to_string();
        let chips = Query { parts: self.hunt.chips.clone() }.to_string();
        if chips.is_empty() || words.is_empty() { chips + &words } else { format!("{chips} {words}") }
    }
    /// As if it had been typed, without searching yet.
    pub(crate) fn put_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (chips, words) = apart(query);
        self.hunt.chips = chips;
        self.write(words, usize::MAX, window, cx);
        self.query = self.whole(cx);
        self.hunt.asked = Query::read(&self.query);
        self.fill_filters(true, window, cx);
        self.placeholder(window, cx);
    }
    /// Text in the field, without being told of it.
    fn write(&self, text: String, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| {
            let focused = s.focus_handle(cx).is_focused(window);
            let at = text[..at.min(text.len())].encode_utf16().count() as u32;
            s.set_value(text, window, cx);
            // Moving the cursor takes the focus.
            if focused { s.set_cursor_position(gpui_kit::component::input::Position { line: 0, character: at }, window, cx) }
        });
    }
    /// The text in the field before and after the cursor.
    fn around_cursor(&self, cx: &App) -> (String, String) {
        let s = self.search.read(cx);
        let v = s.value();
        let at = (0..=s.cursor().min(v.len())).rev().find(|i| v.is_char_boundary(*i)).unwrap_or(0);
        (v[..at].into(), v[at..].into())
    }

    pub(crate) fn field_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (typed, rest) = self.around_cursor(cx);
        if let Some((chips, left)) = take_chips(&typed) {
            for c in chips { self.set_chip(c) }
            let at = left.len();
            self.write(left + rest.trim_start(), at, window, cx);
        }
        self.hunt.on = None;
        self.chips_changed(false, window, cx);
        self.suggest(cx);
    }
    /// The chips or the words are others now: ask again. `all`: also in the filter the user is in.
    fn chips_changed(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_filters(all, window, cx);
        let q = self.whole(cx);
        if q == self.query { return cx.notify() }
        self.typed(q, window, cx);
        self.placeholder(window, cx);
    }
    fn set_chip(&mut self, p: Part) {
        // A thing and its opposite find nothing.
        self.hunt.chips.retain(|c| c.what != p.what);
        self.hunt.chips.push(p);
    }
    fn remove_chip(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i < self.hunt.chips.len() { self.hunt.chips.remove(i); }
        self.hunt.on = self.hunt.on.filter(|_| !self.hunt.chips.is_empty()).map(|o| o.min(self.hunt.chips.len() - 1));
        self.chips_changed(true, window, cx);
    }
    /// Only this place, instead of any other.
    pub(crate) fn only_in(&mut self, p: In, window: &mut Window, cx: &mut Context<Self>) {
        self.hunt.chips.retain(|c| c.not || is_folder(&c.what) || !matches!(c.what, What::In(_)));
        self.set_chip(Part { not: false, what: What::In(p) });
        self.chips_changed(true, window, cx);
    }
    /// Off, on, and left out.
    fn turn(&mut self, what: What, window: &mut Window, cx: &mut Context<Self>) {
        match self.hunt.chips.iter().position(|c| c.what == what) {
            Some(i) if self.hunt.chips[i].not => { self.hunt.chips.remove(i); }
            Some(i) => self.hunt.chips[i].not = true,
            None => {
                // One kind of file at a time: all of them would have to be there.
                if let What::HasFile(_) = what { self.hunt.chips.retain(|c| c.not || !matches!(c.what, What::HasFile(_))) }
                self.hunt.chips.push(Part { not: false, what })
            }
        }
        self.chips_changed(true, window, cx);
    }
    /// One of several, of which only one makes sense.
    fn choose(&mut self, what: What, kin: fn(&What) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.hunt.chips.iter().any(|c| c.what == what && !c.not);
        self.hunt.chips.retain(|c| !kin(&c.what));
        if !was { self.hunt.chips.push(Part { not: false, what }) }
        self.chips_changed(true, window, cx);
    }

    /// Or only here again.
    pub(crate) fn search_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.narrow().is_none() { return self.say(t!("The whole mailbox is searched already"), None, false, cx) }
        self.hunt.wide = !self.hunt.wide;
        if self.query.is_empty() { self.search.update(cx, |s, cx| s.focus(window, cx)) } else { let q = self.query.clone(); self.typed(q, window, cx) }
        self.placeholder(window, cx)
    }
    pub(crate) fn remember_search(&mut self) {
        if self.query.is_empty() || self.hunt.asked.is_empty() { return }
        let mut all = self.recent();
        if all.first() == Some(&self.query) { return }
        // Not each step on the way to it.
        all.retain(|q| !self.query.starts_with(q.as_str()));
        all.insert(0, self.query.clone());
        all.truncate(KEPT);
        let _ = self.store.set_setting(RECENT, &all);
    }
    fn recent(&self) -> Vec<String> { self.store.setting(RECENT).ok().flatten().unwrap_or_default() }
    /// This one, or all.
    fn forget_search(&mut self, q: Option<&str>, cx: &mut Context<Self>) {
        let mut all = self.recent();
        all.retain(|x| q.is_some_and(|q| q != x));
        let _ = self.store.set_setting(RECENT, &all);
        self.suggest(cx);
    }
    /// Of all that was found, not only what is listed. Trash and Spam only if nothing else is there.
    pub(super) fn read_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.rows.first().map_or(View::Archive, |t| self.lies(t.id));
        let r = self.store.find(&Look { limit: i64::MAX as usize, excerpts: 0, ..self.question() });
        let Some(f) = self.check(r, cx) else { return };
        let ids: Vec<i64> = match first { View::Trash => f.trash, View::Spam => f.spam, _ => f.mail }.iter().filter(|h| h.thread.unread).map(|h| h.thread.id).collect();
        if ids.is_empty() { return self.say(t!("Everything here is read already"), None, false, cx) }
        self.act_on(&ids, Act::MarkRead, t!("Marked as read"), window, cx)
    }
    /// Selected in mail and in Trash or Spam: each comes back in its own way.
    pub(super) fn bring_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ids, was) = (self.picked(), self.order());
        let mut undo: Option<ugot_core::actions::Undo> = None;
        for (view, act) in [(View::Archive, Act::MoveToInbox), (View::Trash, Act::Restore), (View::Spam, Act::NotSpam)] {
            let some: Vec<i64> = ids.iter().copied().filter(|id| self.lies(*id) == view).collect();
            if some.is_empty() { continue }
            let r = self.store.act(act, &some);
            let Some(u) = self.check(r, cx) else { break };
            undo = Some(match undo { Some(first) => first.then(u), None => u });
        }
        let Some(u) = undo else { return };
        self.marked.clear();
        self.say(format!("{} · {}", t!("Moved to inbox"), crate::words::conversations(ids.len())), Some(crate::app::Undoable::Mail(u, ids.clone())), false, cx);
        self.patch(&ids, cx);
        self.move_on(was);
        self.show(false, window, cx);
    }

    // --------------------------------------------------------- suggestions

    pub(crate) fn no_ideas(&mut self, cx: &mut Context<Self>) { (self.hunt.open, self.hunt.at, self.hunt.on) = (false, None, None); cx.notify() }
    /// What could be meant by what is typed.
    pub(crate) fn suggest(&mut self, cx: &mut Context<Self>) {
        let (typed, rest) = self.around_cursor(cx);
        self.hunt.ideas = if typed.trim().is_empty() && rest.trim().is_empty() { self.first_ideas() } else { self.ideas(&typed[unfinished(&typed)..]) };
        (self.hunt.at, self.hunt.open) = (None, !self.hunt.ideas.is_empty());
        cx.notify();
    }
    fn idea(&self, icon: IconName, not: bool, what: What) -> Option<Idea> { let p = Part::new(not, what)?; Some(Idea { icon, label: self.words(&p), hint: p.to_string(), does: Does::Add(p) }) }
    /// With nothing typed yet.
    fn first_ideas(&self) -> Vec<Idea> {
        let mut out: Vec<Idea> = if self.hunt.chips.is_empty() { self.recent().into_iter().take(5).map(|q| Idea { icon: IconName::Clock, label: q.clone(), hint: String::new(), does: Does::All(q) }).collect() } else { vec![] };
        if !out.is_empty() { out.push(Idea { icon: IconName::X, label: t!("Forget these searches").into(), hint: String::new(), does: Does::Forget }) }
        out.extend([(IconName::Trash, What::In(In::Trash)), (IconName::Paperclip, What::HasFile(None)), (IconName::Mail, What::Unread)].into_iter().filter(|x| !self.hunt.chips.iter().any(|c| c.what == x.1)).filter_map(|(i, w)| self.idea(i, false, w)));
        out.push(Idea { icon: IconName::SlidersHorizontal, label: t!("All filters…").into(), hint: crate::commands::key_label(Cmd::Filters), does: Does::Filters });
        out
    }
    fn ideas(&self, token: &str) -> Vec<Idea> {
        let (not, op) = operator(token);
        let people = |v: &str, n, make: fn(String) -> What| self.store.contacts(v.trim(), n).unwrap_or_default().into_iter().filter_map(|a| {
            Some(Idea { icon: IconName::User, label: self.words(&Part { not, what: make(crate::who::clean(a.display())) }), hint: crate::who::clean(&a.email), does: Does::Add(Part::new(not, make(a.email))?) })
        }).collect::<Vec<_>>();
        let places = |v: &str, begins: bool| {
            let fits = |name: &str| { let n = name.to_lowercase(); n.starts_with(v) || !begins && n.contains(v) };
            let mut out: Vec<Idea> = PLACES.iter().filter(|(p, r)| fits(r.name().unwrap_or_default()) || fits(&value(&What::In(p.clone())))).filter_map(|(p, r)| self.idea(place_icon(*r), not, What::In(p.clone()))).collect();
            let mut seen = HashSet::new();
            out.extend(self.folders.list.iter().filter(|f| (fits(&f.name) || fits(f.leaf())) && seen.insert(f.name.to_lowercase())).filter_map(|f| self.idea(IconName::Folder, not, What::In(In::Folder(f.name.clone())))));
            out
        };
        let mut out: Vec<Idea> = match op.map(|(op, v)| (op.to_lowercase(), v.to_lowercase())) {
            Some((op, v)) => match op.as_str() {
                "from" => people(&v, 6, What::From), "to" | "cc" => people(&v, 6, What::To), "with" => people(&v, 6, What::With),
                "in" => places(&v, false),
                "has" => std::iter::once((None, "")).chain(kinds().into_iter().map(|k| (Some(k.0), k.1))).map(|(k, l)| (What::HasFile(k), l)).filter(|(w, l)| value(w).starts_with(&v) || l.to_lowercase().starts_with(&v)).filter_map(|(w, _)| self.idea(IconName::Paperclip, not, w)).collect(),
                "is" => [(What::Unread, IconName::Mail), (What::Starred, IconName::Star), (What::Vip, IconName::User)].into_iter().filter(|x| value(&x.0).starts_with(&v)).filter_map(|(w, i)| self.idea(i, not, w)).collect(),
                "account" => self.accounts.iter().filter(|a| a.title().to_lowercase().contains(&v) || a.email.to_lowercase().contains(&v)).filter_map(|a| self.idea(IconName::Inbox, not, What::Account(a.email.clone()))).collect(),
                "on" | "after" | "before" | "newer" | "older" if v.is_empty() => ranges().into_iter().filter_map(|(_, w)| self.idea(IconName::Calendar, not, w)).collect(),
                // A day as people write it, as it will be understood.
                "on" | "after" | "before" => date(&v).filter(|d| matches!(d, Date::Day(_))).and_then(|d| self.idea(IconName::Calendar, not, match op.as_str() { "on" => What::On(d), "after" => What::After(d), _ => What::Before(d) })).into_iter().collect(),
                "larger" if v.is_empty() => SIZES.into_iter().filter_map(|n| self.idea(IconName::Paperclip, not, What::Larger(n))).collect(),
                _ => vec![],
            },
            None => {
                let w = token.trim_start_matches('-').to_lowercase();
                if w.is_empty() || w.starts_with(is_quote) { return vec![] }
                let long = w.chars().count() > 1;
                let mut out = if long { people(&w, 3, What::From) } else { vec![] };
                out.extend(places(&w, true).into_iter().take(3));
                out.extend(OPERATORS.iter().filter(|(op, name)| op.starts_with(&w) || long && ugot_core::lang::tr(name).to_lowercase().starts_with(&w)).take(3).map(|(op, name)| Idea { icon: IconName::Search, label: ugot_core::lang::tr(name).into(), hint: (*op).into(), does: Does::Write(op) }));
                out
            }
        };
        // Nothing left to choose.
        if let [one] = &out[..] { if one.hint == token { out.clear() } }
        out.truncate(8);
        out
    }
    fn take(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idea) = self.hunt.ideas.get(i).cloned() else { return };
        let (typed, rest) = self.around_cursor(cx);
        let (kept, token) = typed.split_at(unfinished(&typed));
        let more = matches!(idea.does, Does::Write(_));
        match idea.does {
            Does::Add(p) => { self.set_chip(p); self.write(format!("{kept}{rest}"), kept.len(), window, cx) }
            Does::Write(op) => { let text = format!("{kept}{}{op}", if token.starts_with('-') { "-" } else { "" }); let at = text.len(); self.write(text + &rest, at, window, cx) }
            Does::All(q) => { let (chips, words) = apart(&q); self.hunt.chips = chips; self.write(words, usize::MAX, window, cx) }
            Does::Forget => return self.forget_search(None, cx),
            Does::Filters => { self.no_ideas(cx); return self.toggle_filters(window, cx) }
        }
        self.search.update(cx, |s, cx| s.focus(window, cx));
        self.chips_changed(true, window, cx);
        // After an operator its values, otherwise peace.
        if more { self.suggest(cx) } else { self.no_ideas(cx) }
    }

    // ---------------------------------------------------------- in words

    /// A part as a chip says it.
    fn words(&self, p: &Part) -> String {
        let text = match &p.what {
            What::Word(v) => return if p.not { t!("Without “{}”", v) } else { v.clone() },
            What::From(v) => t!("From {}", v), What::To(v) => t!("To {}", v), What::With(v) => t!("With {}||a person", v), What::Subject(v) => t!("Subject: {}", v), What::FileName(v) => t!("File name: {}", v),
            What::Account(v) => t!("Account: {}", self.accounts.iter().find(|a| a.email.eq_ignore_ascii_case(v)).map_or(v.as_str(), |a| a.title())),
            What::In(In::Anywhere) => t!("Everywhere, also in Spam").into(),
            What::In(In::Folder(v)) => t!("In {}||a folder", v),
            What::In(x) => t!("In {}||a folder", PLACES.iter().find(|y| y.0 == *x).and_then(|y| y.1.name()).unwrap_or_default()),
            What::Before(d) => t!("Before {}", date_text(*d)), What::After(d) => t!("Since {}", date_text(*d)), What::On(d) => date_text(*d), What::Older(a) => older(*a), What::Newer(a) => last(*a),
            What::HasFile(None) => t!("With attachments").into(),
            What::HasFile(Some(k)) => match kinds().into_iter().find(|x| x.0 == *k) { Some((_, l)) => l.into(), None => t!("Files: {}", value(&p.what)) },
            What::Larger(n) => t!("Larger than {}", format::size(*n)), What::Smaller(n) => t!("Smaller than {}", format::size(*n)),
            What::Unread => t!("Unread").into(), What::Starred => t!("Starred||the folder").into(), What::Vip => t!("From VIPs").into(),
            What::Unclear(v) => return v.clone(),
        };
        if p.not { t!("Not: {}", text) } else { text }
    }

    // ----------------------------------------------------------- the field

    pub(super) fn search_head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let filters = self.hunt.panel.is_some();
        let tip = crate::keys::tip(t!("Search filters"), &crate::keys::id(Cmd::Filters));
        // The first place in the field, where Backspace and the arrows go on to the chips.
        let edge = |this: &Self, cx: &App| { let s = this.search.read(cx); s.cursor() == 0 && s.selected_value().is_empty() && !this.hunt.chips.is_empty() };
        let field = div().id("search-field").relative().flex_1().min_w_0().key_context("SearchField").on_hover(|over, _, _| crate::system::movable(!over))
            .on_action(cx.listener(|this, _: &Up, _, cx| { if !this.hunt.open { return cx.propagate() } this.hunt.at = this.hunt.at.and_then(|i| i.checked_sub(1)); cx.notify() }))
            .on_action(cx.listener(|this, _: &Down, _, cx| { if !this.hunt.open { return this.suggest(cx) } this.hunt.at = Some(this.hunt.at.map_or(0, |i| (i + 1).min(this.hunt.ideas.len() - 1))); cx.notify() }))
            .on_action(cx.listener(|this, _: &Take, window, cx| match this.hunt.at.filter(|_| this.hunt.open) { Some(i) => this.take(i, window, cx), None => this.search_now(window, cx) }))
            .on_action(cx.listener(|this, _: &Fill, window, cx| {
                let typing = !this.search.read(cx).value().trim().is_empty();
                if this.hunt.open && (typing || this.hunt.at.is_some()) { this.take(this.hunt.at.unwrap_or(0), window, cx) } else { cx.propagate() }
            }))
            .on_action(cx.listener(move |this, _: &Erase, window, cx| if edge(this, cx) { this.remove_chip(this.hunt.on.unwrap_or(this.hunt.chips.len() - 1), window, cx) } else { cx.propagate() }))
            .on_action(cx.listener(move |this, _: &Before, _, cx| if edge(this, cx) { this.hunt.on = Some(this.hunt.on.map_or(this.hunt.chips.len() - 1, |i| i.saturating_sub(1))); cx.notify() } else { cx.propagate() }))
            .on_action(cx.listener(|this, _: &After, _, cx| { let Some(i) = this.hunt.on else { return cx.propagate() }; this.hunt.on = Some(i + 1).filter(|i| *i < this.hunt.chips.len()); cx.notify() }))
            // One step back each time.
            .on_action(cx.listener(|this, _: &Shut, window, cx| if this.hunt.on.is_some() || this.hunt.at.is_some() { this.no_ideas(cx) } else if this.query.is_empty() { this.no_ideas(cx); this.focus.focus(window, cx) } else { this.end_search(window, cx) }))
            .child(Input::new(&self.search).small().cleanable(true).prefix(Icon::new(IconName::Search).small()).aria_label(t!("Search mail")))
            .children(self.ideas_list(cx));
        v_flex().flex_none()
            .child(h_flex().h(px(52.)).flex_none().px_3().gap_1().child(field)
                .child(Button::new("filters").small().map(|b| if filters { b.primary() } else { b.ghost() }).icon(IconName::SlidersHorizontal).tooltip(tip).accessibility_label(t!("Search filters")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Filters, window, cx))))
                .when(matches!(self.place, Place::Mail(_) | Place::Folder(_)) || !self.query.is_empty(), |d| d.child(self.unread_toggle(cx)))
                .child(super::tool("refresh", IconName::RefreshCw, t!("Sync now"), Cmd::Refresh, cx)))
            .children(self.chips_row(cx))
            .children(self.filters(window, cx))
            .children(self.counts_row(cx))
            .when(filters || !self.query.is_empty(), |d| d.border_b_1().border_color(cx.theme().border))
    }
    /// Done with typing: to the list, and the mail servers are asked as well.
    fn search_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.no_ideas(cx);
        self.settle(window, cx);
        self.remember_search();
        self.focus.focus(window, cx);
        self.ask_servers(window, cx);
    }

    fn ideas_list(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        if !self.hunt.open || self.hunt.ideas.is_empty() { return None }
        let c = cx.theme().colors;
        let list = v_flex().id("search-ideas").role(gpui_kit::Role::List).test_support().p_1().children(self.hunt.ideas.iter().enumerate().map(|(i, x)| {
            let (forget, on) = (if let Does::All(q) = &x.does { Some(q.clone()) } else { None }, self.hunt.at == Some(i));
            h_flex().id(("idea", i)).role(gpui_kit::Role::ListItem).aria_label(x.label.clone()).aria_selected(on).test_support().px_2().py(px(5.)).gap_2().rounded_sm().cursor_pointer()
                .map(|d| if on { d.bg(c.accent) } else { d.hover(|s| s.bg(c.muted.opacity(0.6))) })
                .child(Icon::new(x.icon.clone()).xsmall().text_color(c.muted_foreground))
                .child(div().flex_1().min_w(px(60.)).truncate().child(x.label.clone()))
                .when(!x.hint.is_empty(), |d| d.child(div().min_w_0().max_w(px(100.)).truncate().text_xs().text_color(c.muted_foreground).child(x.hint.clone())))
                // Before the field loses the focus, and this list with it.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { window.prevent_default(); this.take(i, window, cx) }))
                .children(forget.map(|q| cross(("forget", i).into(), t!("Forget this search").into(), cx).on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { window.prevent_default(); cx.stop_propagation(); this.forget_search(Some(&q), cx) })).test_support()))
        }));
        Some(deferred(list.absolute().top_full().left_0().right_0().mt_1().rounded_md().bg(c.popover).border_1().border_color(c.border).shadow_md().occlude()).with_priority(1))
    }

    fn chips_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = cx.theme().colors;
        let narrow = self.narrow().filter(|_| !self.hunt.wide && !self.query.is_empty());
        if self.hunt.chips.is_empty() && narrow.is_none() { return None }
        let tip = crate::keys::tip(t!("Search everywhere"), &crate::keys::id(Cmd::Everywhere));
        let shape = |d: Stateful<Div>| d.h(px(22.)).max_w_full().pl_2().pr(px(3.)).gap_1().rounded_full().border_1().text_xs();
        Some(h_flex().id("search-chips").test_support().flex_wrap().max_h(px(104.)).overflow_y_scroll().px_3().pb_2().gap_1()
            .children(narrow.map(|n| { let text = t!("In {}||a folder", n); shape(h_flex().id("narrow").aria_label(text.clone())).border_color(c.border).bg(c.muted).text_color(c.muted_foreground).child(Icon::new(IconName::Folder).xsmall()).child(div().min_w_0().truncate().child(text))
                .child(cross("narrow-off".into(), t!("Search everywhere").into(), cx).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Everywhere, window, cx))).test_support()).test_support() }))
            .children(self.hunt.chips.iter().enumerate().map(|(i, p)| {
                let (text, unclear) = (self.words(p), matches!(p.what, What::Unclear(_)));
                let tip = if unclear { t!("This is not understood, so it is left out").to_string() } else { p.to_string() };
                shape(h_flex().id(("chip", i))).map(|d| if unclear { d.bg(c.danger.opacity(0.13)).border_color(c.danger) } else if p.not { d.border_color(c.danger.opacity(0.6)) } else { d.bg(c.primary.opacity(0.12)).border_color(c.primary.opacity(0.35)) })
                    .when(self.hunt.on == Some(i), |d| d.border_color(c.ring).bg(c.primary.opacity(0.3)))
                    .aria_label(text.clone()).child(div().min_w_0().truncate().child(text.clone())).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(cross(("chip-off", i).into(), t!("Remove {}", text), cx).on_click(cx.listener(move |this, _, window, cx| this.remove_chip(i, window, cx))).test_support()).test_support()
            })).into_any_element())
    }

    /// What was found where, over the list.
    fn counts_row(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let n = &self.hunt.counts;
        if self.query.is_empty() || n.mail + n.trash + n.spam == 0 { return None }
        let go = |id: &'static str, text: String, to: In, cx: &mut Context<Self>| Button::new(id).link().xsmall().label(text).on_click(cx.listener(move |this, _, window, cx| this.only_in(to.clone(), window, cx)));
        let bins = !reaches(&self.question().query, View::Archive);
        Some(h_flex().id("search-counts").flex_wrap().px_3().pb_1().gap_2().text_xs().text_color(cx.theme().muted_foreground)
            .child(if bins { crate::words::conversations(n.trash + n.spam) } else if n.mail == 0 { t!("Nothing outside Trash and Spam").into() } else { crate::words::conversations(n.mail) })
            .when(!bins && n.trash > 0, |d| d.child(go("found-trash", t!("In Trash ({})", n.trash), In::Trash, cx)))
            .when(!bins && n.spam > 0, |d| d.child(go("found-spam", t!("In Spam ({})", n.spam), In::Spam, cx))))
    }

    // --------------------------------------------------------- the filters

    pub(crate) fn toggle_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hunt.panel.take().is_some() { self.search.update(cx, |s, cx| s.focus(window, cx)); return cx.notify() }
        // What stands in the field is a filter as well.
        let (chips, words) = apart(&self.whole(cx));
        self.hunt.chips = chips;
        self.write(words, usize::MAX, window, cx);
        self.no_ideas(cx);
        let (mut fields, mut subs) = (vec![], vec![]);
        for f in FIELDS {
            let hint = match f { Field::From | Field::To => t!("Name or address"), Field::Since | Field::Until => t!("Day, month, year"), _ => "" };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            subs.push(cx.subscribe_in(&input, window, move |this, input, e: &InputEvent, window, cx| match e {
                InputEvent::Change => {
                    let Some(parts) = f.read(&input.read(cx).value()) else { return cx.notify() };
                    this.hunt.chips.retain(|p| !f.owns(p));
                    this.hunt.chips.extend(parts);
                    this.chips_changed(false, window, cx)
                }
                InputEvent::PressEnter { .. } => this.search_now(window, cx),
                _ => {}
            }));
            fields.push((f, input));
        }
        if let Some((_, first)) = fields.first() { first.update(cx, |s, cx| s.focus(window, cx)) }
        self.hunt.panel = Some(Panel { fields, _subs: subs });
        self.chips_changed(true, window, cx);
    }
    fn fill_filters(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.hunt.panel else { return };
        for (f, input) in &p.fields {
            let now = f.write(&self.hunt.chips);
            input.update(cx, |s, cx| if (all || !s.focus_handle(cx).is_focused(window)) && f.read(&s.value()) != f.read(&now) { s.set_value(now, window, cx) });
        }
    }
    fn filters(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.hunt.panel.as_ref()?;
        let c = cx.theme().colors;
        let side = |label: &'static str| div().flex_none().w(px(88.)).text_xs().text_color(c.muted_foreground).child(label);
        let state = |w: &What| self.hunt.chips.iter().find(|x| x.what == *w).map(|x| !x.not);
        // On, left out or neither, which also stands in the name.
        let chip = |id: ElementId, label: &str, on: Option<bool>| Button::new(id).xsmall().map(|b| match on { Some(true) => b.primary(), Some(false) => b.danger(), None => b.outline() }).label(if on == Some(false) { t!("Not: {}", label) } else { label.to_string() });
        let row = |label: &'static str, inside: Vec<AnyElement>| h_flex().items_start().gap_2().child(side(label).pt(px(3.))).child(h_flex().flex_1().min_w_0().flex_wrap().gap_1().children(inside));
        let turn = |id: ElementId, label: &str, w: What, cx: &mut Context<Self>| chip(id, label, state(&w)).on_click(cx.listener(move |this, _, window, cx| this.turn(w.clone(), window, cx))).into_any_element();
        let choose = |id: ElementId, label: &str, w: What, kin: fn(&What) -> bool, cx: &mut Context<Self>| chip(id, label, state(&w)).on_click(cx.listener(move |this, _, window, cx| this.choose(w.clone(), kin, window, cx))).into_any_element();
        let field = |f: Field, cx: &App| p.fields.iter().find(|x| x.0 == f).map(|(_, i)| { let bad = f.read(&i.read(cx).value()).is_none(); (div().flex_1().min_w_0().child(Input::new(i).id(f.id()).small().aria_label(f.label()).when(bad, |i| i.text_color(c.danger))), bad) });
        let line = |f: Field, cx: &App| h_flex().gap_2().child(side(f.label())).children(field(f, cx).map(|x| x.0));

        let mut places: Vec<AnyElement> = PLACES.iter().enumerate().map(|(i, (p, r))| turn(("place", i).into(), r.name().unwrap_or_default(), What::In(p.clone()), cx)).collect();
        if !self.folders.list.is_empty() {
            let me = cx.weak_entity();
            let mut names: Vec<String> = self.folders.list.iter().map(|f| f.name.clone()).collect();
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            let on = self.hunt.chips.iter().find_map(|x| match &x.what { What::In(In::Folder(v)) => Some((v.clone(), !x.not)), _ => None });
            places.push(chip("folder".into(), on.as_ref().map_or(t!("Folder"), |x| &x.0), on.as_ref().map(|x| x.1)).dropdown_caret(true).dropdown_menu(move |menu, window, _| {
                let menu = menu.scrollable(true).max_h(window.viewport_size().height * 0.6).item(item(&me, t!("Any folder"), None, |this, window, cx| { this.hunt.chips.retain(|x| !is_folder(&x.what)); this.chips_changed(true, window, cx) })).separator();
                names.iter().fold(menu, |menu, n| { let to = n.clone(); menu.item(item(&me, n.clone(), None, move |this, window, cx| this.choose(What::In(In::Folder(to.clone())), is_folder, window, cx))) })
            }).into_any_element());
        }
        let accounts: Vec<AnyElement> = if self.accounts.len() < 2 { vec![] } else { self.accounts.iter().map(|a| turn(("by-account", a.id as usize).into(), a.title(), What::Account(a.email.clone()), cx)).collect() };
        let files = std::iter::once((None, t!("Any"))).chain(kinds().into_iter().map(|k| (Some(k.0), k.1))).enumerate().map(|(i, (k, l))| turn(("kind", i).into(), l, What::HasFile(k), cx)).collect();
        let dates = ranges().into_iter().enumerate().map(|(i, (l, w))| choose(("range", i).into(), &l, w, is_date, cx)).collect();
        let sizes = SIZES.into_iter().enumerate().map(|(i, n)| choose(("size", i).into(), &format::size(n), What::Larger(n), is_size, cx)).collect();
        let marks = [("by-unread", t!("Unread"), What::Unread), ("by-star", t!("Starred||the folder"), What::Starred), ("by-vip", t!("From VIPs"), What::Vip)].into_iter().map(|(id, l, w)| turn(id.into(), l, w, cx)).collect();
        let (since, until) = (field(Field::Since, cx)?, field(Field::Until, cx)?);
        Some(v_flex().id("filters-panel").key_context("Filters").test_support().role(gpui_kit::Role::Group).aria_label(t!("Search filters")).max_h((window.viewport_size().height - px(270.)).max(px(150.))).overflow_y_scroll().px_3().pt_1().pb_2().gap(px(7.))
            .on_action(cx.listener(|this, _: &Shut, window, cx| this.toggle_filters(window, cx)))
            .child(line(Field::From, cx)).child(line(Field::To, cx)).child(line(Field::Subject, cx)).child(line(Field::Without, cx))
            .when(!accounts.is_empty(), |d| d.child(row(t!("Account"), accounts)))
            .child(row(t!("Where"), places))
            .child(row(t!("When"), dates))
            .child(h_flex().gap_2().child(side(t!("Since, before||two fields for a day; the second day is not included"))).child(since.0).child(until.0))
            .when(since.1 || until.1, |d| d.child(div().text_xs().text_color(c.danger).child(t!("Write a day such as 2025-03-09, a month such as 2025-03, or a year"))))
            .child(row(t!("Attachments"), files))
            .child(row(t!("Larger than"), sizes))
            .child(row(t!("Only"), marks))
            .child(h_flex().gap_2().items_start().child(div().flex_1().min_w_0().text_xs().text_color(c.muted_foreground).child(t!("Click once more to leave something out. In a field, begin with a minus.")))
                .child(Button::new("no-filters").ghost().xsmall().label(t!("Clear||all filters")).disabled(self.hunt.chips.is_empty()).on_click(cx.listener(|this, _, window, cx| { this.hunt.chips.clear(); this.chips_changed(true, window, cx) })))
                .child(Button::new("filters-done").outline().xsmall().label(t!("Done")).on_click(cx.listener(|this, _, window, cx| { this.hunt.panel = None; this.settle(window, cx); this.remember_search(); this.focus.focus(window, cx); cx.notify() })))).into_any_element())
    }

    // ------------------------------------------------------------ the list

    /// The list of a search: the mail, what was found in Trash, and what there is to say.
    pub(crate) fn found_lines(&self) -> Vec<Line> {
        let mut out = Vec::with_capacity(self.rows.len() + 6);
        let n = &self.hunt.counts;
        let bins = !reaches(&self.question().query, View::Archive);
        let mut here = [0; 3];
        for t in self.rows.iter().filter(|t| !self.guest(t.id)) { here[kind(self.lies(t.id))] += 1 }
        let rest = [n.mail.saturating_sub(here[0]), n.trash.saturating_sub(here[1]), if here[2] > 0 { n.spam.saturating_sub(here[2]) } else { 0 }];
        let mut now = View::Archive;
        for (i, t) in self.rows.iter().enumerate() {
            // Opened from elsewhere, it stands over all.
            let v = if i == 0 && self.guest(t.id) { now } else { self.lies(t.id) };
            if v != now { if rest[kind(now)] > 0 { out.push(Line::More(now)) } if !bins { out.push(Line::Head(v)) } now = v }
            out.push(Line::Row(i));
        }
        if rest[kind(now)] > 0 { out.push(Line::More(now)) }
        if n.spam > 0 && here[2] == 0 { out.push(Line::Spam) }
        if self.narrow().is_some() && !self.hunt.wide { out.push(Line::Narrow) }
        if self.rows.is_empty() { out.push(Line::Nothing) }
        self.far_lines(&mut out);
        out
    }
    fn guest(&self, id: i64) -> bool { self.hunt.spots.get(&id).is_some_and(|s| s.guest) }
    /// So that this line is in sight.
    pub(crate) fn scroll_to(&self, i: usize) { self.scroll_to_line(Line::Row(i), i) }
    pub(super) fn scroll_to_line(&self, l: Line, or: usize) {
        let at = if self.query.is_empty() { or } else { self.found_lines().iter().position(|x| *x == l).unwrap_or(or) };
        if self.query.is_empty() { self.scroll.scroll_to_item(at, ScrollStrategy::Center) } else { self.found_scroll.scroll_to_item(at, ScrollStrategy::Top) }
    }
    /// How high each line is. `row`: a conversation.
    pub(super) fn tall(&self, l: Line, row: Pixels) -> Pixels {
        match l { Line::Row(_) | Line::Far(..) => row, Line::Server(i) if self.is_trouble(i) => px(REASON), _ => px(LOW) }
    }
    /// One that is no conversation.
    pub(super) fn note(&self, l: Line, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.theme().colors;
        let n = &self.hunt.counts;
        let more = |v: View| { let of = self.rows.iter().filter(|t| !self.guest(t.id) && self.lies(t.id) == v).count(); match v { View::Trash => n.trash, View::Spam => n.spam, _ => n.mail }.saturating_sub(of) };
        let show = |id: &'static str, label: &'static str, run: fn(&mut Ugot, &mut Window, &mut Context<Ugot>), cx: &mut Context<Self>| Some(Button::new(id).outline().xsmall().label(label).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))));
        let (icon, title, text, button): (IconName, String, String, Option<Button>) = match l {
            Line::Head(View::Spam) => (IconName::ShieldAlert, t!("In Spam ({})", n.spam), t!("Look closely before you trust it").into(), None),
            Line::Head(_) => (IconName::Trash, t!("In Trash ({})", n.trash), t!("Deleted mail. It can go back to the inbox").into(), None),
            Line::More(View::Trash) if reaches(&self.question().query, View::Archive) => (IconName::Trash, t!("{} more in Trash", more(View::Trash)), String::new(), show("more-trash", t!("Show them"), |this, window, cx| this.only_in(In::Trash, window, cx), cx)),
            Line::More(v) => (IconName::Mail, n!(more(v), "{n} more conversation", "{n} more conversations"), t!("Another word or a filter makes the list shorter").into(), show("more", t!("Show more"), |this, window, cx| { this.hunt.most += 2 * STEP; this.reload_list(cx); this.show(false, window, cx) }, cx)),
            Line::Spam => (IconName::ShieldAlert, t!("{} more in Spam", n.spam), String::new(), show("more-spam", t!("Show them"), |this, window, cx| this.only_in(In::Spam, window, cx), cx)),
            Line::Narrow => (IconName::Folder, t!("Only searched in {}", self.narrow().unwrap_or_default()), String::new(), show("wider", t!("Search everywhere"), |this, window, cx| this.search_everywhere(window, cx), cx)),
            Line::Nothing => (IconName::Search, t!("Nothing found on this computer").into(), String::new(), None),
            _ => return self.far_note(l, height, cx),
        };
        note_box(l, height, icon, title, text, None, c.muted.opacity(0.5), cx).children(button).test_support().into_any_element()
    }

    /// The name of its place at the end of a line, unless that is the inbox. A folder of the user's has its own chip.
    pub(super) fn place_chip(&self, id: i64, cx: &App) -> Option<Div> {
        let s = self.hunt.spots.get(&id).filter(|s| !self.query.is_empty() && !matches!(s.place, Role::Inbox | Role::Folder))?;
        Some(place_mark(s.place, &s.name, cx))
    }
    pub(super) fn subject_line(&self, subject: &str, cx: &App) -> AnyElement {
        if subject.is_empty() { return t!("(no subject)").into_any_element() }
        let marks = if self.query.is_empty() { vec![] } else { self.hunt.asked.marks(subject) };
        marked(subject.to_string().into(), marks, cx)
    }
    pub(super) fn excerpt_line(&self, t: &ThreadSummary, cx: &App) -> AnyElement {
        match self.hunt.spots.get(&t.id).filter(|_| !self.query.is_empty()).and_then(|s| s.excerpt.clone()) { Some((text, marks)) => marked(text, marks, cx), None => t.snippet.clone().into_any_element() }
    }
    /// So many more messages of the open conversation were found in Trash.
    pub(super) fn also_in_trash(&self, id: i64) -> usize { if self.query.is_empty() { 0 } else { self.hunt.spots.get(&id).map_or(0, |s| s.in_trash) } }

    /// Nothing was found: where was looked, and what to try next.
    pub(super) fn nothing_found(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.theme().colors;
        let asked = &self.hunt.asked;
        let narrow = self.narrow().filter(|_| !self.hunt.wide);
        let mut said: Vec<String> = asked.unclear().map(|u| t!("“{}” is not understood, so it is left out.", u)).collect();
        if !asked.is_empty() {
            let mut places = asked.places().map(|p| self.words(&Part { not: false, what: What::In(p.clone()) })).collect::<Vec<_>>();
            places.extend(narrow.as_ref().map(|n| t!("In {}||a folder", n)));
            said.push(if places.is_empty() { t!("Looked in all mail on this computer, also in Trash and Spam.").into() } else { t!("Looked only here: {}.", places.join(", ")) });
        }
        let next = |id: &'static str, label: &'static str, run: fn(&mut Ugot, &mut Window, &mut Context<Ugot>), cx: &mut Context<Self>| Button::new(id).small().outline().label(label).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)));
        let words = !self.search.read(cx).value().trim().is_empty();
        let ready = !asked.is_empty();
        v_flex().id("nothing-found").test_support().flex_1().min_h_0().overflow_y_scroll().items_center().justify_center().gap_2().p_6()
            .child(div().font_weight(FontWeight::MEDIUM).child(if ready { t!("Nothing found") } else { t!("What are you looking for?") }))
            .children(said.into_iter().map(|t| div().max_w_full().text_center().text_color(c.muted_foreground).child(t)))
            .child(h_flex().flex_wrap().justify_center().gap_2().pt_1()
                .when(ready && narrow.is_some(), |d| d.child(next("wider", t!("Search everywhere"), |this, window, cx| this.search_everywhere(window, cx), cx)))
                .when(ready && narrow.is_none() && asked.places().next().is_some(), |d| d.child(next("any-place", t!("Search everywhere"), |this, window, cx| { this.hunt.chips.retain(|p| p.not || !matches!(p.what, What::In(_))); this.hunt.wide = true; this.chips_changed(true, window, cx) }, cx)))
                .when(ready && self.can_ask(), |d| d.child(next("ask-servers", t!("Search on the mail servers"), |this, window, cx| this.ask_servers(window, cx), cx)))
                .when(ready && words && !self.hunt.chips.is_empty(), |d| d.child(next("only-words", t!("Search without filters"), |this, window, cx| { this.hunt.chips.clear(); this.chips_changed(true, window, cx) }, cx)))
                .when(self.hunt.panel.is_none(), |d| d.child(next("open-filters", t!("Search with filters…"), |this, window, cx| this.toggle_filters(window, cx), cx))))
            .when(ready, |d| d.child(div().max_w_full().text_center().text_xs().text_color(c.muted_foreground).child(t!("A word is found by its beginning, so fewer letters find more. Older mail may only be on the mail server."))))
            .into_any_element()
    }
}
fn kind(v: View) -> usize { match v { View::Trash => 1, View::Spam => 2, _ => 0 } }

/// A round cross that takes something away.
fn cross(id: ElementId, label: String, cx: &App) -> Stateful<Div> {
    let c = cx.theme().colors;
    h_flex().id(id).role(gpui_kit::Role::Button).aria_label(label).flex_none().size(px(15.)).justify_center().rounded_full().cursor_pointer().hover(|s| s.bg(c.foreground.opacity(0.12))).child(Icon::new(IconName::X).xsmall())
}
/// `hint`: in the words of a program, for who wants to know.
#[allow(clippy::too_many_arguments)]
pub(super) fn note_box(l: Line, height: Pixels, icon: IconName, title: String, text: String, hint: Option<String>, back: Hsla, cx: &App) -> Stateful<Div> {
    let c = cx.theme().colors;
    h_flex().id(SharedString::from(format!("{l:?}"))).role(gpui_kit::Role::Heading).aria_label(if height > px(LOW) { format!("{title}. {text}") } else { title.clone() }).h(height).w_full().px_3().gap_2().border_b_1().border_color(c.border).bg(back)
        .when_some(hint, |d, h| d.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(h.clone()).build(window, cx)))
        .child(Icon::new(icon).small().text_color(c.muted_foreground))
        .child(div().flex().flex_1().min_w_0().overflow_hidden().map(|d| if height > px(LOW) { d.flex_col() } else { d.items_center().gap_2() })
            .child(div().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(title))
            .when(!text.is_empty(), |d| d.child(div().min_w_0().truncate().text_xs().text_color(c.muted_foreground).when(height == px(LOW), |d| d.flex_1().flex_basis(px(0.))).child(text))))
}
pub(super) fn place_mark(place: Role, name: &str, cx: &App) -> Div {
    let c = cx.theme().colors;
    h_flex().flex_none().max_w(px(130.)).gap_1().px(px(5.)).rounded_sm().text_xs().map(|d| if matches!(place, Role::Trash | Role::Spam) { d.bg(c.danger.opacity(0.13)).text_color(c.foreground) } else { d.bg(c.muted).text_color(c.muted_foreground) })
        .child(Icon::new(place_icon(place)).xsmall()).child(div().min_w_0().truncate().child(name.to_string()))
}
/// With each hit set apart.
pub(super) fn marked(text: SharedString, marks: Vec<Range<usize>>, cx: &App) -> AnyElement {
    if marks.is_empty() { return text.into_any_element() }
    let c = cx.theme().colors;
    let style = HighlightStyle { background_color: Some(c.primary.opacity(0.22)), color: Some(c.foreground), ..Default::default() };
    StyledText::new(text).with_highlights(marks.into_iter().map(|r| (r, style))).into_any_element()
}
fn place_icon(r: Role) -> IconName { match r { Role::Trash => IconName::Trash, Role::Spam => IconName::ShieldAlert, Role::Sent => IconName::Send, Role::Archive => IconName::Archive, Role::Inbox => IconName::Inbox, _ => IconName::Folder } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::menu::tests::open;
    use core::prelude::v1::test;

    #[test]
    fn typed_operators_become_chips_when_they_are_done() {
        let t = |s: &str| take_chips(s).map(|(c, left)| (c.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(" "), left));
        let some = |c: &str, left: &str| Some((c.to_string(), left.to_string()));
        for s in ["", "plan", "plan ", "from:", "from:ana", "from:\"Ana Li", "-in:tra", "a: b"] { assert_eq!(t(s), None, "{s}") }
        assert_eq!(t("from:ana "), some("from:ana", ""));
        assert_eq!(t("plan from:ana lu"), some("from:ana", "plan lu"));
        assert_eq!(t("from:\"Ana Lind\" "), some("from:\"Ana Lind\"", ""));
        assert_eq!(t("-lunch "), some("-lunch", ""));
        assert_eq!(t("in:trash 发票"), some("in:trash", "发票"));
        for (s, at) in [("", 0), ("a", 0), ("a ", 2), ("a b", 2), ("\"a b", 0), ("\"a b\" c", 6), ("from:\"a b", 0), ("x -from:\"é b", 2)] { assert_eq!(unfinished(s), at, "{s}") }
    }
    #[test]
    fn a_filter_field_reads_what_it_writes() {
        for (f, typed, part) in [(Field::From, "ana lind", "from:\"ana lind\""), (Field::To, "-bo", "-to:bo"), (Field::Without, "a \"b c\"", "-a -\"b c\""), (Field::Since, "2025-03", "after:2025-03"), (Field::Until, "2025", "before:2025")] {
            let p = f.read(typed).unwrap();
            assert_eq!(Query { parts: p.clone() }.to_string(), part);
            assert_eq!((f.write(&p), p.iter().all(|p| f.owns(p))), (typed.to_string(), true));
        }
        assert!(Field::Since.read("whenever").is_none() && Field::Since.read(" ") == Some(vec![]));
    }

    /// Three conversations with the same word, one of them in Trash and one in Spam.
    fn three(v: &Entity<Ugot>, cx: &mut VisualTestContext) -> [i64; 4] {
        v.update_in(cx, |v, window, cx| {
            let ids: Vec<i64> = v.rows.iter().map(|t| t.id).take(4).collect();
            v.store.act(Act::Trash, &ids[2..3]).unwrap();
            v.store.act(Act::Spam, &ids[3..4]).unwrap();
            v.reload(cx);
            let _ = window;
            [ids[0], ids[1], ids[2], ids[3]]
        })
    }
    fn view(v: &Ugot, id: i64) -> Vec<View> { [View::Inbox, View::Archive, View::Trash, View::Spam].into_iter().filter(|x| v.store.thread_ids(&ugot_core::ThreadQuery::new(*x)).unwrap().contains(&id)).collect() }
    fn ask(v: &Entity<Ugot>, q: &str, cx: &mut VisualTestContext) {
        v.update_in(cx, |v, window, cx| v.search_for(q.into(), window, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn chips_and_text_are_the_same(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        ask(&v, "plan from:ana -in:trash", cx);
        v.update_in(cx, |v, window, cx| {
            assert_eq!((v.hunt.chips.len(), v.search.read(cx).value().to_string(), v.query.as_str()), (2, "plan".to_string(), "from:ana -in:trash plan"));
            v.remove_chip(0, window, cx);
            assert_eq!(v.query, "-in:trash plan");
            for want in ["-in:trash is:unread plan", "-in:trash -is:unread plan", "-in:trash plan"] { v.turn(What::Unread, window, cx); assert_eq!(v.query, want) }
            // A thing and its opposite.
            v.only_in(In::Trash, window, cx);
            assert_eq!(v.query, "in:trash plan");
            v.choose(What::Larger(SIZES[0]), is_size, window, cx);
            v.choose(What::Larger(SIZES[1]), is_size, window, cx);
            assert_eq!(v.hunt.chips.iter().filter(|c| is_size(&c.what)).count(), 1);
            v.leave_search(window, cx);
            assert!(v.query.is_empty() && v.hunt.chips.is_empty() && v.hunt.spots.is_empty());
        });
    }

    #[gpui_kit::test]
    fn nothing_acts_on_trash_or_spam_unasked(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let [a, b, bin, spam] = three(&v, cx);
        ask(&v, "newer:20y", cx);
        v.update_in(cx, |v, window, cx| {
            assert!(v.rows.iter().any(|t| t.id == bin) && !v.rows.iter().any(|t| t.id == spam) && v.hunt.counts.spam > 0);
            let lines = v.found_lines();
            let head = lines.iter().position(|l| *l == Line::Head(View::Trash)).unwrap();
            assert!(lines[..head].iter().all(|l| matches!(l, Line::More(View::Archive)) || matches!(l, Line::Row(i) if v.lies(v.rows[*i].id) == View::Archive)) && lines.contains(&Line::Spam), "{lines:?}");
            // All, and then all of it: the mail.
            v.run(Cmd::MarkAll, window, cx);
            assert!(!v.picked().contains(&bin) && v.picked().contains(&a));
            // Picked by hand as well, it still stays.
            v.marked.toggle(bin);
            assert!(!v.targets().contains(&bin));
            v.run(Cmd::Archive, window, cx);
            assert_eq!((view(v, a), view(v, b)), (vec![View::Archive], vec![View::Archive]));
            assert_eq!((view(v, bin), view(v, spam)), (vec![View::Trash], vec![View::Spam]));
        });
        // Mark all as read, without a selection, means the mail too.
        v.update_in(cx, |v, window, cx| {
            v.store.act(Act::MarkUnread, &[a, bin, spam]).unwrap();
            v.marked.clear();
            v.reload(cx);
            v.run(Cmd::ReadAll, window, cx);
            let unread = |id, x| v.store.summaries(&[id], x).unwrap()[0].unread;
            assert!(!unread(a, View::Archive) && unread(bin, View::Trash) && unread(spam, View::Spam));
        });
    }

    #[gpui_kit::test]
    fn deleted_mail_is_found_opened_and_comes_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let [.., bin, spam] = three(&v, cx);
        ask(&v, "in:trash", cx);
        v.update_in(cx, |v, window, cx| {
            let at = v.rows.iter().position(|t| t.id == bin).unwrap();
            v.select(at, window, cx);
            assert_eq!((v.open.as_ref().map(|t| t.summary.id), v.lies(bin)), (Some(bin), View::Trash));
            v.run(Cmd::MoveToInbox, window, cx);
            assert_eq!(view(v, bin), [View::Inbox]);
        });
        ask(&v, "in:spam", cx);
        v.update_in(cx, |v, window, cx| {
            let at = v.rows.iter().position(|t| t.id == spam).unwrap();
            v.select(at, window, cx);
            v.run(Cmd::MoveToInbox, window, cx);
            assert_eq!(view(v, spam), [View::Inbox]);
            v.run(Cmd::Undo, window, cx);
            assert_eq!(view(v, spam), [View::Spam]);
        });
    }

    /// Leaving a search shows the list from before it at once, as it is by then.
    #[gpui_kit::test]
    fn leaving_a_search_brings_the_list_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let ids = |v: &Ugot| v.rows.iter().map(|t| t.id).collect::<Vec<_>>();
        let (before, next) = v.update(cx, |v, _| (ids(v), v.next));
        let gone = before[1];
        ask(&v, "newer:20y", cx);
        v.update_in(cx, |v, window, cx| {
            // Something is done to one of them meanwhile, and one is read.
            v.store.act(Act::Trash, &[gone]).unwrap();
            v.store.act(Act::MarkUnread, &[before[2]]).unwrap();
            v.leave_search(window, cx);
            assert!(v.back_to_list(window, cx), "nothing has to be asked again");
            assert_eq!(ids(v), before.iter().copied().filter(|x| *x != gone).collect::<Vec<_>>());
            assert!(v.rows.iter().find(|t| t.id == before[2]).unwrap().unread && !v.fresh.late);
            assert_eq!((v.next, v.open.as_ref().map(|t| t.summary.id)), (next, Some(before[0])));
            let (rows, at) = (v.rows.clone(), v.at);
            v.reload(cx);
            // One more moves up for the one that is gone.
            assert_eq!((&rows[..], at, v.rows.len() - rows.len() <= 1), (&v.rows[..rows.len()], v.at, true), "and it is what a full reload shows");
        });
        cx.run_until_parked();
        // Another place than the search began in: that one's list.
        ask(&v, "newer:20y", cx);
        v.update_in(cx, |v, window, cx| {
            v.go(Place::Mail(View::Trash), Scope::All, window, cx);
            assert_eq!(ids(v), [gone]);
            assert!(!v.back_to_list(window, cx));
        });
    }

    #[gpui_kit::test]
    fn a_folder_is_searched_first_and_then_everything(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let [a, _, bin, _] = three(&v, cx);
        v.update_in(cx, |v, window, cx| { v.leave_search(window, cx); v.go(Place::Mail(View::Trash), Scope::All, window, cx); v.typed("newer:20y".into(), window, cx) });
        cx.run_until_parked();
        v.update_in(cx, |v, window, cx| {
            assert!(v.narrow().is_some() && v.rows.iter().any(|t| t.id == bin) && !v.rows.iter().any(|t| t.id == a));
            v.run(Cmd::Everywhere, window, cx);
        });
        cx.run_until_parked();
        v.update_in(cx, |v, _, _| assert!(v.rows.iter().any(|t| t.id == a) && v.query == "newer:20y"));
    }
    #[gpui_kit::test]
    fn searches_are_remembered_and_forgotten(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        for q in ["in", "invo", "invoice", "lunch"] { ask(&v, q, cx); v.update_in(cx, |v, _, _| v.remember_search()) }
        v.update_in(cx, |v, _, cx| {
            assert_eq!(v.recent(), ["lunch", "invoice"]);
            v.forget_search(Some("lunch"), cx);
            assert_eq!(v.recent(), ["invoice"]);
            v.forget_search(None, cx);
            assert!(v.recent().is_empty());
        });
    }
}
