//! Two people with Ugot who invite each other, and somebody who should not be able to.
use ugot_core::{calendar::{sync::*, *}, *};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
/// Monday, 5 January 2026, midnight UTC.
const MON: i64 = 1_767_571_200_000;
use InvitationState::*;

struct Person { s: Store, a: i64, mail: &'static str, n: std::cell::Cell<i64> }
fn person(mail: &'static str) -> Person {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: mail.into(), name: mail[..2].into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(a, "INBOX", Role::Inbox).unwrap();
    Person { s, a, mail, n: 0.into() }
}
impl Person {
    fn gets_text(&self, from: &str, text: &str) -> i64 {
        self.n.set(self.n.get() + 1);
        let n = self.n.get();
        let me = Address::new("", self.mail);
        self.s.ingest(&IncomingMessage { account_id: self.a, folder_id: self.s.folders(self.a).unwrap()[0].id, uid: n as u32, role: Role::Inbox, seen: true, flagged: false, message_id: format!("<{n}@{from}>"), references: vec![], subject: "x".into(), from: Address::new("", from), reply_to: vec![], to: vec![me], cc: vec![], bcc: vec![],
            date: MON + n, text: String::new(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra { invitation: Some(text.into()), ..Extra::default() } }).unwrap().unwrap()
    }
    fn gets(&self, from: &Person, d: &Draft) -> i64 { assert!(d.to.iter().any(|t| t == self.mail) && d.account_id == from.a); self.gets_text(from.mail, &text(d)) }
    fn sees(&self, m: i64) -> Invitation { self.s.invitation(m).unwrap().unwrap() }
    fn week(&self) -> Vec<(String, i64)> { self.s.occurrences(MON, MON + 7 * D).unwrap().into_iter().filter(|o| !o.cancelled).map(|o| (o.event.title, o.event.start - MON)).collect() }
    fn first(&self) -> Occurrence { self.s.occurrences(MON, MON + 7 * D).unwrap().remove(0) }
    fn plans(&self, title: &str, repeats: &str, guests: &[&str]) -> i64 {
        self.s.add_event(&EventDraft { calendar_id: self.s.calendars().unwrap()[0].id, title: title.into(), start: MON + 9 * H, end: MON + 10 * H, all_day: false, zone: "Europe/Berlin".into(), place: "Main St".into(), notes: "secret plan".into(), repeats: repeats.into(), guests: guests.iter().map(|g| Guest { email: g.to_string(), name: String::new(), answer: Answer::Waiting, organizer: false }).collect(), alerts: vec![30], free: false, ..Default::default() }).unwrap()
    }
    fn answer_of(&self, who: &str) -> Vec<Answer> { self.s.occurrences(MON, MON + 7 * D).unwrap().iter().map(|o| o.event.guests.iter().find(|g| g.email == who).unwrap().answer).collect() }
}
fn text(d: &Draft) -> String { String::from_utf8(d.attachments[0].data.clone()).unwrap() }
fn at(v: &[(&str, i64)]) -> Vec<(String, i64)> { v.iter().map(|(t, s)| (t.to_string(), *s)).collect() }

#[test]
fn from_the_invitation_to_the_cancellation() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev", "cy@test.dev"]);
    let d = ann.s.invite_guests(id).unwrap().unwrap();
    assert_eq!((&d.to[..], d.subject.as_str(), d.attachments[0].mime.as_str()), (&["bo@test.dev".to_string(), "cy@test.dev".into()][..], "Invitation: Lunch", "text/calendar; method=REQUEST"));
    assert!(d.body.contains("2026-01-05 10:00–11:00 (Europe/Berlin)") && !text(&d).contains("VALARM"), "{}", d.body);
    assert!(ann.s.outbox().unwrap().is_empty(), "nothing leaves by itself");

    let m = bo.gets(&ann, &d);
    let i = bo.sees(m);
    assert_eq!((i.state, i.answer, i.by_organizer, i.event.title.as_str(), i.event_id), (New, Some(Answer::Waiting), true, "Lunch", None));
    assert!(bo.week().is_empty(), "only looking changes nothing");
    let (re, undo) = bo.s.answer_invitation(m, Answer::Yes, None).unwrap();
    assert_eq!((&re.to[..], re.subject.as_str(), re.attachments[0].mime.as_str()), (&["ann@test.dev".to_string()][..], "Accepted: Lunch", "text/calendar; method=REPLY"));
    // It says nothing about the others, nor what the organizer wrote.
    assert!(text(&re).contains("PARTSTAT=ACCEPTED") && !text(&re).contains("cy@test.dev") && !text(&re).contains("secret") && text(&re).matches("ATTENDEE").count() == 1, "{}", text(&re));
    assert!(bo.week() == at(&[("Lunch", 9 * H)]) && bo.first().answer == Some(Answer::Yes) && bo.s.outbox().unwrap().is_empty());
    assert_eq!((bo.sees(m).state, bo.sees(m).answer), (Known, Some(Answer::Yes)));
    bo.s.undo_event(undo).unwrap();
    assert!(bo.week().is_empty() && bo.sees(m).state == New);
    bo.s.answer_invitation(m, Answer::Yes, None).unwrap();

    let r = ann.gets(&bo, &re);
    let i = ann.sees(r);
    assert!(i.state == Answered && i.guest.as_ref().is_some_and(|g| g.email == "bo@test.dev" && g.answer == Answer::Yes) && i.answer.is_none());
    ann.s.take_invitation(r, None).unwrap();
    assert_eq!((ann.answer_of("bo@test.dev"), ann.answer_of("cy@test.dev"), ann.sees(r).state), (vec![Answer::Yes], vec![Answer::Waiting], Known));

    // Moved: the guests hear about it, and are asked again.
    let o = ann.first();
    let u = ann.s.change_event(id, o.original_start, Scope::All, &EventDraft { start: MON + 12 * H, end: MON + 13 * H, ..o.event }).unwrap();
    let news = ann.s.news_for_guests(&u).unwrap();
    assert!(news.len() == 1 && news[0].subject == "Changed: Lunch" && news[0].to.len() == 2);
    let m2 = bo.gets(&ann, &news[0]);
    assert!(bo.sees(m2).state == Changed && bo.week() == at(&[("Lunch", 9 * H)]));
    bo.s.take_invitation(m2, None).unwrap();
    assert!(bo.week() == at(&[("Lunch", 12 * H)]) && bo.first().answer != Some(Answer::Waiting) && bo.first().event.alerts == [10]);
    assert_eq!(bo.sees(m).state, Old, "the first mail is overtaken");
    assert!(bo.s.take_invitation(m, None).is_err() && bo.week() == at(&[("Lunch", 12 * H)]));

    // One is not invited any more, then it is called off.
    let o = ann.first();
    let u = ann.s.change_event(id, o.original_start, Scope::All, &EventDraft { guests: o.event.guests.iter().filter(|g| g.email != "cy@test.dev").cloned().collect(), ..o.event.clone() }).unwrap();
    let news = ann.s.news_for_guests(&u).unwrap();
    assert!(news.len() == 2 && news[0].to == ["cy@test.dev"] && news[0].attachments[0].mime.ends_with("CANCEL") && news[1].to == ["bo@test.dev"]);
    let u = ann.s.remove_event(id, o.original_start, Scope::All).unwrap();
    let news = ann.s.news_for_guests(&u).unwrap();
    assert!(news.len() == 1 && news[0].subject == "Cancelled: Lunch");
    let m3 = bo.gets(&ann, &news[0]);
    assert!(bo.sees(m3).state == Cancelled && bo.week().len() == 1);
    let u = bo.s.take_invitation(m3, None).unwrap();
    assert!(bo.week().is_empty() && bo.sees(m3).state == Gone && bo.s.news_for_guests(&u).unwrap().is_empty(), "a guest cancels nothing for others");
}

#[test]
fn one_time_of_a_series() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Class", "FREQ=DAILY;COUNT=4", &["bo@test.dev"]);
    let m = bo.gets(&ann, &ann.s.invite_guests(id).unwrap().unwrap());
    bo.s.answer_invitation(m, Answer::Maybe, None).unwrap();
    // The organizer's app sends changes of one time in mails of their own.
    let base = text(&ann.s.invite_guests(id).unwrap().unwrap());
    let one = |method: &str, more: &str, day: i64, hour: i64| base.replace("METHOD:REQUEST", &format!("METHOD:{method}")).lines().filter(|l| !l.starts_with("RRULE") && !l.starts_with("DTSTART;TZID") && !l.starts_with("DTEND") && !l.starts_with("SEQUENCE"))
        .map(|l| if l.starts_with("DTSTAMP") { format!("{l}\r\nSEQUENCE:3\r\nRECURRENCE-ID:2026010{day}T090000Z\r\nDTSTART:2026010{day}T{hour:02}0000Z\r\nDTEND:2026010{day}T{:02}0000Z\r\n{more}", hour + 1) } else { format!("{l}\r\n") }).collect::<String>().replace("Z\r\nSUMMARY", "Z\r\nSUMMARY");
    let fix = |s: String| s.replace("\r\n\r\n", "\r\n");
    let c = bo.gets_text("ann@test.dev", &fix(one("CANCEL", "", 6, 9)));
    let i = bo.sees(c);
    assert_eq!((i.state, i.original_start), (Cancelled, Some(MON + D + 9 * H)));
    bo.s.take_invitation(c, None).unwrap();
    let r = bo.gets_text("ann@test.dev", &fix(one("REQUEST", "", 7, 15)));
    assert_eq!(bo.sees(r).state, Changed);
    let (re, _) = bo.s.answer_invitation(r, Answer::No, None).unwrap();
    assert!(text(&re).contains("RECURRENCE-ID") && text(&re).contains("DECLINED") && !text(&re).contains("RRULE"), "{}", text(&re));
    assert_eq!(bo.week(), at(&[("Class", 9 * H), ("Class", 2 * D + 15 * H), ("Class", 3 * D + 9 * H)]));
    assert_eq!(bo.answer_of("bo@test.dev"), [Answer::Maybe, Answer::No, Answer::Maybe]);
    // The rest of the series changes, and what came for single times stays.
    let o = ann.first();
    let u = ann.s.change_event(id, o.original_start, Scope::All, &EventDraft { title: "Lesson".into(), ..o.event }).unwrap();
    let m = bo.gets(&ann, &ann.s.news_for_guests(&u).unwrap()[0]);
    bo.s.take_invitation(m, None).unwrap();
    assert_eq!(bo.week(), at(&[("Lesson", 9 * H), ("Class", 2 * D + 15 * H), ("Lesson", 3 * D + 9 * H)]));
    // The host notes the answer for that day only.
    let a = ann.gets(&bo, &re);
    assert_eq!(ann.sees(a).state, Answered);
    ann.s.take_invitation(a, None).unwrap();
    assert_eq!(ann.answer_of("bo@test.dev"), [Answer::Waiting, Answer::Waiting, Answer::No, Answer::Waiting]);
    // Invited to one day of something that nobody knows more about.
    let cy = person("cy@test.dev");
    let m = cy.gets_text("ann@test.dev", &fix(one("REQUEST", "", 8, 9)));
    cy.s.answer_invitation(m, Answer::Yes, None).unwrap();
    assert_eq!((cy.week(), cy.sees(m).state), (at(&[("Class", 3 * D + 9 * H)]), Known));
}

#[test]
fn nobody_else_changes_an_event() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev", "cy@test.dev"]);
    let good = text(&ann.s.invite_guests(id).unwrap().unwrap());
    let m = bo.gets_text("ann@test.dev", &good);
    let (re, _) = bo.s.answer_invitation(m, Answer::Yes, None).unwrap();
    let evil = "evil@bad.dev";
    let newer = good.replace("SEQUENCE:0", "SEQUENCE:9").replace("SUMMARY:Lunch", "SUMMARY:Call evil");
    let all = [
        // Sent by somebody else, in the organizer's name or their own.
        (evil, newer.clone()), (evil, newer.replace("ann@test.dev", evil)),
        // From the right address, but with another organizer.
        ("ann@test.dev", newer.replace("ORGANIZER;CN=an:mailto:ann@test.dev", "ORGANIZER:mailto:evil@bad.dev")),
        (evil, newer.replace("METHOD:REQUEST", "METHOD:CANCEL")), (evil, newer.replace("ann@test.dev", evil).replace("METHOD:REQUEST", "METHOD:CANCEL")),
    ];
    for (from, text) in &all {
        let m = bo.gets_text(from, text);
        assert_eq!(bo.sees(m).state, Doubtful, "{from} {text}");
        assert!(bo.s.take_invitation(m, None).is_err() && bo.s.answer_invitation(m, Answer::No, None).is_err());
    }
    assert!(bo.week() == at(&[("Lunch", 9 * H)]) && bo.first().answer == Some(Answer::Yes));
    // An answer in the name of another guest, or of somebody who was never asked.
    for (from, text) in [(evil, text(&re)), ("cy@test.dev", text(&re)), (evil, text(&re).replace("bo@test.dev", evil))] {
        let m = ann.gets_text(from, &text);
        assert_eq!(ann.sees(m).state, Doubtful, "{from}");
        assert!(ann.s.take_invitation(m, None).is_err());
    }
    assert_eq!(ann.answer_of("bo@test.dev"), [Answer::Waiting]);
    // The host cannot be made to follow a mail about their own event.
    let m = ann.gets_text(evil, &newer);
    assert!(ann.sees(m).state == Known && ann.s.answer_invitation(m, Answer::No, None).is_err());
    ann.s.take_invitation(m, None).unwrap_err();
    assert_eq!(ann.week(), at(&[("Lunch", 9 * H)]));
    // An event without guests that only has the same name.
    let cy = person("cy@test.dev");
    cy.s.import_ics("x", &good.lines().filter(|l| !l.starts_with("METHOD") && !l.starts_with("ORGANIZER") && !l.starts_with("ATTENDEE")).map(|l| format!("{l}\r\n")).collect::<String>()).unwrap();
    let m = cy.gets_text("ann@test.dev", &newer);
    assert_eq!(cy.sees(m).state, Doubtful);
}

#[test]
fn answers_out_of_order_and_mail_that_is_none() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev"]);
    let m = bo.gets(&ann, &ann.s.invite_guests(id).unwrap().unwrap());
    let stamped = |d: &Draft, t: &str| text(d).lines().map(|l| if l.starts_with("DTSTAMP") { format!("DTSTAMP:2026010{t}T000000Z\r\n") } else { format!("{l}\r\n") }).collect::<String>();
    let yes = stamped(&bo.s.answer_invitation(m, Answer::Yes, None).unwrap().0, "1");
    let no = stamped(&bo.s.answer_invitation(m, Answer::No, None).unwrap().0, "2");
    let b = ann.gets_text("bo@test.dev", &no);
    ann.s.take_invitation(b, None).unwrap();
    let a = ann.gets_text("bo@test.dev", &yes);
    assert_eq!((ann.sees(a).state, ann.answer_of("bo@test.dev")), (Old, vec![Answer::No]));
    // A no to what is not in the calendar leaves it empty.
    let cy = person("bo@test.dev");
    let m = cy.gets(&ann, &ann.s.invite_guests(id).unwrap().unwrap());
    cy.s.answer_invitation(m, Answer::No, None).unwrap();
    assert!(cy.week().is_empty() && cy.sees(m).answer == Some(Answer::No));
    // Passed on by a colleague: worth a word, and the answer still goes to the organizer.
    let m = cy.gets_text("colleague@test.dev", &yes.replace("METHOD:REPLY", "METHOD:REQUEST"));
    assert!(!cy.sees(m).by_organizer && cy.s.answer_invitation(m, Answer::Yes, None).unwrap().0.to == ["ann@test.dev"]);
    for bad in ["", "hello", "METHOD:REQUEST", "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR", &yes.replace("METHOD:REPLY", "METHOD:PUBLISH"), &yes.replace("METHOD:REPLY\r\n", "")] { let m = cy.gets_text("x@test.dev", bad); assert!(cy.s.invitation(m).unwrap().is_none() && cy.s.take_invitation(m, None).is_err()) }
    assert!(!is_invitation(&"METHOD:REQUEST\n".repeat(1 << 20)));
}

#[test]
fn a_service_and_ugot_do_not_do_the_same_twice() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev"]);
    let d = ann.s.invite_guests(id).unwrap().unwrap();
    let source = |p: &Person, origin, mails| { let s = p.s.save_calendar_source(&Source { id: 0, origin, account_id: Some(p.a), title: "x".into(), address: "x".into(), username: p.mail.into(), secret: String::new(), mails, checked_at: None, error: None }).unwrap(); p.s.found_calendars(s.id, &[Remote { remote_id: "k".into(), name: "K".into(), color: None, writable: true }]).unwrap()[0].id };
    let k = source(&bo, Origin::Google, true);
    let m = bo.gets(&ann, &d);
    assert!(bo.s.answer_invitation(m, Answer::Yes, Some(k)).is_err(), "Google puts it there itself");
    bo.s.answer_invitation(m, Answer::Yes, None).unwrap();
    // Google's copy comes later: one is left, with the answer.
    let f = ics::read(&text(&d), "UTC").unwrap().events.remove(0);
    bo.s.came_down(k, &[sync::Item { remote_id: "g1".into(), etag: "1".into(), raw: None, what: What::Event { found: f, whole: true } }], None, "").unwrap();
    assert!(bo.week() == at(&[("Lunch", 9 * H)]) && bo.first().event.calendar_id == k && bo.first().answer == Some(Answer::Yes) && bo.s.calendar_uploads(k).unwrap().len() == 1);
    // Whose guests the service mails gets no mail from Ugot.
    let k = source(&ann, Origin::Google, true);
    let o = ann.first();
    let id = ann.s.add_event_and_tell(&EventDraft { calendar_id: k, ..o.event }).unwrap();
    assert!(ann.s.invite_guests(id).is_err());
    let u = ann.s.remove_event_and_tell(id, MON + 9 * H, Scope::All).unwrap();
    assert!(ann.s.news_for_guests(&u).unwrap().is_empty());
}

#[test]
fn an_answer_that_is_taken_back_leaves_no_trace() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev"]);
    let m = bo.gets(&ann, &ann.s.invite_guests(id).unwrap().unwrap());
    // A no needs no place in the calendar and is only kept beside the mail.
    let (_, u) = bo.s.answer_invitation(m, Answer::No, None).unwrap();
    assert_eq!((bo.sees(m).answer, bo.week().len()), (Some(Answer::No), 0));
    bo.s.undo_event(u).unwrap();
    assert_eq!((bo.sees(m).answer, bo.sees(m).state), (Some(Answer::Waiting), New));
    // Back to the one before, but not over one that was given since.
    let (_, yes) = bo.s.answer_invitation(m, Answer::Yes, None).unwrap();
    let (_, no) = bo.s.answer_invitation(m, Answer::No, None).unwrap();
    bo.s.undo_event(no.clone()).unwrap();
    assert_eq!((bo.sees(m).answer, bo.first().answer), (Some(Answer::Yes), Some(Answer::Yes)));
    bo.s.undo_event(yes).unwrap();
    assert_eq!((bo.sees(m).answer, bo.sees(m).state, bo.week().len()), (Some(Answer::Waiting), New, 0));

    // A change that was answered is news again, and an older mail is still the older one.
    bo.s.answer_invitation(m, Answer::Yes, None).unwrap();
    let o = ann.first();
    let u = ann.s.change_event(id, o.original_start, Scope::All, &EventDraft { start: MON + 12 * H, end: MON + 13 * H, ..o.event }).unwrap();
    let m2 = bo.gets(&ann, &ann.s.news_for_guests(&u).unwrap()[0]);
    let (re, u) = bo.s.answer_invitation(m2, Answer::Maybe, None).unwrap();
    bo.s.undo_event(u).unwrap();
    assert_eq!((bo.sees(m2).state, bo.sees(m2).answer, bo.week()), (Changed, Some(Answer::Yes), at(&[("Lunch", 9 * H)])));
    // What a guest changes for themselves does not make the next mail of the host look old.
    let o = bo.first();
    for a in [5, 15, 20] { bo.s.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { alerts: vec![a], ..o.event.clone() }).unwrap(); }
    assert_eq!(bo.sees(m2).state, Changed);
    // The host's side: a noted answer, and an event that was called off.
    let r = ann.gets(&bo, &re);
    let u = ann.s.take_invitation(r, None).unwrap();
    assert_eq!(ann.sees(r).state, Known);
    ann.s.undo_event(u).unwrap();
    assert_eq!((ann.sees(r).state, ann.answer_of("bo@test.dev")), (Answered, vec![Answer::Waiting]));
}

#[test]
fn answered_from_the_calendar() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Class", "FREQ=DAILY;COUNT=4", &["bo@test.dev"]);
    let base = ann.s.invite_guests(id).unwrap().unwrap();
    let m = bo.gets(&ann, &base);
    bo.s.take_invitation(m, None).unwrap();
    let e = bo.first().event_id;
    // Somebody else's mail about it is not taken for the invitation.
    bo.gets_text("evil@bad.dev", &text(&base).replace("SEQUENCE:0", "SEQUENCE:9").replace("ann@test.dev", "evil@bad.dev"));
    let i = bo.s.event_invitation(e, None).unwrap();
    assert_eq!((i.message_id, i.state, i.original_start), (m, Known, None));
    let (d, u) = bo.s.answer_event(e, Some(MON + D + 9 * H), Answer::Yes).unwrap();
    assert!(d.to == ["ann@test.dev"] && d.subject == "Accepted: Class" && d.attachments[0].mime.ends_with("REPLY") && !text(&d).contains("RECURRENCE-ID"), "{}", text(&d));
    assert!(bo.s.outbox().unwrap().is_empty(), "only given back");
    assert_eq!((bo.answer_of("bo@test.dev"), bo.sees(m).answer), (vec![Answer::Yes; 4], Some(Answer::Yes)));
    bo.s.undo_event(u).unwrap();
    assert_eq!((bo.answer_of("bo@test.dev"), bo.sees(m).answer), (vec![Answer::Waiting; 4], Some(Answer::Waiting)));
    // The host is asked nothing, and what no mail is about cannot be answered.
    assert!(ann.s.event_invitation(id, None).is_err() && ann.s.answer_event(id, None, Answer::Yes).is_err() && bo.s.answer_event(999, None, Answer::Yes).is_err());
    // A change has to be seen first.
    let o = ann.first();
    let u = ann.s.change_event(id, o.original_start, Scope::All, &EventDraft { title: "Lesson".into(), ..o.event }).unwrap();
    let m2 = bo.gets(&ann, &ann.s.news_for_guests(&u).unwrap()[0]);
    let i = bo.s.event_invitation(e, None).unwrap();
    assert!((i.message_id, i.state) == (m2, Changed) && bo.s.answer_event(e, None, Answer::Yes).unwrap_err().to_string().contains("changed") && bo.answer_of("bo@test.dev") == [Answer::Waiting; 4]);
    bo.s.take_invitation(m2, None).unwrap();
    assert_eq!(text(&bo.s.answer_event(e, None, Answer::Maybe).unwrap().0).matches("TENTATIVE").count(), 1);
    bo.s.forget_invitations().unwrap();
    let why = bo.s.answer_event(e, None, Answer::No).unwrap_err().to_string();
    assert!(why.contains("ann@test.dev") && bo.answer_of("bo@test.dev") == [Answer::Maybe; 4], "{why}");
}

/// The service brought a newer version than the mail has: the answer is about what the user sees.
#[test]
fn answered_from_the_calendar_of_a_service() {
    let (ann, bo) = (person("ann@test.dev"), person("bo@test.dev"));
    let id = ann.plans("Lunch", "", &["bo@test.dev"]);
    let d = ann.s.invite_guests(id).unwrap().unwrap();
    let s = bo.s.save_calendar_source(&Source { id: 0, origin: Origin::Google, account_id: Some(bo.a), title: "x".into(), address: "x".into(), username: bo.mail.into(), secret: String::new(), mails: true, checked_at: None, error: None }).unwrap();
    let k = bo.s.found_calendars(s.id, &[Remote { remote_id: "k".into(), name: "K".into(), color: None, writable: true }]).unwrap().remove(0);
    assert_eq!(k.source_id, Some(s.id));
    let mut f = ics::read(&text(&d), "UTC").unwrap().events.remove(0);
    (f.entry.sequence, f.entry.draft.start, f.entry.draft.end) = (3, MON + 15 * H, MON + 16 * H);
    bo.s.came_down(k.id, &[sync::Item { remote_id: "g1".into(), etag: "1".into(), raw: None, what: What::Event { found: f, whole: true } }], None, "").unwrap();
    let e = bo.first().event_id;
    assert!(bo.s.answer_event(e, None, Answer::Yes).is_err(), "no mail yet");
    let m = bo.gets(&ann, &d);
    assert_eq!(bo.sees(m).state, Old);
    let (re, _) = bo.s.answer_event(e, None, Answer::Yes).unwrap();
    assert!(text(&re).contains("SEQUENCE:3") && text(&re).contains("T160000") && re.body.contains("16:00–17:00"), "{}\n{}", text(&re), re.body);
    assert!(bo.first().answer == Some(Answer::Yes) && !bo.s.calendar_uploads(k.id).unwrap()[0].tell);
}

/// The service's own copy takes the place of Ugot's between the answer and its undo.
#[test]
fn an_answer_is_taken_back_wherever_the_event_is_now() {
    let source = |p: &Person, origin, writable| { let s = p.s.save_calendar_source(&Source { id: 0, origin, account_id: None, title: "x".into(), address: "x".into(), username: String::new(), secret: String::new(), mails: true, checked_at: None, error: None }).unwrap(); p.s.found_calendars(s.id, &[Remote { remote_id: "k".into(), name: "K".into(), color: None, writable }]).unwrap()[0].id };
    let copy = |p: &Person, k: i64, d: &Draft, raw: &str| p.s.came_down(k, &[sync::Item { remote_id: "g1".into(), etag: "1".into(), raw: Some(raw.into()), what: What::Event { found: ics::read(&text(d), "UTC").unwrap().events.remove(0), whole: true } }], None, "").unwrap();
    let ann = person("ann@test.dev");
    let id = ann.plans("Class", "FREQ=DAILY;COUNT=3", &["bo@test.dev"]);
    let d = ann.s.invite_guests(id).unwrap().unwrap();
    use Answer::*;
    // Microsoft has not heard of it, so it can still be taken back.
    let bo = person("bo@test.dev");
    let k = source(&bo, Origin::Microsoft, true);
    let m = bo.gets(&ann, &d);
    let (_, u) = bo.s.answer_invitation(m, Yes, None).unwrap();
    copy(&bo, k, &d, r#"{"responseStatus":{"response":"notResponded"}}"#);
    assert_eq!(bo.answer_of("bo@test.dev"), [Yes; 3]);
    bo.s.undo_event(u).unwrap();
    assert_eq!((bo.answer_of("bo@test.dev"), bo.sees(m).answer, bo.first().event.calendar_id), (vec![Waiting; 3], Some(Waiting), k));
    // An answer for one day goes along and comes back alone. One that was given since then stays.
    let bo = person("bo@test.dev");
    let k = source(&bo, Origin::Google, true);
    let m = bo.gets(&ann, &d);
    bo.s.answer_invitation(m, Yes, None).unwrap();
    let day = text(&d).lines().filter(|l| !l.starts_with("RRULE") && !l.starts_with("DTSTART") && !l.starts_with("DTEND")).map(|l| if l.starts_with("DTSTAMP") { format!("{l}\r\nRECURRENCE-ID:20260106T090000Z\r\nDTSTART:20260106T100000Z\r\nDTEND:20260106T110000Z\r\n") } else { format!("{l}\r\n") }).collect::<String>().replace("SEQUENCE:0", "SEQUENCE:1");
    let one = bo.gets_text("ann@test.dev", &day);
    let (_, u) = bo.s.answer_invitation(one, No, None).unwrap();
    copy(&bo, k, &d, "{}");
    assert_eq!(bo.answer_of("bo@test.dev"), [Yes, No, Yes]);
    bo.s.undo_event(u.clone()).unwrap();
    assert_eq!(bo.answer_of("bo@test.dev"), [Yes; 3], "as the whole series was answered before");
    bo.s.answer_invitation(m, Maybe, None).unwrap();
    bo.s.undo_event(u.clone()).unwrap();
    assert_eq!(bo.answer_of("bo@test.dev"), [Maybe; 3]);
    // Gone from there: nothing is said to be taken back that was not.
    bo.s.came_down(k, &[], Some(&Default::default()), "").unwrap();
    for p in bo.s.calendar_uploads(k).unwrap() { bo.s.lost_to(&p, None).unwrap() }
    assert!(bo.week().is_empty() && bo.s.undo_event(u).unwrap_err().to_string().contains("cannot be taken back") && bo.week().is_empty());
    // A calendar that is only read cannot take the answer over, so Ugot's own copy stays with it.
    let bo = person("bo@test.dev");
    let k = source(&bo, Origin::Link, false);
    let m = bo.gets(&ann, &d);
    let (_, u) = bo.s.answer_invitation(m, Yes, None).unwrap();
    copy(&bo, k, &d, "");
    assert_eq!((bo.week().len(), bo.sees(m).answer), (6, Some(Yes)));
    bo.s.undo_event(u).unwrap();
    assert_eq!((bo.week().len(), bo.sees(m).answer), (3, Some(Waiting)));
}
