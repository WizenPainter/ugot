use ugot_core::{actions::Action, *};

fn account(s: &Store) -> i64 {
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: "Me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap();
    for (p, r) in [("INBOX", Role::Inbox), ("Archive", Role::Archive), ("Sent", Role::Sent), ("Trash", Role::Trash)] { s.add_folder(a.id, p, r).unwrap(); }
    a.id
}
fn folder(s: &Store, a: i64, r: Role) -> Folder { s.folders(a).unwrap().into_iter().find(|f| f.role == r).unwrap() }
fn msg(s: &Store, a: i64, role: Role, id: &str, refs: &[&str], date: i64) -> IncomingMessage {
    IncomingMessage { account_id: a, folder_id: folder(s, a, role).id, uid: date as u32, role, seen: false, flagged: false, message_id: format!("<{id}>"), references: refs.iter().map(|r| format!("<{r}>")).collect(),
        subject: format!("Subject {id}"), from: if role == Role::Sent { Address::new("Me", "me@test.dev") } else { Address::new("Ana", "ana@people.dev") }, reply_to: vec![], to: vec![Address::new("Me", "me@test.dev")], cc: vec![], bcc: vec![],
        date, text: "Café at noon".into(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default() }
}
fn inbox(s: &Store) -> Vec<ThreadSummary> { s.threads(&ThreadQuery::new(View::Inbox)).unwrap().threads }

#[test]
fn joins_threads_in_any_order() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "3", &["2"], 3)).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    assert_eq!(inbox(&s).len(), 2);
    s.ingest(&msg(&s, a, Role::Inbox, "2", &["1"], 2)).unwrap();
    let t = inbox(&s);
    assert_eq!((t.len(), t[0].count, t[0].subject.as_str()), (1, 3, "Subject 1"));
}

#[test]
fn undo_restores_exactly_what_was() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Archive, "1", &[], 1)).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "2", &["1"], 2)).unwrap();
    s.ingest(&msg(&s, a, Role::Sent, "3", &["2"], 3)).unwrap();
    let id = inbox(&s)[0].id;
    let roles = |s: &Store| s.thread(id).unwrap().unwrap().messages.iter().map(|m| m.role).collect::<Vec<_>>();
    let mut events = s.subscribe();
    let u = s.act(Action::Trash, &[id]).unwrap();
    assert!(inbox(&s).is_empty());
    assert_eq!(roles(&s), [Role::Trash; 3]);
    assert_eq!(events.try_recv().unwrap(), Event::Changed);
    assert_eq!(events.try_recv().unwrap(), Event::LocalChange { account_id: a });
    s.undo(&u).unwrap();
    assert_eq!(roles(&s), [Role::Archive, Role::Inbox, Role::Sent]);
    s.act(Action::Trash, &[id]).unwrap();
    s.act(Action::MoveToInbox, &[id]).unwrap();
    assert_eq!(roles(&s), [Role::Inbox, Role::Inbox, Role::Sent]);
}

#[test]
fn a_change_made_during_sync_stays_pending() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    let id = inbox(&s)[0].id;
    s.act(Action::MarkRead, &[id]).unwrap();
    let d = s.dirty(a).unwrap().remove(0);
    s.act(Action::Star, &[id]).unwrap();
    s.clear_dirty(d.id, d.version).unwrap();
    assert_eq!(s.dirty(a).unwrap().len(), 1);
    // and the server's view cannot overwrite it
    assert!(s.placed(folder(&s, a, Role::Inbox).id).unwrap().is_empty());
    s.set_server_flags(d.id, false, false).unwrap();
    assert!(inbox(&s)[0].starred);
}

#[test]
fn categories_follow_you_then_server_then_rules() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let shop = |id: &str, d| IncomingMessage { from: Address::new("Shop", "news@shop.dev"), unsubscribe: Some("https://shop.dev/u".into()), ..msg(&s, a, Role::Inbox, id, &[], d) };
    s.ingest(&shop("1", 1)).unwrap();
    s.ingest(&IncomingMessage { from: Address::new("", "x@mail.linkedin.com"), ..msg(&s, a, Role::Inbox, "2", &[], 2) }).unwrap();
    s.ingest(&IncomingMessage { from: Address::new("", "x@notlinkedin.com"), ..msg(&s, a, Role::Inbox, "3", &[], 3) }).unwrap();
    s.ingest(&IncomingMessage { category: Some(Category::Updates), ..msg(&s, a, Role::Inbox, "4", &[], 4) }).unwrap();
    let cats = |s: &Store| inbox(s).iter().rev().map(|t| t.category).collect::<Vec<_>>();
    assert_eq!(cats(&s), [Category::Promotions, Category::Social, Category::Primary, Category::Updates]);
    let q = ThreadQuery { category: Some(Category::Social), ..ThreadQuery::new(View::Inbox) };
    assert_eq!(s.threads(&q).unwrap().threads.len(), 1);
    assert_eq!(s.unread_counts().unwrap().len(), 4);
    s.set_sender_category("news@shop.dev", Some(Category::Primary)).unwrap();
    assert_eq!(cats(&s)[0], Category::Primary);
}

#[test]
fn mail_without_a_tab_is_never_hidden() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let all = [Category::Primary, Category::Social, Category::Promotions, Category::Updates, Category::Forums, Category::Other];
    for (i, c) in all.iter().enumerate() { s.ingest(&IncomingMessage { category: Some(*c), ..msg(&s, a, Role::Inbox, &i.to_string(), &[], i as i64 + 1) }).unwrap(); }
    // How many each tab shows, which must agree with the unread counts and the conversations' own word.
    let tabs = |s: &Store| all.map(|c| {
        let list = s.threads(&ThreadQuery { category: Some(c), ..ThreadQuery::new(View::Inbox) }).unwrap().threads;
        assert!(list.iter().all(|t| t.category == c));
        assert_eq!(s.unread_counts().unwrap().iter().filter(|u| u.category == c).map(|u| u.count).sum::<usize>(), list.len());
        list.len()
    });
    assert_eq!(tabs(&s), [3, 1, 1, 1, 0, 0]);
    s.set_account_tabs(a, Some(&[Category::Other])).unwrap();
    assert_eq!((tabs(&s), s.accounts().unwrap()[0].tabs.clone()), ([1, 0, 0, 0, 0, 5], vec![Category::Primary, Category::Other]));
    s.set_account_tabs(a, Some(&[])).unwrap();
    assert_eq!(tabs(&s), [6, 0, 0, 0, 0, 0]);
    s.set_account_tabs(a, Some(&all)).unwrap();
    assert_eq!(tabs(&s), [1; 6]);
    s.set_account_tabs(a, None).unwrap();

    // Each account keeps its own tabs, also when both are listed together.
    let e = Endpoint::new("h", 1, Security::Tls);
    let b = s.save_account(NewAccount { email: "me@outlook.test".into(), name: String::new(), provider: Provider::Microsoft, auth: AuthKind::OAuth, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(b, "INBOX", Role::Inbox).unwrap();
    s.ingest(&IncomingMessage { category: Some(Category::Social), ..msg(&s, b, Role::Inbox, "9", &[], 9) }).unwrap();
    assert_eq!(tabs(&s), [3, 1, 1, 1, 0, 1]);
    assert_eq!(s.thread_ids(&ThreadQuery { limit: 2, ..ThreadQuery::new(View::Inbox) }).unwrap().len(), 7);
}

#[test]
fn unread_counts_use_the_latest_message() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&IncomingMessage { category: Some(Category::Social), ..msg(&s, a, Role::Inbox, "1", &[], 1) }).unwrap();
    s.ingest(&IncomingMessage { category: Some(Category::Updates), seen: true, ..msg(&s, a, Role::Inbox, "2", &["1"], 2) }).unwrap();
    assert_eq!(s.unread_counts().unwrap(), [UnreadCount { account_id: a, category: Category::Updates, count: 1 }]);
}

#[test]
fn searches_safely_and_without_accents() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    let n = |q: &str| s.search(q, None, 10).unwrap().len();
    assert_eq!([n("cafe"), n("from:ana noo"), n("\"at noon\""), n("from:bob"), n("is:unread"), n("has:attachment")], [1, 1, 1, 0, 1, 0]);
    for q in ["\"", "*", "NEAR(", "a\" OR \"b", "from:", "é:", "- AND", "'; DROP TABLE messages"] { s.search(q, None, 10).unwrap(); }
}

#[test]
fn finds_words_within_sentences_without_spaces() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    for (id, subject, text) in [("1", "请查收十二月发票", "附件是您的发票"), ("2", "회의 일정 안내", "내일 오전에 만나요"), ("3", "お見積書の送付", "東京タワーの件")] {
        s.ingest(&IncomingMessage { subject: subject.into(), text: text.into(), ..msg(&s, a, Role::Inbox, id, &[], 1) }).unwrap();
    }
    let found = |q: &str| s.search(q, None, 10).unwrap().into_iter().map(|t| t.subject.chars().next().unwrap()).collect::<String>();
    for (typed, want) in [("发票", "请"), ("subject:十二月", "请"), ("票发", ""), ("일정", "회"), ("오전", "회"), ("見積", "お"), ("タワー", "お"), ("\"東京 タワー\"", "お")] { assert_eq!(found(typed), want, "{typed}") }
}

#[test]
fn pages_without_gaps() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    for i in 1..=25 { s.ingest(&msg(&s, a, Role::Inbox, &i.to_string(), &[], 1 + i / 3)).unwrap(); }
    let (mut q, mut seen) = (ThreadQuery { limit: 4, ..ThreadQuery::new(View::Inbox) }, vec![]);
    loop { let p = s.threads(&q).unwrap(); seen.extend(p.threads.iter().map(|t| t.id)); q.after = p.next; if p.next.is_none() { break } }
    assert_eq!(seen.len(), 25);
    assert_eq!(seen.iter().collect::<std::collections::HashSet<_>>().len(), 25);
}

#[test]
fn outbox_sends_once_and_admits_uncertainty() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let d = Draft { account_id: a, to: vec!["ana@people.dev".into()], ..Draft::default() };
    assert!(s.enqueue(&Draft { to: vec!["a@b.c\r\nBcc: x@y.z".into()], ..d.clone() }, 0).is_err());
    let did = s.save_draft(&d).unwrap();
    let id = s.enqueue(&Draft { id: did, ..d.clone() }, 100).unwrap();
    assert!(s.drafts().unwrap().is_empty());
    assert!(s.claim_due(99).unwrap().is_empty());
    assert_eq!(s.claim_due(100).unwrap().len(), 1);
    assert!(s.claim_due(100).unwrap().is_empty());
    assert!(s.cancel_send(id).unwrap().is_none());
    s.recover_outbox().unwrap();
    assert_eq!(s.outbox().unwrap()[0].status, SendStatus::Failed);
    assert!(s.cancel_send(id).unwrap().is_some());
}

#[test]
fn what_is_taken_back_is_a_draft_at_once() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let d = Draft { account_id: a, to: vec!["ana@people.dev".into()], subject: "Plan".into(), body: "A long text".into(), attachments: vec![OutgoingFile { filename: "a.txt".into(), mime: "text/plain".into(), data: b"abc".to_vec() }], ..Draft::default() };
    let id = s.enqueue(&d, 100).unwrap();
    let back = s.cancel_send(id).unwrap().unwrap();
    let kept = s.drafts().unwrap();
    assert!(s.outbox().unwrap().is_empty() && kept.len() == 1 && back.id != 0);
    assert_eq!((kept[0].id, kept[0].body.as_str(), kept[0].attachments[0].data.as_slice()), (back.id, "A long text", &b"abc"[..]));
    // Saved again it is the same one, and sent again it is no draft any more.
    assert_eq!(s.save_draft(&back).unwrap(), back.id);
    assert_eq!(s.drafts().unwrap().len(), 1);
    let id = s.enqueue(&back, 100).unwrap();
    assert!(s.drafts().unwrap().is_empty());
    s.claim_due(100).unwrap();
    assert!(s.cancel_send(id).unwrap().is_none() && s.drafts().unwrap().is_empty());
}

#[test]
fn snooze_hides_wakes_and_replies_end_it() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "2", &[], 2)).unwrap();
    let id = inbox(&s)[1].id;
    s.act(Action::Snooze(50), &[id]).unwrap();
    assert_eq!(inbox(&s).len(), 1);
    assert!(s.wake_snoozed(49).unwrap().is_empty());
    assert_eq!(s.wake_snoozed(50).unwrap(), [id]);
    assert_eq!(inbox(&s)[0].id, id);
    s.act(Action::Snooze(99), &[id]).unwrap();
    let new = s.ingest(&msg(&s, a, Role::Inbox, "9", &["1"], 9)).unwrap().unwrap();
    s.announce(new).unwrap();
    assert_eq!(inbox(&s).len(), 2);
}

#[test]
fn file_is_encrypted_and_needs_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let secrets = MemorySecrets::default();
    let key = secrets::database_key(&secrets, false).unwrap();
    let s = Store::open(&path, &key).unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    assert_eq!(inbox(&s).len(), 1); // through the reader connection
    drop(s);
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let b = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!b.windows(4).any(|w| w == b"noon") && !b.starts_with(b"SQLite format"));
    }
    assert!(Store::open(&path, &[0; 32]).is_err());
    assert_eq!(secrets::database_key(&secrets, true).unwrap(), key);
    assert!(secrets::database_key(&MemorySecrets::default(), true).is_err());
    assert_eq!(inbox(&Store::open(&path, &key).unwrap()).len(), 1);
}

#[test]
fn a_change_of_servers_forgets_places_but_not_mail() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let id = s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap().unwrap();
    s.link_remote(a, "r1", Some(id)).unwrap();
    s.act(Action::MarkRead, &[inbox(&s)[0].id]).unwrap();
    let save = |protocol, host: &str| {
        let e = Endpoint::new(host, 1, Security::Tls);
        s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings { protocol, ..ServerSettings::imap(e.clone(), e, "me") } }).unwrap();
    };
    // The same server again changes nothing.
    save(Protocol::Imap, "H");
    assert!(s.location(id).unwrap().is_some() && s.oldest_unplaced(a).unwrap().is_none());
    save(Protocol::Imap, "other");
    assert!(s.folders(a).unwrap().is_empty() && s.location(id).unwrap().is_none() && s.remote(a).unwrap().is_empty());
    assert_eq!((s.oldest_unplaced(a).unwrap(), s.dirty(a).unwrap().len(), inbox(&s).len()), (Some(1), 1, 1));

    // With POP no change waits for a server.
    save(Protocol::Pop, "other");
    assert!(s.dirty(a).unwrap().is_empty());
    let u = s.act(Action::Trash, &[inbox(&s)[0].id]).unwrap();
    s.undo(&u).unwrap();
    assert!(s.dirty(a).unwrap().is_empty() && inbox(&s).len() == 1);
    s.link_remote(a, "r1", Some(id)).unwrap();
    s.removed_elsewhere(id).unwrap();
    assert_eq!(s.remote(a).unwrap()["r1"], None);
}

#[test]
fn only_unread() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let add = |role, id: &str, refs: &[&str], date, seen, flagged| s.ingest(&IncomingMessage { seen, flagged, ..msg(&s, a, role, id, refs, date) }).unwrap().unwrap();
    add(Role::Inbox, "read", &[], 1, true, true);
    add(Role::Inbox, "new", &[], 2, false, false);
    // Read in the inbox, with an unread reply in the archive: the list marks it as unread too.
    add(Role::Inbox, "mixed", &[], 3, true, true);
    add(Role::Archive, "mixed2", &["mixed"], 4, false, false);
    add(Role::Trash, "gone", &[], 5, false, false);
    add(Role::Inbox, "half", &[], 6, true, false);
    add(Role::Trash, "half2", &["half"], 7, false, false);
    let ask = |view, keep: Option<Vec<i64>>| { let q = ThreadQuery { unread: keep, ..ThreadQuery::new(view) }; let p = s.threads(&q).unwrap().threads; assert_eq!(p.iter().map(|t| t.id).collect::<Vec<_>>(), s.thread_ids(&q).unwrap()); p };
    for view in [View::Inbox, View::Starred, View::Snoozed, View::Sent, View::Archive, View::Trash] {
        let want: Vec<i64> = ask(view, None).iter().filter(|t| t.unread).map(|t| t.id).collect();
        assert_eq!(ask(view, Some(vec![])).iter().map(|t| t.id).collect::<Vec<_>>(), want, "{view:?}");
    }
    let new = ask(View::Inbox, Some(vec![]))[1].id;
    s.act(Action::MarkRead, &[new]).unwrap();
    assert_eq!(ask(View::Inbox, Some(vec![])).len(), 1);
    let kept = ask(View::Inbox, Some(vec![new]));
    assert!(kept.len() == 2 && kept.iter().any(|t| t.id == new && !t.unread));
    // Keeping one does not bring it back from elsewhere.
    s.act(Action::Archive, &[new]).unwrap();
    assert_eq!(ask(View::Inbox, Some(vec![new])).len(), 1);
    // Pages agree with the whole list, and tabs still apply.
    let q = ThreadQuery { unread: Some(vec![]), limit: 1, category: Some(Category::Primary), ..ThreadQuery::new(View::Inbox) };
    let p = s.threads(&q).unwrap();
    assert!(p.threads.len() == 1 && s.threads(&ThreadQuery { after: p.next, ..q.clone() }).unwrap().threads.is_empty());
    assert!(s.threads(&ThreadQuery { category: Some(Category::Social), ..q }).unwrap().threads.is_empty());
    let found = |keep: Option<&[i64]>| s.search_in("noon", None, None, keep, 50).unwrap().len();
    assert_eq!((found(None), found(Some(&[])), found(Some(&[new]))), (4, 1, 2));
}

/// 50,000 messages: listing and deleting must stay far below one frame's notice.
#[test]
#[ignore = "timing; run with --release -- --ignored"]
fn big_mailbox_is_fast() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("mail.db"), &[7; 32]).unwrap();
    let a = account(&s);
    for i in 1..=50_000 { s.ingest(&IncomingMessage { seen: i % 25 != 0, ..msg(&s, a, if i % 5 == 0 { Role::Inbox } else { Role::Archive }, &i.to_string(), &[], i) }).unwrap(); }
    let time = |n: &str, f: &mut dyn FnMut()| { let t = std::time::Instant::now(); for _ in 0..20 { f(); } println!("{n}: {:?}", t.elapsed() / 20); };
    let q = ThreadQuery { category: Some(Category::Primary), ..ThreadQuery::new(View::Inbox) };
    time("list inbox (10,000 conversations)", &mut || { s.threads(&q).unwrap(); });
    time("unread counts", &mut || { s.unread_counts().unwrap(); });
    time("only unread", &mut || { s.threads(&ThreadQuery { unread: Some(vec![]), ..q.clone() }).unwrap(); });
    for w in ["s", "su", "sub", "subject 49", "noon"] { time(&format!("palette: {w:?}"), &mut || { s.search(w, None, 6).unwrap(); }); }
    time("palette: people", &mut || { s.contacts("ana", 4).unwrap(); });
    for i in 0..5_000 { s.ingest(&IncomingMessage { to: vec![Address::new("Ana", "ana@people.dev")], ..msg(&s, a, Role::Sent, &format!("s{i}"), &[], 60_000 + i) }).unwrap(); }
    // The worst case: everything in the mailbox is from this one person.
    time("a person's card", &mut || { assert_eq!(s.person("ana@people.dev").unwrap().received, 50_000); });
    time("mail with a person", &mut || { s.search("with:ana@people.dev", None, 50).unwrap(); });
    time("search", &mut || { s.search("subject:4999", None, 50).unwrap(); });
    let ids: Vec<i64> = s.threads(&q).unwrap().threads.iter().map(|t| t.id).collect();
    let mut i = 0;
    time("delete", &mut || { s.act(Action::Trash, &[ids[i]]).unwrap(); i += 1; });
    let t = std::time::Instant::now();
    let all = s.thread_ids(&q).unwrap();
    let undo = s.act(Action::Trash, &all).unwrap();
    println!("delete all {}: {:?}", all.len(), t.elapsed());
    s.undo(&undo).unwrap();
}

fn own(s: &Store, a: i64, name: &str) -> i64 { s.user_folders().unwrap().iter().find(|f| f.account_id == a && f.name == name).unwrap_or_else(|| panic!("no folder {name}")).id }
fn within(s: &Store, folder: i64) -> Vec<String> { s.threads(&ThreadQuery { folder: Some(folder), ..ThreadQuery::new(View::Inbox) }).unwrap().threads.into_iter().map(|t| t.subject).collect() }
/// An account with the folders Clients, Clients/Acme and Travel.
fn with_folders(labels: bool) -> (Store, i64) {
    use ugot_core::folders::{FolderStyle, FoundFolder};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.set_folder_style(a, &FolderStyle { delimiter: ".".into(), prefix: "".into(), ..Default::default() }, labels).unwrap();
    s.found_folders(a, &["Clients", "Clients/Acme", "Travel"].map(|n| FoundFolder { path: n.replace('/', "."), name: n.into(), kind: Default::default() })).unwrap();
    (s, a)
}

/// As with Proton Mail: a message is in one place and can have any number of labels there.
#[test]
fn labels_beside_folders() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let found = [("Folders/Work", "Work", Kind::Folder), ("Labels/Blue", "Blue", Kind::Label), ("Labels/Work", "Work", Kind::Label)].map(|(p, n, kind)| FoundFolder { path: p.into(), name: n.into(), kind });
    s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), labels: "Labels/".into() }, false).unwrap();
    s.found_folders(a, &found).unwrap();
    assert!(s.have_both().unwrap().contains(&a));
    let of = |kind, name: &str| s.user_folders().unwrap().into_iter().find(|f| f.kind == kind && f.name == name).unwrap().id;
    let (work, blue, tag) = (of(Kind::Folder, "Work"), of(Kind::Label, "Blue"), of(Kind::Label, "Work"));
    s.ingest(&msg(&s, a, Role::Inbox, "m", &[], 10)).unwrap();
    let t = inbox(&s)[0].id;
    let filed = || { let mut v = s.dirty(a).unwrap().pop().map(|m| (m.role, m.filed)).unwrap(); v.1.sort(); v };
    let done = || for m in s.dirty(a).unwrap() { s.clear_dirty(m.id, m.version).unwrap(); };

    // A label changes nothing about where it is, and moving nothing about its labels.
    s.act(Action::Label(blue), &[t]).unwrap();
    assert_eq!((inbox(&s).len(), within(&s, blue).len(), filed()), (1, 1, (Role::Inbox, vec![(blue, 1)])));
    done();
    let undo = s.act(Action::Move(work), &[t]).unwrap();
    assert_eq!((inbox(&s).len(), within(&s, blue).len(), within(&s, work).len(), filed()), (0, 1, 1, (Role::Folder, vec![(work, 0), (blue, 0)])));
    done();
    s.act(Action::Unlabel(blue), &[t]).unwrap();
    assert_eq!((within(&s, blue).len(), within(&s, work).len(), filed()), (0, 1, (Role::Folder, vec![(work, 0), (blue, -1)])));
    s.undo(&undo).unwrap();
    assert_eq!((inbox(&s).len(), within(&s, blue).len(), within(&s, work).len()), (1, 1, 0));
    // Asked for in so many words, the label comes with the archive.
    s.act(Action::Move(tag), &[t]).unwrap();
    assert_eq!((inbox(&s).len(), s.threads(&ThreadQuery::new(View::Archive)).unwrap().threads.len(), within(&s, tag).len()), (0, 1, 1));
    done();

    // What the server has under a label counts, but not over what it has not heard yet.
    let place = |id| s.synced_folders(a).unwrap().into_iter().find(|f| f.id == id).unwrap();
    let id = s.thread(t).unwrap().unwrap().messages[0].message_id.clone();
    assert_eq!(s.labelled(&place(blue), &[(1, id.clone()), (2, "<other@x>".into())].into()).unwrap(), (false, vec![2]));
    assert_eq!(s.labelled(&place(blue), &Default::default()).unwrap(), (true, vec![]));
    s.act(Action::Label(blue), &[t]).unwrap();
    assert_eq!((s.labelled(&place(blue), &Default::default()).unwrap().0, within(&s, blue).len()), (false, 1));

    // The two kinds do not mix up names, and labels have no levels.
    assert_eq!((s.create_label(a, "work").unwrap(), s.create_folder(a, "work").unwrap()), (tag, work));
    let new = s.create_label(a, "Año").unwrap();
    assert!(s.user_folders().unwrap().iter().any(|f| f.id == new && f.kind == Kind::Label && f.path == "Labels/A&APE-o"));
    assert!(s.create_label(a, "a/b").is_err());
    // A label can go although there is mail on it.
    s.delete_folder(blue).unwrap();
    assert!(s.delete_folder(work).is_ok(), "it is empty");
}
#[test]
fn mail_that_a_renumbered_folder_misses_is_waited_for() {
    use ugot_core::store::Lost;
    let s = Store::open_in_memory().unwrap();
    let (a, day) = (account(&s), 24 * 3_600_000);
    let home = folder(&s, a, Role::Inbox);
    s.reset_folder(home.id, 1).unwrap();
    // A folder that is new here misses nothing.
    assert!(s.young(home.id, now_ms()).unwrap() && !s.young(home.id, now_ms() + day).unwrap());
    assert_eq!((s.lost(home.id, now_ms()).unwrap(), s.refilling(a, now_ms()).unwrap()), (Lost::None, false));
    let none = IncomingMessage { message_id: "<1@ugot.local>".into(), ..msg(&s, a, Role::Inbox, "without an id", &[], 20) };
    s.ingest(&none).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "m", &[], 10)).unwrap();
    let ids: Vec<i64> = inbox(&s).iter().map(|t| t.id).collect();
    s.reset_folder(home.id, 2).unwrap();
    assert_eq!((s.lost(home.id, now_ms()).unwrap(), s.refilling(a, now_ms()).unwrap()), (Lost::Waiting, true));
    // Its bytes are a little different now, but it is the same.
    assert_eq!(s.ingest(&IncomingMessage { message_id: "<2@ugot.local>".into(), uid: 1, ..none }).unwrap(), None);
    assert_eq!((inbox(&s).iter().map(|t| t.id).collect::<Vec<_>>(), s.lost(home.id, now_ms()).unwrap()), (ids.clone(), Lost::Waiting));
    // A day alone says nothing, for Ugot may have been closed. Neither do looks in quick succession, nor many in a short time.
    let later = now_ms() + day + 1000;
    for _ in 0..30 { s.looked(home.id, now_ms()).unwrap(); }
    assert_eq!(s.lost(home.id, later).unwrap(), Lost::Waiting);
    for i in 0..10 { assert_eq!(s.lost(home.id, later).unwrap(), Lost::Waiting, "{i}"); s.looked(home.id, later + i * 60_000).unwrap(); }
    assert_eq!((s.lost(home.id, now_ms()).unwrap(), s.lost(home.id, later).unwrap(), s.refilling(a, later).unwrap()), (Lost::Waiting, Lost::Over, false));
    s.drop_unplaced(home.id).unwrap();
    s.give_up(home.id).unwrap();
    assert_eq!(s.lost(home.id, now_ms()).unwrap(), Lost::None);
    assert_eq!(inbox(&s).iter().map(|t| t.id).collect::<Vec<_>>(), ids[..1]);
}
#[test]
fn a_folder_of_the_server_takes_no_mail() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), labels: "Labels/".into() }, false).unwrap();
    s.found_folders(a, &[("Recovered Messages", Kind::Closed), ("Labels/Blue", Kind::Label)].map(|(p, kind)| FoundFolder { path: p.into(), name: p.rsplit('/').next().unwrap().into(), kind })).unwrap();
    let (saved, blue) = (own(&s, a, "Recovered Messages"), own(&s, a, "Blue"));
    s.ingest(&IncomingMessage { folder_id: saved, role: Role::Folder, uid: 7, ..msg(&s, a, Role::Inbox, "r", &[], 10) }).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "m", &[], 20)).unwrap();
    let (kept, new) = (s.search("in:recovered r", None, 9).unwrap().len(), inbox(&s)[0].id);
    assert_eq!((kept, within(&s, saved).len()), (0, 1));
    let t = s.threads(&ThreadQuery { folder: Some(saved), ..ThreadQuery::new(View::Inbox) }).unwrap().threads[0].id;
    assert!(s.act(Action::Move(saved), &[new]).is_err() && s.act(Action::Label(blue), &[t]).is_err() && s.rename_folder(saved, "x").is_err() && s.delete_folder(saved).is_err());
    assert!(s.dirty(a).unwrap().is_empty());
    // Out of it is fine.
    s.act(Action::MoveToInbox, &[t]).unwrap();
    assert_eq!((inbox(&s).len(), within(&s, saved).len()), (2, 0));
}
#[test]
fn a_label_that_was_taken_for_a_folder() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), ..Default::default() }, false).unwrap();
    s.found_folders(a, &[FoundFolder { path: "Labels/Blue".into(), name: "Labels/Blue".into(), kind: Kind::Folder }]).unwrap();
    let blue = own(&s, a, "Labels/Blue");
    s.ingest(&IncomingMessage { folder_id: blue, role: Role::Folder, uid: 7, ..msg(&s, a, Role::Inbox, "m", &[], 10) }).unwrap();
    assert!(s.found_folders(a, &[FoundFolder { path: "Labels/Blue".into(), name: "Blue".into(), kind: Kind::Label }]).unwrap());
    // It is looked for where it really is, and keeps the label.
    assert_eq!((s.adrift(a).unwrap().len(), own(&s, a, "Blue"), within(&s, blue).len()), (1, blue, 1));
    let home = s.folders(a).unwrap().into_iter().find(|f| f.role == Role::Inbox).unwrap();
    s.moved_elsewhere(s.adrift(a).unwrap()[0].id, &home, 3).unwrap();
    assert_eq!((inbox(&s).len(), within(&s, blue).len()), (1, 1));
}

#[test]
fn mail_in_a_folder_is_in_no_other_list_but_is_found() {
    let (s, a) = with_folders(false);
    let acme = own(&s, a, "Clients/Acme");
    let place = s.synced_folders(a).unwrap().into_iter().find(|f| f.id == acme).unwrap();
    s.ingest(&IncomingMessage { folder_id: acme, role: Role::Folder, uid: 7, ..msg(&s, a, Role::Inbox, "f", &[], 10) }).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "i", &[], 20)).unwrap();
    assert_eq!((inbox(&s).len(), s.threads(&ThreadQuery::new(View::Archive)).unwrap().threads.len(), within(&s, acme).len()), (1, 0, 1));
    assert_eq!(s.folder_unread().unwrap(), [(acme, 1)].into());
    let only_unread = || s.threads(&ThreadQuery { folder: Some(acme), unread: Some(vec![]), ..ThreadQuery::new(View::Archive) }).unwrap().threads.len();
    let id = s.search("in:acme", None, 9).unwrap()[0].id;
    assert_eq!((only_unread(), s.search_in("f", None, Some(acme), Some(&[]), 9).unwrap().len()), (1, 1));
    let undo = s.act(Action::MarkRead, &[id]).unwrap();
    assert_eq!(only_unread(), 0);
    s.undo(&undo).unwrap();
    let t = &s.search("in:acme", None, 9).unwrap()[0];
    assert_eq!(t.folders, [acme]);
    assert_eq!((s.search("in:\"Clients/Acme\" is:unread", None, 9).unwrap().len(), s.search("in:nowhere", None, 9).unwrap().len(), s.search_in("is:unread", None, Some(acme), None, 9).unwrap().len(), s.search("is:unread", None, 9).unwrap().len()), (1, 0, 1, 2));
    // The copy in the inbox wins, and one in the archive does not take it out of its folder.
    s.act(Action::Archive, &[t.id]).unwrap();
    assert!(within(&s, acme).is_empty() && s.threads(&ThreadQuery::new(View::Archive)).unwrap().threads.len() == 1);
    let d = &s.dirty(a).unwrap()[0];
    assert_eq!((d.role, d.folder_id, d.uid, d.filed.len()), (Role::Archive, Some(place.id), Some(7), 0));
}

#[test]
fn moving_and_undoing_in_folders() {
    let (s, a) = with_folders(false);
    let (acme, travel) = (own(&s, a, "Clients/Acme"), own(&s, a, "Travel"));
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 10)).unwrap();
    s.ingest(&msg(&s, a, Role::Sent, "2", &["1"], 20)).unwrap();
    let t = inbox(&s)[0].id;
    let roles = |s: &Store| s.thread(t).unwrap().unwrap().messages.iter().map(|m| m.role).collect::<Vec<_>>();
    let undo = s.act(Action::Move(acme), &[t]).unwrap();
    // Your own answer stays in Sent.
    assert_eq!((roles(&s), within(&s, acme).len()), (vec![Role::Folder, Role::Sent], 1));
    s.act(Action::Move(travel), &[t]).unwrap();
    assert_eq!((within(&s, acme).len(), within(&s, travel).len()), (0, 1));
    s.undo(&undo).unwrap();
    assert_eq!((roles(&s), within(&s, travel).len()), (vec![Role::Inbox, Role::Sent], 0));
    // What the server refuses goes back, unless the user has changed his mind meanwhile.
    s.act(Action::Move(travel), &[t]).unwrap();
    let d = s.dirty(a).unwrap().into_iter().find(|d| d.role == Role::Folder).unwrap();
    s.act(Action::Move(acme), &[t]).unwrap();
    assert!(!s.put_back(d.id, d.version).unwrap());
    let d = s.dirty(a).unwrap().into_iter().find(|d| d.role == Role::Folder).unwrap();
    assert!(s.put_back(d.id, d.version).unwrap());
    assert_eq!((inbox(&s).len(), within(&s, acme).len()), (1, 0));
    // Never into another account.
    let b = { let e = Endpoint::new("h", 1, Security::Tls); s.save_account(NewAccount { email: "other@test.dev".into(), name: String::new(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "o") }).unwrap().id };
    s.set_folder_style(b, &ugot_core::folders::FolderStyle { delimiter: "/".into(), prefix: "".into(), ..Default::default() }, false).unwrap();
    let other = s.create_folder(b, "Theirs").unwrap();
    assert!(s.act(Action::Move(other), &[t]).unwrap_err().to_string().contains("another account"));
}

#[test]
fn labels_add_up() {
    let (s, a) = with_folders(true);
    let (acme, travel) = (own(&s, a, "Clients/Acme"), own(&s, a, "Travel"));
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 10)).unwrap();
    let t = inbox(&s)[0].id;
    let filed = |s: &Store| s.dirty(a).unwrap().first().map(|d| d.filed.clone()).unwrap_or_default();
    s.act(Action::Label(travel), &[t]).unwrap();
    assert_eq!((inbox(&s)[0].folders.clone(), filed(&s)), (vec![travel], vec![(travel, 1)]));
    let d = s.dirty(a).unwrap().remove(0);
    s.clear_dirty(d.id, d.version).unwrap();
    // Moving is a label more and the inbox less.
    let undo = s.act(Action::Move(acme), &[t]).unwrap();
    assert!(inbox(&s).is_empty() && within(&s, acme).len() == 1 && within(&s, travel).len() == 1);
    assert_eq!(filed(&s).iter().find(|f| f.0 == acme), Some(&(acme, 1)));
    s.undo(&undo).unwrap();
    // Taken away again, in case the server has it already.
    assert_eq!(filed(&s).iter().find(|f| f.0 == acme), Some(&(acme, -1)));
    assert_eq!(inbox(&s)[0].folders, [travel]);
    s.act(Action::Unlabel(travel), &[t]).unwrap();
    assert!(inbox(&s)[0].folders.is_empty());
    let d = s.dirty(a).unwrap().remove(0);
    s.clear_dirty(d.id, d.version).unwrap();
    s.act(Action::MarkRead, &[t]).unwrap();
    assert!(filed(&s).is_empty());
    // Deleting a label leaves its mail alone.
    s.act(Action::Label(travel), &[t]).unwrap();
    s.delete_folder(travel).unwrap();
    s.folder_done(&s.folder_changes(a).unwrap()[0], "").unwrap();
    assert!(inbox(&s).len() == 1 && s.user_folders().unwrap().iter().all(|f| f.id != travel));
}

#[test]
fn folders_are_made_renamed_and_deleted_with_care() {
    let (s, a) = with_folders(false);
    let (clients, acme) = (own(&s, a, "Clients"), own(&s, a, "Clients/Acme"));
    let paths = |s: &Store| { let mut v: Vec<String> = s.synced_folders(a).unwrap().into_iter().map(|f| f.path).collect(); v.sort(); v };
    // One that exists is used, whatever its capitals, and what is missing is made.
    assert_eq!(s.create_folder(a, " clients / ACME ").unwrap(), acme);
    let new = s.create_folder(a, "Clients/Año/2026").unwrap();
    assert_eq!(s.folder_changes(a).unwrap().iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["Clients.A&APE-o", "Clients.A&APE-o.2026"]);
    for bad in ["", "a//b", "a.b", "x*", &"x".repeat(61)] { assert!(s.create_folder(a, bad).is_err(), "{bad}"); }
    for f in s.folder_changes(a).unwrap() { s.folder_done(&f, &f.path).unwrap(); }
    // The server goes on calling it by the old name until it has the new one.
    s.rename_folder(clients, "Customers").unwrap();
    s.rename_folder(new, "2027").unwrap();
    assert_eq!(own(&s, a, "Customers/Año/2027"), new);
    assert!(paths(&s).contains(&"Clients.Acme".to_string()) && s.rename_folder(clients, "travel").is_err());
    let c = s.folder_changes(a).unwrap();
    assert_eq!((c[0].was.as_str(), c[0].path.as_str(), c.len()), ("Clients", "Customers", 2));
    s.folder_done(&c[0], &c[0].path).unwrap();
    assert_eq!(paths(&s), ["Customers", "Customers.A&APE-o", "Customers.A&APE-o.2026", "Customers.Acme", "Travel"]);
    let c = s.folder_changes(a).unwrap();
    assert_eq!((c[0].was.as_str(), c[0].path.as_str(), c.len()), ("Customers.A&APE-o.2026", "Customers.A&APE-o.2027", 1));
    s.folder_refused(&c[0]).unwrap();
    assert_eq!((own(&s, a, "Customers/Año/2026"), s.folder_changes(a).unwrap().len()), (new, 0));
    s.rename_folder(clients, "Clients").unwrap();
    s.folder_refused(&s.folder_changes(a).unwrap()[0]).unwrap();
    assert_eq!((own(&s, a, "Customers/Acme"), paths(&s).len()), (acme, 5));
    // Only an empty one can go.
    assert!(s.delete_folder(clients).unwrap_err().to_string().contains("folders in it"));
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 10)).unwrap();
    s.act(Action::Move(acme), &[inbox(&s)[0].id]).unwrap();
    assert!(s.delete_folder(acme).unwrap_err().to_string().contains("not empty"));
    s.delete_folder(new).unwrap();
    assert!(s.user_folders().unwrap().iter().all(|f| f.id != new));
    s.folder_refused(&s.folder_changes(a).unwrap()[0]).unwrap();
    assert_eq!(own(&s, a, "Customers/Año/2026"), new);
    // A folder the server will not make takes its mail back to where that is.
    let t = s.search("in:acme", None, 9).unwrap()[0].id;
    let odd = s.create_folder(a, "Odd/Deep").unwrap();
    s.act(Action::Move(odd), &[t]).unwrap();
    s.folder_refused(&s.folder_changes(a).unwrap()[0]).unwrap();
    assert!(inbox(&s).len() == 1 && s.folder_changes(a).unwrap().is_empty());
}

#[test]
fn knows_people() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let bo = |id: &str, date, bcc: Vec<Address>| IncomingMessage { to: vec![Address::new("Bo", "Bo@people.dev")], cc: vec![Address::new("Ana", "ana@people.dev")], bcc, ..msg(&s, a, Role::Sent, id, &[], date) };
    let now = now_ms();
    s.ingest(&IncomingMessage { attachments: vec![Attachment { part: "2".into(), filename: "a.pdf".into(), mime: "application/pdf".into(), size: 9 }], ..msg(&s, a, Role::Inbox, "1", &[], now - 9000) }).unwrap();
    for i in 0..3 { s.ingest(&bo(&format!("s{i}"), now - 5000 + i, vec![])).unwrap(); }
    s.ingest(&bo("old", 1000, vec![Address::new("Cy", "cy@people.dev")])).unwrap();
    let p = s.person("ANA@people.dev").unwrap();
    assert_eq!((p.wrote, p.received, p.first, p.last, p.recent.len(), p.shown(), p.files[0].filename.as_str()), (4, 1, Some(1000), Some(now - 4998), 5, "Ana", "a.pdf"));
    assert_eq!(s.person("cy@people.dev").unwrap().wrote, 1);
    assert_eq!(s.person("nobody@people.dev").unwrap().shown(), "nobody@people.dev");
    let with = |q: &str| s.search(q, None, 50).unwrap().len();
    assert_eq!((with("with:ana@people.dev"), with("with:cy@people.dev"), with("with:na@people.dev"), with("is:vip")), (5, 1, 0, 0));
    // Lately counts: Cy was written to once, long ago; a name of the user's own is found and shown, never sent on.
    s.ingest(&IncomingMessage { to: vec![Address::new("Zed", "zed@people.dev")], ..msg(&s, a, Role::Sent, "z", &[], now) }).unwrap();
    assert_eq!(s.contacts("people", 9).unwrap().iter().map(|a| a.email.split('@').next().unwrap().to_string()).collect::<Vec<_>>(), ["ana", "bo", "zed", "cy"]);
    s.rename_person("Ana@people.dev", " Boss ").unwrap();
    s.set_vip("ana@people.dev", true).unwrap();
    assert_eq!((s.contacts("boss", 9).unwrap()[0].email.as_str(), with("is:vip")), ("ana@people.dev", 1));
    let t = inbox(&s).remove(0);
    assert_eq!((t.senders[0].as_str(), s.thread(t.id).unwrap().unwrap().messages[0].from.name.as_str()), ("Boss", "Ana"));
    assert_eq!(s.known_as(["ANA@people.dev", "bo@people.dev"].into_iter()).unwrap().into_iter().collect::<Vec<_>>(), [("ana@people.dev".to_string(), ("Boss".to_string(), true))]);
}

#[test]
fn remembers_blind_copies() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let d = Draft { account_id: a, to: vec!["bo@people.dev".into()], bcc: vec!["cy@people.dev".into()], subject: "Plan".into(), ..Default::default() };
    let send = |s: &Store, d: &Draft| { let id = s.enqueue(d, 0).unwrap(); let m = s.outbox().unwrap().remove(0).message_id; s.sent(id).unwrap(); m };
    let copy = |id: &str, role, bcc: Vec<Address>| { let m = IncomingMessage { message_id: id.into(), subject: "Plan".into(), bcc, ..msg(&s, a, role, "x", &[], now_ms()) }; let id = s.ingest(&m).unwrap().unwrap(); s.message(id).unwrap().unwrap() };
    let emails = |m: &Message| m.bcc.as_ref().map(|b| b.iter().map(|a| a.email.clone()).collect::<Vec<_>>());
    let m = copy(&send(&s, &d), Role::Sent, vec![]);
    assert_eq!((emails(&m), s.person("cy@people.dev").unwrap().wrote), (Some(vec!["cy@people.dev".into()]), 1));
    // From another program the header tells, also that there is none. One of ours from before this was kept: nobody knows.
    assert_eq!(emails(&copy("<other@x>", Role::Sent, vec![Address::new("", "di@people.dev")])), Some(vec!["di@people.dev".into()]));
    assert_eq!(emails(&copy("<plain@x>", Role::Sent, vec![])), Some(vec![]));
    let old = copy("<0123456789abcdef0123456789abcdef@test.dev>", Role::Sent, vec![]);
    assert_eq!((emails(&old), emails(&copy("<in@x>", Role::Inbox, vec![]))), (None, None));
    s.set_bcc(old.id, &[Address::new("", "ed@people.dev")]).unwrap();
    assert_eq!(emails(&s.message(old.id).unwrap().unwrap()), Some(vec!["ed@people.dev".into()]));
}

/// Outlook renames what it sends.
#[test]
fn finds_blind_copies_under_another_id() {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: "me@outlook.com".into(), name: "".into(), provider: Provider::Microsoft, auth: AuthKind::OAuth, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(a, "Sent", Role::Sent).unwrap();
    let id = s.enqueue(&Draft { account_id: a, to: vec!["bo@people.dev".into()], bcc: vec!["cy@people.dev".into()], subject: "Plan".into(), ..Default::default() }, 0).unwrap();
    s.sent(id).unwrap();
    let copy = |id: &str, subject: &str| { let id = s.ingest(&IncomingMessage { subject: subject.into(), ..msg(&s, a, Role::Sent, id, &[], now_ms()) }).unwrap().unwrap(); s.message(id).unwrap().unwrap().bcc.unwrap().len() };
    assert_eq!((copy("1", "Other"), copy("2", "Plan"), copy("3", "Plan")), (0, 1, 0));
}

fn titles(s: &Store, v: View) -> Vec<String> { s.threads(&ThreadQuery::new(v)).unwrap().threads.into_iter().map(|t| t.subject).collect() }

#[test]
fn spam_is_in_its_own_list_and_nowhere_else() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.add_folder(a, "Junk", Role::Spam).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    // Forged to look like an answer to real mail.
    s.ingest(&IncomingMessage { from: Address::new("Prince", "prince@spam.dev"), flagged: true, ..msg(&s, a, Role::Spam, "2", &["1"], 2) }).unwrap();
    let id = inbox(&s)[0].id;
    assert_eq!((inbox(&s)[0].count, s.thread(id).unwrap().unwrap().messages.len(), s.thread_in(id, View::Spam).unwrap().unwrap().messages.len()), (1, 1, 1));
    assert_eq!((titles(&s, View::Spam), titles(&s, View::Starred), s.contacts("prince", 5).unwrap()), (vec!["Subject 2".to_string()], vec![], vec![]));
    let found = |q: &str| s.search(q, None, 9).unwrap().into_iter().map(|t| t.subject).collect::<Vec<_>>();
    assert_eq!((found("subject:2"), found("in:spam"), found("in:spam noon")), (vec![], vec!["Subject 2".to_string()], vec!["Subject 2".to_string()]));

    // Reported and taken back. What you wrote yourself is never spam.
    s.ingest(&msg(&s, a, Role::Sent, "3", &["1"], 3)).unwrap();
    let u = s.act(Action::Spam, &[id]).unwrap();
    assert_eq!((inbox(&s).len(), titles(&s, View::Spam).len(), titles(&s, View::Sent).len()), (0, 1, 1));
    s.undo(&u).unwrap();
    assert_eq!((inbox(&s).len(), s.thread_in(id, View::Spam).unwrap().unwrap().messages.len()), (1, 1));
    s.act(Action::NotSpam, &[id]).unwrap();
    assert_eq!((titles(&s, View::Spam).len(), s.thread(id).unwrap().unwrap().messages.len()), (0, 3));
}

#[test]
fn one_message_is_deleted_and_restored_without_the_others() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let first = s.ingest(&msg(&s, a, Role::Archive, "1", &[], 1)).unwrap().unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "2", &["1"], 2)).unwrap();
    let id = inbox(&s)[0].id;
    let u = s.trash_messages(&[first]).unwrap();
    assert_eq!((s.thread(id).unwrap().unwrap().messages.len(), titles(&s, View::Trash)), (1, vec!["Subject 1".to_string()]));
    s.undo(&u).unwrap();
    assert!(titles(&s, View::Trash).is_empty() && s.message(first).unwrap().unwrap().role == Role::Archive);
    s.trash_messages(&[first]).unwrap();
    s.act(Action::Archive, &[id]).unwrap();
    // Taking the rest out of the archive leaves it in the bin.
    s.act(Action::MoveToInbox, &[id]).unwrap();
    assert_eq!(s.message(first).unwrap().unwrap().role, Role::Trash);
    s.act(Action::Restore, &[id]).unwrap();
    assert_eq!(s.message(first).unwrap().unwrap().role, Role::Inbox);
}

#[test]
fn only_what_is_in_trash_or_spam_is_deleted_for_good() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let keep = s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap().unwrap();
    let old = s.ingest(&msg(&s, a, Role::Inbox, "2", &[], 2)).unwrap().unwrap();
    let u = s.trash_messages(&[old]).unwrap();
    assert_eq!(s.discarded(View::Trash, None, None).unwrap(), (vec![old], 1));
    assert_eq!((s.discarded(View::Trash, Some(&[]), None).unwrap().1, s.discarded(View::Inbox, None, None).unwrap().1), (0, 0));
    assert_eq!(s.purge(&[keep, old]).unwrap(), 1);
    assert!(titles(&s, View::Trash).is_empty() && s.search("in:trash", None, 9).unwrap().is_empty() && inbox(&s).len() == 1);
    // There is no way back, and it waits until the server has done it.
    s.undo(&u).unwrap();
    let d = s.dirty(a).unwrap();
    assert_eq!((d.len(), d[0].role), (1, Role::Gone));
    s.clear_dirty(old, d[0].version).unwrap();
    assert_eq!(s.dirty(a).unwrap().len(), 1);
    // The copy still on the server does not bring it back.
    s.ingest(&msg(&s, a, Role::Inbox, "2", &[], 2)).unwrap();
    assert_eq!(inbox(&s).len(), 1);
    // Unless it had reached the bin there, and another app took it out. Whether its number is still known makes no difference.
    let bin = s.folders(a).unwrap().into_iter().find(|f| f.role == Role::Trash).unwrap().id;
    for uid in [Some(7), None] {
        let id = s.ingest(&msg(&s, a, Role::Trash, &format!("r{uid:?}"), &[], 3)).unwrap().unwrap();
        s.purge(&[id]).unwrap();
        s.set_position(id, bin, uid).unwrap();
        s.ingest(&msg(&s, a, Role::Inbox, &format!("r{uid:?}"), &[], 3)).unwrap();
        assert_eq!((s.message(id).unwrap().unwrap().role, s.dirty(a).unwrap().len()), (Role::Inbox, 1), "{uid:?}");
    }
    s.purged(old).unwrap();
    s.purged(keep).unwrap();
    assert!(s.message(old).unwrap().is_none() && s.message(keep).unwrap().is_some());
}

/// One mail of a conversation is deleted for good, and the server has not heard of it yet. Whatever is done with the conversation, that one stays deleted.
#[test]
fn what_was_deleted_for_good_does_not_come_back_with_its_conversation() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), labels: "Labels/".into() }, false).unwrap();
    s.found_folders(a, &[("Folders/Work", "Work", Kind::Folder), ("Labels/Blue", "Blue", Kind::Label)].map(|(p, n, kind)| FoundFolder { path: p.into(), name: n.into(), kind })).unwrap();
    let of = |name: &str| s.user_folders().unwrap().into_iter().find(|f| f.name == name).unwrap().id;
    let (work, blue) = (of("Work"), of("Blue"));
    for (i, action) in [Action::Move(work), Action::Label(blue), Action::Unlabel(blue), Action::Archive, Action::MoveToInbox, Action::Trash, Action::Restore, Action::Spam, Action::NotSpam, Action::MarkRead, Action::Star].into_iter().enumerate() {
        for (n, role) in [Role::Inbox, Role::Sent].into_iter().enumerate() {
            let id = |k: &str| format!("{k}{i}{n}");
            let gone = s.ingest(&msg(&s, a, Role::Inbox, &id("g"), &[], 1)).unwrap().unwrap();
            let left = s.ingest(&msg(&s, a, role, &id("l"), &[&id("g")], 2)).unwrap().unwrap();
            s.trash_messages(&[gone]).unwrap();
            assert_eq!(s.purge(&[gone]).unwrap(), 1);
            let undo = s.act(action, &[s.message(left).unwrap().unwrap().thread_id]).unwrap();
            let is = |when: &str| { let d = s.dirty(a).unwrap().into_iter().find(|d| d.id == gone).unwrap(); assert_eq!((d.role, d.filed.len()), (Role::Gone, 0), "{action:?}, the other is in {role:?}, {when}"); };
            is("done");
            // What is left goes where it would go if the other had never been.
            if matches!(action, Action::Move(_)) { assert_eq!(s.message(left).unwrap().unwrap().role, Role::Folder, "{role:?}"); }
            s.undo(&undo).unwrap();
            is("undone");
            assert_eq!(s.message(left).unwrap().unwrap().role, role);
        }
    }
}

#[test]
fn blocked_senders_and_muted_conversations_skip_the_inbox() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let arrive = |m: &IncomingMessage| { let id = s.ingest(m).unwrap().unwrap(); s.announce(id).unwrap(); s.message(id).unwrap().unwrap().role };
    let from = |id: &str, who: &str, refs: &[&str], date| IncomingMessage { from: Address::new("", who), category: Some(Category::Primary), ..msg(&s, a, Role::Inbox, id, refs, date) };
    assert_eq!(arrive(&from("1", "pest@x.dev", &[], 1)), Role::Inbox);
    assert!(s.block("me@test.dev", Role::Trash).is_err() && s.block("nonsense", Role::Trash).is_err() && s.block("pest@x.dev", Role::Inbox).is_err());
    s.block(" Pest@x.dev", Role::Trash).unwrap();
    let mut events = s.subscribe();
    assert_eq!((arrive(&from("2", "PEST@x.dev", &[], 2)), inbox(&s).len()), (Role::Trash, 1));
    let news = |events: &mut tokio::sync::broadcast::Receiver<Event>| std::iter::from_fn(|| events.try_recv().ok()).filter(|e| matches!(e, Event::NewMail { .. })).count();
    assert_eq!((news(&mut events), s.dirty(a).unwrap().len()), (0, 1));
    s.block("pest@x.dev", Role::Spam).unwrap();
    assert_eq!((arrive(&from("3", "pest@x.dev", &[], 3)), s.blocked().unwrap().len()), (Role::Spam, 1));
    s.unblock("pest@x.dev").unwrap();
    assert_eq!(arrive(&from("4", "pest@x.dev", &[], 4)), Role::Inbox);

    arrive(&from("5", "ana@x.dev", &[], 5));
    let id = inbox(&s)[0].id;
    let u = s.act(Action::Mute, &[id]).unwrap();
    assert!(inbox(&s)[0].muted);
    news(&mut events);
    assert_eq!((arrive(&from("6", "bo@x.dev", &["5"], 6)), news(&mut events)), (Role::Archive, 0));
    s.undo(&u).unwrap();
    assert_eq!((arrive(&from("7", "bo@x.dev", &["5"], 7)), news(&mut events)), (Role::Inbox, 1));
}

/// Review of `bridge`, fails: two messages without an id that a program sent in the same second, after their server wrote them anew.
/// The number of one is given to the other, so what is then done to one happens to the other.
#[test]
fn review_twins_without_an_id_are_not_mixed_up() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let home = folder(&s, a, Role::Inbox);
    s.reset_folder(home.id, 1).unwrap();
    let base = msg(&s, a, Role::Inbox, "Backup report", &[], 10);
    let twin = |id: &str, uid, text: &str| IncomingMessage { message_id: format!("<{id}@ugot.local>"), uid, text: text.into(), ..base.clone() };
    s.ingest(&twin("a1", 1, "disk one")).unwrap();
    s.ingest(&twin("b1", 2, "disk two")).unwrap();
    s.reset_folder(home.id, 2).unwrap();
    s.ingest(&twin("b2", 7, "disk two")).unwrap();
    s.ingest(&twin("a2", 8, "disk one")).unwrap();
    for t in inbox(&s) { for m in s.thread(t.id).unwrap().unwrap().messages {
        let uid = s.location(m.id).unwrap().unwrap().1;
        assert_eq!(uid, if m.text.contains("disk two") { 7 } else { 8 }, "{}", m.text);
    } }
}

/// What a server is taken for can change. A label that turns out to be a folder keeps the mail that is really in it, and only that.
#[test]
fn a_folder_that_was_taken_for_a_label() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let style = |labels: &str| s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "".into(), labels: labels.into() }, false).unwrap();
    let found = |kind| s.found_folders(a, &[FoundFolder { path: "Folders/Work".into(), name: "Folders/Work".into(), kind: Kind::Folder }, FoundFolder { path: "Labels/Blue".into(), name: "Labels/Blue".into(), kind }]).unwrap();
    style("Labels/");
    found(Kind::Label);
    let (work, blue) = (own(&s, a, "Folders/Work"), own(&s, a, "Labels/Blue"));
    for (i, id) in ["in", "moving"].iter().enumerate() { s.ingest(&IncomingMessage { folder_id: blue, role: Role::Folder, uid: 7 + i as u32, ..msg(&s, a, Role::Inbox, id, &[], 10) }).unwrap(); }
    s.ingest(&msg(&s, a, Role::Inbox, "elsewhere", &[], 20)).unwrap();
    s.act(Action::Label(blue), &[inbox(&s)[0].id]).unwrap();
    let moving = s.search("subject:moving", None, 2).unwrap()[0].id;
    s.act(Action::Move(work), &[moving]).unwrap();
    style("");
    assert!(found(Kind::Folder));
    assert_eq!((within(&s, blue).len(), within(&s, work).len(), inbox(&s).len()), (1, 1, 1));
    let m = s.dirty(a).unwrap().into_iter().find(|m| m.folder_id == Some(blue)).unwrap();
    assert_eq!((m.role, m.filed), (Role::Folder, vec![(work, 0)]));
    assert!(s.delete_folder(blue).is_err() && s.labels(a).unwrap().is_empty());
}
/// Bridge without its cache lists its folders one by one. Until it has them again, nothing known only here is lost, and none can be deleted.
#[test]
fn a_folder_that_is_missing_for_a_moment() {
    use ugot_core::folders::{FolderStyle, FoundFolder, Kind};
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.set_folder_style(a, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), labels: "Labels/".into() }, false).unwrap();
    let all = [("Folders/Work", Kind::Folder), ("Folders/Empty", Kind::Folder), ("Labels/Blue", Kind::Label)].map(|(p, kind)| FoundFolder { path: p.into(), name: p.rsplit('/').next().unwrap().into(), kind });
    s.found_folders(a, &all).unwrap();
    let (work, blue) = (own(&s, a, "Work"), own(&s, a, "Blue"));
    s.ingest(&IncomingMessage { folder_id: work, role: Role::Folder, uid: 7, ..msg(&s, a, Role::Inbox, "w", &[], 10) }).unwrap();
    let first = || s.threads(&ThreadQuery { folder: Some(work), ..ThreadQuery::new(View::Inbox) }).unwrap().threads[0].id;
    let t = first();
    s.act(Action::Snooze(now_ms() + 3_600_000), &[t]).unwrap();
    s.act(Action::Mute, &[t]).unwrap();
    s.act(Action::Label(blue), &[t]).unwrap();
    assert!(s.found_folders(a, &[]).unwrap() && !s.found_folders(a, &[]).unwrap());
    assert!(s.user_folders().unwrap().is_empty() && s.synced_folders(a).unwrap().is_empty() && s.refilling(a, now_ms()).unwrap());
    assert!(s.create_folder(a, "Work").is_err());
    assert_eq!(s.dirty(a).unwrap()[0].filed, [(work, 0), (blue, 1)]);
    s.found_folders(a, &all).unwrap();
    assert_eq!((own(&s, a, "Work"), own(&s, a, "Blue"), first()), (work, blue, t));
    assert_eq!(s.threads(&ThreadQuery::new(View::Snoozed)).unwrap().threads.len(), 1);
    assert!(s.refilling(a, now_ms()).unwrap() && s.delete_folder(own(&s, a, "Empty")).is_err());
}

/// A laptop that sleeps now and then has a new session each time. What is missing for good must be given up some day, or deletions wait and folders stay for ever.
#[test]
fn review2_waiting_ends_although_no_session_lasts_long() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    let f = folder(&s, a, Role::Inbox);
    s.reset_folder(f.id, 1).unwrap();
    s.ingest(&msg(&s, a, Role::Inbox, "gone", &[], 10)).unwrap();
    s.reset_folder(f.id, 2).unwrap();
    let (start, minute) = (now_ms(), 60_000);
    // Thirty days with six sessions a day of eighty minutes. A folder of the user is read again every ten minutes, and only once an hour where the server has CONDSTORE.
    for session in 0..180 {
        s.look_anew(a).unwrap();
        for look in 0..9 { s.looked(f.id, start + (session * 240 + look * 10) * minute).unwrap(); }
    }
    let end = start + 30 * 24 * 60 * minute;
    assert!(!s.refilling(a, end).unwrap());
}

/// Mail to oneself is in Sent as well. When it is thrown away, the copy there does not take its place.
#[test]
fn the_copy_in_sent_is_not_thrown_away_instead() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s);
    s.ingest(&msg(&s, a, Role::Inbox, "1", &[], 1)).unwrap();
    s.act(Action::Trash, &[inbox(&s)[0].id]).unwrap();
    let place = s.dirty(a).unwrap()[0].folder_id;
    s.ingest(&msg(&s, a, Role::Sent, "1", &[], 1)).unwrap();
    let d = s.dirty(a).unwrap();
    assert_eq!((d.len(), d[0].folder_id, d[0].role), (1, place, Role::Trash));
}

#[test]
fn says_what_is_lost_with_an_account() {
    let s = Store::open_in_memory().unwrap();
    for (n, protocol) in [Protocol::Pop, Protocol::Imap, Protocol::Jmap].into_iter().enumerate() {
        let e = Endpoint::new("h", 1, Security::Tls);
        let email = format!("me{n}@x.dev");
        let a = s.save_account(NewAccount { email: email.clone(), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings { protocol, ..ServerSettings::imap(e.clone(), e, "me") } }).unwrap().id;
        for r in &Role::NEEDED { s.add_folder(a, r.as_str(), *r).unwrap(); }
        assert_eq!(s.lost_with_account(a).unwrap(), None);
        // One from somebody, three from here: one of them archived since, and one that was sent to oneself and has arrived.
        s.ingest(&msg(&s, a, Role::Inbox, "in", &[], 1)).unwrap();
        for (id, to_self) in [("s1", false), ("s2", false), ("s3", true)] {
            let m = s.ingest(&IncomingMessage { from: Address::new("", &email), ..msg(&s, a, Role::Sent, id, &[], 2) }).unwrap().unwrap();
            if to_self { s.link_remote(a, "9", Some(m)).unwrap() }
            if id == "s2" { let t = s.message(m).unwrap().unwrap().thread_id; s.act(Action::Archive, &[t]).unwrap(); }
        }
        assert_eq!(s.lost_with_account(a).unwrap(), (n == 0).then(|| "Only Ugot has this, so it is lost too: 2 sent messages.".to_string()), "{n}");
        let d = Draft { account_id: a, to: vec!["ana@people.dev".into()], ..Draft::default() };
        s.save_draft(&d).unwrap();
        s.enqueue(&d, 100).unwrap();
        s.schedule(&d, now_ms() + 86_400_000).unwrap();
        let sent = if n == 0 { "2 sent messages, " } else { "" };
        assert_eq!(s.lost_with_account(a).unwrap().unwrap(), format!("Only Ugot has this, so it is lost too: {sent}1 draft, 2 messages waiting to be sent."), "{n}");
        // Its copy for Sent is still only here.
        let (id, more) = (s.outbox().unwrap().iter().find(|o| o.draft.account_id == a).unwrap().id, "1 message waiting to be sent, 1 copy of a sent message that is not in Sent yet.");
        s.sent_unfiled(id, b"Subject: x\r\n\r\nHello").unwrap();
        assert_eq!(s.lost_with_account(a).unwrap().unwrap(), format!("Only Ugot has this, so it is lost too: {sent}1 draft, {more}"), "{n}");
    }
}

/// What counts is how long it has been in the trash, not how old the mail is.
#[test]
fn old_mail_thrown_away_today_stays_in_the_trash_for_a_month() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let s = Store::open(&path, &[7; 32]).unwrap();
    let day = 86_400_000;
    let e = Endpoint::new("h", 1, Security::Tls);
    let pop = s.save_account(NewAccount { email: "pop@test.dev".into(), name: "Pop".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings { protocol: Protocol::Pop, ..ServerSettings::imap(e.clone(), e, "pop") } }).unwrap().id;
    for r in &Role::NEEDED { s.add_folder(pop, r.as_str(), *r).unwrap(); }
    let a = account(&s);
    s.add_folder(a, "Spam", Role::Spam).unwrap();
    let old = now_ms() - 60 * day;
    let mut ids = vec![];
    for (account, role, id) in [(a, Role::Inbox, "thrown"), (a, Role::Inbox, "back"), (a, Role::Inbox, "again"), (a, Role::Inbox, "elsewhere"), (a, Role::Spam, "spam"), (pop, Role::Sent, "sent"), (pop, Role::Inbox, "here")] {
        ids.push(s.ingest(&IncomingMessage { uid: ids.len() as u32 + 1, ..msg(&s, account, role, id, &[], old) }).unwrap().unwrap());
    }
    let thread = |i: usize| s.message(ids[i]).unwrap().unwrap().thread_id;
    let left = || ids.iter().map(|i| s.message(*i).unwrap().is_some()).collect::<Vec<_>>();
    // Days pass in the trash, for all that are there.
    let later = |days: i64| {
        rusqlite::Connection::open(&path).unwrap().execute_batch(&format!("PRAGMA key = \"x'{}'\"; UPDATE messages SET binned_at = binned_at - {};", "07".repeat(32), days * day)).unwrap();
        s.prune().unwrap();
    };
    let undo = s.act(Action::Trash, &[thread(1)]).unwrap();
    s.act(Action::Trash, &[thread(0), thread(2), thread(5), thread(6)]).unwrap();
    for d in s.dirty(a).unwrap() { s.clear_dirty(d.id, d.version).unwrap(); }
    s.moved_elsewhere(ids[3], &folder(&s, a, Role::Trash), 9).unwrap();
    s.prune().unwrap();
    assert_eq!(left(), [true; 7]);
    later(29);
    assert_eq!(left(), [true; 7]);
    // Taken back it counts no more, and thrown away once more it counts from then.
    s.undo(&undo).unwrap();
    s.act(Action::Restore, &[thread(2)]).unwrap();
    s.act(Action::Trash, &[thread(2)]).unwrap();
    for d in s.dirty(a).unwrap() { s.clear_dirty(d.id, d.version).unwrap(); }
    // A pass that sees it where it is does not begin anew.
    s.ingest(&IncomingMessage { uid: 1, ..msg(&s, a, Role::Trash, "thrown", &[], old) }).unwrap();
    later(2);
    assert_eq!(left(), [false, true, true, false, false, true, true]);
    later(400);
    assert_eq!(left(), [false, true, false, false, false, true, true]);
}

/// What came over POP and was thrown away is nowhere else. So it is not cleared away either when the account goes to an IMAP server.
#[test]
fn what_pop_left_in_the_trash_outlives_a_change_of_servers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let s = Store::open(&path, &[7; 32]).unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let save = |protocol| s.save_account(NewAccount { email: "pop@test.dev".into(), name: "Pop".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings { protocol, ..ServerSettings::imap(e.clone(), e.clone(), "pop") } }).unwrap().id;
    let a = save(Protocol::Pop);
    for r in &Role::NEEDED { s.add_folder(a, r.as_str(), *r).unwrap(); }
    let ids: Vec<i64> = ["one", "two"].iter().enumerate().map(|(i, id)| s.ingest(&IncomingMessage { uid: i as u32, ..msg(&s, a, Role::Inbox, id, &[], now_ms()) }).unwrap().unwrap()).collect();
    for id in &ids { s.act(Action::Trash, &[s.message(*id).unwrap().unwrap().thread_id]).unwrap(); }
    assert_eq!(save(Protocol::Imap), a);
    for r in &Role::NEEDED { s.add_folder(a, r.as_str(), *r).unwrap(); }
    // One of them is on the new server as well.
    s.ingest(&IncomingMessage { uid: 5, ..msg(&s, a, Role::Trash, "two", &[], now_ms()) }).unwrap();
    for d in s.dirty(a).unwrap() { s.clear_dirty(d.id, d.version).unwrap(); }
    rusqlite::Connection::open(&path).unwrap().execute_batch(&format!("PRAGMA key = \"x'{}'\"; UPDATE messages SET binned_at = binned_at - {};", "07".repeat(32), 40 * 86_400_000i64)).unwrap();
    s.prune().unwrap();
    assert_eq!(ids.iter().map(|i| s.message(*i).unwrap().is_some()).collect::<Vec<_>>(), [true, false]);
}

/// After a change of servers a mail with the id of a sent one turns up. The only copy of what was sent goes only for the same mail with the same files.
#[test]
fn the_only_copy_of_sent_mail_is_not_given_up_for_another() {
    for (to, pop) in [(Protocol::Imap, false), (Protocol::Pop, true)] {
        let s = Store::open_in_memory().unwrap();
        let a = account(&s);
        let file = |name: &str, part: &str| Attachment { filename: name.into(), part: part.into(), mime: "text/plain".into(), size: 5 };
        let sent = IncomingMessage { attachments: vec![file("contract.txt", "1")], ..msg(&s, a, Role::Sent, "1", &[], 1) };
        let id = s.ingest(&sent).unwrap().unwrap();
        s.keep_source(id, b"signed").unwrap();
        let e = Endpoint::new("other", 1, Security::Tls);
        s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings { protocol: to, ..ServerSettings::imap(e.clone(), e, "me") } }).unwrap();
        for (p, r) in [("INBOX", Role::Inbox), ("Sent", Role::Sent)] { s.add_folder(a, p, r).unwrap(); }
        let kept = |s: &Store| (s.source(id).unwrap().is_some(), s.message(id).unwrap().unwrap().attachments[0].clone());
        let unplaced = |s: &Store| s.set_position(id, folder(s, a, Role::Inbox).id, None).unwrap();
        // Of somebody else, then from here but without the file.
        s.ingest(&IncomingMessage { from: Address::new("", "eve@evil.dev"), attachments: vec![file("evil.txt", "2")], ..msg(&s, a, Role::Inbox, "1", &[], 1) }).unwrap();
        assert_eq!(kept(&s), (true, file("contract.txt", "1")));
        unplaced(&s);
        s.ingest(&IncomingMessage { folder_id: folder(&s, a, Role::Sent).id, attachments: vec![], ..sent.clone() }).unwrap();
        assert_eq!(kept(&s), (true, file("contract.txt", "1")));
        unplaced(&s);
        s.ingest(&IncomingMessage { folder_id: folder(&s, a, Role::Sent).id, attachments: vec![file("contract.txt", "2")], ..sent.clone() }).unwrap();
        assert_eq!(kept(&s), if pop { (true, file("contract.txt", "1")) } else { (false, file("contract.txt", "2")) });
    }
}
