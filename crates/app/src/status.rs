//! How getting and sending mail goes, in words. No UI, so all of it is tested.

use crate::format::{local, short_date};
use ugot_core::{health::*, Account, Protocol, SendStatus};
use std::collections::HashMap;

/// Trouble is only worth more than a line once it has lasted this long.
pub const LASTS: i64 = 60_000;
/// Longer without an answer, and the list may be out of date.
const OLD: i64 = 10 * 60_000;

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
        State::Offline => (Level::Trouble, t!("{} is offline{since}", HERE)),
        State::Silent => (Level::Trouble, t!("The server does not answer{since}, {then}")),
        State::NoBridge => (Level::Trouble, t!("Proton Mail Bridge is not running{since}, {then}")),
        State::Busy => (Level::Trouble, t!("The server asks to wait{since}, {then}")),
        State::SignIn if sending => (Level::Act, t!("The server does not let you send{since}")),
        State::SignIn => (Level::Act, t!("The server refuses the sign-in{since}")),
        State::Problem => (Level::Trouble, t!("The server has a problem{since}, {then}")),
    }
}

pub fn incident(i: &Incident, accounts: &[Account]) -> String {
    let Some(id) = i.account_id else { return if i.state == State::Ok { t!("{} is online again", HERE) } else { t!("{} went offline", HERE) } };
    let name = accounts.iter().find(|a| a.id == id).map_or(t!("A removed account"), |a| a.title());
    match (i.state, i.sending) { (State::Ok | State::Fetching, true) => t!("{name} can send again"), (State::Ok | State::Fetching, false) => t!("{name} gets mail again"), (s, sending) => says(name, s, sending) }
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
        s += &format!("  Last mail received {}, last sent {}. Changes waiting: {}. Outbox: {} waiting, {} failed\n", maybe(f.received), maybe(h.sent_at), f.changes, mine(false), mine(true));
    }
    s += "\nRecent\n";
    for i in history.iter().take(50) {
        s += &format!("  {} {}{}: {}{}\n", time(i.at), i.account_id.map_or(HERE.into(), name), if i.sending { ", sending" } else { "" }, if i.account_id.is_none() && i.state == State::Ok { "online" } else { i.state.as_str() }, i.detail.as_ref().map(|d| format!(" ({})", scrub(d))).unwrap_or_default());
    }
    s
}
/// What is looked up only for the panel.
#[derive(Clone, Copy, Default)]
pub struct Facts { pub received: Option<i64>, pub changes: usize }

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
