//! What somebody looks for: a list of parts, each of which can stand as a chip on a screen or be typed, such as
//! `from:ana -in:trash "two words"`. Reading what is written gives the same parts again.
//!
//! The operators are English in every language:
//! `from: to: with: subject: account:`, `in:inbox sent archive trash spam anywhere` or a folder,
//! `is:unread read starred unstarred vip`, `has:file pdf image document sheet slides video audio archive invitation` or an ending,
//! `filename: larger: smaller:`, `before: after: on:` with a day, month or year, `older: newer:` such as `30d`, `2w`, `6m`, `1y`.
//! A minus before any of them, or before a word, leaves out what fits.

mod find;
mod marks;
pub use find::{Counts, Found, Hit, Look, FEW};

use crate::{zones::Zone, Attachment};
use chrono::{Datelike, Duration, Months, NaiveDate, NaiveTime};
use std::fmt;

/// All of it has to fit, but several accounts, or several of [`Place`] that are no folders, mean any of these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query { pub parts: Vec<Part> }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part { /// Leaves out what fits.
    pub not: bool, pub what: What }

/// Texts are best made with [`Query::read`] or [`Part::new`], which leave out what cannot be typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// A word, by its beginning, or several in this order. Accents and capitals do not matter.
    Word(String),
    /// Name or address. `me` is any of the user's own.
    From(String), To(String), Subject(String),
    /// To, from or in copy.
    With(String),
    /// Its address, name or group.
    Account(String),
    In(Place),
    /// Earlier than this began.
    Before(Date),
    /// From when this began, so `after:2024 before:2025` is the same as `on:2024`.
    After(Date), On(Date), Older(Ago), Newer(Ago),
    HasFile(Option<Kind>), /// Part of the name of a file.
    FileName(String),
    /// Of its files, in bytes. The mail server counts the whole message.
    Larger(u64), Smaller(u64),
    Unread, Starred, Vip,
    /// Typed like an operator, but it makes no sense, or not yet. It is not searched for, so a screen should say so.
    Unclear(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place { Inbox, Sent, Archive, Trash, Spam, /// Spam too, which otherwise is only counted.
    Anywhere, /// One of the user's own, by its name or the end of its path.
    Folder(String) }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Date { Year(i32), Month(i32, u32), Day(NaiveDate), Today, Yesterday }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ago { pub n: u32, pub unit: Unit }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit { Days, Weeks, Months, Years }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Kind { Pdf, Image, Document, Sheet, Slides, Video, Audio, Archive, Invitation, /// Any other ending, in small letters.
    Ending(String) }

const OPERATORS: &[&str] = &["from", "to", "cc", "with", "subject", "account", "in", "is", "has", "before", "after", "on", "older", "older_than", "newer", "newer_than", "filename", "larger", "smaller"];
fn is_quote(c: char) -> bool { matches!(c, '"' | '“' | '”' | '„' | '«' | '»') }
/// As it can be typed: without quotes and line breaks.
fn tidy(s: &str) -> String { s.split(|c: char| c.is_whitespace() || c.is_control() || is_quote(c)).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ") }
fn quoted(s: &str) -> String { if s.contains(char::is_whitespace) || s.is_empty() { format!("\"{s}\"") } else { s.into() } }

/// One part, and whatever follows. No part for an operator without a value.
fn next(rest: &str) -> (Option<Part>, &str) {
    let not = rest.len() > 1 && rest.starts_with('-') && !rest[1..].starts_with(char::is_whitespace);
    let mut rest = if not { &rest[1..] } else { rest };
    let mut op = "";
    for k in OPERATORS {
        let Some(after) = rest.get(..k.len()).filter(|h| h.eq_ignore_ascii_case(k)).and_then(|_| rest[k.len()..].strip_prefix(':').or_else(|| rest[k.len()..].strip_prefix('：'))) else { continue };
        (op, rest) = (k, after);
        break;
    }
    let (v, after) = match rest.strip_prefix(is_quote) { Some(r) => r.split_once(is_quote).unwrap_or((r, "")), None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")) };
    let v = tidy(v);
    ((!v.is_empty()).then(|| meant(op, v, not)), after)
}

fn meant(op: &str, v: String, mut not: bool) -> Part {
    let low = v.to_lowercase();
    let what = match op {
        "" => Some(What::Word(v.clone())),
        "from" => Some(What::From(v.clone())),
        "to" | "cc" => Some(What::To(v.clone())),
        "with" => Some(What::With(v.clone())),
        "subject" => Some(What::Subject(v.clone())),
        "account" => Some(What::Account(v.clone())),
        "filename" => Some(What::FileName(v.clone())),
        "in" => Some(What::In(Place::called(&v))),
        "is" => match low.as_str() { "unread" => Some(What::Unread), "read" => { not = !not; Some(What::Unread) } "starred" => Some(What::Starred), "unstarred" => { not = !not; Some(What::Starred) } "vip" => Some(What::Vip), _ => None },
        "has" => match low.as_str() { "attachment" | "attachments" | "file" | "files" => Some(What::HasFile(None)), k => Kind::called(k).map(|k| What::HasFile(Some(k))) },
        "before" => Date::read(&low).map(What::Before),
        "after" => Date::read(&low).map(What::After),
        "on" => Date::read(&low).map(What::On),
        "older" | "older_than" => Ago::read(&low).map(What::Older),
        "newer" | "newer_than" => Ago::read(&low).map(What::Newer),
        "larger" => size(&low).map(What::Larger),
        _ => size(&low).map(What::Smaller),
    };
    Part { not, what: what.unwrap_or_else(|| What::Unclear(format!("{op}:{}", quoted(&v)))) }
}

impl Part {
    /// `None` if there is nothing in it.
    pub fn new(not: bool, what: What) -> Option<Part> { next(&Part { not, what }.to_string()).0 }
}
impl Query {
    pub fn read(text: &str) -> Query {
        let (mut parts, mut rest) = (vec![], text.trim_start());
        while !rest.is_empty() {
            let (p, after) = next(rest);
            parts.extend(p);
            rest = after.trim_start();
        }
        Query { parts }
    }
    /// What [`Store::search`](crate::Store::search) has always understood, and which bin was asked for last. Programs rely on it: here a minus says nothing, and a date is a word.
    fn simple(text: &str) -> (Query, Option<Place>) {
        let (mut parts, mut bin, mut rest) = (vec![], None, text.trim_start());
        while !rest.is_empty() {
            let mut op = "";
            for k in ["from", "to", "with", "subject", "is", "has", "in"] {
                if rest.get(..k.len()).is_some_and(|h| h.eq_ignore_ascii_case(k)) && rest[k.len()..].starts_with(':') { op = k; rest = &rest[k.len() + 1..]; break; }
            }
            let (v, next) = if let Some(r) = rest.strip_prefix('"') { r.split_once('"').unwrap_or((r, "")) } else { rest.split_once(char::is_whitespace).unwrap_or((rest, "")) };
            rest = next.trim_start();
            let v = v.trim().to_string();
            if v.is_empty() { continue }
            let what = match (op, v.as_str()) {
                ("from", _) => What::From(v), ("to", _) => What::To(v), ("with", _) => What::With(v), ("subject", _) => What::Subject(v),
                ("is", "unread") => What::Unread, ("is", "starred") => What::Starred, ("is", "vip") => What::Vip, ("has", _) => What::HasFile(None),
                ("in", _) => match v.to_lowercase().as_str() { "spam" | "junk" => { bin = Some(Place::Spam); continue } "trash" | "bin" => { bin = Some(Place::Trash); continue } _ => What::In(Place::Folder(v)) },
                _ => What::Word(v),
            };
            parts.push(Part { not: false, what });
        }
        (Query { parts }, bin)
    }
    /// Nothing that could be searched for.
    pub fn is_empty(&self) -> bool { self.parts.iter().all(|p| matches!(p.what, What::Unclear(_))) }
    /// What was not understood, to say so.
    pub fn unclear(&self) -> impl Iterator<Item = &str> { self.parts.iter().filter_map(|p| match &p.what { What::Unclear(s) => Some(s.as_str()), _ => None }) }
    /// The places it is limited to. None: everywhere, with spam only counted.
    pub fn places(&self) -> impl Iterator<Item = &Place> { self.parts.iter().filter(|p| !p.not).filter_map(|p| match &p.what { What::In(x) => Some(x), _ => None }) }
    /// Between which times, the later one not included. Where a day begins depends on the zone.
    pub fn times(&self, now: i64, zone: &Zone) -> Vec<Times> {
        self.parts.iter().filter_map(|p| {
            let t = |from, to| Times { not: p.not, from, to };
            Some(match &p.what {
                What::Before(d) => t(None, Some(d.span(now, zone).0)),
                What::After(d) => t(Some(d.span(now, zone).0), None),
                What::On(d) => { let (a, b) = d.span(now, zone); t(Some(a), Some(b)) }
                What::Older(a) => t(None, Some(a.moment(now, zone))),
                What::Newer(a) => t(Some(a.moment(now, zone)), None),
                _ => return None,
            })
        }).collect()
    }
}
/// See [`Query::times`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times { pub not: bool, pub from: Option<i64>, pub to: Option<i64> }

impl What {
    /// Whether files like these are asked for. `None` if it is not about files. The sizes of all of them count together.
    pub fn fits_files(&self, files: &[Attachment]) -> Option<bool> {
        let size = || files.iter().map(|f| f.size).fold(0, u64::saturating_add);
        Some(match self {
            What::HasFile(None) => !files.is_empty(),
            What::HasFile(Some(k)) => files.iter().any(|f| k.fits(f)),
            What::FileName(v) => { let v = marks::folded(v); files.iter().any(|f| marks::folded(&f.filename).contains(&v)) }
            What::Larger(n) => size() >= *n,
            What::Smaller(n) => size() < *n,
            _ => return None,
        })
    }
}
impl Place {
    fn called(v: &str) -> Place {
        match v.to_lowercase().as_str() { "inbox" => Place::Inbox, "sent" => Place::Sent, "archive" => Place::Archive, "trash" | "bin" | "deleted" => Place::Trash, "spam" | "junk" => Place::Spam, "anywhere" => Place::Anywhere, _ => Place::Folder(v.into()) }
    }
}
impl Kind {
    fn called(v: &str) -> Option<Kind> {
        Some(match v { "pdf" => Kind::Pdf, "image" | "photo" | "picture" => Kind::Image, "document" | "doc" => Kind::Document, "sheet" | "spreadsheet" => Kind::Sheet, "slides" | "presentation" => Kind::Slides, "video" => Kind::Video, "audio" => Kind::Audio, "archive" => Kind::Archive, "invitation" | "invite" => Kind::Invitation,
            v => Kind::Ending(v.trim_start_matches('.').chars().all(char::is_alphanumeric).then(|| v.trim_start_matches('.').to_string()).filter(|v| (1..9).contains(&v.len()))?) })
    }
    fn name(&self) -> &str { match self { Kind::Pdf => "pdf", Kind::Image => "image", Kind::Document => "document", Kind::Sheet => "sheet", Kind::Slides => "slides", Kind::Video => "video", Kind::Audio => "audio", Kind::Archive => "archive", Kind::Invitation => "invitation", Kind::Ending(e) => e } }
    /// The endings that files of this kind have. Mail programs often do not say what they send.
    pub fn endings(&self) -> &[&str] {
        match self {
            Kind::Pdf => &["pdf"], Kind::Image => &["jpg", "jpeg", "png", "gif", "heic", "webp", "tif", "tiff", "bmp", "svg"], Kind::Document => &["doc", "docx", "odt", "rtf", "txt", "pages", "md"], Kind::Sheet => &["xls", "xlsx", "xlsm", "ods", "csv", "numbers"],
            Kind::Slides => &["ppt", "pptx", "odp", "key"], Kind::Video => &["mp4", "mov", "avi", "mkv", "webm", "m4v"], Kind::Audio => &["mp3", "m4a", "wav", "ogg", "flac", "aac"], Kind::Archive => &["zip", "rar", "7z", "gz", "tar", "tgz"], Kind::Invitation => &["ics"], Kind::Ending(_) => &[],
        }
    }
    pub fn fits(&self, f: &Attachment) -> bool {
        let (name, mime) = (f.filename.to_lowercase(), f.mime.to_lowercase());
        let end = name.rsplit_once('.').map_or("", |x| x.1);
        self.endings().contains(&end) || match self {
            Kind::Pdf => mime == "application/pdf", Kind::Image => mime.starts_with("image/"), Kind::Video => mime.starts_with("video/"), Kind::Audio => mime.starts_with("audio/"), Kind::Archive => mime == "application/zip", Kind::Invitation => mime == "text/calendar",
            Kind::Document => mime == "application/msword" || mime.contains("wordprocessing") || mime.contains("opendocument.text"), Kind::Sheet => mime == "application/vnd.ms-excel" || mime.contains("spreadsheet"), Kind::Slides => mime == "application/vnd.ms-powerpoint" || mime.contains("presentation"),
            Kind::Ending(e) => end == e,
        }
    }
}

impl Date {
    /// `2024`, `2024-03`, `2024-03-09`, also with `/` or `.`, `9.3.2024`, `today`, `yesterday`.
    fn read(v: &str) -> Option<Date> {
        match v { "today" => return Some(Date::Today), "yesterday" => return Some(Date::Yesterday), _ => {} }
        let sep = ['-', '/', '.'].into_iter().find(|c| v.contains(*c)).unwrap_or('-');
        let n: Vec<&str> = v.trim_end_matches(sep).split(sep).collect();
        let num = |s: &str| (s.len() <= 4 && s.chars().all(|c| c.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten();
        let year = |s: &str| num(s).filter(|y| (1970..=2200).contains(y)).map(|y| y as i32);
        let day = |y, m, d| NaiveDate::from_ymd_opt(year(y)?, num(m)?, num(d)?).map(Date::Day);
        match n[..] {
            [y] => year(y).map(Date::Year),
            [y, m] => Some(Date::Month(year(y)?, num(m).filter(|m| (1..=12).contains(m))?)),
            // With slashes nobody knows whether the day or the month comes first.
            [d, m, y] if sep == '.' && y.len() == 4 => day(y, m, d),
            [y, m, d] => day(y, m, d),
            _ => None,
        }
    }
    /// The days it is made of, the last one not included.
    pub fn days(self, today: NaiveDate) -> (NaiveDate, NaiveDate) {
        let first = |y, m| NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(today);
        match self {
            Date::Year(y) => (first(y, 1), first(y + 1, 1)),
            Date::Month(y, m) => (first(y, m), if m > 11 { first(y + 1, 1) } else { first(y, m + 1) }),
            Date::Day(d) => (d, d + Duration::days(1)),
            Date::Today => (today, today + Duration::days(1)),
            Date::Yesterday => (today - Duration::days(1), today),
        }
    }
    fn span(self, now: i64, z: &Zone) -> (i64, i64) { let (a, b) = self.days(z.clock(now).date()); (begins(a, z), begins(b, z)) }
}
/// When a day begins. Where summer time skips midnight, an hour later.
fn begins(d: NaiveDate, z: &Zone) -> i64 { let t = d.and_time(NaiveTime::MIN); z.moment(t).or_else(|| z.moment(t + Duration::hours(1))).unwrap_or(t.and_utc().timestamp_millis()) }
impl Ago {
    fn read(v: &str) -> Option<Ago> {
        let i = v.find(|c: char| !c.is_ascii_digit())?;
        let unit = match v[i..].trim() { "d" | "day" | "days" => Unit::Days, "w" | "week" | "weeks" => Unit::Weeks, "m" | "month" | "months" => Unit::Months, "y" | "year" | "years" => Unit::Years, _ => return None };
        Some(Ago { n: v[..i].parse().ok().filter(|n| (1..=9999).contains(n))?, unit })
    }
    fn moment(self, now: i64, z: &Zone) -> i64 {
        let t = z.clock(now);
        let back = match self.unit { Unit::Days => Some(t - Duration::days(self.n.into())), Unit::Weeks => Some(t - Duration::weeks(self.n.into())), Unit::Months => t.checked_sub_months(Months::new(self.n)), Unit::Years => t.checked_sub_months(Months::new(self.n.saturating_mul(12))) };
        back.and_then(|b| z.moment(b).or_else(|| z.moment(b + Duration::hours(1)))).unwrap_or(0)
    }
}
fn size(v: &str) -> Option<u64> {
    let i = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    let by = match v[i..].trim() { "" | "b" => 1, "k" | "kb" => 1 << 10, "m" | "mb" => 1 << 20, "g" | "gb" => 1 << 30, _ => return None };
    v[..i].parse::<u64>().ok()?.checked_mul(by).filter(|n| (1..=1 << 40).contains(n))
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Date::Year(y) => write!(f, "{y}"), Date::Month(y, m) => write!(f, "{y}-{m:02}"), Date::Day(d) => write!(f, "{}-{:02}-{:02}", d.year(), d.month(), d.day()), Date::Today => f.write_str("today"), Date::Yesterday => f.write_str("yesterday") }
    }
}
impl fmt::Display for Ago {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}{}", self.n, match self.unit { Unit::Days => "d", Unit::Weeks => "w", Unit::Months => "m", Unit::Years => "y" }) }
}
impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.not { f.write_str("-")? }
        let text = |v: &str| quoted(&tidy(v));
        let bytes = |n: u64| [(30, "G"), (20, "M"), (10, "K")].into_iter().find(|(s, _)| n >> s > 0 && n % (1 << s) == 0).map_or(n.to_string(), |(s, u)| format!("{}{u}", n >> s));
        match &self.what {
            What::Word(v) => {
                let v = tidy(v);
                // What would be read as something else.
                if next(&v).0 == Some(Part { not: false, what: What::Word(v.clone()) }) && !v.contains(' ') { f.write_str(&v) } else { write!(f, "\"{v}\"") }
            }
            What::From(v) => write!(f, "from:{}", text(v)),
            What::To(v) => write!(f, "to:{}", text(v)),
            What::With(v) => write!(f, "with:{}", text(v)),
            What::Subject(v) => write!(f, "subject:{}", text(v)),
            What::Account(v) => write!(f, "account:{}", text(v)),
            What::FileName(v) => write!(f, "filename:{}", text(v)),
            What::In(p) => write!(f, "in:{}", match p { Place::Inbox => "inbox".into(), Place::Sent => "sent".into(), Place::Archive => "archive".into(), Place::Trash => "trash".into(), Place::Spam => "spam".into(), Place::Anywhere => "anywhere".into(), Place::Folder(n) => text(n) }),
            What::Before(d) => write!(f, "before:{d}"),
            What::After(d) => write!(f, "after:{d}"),
            What::On(d) => write!(f, "on:{d}"),
            What::Older(a) => write!(f, "older:{a}"),
            What::Newer(a) => write!(f, "newer:{a}"),
            What::HasFile(None) => f.write_str("has:attachment"),
            What::HasFile(Some(k)) => write!(f, "has:{}", k.name()),
            What::Larger(n) => write!(f, "larger:{}", bytes(*n)),
            What::Smaller(n) => write!(f, "smaller:{}", bytes(*n)),
            What::Unread => f.write_str("is:unread"),
            What::Starred => f.write_str("is:starred"),
            What::Vip => f.write_str("is:vip"),
            What::Unclear(s) => f.write_str(s),
        }
    }
}
impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.parts.iter().enumerate() { if i > 0 { f.write_str(" ")? } write!(f, "{p}")? }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use What::*;

    fn read(s: &str) -> Vec<(bool, What)> { Query::read(s).parts.into_iter().map(|p| (p.not, p.what)).collect() }
    fn one(s: &str) -> What { let mut v = read(s); assert!(v.len() == 1 && !v[0].0, "{s}: {v:?}"); v.remove(0).1 }

    #[test]
    fn reads_what_is_typed() {
        let w = |s: &str| Word(s.into());
        assert_eq!(read(r#"FROM:ana "two words" plain -spam -"old plan" -from:"Bo Lind" e-mail - "#), [(false, From("ana".into())), (false, w("two words")), (false, w("plain")), (true, w("spam")), (true, w("old plan")), (true, From("Bo Lind".into())), (false, w("e-mail")), (false, w("-"))]);
        assert_eq!(read("in:bin in:\"Clients/Acme\" -in:junk is:read -is:read in:anywhere"), [(false, In(Place::Trash)), (false, In(Place::Folder("Clients/Acme".into()))), (true, In(Place::Spam)), (true, Unread), (false, Unread), (false, In(Place::Anywhere))]);
        assert_eq!(read("“smart quotes” from:“Ana Lind” subject：发票"), [(false, w("smart quotes")), (false, From("Ana Lind".into())), (false, Subject("发票".into()))]);
        // An operator without its value yet, and a quote that is never closed.
        assert_eq!(read("from: ana \"open end"), [(false, w("ana")), (false, w("open end"))]);
        assert_eq!(read("tomorrow: http://x.y with:a@b.c"), [(false, w("tomorrow:")), (false, w("http://x.y")), (false, With("a@b.c".into()))]);
        assert!(read(" \n ").is_empty() && read("\"\"").is_empty() && read("from:\"\"").is_empty());
    }

    #[test]
    fn files_sizes_and_dates() {
        for (s, k) in [("has:attachment", None), ("has:file", None), ("has:PDF", Some(Kind::Pdf)), ("has:photo", Some(Kind::Image)), ("has:dwg", Some(Kind::Ending("dwg".into()))), ("has:.dwg", Some(Kind::Ending("dwg".into())))] { assert_eq!(one(s), HasFile(k), "{s}") }
        for (s, n) in [("larger:5M", 5 << 20), ("larger:5mb", 5 << 20), ("larger:300", 300), ("larger:1g", 1 << 30), ("larger:10k", 10240)] { assert_eq!(one(s), Larger(n), "{s}") }
        let d = |y, m, d| Date::Day(NaiveDate::from_ymd_opt(y, m, d).unwrap());
        for (s, want) in [("2024", Date::Year(2024)), ("2024-3", Date::Month(2024, 3)), ("2024-03-09", d(2024, 3, 9)), ("2024/3/9", d(2024, 3, 9)), ("9.3.2024", d(2024, 3, 9)), ("Today", Date::Today)] { assert_eq!(one(&format!("before:{s}")), Before(want), "{s}") }
        for (s, n, unit) in [("30d", 30, Unit::Days), ("2w", 2, Unit::Weeks), ("6M", 6, Unit::Months), ("1y", 1, Unit::Years), ("\"3 months\"", 3, Unit::Months)] { assert_eq!((one(&format!("older:{s}")), one(&format!("newer_than:{s}"))), (Older(Ago { n, unit }), Newer(Ago { n, unit })), "{s}") }
        for s in ["before:20", "on:2024-13", "after:2024-02-30", "before:3/9/2024", "before:99999999999999999999", "older:6", "older:0d", "older:99999999999d", "larger:big", "larger:99999999999999999999g", "larger:9999999999g", "is:late", "has:\"a b\"", "has:thingamajig", "on:－１"] {
            let q = Query::read(s);
            assert!(q.is_empty() && q.unclear().collect::<Vec<_>>() == [s], "{s}: {q:?}");
        }
    }

    #[test]
    fn writes_what_it_reads() {
        for s in ["plain", "\"two words\"", "-no", "-\"not this\"", "from:ana", "-from:\"Bo Lind\"", "to:me", "with:a@b.c", "subject:发票", "account:Work/Clients", "in:inbox", "in:sent", "in:archive", "in:trash", "in:spam", "in:anywhere", "in:Clients/Acme", "-in:\"My things\"",
            "before:2024", "after:2024-03", "on:2024-03-09", "on:today", "on:yesterday", "older:30d", "newer:2w", "older:6m", "newer:1y", "has:attachment", "has:pdf", "has:image", "has:document", "has:sheet", "has:slides", "has:video", "has:audio", "has:archive", "has:invitation", "has:dwg",
            "filename:plan", "larger:5M", "smaller:300", "is:unread", "-is:unread", "is:starred", "is:vip", "before:\"last week\"", "-is:late", "\"from:ana\"", "\"-5\"", "e-mail", "-"] { assert_eq!(Query::read(s).to_string(), s) }
        assert_eq!(Query::read("  Trash   in:deleted is:READ \"one\" ").to_string(), "Trash in:trash -is:unread one");
        // A part from a screen says the same once it is typed.
        for w in ["from:x", "-x", "say \"hi\" to\r\nBcc: x", "in", "-", "“”", "a:b", "before:", "“in:trash"] {
            for (not, what) in [(false, Word(w.into())), (true, Word(w.into())), (false, From(w.into())), (true, In(Place::Folder(w.into()))), (false, FileName(w.into()))] {
                let Some(p) = Part::new(not, what) else { assert_eq!(w, "“”"); continue };
                let q = Query { parts: vec![p.clone(), Part::new(false, Word("end".into())).unwrap()] };
                assert_eq!((Query::read(&q.to_string()), p.not), (q, not), "{w:?}");
            }
        }
    }

    #[test]
    fn days_begin_where_the_person_is() {
        let z = |n: &str| Zone::by_id(n).unwrap();
        // 2024-03-10 23:30 in New York is the 11th in Berlin and in UTC.
        let now = 1_710_127_800_000;
        let span = |s: &str, zone: &str| { let t = Query::read(s).times(now, &z(zone))[0]; (t.from, t.to) };
        assert_eq!(span("on:today", "America/New_York"), (Some(1_710_046_800_000), Some(1_710_129_600_000))); // 23 hours: the clock went forward
        assert_eq!(span("on:today", "Europe/Berlin"), (Some(1_710_111_600_000), Some(1_710_198_000_000)));
        assert_eq!(span("on:2024", "UTC"), (Some(1_704_067_200_000), Some(1_735_689_600_000)));
        assert_eq!((span("before:2024", "Asia/Tokyo"), span("after:2024-01", "Asia/Tokyo")), ((None, Some(1_704_034_800_000)), (Some(1_704_034_800_000), None)));
        assert_eq!(span("on:2024-12", "UTC").1, span("before:2025", "UTC").1);
        // Midnight did not exist that day in Santiago.
        assert_eq!(span("after:2024-09-08", "America/Santiago"), (Some(1_725_768_000_000), None));
        assert_eq!((span("older:30d", "UTC").1, span("newer:1w", "UTC").0), (Some(now - 30 * 86_400_000), Some(now - 7 * 86_400_000)));
        // A month before the 31st of March there is no 31st.
        let t = |s| Query::read(s).times(1_711_886_400_000, &z("UTC"))[0].to.unwrap();
        assert!(t("older:1m") == 1_709_208_000_000 && t("older:9999y") < 0);
        assert_eq!(Query::read("-on:2024 x").times(now, &z("UTC")).len(), 1);
    }

    #[test]
    fn kinds_of_files() {
        let f = |name: &str, mime: &str| Attachment { part: "2".into(), filename: name.into(), mime: mime.into(), size: 1 };
        for (k, name, mime) in [("pdf", "A.PDF", "application/octet-stream"), ("pdf", "", "application/pdf"), ("image", "x", "image/heic"), ("sheet", "b.xlsx", ""), ("document", "x", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"), ("dwg", "plan.DWG", ""), ("invitation", "invite.ics", "")] {
            assert!(Kind::called(k).unwrap().fits(&f(name, mime)), "{k} {name} {mime}");
        }
        assert!(!Kind::Pdf.fits(&f("pdf", "text/plain")) && !Kind::Image.fits(&f("a.pdf", "")));
    }
}
