//! What must hold when the line drops while mail is moved, and other apps move it as well.
use super::*;

fn plain(with_move: bool, inbox: &[(String, i64)]) -> App {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| with_move || *p != "MOVE").collect();
    custom(json!({ "plugins": plugins }), inbox)
}
fn custom(mut o: Value, inbox: &[(String, i64)]) -> App {
    o["storage"] = with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Work": {} }));
    o["storage"]["INBOX"]["messages"] = json!(inbox.iter().map(|(raw, at)| json!({ "raw": raw, "internaldate": mail_parser::DateTime::from_timestamp(at / 1000).to_rfc822() })).collect::<Vec<_>>());
    let a = App::new(Fixture::with(o));
    a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
    a
}
fn hour() -> i64 { now_ms() - 3_600_000 }
impl App {
    fn count(&self, p: &str) -> usize { self.server.call(json!({ "op": "raws", "path": p })).as_array().unwrap().len() }
    fn places(&self) -> Vec<(&'static str, usize)> { ["INBOX", "Archive", "Trash", "Junk", "Work"].into_iter().map(|p| (p, self.count(p))).filter(|x| x.1 > 0).collect() }
    fn trouble(&self) { self.until("the dropped line", |a| a.store.health(a.account).receiving.trouble.is_some()); }
    fn up(&self) { self.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" })); self.engine.sync_now(); }
    fn purge_bin(&self) -> usize { self.store.purge(&self.store.discarded(View::Trash, None, None).unwrap().0).unwrap() }
    fn shown(&self) -> String { [View::Inbox, View::Archive, View::Trash, View::Spam].into_iter().map(|v| format!("{v:?}: {:?}; ", self.subjects(v))).collect::<String>() + &format!("Work: {:?}", self.within("Work")) }
}

/// 1. Archived here while the line drops, so the server never copied it. On the phone the person archives it. Here it is then thrown away and deleted.
/// Before: "it is in Archive and stays there".
#[test]
fn r1_saved_by_another_app_in_the_target() {
    let a = plain(false, &[(ana("p1", "Lunch", 1.0).raw(), hour())]);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT DOWN" }));
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    a.trouble();
    a.server.call(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": "Archive" }));
    let t = a.view(View::Archive)[0].id;
    a.store.act(Action::Trash, &[t]).unwrap();
    assert_eq!(a.purge_bin(), 1);
    a.up();
    a.until("the end", |a| a.clean());
    a.again();
    let told = refusals(|| events.try_recv().ok());
    assert!(a.places().iter().map(|x| x.1).sum::<usize>() == 1, "gone: {:?}, told {told:?}, log {:#?}", a.places(), a.server.log());
}
/// 2a. Moved to Work here, the server never did it; another app copies it to Work. Taken back here. The copy of the other app has to stay.
#[test]
fn r2a_copy_of_another_app_and_undo() {
    let a = plain(false, &[(ana("p1", "Lunch", 1.0).raw(), hour())]);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT DOWN" }));
    let undo = a.store.act(Action::Move(a.own("Work")), &[a.id("Lunch")]).unwrap();
    a.trouble();
    a.server.call(json!({ "op": "copy", "path": "INBOX", "id": "<p1@x>", "to": "Work" }));
    a.store.undo(&undo).unwrap();
    a.up();
    a.until("the end", |a| a.clean());
    a.again();
    assert_eq!(a.places(), [("INBOX", 1), ("Work", 1)], "told {:?}, log {:#?}", refusals(|| events.try_recv().ok()), a.server.log());
}
/// 2b. Two exact twins that came in the same second. One is chosen, its copy never made; another app moves the other to the bin. One must stay.
#[test]
fn r2b_twins_of_the_same_second() {
    let (raw, at) = (ana("p1", "Lunch", 1.0).raw(), hour());
    let a = plain(false, &[(raw.clone(), at), (raw, at)]);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT DOWN" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.trouble();
    let mine = a.store.dirty(a.account).unwrap()[0].uid.unwrap();
    a.server.call(json!({ "op": "moveUid", "path": "INBOX", "uid": if mine == 1 { 2 } else { 1 }, "to": "Trash" }));
    assert_eq!(a.purge_bin(), 1);
    a.up();
    a.until("the end", |a| a.clean());
    a.again();
    assert_eq!(a.places().iter().map(|x| x.1).sum::<usize>(), 1, "left {:?}, told {:?}, log {:#?}", a.places(), refusals(|| events.try_recv().ok()), a.server.log());
}
/// 3. The line drops after the original was marked as deleted. The copy got a new arrival time. The person is told that it stays, so the mark has to go.
#[test]
fn r3_no_deleted_mark_is_left() {
    let mut wrong = vec![];
    for back in [false, true] {
        let a = plain(false, &[(ana("p1", "Lunch", 1.0).raw(), hour())]);
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID STORE .*Deleted", "answer": "CUT AFTER DOWN" }));
        let undo = a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.trouble();
        a.server.call(json!({ "op": "redate", "path": "Trash" }));
        if back { a.store.undo(&undo).unwrap(); }
        a.up();
        a.until("the end", |a| a.clean());
        a.again();
        let (left, shown) = (a.server.list("INBOX"), a.shown());
        let told = refusals(|| events.try_recv().ok());
        a.server.call(json!({ "op": "expunge", "path": "INBOX" }));
        a.again();
        let line = format!("taken back {back}: INBOX {left:?}, shown {shown}, told {told:?}; after another app's EXPUNGE: {:?}, shown {}", a.places(), a.shown());
        eprintln!("{line}");
        if left.iter().any(|m| m.1.iter().any(|f| f == "\\Deleted")) { wrong.push(line); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// 4. Two without an id, from one second, that differ only in the attachment. Both are thrown away and the answer gets lost. One is deleted for good, the other restored.
#[test]
fn r4_two_without_an_id() {
    let at = hour();
    let one = |n: &str| (format!("From: Scan <scan@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: Scan\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nScan\r\n--B\r\nContent-Type: application/pdf; name=\"{n}.pdf\"\r\nContent-Disposition: attachment; filename=\"{n}.pdf\"\r\n\r\nPDF {n}\r\n--B--\r\n", mail_parser::DateTime::from_timestamp(at / 1000).to_rfc822()), at);
    let mut wrong = vec![];
    for (del, keep) in [("first", "second"), ("second", "first")] {
        let a = plain(false, &[one("first"), one("second")]);
        let mut events = a.store.subscribe();
        let threads: Vec<i64> = a.view(View::Inbox).iter().map(|t| t.id).collect();
        assert_eq!(threads.len(), 2);
        let of = |n: &str| *threads.iter().find(|t| a.messages(**t)[0].attachments[0].filename.starts_with(n)).unwrap();
        a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT AFTER DOWN" }));
        a.store.act(Action::Trash, &threads).unwrap();
        a.trouble();
        a.up();
        a.until("the bin", |a| a.clean());
        let after = a.places();
        a.store.purge(&a.store.discarded(View::Trash, None, Some(&[of(del)])).unwrap().0).unwrap();
        a.until("it is gone", |a| a.clean());
        let left: Vec<String> = ["INBOX", "Trash"].iter().flat_map(|p| { let r = a.server.call(json!({ "op": "raws", "path": p })).to_string(); ["first", "second"].into_iter().filter(move |n| r.contains(&format!("PDF {n}"))).map(move |n| format!("{n} in {p}")) }).collect();
        let line = format!("deleted {del}: after the move {after:?}, then left {left:?}, told {:?}", refusals(|| events.try_recv().ok()));
        eprintln!("{line}");
        // Which copy is whose nobody can tell, so one may be left if the person was told to look.
        if left.iter().any(|l| l.starts_with(del)) && !line.contains("Please look in “Trash”") || !left.iter().any(|l| l.starts_with(keep)) { wrong.push(line); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// 5. The server gives no COPYUID and refuses to search by header. Three moves in one round. Each is copied once, not again and again, and the person is told where to look.
#[test]
fn r5_an_error_between_moves() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let at = hour();
    let a = custom(json!({ "plugins": plugins, "nocopyuid": true }), &[(ana("p1", "One", 1.0).raw(), at), (ana("p2", "Two", 2.0).raw(), at - 5000), (ana("p3", "Three", 3.0).raw(), at - 9000)]);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.act(Action::Archive, &[a.id("One")]).unwrap();
    a.store.act(Action::Spam, &[a.id("Two")]).unwrap();
    a.store.act(Action::Trash, &[a.id("Three")]).unwrap();
    a.server.call(json!({ "op": "refuse", "command": "UID SEARCH HEADER", "answer": "NO Not today" }));
    a.up();
    let end = Instant::now() + Duration::from_secs(25);
    while !a.clean() && Instant::now() < end { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(300)); }
    let copies = a.server.log().iter().filter(|l| l.contains("UID COPY")).count();
    let told = refusals(|| events.try_recv().ok());
    let line = format!("clean {}, {:?}, {copies} copies made, told {told:?}, shown {}", a.clean(), a.places(), a.shown());
    eprintln!("{line}");
    assert!(a.clean() && a.places() == [("INBOX", 3), ("Archive", 1), ("Trash", 1), ("Junk", 1)] && told.len() == 3 && told.iter().all(|t| t.contains("Please look in")), "{line}");
}
/// 6. The line drops whenever the copy is read. The account has to go on working all the same.
#[test]
fn r6_the_account_is_not_stuck() {
    let a = plain(false, &[(ana("p1", "Lunch", 1.0).raw(), hour())]);
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT AFTER DOWN" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.trouble();
    a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID FETCH .*BODY.PEEK\\[\\]", "answer": "CUT ALWAYS" }));
    a.up();
    a.server.append(&ana("p2", "News", 0.0));
    let end = Instant::now() + Duration::from_secs(25);
    while a.find("News").is_none() && Instant::now() < end { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(300)); }
    let log = a.server.log();
    assert!(a.find("News").is_some(), "no new mail after 25 s; {} connections, {} reads of the copy; {:?}", log.iter().filter(|l| *l == "CONNECT").count(), log.iter().filter(|l| l.contains("BODY.PEEK[]")).count(), a.store.health(a.account).receiving.trouble);
}
/// 7. JMAP: four archived, three went, the line drops at the fourth. On the phone one of the three is put into Work as well. Here it is only marked as read.
#[test]
fn r7_jmap_a_note_of_one_move_for_another_change() {
    let mut wrong = vec![];
    for (act, view, patch, want) in [(Action::Archive, View::Archive, json!({ "mailboxIds/Pw": true }), "Work"), (Action::Trash, View::Trash, json!({ "mailboxIds": { "Pi": true } }), "Inbox")] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "One", 1.0), ana("p2", "Two", 2.0), ana("p3", "Three", 3.0), ana("p4", "Four", 4.0)]));
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        let all: Vec<i64> = a.view(View::Inbox).iter().map(|t| t.id).collect();
        a.store.act(act, &all).unwrap();
        a.server.call(json!({ "op": "jmapSet", "set": { "loseAt": 2 } }));
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.engine.sync_now();
        // The fixture waits with the second answer until the line is down.
        a.until("the first three", |a| a.store.dirty(a.account).unwrap().len() == 1);
        let sent = std::cell::Cell::new(0);
        a.until("the fourth on its way", |a| { sent.set(sent.get() + a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().filter(|c| *c == "Email/set").count()); sent.get() == 2 });
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        let waits = a.store.dirty(a.account).unwrap()[0].id;
        let t = a.view(view).into_iter().find(|t| a.messages(t.id)[0].id != waits).unwrap();
        let id = a.messages(t.id)[0].message_id.clone();
        a.server.call(json!({ "op": "jmapPatch", "id": id, "patch": patch }));
        a.store.act(Action::MarkRead, &[t.id]).unwrap();
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.engine.sync_now();
        a.until("the end", |a| a.clean());
        a.again();
        let now = a.there(id.trim_matches(['<', '>']).trim_end_matches("@x"));
        let line = format!("{act:?}: now in {now:?}, told {:?}", refusals(|| events.try_recv().ok()));
        eprintln!("{line}");
        if !now.0.contains(want) { wrong.push(line); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// 8. Without an id, moved with MOVE, the answer lost, and taken back.
#[test]
fn r8_move_without_an_id_taken_back() {
    let raw = ana("p1", "Lunch", 1.0).raw().replace("Message-ID: <p1@x>\r\n", "");
    let a = plain(true, &[(raw, hour())]);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID MOVE", "answer": "CUT AFTER DOWN" }));
    let undo = a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.trouble();
    a.store.undo(&undo).unwrap();
    a.up();
    a.until("the end", |a| a.clean());
    a.again(); a.again();
    let told = refusals(|| events.try_recv().ok());
    assert!(a.places() == [("INBOX", 1)] || !told.is_empty(), "{:?}, shown {}, told {told:?}", a.places(), a.shown());
}
/// 9. Moved with MOVE, the answer lost. In the inbox is another copy of it, with a line from a mailing list, which nobody chose. With and without UIDPLUS.
#[test]
fn r9_another_with_the_same_id_does_not_follow() {
    let mut wrong = vec![];
    for plus in [true, false] {
        let at = hour();
        let plugins: Vec<&str> = FULL.iter().copied().filter(|p| plus || *p != "UIDPLUS").collect();
        let a = custom(json!({ "plugins": plugins }), &[(ana("p1", "Lunch", 1.0).body("one").raw(), at), (ana("p1", "Lunch", 1.0).body("one\r\n--\r\nTo leave this list").raw(), at - 9000)]);
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID MOVE", "answer": "CUT AFTER" }));
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        let line = format!("UIDPLUS {plus}: {:?}, told {:?}", a.places(), refusals(|| events.try_recv().ok()));
        eprintln!("{line}");
        if a.count("INBOX") != 1 { wrong.push(line); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// 10. JMAP: the server cannot carry out a move for a while. How long does the note get?
#[test]
fn r10_the_note_does_not_grow() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.server.call(json!({ "op": "jmapSet", "set": { "broken": true } }));
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    let mut all = vec![];
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(500)); let v: Option<Value> = a.store.setting(&format!("copying:{}", a.account)).unwrap(); all.push(v.map_or(0, |v| v["all"].as_array().unwrap().len())); }
    assert!(all.iter().all(|n| *n <= 1), "entries for one message: {all:?}");
}
/// 11. A damaged note, and one with places that do not exist, stop nothing.
#[test]
fn r11_damaged_and_foreign_notes() {
    for note in [json!("rubbish"), json!({ "from": 999, "to": 998, "validity": 1, "next": 1, "all": [[1, 1]] }), json!({ "from": 1 }), json!({ "from": 999, "to": 998, "next": 1, "validity": 1, "tries": 0, "all": [[1, 1, 7]] })] {
        let a = plain(false, &[(ana("p1", "Lunch", 1.0).raw(), hour())]);
        a.store.set_setting(&format!("copying:{}", a.account), &note).unwrap();
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.until("the bin", |a| a.clean());
        assert_eq!(a.places(), [("Trash", 1)], "{note}");
    }
}
/// 12. The bin was numbered anew, or the folder renamed, between the sessions. Nothing gets lost, and it goes or the person is told.
#[test]
fn r12_the_target_changed_between_the_sessions() {
    let mut wrong = vec![];
    for (op, cut) in [("renumber", "UID COPY"), ("shuffle", "UID COPY"), ("renumber", "UID EXPUNGE"), ("rename", "UID COPY"), ("rename", "UID EXPUNGE"), ("from", "UID COPY"), ("redate", "UID COPY"), ("redate", "UID EXPUNGE")] {
        for purge in [false, true] {
            let a = plain(false, &[(ana("p0", "Other", 3.0).raw(), hour() - 7000), (ana("p1", "Lunch", 1.0).raw(), hour())]);
            let mut events = a.store.subscribe();
            let to = if op == "rename" { "Work" } else { "Trash" };
            a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": cut, "answer": "CUT AFTER DOWN" }));
            a.store.act(if to == "Work" { Action::Move(a.own("Work")) } else { Action::Trash }, &[a.id("Lunch")]).unwrap();
            a.trouble();
            a.server.call(match op { "rename" => json!({ "op": "rename", "path": "Work", "to": "Work2" }), "from" => json!({ "op": "shuffle", "path": "INBOX" }), _ => json!({ "op": op, "path": to }) });
            if purge { if to == "Work" { let t = a.store.search("subject:Lunch", None, 5).unwrap()[0].id; a.store.act(Action::Trash, &[t]).unwrap(); } assert_eq!(a.purge_bin(), 1); }
            a.up();
            a.until("the end", |a| a.clean());
            a.again();
            let n: usize = ["INBOX", "Trash", "Archive", "Work", "Work2"].iter().map(|p| a.server.call(json!({ "op": "raws", "path": p })).as_array().map_or(0, |v| v.iter().filter(|r| r.as_str().unwrap().contains("<p1@x>")).count())).sum();
            let other = a.server.ids("INBOX").iter().filter(|i| *i == "<p0@x>").count();
            let told = refusals(|| events.try_recv().ok());
            let line = format!("{op} after {cut}, purge {purge}: {n} left, told {told:?}, shown {}", a.shown());
            eprintln!("{line}");
            if other != 1 || !purge && n == 0 || n > usize::from(!purge) && told.is_empty() { wrong.push(line); }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// 13. JMAP: thrown away, but the line drops before the server does it. Then deleted for good. Nobody else touched it, so it can go.
#[test]
fn r13_jmap_a_move_that_never_arrived() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.server.call(json!({ "op": "jmapSet", "set": { "loseAt": 1 } }));
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the question", |a| { let c = a.server.call(json!({ "op": "jmap" })); c["calls"].as_array().unwrap().iter().any(|m| m == "Email/set") });
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.purge_bin();
    std::thread::sleep(Duration::from_millis(900));
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the end", |a| a.clean());
    a.again();
    let told = refusals(|| events.try_recv().ok());
    assert!(a.there("p1").0.is_empty(), "still in {:?}, told {told:?}", a.there("p1"));
}
