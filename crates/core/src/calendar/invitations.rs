//! Invitations that come and go by mail (iTIP, RFC 5546).
//!
//! What a mail says is only shown. It changes the calendar when the user agrees, and even then only what its sender may change:
//! the organizer their own event, a guest their own answer. Nothing here sends anything: answers and invitations are drafts,
//! and one goes out like every other mail, by the user's own click.

use super::{ics::{self, Part}, store::*, zones, *};
use crate::{now_ms, Author, Draft, Error, Event, Message, OutgoingFile, Result, Store};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationState {
    /// Not in the calendar yet.
    New,
    /// In the calendar as this mail has it.
    Known,
    /// The organizer changed something. [`Store::take_invitation`] or an answer brings it into the calendar.
    Changed,
    /// A newer version is in the calendar already.
    Old,
    /// The organizer called it off. [`Store::take_invitation`] takes it out of the calendar.
    Cancelled,
    /// About something that is not in the calendar, or not any more.
    Gone,
    /// A guest answered an invitation of the user: [`Invitation::guest`]. [`Store::take_invitation`] notes the answer.
    Answered,
    /// Whoever sent this may not change that event. It stays as it is, and there is nothing to press.
    Doubtful,
}
/// What a mail says about an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    pub message_id: i64,
    pub state: InvitationState,
    /// As the mail has it. `calendar_id` is where it is already, or 0.
    pub event: EventDraft,
    /// It is about this one time of a repeating event only.
    pub original_start: Option<i64>,
    /// Where it is in the calendar.
    pub event_id: Option<i64>,
    /// The user's own answer. `None` when they have none to give, because they are the host or nobody asked.
    pub answer: Option<Answer>,
    /// Who answered.
    pub guest: Option<Guest>,
    pub organizer: Option<Guest>,
    /// False when somebody else sent it, such as a colleague who passed it on. Worth a word to the user.
    pub by_organizer: bool,
    pub join: Option<String>,
    /// It repeats in a way that takes too long to work out, so `event` ends where that is still certain.
    pub cut: bool,
}

/// So much of a mail may be an invitation.
pub const MAX_INVITATION: usize = 1 << 20;
/// Whether it is one, for whoever reads the mail.
pub fn is_invitation(ics: &str) -> bool {
    ics.len() <= MAX_INVITATION && ics.lines().any(|l| l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("METHOD") && ["REQUEST", "REPLY", "CANCEL"].iter().any(|m| v.trim().eq_ignore_ascii_case(m))))
}
pub(crate) fn keep(c: &Connection, message: i64, text: &str) -> Result<()> {
    // On one line each, so that the name of an event can be looked for.
    let text = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    c.execute("INSERT INTO invitations (message_id, ics) VALUES (?, ?) ON CONFLICT(message_id) DO NOTHING", params![message, text])?;
    Ok(())
}

/// A mail read for [`asked`]. That can take a moment, so nobody holds the database meanwhile.
struct Letter { mail: Message, account: String, file: ics::File, /// When the newest answer that was noted of each guest was given, from other mails about the same event.
    noted: Vec<(String, i64)> }
struct Asked { inv: Invitation, found: Found, uid: String, here: Option<Row>, me: String }
/// `x#20260318T083000Z` is one time of `x`.
fn whole(uid: &str) -> (&str, Option<i64>) {
    uid.rsplit_once('#').and_then(|(u, t)| { let (d, s, utc) = repeats::stamp(t)?; utc.then_some((u, Some((d * zones::DAY + s?) * 1000))) }).unwrap_or((uid, None))
}
/// The one that can be changed, and rather that of a service than a copy.
fn here(c: &Connection, uid: &str) -> Result<Option<Row>> {
    let id: Option<i64> = c.prepare_cached("SELECT e.id FROM events e JOIN calendars k ON k.id = e.calendar_id WHERE e.uid = ? AND e.gone = 0 AND k.writable ORDER BY k.origin = 'ugot', e.id LIMIT 1")?.query_row([uid], |r| r.get(0)).optional()?;
    id.map_or(Ok(None), |id| load(c, id))
}
fn organizer(e: &Entry) -> Option<&Guest> { e.draft.guests.iter().find(|g| g.organizer) }
fn alike(a: &Entry, b: &Entry) -> bool {
    let f = |e: &Entry| { let d = &e.draft; let mut w = e.without.clone(); w.sort_unstable(); (d.title.trim().to_string(), d.start, d.end, d.all_day, d.place.trim().to_string(), repeats::Rule::parse(&d.repeats), w, e.cancelled) };
    f(a) == f(b)
}

fn asked(c: &Connection, l: &Letter) -> Result<Option<Asked>> {
    let (m, account, file) = (&l.mail, l.account.as_str(), &l.file);
    let Some(said) = c.query_row("SELECT answer FROM invitations WHERE message_id = ?", [m.id], |r| r.get::<_, Option<String>>(0)).optional()? else { return Ok(None) };
    let Some(mut found) = file.events.first().cloned() else { return Ok(None) };
    let own = Own::load(c)?;
    let (uid, at) = whole(&found.uid);
    let uid = uid.to_string();
    // Alarms are the user's own business, not that of whoever writes to them.
    for e in found.times.iter_mut().map(|t| &mut t.entry).chain([&mut found.entry]) { e.draft.alerts.clear(); e.me = None }
    let here = match here(c, &uid)? { Some(r) => Some(r), None => here(c, &found.uid)? };
    let from = m.from.email.to_lowercase();
    let org = organizer(&found.entry).cloned();
    let by_organizer = org.as_ref().is_some_and(|o| o.email == from);
    // How it is here: the one time that this is about, or all of it.
    let now = here.as_ref().map(|r| match at { Some(t) if r.uid == uid && r.has(t) => r.at(t), _ => r.entry.clone() });
    let is_me = |g: &&Guest| !g.organizer && own.mails.contains(&g.email);
    // Invited through a list, the user answers under the address that it came to.
    let me = found.entry.draft.guests.iter().filter(|g| g.email == account).chain(found.entry.draft.guests.iter()).find(is_me).map_or_else(|| account.to_string(), |g| g.email.clone());
    let mine = |e: &Entry| e.draft.guests.iter().find(|g| g.email == me).map(|g| g.answer);
    // Only the host of the event that is here may change it, whoever a mail says that it comes from.
    let may = |r: &Entry| by_organizer && organizer(r).map(|o| &o.email) == org.as_ref().map(|o| &o.email);
    let same_event = |r: &Row| r.uid == uid || r.uid == found.uid;
    let older = |e: &Entry| found.entry.sequence < e.sequence || found.entry.sequence == e.sequence && found.entry.changed < e.changed;
    let (mut guest, mut answer) = (None, None);
    use InvitationState::*;
    let state = match (file.method.as_str(), here.as_ref().filter(|r| same_event(r)), now.as_ref()) {
        ("REPLY", r, n) => {
            let mut who = found.entry.draft.guests.iter().filter(|g| !g.organizer || g.email == from);
            // The organizer line is not somebody who answers.
            let g = who.find(|g| g.email == from).cloned();
            guest = g.clone().or_else(|| found.entry.draft.guests.iter().find(|g| !g.organizer).cloned());
            match (r, n, g) {
                (None, ..) | (_, None, _) => Gone,
                (Some(r), Some(n), Some(g)) if own.hosts(&r.entry) && !g.organizer => match n.draft.guests.iter().find(|x| x.email == g.email && !x.organizer) {
                    None => Doubtful,
                    Some(x) if x.answer == g.answer => Known,
                    // For another time than the event has now, or overtaken by a later answer of the same guest.
                    Some(_) if found.entry.sequence < n.sequence && (found.entry.draft.start, found.entry.draft.all_day) != (n.draft.start, n.draft.all_day) || l.noted.iter().any(|n| n.0 == from && n.1 > found.entry.changed) => Old,
                    Some(_) => Answered,
                },
                _ => Doubtful,
            }
        }
        ("CANCEL", None, _) | ("CANCEL", _, None) => Gone,
        ("CANCEL", Some(r), Some(n)) => if own.hosts(&r.entry) && organizer(&r.entry).is_some() { Known } else if !may(&r.entry) { Doubtful } else if n.cancelled { Gone } else if found.entry.sequence < n.sequence { Old } else { Cancelled },
        ("REQUEST", r, n) => {
            let hosts = org.as_ref().is_some_and(|o| own.mails.contains(&o.email));
            if !hosts && org.is_some() { answer = Some(n.and_then(mine).or_else(|| said.as_deref().and_then(|s| serde_json::from_str(s).ok())).unwrap_or(Answer::Waiting)) }
            match (r, n) {
                _ if hosts => Known,
                (Some(r), Some(n)) => if alike(n, &found.entry) && (at.is_some() || times_alike(r, &found)) { Known } else if !may(&r.entry) { Doubtful } else if older(n) { Old } else { Changed },
                _ => New,
            }
        }
        _ => return Ok(None),
    };
    let here = here.filter(|r| same_event(r));
    let event = EventDraft { calendar_id: here.as_ref().map_or(0, |r| r.calendar_id), ..found.entry.draft.clone() };
    let inv = Invitation { message_id: m.id, state, event, original_start: at, event_id: here.as_ref().map(|r| r.id), answer, guest, organizer: org, by_organizer, join: found.entry.join.clone(), cut: file.cut > 0 };
    Ok(Some(Asked { inv, found, uid, here, me }))
}
/// Times that the mail does not name may have come in mails of their own.
fn times_alike(r: &Row, f: &Found) -> bool { f.times.iter().all(|t| alike(&r.at(t.original_start), &t.entry)) }

fn set_answer(e: &mut Entry, who: &str, a: Answer) {
    match e.draft.guests.iter_mut().find(|g| g.email == who) { Some(g) => g.answer = a, None => e.draft.guests.push(Guest { email: who.into(), name: String::new(), answer: a, organizer: false }) }
}
/// Notes an answer in the event, or in one time of it.
fn answered(r: &mut Row, at: Option<i64>, who: &str, a: Answer, far: i64) {
    match at.filter(|t| r.uid.rsplit_once('#').is_none() && r.has(*t)) {
        Some(t) => { let mut e = r.at(t); set_answer(&mut e, who, a); set_time(r, t, e, far) }
        None => {
            set_answer(&mut r.entry, who, a);
            for t in &mut r.times { set_answer(&mut t.moved.entry, who, a); t.dirty += far }
            r.dirty += far;
        }
    }
}
/// A service with a copy of its own gets the organizer's changes itself, and only it may write them there.
fn brings_itself(o: Origin) -> bool { matches!(o, Origin::Google | Origin::Microsoft | Origin::System) }

/// Brings what the mail says into the calendar, with the user's answer if there is one.
fn take(c: &Connection, a: &Asked, answer: Option<Answer>, calendar: Option<i64>, account_id: i64, u: &mut EventUndo) -> Result<()> {
    use InvitationState::*;
    let nothing = || Error::Invalid(t!("This mail cannot change your calendar").into());
    if let Some(r) = &a.here {
        let (mut r, origin, far) = to_change(c, r.id, false)?;
        u.before.push(r.clone());
        let at = a.inv.original_start;
        match a.inv.state {
            Cancelled => match at { Some(t) if r.repeats() && r.has(t) => cancel(&mut r, t, far, false), _ => return remove(c, r, far, false) },
            Answered => { let g = a.inv.guest.as_ref().ok_or_else(nothing)?; answered(&mut r, at, &g.email, g.answer, far) }
            Changed if !brings_itself(origin) => {
                let old = match at { Some(t) if r.uid == a.uid && r.has(t) => r.at(t), _ => r.entry.clone() };
                let when = |d: &EventDraft| (d.start, d.end, d.all_day, d.repeats.clone());
                // An answer is for a time. When that changed, the user is asked again.
                let kept = old.draft.guests.iter().find(|g| g.email == a.me).map(|g| g.answer).filter(|_| when(&old.draft) == when(&a.found.entry.draft));
                let fresh = |new: &Entry, old: &Entry| -> Result<Entry> {
                    let mut d = checked(c, &EventDraft { calendar_id: r.calendar_id, ..new.draft.clone() }, new.host_hidden)?;
                    (d.alerts, d.free, d.private, d.color) = (old.draft.alerts.clone(), old.draft.free, old.draft.private, old.draft.color);
                    let mut e = Entry { draft: d, me: old.me.clone(), ..new.clone() };
                    if let Some(k) = kept { set_answer(&mut e, &a.me, k) }
                    Ok(e)
                };
                match at {
                    Some(t) if r.uid == a.uid && r.has(t) => { let e = fresh(&a.found.entry, &old)?; set_time(&mut r, t, e, far) }
                    _ => {
                        let mut all = vec![];
                        for m in &a.found.times {
                            let was = r.times.iter().find(|t| t.moved.original_start == m.original_start);
                            let entry = fresh(&m.entry, &was.map_or_else(|| r.entry.clone(), |t| t.moved.entry.clone()))?;
                            all.push(Time { moved: Moved { original_start: m.original_start, entry }, remote_id: was.and_then(|t| t.remote_id.clone()), etag: was.map(|t| t.etag.clone()).unwrap_or_default(), dirty: was.map_or(0, |t| t.dirty) + far, tell: 0 });
                        }
                        r.entry = fresh(&a.found.entry, &r.entry)?;
                        let probe = r.probe();
                        all.extend(r.times.iter().filter(|t| probe.has(t.moved.original_start) && !a.found.times.iter().any(|m| m.original_start == t.moved.original_start)).cloned());
                        all.sort_by_key(|t| t.moved.original_start);
                        (r.times, r.ends) = (all, None);
                        r.dirty += far;
                    }
                }
            }
            Changed | Known | New | Old if answer.is_some() => {}
            Changed => return Ok(()),
            _ => return Err(nothing()),
        }
        if let Some(x) = answer { answered(&mut r, at, &a.me, x, far) }
        put(c, &r)?;
        return Ok(())
    }
    if a.inv.state != New { return Err(nothing()) }
    // One time out of a series that nobody knows more about can only be kept here.
    let lone = a.inv.original_start.is_some();
    let to = match calendar.filter(|_| !lone) {
        Some(k) => k,
        None => c.query_row("SELECT k.id FROM calendars k LEFT JOIN calendar_sources s ON s.id = k.source_id WHERE k.writable AND (k.origin = 'ugot' OR k.origin = 'caldav' AND s.account_id = ?1 AND NOT ?2) ORDER BY k.origin = 'ugot', k.id LIMIT 1", params![account_id, lone], |r| r.get(0))?,
    };
    let (origin, far) = into(c, to)?;
    if brings_itself(origin) { return Err(Error::Invalid(t!("This calendar gets invitations from its own service. Choose another one.").into())) }
    let fit = |e: &Entry| -> Result<Entry> {
        let mut d = checked(c, &EventDraft { calendar_id: to, ..e.draft.clone() }, e.host_hidden)?;
        if !d.all_day { d.alerts = vec![10] }
        let mut e = Entry { draft: d, ..e.clone() };
        if let Some(x) = answer { set_answer(&mut e, &a.me, x) }
        Ok(e)
    };
    let mut r = Row::new(to, a.found.uid.clone(), fit(&a.found.entry)?);
    for m in &a.found.times { r.times.push(Time { moved: Moved { original_start: m.original_start, entry: fit(&m.entry)? }, remote_id: None, etag: String::new(), dirty: far, tell: 0 }) }
    r.dirty = far;
    u.made.push(put(c, &r)?);
    Ok(())
}
/// Kept beside the mail, because a no to something that is not in the calendar leaves no other trace.
fn note(c: &Connection, mail: i64, a: &Asked, g: &Guest, u: &mut EventUndo) -> Result<()> {
    let kept = c.query_row("SELECT answer FROM invitations WHERE message_id = ?", [mail], |r| r.get(0))?;
    c.execute("UPDATE invitations SET answer = ? WHERE message_id = ?", params![serde_json::to_string(&g.answer)?, mail])?;
    let uid = a.here.as_ref().map_or_else(|| a.found.uid.clone(), |r| r.uid.clone());
    u.answers.push(Noted { mail, kept, uid, at: a.inv.original_start, who: g.email.clone(), was: a.inv.answer.unwrap_or(Answer::Waiting), now: g.answer });
    Ok(())
}
fn give(c: &Connection, m: &Message, a: &Asked, answer: Answer, calendar: Option<i64>, u: &mut EventUndo) -> Result<Draft> {
    let d = reply(m.account_id, a, answer)?;
    // A no to something that is not in the calendar needs no place there.
    if answer != Answer::No || a.here.is_some() { take(c, a, Some(answer), calendar, m.account_id, u)? }
    note(c, m.id, a, &Guest { email: a.me.clone(), name: String::new(), answer, organizer: false }, u)?;
    Ok(d)
}
/// The service brought its own copy of an invitation that the user answered in Ugot: one of them is enough, and the answer goes along.
pub(crate) fn one_copy(c: &Connection, calendar: i64, uid: &str) -> Result<()> {
    let other: Option<i64> = c.prepare_cached("SELECT e.id FROM events e JOIN calendars k ON k.id = e.calendar_id WHERE e.uid = ?1 AND (k.origin = 'ugot' OR k.id = ?2 AND e.remote_id IS NULL) AND EXISTS (SELECT 1 FROM invitations i WHERE i.answer IS NOT NULL AND instr(i.ics, ?1)) LIMIT 1")?.query_row(params![uid, calendar], |r| r.get(0)).optional()?;
    // Where nothing can be written the answer would be lost.
    let Ok((_, far)) = into(c, calendar) else { return Ok(()) };
    let Some(old) = other.map(|id| load(c, id)).transpose()?.flatten() else { return Ok(()) };
    let new: Option<i64> = c.query_row("SELECT id FROM events WHERE uid = ? AND calendar_id = ? AND id != ?", params![uid, calendar, old.id], |r| r.get(0)).optional()?;
    let Some(mut new) = new.map(|id| load(c, id)).transpose()?.flatten() else { return Ok(()) };
    let own = Own::load(c)?;
    if let (Some(a), Some(g)) = (own.answer(&old.entry), new.entry.draft.guests.iter().find(|g| !g.organizer && own.is(&new.entry, g)).cloned()) {
        let was = new.clone();
        if a != g.answer && a != Answer::Waiting { answered(&mut new, None, &g.email, a, far) }
        for t in &old.times {
            let at = t.moved.original_start;
            if let Some(x) = own.answer(&t.moved.entry).filter(|x| *x != a && *x != Answer::Waiting && new.has(at)) { answered(&mut new, Some(at), &g.email, x, far) }
        }
        if new != was { put(c, &new)?; }
    }
    c.execute("DELETE FROM events WHERE id = ?", [old.id])?;
    Ok(())
}

// ----------------------------------------------------------------- what is mailed

fn when(d: &EventDraft) -> String {
    let z = if d.all_day { zones::utc() } else { zones::zone(&d.zone).unwrap_or_else(zones::utc) };
    let show = |ms: i64| { let (day, s) = { let l = zones::local(ms, &z); (l.div_euclid(zones::DAY), l.rem_euclid(zones::DAY)) }; let (y, m, x) = zones::date(day); (format!("{y:04}-{m:02}-{x:02}"), format!("{:02}:{:02}", s / 3600, s / 60 % 60)) };
    let ((a, from), (b, to)) = (show(d.start), show(if d.all_day { d.end - 1 } else { d.end }));
    match (d.all_day, a == b) { (true, true) => a, (true, false) => format!("{a} – {b}"), (false, true) => format!("{a} {from}–{to} ({})", d.zone), (false, false) => format!("{a} {from} – {b} {to} ({})", d.zone) }
}
fn mail(account_id: i64, to: Vec<String>, subject: String, first: String, d: &EventDraft, ics: String, method: &str) -> Draft {
    let body = [first, d.title.clone(), when(d), d.place.clone()].into_iter().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
    Draft { account_id, to, subject, body, author: Author::You, attachments: vec![OutgoingFile { filename: "invite.ics".into(), mime: format!("text/calendar; method={method}"), data: ics.into_bytes() }], updated_at: now_ms(), ..Draft::default() }
}
/// What nobody else has to know.
fn bare(mut f: Found) -> Found { for e in f.times.iter_mut().map(|t| &mut t.entry).chain([&mut f.entry]) { e.draft.alerts.clear(); (e.draft.free, e.draft.private, e.draft.color) = (false, false, None) } f }
fn reply(account_id: i64, a: &Asked, answer: Answer) -> Result<Draft> {
    let org = a.inv.organizer.as_ref().ok_or_else(|| Error::Invalid(t!("This invitation does not say whom to answer").into()))?;
    let mut f = bare(Found { uid: a.uid.clone(), ..a.found.clone() });
    f.entry.draft.notes.clear();
    set_answer(&mut f.entry, &a.me, answer);
    f.times.clear();
    let text = match a.inv.original_start { Some(t) => ics::write_times(&Found { times: vec![Moved { original_start: t, entry: f.entry.clone() }], ..f.clone() }, "REPLY"), None => ics::write(std::slice::from_ref(&f), "REPLY") };
    let mut root = Part::read(&text)?;
    // It speaks for nobody else.
    for p in root.parts.iter_mut().filter(|p| p.name == "VEVENT") { p.lines.retain(|l| l.name != "ATTENDEE" || l.value.to_lowercase() == format!("mailto:{}", a.me)) }
    let title = &a.found.entry.draft.title;
    let (subject, first): (String, String) = match answer {
        Answer::Yes => (t!("Accepted: {title}"), t!("I will be there.").into()),
        Answer::Maybe => (t!("Maybe: {title}"), t!("I may be there.").into()),
        Answer::No => (t!("Declined: {title}"), t!("I cannot be there.").into()),
        Answer::Waiting => return Err(Error::Invalid(t!("Choose an answer first").into())),
    };
    Ok(mail(account_id, vec![org.email.clone()], subject, first, &a.found.entry.draft, root.write(), "REPLY"))
}
fn guests(own: &Own, r: &Row) -> Vec<String> {
    let mut seen = HashSet::new();
    r.times.iter().map(|t| &t.moved.entry).chain([&r.entry]).flat_map(|e| e.draft.guests.iter().filter(|g| !g.organizer && !own.is(e, g))).map(|g| g.email.clone()).filter(|g| seen.insert(g.clone())).collect()
}
/// The account that the invitation comes from. Another sender would make it doubtful for the guests.
fn sender(c: &Connection, r: &Row) -> Result<i64> {
    let who = organizer(&r.entry).map(|o| o.email.clone()).unwrap_or_default();
    c.query_row("SELECT id FROM accounts WHERE lower(email) = ?", [&who], |r| r.get(0)).optional()?.ok_or_else(|| Error::Invalid(t!("{who} is the host of this event, and that account is not in Ugot")))
}
fn request(c: &Connection, own: &Own, r: &Row, news: bool) -> Result<Draft> {
    let title = &r.entry.draft.title;
    let subject = if news { t!("Changed: {title}") } else { t!("Invitation: {title}") };
    Ok(mail(sender(c, r)?, guests(own, r), subject, String::new(), &r.entry.draft, ics::write(&[bare(r.found())], "REQUEST"), "REQUEST"))
}
fn call_off(c: &Connection, r: &Row, to: Vec<String>, sequence: i64) -> Result<Draft> {
    let title = &r.entry.draft.title;
    let mut f = bare(r.found());
    f.times.clear();
    f.entry.draft.guests.retain(|g| g.organizer || to.contains(&g.email));
    (f.entry.cancelled, f.entry.sequence) = (true, sequence);
    Ok(mail(sender(c, r)?, to, t!("Cancelled: {title}"), t!("This event will not take place, or you are no longer invited.").into(), &r.entry.draft, ics::write(&[f], "CANCEL"), "CANCEL"))
}

impl Store {
    /// The calendar part of a message, for [`Store::invitation`]. Mail that comes in through [`Store::ingest`] has it already.
    pub fn keep_invitation(&self, message_id: i64, ics: &str) -> Result<()> { if is_invitation(ics) { self.transact(|c| keep(c, message_id, ics))? } Ok(()) }
    #[doc(hidden)]
    pub fn forget_invitations(&self) -> Result<()> { self.transact(|c| Ok(c.execute("DELETE FROM invitations", []).map(|_| ())?)) }
    /// What this message says about an event, compared with the calendar as it is now. Changes nothing.
    pub fn invitation(&self, message_id: i64) -> Result<Option<Invitation>> {
        let Some(l) = self.letter(message_id)? else { return Ok(None) };
        Ok(asked(&self.read(), &l)?.map(|a| a.inv))
    }
    fn letter(&self, id: i64) -> Result<Option<Letter>> {
        let Some(mail) = self.message(id)? else { return Ok(None) };
        let account = self.account(mail.account_id)?.map(|a| a.email.to_lowercase()).unwrap_or_default();
        let text: Option<String> = self.read().query_row("SELECT ics FROM invitations WHERE message_id = ?", [id], |r| r.get(0)).optional()?;
        let Some(file) = text.and_then(|t| ics::read(&t, &zones::here()).ok()) else { return Ok(None) };
        let mut noted = vec![];
        if let (Some(e), true) = (file.events.first(), file.method == "REPLY") {
            let uid = whole(&e.uid).0;
            let others: Vec<String> = self.read().prepare_cached("SELECT ics FROM invitations WHERE answer IS NOT NULL AND message_id != ? AND instr(ics, ?) ORDER BY message_id DESC LIMIT 200")?.query_map(params![id, uid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            for f in others.iter().filter_map(|t| ics::read(t, "UTC").ok()).filter(|f| f.method == "REPLY") {
                for e in f.events.iter().filter(|e| whole(&e.uid).0 == uid) { noted.extend(e.entry.draft.guests.iter().filter(|g| !g.organizer).map(|g| (g.email.clone(), e.entry.changed))) }
            }
        }
        Ok(Some(Letter { mail, account, file, noted }))
    }
    fn on_invitation<T>(&self, message_id: i64, f: impl FnOnce(&Connection, &Message, &Asked, &mut EventUndo) -> Result<T>) -> Result<(T, EventUndo)> {
        let gone = || Error::Invalid(t!("There is no invitation in this message").into());
        let l = self.letter(message_id)?.ok_or_else(gone)?;
        let mut u = EventUndo::default();
        let v = self.transact(|c| { let a = asked(c, &l)?.ok_or_else(gone)?; f(c, &l.mail, &a, &mut u) })?;
        self.emit(Event::Changed);
        Ok((v, u))
    }
    /// The user pressed yes, maybe or no. It is in the calendar at once, and the draft is the answer to the organizer: the caller queues it,
    /// because that press is what sends it. `calendar_id`: where a new one goes, `None` for the usual place.
    pub fn answer_invitation(&self, message_id: i64, answer: Answer, calendar_id: Option<i64>) -> Result<(Draft, EventUndo)> {
        self.on_invitation(message_id, |c, m, a, u| {
            if a.inv.answer.is_none() || a.inv.state == InvitationState::Doubtful { return Err(Error::Invalid(t!("There is nothing to answer in this message").into())) }
            give(c, m, a, answer, calendar_id, u)
        })
    }
    /// The mail that invited the user to this event: the one about the time `original_start` of a series, if there is one, or that about
    /// all of it, which [`Invitation::original_start`] tells apart. The newest change or cancellation that is not carried out yet comes first.
    pub fn event_invitation(&self, event_id: i64, original_start: Option<i64>) -> Result<Invitation> {
        let (own, r, ids) = {
            let c = self.read();
            let own = Own::load(&c)?;
            let r = load(&c, event_id)?.filter(|r| !r.gone).ok_or_else(|| Error::Invalid(t!("That event is gone").into()))?;
            into(&c, r.calendar_id)?;
            if own.hosts(&r.entry) { return Err(Error::Invalid(t!("Nobody else invited you to this event, so there is nothing to answer").into())) }
            let ids: Vec<i64> = c.prepare_cached("SELECT i.message_id FROM invitations i JOIN messages m ON m.id = i.message_id WHERE instr(i.ics, ?) AND m.role NOT IN ('gone', 'spam') ORDER BY m.date DESC, m.id DESC LIMIT 200")?
                .query_map([whole(&r.uid).0], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            (own, r, ids)
        };
        let lone = r.uid.contains('#');
        let mut best = None;
        for id in ids {
            let Some(l) = self.letter(id)? else { continue };
            let Some(a) = asked(&self.read(), &l)? else { continue };
            let i = &a.inv;
            // One that somebody else wrote about it, or that asks somebody else, is no invitation to this.
            if i.event_id != Some(event_id) || organizer(&r.entry).map(|o| &o.email) != i.organizer.as_ref().map(|o| &o.email) { continue }
            let open = matches!(i.state, InvitationState::Changed | InvitationState::Cancelled);
            if !open && (i.answer.is_none() || !matches!(i.state, InvitationState::Known | InvitationState::Old)) { continue }
            let one = i.original_start.is_some() && (lone || i.original_start == original_start);
            if i.original_start.is_some() && !one { continue }
            let rank = (one, i.by_organizer, a.found.entry.sequence, a.found.entry.changed, open);
            if best.as_ref().is_none_or(|(b, _)| rank > *b) { best = Some((rank, a.inv)) }
        }
        let who = r.entry.draft.guests.iter().find(|g| g.organizer && !own.is(&r.entry, g)).map(|g| g.email.clone()).unwrap_or_default();
        best.map(|b| b.1).ok_or_else(|| Error::Invalid(t!("The mail with this invitation is not in Ugot, so it cannot be answered here. You can write to {who} instead.")))
    }
    /// [`Store::answer_invitation`] from the calendar, for the mail that [`Store::event_invitation`] finds. It says no more than the user
    /// can see there: where the organizer has changed something since, the mail has to be read first.
    pub fn answer_event(&self, event_id: i64, original_start: Option<i64>, answer: Answer) -> Result<(Draft, EventUndo)> {
        let i = self.event_invitation(event_id, original_start)?;
        self.on_invitation(i.message_id, |c, m, a, u| {
            match (a.inv.state, &a.here) {
                (InvitationState::Known, _) => give(c, m, a, answer, None, u),
                // The service brought a newer version than the mail has, and that is what the user sees.
                (InvitationState::Old, Some(r)) => {
                    let entry = match a.inv.original_start { Some(t) if r.uid == a.uid => r.at(t), _ => r.entry.clone() };
                    give(c, m, &Asked { inv: a.inv.clone(), found: Found { uid: a.found.uid.clone(), entry, times: vec![] }, uid: a.uid.clone(), here: a.here.clone(), me: a.me.clone() }, answer, None, u)
                }
                _ => Err(Error::Invalid(t!("The organizer has changed this event or called it off. Look at the mail before you answer.").into())),
            }
        })
    }
    /// The user agreed to what the mail says without answering it: a new event is added, a change or a cancellation carried out, a guest's
    /// answer noted. Nobody hears about it.
    pub fn take_invitation(&self, message_id: i64, calendar_id: Option<i64>) -> Result<EventUndo> {
        Ok(self.on_invitation(message_id, |c, m, a, u| {
            take(c, a, None, calendar_id, m.account_id, u)?;
            if let (InvitationState::Answered, Some(g)) = (a.inv.state, &a.inv.guest) { note(c, message_id, a, g, u)? }
            Ok(())
        })?.1)
    }

    /// The mail that invites the guests of this event, or `None` when there is nobody to invite. For [`GuestMail::Ugot`] only.
    pub fn invite_guests(&self, event_id: i64) -> Result<Option<Draft>> {
        let c = self.read();
        let own = Own::load(&c)?;
        let r = load(&c, event_id)?.filter(|r| !r.gone).ok_or_else(|| Error::Invalid(t!("That event is gone").into()))?;
        if guest_mail(&c, r.calendar_id, Some(&r))? != GuestMail::Ugot { return Err(Error::Invalid(t!("The service of this calendar mails the guests itself").into())) }
        if !own.hosts(&r.entry) || guests(&own, &r).is_empty() { return Ok(None) }
        request(&c, &own, &r, false).map(Some)
    }
    /// The mails that tell the guests what the user has just changed or removed: the new version to those who are invited, a cancellation
    /// to those who are not any more. Empty when nobody has to know, and where the service mails them.
    pub fn news_for_guests(&self, u: &EventUndo) -> Result<Vec<Draft>> { Ok(self.news_by_event(u)?.into_iter().map(|l| l.1).collect()) }
    /// With the event that each is about.
    pub(super) fn news_by_event(&self, u: &EventUndo) -> Result<Vec<(i64, Draft)>> {
        let c = self.read();
        let own = Own::load(&c)?;
        let mut out = vec![];
        for b in &u.before {
            if guest_mail(&c, b.calendar_id, Some(b))? != GuestMail::Ugot || !own.hosts(&b.entry) { continue }
            let now = load(&c, b.id)?.filter(|r| !r.gone);
            let to = now.as_ref().map(|r| guests(&own, r)).unwrap_or_default();
            let off: Vec<String> = guests(&own, b).into_iter().filter(|g| !to.contains(g)).collect();
            if !off.is_empty() { out.push((b.id, call_off(&c, b, off, now.as_ref().map_or(b.entry.sequence + 1, |r| r.entry.sequence))?)) }
            if let Some(r) = now.filter(|r| !to.is_empty() && r.found() != b.found()) { out.push((r.id, request(&c, &own, &r, !guests(&own, b).is_empty())?)) }
        }
        for id in &u.made {
            let Some(r) = load(&c, *id)?.filter(|r| !r.gone) else { continue };
            if guest_mail(&c, r.calendar_id, Some(&r))? == GuestMail::Ugot && own.hosts(&r.entry) && !guests(&own, &r).is_empty() { out.push((r.id, request(&c, &own, &r, false)?)) }
        }
        Ok(out)
    }
}
