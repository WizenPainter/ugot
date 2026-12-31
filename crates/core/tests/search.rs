use ugot_core::{actions::Action, search::{Found, Look, Query}, *};

const DAY: i64 = 86_400_000;

fn account(s: &Store, email: &str) -> i64 {
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: email.into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap();
    for (p, r) in [("INBOX", Role::Inbox), ("Archive", Role::Archive), ("Sent", Role::Sent), ("Trash", Role::Trash), ("Junk", Role::Spam)] { s.add_folder(a.id, p, r).unwrap(); }
    a.id
}
fn msg(s: &Store, a: i64, role: Role, id: &str, date: i64) -> IncomingMessage {
    let me = Address::new("Me", s.account(a).unwrap().unwrap().email);
    let folder_id = s.folders(a).unwrap().into_iter().find(|f| f.role == role).unwrap().id;
    IncomingMessage { account_id: a, folder_id, uid: date as u32, role, seen: false, flagged: false, message_id: format!("<{a}.{id}>"), references: vec![], subject: id.into(), from: if role == Role::Sent { me.clone() } else { Address::new("Ana Lind", "ana@people.dev") },
        reply_to: vec![], to: vec![me], cc: vec![], bcc: vec![], date, text: "Café at noon".into(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default() }
}
fn look(q: &str) -> Look { Look { query: Query::read(q), limit: 50, excerpts: 50, ..Look::default() } }
/// Mail | Trash | Spam, by subject.
fn shown(f: &Found) -> String { [&f.mail, &f.trash, &f.spam].map(|v| v.iter().map(|h| h.thread.subject.as_str()).collect::<Vec<_>>().join(" ")).join("|") }
fn file(name: &str, mime: &str, size: u64) -> Attachment { Attachment { part: "2".into(), filename: name.into(), mime: mime.into(), size } }

fn mailbox() -> (Store, i64) {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s, "me@test.dev");
    for (i, (role, id)) in [(Role::Archive, "old"), (Role::Sent, "sent"), (Role::Inbox, "new"), (Role::Trash, "binned"), (Role::Spam, "junk")].into_iter().enumerate() { s.ingest(&msg(&s, a, role, id, i as i64 + 1)).unwrap(); }
    (s, a)
}

#[test]
fn a_person_finds_what_they_deleted_and_no_spam_on_top() {
    let (s, a) = mailbox();
    let f = s.find(&look("cafe")).unwrap();
    assert_eq!(shown(&f), "new sent old|binned|");
    assert_eq!((f.counts.mail, f.counts.trash, f.counts.spam), (3, 1, 1));
    assert_eq!(f.counts.places, [(Role::Inbox, 1), (Role::Archive, 1), (Role::Sent, 1), (Role::Trash, 1), (Role::Spam, 1)]);
    assert_eq!((f.counts.accounts.clone(), f.counts.years.iter().map(|y| y.1).sum::<usize>()), (vec![(a, 4)], 4));
    let h = &f.trash[0];
    assert_eq!((h.place, h.place_name.as_str(), h.view, h.thread.count), (Role::Trash, "Trash", View::Trash, 1));
    assert_eq!(s.thread_in(h.thread.id, h.view).unwrap().unwrap().messages[0].id, h.message);
    assert_eq!(h.excerpt, Some(vec![("Café".to_string(), true), (" at noon".into(), false)]));
    for (q, want) in [("cafe in:trash", "|binned|"), ("cafe in:spam", "||junk"), ("cafe in:anywhere", "new sent old|binned|junk"), ("cafe -in:trash", "new sent old||"), ("in:inbox in:trash", "new|binned|"), ("in:inbox", "new||"), ("in:sent", "sent||"), ("in:archive", "old||"), ("-in:inbox -in:trash", "sent old||"),
        // Nothing but spam: better that than an empty list.
        ("junk", "||junk"), ("junk -in:spam", "||"), ("", "||"), ("before:x", "||"), ("absent", "||"), ("-cafe", "||"), ("cafe -subject:new -subject:binned", "sent old||"), ("in:nowhere", "||")] { assert_eq!(shown(&s.find(&look(q)).unwrap()), want, "{q}") }
    // Counted in full, listed up to the limit.
    let f = s.find(&Look { limit: 1, excerpts: 0, ..look("cafe") }).unwrap();
    assert!(shown(&f) == "new|binned|" && f.counts.mail == 3 && f.mail[0].excerpt.is_none());
}

#[test]
fn one_conversation_is_one_result() {
    let (s, a) = mailbox();
    s.ingest(&IncomingMessage { references: vec![format!("<{a}.new>")], ..msg(&s, a, Role::Trash, "answer", 9) }).unwrap();
    let f = s.find(&look("cafe")).unwrap();
    assert_eq!((shown(&f), f.mail[0].in_trash, f.mail[0].thread.count, f.counts.trash), ("new sent old|binned|".into(), 1, 1, 1));
    assert_eq!(f.counts.places.iter().find(|p| p.0 == Role::Trash).unwrap().1, 2);
    // Only the deleted part fits.
    let f = s.find(&look("subject:answer")).unwrap();
    assert_eq!((shown(&f), f.trash[0].view, f.trash[0].thread.count), ("|answer|".into(), View::Trash, 1));
}

#[test]
fn programs_find_what_they_always_did() {
    let (s, _) = mailbox();
    let found = |q: &str| s.search(q, None, 50).unwrap().iter().map(|t| t.subject.clone()).collect::<Vec<_>>().join(" ");
    for (q, want) in [("cafe", "new sent old"), ("binned", ""), ("junk", ""), ("in:trash", "binned"), ("in:spam cafe", "junk"), ("in:trash in:spam", "junk"),
        // These became operators for people only. A program that says them must not suddenly act on more, or on other mail.
        ("-cafe", "new sent old"), ("in:anywhere", ""), ("in:inbox", ""), ("before:2100", ""), ("newer:9y", ""), ("on:1970", ""), ("larger:1", ""), ("account:me@test.dev", ""), ("from:me", "sent"), ("to:me", "new sent old"), ("with:ana", ""), ("is:read", "")] { assert_eq!(found(q), want, "{q}") }
    // Actions still take what was selected, and nothing beside it.
    let id = s.find(&look("subject:binned")).unwrap().trash[0].thread.id;
    s.act(Action::Restore, &[id]).unwrap();
    assert_eq!((found("in:trash"), found("subject:binned")), (String::new(), "binned".into()));
}

#[test]
fn every_filter() {
    let s = Store::open_in_memory().unwrap();
    let (a, b) = (account(&s, "me@test.dev"), account(&s, "work@test.dev"));
    s.set_account_place(b, "Office", "Work").unwrap();
    let now = now_ms();
    let put = |m: IncomingMessage| s.ingest(&m).unwrap();
    put(IncomingMessage { attachments: vec![file("Plan Été.PDF", "application/octet-stream", 3 << 20), file("b.png", "image/png", 3 << 20)], ..msg(&s, a, Role::Inbox, "files", now - 1000) });
    put(IncomingMessage { seen: true, flagged: true, attachments: vec![file("sheet.xlsx", "", 500)], from: Address::new("Bo", "bo@people.dev"), cc: vec![Address::new("Cy Moss", "cy@people.dev")], ..msg(&s, a, Role::Archive, "small", now - 40 * DAY) });
    put(IncomingMessage { text: "请查收十二月发票".into(), ..msg(&s, b, Role::Inbox, "work", now - 400 * DAY) });
    s.set_vip("bo@people.dev", true).unwrap();
    for (q, want) in [("has:attachment", "files small"), ("has:pdf", "files"), ("has:pdf has:image", "files"), ("has:sheet", "small"), ("-has:attachment", "work"), ("-has:pdf", "small work"), ("filename:ete", "files"), ("filename:.xls", "small"), ("larger:5M", "files"), ("larger:7M", ""), ("smaller:1k", "small work"), ("-smaller:1k", "files"), ("-larger:1k", "small work"),
        ("is:unread", "files work"), ("is:read", "small"), ("is:starred", "small"), ("-is:starred", "files work"), ("is:vip", "small"), ("-is:vip", "files work"), ("from:bo", "small"), ("-from:bo", "files work"), ("with:cy", "small"), ("with:cy@people.dev", "small"), ("-with:cy@people.dev", "files work"), ("cc:moss", "small"),
        ("account:office", "work"), ("account:work", "work"), ("account:me@test.dev", "files small"), ("-account:office", "files small"), ("account:nobody", ""), ("older:30d", "small work"), ("newer:30d", "files"), ("older:1y", "work"), ("older:1w newer:2m", "small"), ("-older:30d", "files"), ("on:today", "files"), ("after:today", "files"), ("before:today", "small work"),
        ("to:me", "files small work"), ("发票", "work"), ("-发票", "files small"), ("-in:nowhere", "files small work"), ("cafe -\"at noon\"", ""), ("is:odd files", "files")] {
        // A little after midnight what came a second ago was yesterday.
        if q.contains("today") && now - ugot_core::when::midnight(now) < 5000 { continue }
        assert_eq!(shown(&s.find(&look(q)).unwrap()), format!("{want}||"), "{q}");
    }
    let f = s.find(&look("in:inbox")).unwrap();
    assert_eq!((f.counts.accounts.clone(), f.counts.years.len()), (vec![(a, 1), (b, 1)], 2));
    assert_eq!(shown(&s.find(&Look { accounts: Some(vec![b]), ..look("in:inbox") }).unwrap()), "work||");
    assert_eq!(shown(&s.find(&Look { accounts: Some(vec![]), ..look("in:inbox") }).unwrap()), "||");
}

#[test]
fn folders_and_only_unread() {
    use ugot_core::folders::FoundFolder;
    let (s, a) = mailbox();
    s.found_folders(a, &[FoundFolder { path: "Clients/Acme".into(), name: "Clients/Acme".into(), kind: Default::default() }]).unwrap();
    let f = s.user_folders().unwrap()[0].id;
    let id = s.find(&look("subject:old")).unwrap().mail[0].thread.id;
    s.act(Action::Move(f), &[id]).unwrap();
    for q in ["in:acme", "in:Clients/Acme cafe", "in:clients/acme in:anywhere"] { let r = s.find(&look(q)).unwrap(); assert!(shown(&r) == "old||" && r.mail[0].place == Role::Folder && r.mail[0].place_name == "Clients/Acme", "{q}: {r:?}") }
    // Two folders of that name, and still everything else that was asked.
    s.found_folders(a, &[FoundFolder { path: "Clients/Acme".into(), name: "Clients/Acme".into(), kind: Default::default() }, FoundFolder { path: "Acme".into(), name: "Acme".into(), kind: Default::default() }]).unwrap();
    assert_eq!(shown(&s.find(&look("in:acme is:starred")).unwrap()), "||");
    assert_eq!((s.search("in:acme is:starred", None, 9).unwrap().len(), s.search("in:acme", None, 9).unwrap().len(), s.search_in("in:acme", Some(&[]), None, None, 9).unwrap().len()), (0, 1, 0));
    assert_eq!(shown(&s.find(&look("cafe -in:acme")).unwrap()), "new sent|binned|");
    assert_eq!(shown(&s.find(&Look { folder: Some(f), ..look("cafe") }).unwrap()), "old||");
    let new = s.find(&look("subject:new")).unwrap().mail[0].thread.id;
    s.act(Action::MarkRead, &[new, id]).unwrap();
    let only = |keep: Vec<i64>| shown(&s.find(&Look { unread: Some(keep), ..look("cafe") }).unwrap());
    assert_eq!((only(vec![]), only(vec![new])), ("sent|binned|".into(), "new sent|binned|".into()));
}

#[test]
fn nothing_typed_breaks_it() {
    let (s, _) = mailbox();
    for q in ["\"", "*", "NEAR(", "a\" OR \"b", "-\"", "from:", "é:", "- AND", "-(", "'; DROP TABLE messages", "-from:' has:' in:\"'\"", "account:'", "filename:%", "filename:\"'\"", "{subject}:x", "^cafe", "with:\"a\" OR b", "\0", "larger:1 -larger:1", "发 -票"] {
        s.find(&look(q)).unwrap_or_else(|e| panic!("{q}: {e}"));
        s.search(q, None, 9).unwrap_or_else(|e| panic!("{q}: {e}"));
    }
    assert_eq!(shown(&s.find(&look(&"cafe ".repeat(3000))).unwrap()), "new sent old|binned|");
}
