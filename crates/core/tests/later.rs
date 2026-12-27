//! Reminders and planned sending, all at made-up times.
use ugot_core::{actions::Action, later::TOO_LATE, *};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;

struct Mailbox { s: Store, a: i64, t: i64 }
impl Mailbox {
    fn new(provider: Provider) -> Self {
        let s = Store::open_in_memory().unwrap();
        let e = Endpoint::new("h", 1, Security::Tls);
        let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
        for (p, r) in [("INBOX", Role::Inbox), ("Archive", Role::Archive), ("Sent", Role::Sent), ("Trash", Role::Trash), ("Junk", Role::Spam)] { s.add_folder(a, p, r).unwrap(); }
        Self { s, a, t: now_ms() }
    }
    fn mail(&self, role: Role, id: &str, refs: &[&str], date: i64) -> IncomingMessage {
        let (me, ana, sent) = (Address::new("Me", "me@test.dev"), Address::new("Ana", "ana@people.dev"), role == Role::Sent);
        IncomingMessage { account_id: self.a, folder_id: self.s.folders(self.a).unwrap().into_iter().find(|f| f.role == role).unwrap().id, uid: (date % 1_000_000_007) as u32, role, seen: true, flagged: false, message_id: format!("<{id}>"),
            references: refs.iter().map(|r| format!("<{r}>")).collect(), subject: "Plan".into(), from: if sent { me.clone() } else { ana.clone() }, reply_to: vec![], to: vec![if sent { ana } else { me }], cc: vec![], bcc: vec![],
            date, text: "Hi".into(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra::default() }
    }
    fn add(&self, m: IncomingMessage) -> i64 { let id = self.s.ingest(&m).unwrap().unwrap(); self.s.message(id).unwrap().unwrap().thread_id }
    fn inbox(&self) -> Vec<i64> { self.s.threads(&ThreadQuery { category: Some(Category::Primary), ..ThreadQuery::new(View::Inbox) }).unwrap().threads.iter().map(|t| t.id).collect() }
    fn current(&self, now: i64) { self.s.update_health(self.a, |h| h.receiving.ok(now)).unwrap(); }
    fn wake(&self, now: i64) -> usize { self.current(now); self.s.wake_reminders(now).unwrap().len() }
}

#[test]
fn comes_back_once_when_nobody_answers() {
    let b = Mailbox::new(Provider::Imap);
    let other = b.add(b.mail(Role::Inbox, "other", &[], b.t));
    let t = b.add(b.mail(Role::Sent, "1", &[], b.t - H));
    b.s.remind(t, b.t + 3 * D).unwrap();
    assert_eq!((b.wake(b.t + 2 * D), b.inbox()), (0, vec![other]));
    // Ugot was closed meanwhile: an answer may wait on the server.
    b.current(b.t);
    assert_eq!(b.s.wake_reminders(b.t + 3 * D).unwrap(), []);
    assert_eq!((b.wake(b.t + 3 * D), b.inbox()), (1, vec![t, other]));
    assert_eq!(b.wake(b.t + 4 * D), 0, "told once");
    let r = b.s.reminders().unwrap().remove(0);
    assert!(r.due && r.thread_id == Some(t) && r.since == b.t - H);
    // Done, and undone.
    let u = b.s.act(Action::Archive, &[t]).unwrap();
    assert!(b.inbox() == [other] && b.s.reminders().unwrap().is_empty());
    b.s.undo(&u).unwrap();
    assert_eq!(b.inbox(), [t, other]);
    // Another time.
    let u = b.s.change_reminder(&r, Some(b.t + 9 * D)).unwrap();
    assert!(b.inbox() == [other] && !b.s.reminders().unwrap()[0].due);
    b.s.undo(&u).unwrap();
    // The answer comes after all.
    let mut re = b.mail(Role::Inbox, "2", &["1"], b.t + 3 * D);
    re.from = Address::new("Someone else", "bo@people.dev");
    b.add(re);
    assert!(b.s.reminders().unwrap().is_empty());
    assert!(b.s.remind(t, b.t + 9 * D).is_err(), "the last word is theirs");
}

#[test]
fn only_a_person_answers() {
    let b = Mailbox::new(Provider::Imap);
    let t = b.add(b.mail(Role::Sent, "1", &["0"], b.t));
    b.s.remind(t, b.t + D).unwrap();
    let left = || b.s.reminders().unwrap().len();
    let away = IncomingMessage { extra: Extra { automatic: Automatic::Reply, utc_offset: None, ..Extra::default() }, ..b.mail(Role::Inbox, "away", &["1"], b.t + H) };
    b.add(away);
    assert_eq!(left(), 1, "out of office");
    b.s.ingest(&b.mail(Role::Spam, "junk", &["1"], b.t + H)).unwrap();
    assert_eq!(left(), 1, "spam");
    b.add(b.mail(Role::Sent, "more", &["1"], b.t + H));
    assert_eq!(left(), 1, "the user again");
    assert_eq!(b.add(b.mail(Role::Archive, "old", &["0"], b.t - 9 * D)), t);
    assert_eq!(left(), 1, "older mail that is only fetched now");
    let u = b.s.act(Action::Archive, &[t]).unwrap();
    assert_eq!(left(), 1, "archived is only out of sight");
    b.s.undo(&u).unwrap();
    b.add(b.mail(Role::Inbox, "3", &["1"], b.t - D));
    assert_eq!(left(), 0, "their clock is wrong, but it answers this one");
}

#[test]
fn a_bounce_brings_it_back_at_once() {
    let b = Mailbox::new(Provider::Imap);
    let t = b.add(b.mail(Role::Sent, "1", &[], b.t));
    b.s.remind(t, b.t + 5 * D).unwrap();
    b.add(IncomingMessage { from: Address::new("", "mailer-daemon@test.dev"), extra: Extra { automatic: Automatic::Bounce, utc_offset: None, ..Extra::default() }, ..b.mail(Role::Inbox, "b", &["1"], b.t + 1) });
    let due = b.s.wake_reminders(now_ms()).unwrap();
    assert!(due.len() == 1 && due[0].bounced && b.inbox() == [t]);
}

#[test]
fn set_while_writing_and_the_server_renames_it() {
    for (provider, copy_first) in [(Provider::Microsoft, false), (Provider::Google, true)] {
        let b = Mailbox::new(provider);
        let d = Draft { account_id: b.a, to: vec!["Ana@people.dev".into()], subject: "Plan".into(), body: "Hi".into(), remind_at: Some(b.t + D), ..Draft::default() };
        let id = b.s.enqueue(&d, 0).unwrap();
        // Taken back within the undo time, nothing is left but the draft.
        let d = b.s.cancel_send(id).unwrap().unwrap();
        assert!(d.remind_at.is_some() && b.s.reminders().unwrap().is_empty());
        let id = b.s.enqueue(&d, 0).unwrap();
        b.s.claim_due(now_ms()).unwrap();
        let copy = b.mail(Role::Sent, "outlooks-own", &[], b.t);
        if copy_first { b.add(copy.clone()); }
        b.s.sent(id).unwrap();
        if !copy_first { assert_eq!(b.s.reminders().unwrap()[0].thread_id, None); b.add(copy); }
        let r = b.s.reminders().unwrap().remove(0);
        assert!(r.message_id == "<outlooks-own>" && r.thread_id.is_some());
        b.add(b.mail(Role::Inbox, "re", &["outlooks-own"], b.t + H));
        assert!(b.s.reminders().unwrap().is_empty());
    }
}

#[test]
fn a_follow_up_ends_the_old_one() {
    let b = Mailbox::new(Provider::Imap);
    let t = b.add(b.mail(Role::Sent, "1", &[], b.t - D));
    let source = b.s.thread(t).unwrap().unwrap().messages[0].id;
    b.s.remind(t, b.t).unwrap();
    assert_eq!(b.wake(b.t), 1);
    let id = b.s.enqueue(&Draft { account_id: b.a, to: vec!["ana@people.dev".into()], subject: "Re: Plan".into(), mode: ReplyMode::Reply, source_id: Some(source), remind_at: Some(b.t + 2 * D), ..Draft::default() }, 0).unwrap();
    assert_eq!(b.inbox(), [t], "not before it is sent");
    b.s.claim_due(now_ms()).unwrap();
    b.s.sent(id).unwrap();
    let r = b.s.reminders().unwrap();
    assert!(b.inbox().is_empty() && r.len() == 1 && !r[0].due && r[0].due_at == b.t + 2 * D);
}

#[test]
fn trash_takes_the_reminder_along_and_undo_brings_it_back() {
    let b = Mailbox::new(Provider::Imap);
    let t = b.add(b.mail(Role::Sent, "1", &[], b.t));
    let u = b.s.remind(t, b.t + D).unwrap();
    b.s.undo(&u).unwrap();
    assert!(b.s.reminders().unwrap().is_empty());
    b.s.remind(t, b.t + D).unwrap();
    let u = b.s.act(Action::Trash, &[t]).unwrap();
    assert!(b.s.reminders().unwrap().is_empty());
    b.s.undo(&u).unwrap();
    assert_eq!(b.s.reminders().unwrap().len(), 1);
}

#[test]
fn a_planned_message_that_is_too_late_waits_for_the_users_word() {
    let b = Mailbox::new(Provider::Imap);
    let d = Draft { account_id: b.a, to: vec!["ana@people.dev".into()], ..Draft::default() };
    let at = b.t + D;
    let id = b.s.schedule(&d, at).unwrap();
    assert!(b.s.claim_due(at - 1).unwrap().is_empty());
    assert_eq!(b.s.claim_due(at + TOO_LATE).unwrap().len(), 1, "a little late is fine");
    b.s.send_postponed(id, at + TOO_LATE, "offline").unwrap();
    assert!(b.s.claim_due(at + TOO_LATE + 1).unwrap().is_empty());
    let o = b.s.outbox().unwrap().remove(0);
    assert!(o.is_late() && o.planned == Some(at) && b.s.next_send_at().unwrap().is_none());
    b.s.reschedule(id, at + 2 * D).unwrap();
    assert!(b.s.claim_due(at + D).unwrap().is_empty() && !b.s.outbox().unwrap()[0].is_late());
    assert_eq!(b.s.claim_due(at + 2 * D).unwrap().len(), 1);
    assert!(b.s.reschedule(id, at + 3 * D).is_err(), "it is leaving");
    // "Send now" is the user's word. What was to go at once is never too late.
    b.s.send_failed(id, "no").unwrap();
    b.s.send_again(id).unwrap();
    b.s.enqueue(&d, b.t).unwrap();
    assert_eq!(b.s.claim_due(b.t + 30 * D).unwrap().len(), 2);
}

#[test]
fn remembers_where_someone_writes_from() {
    let b = Mailbox::new(Provider::Imap);
    let from = |id: &str, o, date, list| { b.add(IncomingMessage { list_id: list, extra: Extra { utc_offset: Some(o), automatic: Automatic::No, ..Extra::default() }, ..b.mail(Role::Inbox, id, &[], date) }); b.s.offset_of("Ana@people.dev").unwrap().map(|o| o.0) };
    assert_eq!(from("1", 0, 10, false), None, "UTC says nothing");
    assert_eq!(from("2", 480, 20, false), Some(480));
    assert_eq!(from("3", 60, 15, false), Some(480), "older");
    assert_eq!(from("4", 60, 30, true), Some(480), "a list");
    assert_eq!(from("5", -300, 40, false), Some(-300));
    b.s.set_zone_of("Ana@people.dev", "Asia/Singapore").unwrap();
    assert_eq!((b.s.zone_of("ana@people.dev").unwrap().as_str(), b.s.zone_of("bo@people.dev").unwrap().as_str()), ("Asia/Singapore", ""));
}
