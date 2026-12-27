//! Review of bd8068d, second round. Compiles against 0.1.4 as well.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

fn boxes(with_move: bool, inbox: &[(String, i64)]) -> App {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| with_move || *p != "MOVE").collect();
    let mut o = json!({ "plugins": plugins, "storage": with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Work": {} })) });
    o["storage"]["INBOX"]["messages"] = json!(inbox.iter().map(|(raw, at)| json!({ "raw": raw, "internaldate": mail_parser::DateTime::from_timestamp(at / 1000).to_rfc822() })).collect::<Vec<_>>());
    let a = App::new(Fixture::with(o));
    a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
    a
}
const ALL: [&str; 5] = ["INBOX", "Archive", "Trash", "Junk", "Work"];
impl App {
    fn holds(&self, id: &str) -> String { ALL.iter().filter_map(|p| { let n = self.server.call(json!({ "op": "raws", "path": p })).as_array().unwrap().iter().filter(|r| r.as_str().unwrap().contains(&format!("<{id}@x>"))).count(); (n > 0).then(|| format!("{p}={n}")) }).collect::<Vec<_>>().join(" ") }
    fn seen_in(&self) -> String { let mut v: Vec<String> = [View::Inbox, View::Archive, View::Trash, View::Spam].into_iter().filter(|v| self.subjects(*v).iter().any(|s| s == "Lunch")).map(|v| format!("{v:?}")).collect(); if self.within("Work").iter().any(|s| s == "Lunch") { v.push("Work".into()); } v.join("+") }
    fn wait(&self, secs: u64, f: impl Fn(&Self) -> bool) -> bool { let end = Instant::now() + Duration::from_secs(secs); while !f(self) { if Instant::now() > end { return false; } std::thread::sleep(Duration::from_millis(30)); } true }
    fn op(&self, v: Value) -> Value { self.server.call(v) }
    fn drop_at(&self, path: &str, command: &str, answer: &str, act: impl FnOnce()) -> bool {
        let before = self.op(json!({ "op": "cuts" }));
        self.op(json!({ "op": "refuse", "path": path, "command": command, "answer": answer }));
        act();
        self.wait(8, |a| a.op(json!({ "op": "cuts" })) != before)
    }
    fn on(&self, what: &str) { self.op(json!({ "op": "refuse" })); self.op(json!({ "op": "gate", "what": what, "mode": "ok" })); self.engine.sync_now(); }
}
fn short(told: Vec<String>) -> String { told.iter().map(|t| t.rsplit(": ").next().unwrap().trim_start_matches("Please ").to_string() + if t.contains("not certain") { " [look]" } else { "" }).collect::<Vec<_>>().join(" | ") }
fn many<T: Sync>(jobs: &[T], n: usize, f: impl Fn(&T) -> String + Sync) -> Vec<String> {
    let (next, out) = (AtomicUsize::new(0), Mutex::new(vec![]));
    std::thread::scope(|s| for _ in 0..n { s.spawn(|| while let Some(j) = jobs.get(next.fetch_add(1, SeqCst)) { let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(j))).unwrap_or_else(|_| "PANIC".into()); out.lock().unwrap().push(r); }); });
    let mut v = out.into_inner().unwrap(); v.sort(); v
}

/// Every way the line can drop in a move x what the person does then x what another app does then. Printed, to compare two versions.
#[test]
fn t1_matrix_imap() {
    let faults = [(true, "UID MOVE", "CUT DOWN"), (true, "UID MOVE", "CUT AFTER DOWN"), (false, "UID COPY", "CUT DOWN"), (false, "UID COPY", "CUT AFTER DOWN"), (false, "UID STORE .*Deleted", "CUT AFTER DOWN"), (false, "UID EXPUNGE", "CUT DOWN"), (false, "UID EXPUNGE", "CUT AFTER DOWN")];
    let mut jobs = vec![];
    for f in faults { for to in ["Archive", "Trash", "Work"] { for then in ["-", "undo", "purge", "spam"] { for other in ["-", "orig>Archive", "orig>Work", "orig+Trash", "copy>INBOX", "orig gone"] { jobs.push((f, to, then, other)); } } } }
    let r = many(&jobs, 5, |((mv, cmd, ans), to, then, other)| {
        let a = boxes(*mv, &[(ana("p1", "Lunch", 1.0).raw(), now_ms() - 3_600_000), (ana("p0", "Other", 3.0).raw(), now_ms() - 7_600_000)]);
        let mut events = a.store.subscribe();
        let t = a.id("Lunch");
        let mut undo = None;
        let action = match *to { "Archive" => Action::Archive, "Trash" => Action::Trash, _ => Action::Move(a.own("Work")) };
        let cut = a.drop_at("INBOX", cmd, ans, || undo = Some(a.store.act(action, &[t]).unwrap()));
        let half = a.holds("p1");
        let has = |p: &str| half.contains(p);
        let did = match *other {
            "orig>Archive" if has("INBOX") => { a.op(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": "Archive" })); true }
            "orig>Work" if has("INBOX") => { a.op(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": "Work" })); true }
            "orig+Trash" if has("INBOX") => { a.op(json!({ "op": "copy", "path": "INBOX", "id": "<p1@x>", "to": "Trash" })); true }
            "copy>INBOX" if has(to) => { a.op(json!({ "op": "move", "path": to, "id": "<p1@x>", "to": "INBOX" })); true }
            "orig gone" if has("INBOX") => { a.op(json!({ "op": "delete", "path": "INBOX", "id": "<p1@x>" })); true }
            _ => false,
        };
        if *other != "-" && !did { return String::new(); }
        match *then { "undo" => a.store.undo(&undo.unwrap()).unwrap(), "spam" => { a.store.act(Action::Spam, &[t]).unwrap(); } "purge" => { if *to != "Trash" { a.store.act(Action::Trash, &[t]).unwrap(); } a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(); } _ => {} }
        a.on("imap");
        let ended = a.wait(12, |a| a.clean());
        a.again(); a.again();
        format!("MOVE {mv} {ans} {cmd} | to {to} | then {then} | other {other} || half [{half}] end [{}] shown [{}] told [{}]{}{}{}", a.holds("p1"), a.seen_in(), short(refusals(|| events.try_recv().ok())), if a.server.ids("INBOX").contains(&"<p0@x>".into()) { "" } else { " OTHER LOST" }, if ended { "" } else { " NOT ENDED" }, if cut { "" } else { " NO CUT" })
    });
    for l in r.iter().filter(|l| !l.is_empty()) { println!("M1 {l}"); }
}
#[test]
fn t2_matrix_jmap() {
    let mut jobs = vec![];
    for done in [true, false] { for to in ["Archive", "Trash"] { for then in ["-", "undo", "purge", "work", "trash"] { for other in ["-", ">Archive", ">Pw", "+Pw", ">Pi", ">Pt", "seen", "gone"] { if then != "trash" || to == "Archive" { jobs.push((done, to, then, other)); } } } } }
    let r = many(&jobs, 5, |(done, to, then, other)| {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
        let gate = |m: &str| { a.op(json!({ "op": "gate", "what": "jmap", "mode": m })); };
        let t = a.id("Lunch");
        gate("down");
        let undo = a.store.act(if *to == "Archive" { Action::Archive } else { Action::Trash }, &[t]).unwrap();
        a.op(json!({ "op": "jmapSet", "set": if *done { json!({ "lose": true }) } else { json!({ "loseAt": 1 }) } }));
        a.op(json!({ "op": "jmap" }));
        gate("ok");
        a.engine.sync_now();
        if *done { a.until("done", |a| a.there("p1").0 == *to); } else { a.until("asked", |a| a.op(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|m| m == "Email/set")); }
        gate("down");
        std::thread::sleep(Duration::from_millis(800));
        let half = a.there("p1").0;
        let arch = a.folder(Role::Archive).path;
        let patch = |p: Value| { a.op(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": p })); };
        match *other { "-" => {} "seen" => patch(json!({ "keywords/$seen": true })), "+Pw" => patch(json!({ "mailboxIds/Pw": true })), "gone" => { a.op(json!({ "op": "jmapDestroy", "id": "<p1@x>" })); } o => { let b = if o == ">Archive" { &arch } else { &o[1..] }; patch(json!({ "mailboxIds": { b: true } })); } }
        match *then { "undo" => a.store.undo(&undo).unwrap(), "work" => { a.store.act(Action::Move(a.own("Work")), &[t]).unwrap(); } "trash" => { a.store.act(Action::Trash, &[t]).unwrap(); } "purge" => { if *to != "Trash" { a.store.act(Action::Trash, &[t]).unwrap(); } a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(); } _ => {} }
        a.on("jmap");
        let ended = a.wait(12, |a| a.clean());
        a.again(); a.again();
        format!("done {done} | to {to} | then {then} | other {other} || half [{half}] end [{}] shown [{}] told [{}]{}", a.there("p1").0, a.seen_in(), short(refusals(|| events.try_recv().ok())), if ended { "" } else { " NOT ENDED" })
    });
    for l in r { println!("M2 {l}"); }
}
/// JMAP, never asked before: thrown away and deleted without a line, while the phone reads, moves or files it.
#[test]
fn t3_jmap_deleted_offline() {
    for (what, p) in [("nothing", json!(null)), ("read", json!({ "keywords/$seen": true })), ("also in Work", json!({ "mailboxIds/Pw": true })), ("archived, back in the inbox", json!({ "mailboxIds": { "Pi": true } }))] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.op(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        let t = a.id("Lunch");
        a.store.act(Action::Trash, &[t]).unwrap();
        a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
        if !p.is_null() { a.op(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": p })); }
        a.on("jmap");
        a.until("the end", |a| a.clean());
        a.again();
        let first = format!("[{}] told [{}]", a.there("p1").0, short(refusals(|| events.try_recv().ok())));
        // Once more, by hand.
        if let Some(t) = a.find("Lunch") { a.store.act(Action::Trash, &[t.id]).unwrap(); a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(); a.until("the end", |a| a.clean()); a.again(); }
        println!("M3 phone: {what}: {first}, after a second try [{}] told [{}]", a.there("p1").0, short(refusals(|| events.try_recv().ok())));
    }
}
/// The line drops for ever at one command. New mail has to come, and it has to end.
#[test]
fn t4_drops_for_ever() {
    for (mv, cmd, ans) in [(true, "UID MOVE", "CUT ALWAYS"), (true, "UID MOVE", "CUT AFTER ALWAYS"), (false, "UID COPY", "CUT ALWAYS"), (false, "UID COPY", "CUT AFTER ALWAYS"), (false, "UID STORE .*Deleted", "CUT AFTER ALWAYS"), (false, "UID EXPUNGE", "CUT ALWAYS"), (false, "UID EXPUNGE", "CUT AFTER ALWAYS")] {
        let h = now_ms() - 3_600_000;
        let a = boxes(mv, &[(ana("p1", "One", 1.0).raw(), h), (ana("p2", "Two", 2.0).raw(), h), (ana("p3", "Three", 3.0).raw(), h), (ana("p4", "Four", 4.0).raw(), h)]);
        let mut events = a.store.subscribe();
        a.op(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.op(json!({ "op": "refuse", "command": cmd, "answer": ans }));
        a.store.act(Action::Archive, &[a.id("One")]).unwrap();
        a.store.act(Action::Spam, &[a.id("Two")]).unwrap();
        a.store.act(Action::Trash, &[a.id("Three")]).unwrap();
        let four = a.id("Four");
        a.store.act(Action::Trash, &[four]).unwrap();
        a.store.purge(&a.store.discarded(View::Trash, None, Some(&[four])).unwrap().0).unwrap();
        a.op(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.server.append(&ana("n1", "News", 0.0));
        let start = Instant::now();
        let end = Duration::from_secs(40);
        while (a.find("News").is_none() || !a.clean()) && start.elapsed() < end { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(250)); }
        println!("M4 MOVE {mv} {ans} {cmd}: news {}, clean {} after {} s; p1 [{}] p2 [{}] p3 [{}] p4 [{}] told [{}]", a.find("News").is_some(), a.clean(), start.elapsed().as_secs(), a.holds("p1"), a.holds("p2"), a.holds("p3"), a.holds("p4"), short(refusals(|| events.try_recv().ok())));
    }
}
/// The answer to COPY gets lost, and the next time the line drops a step before it, again and again.
#[test]
fn t5_drops_in_turn() {
    let a = boxes(false, &[(ana("p1", "Lunch", 1.0).raw(), now_ms() - 3_600_000)]);
    let mut events = a.store.subscribe();
    let mut out = vec![];
    a.drop_at("INBOX", "UID COPY", "CUT AFTER DOWN", || { a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap(); });
    for _ in 0..5 {
        for (c, ans) in [("UID STORE \\S+ .FLAGS.SILENT \\(.Seen", "CUT DOWN"), ("UID COPY", "CUT AFTER DOWN")] {
            if a.clean() { break; }
            let cut = a.drop_at("INBOX", c, ans, || { a.op(json!({ "op": "gate", "what": "imap", "mode": "ok" })); a.engine.sync_now(); });
            out.push(format!("{} [{}]", if cut { "cut" } else { "-" }, a.holds("p1")));
        }
    }
    a.on("imap");
    a.until("the end", |a| a.clean());
    println!("M5 {out:?} end [{}] told [{}]", a.holds("p1"), short(refusals(|| events.try_recv().ok())));
}
/// JMAP: the line drops at every change, done or not. Does new mail come?
#[test]
fn t6_jmap_drops_at_every_change() {
    for done in [true, false] { for purge in [false, true] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.op(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        a.op(json!({ "op": "jmapSet", "set": { "loseAll": if done { 1 } else { 2 } } }));
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        if purge { a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(); }
        a.op(json!({ "op": "jmapAdd", "raw": ana("n1", "News", 0.0).raw() }));
        a.op(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        let start = Instant::now();
        while (a.find("News").is_none() || !a.clean()) && start.elapsed() < Duration::from_secs(20) { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(250)); }
        let line = format!("news {}, clean {} after {} s, there [{}]", a.find("News").is_some(), a.clean(), start.elapsed().as_secs(), a.there("p1").0);
        a.op(json!({ "op": "jmapSet", "set": { "loseAll": 0 } }));
        a.on("jmap");
        a.until("the end", |a| a.clean() && a.find("News").is_some());
        println!("M6 done {done}, purge {purge}: {line}; afterwards [{}] told [{}]", a.there("p1").0, short(refusals(|| events.try_recv().ok())));
    } }
}
/// 450 at once, one of them far above the size limit.
#[test]
fn t7_large_batch() {
    for (mv, cmd, ans) in [(false, "UID COPY", "CUT AFTER DOWN"), (false, "UID EXPUNGE", "CUT AFTER DOWN"), (true, "UID MOVE", "CUT AFTER DOWN")] { for purge in [false, true] {
        let h = now_ms() - 3_600_000;
        let raw = |i: usize| { let m = ana("p1", "Lunch", 1.0).raw().replace("<p1@x>", &format!("<b{i}@x>")).replace("Subject: Lunch", &format!("Subject: Bulk {i}")); if i == 7 { m + &"0123456789 abcdefghij\r\n".repeat(110_000) } else { m } };
        let a = boxes(mv, &(0..450).map(|i| (raw(i), h - 1000 * i as i64)).collect::<Vec<_>>());
        let all = |a: &App| a.store.threads(&ThreadQuery { limit: 1000, ..ThreadQuery::new(View::Inbox) }).unwrap().threads;
        assert!(a.wait(60, |a| all(a).len() == 450));
        let mut events = a.store.subscribe();
        let ids: Vec<i64> = all(&a).iter().map(|t| t.id).collect();
        let cut = a.drop_at("INBOX", cmd, ans, || { a.store.act(Action::Trash, &ids).unwrap(); });
        if purge { a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(); }
        let start = Instant::now();
        a.on("imap");
        let ended = a.wait(150, |a| a.clean());
        let took = start.elapsed().as_secs();
        a.again();
        let raws = |p: &str| -> Vec<String> { serde_json::from_value(a.op(json!({ "op": "raws", "path": p }))).unwrap() };
        let (i, t) = (raws("INBOX"), raws("Trash"));
        let missing = (0..450).filter(|n| !i.iter().chain(&t).any(|r| r.contains(&format!("<b{n}@x>")))).count();
        println!("M7 MOVE {mv} {ans} {cmd} purge {purge}: cut {cut} ended {ended} in {took} s; inbox {} trash {} nowhere {missing}; told [{}]", i.len(), t.len(), refusals(|| events.try_recv().ok()).join(" | "));
    } }
}
/// What was copied is seen by nobody for a while.
#[test]
fn t8_a_copy_that_shows_late() {
    for (cmd, ans) in [("UID COPY", "CUT AFTER DOWN"), ("UID STORE .*Deleted", "CUT AFTER DOWN"), ("UID EXPUNGE", "CUT AFTER DOWN")] { for then in ["-", "undo", "purge"] {
        let a = boxes(false, &[(ana("p1", "Lunch", 1.0).raw(), now_ms() - 3_600_000)]);
        let mut events = a.store.subscribe();
        let mut undo = None;
        a.drop_at("INBOX", cmd, ans, || undo = Some(a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap()));
        a.op(json!({ "op": "hide", "path": "Trash" }));
        match then { "undo" => a.store.undo(&undo.unwrap()).unwrap(), "purge" => { a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(); } _ => {} }
        a.on("imap");
        let early = a.wait(4, |a| a.clean());
        a.op(json!({ "op": "show", "path": "Trash" }));
        let ended = a.wait(70, |a| { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(200)); a.clean() });
        a.again(); a.again();
        println!("M8 {ans} {cmd} then {then}: early {early} ended {ended} end [{}] shown [{}] told [{}]", a.holds("p1"), a.seen_in(), short(refusals(|| events.try_recv().ok())));
    } }
}
/// The number of the original means another mail by the time Ugot is back: the source was numbered anew, renamed, or made again. A twin has the same id.
#[test]
fn t9_the_number_means_another() {
    let faults = [(true, "UID MOVE", "CUT DOWN"), (true, "UID MOVE", "CUT AFTER DOWN"), (false, "UID COPY", "CUT DOWN"), (false, "UID COPY", "CUT AFTER DOWN"), (false, "UID STORE .*Deleted", "CUT AFTER DOWN"), (false, "UID EXPUNGE", "CUT AFTER DOWN")];
    let mut jobs = vec![];
    for f in faults { for src in ["INBOX", "Work"] { for change in ["shuffle", "renumber", "rename", "again"] { for then in ["-", "undo", "purge"] { for twice in [false, true] { if src == "Work" || matches!(change, "shuffle" | "renumber") { jobs.push((f, src, change, then, twice)); } } } } } }
    let bad = Mutex::new(vec![]);
    let r = many(&jobs, 5, |((mv, cmd, ans), src, change, then, twice)| {
        let h = now_ms() - 3_600_000;
        let lunch = ana("p1", "Lunch", 1.0).raw();
        let twin = format!("{}\r\nTWIN", ana("p1", "Dinner", 1.0).raw());
        let other = ana("p0", "Other", 3.0).raw();
        let a = boxes(*mv, &if *src == "INBOX" { vec![(other.clone(), h - 7000), (lunch.clone(), h)] } else { vec![(other.clone(), h - 7000)] });
        if *src == "Work" { a.op(json!({ "op": "append", "path": "Work", "raw": lunch })); a.until("it", |a| { a.again(); a.within("Work").iter().any(|s| s == "Lunch") }); }
        let mut events = a.store.subscribe();
        let t = if *src == "INBOX" { a.id("Lunch") } else { a.found("Lunch").id };
        let mut undo = None;
        let cut = a.drop_at(src, cmd, ans, || undo = Some(a.store.act(Action::Trash, &[t]).unwrap()));
        a.op(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.op(json!({ "op": "refuse", "command": "LOGIN|AUTHENTICATE", "answer": "NO Not now" }));
        // Between the sessions, by another app.
        match *change {
            "rename" => { a.op(json!({ "op": "rename", "path": "Work", "to": "Work2" })); }
            "again" => { a.op(json!({ "op": "remove", "path": "Work" })); a.op(json!({ "op": "make", "path": "Work" })); a.op(json!({ "op": "append", "path": "Work", "raw": twin })); }
            c => { a.op(json!({ "op": "append", "path": src, "raw": twin })); a.op(json!({ "op": c, "path": src })); }
        }
        match *then { "undo" => a.store.undo(&undo.unwrap()).unwrap(), "purge" => { a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(); } _ => {} }
        if *twice { a.op(json!({ "op": "refuse", "command": cmd, "answer": ans })); a.engine.sync_now(); a.wait(4, |a| a.clean()); }
        a.on("imap");
        let ended = a.wait(12, |a| a.clean());
        a.again(); a.again();
        let mut at = vec![];
        let (mut twins, mut ours) = (vec![], 0);
        for p in ["INBOX", "Archive", "Trash", "Junk", "Work", "Work2"] { for r in a.op(json!({ "op": "raws", "path": p })).as_array().into_iter().flatten() { let r = r.as_str().unwrap(); if r.contains("TWIN") { twins.push(p); at.push(format!("{p}:twin")); } else if r.contains("<p1@x>") { ours += 1; at.push(format!("{p}:lunch")); } } }
        let told = short(refusals(|| events.try_recv().ok()));
        let l = format!("MOVE {mv} {ans} {cmd} | {src} {change} | then {then} twice {twice} || [{}] told [{told}]{}{}{}", at.join(" "), if ended { "" } else { " NOT ENDED" }, if cut { "" } else { " NO CUT" }, if a.server.ids("INBOX").contains(&"<p0@x>".into()) { "" } else { " OTHER LOST" });
        let gone = ours == 0 && *then != "purge" && *change != "again";
        if (*change != "rename" && (twins.len() != 1 || twins[0] != *src)) || gone || l.contains("NOT ENDED") || l.contains("OTHER LOST") { bad.lock().unwrap().push(l.clone()); }
        l
    });
    for l in &r { println!("M9 {l}"); }
    for l in bad.into_inner().unwrap() { println!("BAD9 {l}"); }
}
/// JMAP. The answer to a move gets lost, the phone moves the mail, and then the person here chooses anew. Their last choice holds, or they are told.
#[test]
fn t10_jmap_the_last_choice() {
    let mut wrong = vec![];
    for done in [true, false] { for (first, phone, last, want) in [(Action::Archive, json!({ "mailboxIds": { "Pt": true } }), "Work", "Work"), (Action::Archive, json!({ "mailboxIds": { "Pw": true } }), "Trash", "Trash"), (Action::Archive, json!({ "mailboxIds/Pw": true }), "Trash", "Trash"),
        // What the other app chose as well, there alone or not. And back to where it was.
        (Action::Archive, json!({ "mailboxIds": { "Pw": true } }), "Work", "Work"), (Action::Archive, json!({ "mailboxIds/Pw": true }), "Work", "Work"), (Action::Archive, json!({ "mailboxIds": { "Pw": true } }), "undo", "Inbox")] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
        let gate = |m: &str| { a.op(json!({ "op": "gate", "what": "jmap", "mode": m })); };
        let t = a.id("Lunch");
        gate("down");
        let undo = a.store.act(first, &[t]).unwrap();
        a.op(json!({ "op": "jmapSet", "set": { "loseAll": if done { 1 } else { 2 } } }));
        a.op(json!({ "op": "jmap" }));
        gate("ok");
        a.engine.sync_now();
        a.until("asked", |a| a.op(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|m| m == "Email/set"));
        gate("down");
        std::thread::sleep(Duration::from_millis(500));
        a.op(json!({ "op": "jmapSet", "set": { "loseAll": 0 } }));
        a.op(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": phone }));
        match last { "undo" => a.store.undo(&undo).unwrap(), "Work" => { a.store.act(Action::Move(a.own("Work")), &[t]).unwrap(); } _ => { a.store.act(Action::Trash, &[t]).unwrap(); } }
        a.on("jmap");
        a.until("the end", |a| a.clean());
        a.again();
        let (at, told) = (a.there("p1").0, refusals(|| events.try_recv().ok()));
        let line = format!("done {done}, phone {phone}, then {last}: in [{at}], shown [{}], told {told:?}, notice {:?}", a.seen_in(), a.store.health(a.account).receiving.trouble);
        println!("M10 {line}");
        if at != want && told.is_empty() { wrong.push(line); }
    } }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// IMAP without MOVE. The line drops after the original was marked, another app moves the original to a folder, and the person deletes the mail for good.
/// Ugot's copy goes, but the other one stays: the person has to see it, or be told.
#[test]
#[ignore = "known gap: nobody is told of the one that stays"]
fn t11_deleted_but_one_was_saved() {
    let mut wrong = vec![];
    for (cmd, ans) in [("UID STORE .*Deleted", "CUT AFTER DOWN"), ("UID EXPUNGE", "CUT DOWN")] { for (first, saved) in [("Trash", "Archive"), ("Trash", "Work"), ("Archive", "Archive"), ("Work", "Archive")] {
        let a = boxes(false, &[(ana("p1", "Lunch", 1.0).raw(), now_ms() - 3_600_000), (ana("p0", "Other", 3.0).raw(), now_ms() - 7_600_000)]);
        let mut events = a.store.subscribe();
        let t = a.id("Lunch");
        let action = match first { "Archive" => Action::Archive, "Trash" => Action::Trash, _ => Action::Move(a.own("Work")) };
        assert!(a.drop_at("INBOX", cmd, ans, || { a.store.act(action, &[t]).unwrap(); }));
        a.op(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": saved }));
        if first != "Trash" { a.store.act(Action::Trash, &[t]).unwrap(); }
        a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap();
        a.on("imap");
        a.until("the end", |a| a.clean());
        a.again();
        let soon = a.seen_in();
        for _ in 0..6 { a.again(); std::thread::sleep(Duration::from_millis(300)); }
        let told = refusals(|| events.try_recv().ok());
        let line = format!("{ans} {cmd}, to {first}, saved in {saved}: there [{}], shown soon [{soon}], later [{}], told [{}]", a.holds("p1"), a.seen_in(), short(told.clone()));
        println!("M11 {line}");
        if !a.holds("p1").is_empty() && a.seen_in().is_empty() && told.is_empty() { wrong.push(line); }
    } }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// The same leftover without any dropped line, and whether a leftover ever shows: also after Ugot starts again.
#[test]
fn t12_a_leftover_in_the_archive() {
    for drop in [false, true] {
        let mut a = boxes(false, &[(ana("p1", "Lunch", 1.0).raw(), now_ms() - 3_600_000), (ana("p0", "Other", 3.0).raw(), now_ms() - 7_600_000)]);
        let mut events = a.store.subscribe();
        let t = a.id("Lunch");
        if drop {
            assert!(a.drop_at("INBOX", "UID EXPUNGE", "CUT DOWN", || { a.store.act(Action::Archive, &[t]).unwrap(); }));
            a.op(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": "Archive" }));
        } else {
            a.op(json!({ "op": "copy", "path": "INBOX", "id": "<p1@x>", "to": "Archive" }));
            a.store.act(Action::Archive, &[t]).unwrap();
            a.until("archived", |a| a.clean());
            a.again();
        }
        let before = a.holds("p1");
        a.store.act(Action::Trash, &[t]).unwrap();
        a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap();
        a.on("imap");
        a.until("the end", |a| a.clean());
        for _ in 0..6 { a.again(); std::thread::sleep(Duration::from_millis(300)); }
        let soon = a.seen_in();
        a.engine.shutdown();
        a.engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), a.server.services()).unwrap();
        for _ in 0..4 { a.again(); std::thread::sleep(Duration::from_millis(300)); }
        println!("M12 line dropped {drop}: before [{before}], there [{}], shown [{soon}], after a restart [{}], told [{}]", a.holds("p1"), a.seen_in(), short(refusals(|| events.try_recv().ok())));
    }
}
