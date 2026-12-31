//! Looking on the servers for mail that is not here.

use super::*;
use ugot_core::search::{Look, Part, Query, What};
use ugot_mail::seek::{Asked, Asking, Row, ServerSearch, PAGE};

fn ana(id: &'static str, subject: &'static str, days: f64) -> Mail { mail(id, "Ana Lind <ana@people.dev>", subject, 24.0 * days) }
fn there(mail: &[Mail]) -> Value { json!(mail.iter().map(Mail::stored).collect::<Vec<_>>()) }
/// An inbox with one fresh message, and what else there is.
fn server(folders: Value) -> Fixture { with(FULL, folders) }
fn with(plugins: &[&str], folders: Value) -> Fixture {
    let mut all = json!({ "Sent": { "special-use": "\\Sent" }, "Archive": { "special-use": "\\Archive" }, "Trash": { "special-use": "\\Trash" }, "Junk": { "special-use": "\\Junk" } });
    for (k, v) in folders.as_object().unwrap() { for (k2, v2) in v.as_object().unwrap() { all[k][k2] = v2.clone(); } }
    Fixture::start(plugins, json!({ "INBOX": { "messages": there(&[ana("new", "Plan of today", 0.1)]) }, "": { "separator": "/", "folders": all } }), "")
}
fn usual_mail() -> Fixture {
    server(json!({
        "Trash": { "messages": there(&[ana("t1", "Plan binned", 3.0).body("The café at noon"), ana("t2", "Plan binned long ago", 700.0)]) },
        "Archive": { "messages": there(&[ana("o1", "Plan of old", 500.0)]) },
        "Junk": { "messages": there(&[mail("s1", "Win <win@spam.dev>", "Plan to get rich", 200.0 * 24.0)]) },
        "Clients": { "messages": there(&[ana("c1", "Plan for a client", 300.0)]) },
    }))
}
fn done(s: &ServerSearch) -> Vec<Asked> {
    let end = Instant::now() + Duration::from_secs(12);
    while s.asked().iter().any(|a| a.state == Asking::Searching) { assert!(Instant::now() < end, "{:?}", s.asked()); std::thread::sleep(Duration::from_millis(20)); }
    s.asked()
}
fn ask(a: &App, q: &str) -> Asked { let s = a.engine.search_server(Query::read(q), None).unwrap(); let mut v = done(&s); assert_eq!(v.len(), 1); v.remove(0) }
fn found(a: &App, q: &str) -> String { let r = ask(a, q); assert_eq!(r.state, Asking::Found, "{q}"); subjects(&r) }
fn subjects(a: &Asked) -> String { a.rows.iter().map(|r| format!("{} [{}]", r.subject, r.place_name)).collect::<Vec<_>>().join(", ") }
fn row(a: &App, q: &str) -> Row { let mut r = ask(a, q).rows; assert_eq!(r.len(), 1, "{q}: {r:?}"); r.remove(0) }
fn here(a: &App, q: &str) -> Vec<String> { a.store.find(&Look { query: Query::read(q), limit: 50, ..Look::default() }).unwrap().all().map(|h| h.thread.subject.clone()).collect() }
/// Two more rounds of the sync.
fn settle(a: &App) { for _ in 0..2 { a.server.log(); a.engine.sync_now(); a.until("a round", |a| a.server.call(json!({ "op": "log" })).as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("SEARCH"))); std::thread::sleep(Duration::from_millis(300)); } }

#[test]
fn mail_that_is_only_on_the_server_is_found_and_told_apart() {
    let a = App::new(usual_mail());
    assert_eq!(here(&a, "plan"), ["Plan of today"]);
    a.server.log();
    let all = ask(&a, "plan");
    assert_eq!(subjects(&all), "Plan of today [Inbox], Plan binned [Trash], Plan to get rich [Spam], Plan for a client [Clients], Plan of old [Archive], Plan binned long ago [Trash]");
    assert_eq!(all.rows.iter().map(|r| r.here.is_some()).collect::<Vec<_>>(), [true, false, false, false, false, false]);
    assert!(!all.more && all.missed.is_empty() && all.rows[2].place == Role::Spam);
    for (q, want) in [("plan in:trash", "Plan binned [Trash], Plan binned long ago [Trash]"), ("in:spam", "Plan to get rich [Spam]"), ("plan in:clients", "Plan for a client [Clients]"), ("cafe in:trash", ""), ("café", "Plan binned [Trash]"), ("subject:\"plan binned\" -ago", "Plan binned [Trash]"),
        ("from:win", "Plan to get rich [Spam]"), ("plan older:1y -in:trash", "Plan of old [Archive]"), ("plan newer:10d", "Plan of today [Inbox], Plan binned [Trash]"), ("-from:ana", "Plan to get rich [Spam]"), ("with:ana older:600d", "Plan binned long ago [Trash]"), ("plan has:pdf", ""), ("is:starred", ""), ("account:nobody plan", "-"), ("", "-")] {
        if want == "-" { assert!(a.engine.search_server(Query::read(q), None).unwrap().asked().is_empty()); continue }
        assert_eq!(found(&a, q), want, "{q}");
    }
    // Only looked at: nothing opened for writing, nothing marked.
    let log = a.server.log();
    assert!(!log.iter().any(|l| ["STORE", "MOVE", "COPY", "EXPUNGE", "BODY["].iter().any(|w| l.contains(w)) || l.contains("SELECT \"Trash\"")), "{log:?}");
    assert!(["Trash", "Junk", "Archive", "Clients"].iter().all(|f| a.server.list(f).iter().all(|m| m.1.is_empty())));
    // And nothing of it came here.
    settle(&a);
    assert_eq!((here(&a, "plan in:anywhere"), a.subjects(View::Trash)), (vec!["Plan of today".to_string()], vec![]));
}

#[test]
fn a_find_is_read_and_goes_back_to_the_inbox() {
    let mut deleted = invoice();
    (deleted.id, deleted.subject, deleted.hours) = ("d1", "Invoice of March", 24.0 * 200.0);
    let a = App::new(server(json!({ "Trash": { "messages": there(&[deleted, ana("t2", "Other", 100.0)]) } })));
    let r = row(&a, "invoice.pdf in:trash has:pdf");
    assert_eq!((r.place_name.as_str(), r.files[0].filename.as_str(), r.from.email.as_str(), r.seen), ("Trash", "invoice.pdf", "bo@people.dev", false));
    let m = block_on(a.engine.server_message(&r)).unwrap();
    assert!(m.text.contains("See the invoice") && m.role == Role::Trash && (m.id, m.thread_id) == (0, 0), "{m:?}");
    assert_eq!(block_on(a.engine.server_file(&r, m.attachments[0].part.clone())).unwrap(), b"PDFDATA");
    assert!(a.server.list("Trash").iter().all(|m| m.1.is_empty()));

    let thread = block_on(a.engine.server_to_inbox(&r)).unwrap().unwrap();
    let t = a.store.thread(thread).unwrap().unwrap();
    assert_eq!((t.summary.subject.as_str(), t.messages[0].role, t.messages[0].attachments.len(), t.messages[0].seen), ("Invoice of March", Role::Inbox, 1, false));
    assert_eq!((a.server.ids("Trash"), a.server.ids("INBOX")), (vec!["<t2@x>".to_string()], vec!["<d1@x>".into(), "<new@x>".into()]));
    // The sync has nothing against it, and it is there once.
    settle(&a);
    assert_eq!(a.subjects(View::Inbox), ["Plan of today", "Invoice of March"]);
    assert!(a.clean() && a.server.ids("INBOX").len() == 2);
    // From now on it is mail like any other: thrown away, undone, and thrown away.
    assert_eq!(row(&a, "subject:march").here.unwrap().thread, thread);
    let undo = a.store.act(Action::Trash, &[thread]).unwrap();
    a.until("the bin", |a| a.server.ids("Trash").len() == 2 && a.clean());
    a.store.undo(&undo).unwrap();
    a.until("the way back", |a| a.server.ids("INBOX").len() == 2 && a.clean());
    // A row from before the move means nothing any more.
    assert!(block_on(a.engine.server_message(&r)).is_err());
    assert!(matches!(block_on(a.engine.server_to_inbox(&r)), Err(Error::Invalid(_))));
    assert_eq!(a.server.ids("Trash"), ["<t2@x>"]);
}

#[test]
fn nothing_is_marked_read() {
    let a = App::new(usual_mail());
    for q in ["plan in:trash", "plan in:spam", "plan in:clients", "plan in:archive"] {
        for r in ask(&a, q).rows { assert!(!r.seen && !block_on(a.engine.server_message(&r)).unwrap().seen); }
    }
    let r = row(&a, "plan in:spam");
    block_on(a.engine.server_to_inbox(&r)).unwrap();
    settle(&a);
    assert!(["INBOX", "Trash", "Junk", "Archive", "Clients"].iter().all(|f| a.server.list(f).iter().all(|m| !m.1.contains(&"\\Seen".to_string()))));
    assert!(a.find("Plan to get rich").unwrap().unread);
}

#[test]
fn mail_without_an_id_is_known_by_its_place() {
    let bare = |m: Mail| { let mut v = m.stored(); let raw = v["raw"].as_str().unwrap().replace(&format!("Message-ID: <{}@x>\r\n", m.id), ""); v["raw"] = json!(raw); v };
    let a = App::new(Fixture::start(FULL, json!({ "INBOX": { "messages": [bare(ana("a", "Plan here", 0.1))] }, "": { "separator": "/", "folders": { "Sent": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash", "messages": [bare(ana("b", "Plan binned", 200.0))] } } } }), ""));
    let rows = ask(&a, "plan").rows;
    assert_eq!(rows.iter().map(|r| (r.subject.as_str(), r.here.is_some())).collect::<Vec<_>>(), [("Plan here", true), ("Plan binned", false)]);
    assert!(matches!(block_on(a.engine.server_to_inbox(&rows[0])), Err(Error::Invalid(_))));
    assert_eq!(block_on(a.engine.server_message(&rows[1])).unwrap().subject, "Plan binned");
    a.until("its number", |_| block_on(a.engine.server_to_inbox(&rows[1])).is_ok());
    a.until("it here", |a| a.subjects(View::Inbox) == ["Plan here", "Plan binned"]);
    settle(&a);
    assert!(a.subjects(View::Inbox).len() == 2 && a.server.list("INBOX").len() == 2 && a.server.list("Trash").is_empty());
}

#[test]
fn a_move_whose_answer_got_lost_is_there_once() {
    let a = App::new(usual_mail());
    let r = row(&a, "plan in:spam");
    a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "CUT AFTER" }));
    assert!(matches!(block_on(a.engine.server_to_inbox(&r)), Err(Error::Network(_))));
    settle(&a);
    a.until("it here", |a| a.find("Plan to get rich").is_some());
    assert_eq!((a.server.ids("INBOX").len(), a.server.ids("Junk").len(), a.subjects(View::Inbox).len()), (2, 0, 2));
}

#[test]
fn a_refused_password_is_not_tried_again() {
    let a = App::new(usual_mail());
    a.store.set_account_status(a.account, AccountStatus::SignIn, Some("No")).unwrap();
    a.server.log();
    assert!(matches!(ask(&a, "plan").state, Asking::NotPossible(_)) && !a.server.log().iter().any(|l| l == "CONNECT"));
}

#[test]
fn emptying_the_trash_leaves_what_was_only_found() {
    let a = App::new(usual_mail());
    let t = a.id("Plan of today");
    a.store.act(Action::Trash, &[t]).unwrap();
    a.until("the bin", |a| a.server.ids("Trash").len() == 3 && a.clean());
    assert_eq!(ask(&a, "plan in:trash").rows.len(), 3);
    let (ids, n) = a.store.discarded(View::Trash, None, None).unwrap();
    assert_eq!((ids.len(), n), (1, 1));
    a.store.purge(&ids).unwrap();
    // While it is still there it is not offered.
    assert!(ask(&a, "plan in:trash").rows.iter().all(|r| r.subject != "Plan of today"));
    a.until("the end of it", |a| a.server.ids("Trash") == ["<t1@x>", "<t2@x>"] && a.clean());
}

#[test]
fn a_number_that_means_something_else_now_is_not_used() {
    let a = App::new(server(json!({ "Trash": { "messages": there(&[ana("t1", "First", 200.0), ana("t2", "Second", 201.0)]) } })));
    let r = row(&a, "first in:trash");
    a.server.call(json!({ "op": "shuffle", "path": "Trash" }));
    assert!(block_on(a.engine.server_message(&r)).is_err() && block_on(a.engine.server_to_inbox(&r)).is_err());
    assert_eq!(a.server.ids("Trash"), ["<t1@x>", "<t2@x>"]);
    assert_eq!(block_on(a.engine.server_message(&row(&a, "first in:trash"))).unwrap().subject, "First");
}

#[test]
fn without_move_it_is_copied_and_nothing_is_erased() {
    let a = App::new(with(&["ID", "IDLE", "SPECIAL-USE", "SASL-IR", "AUTH-PLAIN"], json!({ "Trash": { "messages": there(&[ana("t1", "First", 200.0)]) } })));
    block_on(a.engine.server_to_inbox(&row(&a, "first"))).unwrap();
    a.until("the copy", |a| a.subjects(View::Inbox) == ["Plan of today", "First"]);
    settle(&a);
    assert_eq!((a.server.ids("Trash"), a.server.ids("INBOX").len()), (vec!["<t1@x>".to_string()], 2));
    // Two copies on the server, and still one message.
    let r = row(&a, "first");
    assert_eq!((r.place, r.here.unwrap().role), (Role::Inbox, Role::Inbox));
}

#[test]
fn words_stay_words() {
    let a = App::new(server(json!({ "Trash": { "messages": there(&[ana("t1", "发票 von Zoë", 200.0).body("请查收十二月发票"), ana("t2", "He said \"no\" \\ twice", 201.0), ana("t3", "Plain", 202.0)]) } })));
    for (q, n) in [("发票", 1), ("zoë", 1), ("from:lind 十二月", 1), ("\"x\" DELETED", 0), ("a\\", 0), ("\\", 0), ("twice", 1), ("{5}", 0), ("%", 0), ("*", 0), ("\") ALL (\"", 0)] {
        let r = ask(&a, &format!("{q} in:trash"));
        assert!(r.state == Asking::Found && (r.rows.len() == n || !q.chars().any(char::is_alphanumeric)), "{q}: {r:?}");
    }
    // A screen could put anything into a part.
    for w in ["x\r\nC9 DELETE Trash\r\n", "x\0y", "x\" ALL \"", "{3}\r\nabc", "\u{feff}é\r\n* OK"] {
        for f in [What::Word, What::From, What::Subject, What::To, What::With] {
            let q = Query { parts: vec![Part { not: false, what: f(w.into()) }] };
            let s = a.engine.search_server(q, None).unwrap();
            assert!(done(&s)[0].rows.is_empty(), "{w:?}");
        }
    }
    assert_eq!(a.server.ids("Trash").len(), 3);
}

#[test]
fn servers_that_cannot() {
    let a = App::new(server(json!({ "Trash": { "messages": there(&[ana("t1", "Zoë", 200.0), ana("t2", "Plain", 200.0)]) } })));
    let refuse = |command: &str, answer: &str, path: Option<&str>| a.server.call(json!({ "op": "refuse", "command": command, "answer": answer, "path": path }));
    // It knows no UTF-8 and does without it, if it can.
    refuse("UID SEARCH CHARSET", "NO [BADCHARSET (US-ASCII)] No", None);
    a.server.log();
    assert!(matches!(ask(&a, "zoë").state, Asking::NotPossible(_)));
    assert!(a.server.log().iter().filter(|l| l.contains("CHARSET")).count() == 1);
    assert_eq!(found(&a, "plain"), "Plain [Trash]");
    // One folder that cannot be searched is named.
    refuse("UID SEARCH", "NO Not here", Some("Trash"));
    let r = ask(&a, "plan");
    assert_eq!((r.state.clone(), r.missed.clone(), subjects(&r)), (Asking::Found, vec!["Trash".to_string()], "Plan of today [Inbox]".into()));
    refuse("UID SEARCH", "BAD Unknown command", None);
    assert!(matches!(ask(&a, "plan").state, Asking::NotPossible(m) if m.contains("Unknown command")));
}

#[test]
fn a_line_that_breaks_keeps_what_was_found() {
    let a = App::new(usual_mail());
    a.server.call(json!({ "op": "refuse", "command": "EXAMINE \"INBOX\"", "answer": "CUT ALWAYS" }));
    let s = a.engine.search_server(Query::read("plan"), None).unwrap();
    let r = done(&s).remove(0);
    // In words for the person, and what the program said beside it.
    assert!(r.state == Asking::Offline("The mail server is not answering".into()) && r.detail.as_ref().is_some_and(|d| !d.contains("not answering")), "{r:?}");
    assert!(r.rows.iter().any(|r| r.subject == "Plan binned"), "{r:?}");
    a.server.call(json!({ "op": "refuse", "command": null }));
    s.again(a.account);
    assert_eq!((done(&s)[0].state.clone(), done(&s)[0].rows.len()), (Asking::Found, 6));
    assert_eq!(done(&s)[0].detail, None);
}

#[test]
fn a_server_that_hangs_holds_up_nobody_and_can_be_left() {
    let a = App::new(usual_mail());
    let other = usual_mail();
    let b = block_on(a.engine.add_account(Login { email: "work@test.dev".into(), ..login("testpass", other.settings()) })).unwrap().id;
    a.until("the other account", |a| a.store.account(b).unwrap().unwrap().status == AccountStatus::Ok);
    other.call(json!({ "op": "gate", "what": "imap", "mode": "hang" }));
    let s = a.engine.search_server(Query::read("plan in:trash"), None).unwrap();
    let mut updates = s.updates();
    let first = block_on(updates.next()).unwrap();
    assert_eq!(first.iter().map(|a| a.account_id).collect::<Vec<_>>(), [a.account, b]);
    a.until("the one that works", |_| s.asked()[0].state == Asking::Found);
    assert_eq!((s.asked()[0].rows.len(), s.asked()[1].state.clone()), (2, Asking::Searching));
    let lines = other.call(json!({ "op": "tries", "what": "imap" })).as_u64().unwrap();
    // Asked again while it is being asked: that is once.
    s.again(b);
    drop(s);
    let t = Instant::now();
    while block_on(updates.next()).is_some() {}
    assert!(t.elapsed() < Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(other.call(json!({ "op": "tries", "what": "imap" })).as_u64().unwrap(), lines);
    // Only those that were asked for.
    let s = a.engine.search_server(Query::read("plan account:work@test.dev"), Some(vec![a.account])).unwrap();
    assert!(s.asked().is_empty());
}

#[test]
fn a_server_that_takes_too_long_is_given_up() {
    let f = usual_mail();
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let services = Services { pace: ugot_mail::health::Pace { search: Duration::from_millis(400), ..Default::default() }, ..f.services() };
    let engine = Engine::start_with(store.clone(), secrets, Config::default(), services).unwrap();
    block_on(engine.add_account(login("testpass", f.settings()))).unwrap();
    f.call(json!({ "op": "gate", "what": "imap", "mode": "slow" }));
    let s = engine.search_server(Query::read("plan"), None).unwrap();
    assert!(matches!(&done(&s)[0].state, Asking::Offline(m) if m.contains("too long")));
    engine.shutdown();
}

/// Some lines have no other end, as after a change of network. A person waits here, so a new one is made soon, well within the time for all of it.
#[test]
fn a_line_without_another_end_is_given_up_for_a_new_one() {
    let f = usual_mail();
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let pace = ugot_mail::health::Pace { answer: Duration::from_millis(6000), search: Duration::from_millis(9000), ..Default::default() };
    assert!(f64::from(u32::try_from(ugot_mail::health::Pace::default().answer.as_millis()).unwrap()) * (1. + 1. / 12.) < ugot_mail::health::Pace::default().search.as_millis() as f64, "time for a second line");
    let engine = Engine::start_with(store.clone(), secrets, Config::default(), Services { pace, ..f.services() }).unwrap();
    block_on(engine.add_account(login("testpass", f.settings()))).unwrap();
    // The account's own line is there already, and does not take the silent one.
    let (end, tries) = (Instant::now() + Duration::from_secs(10), || f.call(json!({ "op": "tries", "what": "imap" })).as_u64().unwrap());
    let mut n = (tries(), Instant::now());
    while n.1.elapsed() < Duration::from_millis(700) || store.accounts().unwrap()[0].status != AccountStatus::Ok { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(20)); let now = tries(); if now != n.0 { n = (now, Instant::now()) } }
    let state = |deaf: u32| {
        f.call(json!({ "op": "greet", "what": "imap", "deaf": deaf }));
        let (t, s) = (Instant::now(), engine.search_server(Query::read("plan"), None).unwrap());
        (done(&s).remove(0), t.elapsed())
    };
    let (r, took) = state(1);
    assert!(r.state == Asking::Found && r.rows.len() == 6 && took >= Duration::from_millis(450) && took < Duration::from_millis(1900), "{:?} after {took:?}", r.state);
    // Neither of two: that is said before the time for all of it is over.
    let (r, took) = state(2);
    assert!(r.state == Asking::Offline("The mail server is not answering".into()) && took < Duration::from_millis(8500), "{r:?} after {took:?}");
    engine.shutdown();
}

#[test]
fn many_come_in_pages_the_newest_first() {
    let mut old: Vec<Value> = (0..130).map(|i| json!({ "raw": ana("x", "Plan", 100.0 + f64::from(i)).raw().replace("Subject: Plan", &format!("Subject: Plan {i}")).replace("<x@x>", &format!("<x{i}@x>")), "internaldate": date(24.0 * (100.0 + f64::from(i))) })).collect();
    // Deleted in another order than they came in.
    old.sort_by_key(|v| v["raw"].as_str().unwrap().len() * 1000 + v["raw"].as_str().unwrap().bytes().map(usize::from).sum::<usize>() % 997);
    let a = App::new(server(json!({ "Trash": { "messages": old } })));
    let s = a.engine.search_server(Query::read("plan in:trash"), None).unwrap();
    let names = |r: &Asked| r.rows.iter().map(|r| r.subject.clone()).collect::<Vec<_>>();
    let want = |n: usize| (0..n).map(|i| format!("Plan {i}")).collect::<Vec<_>>();
    let r = done(&s).remove(0);
    assert_eq!((names(&r), r.more), (want(PAGE), true));
    s.more(a.account);
    let r = done(&s).remove(0);
    assert_eq!((names(&r), r.more), (want(2 * PAGE), true));
    s.more(a.account);
    let r = done(&s).remove(0);
    assert_eq!((names(&r), r.more), (want(130), false));
}

#[test]
fn gmail_is_asked_in_its_own_words() {
    let plugins = [FULL, &["X-GM-EXT-1", "labels"]].concat();
    let stored = |m: Mail, labels: &[&str]| { let mut v = m.stored(); v["X-GM-LABELS"] = json!(labels); v };
    let new = ana("new", "Plan of today", 0.1);
    let storage = json!({ "INBOX": { "messages": [stored(new, &["\\Inbox"])] }, "": { "separator": "/", "folders": { "Travel": { "messages": [stored(ana("l1", "Plan with a label", 300.0), &["Travel"])] }, "[Gmail]": { "flags": ["\\Noselect"], "folders": {
        "All Mail": { "special-use": "\\All", "messages": [stored(ana("new", "Plan of today", 0.1), &["\\Inbox"]), stored(ana("l1", "Plan with a label", 300.0), &["Travel"]), stored(ana("s1", "Plan I sent", 400.0), &["\\Sent"]), stored(ana("dr", "Plan never sent", 400.0), &["\\Draft"])] },
        "Sent Mail": { "special-use": "\\Sent", "messages": [stored(ana("s1", "Plan I sent", 400.0), &["\\Sent"])] }, "Trash": { "special-use": "\\Trash", "messages": [stored(ana("t1", "Plan binned", 5.0), &[])] },
        "Spam": { "special-use": "\\Junk", "messages": [stored(mail("j1", "Win <win@spam.dev>", "Plan to get rich", 500.0), &[])] } } } } } });
    let a = App::new(Fixture::start(&plugins, storage, ""));
    a.server.log();
    assert_eq!(found(&a, "plan"), "Plan of today [Inbox], Plan binned [Trash], Plan to get rich [Spam], Plan with a label [Archive], Plan I sent [Sent]");
    let log = a.server.log();
    assert!(log.iter().any(|l| l.contains("X-GM-RAW \"\\\"plan\\\"\"")) && !log.iter().any(|l| l.contains("EXAMINE \"Travel\"") || l.contains("EXAMINE \"[Gmail]/Sent Mail\"")), "{log:?}");
    for (q, want) in [("plan in:sent", "Plan I sent [Sent]"), ("plan in:archive", "Plan with a label [Archive]"), ("plan in:travel", "Plan with a label [Travel]"), ("plan in:trash", "Plan binned [Trash]"), ("from:ana -from:win older:350d", "Plan I sent [Sent]"), ("to:jay with:win", "Plan to get rich [Spam]"), ("plan -\"a label\" in:archive", ""), ("plan OR in:trash", "")] { assert_eq!(found(&a, q), want, "{q}") }
    let t = block_on(a.engine.server_to_inbox(&row(&a, "binned"))).unwrap().unwrap();
    settle(&a);
    assert_eq!((a.store.thread(t).unwrap().unwrap().summary.subject.as_str(), a.server.ids("[Gmail]/Trash").len(), a.subjects(View::Inbox).len()), ("Plan binned", 0, 2));
}

#[test]
fn jmap_the_same() {
    let a = App::jmap(Fixture::jmap(&[ana("new", "Plan of today", 0.1)]));
    let add = |m: Mail, to: &str| { a.server.call(json!({ "op": "jmapAdd", "raw": m.raw(), "to": to })); };
    a.server.call(json!({ "op": "jmapBox", "box": { "id": "Pj", "name": "Junk", "role": "junk" } }));
    let mut deleted = invoice();
    (deleted.id, deleted.subject, deleted.hours) = ("d1", "Plan with an invoice", 24.0 * 200.0);
    add(deleted, "Pt");
    add(ana("t2", "Plan 发票 \"quoted\"", 90.0).body("请查收十二月发票"), "Pt");
    add(ana("o1", "Plan of old", 500.0), "Pw");
    add(mail("s1", "Win <win@spam.dev>", "Plan to get rich", 24.0 * 95.0), "Pj");
    a.engine.sync_now();
    assert_eq!(found(&a, "plan in:trash"), "Plan 发票 \"quoted\" [Trash], Plan with an invoice [Trash]");
    for (q, want) in [("plan has:pdf in:trash", "Plan with an invoice [Trash]"), ("十二月", "Plan 发票 \"quoted\" [Trash]"), ("plan older:300d", "Plan of old [Work]"), ("plan in:work", "Plan of old [Work]"), ("from:win", "Plan to get rich [Spam]"), ("plan -from:ana -in:spam", "Plan with an invoice [Trash]"), ("filename:invoice older:100d", "Plan with an invoice [Trash]"), ("to:jay with:win", "Plan to get rich [Spam]"), ("x\") OR (\"", "")] { assert_eq!(found(&a, q), want, "{q}") }
    let r = row(&a, "has:pdf in:trash");
    let m = block_on(a.engine.server_message(&r)).unwrap();
    assert!(m.text.contains("See the invoice") && !block_on(a.engine.server_file(&r, m.attachments[0].part.clone())).unwrap().is_empty());
    assert_eq!(a.there("d1"), ("Trash".to_string(), String::new()));
    let t = block_on(a.engine.server_to_inbox(&r)).unwrap().unwrap();
    assert_eq!(a.there("d1").0, "Inbox");
    a.engine.sync_now();
    std::thread::sleep(Duration::from_millis(600));
    assert!(a.clean() && a.store.thread(t).unwrap().unwrap().messages.len() == 1 && a.subjects(View::Inbox).iter().filter(|s| *s == "Plan with an invoice").count() == 1);
    a.store.act(Action::Trash, &[t]).unwrap();
    a.until("the bin", |a| a.there("d1").0 == "Trash" && a.clean());
    a.server.call(json!({ "op": "jmapSet", "set": { "noSearch": true } }));
    assert!(matches!(ask(&a, "plan").state, Asking::NotPossible(_)));
}

/// One message in Trash and one in Junk, both found by "plan".
fn binned() -> App {
    let a = App::jmap(Fixture::jmap(&[ana("new", "Today", 0.1)]));
    a.server.call(json!({ "op": "jmapBox", "box": { "id": "Pj", "name": "Junk", "role": "junk" } }));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("t1", "Plan binned", 90.0).raw(), "to": "Pt" }));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("s1", "Plan to get rich", 95.0).raw(), "to": "Pj" }));
    a.again();
    a
}
fn set(a: &App, v: Value) { a.server.call(json!({ "op": "jmapSet", "set": v })); }
fn called(a: &App, what: &str) { a.until(what, |a| a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|c| c == what)) }

/// The row says that it is in a bin, but another app has put it into a folder since.
#[test]
fn jmap_filed_since_the_search_stays_filed() {
    for (id, q) in [("t1", "plan in:trash"), ("s1", "plan in:spam")] {
        for patch in [json!({ "mailboxIds": { "Pw": true } }), json!({ "mailboxIds/Pw": true })] {
            let a = binned();
            let r = row(&a, q);
            // Ugot has not heard of it yet.
            set(&a, json!({ "hold": "Email/changes" }));
            a.server.call(json!({ "op": "jmapPatch", "id": format!("<{id}@x>"), "patch": patch }));
            block_on(a.engine.server_to_inbox(&r)).unwrap();
            assert_eq!(a.there(id).0, "Inbox,Work", "{q} {patch}");
            assert_eq!(a.within("Work"), [r.subject.clone()]);
            set(&a, json!({ "hold": null }));
            a.again();
            // Leaving the inbox does not take it out of there either.
            a.store.act(Action::Archive, &[a.id(&r.subject)]).unwrap();
            a.settled("the end");
            assert!(a.there(id).0.contains("Work") && !a.there(id).0.contains("Inbox"), "{:?}", a.there(id));
        }
    }
}
/// The request hangs on the way, and by the time it gets there another app has filed the message, or it is gone.
#[test]
fn jmap_a_late_way_back_takes_nothing_out_of_a_folder() {
    let late = |id: &str, q: &str, change: Value| {
        let a = binned();
        let r = row(&a, q);
        a.server.call(json!({ "op": "jmap" }));
        set(&a, json!({ "hold": "Email/set" }));
        let done = std::thread::scope(|s| {
            let t = s.spawn(|| block_on(a.engine.server_to_inbox(&r)));
            called(&a, "Email/set");
            a.server.call(change);
            set(&a, json!({ "hold": null }));
            t.join().unwrap()
        });
        a.again();
        (done, a.there(id).0, a)
    };
    for (id, q) in [("t1", "plan in:trash"), ("s1", "plan in:spam")] {
        // Into a folder as well, or out of the bin altogether. The sync may bring it here before the second try, and then the person is only told so.
        for patch in [json!({ "mailboxIds/Pw": true }), json!({ "mailboxIds": { "Pw": true } })] {
            let still = patch.get("mailboxIds").is_none() && id == "t1";
            let (done, there, a) = late(id, q, json!({ "op": "jmapPatch", "id": format!("<{id}@x>"), "patch": patch }));
            assert!(match &done { Ok(_) => there == "Inbox,Work", Err(Error::Invalid(_)) => !still && there.contains("Work") && !there.contains("Inbox"), _ => false }, "{q} {done:?} {there}");
            assert_eq!(a.within("Work").len(), 1);
        }
        let (done, ..) = late(id, q, json!({ "op": "jmapDestroy", "id": format!("<{id}@x>") }));
        assert!(matches!(&done, Err(Error::Server(m)) if m.contains("no longer has")), "{done:?}");
    }
}
#[test]
fn jmap_a_mailbox_that_never_rests_is_left_alone() {
    let a = binned();
    let r = row(&a, "plan in:trash");
    set(&a, json!({ "busy": true }));
    assert!(matches!(block_on(a.engine.server_to_inbox(&r)), Err(Error::Server(m)) if m.contains("changing too fast")));
    assert_eq!(a.there("t1").0, "Trash");
    set(&a, json!({ "busy": false }));
    block_on(a.engine.server_to_inbox(&r)).unwrap();
    assert_eq!(a.there("t1").0, "Inbox");
}
/// Brought back, thrown away and deleted for good: that one goes, wherever Ugot looks for it first, and nothing else does.
#[test]
fn what_came_back_can_be_deleted_for_good() {
    let two = || json!({ "Trash": { "messages": there(&[ana("t1", "First", 200.0), ana("t2", "Second", 201.0)]) } });
    for (what, plugins) in [("MOVE", FULL.to_vec()), ("no MOVE", vec!["ID", "IDLE", "SPECIAL-USE", "UIDPLUS", "SASL-IR", "AUTH-PLAIN"]), ("no numbers", FULL.iter().copied().filter(|p| *p != "UIDPLUS").collect())] {
        for down in [false, true] {
            let a = App::new(with(&plugins, two()));
            let mut events = a.store.subscribe();
            let t = block_on(a.engine.server_to_inbox(&row(&a, "first"))).unwrap().unwrap();
            if down { a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" })); }
            a.store.act(Action::Trash, &[t]).unwrap();
            if !down { a.settled("the bin"); }
            assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
            if down { a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" })); a.engine.sync_now(); }
            a.settled("the end");
            a.again();
            // Without MOVE the original has stayed in the bin all the time, and that one nobody chose. Without numbers for copies the server cannot delete a single one.
            assert_eq!((a.server.ids("Trash"), a.server.ids("INBOX")), (if what == "MOVE" { vec!["<t2@x>".to_string()] } else { vec!["<t1@x>".into(), "<t2@x>".into()] }, vec!["<new@x>".to_string()]), "{what}, line down {down}");
            assert_eq!(refusals(|| events.try_recv().ok()).len(), (what == "no numbers") as usize, "{what}, line down {down}");
        }
    }
}
/// A server says "done" about a number that is no longer there.
#[test]
fn a_move_that_moved_nothing_is_no_success() {
    let bare = |m: Mail| { let mut v = m.stored(); let raw = v["raw"].as_str().unwrap().replace(&format!("Message-ID: <{}@x>\r\n", m.id), ""); v["raw"] = json!(raw); v };
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "UIDPLUS").collect();
    let a = App::new(with(&plugins, json!({ "Trash": { "messages": [ana("t1", "First", 200.0).stored(), bare(ana("t2", "Second", 201.0))] } })));
    for q in ["first in:trash", "second in:trash"] {
        let r = row(&a, q);
        a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "OK Done" }));
        assert!(matches!(block_on(a.engine.server_to_inbox(&r)), Err(Error::Server(m)) if m.contains("did not move")), "{q}");
        a.server.call(json!({ "op": "refuse" }));
        block_on(a.engine.server_to_inbox(&r)).unwrap();
    }
    a.until("both here", |a| a.subjects(View::Inbox).len() == 3);
    assert!(a.server.list("Trash").is_empty());
}

#[test]
fn pop_has_nothing_to_ask() {
    let a = App::pop(Fixture::pop(&usual()));
    assert!(matches!(ask(&a, "lunch").state, Asking::NotPossible(m) if m.contains("POP")));
}

/// Somebody who knows the Message-ID of a mail sends another one with it. Each is found, read and brought back as itself, whichever of them is here.
#[test]
fn two_mails_with_one_id_are_told_apart() {
    let (ana, eve) = (|| with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"), || with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666"));
    for jmap in [false, true] {
        // The real one is here and the other only in the bin, the other way round, and both only in the bin.
        for (here_first, bin) in [(Some(ana()), vec![eve()]), (Some(eve()), vec![ana()]), (None, vec![ana(), eve()]), (None, vec![eve(), ana()])] {
            let a = if jmap { App::jmap(Fixture::jmap(&[ana_new()])) } else { App::new(server(json!({}))) };
            let put = |raw: &str, bin: bool| { a.server.call(if jmap { json!({ "op": "jmapAdd", "raw": raw, "to": if bin { "Pt" } else { "Pi" } }) } else { json!({ "op": "append", "path": if bin { "Trash" } else { "INBOX" }, "raw": raw }) }); };
            if let Some(raw) = &here_first { put(raw, false); a.again(); }
            for raw in &bin { put(raw, true); }
            let rows = ask(&a, "invoice").rows;
            assert_eq!(rows.len(), 2, "{rows:?}");
            let what = |from: &str| if from == "ana@people.dev" { ("Please pay", "account 1") } else { ("Pay here now", "account 666") };
            for r in &rows {
                let from = r.from.email.as_str();
                assert_eq!(r.here.is_some(), r.place == Role::Inbox, "{jmap} {from}");
                if let Some(h) = r.here { assert_eq!(a.store.message(h.message).unwrap().unwrap().from.email, from); continue }
                let m = block_on(a.engine.server_message(r)).unwrap();
                let file = block_on(a.engine.server_file(r, m.attachments[0].part.clone())).unwrap();
                assert_eq!((m.text.trim(), String::from_utf8(file).unwrap().trim()), what(from));
                let t = block_on(a.engine.server_to_inbox(r)).unwrap().expect("its conversation");
                assert!(a.messages(t).iter().any(|m| m.from.email == from && m.role == Role::Inbox), "{jmap} {from}");
            }
            let want = [trio("ana@people.dev", "Please pay", "account 1"), trio("eve@evil.dev", "Pay here now", "account 666")];
            let both = |when: &str| {
                let mut got = a.with_files(); got.sort();
                assert_eq!(got, want, "jmap {jmap}, {when}");
                let mut found: Vec<String> = a.store.find(&Look { query: Query::read("in:inbox pay"), limit: 50, ..Look::default() }).unwrap().all().map(|h| h.thread.subject.clone()).collect();
                found.dedup();
                assert_eq!(found, ["Invoice"]);
                for (q, n) in [("\"please pay\"", 1), ("\"pay here now\"", 1), ("from:eve", 1), ("from:ana subject:invoice", 1)] { assert_eq!(here(&a, q).len(), n, "{q}"); }
                assert!(ask(&a, "invoice").rows.iter().all(|r| r.here.is_some_and(|h| a.store.message(h.message).unwrap().unwrap().from.email == r.from.email)), "{when}");
            };
            both("brought back");
            a.again();
            a.again();
            both("after a sync");
            assert!(a.clean());
        }
    }
}
fn ana_new() -> Mail { ana("new", "Plan of today", 0.1) }

/// The same by the ordinary way of JMAP, without a search.
#[test]
fn jmap_another_mail_with_a_known_id_is_seen_and_takes_nothing() {
    let a = App::jmap(Fixture::jmap(&[ana_new()]));
    for raw in [with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"), with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666")] { a.server.call(json!({ "op": "jmapAdd", "raw": raw })); a.again(); }
    let mut got = a.with_files(); got.sort();
    assert_eq!(got, [trio("ana@people.dev", "Please pay", "account 1"), trio("eve@evil.dev", "Pay here now", "account 666")]);
}

/// One of two with the same id is deleted for good, and at once the other is brought back from the bin of the server. The first does not come back with it, also not
/// when the conversation is filed or labelled then, and when both look the same but for the day.
#[test]
fn bringing_one_back_brings_back_nothing_deleted_for_good() {
    let first = || with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1");
    for jmap in [false, true] {
        for other in [with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666"), first().replace("Subject: Invoice", "X-Sent: again\r\nSubject: Invoice").replacen("Date: ", "Date: Mon, 5 Jan 2026 12:00:00 +0000\r\nX-Date: ", 1)] {
            let a = if jmap { App::jmap(Fixture::jmap(&[ana_new()])) } else { App::new(server(json!({}))) };
            let put = |raw: &str, bin: bool| { a.server.call(if jmap { json!({ "op": "jmapAdd", "raw": raw, "to": if bin { "Pt" } else { "Pi" } }) } else { json!({ "op": "append", "path": if bin { "Trash" } else { "INBOX" }, "raw": raw }) }); };
            put(&first(), false);
            a.again();
            put(&other, true);
            let row = ask(&a, "invoice").rows.into_iter().find(|r| r.here.is_none()).expect("the other one");
            let gone = a.messages(a.id("Invoice"))[0].id;
            a.store.trash_messages(&[gone]).unwrap();
            assert_eq!(a.store.purge(&[gone]).unwrap(), 1);
            let t = block_on(a.engine.server_to_inbox(&row)).unwrap().expect("its conversation");
            let role = || a.store.message(gone).unwrap().map(|m| m.role);
            assert!(matches!(role(), None | Some(Role::Gone)), "jmap {jmap}: {:?}", role());
            for act in [Action::Archive, Action::MoveToInbox, Action::Star] { a.store.act(act, &[t]).unwrap(); assert!(matches!(role(), None | Some(Role::Gone)), "jmap {jmap}, {act:?}: {:?}", role()); }
            a.until("the end", |a| a.clean() && a.store.message(gone).unwrap().is_none());
            a.again();
            let left: Vec<_> = a.messages(t).into_iter().map(|m| (m.from.email, m.role)).collect();
            assert_eq!(left, [(row.from.email.clone(), Role::Inbox)], "jmap {jmap}");
            assert_eq!(ask(&a, "invoice in:anywhere").rows.len(), 1, "jmap {jmap}: on the server");
        }
    }
}
