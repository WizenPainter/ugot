//! Getting to zero, newsletters, and that what a key does stays quick in a large mailbox.

use ugot_core::{actions::Action, store::Lane, *};
use std::time::{Duration, Instant};

fn account(s: &Store, email: &str) -> i64 {
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: email.into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    for r in [Role::Inbox, Role::Archive, Role::Sent, Role::Trash, Role::Spam] { s.add_folder(a, r.as_str(), r).unwrap(); }
    a
}
fn msg(s: &Store, account_id: i64, role: Role, id: i64, from: &str) -> IncomingMessage {
    let folder_id = s.folders(account_id).unwrap().into_iter().find(|f| f.role == role).unwrap().id;
    IncomingMessage { account_id, folder_id, uid: id as u32, role, seen: true, flagged: false, message_id: format!("<{id}>"), references: vec![], subject: format!("Subject {id}"), from: Address::new(from.split('@').next().unwrap(), from), reply_to: vec![], to: vec![], cc: vec![], bcc: vec![],
        date: id * 1000, text: format!("Words {id}"), html: String::new(), attachments: vec![], category: None, unsubscribe: from.starts_with("news").then(|| "https://x.example/".into()), list_id: false, bulk: false, extra: Default::default() }
}

#[test]
fn newsletters_by_sender() {
    let s = Store::open_in_memory().unwrap();
    let (a, b) = (account(&s, "me@a.dev"), account(&s, "me@b.dev"));
    for i in 1..=3 { s.ingest(&IncomingMessage { seen: i == 1, ..msg(&s, a, if i == 2 { Role::Archive } else { Role::Inbox }, i, "news@one.dev") }).unwrap(); }
    s.ingest(&msg(&s, b, Role::Inbox, 4, "news@two.dev")).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, 5, "ana@people.dev")).unwrap();
    // Never from Spam or Trash.
    s.ingest(&msg(&s, a, Role::Spam, 6, "news@evil.dev")).unwrap();
    s.ingest(&msg(&s, a, Role::Trash, 7, "news@one.dev")).unwrap();
    let all = s.newsletters(None, None, 10).unwrap();
    assert_eq!(all.iter().map(|n| (n.email.as_str(), n.name.as_str(), n.count, n.read, n.inbox, n.last)).collect::<Vec<_>>(), [("news@one.dev", "news", 3, 1, 2, 3000), ("news@two.dev", "news", 1, 1, 1, 4000)]);
    assert_eq!(s.message(all[0].message).unwrap().unwrap().subject, "Subject 3");
    assert_eq!(s.newsletters(Some(&[b]), None, 10).unwrap().len(), 1);
    let one = s.message(all[1].message).unwrap().unwrap().thread_id;
    assert_eq!(s.newsletters(None, Some(&[one]), 10).unwrap(), all[1..]);
    assert!(s.newsletters(Some(&[]), None, 10).unwrap().is_empty());
}

#[test]
fn everything_from_a_sender_is_nothing_from_others() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s, "me@a.dev");
    let id = |n: i64| s.search(&format!("subject:\"Subject {n}\""), None, 1).unwrap()[0].id;
    for i in [1, 2, 5] { s.ingest(&msg(&s, a, Role::Inbox, i, "news@one.dev")).unwrap(); }
    // Somebody answered on the list: that conversation is not only the sender's.
    s.ingest(&IncomingMessage { references: vec!["<2>".into()], ..msg(&s, a, Role::Inbox, 3, "ana@people.dev") }).unwrap();
    s.ingest(&msg(&s, a, Role::Archive, 4, "news@one.dev")).unwrap();
    s.act(Action::Snooze(i64::MAX), &[id(5)]).unwrap();
    assert_eq!(s.inbox_from(&["News@one.dev".into()], None).unwrap(), [id(1)]);
    let mut both = s.inbox_from(&["news@one.dev".into(), "ana@people.dev".into()], Some(&[a])).unwrap();
    both.sort();
    assert_eq!(both, [id(1), id(3)]);
}

#[test]
fn a_sweep_takes_what_is_old_and_not_kept() {
    let s = Store::open_in_memory().unwrap();
    let (a, b) = (account(&s, "me@a.dev"), account(&s, "me@b.dev"));
    let put = |account, id, from: &str, seen, flagged| { s.ingest(&IncomingMessage { seen, flagged, ..msg(&s, account, Role::Inbox, id, from) }).unwrap().unwrap() };
    let thread = |m: i64| s.message(m).unwrap().unwrap().thread_id;
    let old = thread(put(a, 1, "ana@people.dev", true, false));
    let unread_person = thread(put(a, 2, "ana@people.dev", false, false));
    let unread_list = thread(put(a, 3, "news@one.dev", false, false));
    let starred = thread(put(a, 4, "bo@people.dev", true, true));
    let other = thread(put(b, 5, "cy@people.dev", true, false));
    let new = thread(put(a, 9, "ana@people.dev", true, false));
    // Old, but something new came in it.
    let alive = thread(put(a, 6, "dan@people.dev", true, false));
    s.ingest(&IncomingMessage { references: vec!["<6>".into()], ..msg(&s, a, Role::Inbox, 10, "dan@people.dev") }).unwrap();
    let snoozed = thread(put(a, 7, "eve@people.dev", true, false));
    s.act(Action::Snooze(i64::MAX), &[snoozed]).unwrap();
    let go = |accounts: Option<&[i64]>, before, starred, people| { let mut v: Vec<i64> = s.to_sweep(accounts, Keep { starred, people }).unwrap().into_iter().filter(|x| x.1 < before).map(|x| x.0).collect(); v.sort(); v };
    assert_eq!(go(None, 8000, true, true), [old, unread_list, other]);
    assert_eq!(go(Some(&[a]), 8000, true, true), [old, unread_list]);
    assert_eq!(go(Some(&[a]), 8000, false, true), [old, unread_list, starred]);
    assert_eq!(go(Some(&[a]), 8000, true, false), [old, unread_person, unread_list]);
    assert_eq!(go(None, i64::MAX, false, false), [old, unread_person, unread_list, starred, other, new, alive]);
    // Undo brings back exactly that.
    let before: Vec<_> = s.threads(&ThreadQuery::new(View::Inbox)).unwrap().threads;
    let u = s.act(Action::Archive, &go(None, 8000, true, true)).unwrap();
    assert_eq!(s.threads(&ThreadQuery::new(View::Inbox)).unwrap().threads.len(), before.len() - 3);
    s.undo(&u).unwrap();
    assert_eq!(s.threads(&ThreadQuery::new(View::Inbox)).unwrap().threads, before);
}

/// The best of a few: a busy computer makes some slow, a real mistake all of them.
fn best(mut f: impl FnMut()) -> Duration { (0..7).map(|_| { let t = Instant::now(); f(); t.elapsed() }).min().unwrap() }

#[test]
fn a_key_costs_the_same_in_a_large_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("mail.db"), &[7; 32]).unwrap();
    let a = account(&s, "me@a.dev");
    for i in 1..=6000 { s.ingest(&IncomingMessage { seen: i % 9 != 0, ..msg(&s, a, if i % 3 == 0 { Role::Archive } else { Role::Inbox }, i, &format!("news{}@one.dev", i % 200)) }).unwrap(); }
    let q = ThreadQuery::new(View::Inbox);
    let ids = s.thread_ids(&q).unwrap();
    let warm = s.lane(Lane::Warm);
    let whole = best(|| drop(warm.thread_ids(&q)));
    let mut n = 0;
    // What archiving does: change one conversation, and look up that one.
    let one = best(|| { n += 1; s.act(Action::Archive, &ids[n..=n]).unwrap(); assert!(warm.threads(&ThreadQuery { among: Some(vec![ids[n]]), ..q.clone() }).unwrap().threads.is_empty()) });
    let open = best(|| assert!(s.thread(ids[50]).unwrap().is_some()));
    let list = best(|| assert_eq!(warm.threads(&q).unwrap().threads.len(), 100));
    let many = best(|| { let u = s.act(Action::Archive, &ids[500..1000]).unwrap(); s.undo(&u).unwrap() });
    let lists = best(|| assert_eq!(s.newsletters(None, None, 200).unwrap().len(), 200));
    println!("whole list {whole:.1?}, archive {one:.1?}, open {open:.1?}, 100 lines {list:.1?}, 500 there and back {many:.1?}, newsletters {lists:.1?}");
    // Against the whole list, so that it holds on any computer; and in time, many times what it takes.
    assert!(one < whole, "archiving one conversation reads the whole list");
    assert!(one < Duration::from_millis(50) && open < Duration::from_millis(50) && list < Duration::from_millis(400) && lists < Duration::from_millis(400) && many < Duration::from_secs(4));
}

#[test]
fn reading_goes_on_while_something_writes() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("mail.db"), &[7; 32]).unwrap();
    let a = account(&s, "me@a.dev");
    s.ingest(&msg(&s, a, Role::Inbox, 1, "ana@people.dev")).unwrap();
    s.warm_up();
    s.lane(Lane::Back).tidy();
    // Interrupted with nobody searching: the next search is not hurt.
    s.stop_search();
    assert_eq!(s.lane(Lane::Search).search("words", None, 5).unwrap().len(), 1);
    for lane in [Lane::Front, Lane::Back, Lane::Search, Lane::Warm] {
        let u = s.lane(lane).act(Action::Archive, &[1]).unwrap();
        for other in [Lane::Front, Lane::Back, Lane::Search, Lane::Warm] { assert!(s.lane(other).threads(&ThreadQuery::new(View::Inbox)).unwrap().threads.is_empty()); }
        s.undo(&u).unwrap();
    }
}

#[test]
fn what_nobody_answered_is_not_swept_away() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s, "me@a.dev");
    s.ingest(&msg(&s, a, Role::Inbox, 1, "ana@people.dev")).unwrap();
    s.ingest(&IncomingMessage { references: vec!["<1>".into()], ..msg(&s, a, Role::Sent, 2, "me@a.dev") }).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, 3, "bo@people.dev")).unwrap();
    let id = s.message(1).unwrap().unwrap().thread_id;
    assert_eq!(s.to_sweep(None, Keep::default()).unwrap().len(), 2);
    s.remind(id, now_ms() - 1).unwrap();
    s.update_health(a, |h| h.receiving.ok(now_ms())).unwrap();
    assert_eq!(s.wake_reminders(now_ms()).unwrap().len(), 1);
    assert_eq!(s.to_sweep(None, Keep::default()).unwrap().iter().map(|x| x.0).filter(|x| *x == id).count(), 0);
}
