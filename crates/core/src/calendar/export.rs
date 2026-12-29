//! A calendar as a file for somebody else. What the file does not have to say is left out unless the user chose it.

use super::{ics, store::{expand, rows_of, Own}, *};
use crate::{now_ms, Author, Draft, Error, OutgoingFile, Result, Store};

/// What goes into the file. [`Export::default`] tells the least: titles, times and places.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Export {
    /// Only what happens in `from..to`. Of a repeating event only those times, each as an event of its own. `None` is everything.
    pub range: Option<(i64, i64)>,
    /// The user's own alerts, which would ring at the other person's too.
    pub alerts: bool,
    /// Notes, and links to join a call. Without it no web address is in the copy, also none from a title or a place. A number or a password that
    /// stands there as plain text is not known as one, and goes along.
    pub notes: bool,
    /// Who is invited, with their mail addresses and answers.
    pub guests: bool,
    /// What events say that are marked as private, or of which that is not known yet. Otherwise they are only "Busy". macOS does not tell which events of its calendars are private.
    pub private: bool,
    /// Every event is only "Busy". Then nothing above counts but the range.
    pub only_busy: bool,
}
/// `hidden`: so many events are private and only "Busy" in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported { /// Such as "Work.ics".
    pub filename: String, pub ics: String, pub events: usize, pub hidden: usize }

/// Whether a service marked it so. For events that were read before Ugot asked, what came from there is looked at.
pub(super) fn private(raw: Option<&str>) -> bool {
    let Some(raw) = raw else { return false };
    let is = |v: &str| ["private", "confidential", "personal"].contains(&v.trim().to_ascii_lowercase().as_str());
    if raw.trim_start().starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
        return ["visibility", "sensitivity"].iter().any(|k| v[*k].as_str().is_some_and(is))
    }
    // Single times are in the same file, and each is read on its own.
    ics::Part::read(raw).is_ok_and(|p| { let one = |e: &&ics::Part| e.text("RECURRENCE-ID").is_empty(); let all = p.named("VEVENT").any(|e| one(&e)); p.named("VEVENT").any(|e| (!all || one(&e)) && is(e.text("CLASS"))) })
}
/// A text without the web addresses in it, with or without https://, and without numbers to call a meeting. The rest stays as it is.
fn without_links(text: &str) -> String {
    let host = |s: &str| {
        let (name, port) = s.split_once(':').map_or((s, false), |(n, p)| (n, !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
        let labels: Vec<&str> = name.split('.').collect();
        let last = labels.last().copied().unwrap_or_default();
        let good = labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-')) && (!s.contains(':') || port);
        (good && labels.len() > 1 && last.chars().count() > 1 && last.chars().all(char::is_alphabetic), good && (port && name.chars().any(char::is_alphabetic) || labels.len() == 4 && labels.iter().all(|l| l.parse::<u8>().is_ok())), last.to_ascii_lowercase())
    };
    // The usual ends of names, for those that stand there alone. "St.Gallen" is a place.
    const ENDS: [&str; 24] = ["com", "net", "org", "io", "us", "co", "app", "me", "dev", "de", "uk", "eu", "tv", "ly", "gg", "ai", "info", "biz", "edu", "gov", "cloud", "live", "video", "link"];
    let is = |w: &str| {
        let low = w.to_lowercase();
        if low.contains("://") || low.starts_with("www.") || ["sip:", "sips:", "tel:", "callto:", "zoommtg:", "msteams:", "mailto:", "data:", "facetime:"].iter().any(|s| low.starts_with(s)) { return true }
        // `123456@zoomcrc.com` rings in a meeting. Names before it are of people.
        let (who, rest) = low.split_once('@').map_or(("", &*low), |(a, b)| (a, b));
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (named, bare, last) = host(&rest[..end]);
        if !who.is_empty() { return named && (end < rest.len() || who.bytes().all(|b| b.is_ascii_digit() || b == b'.')) }
        end < rest.len() && (named || bare) || named && ENDS.contains(&&*last)
    };
    let mut out = String::with_capacity(text.len());
    let mut any = false;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        // Inside brackets, after a word without a space, or before a comma.
        let from = word.find("://").map(|i| word[..i].rfind(|c: char| !(c.is_ascii_alphanumeric() || "+.-".contains(c))).map_or(0, |j| j + word[j..].chars().next().map_or(1, char::len_utf8)))
            .unwrap_or_else(|| word.len() - word.trim_start_matches(['(', '[', '<', '{', '"', '\'', '“', '„', '«', '（', '「', '：', '、', '，']).len());
        let body = word[from..].trim_end_matches([')', ']', '>', '}', '"', '\'', '”', '“', '»', '）', '」', ',', ';', '.', '!', '。', '、', '，']);
        // "Zoom:zoom.us/j/1", "Call=…", and what follows writing without spaces.
        let cut = [0].into_iter().chain(body.char_indices().filter(|(_, c)| ":=|,;".contains(*c) || !c.is_ascii()).map(|(i, c)| i + c.len_utf8())).find(|i| is(&body[*i..]));
        match cut { Some(i) if !body.is_empty() => { any = true; out += &word[..from + i]; out += &word[from + body.len()..]; out += &piece[word.len()..] } _ => out += piece }
    }
    if !any { return text.into() }
    for empty in ["()", "[]", "<>", "{}", "\"\"", "（）", "「」"] { out = out.replace(empty, "") }
    let out = out.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    out.trim_matches(|c: char| c.is_whitespace() || "-–—|:,;=·".contains(c)).into()
}
fn fit(e: &mut Entry, o: &Export, hide: bool) {
    let d = &mut e.draft;
    (e.me, e.guests_here, e.served) = (None, false, false);
    if hide { (d.title, d.place, d.notes) = (t!("Busy").into(), String::new(), String::new()); (d.color, d.end_zone, d.private) = (None, String::new(), false) }
    e.online = None;
    if hide || !o.guests { d.guests.clear() }
    if hide || !o.alerts { d.alerts.clear() }
    if hide || !o.notes {
        (d.notes, e.join) = (String::new(), None);
        // Whoever has the link is in the call.
        for t in [&mut d.title, &mut d.place] { *t = without_links(t) }
    }
}

impl Store {
    /// A calendar of any kind as a file. `Err` when the calendar is gone.
    pub fn export_calendar(&self, calendar_id: i64, o: &Export) -> Result<Exported> {
        let name = self.calendars()?.into_iter().find(|c| c.id == calendar_id).ok_or_else(|| Error::Invalid(t!("This calendar is gone").into()))?.name;
        if o.range.is_some_and(|(a, b)| a >= b) { return Err(Error::Invalid(t!("The last day has to come after the first").into())) }
        let c = self.read();
        let own = Own::load(&c)?;
        let (mut out, mut hidden) = (vec![], 0);
        for r in rows_of(&c, calendar_id)? {
            let all = private(r.raw.as_deref());
            let secret = |e: &Entry| !o.private && (all || e.draft.private || e.unknown.contains(&known::Field::Private));
            let mut found = match o.range {
                None => vec![r.found()],
                Some((from, to)) => {
                    let mut times = vec![];
                    expand(&r, from, to, &own, &mut times);
                    let many = r.repeats() || !r.times.is_empty();
                    times.into_iter().map(|t| {
                        let mut e = r.at(t.original_start);
                        if many { (e.draft.repeats, e.more, e.without) = (String::new(), vec![], vec![]) }
                        Found { uid: if many { format!("{}-{}", r.uid, t.original_start / 1000) } else { r.uid.clone() }, entry: e, times: vec![] }
                    }).collect()
                }
            };
            found.retain(|f| !f.entry.cancelled);
            for f in &mut found {
                let hide = secret(&f.entry);
                hidden += usize::from((hide || f.times.iter().any(|m| secret(&m.entry))) && !o.only_busy);
                for e in f.times.iter_mut().map(|m| &mut m.entry).chain([&mut f.entry]) { let hide = o.only_busy || hide || secret(e); fit(e, o, hide) }
            }
            out.extend(found);
        }
        let file: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).take(80).collect();
        let file = file.trim().trim_matches('.');
        Ok(Exported { filename: format!("{}.ics", if file.is_empty() { "calendar" } else { file }), ics: ics::write(&out, ""), events: out.len(), hidden })
    }
    /// The same as a mail with nobody in it yet, for the user to address and to send. Nothing is stored or queued here.
    pub fn mail_calendar(&self, calendar_id: i64, o: &Export, account_id: i64) -> Result<Draft> {
        let x = self.export_calendar(calendar_id, o)?;
        let name = x.filename.trim_end_matches(".ics");
        Ok(Draft { account_id, subject: t!("Calendar: {name}"), author: Author::You, updated_at: now_ms(), attachments: vec![OutgoingFile { mime: "text/calendar".into(), data: x.ics.into_bytes(), filename: x.filename.clone() }], ..Draft::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::without_links;
    #[test]
    fn no_address_is_left_in_a_text() {
        for (text, left) in [("https://talk.studio.example/r/secret", ""), ("HTTPS://zoom.us/j/1?pwd=secret", ""), ("zoom.us/j/1?pwd=secret", ""), ("Room 5, https://bbb.school.example/b/secret (upstairs)", "Room 5, (upstairs)"), ("Call (https://zoom.us/j/1?pwd=secret)", "Call"),
            ("Call <https://zoom.us/j/1?pwd=secret>, then lunch", "Call , then lunch"), ("Zoom:https://zoom.us/j/1?pwd=secret", "Zoom"), ("Zoom:zoom.us/j/1?pwd=secret", "Zoom"), ("会議https://zoom.us/j/1?pwd=secret", "会議"), ("会議：zoom.us/j/1?pwd=secret", "会議："), ("müller.example/secret", ""), ("https://ex.example/räum/secret", ""),
            ("192.168.1.4:8443/secret", ""), ("localhost:8443/secret", ""), ("secret.whereby.com", ""), ("www.secret.example", ""), ("zoommtg://zoom.us/join?pwd=secret", ""), ("sip:secret@zoomcrc.com", ""), ("123456.789@zoomcrc.com or by phone", "or by phone"), ("user:secret@host.example/x", ""),
            // Not an address.
            ("St.Gallen, Room 4/5", "St.Gallen, Room 4/5"), ("9.30 a.m. and/or  10:15", "9.30 a.m. and/or  10:15"), ("Dr.Lind (Tel. 5)", "Dr.Lind (Tel. 5)"), ("3.5/4 report v1.2/final", "3.5/4 report v1.2/final"), ("Mr.Tom: 24.12. 18:00/19:00", "Mr.Tom: 24.12. 18:00/19:00"), ("Zoom 123 456 passcode 789", "Zoom 123 456 passcode 789"), ("Ann <ann@test.dev>", "Ann <ann@test.dev>"), ("", "")] {
            assert_eq!(without_links(text), left, "{text}");
        }
    }
}
