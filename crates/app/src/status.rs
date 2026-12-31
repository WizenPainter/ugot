//! How getting and sending mail goes, in words. No UI, so all of it is tested.

use crate::format::{local, short_date};
use ugot_core::{health::*, Account, Protocol, Role, SendStatus};
use ugot_mail::check::Step;
use std::collections::HashMap;

/// Trouble is only worth more than a line once it has lasted this long.
pub const LASTS: i64 = 60_000;
/// Longer without an answer, and the list may be out of date.
const OLD: i64 = 10 * 60_000;
/// A check does not wait longer than this for a server that gets no further.
pub const PATIENCE: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level { Fine, Working, /// Heals by itself.
    Trouble, /// Needs the user.
    Act }

/// What the window knows, read from the store with the mail.
#[derive(Default)]
pub struct Known { pub health: HashMap<i64, Health>, pub network: Option<Network>, pub out: Vec<Outgoing> }

pub fn ago(ms: i64, now: i64) -> String {
    match (now - ms).max(0) / 60_000 { 0 => t!("just now").into(), n @ 1..=59 => t!("{n} min ago"), _ => at(ms, now) }
}
/// "14:05", "Tue 14:05", "3 Mar 14:05".
pub fn at(ms: i64, now: i64) -> String {
    let time = local(ms).format("%H:%M").to_string();
    if local(ms).date_naive() == local(now).date_naive() { time } else { format!("{} {time}", short_date(ms, now)) }
}
/// Not every second of a long wait: that would only be restless.
pub fn next(l: &Lane, now: i64) -> String {
    match l.next_try.map(|t| (t - now + 999) / 1000) {
        None | Some(i64::MIN..=0) => t!("trying now").into(),
        Some(s @ 1..=10) => t!("trying again in {s} s"),
        Some(s @ 11..=59) => t!("trying again in {} s", (s + 4) / 5 * 5),
        Some(s) => t!("trying again in {} min", (s + 30) / 60),
    }
}
/// "Hotmail is not answering"
fn says(name: &str, s: State, sending: bool) -> String {
    match s {
        State::Offline => t!("{name} cannot be reached offline"),
        State::Silent if sending => t!("{name} cannot send"),
        State::Silent => t!("{name} is not answering"),
        // Its accounts are not to blame, and all of them wait for the same.
        State::NoBridge => t!("Proton Mail Bridge is not running").into(),
        State::Busy => t!("{name} asks to wait"),
        State::SignIn if sending => t!("{name} does not let you send"),
        State::SignIn => t!("{name} needs you to sign in"),
        _ if sending => t!("{name} has a problem with sending"),
        _ => t!("{name} has a server problem"),
    }
}
fn level(s: State) -> Level { if matches!(s, State::SignIn) { Level::Act } else { Level::Trouble } }

impl Known {
    pub fn of(&self, id: i64) -> Health { self.health.get(&id).cloned().unwrap_or_default() }
    pub fn failed(&self) -> usize { self.out.iter().filter(|o| o.status == SendStatus::Failed).count() }
    pub fn is_offline(&self, accounts: &[Account]) -> Option<i64> {
        let off = |a: &Account| self.of(a.id).receiving.state == State::Offline;
        // Not while even one account gets its mail, as over a tunnel.
        if !accounts.iter().any(off) || accounts.iter().any(|a| self.of(a.id).receiving.state == State::Ok) { return None; }
        self.network.filter(|n| !n.online).map(|n| n.since).or_else(|| accounts.iter().filter_map(|a| self.of(a.id).receiving.trouble).min())
    }

    /// Everything worth a word, the most important first. Never empty with an account.
    pub fn lines(&self, accounts: &[Account], now: i64) -> Vec<(Level, String)> {
        let mut v = vec![];
        let offline = self.is_offline(accounts);
        let failed = self.failed();
        if failed > 0 { v.push((Level::Act, n!(failed, "{n} message not sent", "{n} messages not sent"))); }
        let waiting = self.out.iter().filter(|o| o.tried && o.status != SendStatus::Failed).count();
        for sending in [false, true] {
            let mut same: Vec<(State, Vec<(&Account, Lane)>)> = vec![];
            for a in accounts {
                let h = self.of(a.id);
                let l = if sending { h.sending } else { h.receiving };
                // One cause, one line: the same server does both, or the Mac is offline.
                if l.trouble.is_none() || l.state == State::Offline && offline.is_some() || sending && (a.settings.protocol == Protocol::Jmap && self.of(a.id).receiving.trouble.is_some() || l.state == State::NoBridge && self.of(a.id).receiving.state == State::NoBridge) { continue; }
                match same.iter_mut().find(|x| x.0 == l.state && l.state != State::SignIn) { Some(x) => x.1.push((a, l)), None => same.push((l.state, vec![(a, l)])) }
            }
            for (s, who) in same {
                let soonest = who.iter().min_by_key(|x| x.1.next_try.unwrap_or(0)).expect("never empty");
                let what = match &who[..] {
                    [(a, _)] => says(a.title(), s, sending),
                    many if many.len() == accounts.len() && s == State::Silent && !sending => t!("No mail server answers").into(),
                    many => match s {
                        State::NoBridge => says("", s, sending),
                        State::Silent if !sending => t!("{} accounts are not answering", many.len()),
                        _ if sending => t!("{} accounts cannot send", many.len()),
                        _ => t!("{} accounts have a server problem", many.len()),
                    },
                };
                v.push((level(s), if s == State::SignIn { what } else { format!("{what}{}{}", t!(", "), next(&soonest.1, now)) }));
            }
        }
        if waiting > 0 { v.push((Level::Trouble, n!(waiting, "{n} message waiting to be sent", "{n} messages waiting to be sent"))); }
        v.sort_by_key(|x| std::cmp::Reverse(x.0));
        // It explains everything else.
        if let Some(t) = offline { v.insert(0, (Level::Trouble, t!("Offline since {}", at(t, now)))); }

        let well: Vec<Health> = accounts.iter().map(|a| self.of(a.id)).filter(|h| h.receiving.trouble.is_none()).collect();
        let progress = well.iter().filter(|h| h.receiving.state == State::Fetching).map(|h| h.progress.unwrap_or_default()).reduce(|a, b| (a.0 + b.0, a.1 + b.1));
        if let Some((done, all)) = progress { v.push((Level::Working, if all > 0 { t!("Getting mail, {done} of {all}") } else { t!("Getting mail…").into() })); }
        else if well.iter().any(|h| matches!(h.receiving.state, State::Connecting | State::Unknown) && h.receiving.ok_at.is_none_or(|t| now - t > OLD / 2)) { v.push((Level::Working, t!("Connecting…").into())); }
        else if v.is_empty() {
            if let Some(t) = well.iter().filter_map(|h| h.receiving.ok_at).min() { v.push(if now - t > OLD { (Level::Trouble, t!("Last checked {}", at(t, now))) } else { (Level::Fine, t!("Up to date, {when}", when = ago(t, now))) }); }
        }
        v
    }

    /// What is wrong with this account, for its own line. Being offline is not its fault.
    pub fn problem(&self, a: &Account, now: i64) -> Option<(Level, String)> {
        let h = self.of(a.id);
        let words = |l: &Lane, sending: bool| (level(l.state), match l.state {
            State::SignIn if sending => t!("Cannot send. See why").to_string(),
            State::SignIn => t!("Sign in again to get mail").into(),
            State::NoBridge => t!("Bridge is not running, {}", next(l, now)),
            State::Busy => t!("Server busy, {}", next(l, now)),
            State::Silent if sending => t!("Cannot send, {}", next(l, now)),
            State::Silent => t!("Not answering, {}", next(l, now)),
            _ => t!("Server problem, {}", next(l, now)),
        });
        let bad = |l: &Lane| l.trouble.is_some() && l.state != State::Offline;
        if bad(&h.receiving) { return Some(words(&h.receiving, false)); }
        if bad(&h.sending) { return Some(words(&h.sending, true)); }
        // Mail arrives, but the server refused a change.
        a.error.clone().filter(|_| h.receiving.trouble.is_none() && h.sending.trouble.is_none() && a.status == ugot_core::AccountStatus::Ok).map(|e| (Level::Act, e))
    }

    /// Over the list of these accounts: only what lasts, or needs the user, and makes the list incomplete.
    pub fn banner(&self, shown: &[&Account], all: &[Account], lasts: i64, now: i64) -> Option<(Level, String, Option<i64>)> {
        if let Some(t) = self.is_offline(all) {
            let last = shown.iter().filter_map(|a| self.of(a.id).receiving.ok_at).min();
            return (now - t >= lasts).then(|| (Level::Trouble, t!("You are offline. {}", last.map_or(t!("No mail could be checked yet.").into(), |l| t!("Newer mail than {} may be missing.", at(l, now)))), None));
        }
        let late: Vec<(&Account, Lane)> = shown.iter().map(|a| (*a, self.of(a.id).receiving)).filter(|(_, l)| match l.trouble {
            Some(t) => l.state == State::SignIn || now - t >= lasts,
            None => l.state != State::Fetching && l.ok_at.is_some_and(|t| now - t > OLD),
        }).collect();
        if let Some((a, l)) = late.iter().find(|x| x.1.state == State::SignIn) { return Some((Level::Act, t!("{} needs you to sign in. {}", a.title(), missing(l, now)), Some(a.id))); }
        // One program on this computer, and one thing to do.
        if let [(_, l), ..] = &late[..] { if late.iter().all(|x| x.1.state == State::NoBridge) { return Some((Level::Trouble, t!("Proton Mail Bridge is not running. Start it on this computer, and mail works again. {}", missing(l, now)), None)); } }
        match &late[..] {
            [] => None,
            [(a, l)] => Some((Level::Trouble, format!("{}{}{}", if l.trouble.is_some() { says(a.title(), l.state, false) } else { t!("{} was not checked for a while", a.title()) }, t!(". "), missing(l, now)), None)),
            many => Some((Level::Trouble, t!("{} accounts are not getting mail. {}", many.len(), missing(&many.iter().min_by_key(|x| x.1.ok_at).expect("not empty").1, now)), None)),
        }
    }
}
fn missing(l: &Lane, now: i64) -> String { l.ok_at.map_or(t!("No mail could be read yet.").into(), |t| t!("Newer mail than {} may be missing.", at(t, now))) }

/// One direction of one account in the panel.
pub fn lane(l: &Lane, h: &Health, sending: bool, now: i64) -> (Level, String) {
    let since = l.trouble.map(|t| t!(" since {}", at(t, now))).unwrap_or_default();
    let then = next(l, now);
    match l.state {
        State::Unknown if sending => (Level::Fine, t!("Nothing sent yet, so not tried. Check now tries it").into()),
        State::Unknown | State::Connecting => (Level::Working, t!("Connecting…").into()),
        State::Fetching => (Level::Working, h.progress.map_or(t!("Getting mail…").into(), |(d, n)| t!("Getting mail, {d} of {n}"))),
        State::Ok => (Level::Fine, { let when = l.ok_at.map_or(t!("not checked yet").into(), |t| ago(t, now)); if sending { t!("Works, last answer {when}") } else { t!("Up to date, {when}") } }),
        State::Offline => (Level::Trouble, t!("{} is offline{since}", crate::words::here_big())),
        State::Silent => (Level::Trouble, t!("The server does not answer{since}, {then}")),
        State::NoBridge => (Level::Trouble, t!("Proton Mail Bridge is not running{since}, {then}")),
        State::Busy => (Level::Trouble, t!("The server asks to wait{since}, {then}")),
        State::SignIn if sending => (Level::Act, t!("The server does not let you send{since}")),
        State::SignIn => (Level::Act, t!("The server refuses the sign-in{since}")),
        State::Problem => (Level::Trouble, t!("The server has a problem{since}, {then}")),
    }
}

pub fn incident(i: &Incident, accounts: &[Account]) -> String {
    let Some(id) = i.account_id else { return if i.state == State::Ok { t!("{} is online again", crate::words::here_big()) } else { t!("{} went offline", crate::words::here_big()) } };
    let name = accounts.iter().find(|a| a.id == id).map_or(t!("A removed account"), |a| a.title());
    match (i.state, i.sending) { (State::Ok | State::Fetching, true) => t!("{name} can send again"), (State::Ok | State::Fetching, false) => t!("{name} gets mail again"), (s, sending) => says(name, s, sending) }
}

/// How one account stands in a check.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage { Waiting, /// With the folder that is read right now.
    Checking(Option<String>), Done { new: usize, but: Option<String> }, Failed { state: State, detail: String }, /// Silent for so long that nobody should go on waiting. An answer still counts.
    Late }
impl Stage {
    fn over(&self) -> bool { !matches!(self, Stage::Waiting | Stage::Checking(_)) }
    fn fine(&self) -> bool { matches!(self, Stage::Done { but: None, .. }) }
}
/// What the user asked to be checked. It says only what the engine reports for this very check, and stays until the next one.
#[derive(Debug, Clone)]
pub struct Check { pub stages: Vec<(i64, Stage)>, began: i64, pub ended: Option<i64> }
/// Something to know after a check, and whom to sign in again.
#[derive(Debug, PartialEq)]
pub struct Note { pub level: Level, pub text: String, pub detail: Option<String>, pub sign_in: Option<i64> }

impl Check {
    /// One that still goes on is joined.
    pub fn begin(was: Option<Check>, ids: &[i64], accounts: &[Account], now: i64) -> Check {
        let was = was.filter(|c| c.ended.is_none()).map(|c| c.stages).unwrap_or_default();
        let stage = |id: i64| if ids.contains(&id) { Some(Stage::Waiting) } else { was.iter().find(|s| s.0 == id).map(|s| s.1.clone()) };
        Check { stages: accounts.iter().filter_map(|a| Some((a.id, stage(a.id)?))).collect(), began: now, ended: None }
    }
    pub fn of(&self, id: i64) -> Option<&Stage> { self.stages.iter().find(|s| s.0 == id).map(|s| &s.1) }
    /// Whether this account is still being checked.
    pub fn busy(&self, id: i64) -> bool { self.ended.is_none() && self.of(id).is_some_and(|s| !s.over()) }

    /// Takes in what the engine says. `known` has to be read after `engine`: an account that failed and gets its mail since then is well again.
    pub fn follow(&mut self, engine: &HashMap<i64, ugot_mail::check::Check>, known: &Known, accounts: &[Account], patience: i64, now: i64) -> bool {
        let before = self.stages.clone();
        self.stages.retain(|s| accounts.iter().any(|a| a.id == s.0));
        for (id, stage) in &mut self.stages {
            let e = engine.get(id);
            let well = || { let l = known.of(*id).receiving; l.state == State::Ok && l.trouble.is_none() };
            *stage = match e.map(|e| &e.step) {
                Some(Step::Done { but }) => Stage::Done { new: e.map_or(0, |e| e.new), but: but.clone() },
                Some(Step::Failed { .. }) if well() => Stage::Done { new: e.map_or(0, |e| e.new), but: None },
                Some(Step::Failed { state, detail }) => Stage::Failed { state: *state, detail: detail.clone() },
                _ if *stage == Stage::Late || now - e.map_or(self.began, |e| e.moved) > patience => Stage::Late,
                Some(Step::Checking(at)) => Stage::Checking(at.as_ref().map(|(r, name)| folder(*r, name))),
                Some(Step::Waiting) | None => Stage::Waiting,
            };
        }
        let fine = |s: &[(i64, Stage)]| s.iter().filter(|s| s.1.fine()).count();
        if self.stages.iter().all(|s| s.1.over()) && (self.ended.is_none() || fine(&before) != fine(&self.stages)) { self.ended = Some(now); }
        before != self.stages
    }

    /// The line over the accounts.
    pub fn says(&self, accounts: &[Account], now: i64) -> (Level, String) {
        let (n, done, fine) = (self.stages.len(), self.stages.iter().filter(|s| s.1.over()).count(), self.stages.iter().filter(|s| s.1.fine()).count());
        let one = if let [(id, _)] = &self.stages[..] { Some(title(accounts, *id)) } else { None };
        let Some(t) = self.ended else {
            return (Level::Working, match one {
                Some(name) => t!("Checking {name} for new mail and changes"),
                None if done == 0 => t!("Checking {n} accounts for new mail and changes"),
                None => t!("Checking {n} accounts for new mail and changes, {done} done"),
            });
        };
        let time = at(t, now);
        match one {
            Some(name) if fine == 1 => (Level::Fine, t!("{name} is up to date, checked at {time}")),
            Some(name) => (self.worst(), t!("{name} is not up to date, checked at {time}")),
            None if fine == n => (Level::Fine, t!("All {n} accounts are up to date, checked at {time}")),
            None if fine == 0 => (self.worst(), t!("None of the {n} accounts is up to date, checked at {time}")),
            None => (self.worst(), t!("{fine} of {n} accounts are up to date, checked at {time}")),
        }
    }
    fn worst(&self) -> Level { if self.stages.iter().any(|s| matches!(s.1, Stage::Failed { state: State::SignIn, .. })) { Level::Act } else { Level::Trouble } }
    /// New messages, once all is over.
    pub fn news(&self) -> Option<String> {
        let new: usize = self.stages.iter().map(|s| if let Stage::Done { new, .. } = s.1 { new } else { 0 }).sum();
        (self.ended.is_some() && new > 0).then(|| n!(new, "{n} new message", "{n} new messages"))
    }
    /// What went wrong in the end, and what mends it.
    pub fn notes(&self, accounts: &[Account], known: &Known) -> Vec<Note> {
        if self.ended.is_none() { return vec![] }
        let mut v: Vec<Note> = vec![];
        for (id, stage) in &self.stages {
            let name = title(accounts, *id);
            let note = match stage {
                Stage::Failed { state, detail } => {
                    let text = match state {
                        State::Offline => t!("You are offline. Ugot checks again as soon as you are back.").to_string(),
                        State::NoBridge => t!("Proton Mail Bridge is not running. Start it on this computer, then check again.").into(),
                        State::SignIn => t!("{name} could not be checked. Sign in again to get its mail."),
                        State::Silent => t!("{name} could not be checked, because its server does not answer. Ugot keeps trying."),
                        State::Busy => t!("{name} could not be checked, because its server asks to wait. Ugot tries again by itself."),
                        _ => t!("{name} could not be checked, because its server has a problem. Ugot keeps trying."),
                    };
                    // Those sentences say it all.
                    let plain = matches!(state, State::Offline | State::NoBridge);
                    Note { level: level(*state), text, detail: Some(detail.clone()).filter(|d| !plain && !d.is_empty()), sign_in: (*state == State::SignIn).then_some(*id) }
                }
                Stage::Late => Note { level: Level::Trouble, text: t!("{name} has not answered yet. Ugot keeps waiting, and says so here when it does."), detail: None, sign_in: None },
                Stage::Done { but: Some(but), .. } => Note { level: Level::Trouble, text: t!("{name} was checked, but not all of it is up to date."), detail: Some(but.clone()), sign_in: None },
                Stage::Done { .. } => {
                    let l = known.of(*id).sending;
                    if l.trouble.is_none() { continue }
                    Note { level: level(l.state), text: t!("{name} gets mail, but cannot send right now."), detail: l.detail.filter(|d| !d.is_empty()), sign_in: (l.state == State::SignIn).then_some(*id) }
                }
                _ => continue,
            };
            // One cause, one line.
            if !v.iter().any(|n| n.text == note.text) { v.push(note) }
        }
        v.sort_by_key(|n| std::cmp::Reverse(n.level));
        v
    }
    /// For a screen reader and for the short notice: how it began, and what came of it.
    pub fn told(&self, accounts: &[Account], known: &Known, now: i64) -> String {
        if self.ended.is_none() { return Check { stages: self.stages.iter().map(|s| (s.0, Stage::Waiting)).collect(), ..self.clone() }.says(accounts, now).1 }
        std::iter::once(self.says(accounts, now).1).chain(self.news()).chain(self.notes(accounts, known).into_iter().map(|n| n.text.trim_end_matches(['.', '。']).to_string())).collect::<Vec<_>>().join(t!(". "))
    }
}
fn title(accounts: &[Account], id: i64) -> &str { accounts.iter().find(|a| a.id == id).map_or(t!("A removed account"), |a| a.title()) }
fn folder(r: Role, name: &str) -> String {
    match r { Role::Inbox => t!("Inbox"), Role::Sent => t!("Sent"), Role::Archive => t!("Archive"), Role::Trash => t!("Trash"), Role::Spam => t!("Spam"), _ => name }.into()
}
/// One account's line while and after it is checked.
pub fn stage(s: &Stage) -> (Level, String) {
    match s {
        Stage::Waiting => (Level::Working, t!("Waiting to be checked").into()),
        Stage::Checking(None) => (Level::Working, t!("Checking…").into()),
        Stage::Checking(Some(folder)) => (Level::Working, t!("Checking {folder}…")),
        Stage::Done { but: Some(_), .. } => (Level::Trouble, t!("Not all of it is up to date").into()),
        Stage::Done { new: 0, .. } => (Level::Fine, t!("Up to date").into()),
        Stage::Done { new, .. } => (Level::Fine, n!(*new, "Up to date, {n} new message", "Up to date, {n} new messages")),
        Stage::Failed { state, .. } => (level(*state), match state {
            State::Offline => t!("Not checked, because you are offline"),
            State::NoBridge => t!("Not checked, because Proton Mail Bridge is not running"),
            State::SignIn => t!("Not checked, because you have to sign in again"),
            State::Silent => t!("Not checked, because the server does not answer"),
            State::Busy => t!("Not checked, because the server asks to wait"),
            _ => t!("Not checked, because the server has a problem"),
        }.into()),
        Stage::Late => (Level::Trouble, t!("No answer yet").into()),
    }
}

/// In the report, which stays English.
const HERE: &str = if cfg!(target_os = "macos") { "This Mac" } else { "This computer" };
/// For whoever helps, so in English: servers, states and times. No addresses, no mail, no secrets.
pub fn report(k: &Known, accounts: &[Account], facts: &HashMap<i64, Facts>, history: &[Incident], now: i64) -> String {
    let time = |t: i64| local(t).format("%Y-%m-%d %H:%M:%S").to_string();
    let maybe = |t: Option<i64>| t.map_or("never".into(), time);
    let name = |id: i64| accounts.iter().position(|a| a.id == id).map_or("A removed account".into(), |i| format!("Account {}", i + 1));
    let mut s = format!("Ugot {} sync status, {} {}\n", env!("CARGO_PKG_VERSION"), time(now), local(now).format("%:z"));
    if let Some(n) = k.network { s += &format!("{}: {} since {}\n", HERE, if n.online { "online" } else { "offline" }, time(n.since)); }
    for a in accounts {
        let (h, set, f) = (k.of(a.id), &a.settings, facts.get(&a.id).copied().unwrap_or_default());
        let out = if set.protocol == Protocol::Jmap { String::new() } else { format!(", sending {}:{}", set.outgoing.host, set.outgoing.port) };
        s += &format!("\n{} ({}): {:?} {}:{}{out}\n", name(a.id), a.provider.as_str(), set.protocol, set.incoming.host, set.incoming.port);
        for (what, l) in [("Receiving", &h.receiving), ("Sending", &h.sending)] {
            s += &format!("  {what}: {}, last answer {}", l.state.as_str(), maybe(l.ok_at));
            if let Some(t) = l.trouble { s += &format!(", trouble since {}, next try {}", time(t), maybe(l.next_try)); }
            if let Some(d) = &l.detail { s += &format!("\n    {}", scrub(d)); }
            s.push('\n');
        }
        let mine = |bad: bool| k.out.iter().filter(|o| o.account_id == a.id && (o.status == SendStatus::Failed) == bad).count();
        s += &format!("  Last mail received {}, last sent {}. Changes waiting: {}. Outbox: {} waiting, {} failed. Sent, but not in Sent: {}\n", maybe(f.received), maybe(h.sent_at), f.changes, mine(false), mine(true), f.unfiled);
    }
    s += "\nRecent\n";
    for i in history.iter().take(50) {
        s += &format!("  {} {}{}: {}{}\n", time(i.at), i.account_id.map_or(HERE.into(), name), if i.sending { ", sending" } else { "" }, if i.account_id.is_none() && i.state == State::Ok { "online" } else { i.state.as_str() }, i.detail.as_ref().map(|d| format!(" ({})", scrub(d))).unwrap_or_default());
    }
    s
}
/// What is looked up only for the panel.
#[derive(Clone, Copy, Default)]
pub struct Facts { pub received: Option<i64>, pub changes: usize, /// Copies that are not in Sent yet.
    pub unfiled: usize }

#[cfg(test)]
mod tests {
    use super::*;
    use ugot_core::*;
    use ugot_core::health::State;

    const NOW: i64 = 1_800_000_000_000;
    fn world() -> (Vec<Account>, Known) {
        let s = Store::open_in_memory().unwrap();
        let e = Endpoint::new("mail.dev", 993, Security::Tls);
        for (m, l) in [("a@x.dev", "Studio"), ("b@x.dev", "Gmail"), ("c@x.dev", "Hotmail")] {
            let id = s.save_account(NewAccount { email: m.into(), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e.clone(), "u") }).unwrap().id;
            s.set_account_place(id, l, "").unwrap();
        }
        let mut k = Known::default();
        let accounts = s.accounts().unwrap();
        for a in &accounts { let mut h = Health::default(); h.receiving.ok(NOW - 65_000); k.health.insert(a.id, h); }
        (accounts, k)
    }
    fn fail(k: &mut Known, id: i64, s: State, since: i64, next: i64) { k.health.get_mut(&id).unwrap().receiving.failed(s, "secret@x.dev said no".into(), NOW + next, NOW - since) }
    fn first(k: &Known, a: &[Account]) -> (Level, String) { k.lines(a, NOW).remove(0) }

    #[test]
    fn one_line_for_the_worst_of_it() {
        let (a, mut k) = world();
        assert_eq!(first(&k, &a), (Level::Fine, "Up to date, 1 min ago".into()));
        k.health.get_mut(&a[0].id).unwrap().receiving.ok_at = Some(NOW - 3_600_000);
        assert!(first(&k, &a).1.starts_with("Last checked"), "never up to date without an answer");
        let (a, mut k) = world();
        fail(&mut k, a[2].id, State::Silent, 0, 38_200);
        assert_eq!(first(&k, &a), (Level::Trouble, "Hotmail is not answering, trying again in 40 s".into()));
        fail(&mut k, a[1].id, State::Silent, 0, 7_000);
        assert_eq!(first(&k, &a).1, "2 accounts are not answering, trying again in 7 s");
        fail(&mut k, a[0].id, State::Silent, 0, 200_000);
        assert_eq!(first(&k, &a).1, "No mail server answers, trying again in 7 s");
        fail(&mut k, a[1].id, State::SignIn, 0, 0);
        assert_eq!(first(&k, &a), (Level::Act, "Gmail needs you to sign in".into()));
        k.out = vec![Outgoing { id: 1, account_id: a[0].id, status: SendStatus::Failed, send_at: 0, tried: true }; 2];
        assert_eq!(first(&k, &a).1, "2 messages not sent");
        // The Mac explains all of it.
        for x in &a { fail(&mut k, x.id, State::Offline, 60_000, 5_000) }
        k.network = Some(Network { online: false, since: NOW - 60_000 });
        assert_eq!(first(&k, &a).1, format!("Offline since {}", at(NOW - 60_000, NOW)));
        assert_eq!(k.problem(&a[0], NOW), None, "not the fault of one account");
    }

    #[test]
    fn a_bridge_that_was_quit_is_named_and_what_to_do() {
        let (a, mut k) = world();
        for x in &a[..2] { fail(&mut k, x.id, State::NoBridge, LASTS, 7_000); k.health.get_mut(&x.id).unwrap().sending.failed(State::NoBridge, "x".into(), NOW, NOW); }
        assert_eq!(k.lines(&a, NOW).into_iter().map(|l| l.1).collect::<Vec<_>>(), ["Proton Mail Bridge is not running, trying again in 7 s"]);
        let b = k.banner(&a.iter().collect::<Vec<_>>(), &a, LASTS, NOW).unwrap();
        assert!(b.1.starts_with("Proton Mail Bridge is not running. Start it on this computer") && b.1.contains("may be missing") && b.2.is_none(), "{b:?}");
        assert_eq!(k.problem(&a[0], NOW).unwrap().1, "Bridge is not running, trying again in 7 s");
    }

    fn said(step: Step, new: usize, moved: i64) -> ugot_mail::check::Check { ugot_mail::check::Check { step, new, moved } }
    const FINE: Step = Step::Done { but: None };

    #[test]
    fn a_check_says_what_the_engine_says_and_nothing_else() {
        let (a, mut k) = world();
        let ids: Vec<i64> = a.iter().map(|a| a.id).collect();
        let mut c = Check::begin(None, &ids, &a, NOW);
        let mut e = HashMap::new();
        // However long ago the mail was fine: this check has no answer yet.
        assert!(!c.follow(&e, &k, &a, PATIENCE, NOW + 100) && ids.iter().all(|i| c.busy(*i)));
        assert_eq!(c.says(&a, NOW), (Level::Working, "Checking 3 accounts for new mail and changes".into()));
        e.insert(ids[0], said(Step::Checking(Some((Role::Folder, "Travel".into()))), 0, NOW));
        e.insert(ids[1], said(FINE, 2, NOW));
        e.insert(ids[2], said(Step::Checking(Some((Role::Inbox, String::new()))), 0, NOW));
        assert!(c.follow(&e, &k, &a, PATIENCE, NOW + 200));
        assert_eq!(ids.iter().map(|i| stage(c.of(*i).unwrap()).1).collect::<Vec<_>>(), ["Checking Travel…", "Up to date, 2 new messages", "Checking Inbox…"]);
        assert_eq!((c.says(&a, NOW).1.as_str(), c.busy(ids[1]), c.news(), c.notes(&a, &k).len()), ("Checking 3 accounts for new mail and changes, 1 done", false, None, 0));
        assert_eq!(c.told(&a, &k, NOW), "Checking 3 accounts for new mail and changes", "read out once, not at every step");
        e.insert(ids[0], said(FINE, 1, NOW)); e.insert(ids[2], said(FINE, 0, NOW));
        c.follow(&e, &k, &a, PATIENCE, NOW + 300);
        let time = at(NOW + 300, NOW);
        assert_eq!((c.ended, c.says(&a, NOW)), (Some(NOW + 300), (Level::Fine, format!("All 3 accounts are up to date, checked at {time}"))));
        assert_eq!(c.told(&a, &k, NOW), format!("All 3 accounts are up to date, checked at {time}. 3 new messages"));
        // It stays as it was, also when mail stops coming in later.
        fail(&mut k, ids[2], State::Silent, 0, 5_000);
        assert!(!c.follow(&e, &k, &a, PATIENCE, NOW + 900_000) && c.ended == Some(NOW + 300));
    }

    #[test]
    fn a_check_names_what_failed_and_what_mends_it() {
        let (a, mut k) = world();
        let ids: Vec<i64> = a.iter().map(|a| a.id).collect();
        let bad = |state| Step::Failed { state, detail: "the server's words".into() };
        for (state, words, action) in [(State::Silent, "Hotmail could not be checked, because its server does not answer", false), (State::SignIn, "Hotmail could not be checked. Sign in again", true), (State::Busy, "asks to wait", false), (State::Problem, "has a problem", false), (State::NoBridge, "Start it on this computer, then check again", false)] {
            let mut c = Check::begin(None, &ids, &a, NOW);
            fail(&mut k, ids[2], state, 0, 5_000);
            let mut e: HashMap<_, _> = ids.iter().map(|i| (*i, said(FINE, 0, NOW))).collect();
            e.insert(ids[2], said(bad(state), 0, NOW));
            c.follow(&e, &k, &a, PATIENCE, NOW);
            assert_eq!(c.says(&a, NOW), (if action { Level::Act } else { Level::Trouble }, format!("2 of 3 accounts are up to date, checked at {}", at(NOW, NOW))));
            let n = c.notes(&a, &k);
            assert!(n.len() == 1 && n[0].text.contains(words) && n[0].sign_in == action.then_some(ids[2]), "{n:?}");
            assert_eq!(n[0].detail.is_some(), state != State::NoBridge);
            // Later it works again by itself, and then this says so.
            k.health.get_mut(&ids[2]).unwrap().receiving.ok(NOW);
            assert!(c.follow(&e, &k, &a, PATIENCE, NOW + 60_000) && c.notes(&a, &k).is_empty());
            assert_eq!(c.says(&a, NOW), (Level::Fine, format!("All 3 accounts are up to date, checked at {}", at(NOW + 60_000, NOW))));
        }
        // One cause for all, one line.
        for i in &ids { fail(&mut k, *i, State::Offline, 0, 0) }
        let mut c = Check::begin(None, &ids, &a, NOW);
        c.follow(&ids.iter().map(|i| (*i, said(bad(State::Offline), 0, NOW))).collect(), &k, &a, PATIENCE, NOW);
        assert_eq!(c.notes(&a, &k).iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["You are offline. Ugot checks again as soon as you are back."]);
        assert!(c.says(&a, NOW).1.starts_with("None of the 3 accounts is up to date"));
        // Read, but not all of it.
        let mut c = Check::begin(None, &ids[..1], &a, NOW);
        c.follow(&HashMap::from([(ids[0], said(Step::Done { but: Some("The folder Travel could not be read".into()) }, 0, NOW))]), &k, &a, PATIENCE, NOW);
        assert!(c.says(&a, NOW).1.starts_with("Studio is not up to date") && c.notes(&a, &k)[0].detail.as_deref() == Some("The folder Travel could not be read"));
    }

    #[test]
    fn a_check_does_not_wait_for_ever_and_can_be_joined() {
        let (a, mut k) = world();
        let ids: Vec<i64> = a.iter().map(|a| a.id).collect();
        let mut c = Check::begin(None, &ids[..1], &a, NOW);
        let reading = |moved| HashMap::from([(ids[0], said(Step::Checking(None), 0, moved))]);
        c.follow(&reading(NOW), &k, &a, PATIENCE, NOW + PATIENCE);
        assert!(c.busy(ids[0]));
        // A long download gets further all the time.
        c.follow(&reading(NOW + PATIENCE), &k, &a, PATIENCE, NOW + PATIENCE * 2);
        assert!(c.busy(ids[0]));
        c.follow(&reading(NOW + PATIENCE), &k, &a, PATIENCE, NOW + PATIENCE * 2 + 1);
        assert!(c.ended.is_some() && c.of(ids[0]) == Some(&Stage::Late) && c.notes(&a, &k)[0].text.starts_with("Studio has not answered yet"));
        c.follow(&reading(NOW + PATIENCE * 2), &k, &a, PATIENCE, NOW + PATIENCE * 2 + 2);
        assert_eq!(c.of(ids[0]), Some(&Stage::Late), "no going back and forth");
        c.follow(&HashMap::from([(ids[0], said(FINE, 0, NOW))]), &k, &a, PATIENCE, NOW + PATIENCE * 3);
        assert!(c.says(&a, NOW).1.starts_with("Studio is up to date"));
        // A second account while the first is still being checked, but not when it is over.
        let one = Check::begin(None, &ids[..1], &a, NOW);
        assert_eq!(Check::begin(Some(one), &ids[1..2], &a, NOW).stages.len(), 2);
        assert_eq!(Check::begin(Some(c), &ids[1..2], &a, NOW).stages.len(), 1);
        // An account that was removed meanwhile is not waited for.
        let mut c = Check::begin(None, &ids, &a, NOW);
        c.follow(&HashMap::from([(ids[0], said(FINE, 0, NOW))]), &k, &a[..1], PATIENCE, NOW);
        assert!(c.ended.is_some() && c.stages.len() == 1);
        // Mail comes in, and still something is wrong.
        k.health.get_mut(&ids[0]).unwrap().sending.failed(State::Silent, "x".into(), NOW, NOW);
        assert_eq!((c.says(&a, NOW).0, c.notes(&a, &k)[0].text.as_str()), (Level::Fine, "Studio gets mail, but cannot send right now."));
    }

    #[test]
    fn only_sending_fails() {
        let (a, mut k) = world();
        k.health.get_mut(&a[0].id).unwrap().sending.failed(State::Silent, "x".into(), NOW, NOW);
        k.out = vec![Outgoing { id: 1, account_id: a[0].id, status: SendStatus::Queued, send_at: 0, tried: true }];
        assert_eq!(k.lines(&a, NOW).into_iter().map(|l| l.1).collect::<Vec<_>>(), ["Studio cannot send, trying now", "1 message waiting to be sent"]);
        assert_eq!(k.banner(&a.iter().collect::<Vec<_>>(), &a, LASTS, NOW), None, "the list is complete");
    }

    #[test]
    fn the_banner_waits_for_what_lasts_and_only_speaks_of_what_is_shown() {
        let (a, mut k) = world();
        let all: Vec<&Account> = a.iter().collect();
        assert_eq!(k.banner(&all, &a, LASTS, NOW), None);
        fail(&mut k, a[2].id, State::Silent, 30_000, 0);
        assert_eq!(k.banner(&all, &a, LASTS, NOW), None);
        fail(&mut k, a[2].id, State::Silent, 0, 0);
        k.health.get_mut(&a[2].id).unwrap().receiving.trouble = Some(NOW - LASTS);
        assert!(k.banner(&all, &a, LASTS, NOW).unwrap().1.starts_with("Hotmail is not answering. Newer mail than"));
        assert_eq!(k.banner(&all[..2], &a, LASTS, NOW), None);
        fail(&mut k, a[1].id, State::SignIn, 0, 0);
        assert_eq!(k.banner(&all, &a, LASTS, NOW).unwrap().2, Some(a[1].id));
    }

    #[test]
    fn the_report_names_nobody() {
        let (a, mut k) = world();
        fail(&mut k, a[0].id, State::Problem, 0, 0);
        let h = [Incident { at: NOW, account_id: Some(a[0].id), sending: true, state: State::Busy, detail: Some("no mail to <lu@people.dev> see https://x.dev/t?token=abc".into()) }];
        let r = report(&k, &a, &HashMap::new(), &h, NOW);
        for bad in ["@", "Studio", "people", "token", "abc"] { assert!(!r.contains(bad), "{bad} in {r}"); }
        assert!(r.contains("mail.dev:993") && r.contains("server problem") && r.contains("https://x.dev"));
    }
}
