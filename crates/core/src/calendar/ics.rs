//! Calendar files (iCalendar, RFC 5545): read, written, and changed in place so that what Ugot does not know stays in them.
//! They come from strangers. Whatever arrives, the result is bounded and nothing here may panic or loop.

use super::{repeats::{ends_elsewhere, stamp, write_day, write_time, Freq, Rule, Series, Until, WORK}, zones::{self, days, local, moment, DAY}, Answer, Entry, EventDraft, Found, Guest, Moved};
use crate::{actions::valid_email, now_ms, Error, Result};
use jiff::{tz::TimeZone, Timestamp};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const MAX_FILE: usize = 30 << 20;
pub const MAX_EVENTS: usize = 50_000;
const MAX_LINES: usize = 3_000_000;
const MAX_LINE: usize = 200_000;
const MAX_NOTES: usize = 100_000;
const MAX_GUESTS: usize = 1000;
const MAX_TIMES: usize = 5000;
const HEAD: &str = "-//Ugot//Ugot Mail//EN";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line { pub name: String, pub params: Vec<(String, String)>, pub value: String }
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Part { pub name: String, pub lines: Vec<Line>, pub parts: Vec<Part> }

/// What a file holds.
#[derive(Debug, Default)]
pub struct File { pub method: String, pub name: String, pub color: Option<u32>, pub events: Vec<Found>, /// Without a time, or with one that is none.
    pub unread: usize, /// Repeat in a way that takes too long to work out. They end where it is certain, so later times are missing.
    pub cut: usize }

impl Line {
    fn new(name: &str, value: impl Into<String>) -> Self { Self { name: name.into(), params: vec![], value: value.into() } }
    fn with(mut self, k: &str, v: impl Into<String>) -> Self { self.params.push((k.into(), v.into())); self }
    pub fn param(&self, k: &str) -> Option<&str> { self.params.iter().find(|p| p.0 == k).map(|p| p.1.as_str()) }
    fn set(&mut self, k: &str, v: &str) { match self.params.iter_mut().find(|p| p.0 == k) { Some(p) => p.1 = v.into(), None => self.params.push((k.into(), v.into())) } }
    fn parse(s: &str) -> Option<Line> {
        let (mut quoted, mut cuts) = (false, vec![]);
        for (i, c) in s.char_indices() { match c { '"' => quoted = !quoted, ';' if !quoted => cuts.push(i), ':' if !quoted => { cuts.push(i); break } _ => {} } }
        let end = *cuts.last()?;
        if s.as_bytes()[end] != b':' { return None }
        let name = s[..cuts[0]].trim();
        // "item1.X-ABC" as in address books.
        let name = name.rsplit('.').next()?.to_ascii_uppercase();
        if name.is_empty() || name.len() > 100 { return None }
        let params = cuts.windows(2).take(50).filter_map(|w| s[w[0] + 1..w[1]].split_once('=')).map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim_matches('"').replace("^n", "\n").replace("^'", "\"").replace("^^", "^"))).collect();
        Some(Line { name, params, value: s[end + 1..].into() })
    }
    fn write(&self, out: &mut String) {
        let mut s = self.name.clone();
        for (k, v) in &self.params {
            let v: String = v.replace('^', "^^").replace('\n', "^n").replace('"', "^'").chars().filter(|c| !c.is_control()).collect();
            s += &if v.contains([',', ';', ':']) { format!(";{k}=\"{v}\"") } else { format!(";{k}={v}") };
        }
        s.push(':');
        s.extend(self.value.chars().filter(|c| !c.is_control() || *c == '\t'));
        let (mut rest, mut room) = (s.as_str(), 75);
        while rest.len() > room {
            let mut n = room;
            while !rest.is_char_boundary(n) { n -= 1 }
            out.push_str(&rest[..n]);
            out.push_str("\r\n ");
            (rest, room) = (&rest[n..], 74);
        }
        out.push_str(rest);
        out.push_str("\r\n");
    }
}

fn escaped(s: &str) -> String { s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace(['\n', '\r'], "\\n") }
fn plain(s: &str, most: usize) -> String {
    let (mut out, mut it) = (String::new(), s.chars());
    while let Some(c) = it.next() {
        if out.len() >= most { break }
        match c { '\\' => match it.next() { Some('n' | 'N') => out.push('\n'), Some(c) => out.push(c), None => {} }, c if c.is_control() && c != '\t' => {} c => out.push(c) }
    }
    out.trim().into()
}
fn short(s: &str) -> String { plain(s, 2000).split_whitespace().collect::<Vec<_>>().join(" ") }

impl Part {
    fn new(name: &str) -> Self { Self { name: name.into(), ..Self::default() } }
    pub fn line(&self, name: &str) -> Option<&Line> { self.lines.iter().find(|l| l.name == name) }
    pub(super) fn text(&self, name: &str) -> &str { self.line(name).map_or("", |l| l.value.trim()) }
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Part> { self.parts.iter().filter(move |p| p.name == name) }
    fn write_to(&self, out: &mut String) {
        Line::new("BEGIN", self.name.as_str()).write(out);
        for l in &self.lines { l.write(out) }
        for p in &self.parts { p.write_to(out) }
        Line::new("END", self.name.as_str()).write(out);
    }
    pub fn write(&self) -> String { let mut s = String::new(); self.write_to(&mut s); s }

    /// The file as it is written, whatever it says. Several calendars in one file become one.
    pub fn read(text: &str) -> Result<Part> {
        if text.len() > MAX_FILE { return Err(Error::Invalid(t!("This calendar file is too large for Ugot").into())) }
        let text = text.trim_start_matches('\u{feff}');
        let mut root = Part::new("VCALENDAR");
        // What is open. Deeper than this nothing means anything.
        let mut open: Vec<Part> = vec![];
        let (mut too_deep, mut events, mut calendar) = (0usize, 0, false);
        let mut lines = text.split(['\n', '\r']).filter(|l| !l.is_empty()).take(MAX_LINES).peekable();
        while let Some(l) = lines.next() {
            let mut whole = std::borrow::Cow::Borrowed(l);
            while let Some(more) = lines.next_if(|n| n.starts_with([' ', '\t'])) { if whole.len() + more.len() <= MAX_LINE { whole.to_mut().push_str(&more[1..]) } }
            if whole.len() > MAX_LINE { continue }
            let Some(line) = Line::parse(&whole) else { continue };
            match line.name.as_str() {
                "BEGIN" => {
                    let name = line.value.trim().to_ascii_uppercase();
                    calendar |= name == "VCALENDAR";
                    if open.len() >= 4 || too_deep > 0 { too_deep += 1; continue }
                    if name == "VEVENT" { events += 1; if events > MAX_EVENTS { return Err(Error::Invalid(t!("This calendar file has more than {MAX_EVENTS} events"))) } }
                    open.push(Part::new(&name));
                }
                "END" => {
                    if too_deep > 0 { too_deep -= 1; continue }
                    let Some(p) = open.pop() else { continue };
                    close(p, &mut open, &mut root);
                }
                _ if too_deep > 0 => {}
                _ => if let Some(p) = open.last_mut() { if p.lines.len() < 10_000 { p.lines.push(line) } }
            }
        }
        // Cut off: what came whole counts.
        while let Some(p) = open.pop() { if p.name == "VCALENDAR" { close(p, &mut open, &mut root) } }
        if !calendar { return Err(Error::Invalid(t!("This is not a calendar file").into())) }
        Ok(root)
    }
}
fn close(p: Part, open: &mut [Part], root: &mut Part) {
    match open.last_mut() {
        Some(o) if p.name != "VCALENDAR" => o.parts.push(p),
        _ if p.name == "VCALENDAR" => { root.lines.extend(p.lines); root.parts.extend(p.parts) }
        _ => root.parts.push(p),
    }
}

// ----------------------------------------------------------------- reading

struct Zones<'a> { parts: HashMap<&'a str, &'a Part>, known: HashMap<String, String>, /// For times that name none.
    here: String, /// Zones of the file's own that were compared with ours, and what counting out rules may still cost.
    odd: usize, work: i64, cut: usize }
/// No calendar has more zones of its own making.
const MAX_ODD: usize = 50;
impl Zones<'_> {
    fn name(&mut self, id: &str, day: i64) -> String {
        if let Some(n) = self.known.get(id) { return n.clone() }
        let part = self.parts.get(id).copied();
        let known = |n: &str| zones::zone(n).and_then(|z| z.iana_name().map(String::from));
        let n = known(id).or_else(|| known(part?.text("X-LIC-LOCATION"))).or_else(|| { let p = part.filter(|_| self.odd < MAX_ODD)?; self.odd += 1; alike(p, day, &self.here) }).unwrap_or_else(|| self.here.clone());
        if self.known.len() < 1000 { self.known.insert(id.into(), n.clone()); }
        n
    }
}
fn offset(s: &str) -> Option<i64> {
    let (sign, n) = match s.trim().split_at_checked(1)? { ("-", n) => (-1, n), ("+", n) => (1, n), _ => (1, s.trim()) };
    let two = |a: usize| n.get(a..a + 2).and_then(|x| x.parse::<i64>().ok());
    Some(sign * (two(0)? * 3600 + two(2)? * 60 + two(4).unwrap_or(0))).filter(|o| o.abs() <= 15 * 3600)
}
/// A zone that has a name of its own in the file: the one of ours whose clocks show the same all year.
fn alike(part: &Part, day: i64, here: &str) -> Option<String> {
    let (y, _, _) = zones::date(day);
    let mut rules: Vec<(i64, i64, i64, &str)> = part.parts.iter().filter_map(|p| {
        let (d, t, _) = stamp(p.text("DTSTART"))?;
        Some((d * DAY + t.unwrap_or(0), offset(p.text("TZOFFSETFROM"))?, offset(p.text("TZOFFSETTO"))?, p.text("RRULE")))
    }).collect();
    let before = rules.iter().min_by_key(|r| r.0)?.1;
    // The newest ones that have begun by then; those before them are over.
    rules.retain(|r| r.0 < days(y + 1, 1, 1) * DAY);
    rules.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    let mut turns: Vec<(i64, i64)> = vec![];
    for (first, from, to, rule) in rules.into_iter().take(10) {
        turns.push((first - from, to));
        // Clocks change on one day of the year. What says anything else is no rule for clocks.
        let Some(mut r) = Some(rule).filter(|r| r.len() < 200).and_then(Rule::parse).filter(|r| r.freq == Freq::Yearly && r.by_day.len() < 2 && r.by_month.len() < 2 && r.by_set_pos.len() < 2 && r.by_month_day.len() < 8) else { continue };
        // So a COUNT is a number of years.
        if let Some(n) = r.count.take() { r.until = Some(Until::Day(days(zones::date(first.div_euclid(DAY)).0 + (n - 1).min(10_000) * r.interval, 12, 31))) }
        let s = Series { first: first * 1000, all_day: true, zone: &TimeZone::UTC, rule: Some(&r), last: None, more: &[], without: &[] };
        turns.extend(s.starts(days(y - 1, 1, 1) * DAY * 1000, days(y + 1, 1, 2) * DAY * 1000, 10).into_iter().map(|t| (t / 1000 - from, to)));
    }
    turns.sort_unstable();
    let at = |utc: i64| -> Option<i64> { Some(turns.iter().rev().find(|t| t.0 <= utc).map_or(before, |t| t.1)) };
    let points: Vec<(i64, i64)> = (0..53).filter_map(|w| { let t = (days(y, 1, 3) + w * 7) * DAY; Some((t, at(t)?)) }).collect();
    if points.is_empty() { return None }
    let fits = |n: &str| zones::zone(n).is_some_and(|z| points.iter().all(|(t, o)| Timestamp::from_second(*t).is_ok_and(|x| i64::from(z.to_offset(x).seconds()) == *o)));
    if fits(here) { return Some(here.into()) }
    zones::WINDOWS.iter().map(|z| z.1).find(|n| fits(n)).map(String::from)
        // Clocks like no others: the hours of the day in question are right at least.
        .or_else(|| { let o = at(day * DAY)?; (o % 3600 == 0).then(|| if o == 0 { "UTC".into() } else { format!("Etc/GMT{:+}", -o / 3600) }) })
}

/// A moment, whether it is a whole day, and the zone.
type When = (i64, bool, String);
fn when(l: &Line, value: &str, z: &mut Zones) -> Option<When> {
    let (day, time, utc) = stamp(value)?;
    let Some(t) = time else { return Some((day * DAY * 1000, true, String::new())) };
    let name = if utc { "UTC".into() } else { match l.param("TZID") { Some(id) => z.name(id, day), None => z.here.clone() } };
    Some((moment(day * DAY + t, &zones::zone(&name)?)?, false, name))
}
/// `-P1DT2H30M`, in seconds.
pub fn duration(s: &str) -> Option<i64> {
    let s = s.trim();
    let (sign, s) = match s.strip_prefix('-') { Some(r) => (-1, r), None => (1, s.strip_prefix('+').unwrap_or(s)) };
    let (mut n, mut sum, mut any) = (None::<i64>, 0i64, false);
    for c in s.strip_prefix(['P', 'p'])?.chars() {
        if let Some(d) = c.to_digit(10) { n = Some(n.unwrap_or(0).checked_mul(10)?.checked_add(i64::from(d))?); continue }
        let unit = match c.to_ascii_uppercase() { 'T' => continue, 'W' => 7 * DAY, 'D' => DAY, 'H' => 3600, 'M' => 60, 'S' => 1, _ => return None };
        sum = sum.checked_add(n.take()?.checked_mul(unit)?)?;
        any = true;
    }
    (any && sum < 40_000 * DAY).then_some(sign * sum)
}

fn guest(l: &Line, organizer: bool) -> Option<Guest> {
    let v = l.value.trim();
    let mail = |s: &str| { let s = if s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:")) { &s[7..] } else { s }; Some(s.trim().to_lowercase()).filter(|s| valid_email(s) && s.len() <= 320) };
    let email = mail(v).or_else(|| l.param("EMAIL").and_then(mail))?;
    let answer = match l.param("PARTSTAT").map(str::to_ascii_uppercase).as_deref() { Some("ACCEPTED") => Answer::Yes, Some("TENTATIVE") => Answer::Maybe, Some("DECLINED") => Answer::No, _ if organizer => Answer::Yes, _ => Answer::Waiting };
    let name = l.param("CN").map(short).filter(|n| !n.eq_ignore_ascii_case(&email)).unwrap_or_default();
    Some(Guest { email, name, answer, organizer })
}

pub use super::meetings::link as join_link;

/// Whether a series is of whole days, the second of the day that it starts at, and by which clock.
type Shape = (bool, i64, TimeZone);
fn shape(start: i64, all_day: bool, zone: &str) -> Shape { let z = zones::zone(zone).unwrap_or(TimeZone::UTC); (all_day, if all_day { 0 } else { local(start, &z).rem_euclid(DAY) }, z) }
/// One VEVENT, and which time of a repeating one it stands for. `series`: the one that it belongs to, where that is known. A single time may
/// be a whole day in a series with hours, or the other way round, and still has the name that the series gives it.
fn event(p: &Part, z: &mut Zones, series: Option<&Shape>) -> Option<(Entry, Option<i64>)> {
    let first = p.line("DTSTART")?;
    let (start, all_day, zone) = when(first, &first.value, z)?;
    let end = p.line("DTEND").and_then(|l| when(l, &l.value, z)).filter(|e| e.1 == all_day).map(|e| e.0)
        .or_else(|| duration(p.text("DURATION")).map(|d| start + d * 1000)).unwrap_or(if all_day { start + DAY * 1000 } else { start });
    let end = end.max(if all_day { start + DAY * 1000 } else { start });
    let end_zone = p.line("DTEND").filter(|_| !all_day).and_then(|l| when(l, &l.value, z)).map(|w| w.2).filter(|n| !n.is_empty() && *n != zone).unwrap_or_default();
    let zoned = zones::zone(&zone).unwrap_or(TimeZone::UTC);
    let own = shape(start, all_day, &zone);
    // A day alone means the time of the event on that day.
    let one = |l: &Line, v: &str, z: &mut Zones, (all_day, time, zoned): &Shape| { let w = when(l, v.split('/').next()?, z)?; Some(if w.1 && !all_day { moment(w.0 / 1000 + time, zoned)? } else if !w.1 && *all_day { local(w.0, &zones::zone(&w.2)?).div_euclid(DAY) * DAY * 1000 } else { w.0 }) };
    let mut many = |name: &str| -> Vec<i64> {
        let mut v: Vec<i64> = vec![];
        for l in p.lines.iter().filter(|l| l.name == name) { for x in l.value.split(',') { if v.len() < MAX_TIMES { v.extend(one(l, x, z, &own)) } } }
        v.sort_unstable(); v.dedup(); v
    };
    let (more, without) = (many("RDATE"), many("EXDATE"));
    let of = p.line("RECURRENCE-ID").and_then(|l| one(l, &l.value, z, series.unwrap_or(&own)));
    let mut guests: Vec<Guest> = p.line("ORGANIZER").and_then(|l| guest(l, true)).into_iter().collect();
    let host_hidden = guests.is_empty() && !p.text("ORGANIZER").is_empty();
    for g in p.lines.iter().filter(|l| l.name == "ATTENDEE").take(MAX_GUESTS).filter_map(|l| guest(l, false)) {
        match guests.iter_mut().find(|x| x.email == g.email) { Some(x) => { x.answer = g.answer; if x.name.is_empty() { x.name = g.name } } None => guests.push(g) }
    }
    let mut alerts: Vec<i32> = p.named("VALARM").take(20).filter_map(|a| {
        let l = a.line("TRIGGER")?;
        let before = match duration(&l.value) {
            Some(d) if l.param("RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END")) => -d - (end - start) / 1000,
            Some(d) => -d,
            None => { let w = when(l, &l.value, z)?; let s = if all_day { moment(start / 1000, &zones::zone(&z.here)?)? } else { start }; (s - w.0) / 1000 }
        };
        i32::try_from(before / 60).ok().filter(|m| (-20_160..=60_480).contains(m))
    }).collect();
    alerts.sort_unstable(); alerts.dedup();
    let rule = p.text("RRULE");
    let (title, place, notes) = (short(p.text("SUMMARY")), short(p.text("LOCATION")), plain(p.text("DESCRIPTION"), MAX_NOTES));
    let links = ["X-GOOGLE-CONFERENCE", "CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK", "URL"].map(|n| p.text(n));
    let join = join_link(links.into_iter().chain([place.as_str(), notes.as_str()]));
    let changed = ["LAST-MODIFIED", "DTSTAMP"].iter().find_map(|n| { let l = p.line(n)?; when(l, &l.value, z) }).map_or(0, |w| w.0);
    let is = |n: &str, v: &str| p.text(n).eq_ignore_ascii_case(v);
    let free = is("TRANSP", "TRANSPARENT") || p.line("TRANSP").is_none() && is("X-MICROSOFT-CDO-BUSYSTATUS", "FREE");
    let mut repeats: String = rule.chars().filter(|c| !c.is_control()).take(2000).collect();
    if let Some(r) = Rule::parse(&repeats).filter(|r| r.count.is_some()) {
        let s = Series { first: start, all_day, zone: &zoned, rule: Some(&r), last: None, more: &[], without: &[] };
        if let Some(r) = s.cut(&mut z.work) { repeats = r.write(); z.cut += 1 }
    }
    let draft = EventDraft { calendar_id: 0, title, start, end, all_day, zone, place, notes, repeats, guests, alerts, free, end_zone, private: matches!(p.text("CLASS").to_ascii_uppercase().as_str(), "PRIVATE" | "CONFIDENTIAL"), color: crate::colors::by_name(p.text("COLOR")) };
    Some((Entry { more, without, join, sequence: p.text("SEQUENCE").parse().unwrap_or(0), changed, cancelled: is("STATUS", "CANCELLED"), host_hidden, ..Entry::new(draft) }, of))
}

/// Never the same for two events, always the same for one: for files that name none.
fn made_up(d: &EventDraft) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in format!("{}|{}|{}|{}|{}|{}", d.title, d.start, d.end, d.place, d.repeats, d.notes).bytes() { h = (h ^ u128::from(b)).wrapping_mul(0x0000000001000000000000000000013B) }
    format!("{h:032x}@made-up.ugot")
}

/// `here` is the zone of times that say none.
pub fn read(text: &str, here: &str) -> Result<File> { Ok(read_tree(&Part::read(text)?, here)) }
pub fn read_tree(root: &Part, here: &str) -> File {
    let here = Some(root.text("X-WR-TIMEZONE")).filter(|n| zones::zone(n).is_some()).map_or_else(|| here.to_string(), zones::named);
    let mut z = Zones { parts: root.named("VTIMEZONE").take(500).filter_map(|p| Some((p.line("TZID")?.value.trim(), p))).collect(), known: HashMap::new(), here, odd: 0, work: WORK, cut: 0 };
    let color = ["X-APPLE-CALENDAR-COLOR", "COLOR"].iter().find_map(|n| { let h = root.text(n).strip_prefix('#')?; u32::from_str_radix(h.get(..6)?, 16).ok() });
    let mut f = File { method: root.text("METHOD").to_ascii_uppercase(), name: short(root.text("X-WR-CALNAME")), color, ..File::default() };
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut lone: BTreeMap<usize, Vec<Moved>> = BTreeMap::new();
    let mut order: Vec<(String, Option<Entry>)> = vec![];
    let single = |p: &&Part| p.line("RECURRENCE-ID").is_some();
    let ids: HashSet<&str> = root.named("VEVENT").filter(single).map(|p| p.text("UID")).collect();
    let mut shapes: HashMap<&str, Shape> = HashMap::new();
    for p in root.named("VEVENT").filter(|p| !single(p) && ids.contains(p.text("UID"))) { if let Some(w) = p.line("DTSTART").and_then(|l| when(l, &l.value, &mut z)) { shapes.insert(p.text("UID"), shape(w.0, w.1, &w.2)); } }
    for p in root.named("VEVENT") {
        let Some((entry, of)) = event(p, &mut z, shapes.get(p.text("UID"))) else { f.unread += 1; continue };
        let uid = Some(p.text("UID").chars().filter(|c| !c.is_control()).take(1000).collect::<String>()).filter(|u| !u.is_empty()).unwrap_or_else(|| made_up(&entry.draft));
        let i = *at.entry(uid.clone()).or_insert_with(|| { order.push((uid, None)); order.len() - 1 });
        match of {
            Some(t) => { let v = lone.entry(i).or_default(); v.retain(|m| m.original_start != t || (m.entry.sequence, m.entry.changed) > (entry.sequence, entry.changed)); if !v.iter().any(|m| m.original_start == t) { v.push(Moved { original_start: t, entry }) } }
            None => if order[i].1.as_ref().is_none_or(|o| (o.sequence, o.changed) <= (entry.sequence, entry.changed)) { order[i].1 = Some(entry) },
        }
    }
    for (i, (uid, entry)) in order.into_iter().enumerate() {
        let times = lone.remove(&i).unwrap_or_default();
        match entry {
            Some(entry) => f.events.push(Found { uid, entry, times }),
            // Invited to some of the times only.
            None => f.events.extend(times.into_iter().map(|m| Found { uid: alone(&uid, m.original_start), entry: m.entry, times: vec![] })),
        }
    }
    f.cut = z.cut;
    f
}
/// The name of one time of an event of which the rest is not known.
pub fn alone(uid: &str, original_start: i64) -> String { format!("{uid}#{}Z", write_time(original_start.div_euclid(1000))) }

// ----------------------------------------------------------------- writing

fn time_line(name: &str, ms: i64, all_day: bool, zone: &str) -> Line {
    if all_day { return Line::new(name, write_day(ms.div_euclid(DAY * 1000))).with("VALUE", "DATE") }
    match zones::zone(zone).filter(|z| *z != TimeZone::UTC) {
        Some(z) => Line::new(name, write_time(local(ms, &z))).with("TZID", z.iana_name().unwrap_or("UTC")),
        None => Line::new(name, format!("{}Z", write_time(ms.div_euclid(1000)))),
    }
}
fn trigger(minutes: i32) -> String { let m = minutes.unsigned_abs(); format!("{}P{}", if minutes > 0 { "-" } else { "" }, if m != 0 && m % 1440 == 0 { format!("{}D", m / 1440) } else { format!("T{m}M") }) }
fn guest_line(g: &Guest) -> Line {
    let mut l = Line::new(if g.organizer { "ORGANIZER" } else { "ATTENDEE" }, format!("mailto:{}", g.email));
    if !g.name.is_empty() { l.set("CN", &g.name) }
    if !g.organizer { l.set("PARTSTAT", part_stat(g.answer)); if g.answer == Answer::Waiting { l.set("RSVP", "TRUE") } }
    l
}
pub fn part_stat(a: Answer) -> &'static str { match a { Answer::Waiting => "NEEDS-ACTION", Answer::Yes => "ACCEPTED", Answer::Maybe => "TENTATIVE", Answer::No => "DECLINED" } }

/// Single times that do not happen are left out by the event itself.
fn with_gaps(f: &Found) -> Found {
    let mut f = f.clone();
    f.entry.without.extend(f.times.iter().filter(|m| m.entry.cancelled).map(|m| m.original_start));
    f.entry.without.sort_unstable();
    f.entry.without.dedup();
    f.times.retain(|m| !m.entry.cancelled);
    f
}
fn event_part(uid: &str, e: &Entry, of: Option<i64>, series: &EventDraft) -> Part {
    let d = &e.draft;
    let mut p = Part::new("VEVENT");
    p.lines.push(Line::new("UID", uid));
    p.lines.push(Line::new("DTSTAMP", format!("{}Z", write_time(now_ms() / 1000))));
    if let Some(t) = of { p.lines.push(time_line("RECURRENCE-ID", t, series.all_day, &series.zone)) }
    p.lines.push(time_line("DTSTART", d.start, d.all_day, &d.zone));
    p.lines.push(time_line("DTEND", d.end, d.all_day, if d.end_zone.is_empty() { &d.zone } else { &d.end_zone }));
    if of.is_none() {
        if !d.repeats.is_empty() { p.lines.push(Line::new("RRULE", d.repeats.as_str())) }
        for t in &e.more { p.lines.push(time_line("RDATE", *t, d.all_day, &d.zone)) }
        for t in &e.without { p.lines.push(time_line("EXDATE", *t, d.all_day, &d.zone)) }
    }
    p.lines.push(Line::new("SUMMARY", escaped(&d.title)));
    if !d.place.is_empty() { p.lines.push(Line::new("LOCATION", escaped(&d.place))) }
    if !d.notes.is_empty() { p.lines.push(Line::new("DESCRIPTION", escaped(&d.notes))) }
    p.lines.push(Line::new("TRANSP", if d.free { "TRANSPARENT" } else { "OPAQUE" }));
    if d.private { p.lines.push(Line::new("CLASS", "PRIVATE")) }
    if let Some(c) = d.color { p.lines.push(Line::new("COLOR", crate::colors::name(c))) }
    p.lines.push(Line::new("SEQUENCE", e.sequence.to_string()));
    if e.cancelled { p.lines.push(Line::new("STATUS", "CANCELLED")) }
    // Without the host, guests would become somebody else's.
    if !e.host_hidden && (d.guests.iter().any(|g| !g.organizer) || d.guests.len() > 1) {
        p.lines.extend(d.guests.iter().filter(|g| g.organizer).map(guest_line));
        p.lines.extend(d.guests.iter().map(|g| guest_line(&Guest { organizer: false, ..g.clone() })));
    }
    for a in &d.alerts {
        let mut v = Part::new("VALARM");
        v.lines = vec![Line::new("ACTION", "DISPLAY"), Line::new("DESCRIPTION", escaped(&d.title)), Line::new("TRIGGER", trigger(*a))];
        p.parts.push(v);
    }
    p
}
/// When the clocks change there, from the year before the event.
fn zone_part(name: &str, from: i64) -> Option<Part> {
    let z = zones::zone(name)?;
    let mut p = Part::new("VTIMEZONE");
    p.lines.push(Line::new("TZID", z.iana_name()?));
    let offset = |s: i32| { let a = s.unsigned_abs(); format!("{}{:02}{:02}{}", if s < 0 { '-' } else { '+' }, a / 3600, a / 60 % 60, if a % 60 == 0 { String::new() } else { format!("{:02}", a % 60) }) };
    let part = |start: i64, before: i32, after: i32, dst: bool, rule: Option<String>| {
        let mut o = Part::new(if dst { "DAYLIGHT" } else { "STANDARD" });
        o.lines = vec![Line::new("DTSTART", write_time(start + i64::from(before))), Line::new("TZOFFSETFROM", offset(before)), Line::new("TZOFFSETTO", offset(after))];
        if let Some(r) = rule { o.lines.push(Line::new("RRULE", r)) }
        o
    };
    let (y, _, _) = zones::date(from.div_euclid(DAY * 1000));
    let begin = Timestamp::from_second(days(y - 1, 1, 1) * DAY).ok()?;
    let first = z.to_offset(begin).seconds();
    let mut before = first;
    let mut all: Vec<(i64, i32, i32, bool)> = vec![];
    for t in z.following(begin).take(24) { let (s, after) = (t.timestamp().as_second(), t.offset().seconds()); if after != before { all.push((s, before, after, t.dst().is_dst())) } before = after; }
    // The first two for ever, if the following years agree with them.
    let rule = |i: usize| -> Option<String> {
        let mine: Vec<i64> = all.iter().skip(i).step_by(2).map(|t| t.0 + i64::from(t.1)).collect();
        if mine.len() < 6 { return None }
        let (_, m, d) = zones::date(mine[0].div_euclid(DAY));
        let wd = zones::weekday(mine[0].div_euclid(DAY));
        [((d - 1) / 7 + 1) as i32, -1].into_iter().map(|n| Rule { by_day: vec![(n, wd)], by_month: vec![m], ..Rule::parse("FREQ=YEARLY").expect("a rule") })
            .find(|r| Series { first: mine[0] * 1000, all_day: true, zone: &TimeZone::UTC, rule: Some(r), last: None, more: &[], without: &[] }.starts(0, i64::MAX, mine.len()).iter().map(|t| t / 1000).eq(mine.iter().copied())).map(|r| r.write())
    };
    if let (Some(a), Some(b)) = (rule(0), rule(1)) { for (i, r) in [(0, a), (1, b)] { let t = all[i]; p.parts.push(part(t.0, t.1, t.2, t.3, Some(r))) } }
    else { p.parts.push(part(begin.as_second(), first, first, false, None)); for t in all { p.parts.push(part(t.0, t.1, t.2, t.3, None)) } }
    Some(p)
}
fn add_zones(root: &mut Part) {
    let mut need: BTreeMap<String, i64> = BTreeMap::new();
    for l in root.named("VEVENT").flat_map(|p| &p.lines) { if let (Some(id), Some((d, ..))) = (l.param("TZID"), stamp(l.value.split(',').next().unwrap_or_default())) { let e = need.entry(id.into()).or_insert(i64::MAX); *e = (*e).min(d) } }
    let had: Vec<String> = root.named("VTIMEZONE").map(|p| p.text("TZID").into()).collect();
    let new: Vec<Part> = need.into_iter().filter(|(id, _)| !had.contains(id)).filter_map(|(id, d)| zone_part(&id, d.saturating_mul(DAY * 1000))).collect();
    root.parts.splice(0..0, new);
}

/// The color is the user's own business.
fn plainly(root: &mut Part) { for p in root.parts.iter_mut() { p.lines.retain(|l| l.name != "COLOR") } }

/// `method` as in a mail about it, or empty for a file.
pub fn write(events: &[Found], method: &str) -> String {
    let mut root = Part::new("VCALENDAR");
    root.lines = vec![Line::new("VERSION", "2.0"), Line::new("PRODID", HEAD), Line::new("CALSCALE", "GREGORIAN")];
    if !method.is_empty() { root.lines.push(Line::new("METHOD", method)) }
    for f in events {
        // To somebody it has to be said that one time does not happen.
        let f = if method == "CANCEL" { f.clone() } else { with_gaps(f) };
        root.parts.push(event_part(&f.uid, &f.entry, None, &f.entry.draft));
        for m in &f.times { root.parts.push(event_part(&f.uid, &m.entry, Some(m.original_start), &f.entry.draft)) }
    }
    if !method.is_empty() { plainly(&mut root) }
    add_zones(&mut root);
    root.write()
}
/// Only these times of an event, for a mail that is about nothing else.
pub fn write_times(f: &Found, method: &str) -> String {
    let mut root = Part::new("VCALENDAR");
    root.lines = vec![Line::new("VERSION", "2.0"), Line::new("PRODID", HEAD), Line::new("CALSCALE", "GREGORIAN"), Line::new("METHOD", method)];
    for m in &f.times { root.parts.push(event_part(&f.uid, &m.entry, Some(m.original_start), &f.entry.draft)) }
    plainly(&mut root);
    add_zones(&mut root);
    root.write()
}

/// Makes `raw` say what `f` says, and leaves everything else in it as it is. `quiet`: its server must not mail the guests by itself (RFC 6638).
pub fn edit(raw: &str, f: &Found, quiet: bool) -> Result<String> {
    let mut root = Part::read(raw)?;
    let mut had = read_tree(&root, "UTC").events.into_iter().find(|e| e.uid == f.uid).ok_or_else(|| Error::Invalid(t!("This event can only be changed where it comes from").into()))?;
    let mut f = with_gaps(f);
    for m in &mut f.times { m.entry = m.entry.over(had.times.iter().find(|h| h.original_start == m.original_start).map_or(&had.entry, |h| &h.entry)) }
    f.entry = f.entry.over(&had.entry);
    let hidden = had.entry.host_hidden || had.times.iter().any(|m| m.entry.host_hidden);
    for f in [&mut had, &mut f] { for e in f.times.iter_mut().map(|m| &mut m.entry).chain([&mut f.entry]) { e.host_hidden = hidden } }
    let mut z = Zones { parts: HashMap::new(), known: HashMap::new(), here: "UTC".into(), odd: 0, work: WORK, cut: 0 };
    let mine = |p: &Part| p.name == "VEVENT" && p.text("UID") == f.uid;
    let mut done = vec![];
    let series = shape(had.entry.draft.start, had.entry.draft.all_day, &had.entry.draft.zone);
    let parts = std::mem::take(&mut root.parts);
    let copies: Vec<Part> = parts.iter().filter(|p| p.name == "VTIMEZONE").cloned().collect();
    z.parts = copies.iter().filter_map(|p| Some((p.line("TZID")?.value.trim(), p))).collect();
    for mut p in parts {
        if !mine(&p) { root.parts.push(p); continue }
        let of = if p.line("RECURRENCE-ID").is_some() { event(&p, &mut z, Some(&series)).and_then(|e| e.1).map(|x| had.times.iter().map(|m| m.original_start).min_by_key(|t| (t - x).abs()).unwrap_or(x)) } else { None };
        if p.line("RECURRENCE-ID").is_some() {
            let (Some(t), Some(now)) = (of, f.times.iter().find(|m| Some(m.original_start) == of)) else { continue };
            let Some(old) = had.times.iter().find(|m| m.original_start == t) else { continue };
            merge(&mut p, &event_part(&f.uid, &old.entry, None, &had.entry.draft), &event_part(&f.uid, &now.entry, None, &f.entry.draft));
            // Its name is the start by the rule, which may have moved.
            if had.entry.draft.zone != f.entry.draft.zone || !had.times.iter().any(|m| m.original_start == t) { p.lines.retain(|l| l.name != "RECURRENCE-ID"); p.lines.push(time_line("RECURRENCE-ID", t, f.entry.draft.all_day, &f.entry.draft.zone)) }
            done.push(t);
        } else { merge(&mut p, &event_part(&f.uid, &had.entry, None, &had.entry.draft), &event_part(&f.uid, &f.entry, None, &f.entry.draft)) }
        root.parts.push(p);
    }
    // One more that differs is as the others in all that Ugot does not know, also in people whom it cannot read.
    let whole = root.parts.iter().find(|p| mine(p) && p.line("RECURRENCE-ID").is_none()).cloned();
    for m in f.times.iter().filter(|m| !done.contains(&m.original_start)) {
        let new = event_part(&f.uid, &m.entry, Some(m.original_start), &f.entry.draft);
        let Some(mut p) = whole.clone() else { root.parts.push(new); continue };
        merge(&mut p, &event_part(&f.uid, &f.entry, None, &f.entry.draft), &new);
        const OWN: [&str; 9] = ["DTSTART", "DTEND", "DURATION", "RRULE", "RDATE", "EXRULE", "EXDATE", "RECURRENCE-ID", "CREATED"];
        p.lines.retain(|l| !OWN.contains(&l.name.as_str()));
        p.lines.extend(new.lines.iter().filter(|l| OWN.contains(&l.name.as_str())).cloned());
        p.parts.retain(|a| a.name != "VALARM");
        p.parts.extend(new.parts);
        root.parts.push(p);
    }
    root.lines.retain(|l| l.name != "METHOD");
    // A server that hears this about the host stops passing on answers, and changes that come from them. So only where something is said.
    let people = |e: &Entry| { let mut g: Vec<_> = e.draft.guests.iter().map(|g| (g.email.clone(), g.answer)).collect(); g.sort_unstable_by(|a, b| a.0.cmp(&b.0)); g };
    let said = |f: &Found| (people(&f.entry), f.times.iter().map(|m| (m.original_start, people(&m.entry))).filter(|m| m.1 != people(&f.entry)).collect::<Vec<_>>());
    let guest = f.entry.host_hidden || f.entry.draft.guests.iter().any(|g| g.organizer && f.entry.me.as_ref().is_some_and(|m| *m != g.email));
    // A guest who takes a time out of the series declines it for the server, which tells the host (RFC 6638, 3.2.2.3). What a server makes of
    // an earlier end is not written anywhere.
    let leaves = f.entry.without.iter().any(|t| !had.entry.without.contains(t)) || ends_elsewhere(&had.entry.draft.repeats, &f.entry.draft.repeats);
    if quiet && !(guest && !leaves && said(&had) == said(&f)) { hush(&mut root) }
    add_zones(&mut root);
    Ok(root.write())
}
/// Whether its server leaves the host of this event alone, and may keep back what the host changes.
pub fn is_quiet(raw: &str) -> bool { Part::read(raw).is_ok_and(|r| r.named("VEVENT").flat_map(|p| &p.lines).any(|l| l.name == "ORGANIZER" && l.param("SCHEDULE-AGENT").is_some_and(|a| !a.eq_ignore_ascii_case("SERVER")))) }
/// The same event under another name, for one that is made anew from what it was. Only for a file with one event.
pub fn renamed(raw: &str, uid: &str) -> Result<String> {
    let mut root = Part::read(raw)?;
    for p in root.parts.iter_mut().filter(|p| p.name == "VEVENT") { p.lines.retain(|l| l.name != "UID"); p.lines.insert(0, Line::new("UID", uid)) }
    Ok(root.write())
}
/// For a new event on a server that mails guests by itself.
pub fn quiet(text: &str) -> Result<String> { let mut p = Part::read(text)?; hush(&mut p); Ok(p.write()) }
fn hush(root: &mut Part) { for l in root.parts.iter_mut().filter(|p| p.name == "VEVENT").flat_map(|p| &mut p.lines).filter(|l| matches!(l.name.as_str(), "ATTENDEE" | "ORGANIZER")) { l.set("SCHEDULE-AGENT", "CLIENT") } }

/// `old` and `new` are written the same way, so where they are alike the user changed nothing.
fn merge(p: &mut Part, old: &Part, new: &Part) {
    let all = |p: &Part, n: &str| p.lines.iter().filter(|l| l.name == n).cloned().collect::<Vec<_>>();
    for n in ["DTSTART", "DTEND", "RRULE", "RDATE", "EXDATE", "SUMMARY", "LOCATION", "DESCRIPTION", "TRANSP", "CLASS", "COLOR", "STATUS", "ORGANIZER"] {
        let (a, b) = (all(old, n), all(new, n));
        if a == b { continue }
        p.lines.retain(|l| l.name != n && !(n == "DTEND" && l.name == "DURATION") && !(n == "DESCRIPTION" && l.name == "X-ALT-DESC"));
        p.lines.extend(b);
    }
    // With a length instead of an end, the end moves with the start by itself.
    if p.line("DURATION").is_some() && all(old, "DTSTART") != all(new, "DTSTART") { p.lines.retain(|l| l.name != "DURATION" && l.name != "DTEND"); p.lines.extend(all(new, "DTEND")) }
    let want = all(new, "ATTENDEE");
    if all(old, "ATTENDEE") != want {
        let who = |l: &Line| guest(l, false).map(|g| g.email);
        p.lines.retain(|l| l.name != "ATTENDEE" || want.iter().any(|w| who(w) == who(l)));
        for w in want { match p.lines.iter_mut().find(|l| l.name == "ATTENDEE" && who(l) == who(&w)) { Some(l) => if let Some(s) = w.param("PARTSTAT") { if guest(l, false).map(|g| part_stat(g.answer)) != Some(s) { l.set("PARTSTAT", s); if s != "NEEDS-ACTION" { l.params.retain(|x| x.0 != "RSVP") } } }, None => p.lines.push(w) } }
    }
    if old.parts != new.parts { p.parts.retain(|a| a.name != "VALARM"); p.parts.extend(new.parts.iter().cloned()) }
    p.lines.retain(|l| !matches!(l.name.as_str(), "SEQUENCE" | "DTSTAMP" | "LAST-MODIFIED"));
    p.lines.extend(all(new, "SEQUENCE"));
    p.lines.extend(all(new, "DTSTAMP"));
    p.lines.push(Line::new("LAST-MODIFIED", new.text("DTSTAMP")));
}
