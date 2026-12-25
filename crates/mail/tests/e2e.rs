//! The engine against a real IMAP server, SMTP server and token endpoint (tests/fixture).

use ugot_core::{actions::Action, *};
use ugot_mail::{Certificate, CertificateProblem, Config, Engine, Error, Login, OAuthClient, Refused, Service, Services};
use futures_executor::block_on;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, Once},
    time::{Duration, Instant},
};

const FULL: &[&str] = &["ID", "IDLE", "SPECIAL-USE", "UIDPLUS", "MOVE", "UNSELECT", "ENABLE", "LITERALPLUS", "SASL-IR", "AUTH-PLAIN", "XOAUTH2"];

fn login(password: &str, settings: ServerSettings) -> Login { Login { email: "Me@test.dev".into(), name: "Jay".into(), password: password.into(), outgoing_password: None, settings } }

fn why(e: Option<Error>) -> String { e.map(|e| e.to_string()).unwrap_or_default() }

fn date(hours_ago: f64) -> String { mail_parser::DateTime::from_timestamp((now_ms() - (hours_ago * 3.6e6) as i64) / 1000).to_rfc822() }

struct Mail { id: &'static str, from: &'static str, subject: &'static str, body: String, refs: &'static str, extra: String, hours: f64 }
fn mail(id: &'static str, from: &'static str, subject: &'static str, hours: f64) -> Mail { Mail { id, from, subject, body: "Hello".into(), refs: "", extra: "Content-Type: text/plain; charset=utf-8".into(), hours } }
impl Mail {
    fn body(self, b: &str) -> Self { Mail { body: b.into(), ..self } }
    fn refs(self, refs: &'static str) -> Self { Mail { refs, ..self } }
    fn extra(self, e: &str) -> Self { Mail { extra: e.into(), ..self } }
    /// Each byte as one char, the way JSON carries it to the fixture.
    fn raw(&self) -> String {
        let mut s = format!("From: {}\r\nTo: Jay <me@test.dev>\r\nSubject: {}\r\nMessage-ID: <{}@x>\r\nDate: {}\r\n", self.from, self.subject, self.id, date(self.hours));
        if let Some(last) = self.refs.split(' ').next_back().filter(|r| !r.is_empty()) { s += &format!("References: {}\r\nIn-Reply-To: {last}\r\n", self.refs); }
        s += &format!("{}\r\n\r\n{}", self.extra, self.body);
        s.bytes().map(char::from).collect()
    }
    fn stored(&self) -> Value { json!({ "raw": self.raw(), "internaldate": date(self.hours) }) }
}
fn sale(id: &'static str, subject: &'static str, h: f64) -> Mail { mail(id, "Shop <news@shop.dev>", subject, h).extra("List-Unsubscribe: <https://shop.dev/u>") }
fn invoice() -> Mail {
    mail("f1", "Bo <bo@people.dev>", "Invoice", 1.0).extra("MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B")
        .body("--B\r\nContent-Type: text/plain\r\n\r\nSee the invoice\r\n--B\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\nContent-Disposition: attachment; filename=\"invoice.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nUERGREFUQQ==\r\n--B--\r\n")
}
fn usual() -> Vec<Mail> {
    vec![
        mail("a2", "Ana <ana@people.dev>", "Re: Lunch", 3.0).refs("<a1@x>").body("Second"),
        mail("a1", "Ana <ana@people.dev>", "Lunch", 4.0).body("First, café?"),
        sale("n1", "Big sale", 2.0),
        invoice(),
        mail("old", "Old <old@people.dev>", "Ancient", 24.0 * 400.0),
    ]
}
fn storage(inbox: &[Mail]) -> Value {
    json!({ "INBOX": { "messages": inbox.iter().map(Mail::stored).collect::<Vec<_>>() }, "": { "separator": "/", "folders": {
        "Sent": { "special-use": "\\Sent", "messages": [] }, "Trash": { "special-use": "\\Trash", "messages": [] } } } })
}

struct Fixture { child: Child, io: Mutex<(ChildStdin, BufReader<ChildStdout>)>, imap: u16, smtp: u16, web: u16, imaps: u16, smtps: u16, pop: u16, pops: u16, jmap: u16, jmaps: u16 }
impl Drop for Fixture { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }
impl Fixture {
    fn start(plugins: &[&str], storage: Value, smtp: &str) -> Self { Self::with(json!({ "plugins": plugins, "storage": storage, "smtp": smtp })) }
    /// The oldest first, as POP servers list their mail.
    fn pop(mail: &[Mail]) -> Self { Self::with(json!({ "plugins": FULL, "storage": storage(mail), "pop": mail.iter().rev().map(Mail::raw).collect::<Vec<_>>() })) }
    fn jmap(mail: &[Mail]) -> Self { Self::with(json!({ "plugins": FULL, "storage": storage(&[]), "jmap": mail.iter().rev().map(Mail::raw).collect::<Vec<_>>() })) }
    fn with(options: Value) -> Self {
        static INSTALL: Once = Once::new();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
        INSTALL.call_once(|| if !dir.join("node_modules/hoodiecrow-imap").exists() { assert!(Command::new("npm").arg("ci").current_dir(&dir).status().expect("npm is needed").success()); });
        // Too long for a command line on Windows and Linux.
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let file = std::env::temp_dir().join(format!("ugot-fixture-{}-{}.json", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&file, options.to_string()).unwrap();
        let mut child = Command::new("node").arg(dir.join("server.mjs")).arg(format!("@{}", file.display())).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("node is needed");
        let (stdin, mut out) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let _ = std::fs::remove_file(&file);
        let v: Value = serde_json::from_str(&line).expect("the fixture did not start");
        let port = |k: &str| v[k].as_u64().unwrap() as u16;
        Self { child, io: Mutex::new((stdin, out)), imap: port("imap"), smtp: port("smtp"), web: port("web"), imaps: port("imaps"), smtps: port("smtps"), pop: port("pop"), pops: port("pops"), jmap: port("jmap"), jmaps: port("jmaps") }
    }
    fn call(&self, cmd: Value) -> Value {
        let mut io = self.io.lock().unwrap();
        writeln!(io.0, "{cmd}").unwrap();
        let mut line = String::new();
        io.1.read_line(&mut line).unwrap();
        let mut v: Value = serde_json::from_str(&line).unwrap();
        assert!(v["error"].is_null(), "{cmd}: {}", v["error"]);
        v["ok"].take()
    }
    fn list(&self, path: &str) -> Vec<(String, Vec<String>)> {
        self.call(json!({ "op": "list", "path": path })).as_array().unwrap().iter().map(|m| (m["id"].as_str().unwrap().into(), serde_json::from_value(m["flags"].clone()).unwrap())).collect()
    }
    fn ids(&self, path: &str) -> Vec<String> { let mut v: Vec<_> = self.list(path).into_iter().map(|m| m.0).collect(); v.sort(); v }
    fn append(&self, m: &Mail) { self.call(json!({ "op": "append", "path": "INBOX", "raw": m.raw() })); }
    fn log(&self) -> Vec<String> { serde_json::from_value(self.call(json!({ "op": "log" }))).unwrap() }
    fn received(&self) -> Vec<Value> { self.call(json!({ "op": "received" })).as_array().unwrap().clone() }

    fn endpoint(port: u16) -> Endpoint { Endpoint::new("127.0.0.1", port, Security::None) }
    fn settings(&self) -> ServerSettings { ServerSettings::imap(Self::endpoint(self.imap), Self::endpoint(self.smtp), "testuser") }
    fn pop_settings(&self) -> ServerSettings { ServerSettings { protocol: Protocol::Pop, incoming: Self::endpoint(self.pop), ..self.settings() } }
    fn jmap_settings(&self) -> ServerSettings { ServerSettings { protocol: Protocol::Jmap, jmap_url: Some(format!("http://127.0.0.1:{}/.well-known/jmap", self.jmap)), ..self.settings() } }
    fn services(&self) -> Services {
        let s = Service { auth_url: "https://accounts.test/auth".into(), token_url: format!("http://127.0.0.1:{}/token", self.web), imap: Self::endpoint(self.imap), smtp: Self::endpoint(self.smtp) };
        Services { microsoft: s.clone(), outlook_smtp: s.smtp.clone(), google: s, graph_send: format!("http://127.0.0.1:{}/graph", self.web), pace: Default::default() }
    }
}

struct App { engine: Engine, store: Store, secrets: Arc<MemorySecrets>, account: i64, server: Fixture }
impl Drop for App { fn drop(&mut self) { self.engine.shutdown(); } }
impl App {
    fn new(server: Fixture) -> Self {
        let app = Self::connecting(server);
        app.until("the first sync", |a| a.status() == AccountStatus::Ok);
        app
    }
    fn connecting(server: Fixture) -> Self { let s = server.settings(); Self::adding(server, s) }
    fn pop(server: Fixture) -> Self {
        let s = server.pop_settings();
        let app = Self::adding(server, s);
        app.until("the first sync", |a| a.status() == AccountStatus::Ok);
        app
    }
    fn jmap(server: Fixture) -> Self {
        let s = server.jmap_settings();
        let app = Self::adding(server, s);
        app.until("the first sync", |a| a.status() == AccountStatus::Ok);
        app
    }
    /// Where the JMAP server has this message, and its keywords.
    fn there(&self, id: &str) -> (String, String) {
        let v = self.server.call(json!({ "op": "jmap" }));
        let e = v["emails"].as_array().unwrap().iter().find(|e| e["id"] == format!("<{id}@x>")).cloned().unwrap_or_default();
        (e["in"].as_str().unwrap_or_default().into(), e["flags"].as_str().unwrap_or_default().into())
    }
    fn adding(server: Fixture, settings: ServerSettings) -> Self {
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let engine = Engine::start(store.clone(), secrets.clone(), Config::default()).unwrap();
        let account = block_on(engine.add_account(login("testpass", settings))).unwrap().id;
        Self { engine, store, secrets, account, server }
    }
    fn until(&self, what: &str, f: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(12);
        while !f(self) {
            assert!(Instant::now() < end, "timed out waiting for {what}; account: {:?}; log: {:#?}", self.store.accounts(), self.server.log());
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    fn status(&self) -> AccountStatus { self.store.account(self.account).unwrap().unwrap().status }
    fn view(&self, v: View) -> Vec<ThreadSummary> { self.store.threads(&ThreadQuery::new(v)).unwrap().threads }
    fn subjects(&self, v: View) -> Vec<String> { self.view(v).into_iter().map(|t| t.subject).collect() }
    fn find(&self, subject: &str) -> Option<ThreadSummary> { self.view(View::Inbox).into_iter().find(|t| t.subject == subject) }
    fn id(&self, subject: &str) -> i64 { self.find(subject).unwrap_or_else(|| panic!("no {subject}")).id }
    fn messages(&self, thread: i64) -> Vec<Message> { self.store.thread(thread).unwrap().unwrap().messages }
    fn clean(&self) -> bool { self.store.dirty(self.account).unwrap().is_empty() }
    fn folder(&self, r: Role) -> Folder { self.store.folders(self.account).unwrap().into_iter().find(|f| f.role == r).unwrap() }
    fn send(&self, d: Draft) -> i64 { self.store.enqueue(&Draft { account_id: self.account, ..d }, now_ms()).unwrap() }
    fn failure(&self) -> String {
        self.until("a failed send", |a| a.store.outbox().unwrap().iter().any(|o| o.status == SendStatus::Failed));
        self.store.outbox().unwrap()[0].error.clone().unwrap()
    }
}
fn start(plugins: &[&str], inbox: &[Mail]) -> App { App::new(Fixture::start(plugins, storage(inbox), "")) }
fn draft(to: &str, subject: &str, body: &str) -> Draft { Draft { to: vec![to.into()], subject: subject.into(), body: body.into(), ..Draft::default() } }

#[test]
fn a_wrong_account_is_refused_and_says_which_half() {
    let s = Fixture::start(FULL, storage(&[]), "");
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let engine = Engine::start(store.clone(), secrets.clone(), Config::default()).unwrap();
    let add = |password: &str, settings| block_on(engine.add_account(login(password, settings))).unwrap_err();
    // One answer covers both servers.
    let e = add("nope", s.settings());
    assert!(matches!(e, Refused { incoming: Some(Error::SignIn(_)), outgoing: Some(Error::SignIn(_)), other: None }), "{e:?}");
    let e = add("testpass", ServerSettings { outgoing: Fixture::endpoint(1), ..s.settings() });
    assert!(matches!(e, Refused { incoming: None, outgoing: Some(Error::Network(_)), other: None }), "{e:?}");
    let e = block_on(engine.add_account(Login { email: "nobody".into(), ..login("testpass", s.settings()) })).unwrap_err();
    assert!(matches!(e, Refused { incoming: None, outgoing: None, other: Some(Error::Invalid(_)) }), "{e:?}");
    assert!(store.accounts().unwrap().is_empty() && secrets.get("account:me@test.dev").unwrap().is_none());
}

#[test]
fn never_without_verified_encryption() {
    let s = Fixture::start(&["STARTTLS", "AUTH-PLAIN", "SASL-IR"], storage(&[]), "starttls");
    let engine = Engine::start(Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), Config::default()).unwrap();
    let add = |settings| block_on(engine.add_account(login("testpass", settings))).unwrap_err();
    let with = |port, security| Endpoint::new("127.0.0.1", port, security);
    // Certificates nobody vouches for, on both protocols.
    let e = add(ServerSettings { incoming: with(s.imap, Security::StartTls), ..s.settings() });
    assert!(e.outgoing.is_none() && matches!(e.incoming, Some(Error::Certificate(_))));
    let e = add(ServerSettings { outgoing: with(s.smtp, Security::StartTls), ..s.settings() });
    assert!(e.incoming.is_none() && matches!(e.outgoing, Some(Error::Certificate(_))));
    let e = add(ServerSettings { incoming: with(s.imap, Security::Tls), ..s.settings() });
    assert!(why(e.incoming).contains("secure connection"));
    let e = add(ServerSettings { incoming: Endpoint { host: "192.0.2.1".into(), ..with(143, Security::None) }, ..s.settings() });
    assert!(why(e.incoming).contains("must be encrypted"));

    // Somebody in between hides STARTTLS: stop before the password.
    let s = Fixture::start(&["AUTH-PLAIN", "SASL-IR"], storage(&[]), "");
    let e = add(ServerSettings { incoming: with(s.imap, Security::StartTls), ..s.settings() });
    assert!(why(e.incoming).contains("does not offer an encrypted connection"));
    assert!(!s.log().iter().any(|l| l.contains("AUTHENTICATE") || l.contains("LOGIN")));
    let e = add(ServerSettings { outgoing: with(s.smtp, Security::StartTls), ..s.settings() });
    assert!(e.incoming.is_none() && why(e.outgoing).contains("does not offer an encrypted connection"));
}

#[test]
fn first_sync_threads_sorts_and_honours_the_window() {
    let a = start(FULL, &usual());
    assert_eq!(a.subjects(View::Inbox), ["Invoice", "Big sale", "Lunch"]);
    let t = a.find("Lunch").unwrap();
    assert_eq!((t.count, t.category), (2, Category::Primary));
    assert_eq!(a.find("Big sale").unwrap().category, Category::Promotions);
    assert_eq!(a.messages(t.id).iter().map(|m| m.text.trim()).collect::<Vec<_>>(), ["First, café?", "Second"]);
    // Folders the server lacked were made, and empty ones count as read.
    assert_eq!(a.folder(Role::Archive).path, "Archive");
    assert!([Role::Inbox, Role::Sent, Role::Archive].iter().all(|r| a.folder(*r).last_uid.is_some()));
    // Nothing secret in the store, and the secret under its key.
    assert!(!serde_json::to_string(&a.store.accounts().unwrap()).unwrap().contains("testpass"));
    assert_eq!(a.secrets.get("account:me@test.dev").unwrap().as_deref(), Some("testpass"));
}

#[test]
fn downloads_and_forwards_an_attachment() {
    let a = start(FULL, &usual());
    let m = a.messages(a.id("Invoice")).remove(0);
    assert_eq!(m.attachments, [Attachment { part: "2".into(), filename: "invoice.pdf".into(), mime: "application/pdf".into(), size: 12 }]);
    assert_eq!(block_on(a.engine.attachment(m.id, "2".into())).unwrap(), b"PDFDATA");
    assert!(block_on(a.engine.attachment(m.id, "1".into())).is_err());

    let own = OutgoingFile { filename: "../ñ\r\nX-Evil: 1.txt".into(), mime: "text/plain\r\nX-Evil: 2".into(), data: b"a\nb".to_vec() };
    a.send(Draft { mode: ReplyMode::Forward, source_id: Some(m.id), attachments: vec![own], ..draft("x@people.dev", "Fwd: Invoice", "FYI") });
    a.until("the forward", |a| a.server.received().len() == 1);
    let r = a.server.received().remove(0);
    let files: Vec<_> = r["files"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap(), f["data"].as_str().unwrap())).collect();
    assert_eq!(files, [("_ñX-Evil_ 1.txt", "a\nb"), ("invoice.pdf", "PDFDATA")]);
    assert!(r["text"].as_str().unwrap().contains("Forwarded message") && r["text"].as_str().unwrap().contains("See the invoice"));
    assert!(r["inReplyTo"].is_null() && !r["raw"].as_str().unwrap().contains("\nX-Evil"));
}

/// NetEase closes the mailbox to programs that do not say who they are, and others do not know the question.
#[test]
fn the_server_is_told_which_program_this_is() {
    let is_id = |l: &String| l.contains(" ID (\"name\" \"Ugot\"");
    let log = start(FULL, &usual()).server.log();
    let id = log.iter().position(is_id).expect("an ID");
    assert!(id < log.iter().position(|l| l.contains(" SELECT ") || l.contains(" EXAMINE ")).unwrap());
    let without: Vec<&str> = FULL.iter().copied().filter(|p| *p != "ID").collect();
    assert!(!start(&without, &usual()).server.log().iter().any(is_id));
}

#[test]
fn read_star_archive_and_undo_reach_the_server() {
    let a = start(FULL, &usual());
    let id = a.id("Lunch");
    a.store.act(Action::MarkRead, &[id]).unwrap();
    a.store.act(Action::Star, &[id]).unwrap();
    a.until("the flags", |a| a.server.list("INBOX").iter().any(|(i, f)| i == "<a2@x>" && f.contains(&"\\Seen".into()) && f.contains(&"\\Flagged".into())));
    let undo = a.store.act(Action::Archive, &[id]).unwrap();
    assert!(a.find("Lunch").is_none());
    a.until("the archive", |a| a.server.ids("Archive") == ["<a1@x>", "<a2@x>"]);
    assert!(!a.server.ids("INBOX").contains(&"<a1@x>".to_string()));
    a.store.undo(&undo).unwrap();
    a.until("the undo", |a| a.server.ids("INBOX").len() == 5 && a.clean());
    let t = a.find("Lunch").unwrap();
    assert_eq!((t.id, t.count, t.unread, t.starred), (id, 2, false, true));
    // Trash is never listed, so this goes by what the move reported.
    a.store.act(Action::Trash, &[id]).unwrap();
    a.until("the bin", |a| a.server.ids("Trash").len() == 2 && a.clean());
    a.store.act(Action::MoveToInbox, &[id]).unwrap();
    a.until("the way back", |a| a.server.ids("INBOX").len() == 5 && a.clean());
    assert!(!a.server.log().iter().any(|l| l.ends_with(" EXPUNGE")));
}

#[test]
fn new_mail_arrives_by_idle_is_announced_once_and_ends_a_snooze() {
    let a = start(FULL, &usual());
    let id = a.id("Lunch");
    a.store.act(Action::Snooze(now_ms() + 3_600_000), &[id]).unwrap();
    assert!(a.find("Lunch").is_none());
    let mut events = a.store.subscribe();
    a.server.append(&mail("a3", "Ana <ana@people.dev>", "Re: Lunch", 0.0).refs("<a1@x> <a2@x>").body("Third"));
    a.server.append(&sale("n2", "More sale", 0.0));
    a.until("both", |a| a.find("Lunch").is_some_and(|t| t.count == 3) && a.find("More sale").is_some());
    std::thread::sleep(Duration::from_millis(300));
    let news: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|e| if let Event::NewMail { from, thread_id, .. } = e { Some((from, thread_id)) } else { None }).collect();
    assert_eq!(news, [("Ana".to_string(), id)]);
}

#[test]
fn follows_changes_made_in_another_app() {
    let a = start(FULL, &usual());
    a.server.call(json!({ "op": "flag", "path": "INBOX", "id": "<a2@x>", "flag": "\\Seen" }));
    a.server.call(json!({ "op": "flag", "path": "INBOX", "id": "<a1@x>", "flag": "\\Seen" }));
    a.server.call(json!({ "op": "move", "path": "INBOX", "id": "<f1@x>", "to": "Archive" }));
    a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<n1@x>" }));
    a.until("the changes", |a| a.subjects(View::Inbox) == ["Lunch"] && !a.find("Lunch").unwrap().unread);
    assert_eq!(a.subjects(View::Archive), ["Invoice"]);
    let m = a.messages(a.view(View::Archive)[0].id).remove(0);
    assert_eq!(block_on(a.engine.attachment(m.id, "2".into())).unwrap(), b"PDFDATA");
}

#[test]
fn a_finished_snooze_returns_to_the_top() {
    let a = start(FULL, &usual());
    let id = a.id("Lunch");
    a.store.act(Action::Snooze(now_ms() + 500), &[id]).unwrap();
    assert!(a.find("Lunch").is_none());
    a.until("the snooze to end", |a| a.find("Lunch").is_some());
    assert_eq!(a.view(View::Inbox)[0].id, id);
}

#[test]
fn a_reply_threads_hides_bcc_and_is_filed_in_sent() {
    let a = start(FULL, &usual());
    a.store.set_account_profile(a.account, "Jay \"J\"\r\nBcc: evil@x.dev", "Regards\nJay").unwrap();
    let id = a.id("Lunch");
    let source = a.messages(id)[1].id;
    let q = a.store.enqueue(&Draft { account_id: a.account, bcc: vec!["secret@people.dev".into()], source_id: Some(source), mode: ReplyMode::Reply, ..draft("ana@people.dev", "Re: Lunch\r\nX-Evil: 1", "Yes <b>!\n.\n..dots") }, now_ms() + 1200).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(a.server.received().is_empty(), "still inside the undo window");
    a.until("the reply in its thread", |a| a.find("Lunch").is_some_and(|t| t.count == 3));
    assert!(!a.store.outbox().unwrap().iter().any(|o| o.id == q));
    let got = a.server.received();
    assert_eq!(got.len(), 1);
    let (r, raw) = (&got[0], got[0]["raw"].as_str().unwrap());
    assert_eq!(r["to"], json!(["ana@people.dev", "secret@people.dev"]));
    assert!(!raw.contains("secret@") && !raw.contains("\nX-Evil") && !raw.contains("\nBcc"), "{raw}");
    assert_eq!((&r["inReplyTo"], &r["references"]), (&json!("<a2@x>"), &json!(["<a1@x>", "<a2@x>"])));
    assert_eq!(r["subject"], "Re: Lunch X-Evil: 1");
    let text = r["text"].as_str().unwrap().replace("\r\n", "\n");
    assert!(text.starts_with("Yes <b>!\n.\n..dots\n\nRegards\nJay\n\nOn ") && text.contains("> Second"), "{text}");
    assert!(r["html"].as_str().unwrap().contains("Yes &lt;b&gt;!") && r["html"].as_str().unwrap().contains("<blockquote"));
    a.until("the copy in Sent", |a| a.server.ids("Sent").len() == 1);
    assert_eq!(a.id("Lunch"), id);
    // The copy on the server cannot say it, but here it is known.
    let sent = a.messages(id).pop().unwrap();
    assert_eq!(sent.bcc.unwrap().iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), ["secret@people.dev"]);
    assert_eq!(a.store.person("secret@people.dev").unwrap().wrote, 1);
}

#[test]
fn formatting_and_only_what_is_left_of_the_original() {
    let a = start(FULL, &usual());
    let source = a.messages(a.id("Lunch"))[1].id;
    let send = |quote: Option<&str>| { a.send(Draft { source_id: Some(source), mode: ReplyMode::Reply, quote: quote.map(Into::into), ..draft("ana@people.dev", "Re: Lunch", "**Yes**, see [this](https://x.io/)\n- a\n- b") }); };
    send(Some("only <this>"));
    a.until("the first", |a| a.server.received().len() == 1);
    send(Some(""));
    a.until("the second", |a| a.server.received().len() == 2);
    let got = a.server.received();
    let (text, html) = (|i: usize| got[i]["text"].as_str().unwrap().replace("\r\n", "\n"), |i: usize| got[i]["html"].as_str().unwrap().to_string());
    assert!(html(0).contains("<b>Yes</b>, see <a href=\"https://x.io/\">this</a>") && html(0).contains("<li>a</li><li>b</li>") && html(0).contains("only &lt;this&gt;"), "{}", html(0));
    assert!(text(0).starts_with("**Yes**, see") && text(0).contains("\n> only <this>"), "{}", text(0));
    for i in 0..2 { assert!(!text(i).contains("Second") && !html(i).contains("Second")) }
    assert!(!text(1).contains("wrote:") && !html(1).contains("<blockquote") && got[1]["inReplyTo"] == "<a2@x>");
    assert!(got[0]["raw"].as_str().unwrap().contains("multipart/alternative"));
}

/// Mail from before blind copies were kept.
#[test]
fn asks_the_server_who_was_copied_blind() {
    let sent = |id: &str, bcc: &str| json!({ "raw": format!("From: me@test.dev\r\nTo: bo@people.dev\r\n{bcc}Subject: {id}\r\nMessage-ID: <{id}>\r\nDate: Wed, 18 Mar 2026 09:30:00 +0100\r\n\r\nx") });
    let ours = "0123456789abcdef0123456789abcdef@test.dev";
    let mut all = storage(&[]);
    all[""]["folders"]["Sent"]["messages"] = json!([sent(ours, ""), sent("b@x", "Bcc: Cy <cy@people.dev>\r\n")]);
    let a = App::new(Fixture::start(FULL, all, ""));
    a.until("both", |a| a.store.search("subject:0123456789abcdef0123456789abcdef", None, 5).unwrap().len() == 1 && a.store.search("with:cy@people.dev", None, 5).unwrap().len() == 1);
    let id = a.store.search("subject:0123456789abcdef0123456789abcdef", None, 5).unwrap()[0].id;
    let m = a.messages(id).pop().unwrap();
    assert_eq!((m.bcc, block_on(a.engine.blind_copies(m.id)).unwrap()), (None, None));
    assert!(a.server.log().iter().any(|l| l.contains("HEADER.FIELDS (MESSAGE-ID BCC)")));
}

#[test]
fn undo_send_returns_the_draft_and_failures_stay_visible() {
    let a = start(FULL, &usual());
    let id = a.store.enqueue(&Draft { account_id: a.account, ..draft("x@people.dev", "Oops", "wait") }, now_ms() + 600).unwrap();
    assert_eq!(a.store.cancel_send(id).unwrap().unwrap().subject, "Oops");
    a.send(Draft { cc: vec!["nobody@people.dev".into()], ..draft("x@people.dev", "Refused", "x") });
    let e = a.failure();
    assert!(e.contains("Nothing was sent") && e.contains("nobody@people.dev"), "{e}");
    let id = a.store.outbox().unwrap()[0].id;
    a.store.cancel_send(id).unwrap();
    // The server takes the message and vanishes before saying so.
    a.server.call(json!({ "op": "smtp", "mode": "vanish" }));
    a.send(draft("x@people.dev", "Limbo", "x"));
    let e = a.failure();
    assert!(e.contains("may have been sent"), "{e}");
    assert!(a.server.received().is_empty());
}

#[test]
fn a_send_cut_off_by_a_crash_is_reported_not_repeated() {
    let s = Fixture::start(FULL, storage(&[]), "");
    let store = Store::open_in_memory().unwrap();
    let account = store.save_account(NewAccount { email: "me@test.dev".into(), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: s.settings() }).unwrap().id;
    store.enqueue(&Draft { account_id: account, ..draft("x@people.dev", "Half", "x") }, 0).unwrap();
    assert_eq!(store.claim_due(now_ms()).unwrap().len(), 1);
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("account:me@test.dev", "testpass").unwrap();
    let engine = Engine::start(store.clone(), secrets.clone(), Config::default()).unwrap();
    let a = App { engine, store, secrets, account, server: s };
    assert!(a.failure().contains("Interrupted"));
    a.until("sync", |a| a.status() == AccountStatus::Ok);
    assert!(a.server.received().is_empty());
}

#[test]
fn settles_when_nothing_changes() {
    let a = start(FULL, &usual());
    a.store.act(Action::Archive, &[a.id("Invoice")]).unwrap();
    a.until("the archive", |a| a.clean() && a.server.ids("Archive").len() == 1);
    std::thread::sleep(Duration::from_millis(700));
    let mut events = a.store.subscribe();
    a.server.log();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(a.server.log(), Vec::<String>::new());
    assert!(events.try_recv().is_err());
}

#[test]
fn survives_a_renumbered_folder_even_with_a_change_pending() {
    let a = start(FULL, &usual());
    let before = a.view(View::Inbox);
    a.server.call(json!({ "op": "renumber", "path": "INBOX" }));
    a.store.act(Action::Archive, &[a.id("Invoice")]).unwrap();
    a.until("the archive", |a| a.clean() && a.server.ids("Archive") == ["<f1@x>"] && a.status() == AccountStatus::Ok && a.folder(Role::Inbox).last_uid.is_some_and(|u| u >= 105));
    assert_eq!(a.server.ids("INBOX"), ["<a1@x>", "<a2@x>", "<n1@x>", "<old@x>"]);
    let after = a.view(View::Inbox);
    assert_eq!(after.iter().map(|t| (t.id, t.count)).collect::<Vec<_>>(), before[1..].iter().map(|t| (t.id, t.count)).collect::<Vec<_>>());
    a.store.act(Action::Star, &[after[0].id]).unwrap();
    a.until("the star", |a| a.server.list("INBOX").iter().any(|(i, f)| i == "<n1@x>" && f.contains(&"\\Flagged".into())));
}

#[test]
fn gmail_tabs_sort_mail_before_it_is_announced() {
    let plugins = [FULL, &["X-GM-EXT-1", "categories"]].concat();
    let tab = |m: Mail, c: &str| m.extra(&format!("X-Test-Category: {c}"));
    let a = start(&plugins, &[tab(mail("s", "Pal <pal@people.dev>", "Hi", 2.0), "social"), mail("p", "Ana <ana@people.dev>", "Plain", 1.0)]);
    assert_eq!((a.find("Hi").unwrap().category, a.find("Plain").unwrap().category), (Category::Social, Category::Primary));
    let mut events = a.store.subscribe();
    // Looks personal to any rule; only Gmail knows better.
    a.server.append(&tab(mail("q", "Bob <bob@people.dev>", "Deal", 0.0), "promotions"));
    a.server.append(&sale("r", "Looks like a sale", 0.0));
    a.until("both", |a| a.find("Deal").is_some() && a.find("Looks like a sale").is_some());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((a.find("Deal").unwrap().category, a.find("Looks like a sale").unwrap().category), (Category::Promotions, Category::Primary));
    let news: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|e| if let Event::NewMail { subject, .. } = e { Some(subject) } else { None }).collect();
    assert_eq!(news, ["Looks like a sale"]);
}

#[test]
fn without_move_only_our_own_message_is_erased() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = start(&plugins, &usual());
    // Another app marked this one but did not erase it.
    a.server.call(json!({ "op": "flag", "path": "INBOX", "id": "<n1@x>", "flag": "\\Deleted" }));
    a.server.log();
    a.store.act(Action::Archive, &[a.id("Invoice")]).unwrap();
    a.until("the archive", |a| a.clean() && a.server.ids("Archive") == ["<f1@x>"]);
    assert_eq!(a.server.ids("INBOX"), ["<a1@x>", "<a2@x>", "<n1@x>", "<old@x>"]);
    let log = a.server.log();
    assert!(log.iter().any(|l| l.contains("UID EXPUNGE")) && !log.iter().any(|l| l.ends_with(" EXPUNGE") || l.ends_with(" CLOSE")));
}

#[test]
fn without_a_safe_move_the_message_stays_and_the_user_hears() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| !["MOVE", "UIDPLUS"].contains(p)).collect();
    let a = start(&plugins, &usual());
    a.store.act(Action::Archive, &[a.id("Invoice")]).unwrap();
    a.until("the notice", |a| a.store.accounts().unwrap()[0].error.as_deref().is_some_and(|e| e.contains("no safe way")));
    assert_eq!((a.status(), a.server.ids("INBOX").len(), a.server.ids("Archive").len()), (AccountStatus::Ok, 5, 0));
    assert!(!a.server.log().iter().any(|l| l.contains("EXPUNGE") || l.contains("COPY")));
}

#[test]
fn a_move_that_does_not_tell_the_new_number_loses_nothing() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "UIDPLUS").collect();
    let a = start(&plugins, &usual());
    let id = a.id("Lunch");
    a.store.act(Action::Trash, &[id]).unwrap();
    a.until("the bin", |a| a.clean() && a.server.ids("Trash").len() == 2);
    assert!(a.messages(id).iter().all(|m| a.store.location(m.id).unwrap().is_some_and(|(p, _)| p == "Trash")));
    a.store.act(Action::MoveToInbox, &[id]).unwrap();
    a.until("the way back", |a| a.clean() && a.server.ids("INBOX").len() == 5);
    assert_eq!(a.find("Lunch").unwrap().count, 2);
}

#[test]
fn a_change_loses_no_mail_when_another_app_was_faster() {
    let a = start(FULL, &usual());
    // Ours is queued while the line is down, theirs happens meanwhile.
    a.server.call(json!({ "op": "move", "path": "INBOX", "id": "<f1@x>", "to": "Trash" }));
    a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<n1@x>" }));
    let ids: Vec<i64> = ["Invoice", "Big sale"].iter().filter_map(|s| a.find(s)).map(|t| t.id).collect();
    a.store.act(Action::Archive, &ids).unwrap();
    // The deleted one is given up only after a grace period.
    let end = Instant::now() + Duration::from_secs(25);
    while !(a.clean() && a.subjects(View::Inbox) == ["Lunch"]) {
        assert!(Instant::now() < end, "{:?}", a.store.dirty(a.account));
        a.engine.sync_now();
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(a.server.ids("Trash").len() + a.server.ids("Archive").len(), 1);
    assert_eq!(a.view(View::Trash).len() + a.view(View::Archive).len(), 1);
}

#[test]
fn all_mail_is_not_downloaded_twice() {
    let inbox = usual();
    let lonely = mail("z9", "Zoe <zoe@people.dev>", "Only archived", 6.0);
    let all: Vec<Value> = inbox.iter().chain([&lonely]).map(Mail::stored).collect();
    let storage = json!({ "INBOX": { "messages": inbox.iter().map(Mail::stored).collect::<Vec<_>>() }, "": { "separator": "/", "folders": { "[Gmail]": { "flags": ["\\Noselect"], "folders": {
        "All Mail": { "special-use": "\\All", "messages": all }, "Sent Mail": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash" } } } } } });
    let a = App::new(Fixture::start(FULL, storage, ""));
    assert_eq!(a.folder(Role::Archive).path, "[Gmail]/All Mail");
    assert_eq!((a.subjects(View::Archive), a.view(View::Inbox).len()), (vec!["Only archived".to_string()], 3));
    let bodies: Vec<String> = a.server.log().into_iter().filter(|l| l.contains("BODY.PEEK")).collect();
    assert!(bodies.len() == 2 && bodies[1].contains("UID FETCH 6 "), "{bodies:?}");
}

#[test]
fn shutdown_waits_for_a_message_on_its_way() {
    let a = start(FULL, &[]);
    a.server.call(json!({ "op": "smtp", "mode": "slow" }));
    a.send(draft("x@people.dev", "Slow", "x"));
    a.until("the upload", |a| a.server.received().len() == 1);
    assert_eq!(a.store.outbox().unwrap().len(), 1);
    a.engine.shutdown();
    assert!(a.store.outbox().unwrap().is_empty());
}

#[test]
fn a_hostile_server_cannot_flood_or_hang_us() {
    let engine = Engine::start(Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), Config::default()).unwrap();
    let try_with = |greeting: &'static [u8], then: &[u8], times: usize| {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let then = then.to_vec();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let _ = c.write_all(greeting);
            for _ in 0..times { if c.write_all(&then).is_err() { break; } }
        });
        let e = Fixture::endpoint(port);
        let started = Instant::now();
        let r = block_on(engine.add_account(login("p", ServerSettings::imap(e.clone(), e, "u"))));
        assert!(started.elapsed() < Duration::from_secs(20));
        r.unwrap_err().incoming.unwrap().to_string()
    };
    const JUNK: &[u8] = &[b'a'; 1 << 16];
    assert!(try_with(b"* OK hi\r\n* X ", JUNK, 2000).contains("more than Ugot accepts"));
    assert!(try_with(b"* OK hi\r\n* X {4294967296}\r\n", JUNK, 1).contains("more than Ugot accepts"));
    assert!(try_with(b"* OK hi\r\n", &b"* 1 EXISTS (((\r\n* 2 EXISTS\r\n".repeat(4000), 1000).contains("more than Ugot accepts"));
    assert!(try_with(b"* BYE go away\r\n", b"", 0).contains("go away"));
    assert!(try_with(b"SSH-2.0-OpenSSH\r\n", b"", 0).contains("IMAP"));
    assert!(try_with(b"", b"", 0).contains("closed"));
}

#[test]
fn folders_inside_inbox_are_respected() {
    let storage = json!({ "INBOX": { "messages": [usual()[1].stored()] }, "INBOX.": { "separator": ".", "folders": { "Drafts": {}, "Sent Items": {} } } });
    let a = App::new(Fixture::start(FULL, storage, ""));
    let path = |r| a.folder(r).path;
    assert_eq!((path(Role::Sent), path(Role::Trash), path(Role::Archive)), ("INBOX.Sent Items".into(), "INBOX.Trash".into(), "INBOX.Archive".into()));
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    a.until("the archive", |a| a.server.ids("INBOX.Archive").len() == 1);
}

#[test]
fn a_change_does_not_wait_for_a_long_first_sync() {
    let many: Vec<Mail> = (0..1500).map(|i| { let id: &'static str = Box::leak(format!("m{i}").into_boxed_str()); mail(id, "Ana <ana@people.dev>", id, 1500.0 - f64::from(i)) }).collect();
    let a = App::connecting(Fixture::start(FULL, storage(&many), ""));
    a.until("the newest", |a| a.find("m1499").is_some());
    a.store.act(Action::Trash, &[a.id("m1499")]).unwrap();
    a.until("the bin", |a| a.server.ids("Trash") == ["<m1499@x>"]);
    assert!(a.folder(Role::Inbox).last_uid.is_none(), "the first sync should still be running");
    a.until("everything", |a| a.status() == AccountStatus::Ok);
    assert_eq!(a.store.known_uids(a.folder(Role::Inbox).id).unwrap().len(), 1499);
}

#[test]
fn reconnects_after_a_lost_line() {
    let a = start(FULL, &usual());
    a.server.call(json!({ "op": "drop" }));
    a.server.append(&mail("z", "Zoe <zoe@people.dev>", "Back", 0.0));
    a.engine.sync_now();
    a.until("the new mail", |a| { a.engine.sync_now(); a.find("Back").is_some() && a.status() == AccountStatus::Ok });
}

#[test]
fn a_rejected_login_is_not_repeated() {
    let a = start(FULL, &usual());
    a.secrets.set("account:me@test.dev", "changed").unwrap();
    a.server.call(json!({ "op": "drop" }));
    a.until("the verdict", |a| { a.engine.sync_now(); a.status() == AccountStatus::SignIn });
    a.server.log();
    for action in [Action::MarkRead, Action::Star, Action::Archive] { a.store.act(action, &[a.view(View::Archive).first().map_or_else(|| a.id("Lunch"), |t| t.id)]).unwrap(); a.engine.sync_now(); }
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(a.server.log(), Vec::<String>::new());
    // Signing in again is what ends it, and the waiting changes go out.
    let again = block_on(a.engine.add_account(login("testpass", a.server.settings()))).unwrap();
    assert_eq!(again.id, a.account);
    a.until("the waiting changes", |a| a.clean() && a.server.ids("Archive").len() == 2);
}

#[test]
fn a_new_login_keeps_the_mail_and_may_have_its_own_password_for_sending() {
    let a = start(FULL, &usual());
    let own = || a.secrets.get("account:me@test.dev:outgoing").unwrap();
    let before = a.subjects(View::Inbox);
    let split = Login { outgoing_password: Some("sendpass".into()), ..login("testpass", ServerSettings { outgoing_username: Some("sender".into()), ..a.server.settings() }) };
    // A login that does not work leaves the one that does.
    let e = block_on(a.engine.add_account(Login { outgoing_password: Some("wrong".into()), ..split.clone() })).unwrap_err();
    assert!(e.incoming.is_none() && matches!(e.outgoing, Some(Error::SignIn(_))));
    assert_eq!((own(), a.store.account(a.account).unwrap().unwrap().settings), (None, a.server.settings()));

    assert_eq!(block_on(a.engine.add_account(split)).unwrap().id, a.account);
    assert_eq!((own().as_deref(), a.subjects(View::Inbox)), (Some("sendpass"), before));
    a.send(draft("x@people.dev", "Split login", "x"));
    a.until("the message", |a| a.server.received().len() == 1);
    // The second password goes when it is no longer used.
    block_on(a.engine.add_account(login("testpass", a.server.settings()))).unwrap();
    assert_eq!(own(), None);
}

#[test]
fn removing_an_account_removes_its_mail_and_secret() {
    let a = start(FULL, &usual());
    a.secrets.set("account:me@test.dev:outgoing", "x").unwrap();
    block_on(a.engine.remove_account(a.account)).unwrap();
    assert!(a.store.accounts().unwrap().is_empty() && a.view(View::Inbox).is_empty());
    assert_eq!((a.secrets.get("account:me@test.dev").unwrap(), a.secrets.get("account:me@test.dev:outgoing").unwrap()), (None, None));
    a.engine.shutdown();
    assert!(matches!(block_on(a.engine.attachment(1, "1".into())), Err(Error::Closed)));
}

#[test]
fn malformed_mail_never_stops_the_sync() {
    let raw = |s: &str| json!({ "raw": s, "internaldate": date(1.0) });
    let nested = format!("Subject: nested\r\n{}\r\nend", "Content-Type: multipart/mixed; boundary=A\r\n\r\n--A\r\n".repeat(400));
    let broken = [
        raw(""), raw("\r\n"), raw("no headers at all"), raw("Subject"), raw(": \r\n: \r\n\r\n"), raw(&nested),
        raw("Message-ID: <dup@x>\r\nSubject: =?utf-8?B?////?= =?bogus?Q?=ZZ?=\r\nDate: Thu, 99 Foo 99999 99:99:99\r\nContent-Type: text/plain; charset=martian\r\n\r\n\u{ff}\u{fe}\u{0}x"),
        raw("Message-ID: a \" b\\ c\r\nSubject: odd id\r\nFrom: \"<<>>\" <@@,;>\r\n\r\nx"),
        raw("Message-ID: <\u{e9}\u{f1}@x>\r\nSubject: eight bit id\r\nContent-Type: multipart/mixed\r\n\r\n--\r\n"),
        raw(&format!("Message-ID: <{}@x>\r\nSubject: {}\r\nReferences: {}\r\n\r\nlong", "i".repeat(5000), "s".repeat(100_000), "<r@x> ".repeat(5000))),
        raw("Message-ID: <marker@x>\r\nSubject: marker\r\n\r\nlooks like a literal {3}"),
        raw("Message-ID: <last@x>\r\nSubject: fine\r\nFrom: Ana <ana@people.dev>\r\n\r\nok"),
    ];
    let n = broken.len();
    let storage = json!({ "INBOX": { "messages": broken }, "": { "separator": "/", "folders": {} } });
    let a = App::new(Fixture::start(FULL, storage, ""));
    let have = a.store.known_uids(a.folder(Role::Inbox).id).unwrap().len();
    assert_eq!(have, n);
    // All of it can be handled like other mail, with an id or without.
    let all: Vec<i64> = a.view(View::Inbox).iter().map(|t| t.id).collect();
    a.store.act(Action::Archive, &all).unwrap();
    a.until("the archive", |a| a.clean() && a.server.ids("INBOX").is_empty());
    a.server.append(&mail("ok", "Ana <ana@people.dev>", "Still alive", 0.0));
    a.until("new mail", |a| a.find("Still alive").is_some());
}

// ------------------------------------------------------------------- OAuth

struct SignIn { engine: Engine, store: Store, secrets: Arc<MemorySecrets>, server: Fixture }
fn oauth() -> SignIn {
    let server = Fixture::start(FULL, storage(&usual()), "");
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let client = |secret: Option<&str>| Some(OAuthClient { id: "client-1".into(), secret: secret.map(Into::into) });
    let engine = Engine::start_with(store.clone(), secrets.clone(), Config { google: client(Some("shh")), microsoft: client(None), ..Config::default() }, server.services()).unwrap();
    SignIn { engine, store, secrets, server }
}
fn param(url: &str, k: &str) -> String { url::Url::parse(url).unwrap().query_pairs().find(|(n, _)| n == k).unwrap_or_else(|| panic!("no {k}")).1.into_owned() }
/// What the browser does when the provider sends it back.
fn visit(url: &str, query: &str) -> String {
    let redirect = url::Url::parse(&param(url, "redirect_uri")).unwrap();
    assert!(matches!(redirect.host_str(), Some("127.0.0.1" | "localhost")));
    let mut c = TcpStream::connect(("127.0.0.1", redirect.port().unwrap())).unwrap();
    write!(c, "GET /?{query} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut s = String::new();
    c.read_to_string(&mut s).unwrap();
    s
}

#[test]
fn signs_in_with_google_and_renews_its_access() {
    let s = oauth();
    let flow = s.engine.begin_oauth(Provider::Google, Some("me@test.dev".into())).unwrap();
    let url = flow.url.clone();
    assert_eq!((param(&url, "code_challenge_method"), param(&url, "scope"), param(&url, "login_hint")), ("S256".into(), "openid email profile https://mail.google.com/".into(), "me@test.dev".into()));
    // A silent spare connection and a forged visit must not disturb the real one.
    let _idle = TcpStream::connect(("127.0.0.1", url::Url::parse(&param(&url, "redirect_uri")).unwrap().port().unwrap())).unwrap();
    assert!(visit(&url, "state=forged&code=evil").starts_with("HTTP/1.1 404"));
    let page = visit(&url, &format!("state={}&code=abc", param(&url, "state")));
    assert!(page.contains("close this tab") && !page.contains("abc"));
    let account = block_on(flow.finish()).unwrap();
    assert_eq!((account.email.as_str(), account.name.as_str(), account.provider, &account.auth), ("me@test.dev", "Jay", Provider::Google, &AuthKind::OAuth));

    let sent = s.server.call(json!({ "op": "tokens" }))["requests"][0].clone();
    assert_eq!((&sent["code"], &sent["client_secret"], &sent["redirect_uri"]), (&json!("abc"), &json!("shh"), &json!(param(&url, "redirect_uri"))));
    let challenge = { use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine as _}; use sha2::Digest; BASE64_URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(sent["code_verifier"].as_str().unwrap())) };
    assert_eq!(challenge, param(&url, "code_challenge"));

    s.engine.shutdown();
    let engine = Engine::start_with(s.store.clone(), s.secrets.clone(), Config { google: Some(OAuthClient { id: "client-1".into(), secret: None }), ..Config::default() }, s.server.services()).unwrap();
    let a = App { engine, store: s.store, secrets: s.secrets, account: account.id, server: s.server };
    a.until("the first sync", |a| a.status() == AccountStatus::Ok);
    // The provider replaced the refresh token; only the new one is kept.
    assert_eq!(a.secrets.get("account:me@test.dev").unwrap().as_deref(), Some("refresh-2"));
    // Google files sent mail itself.
    a.send(draft("x@people.dev", "Hi", "x"));
    a.until("the mail", |a| a.server.received().len() == 1 && a.store.outbox().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(300));
    assert!(a.server.ids("Sent").is_empty());

    // Access withdrawn at the provider.
    a.server.call(json!({ "op": "tokens", "set": { "mode": "revoked" } }));
    a.engine.shutdown();
    let engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config { google: Some(OAuthClient { id: "client-1".into(), secret: None }), ..Config::default() }, a.server.services()).unwrap();
    a.until("the verdict", |a| a.status() == AccountStatus::SignIn);
    assert_eq!(a.store.accounts().unwrap()[0].error.as_deref(), Some("Token has been revoked."));
    engine.shutdown();
}

#[test]
fn a_sign_in_can_fail_be_cancelled_and_be_dropped() {
    let s = oauth();
    let flow = s.engine.begin_oauth(Provider::Microsoft, None).unwrap();
    let back = param(&flow.url, "redirect_uri");
    assert!(back.starts_with("http://localhost:") && back.ends_with('/'));
    assert!(param(&flow.url, "scope").contains("https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send"));
    visit(&flow.url, &format!("state={}&error=access_denied", param(&flow.url, "state")));
    assert!(block_on(flow.finish()).unwrap_err().to_string().contains("cancelled"));

    // The Gmail box was unticked.
    s.server.call(json!({ "op": "tokens", "set": { "scope": "openid email" } }));
    let flow = s.engine.begin_oauth(Provider::Google, None).unwrap();
    visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
    assert!(block_on(flow.finish()).unwrap_err().to_string().contains("Gmail box"));

    let flow = s.engine.begin_oauth(Provider::Google, None).unwrap();
    let port = url::Url::parse(&param(&flow.url, "redirect_uri")).unwrap().port().unwrap();
    drop(flow);
    std::thread::sleep(Duration::from_millis(200));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    assert!(s.store.accounts().unwrap().is_empty());
    assert!(s.engine.begin_oauth(Provider::Imap, None).is_err());
}

#[test]
fn a_provider_that_refuses_is_explained() {
    let s = oauth();
    let sign_in = || {
        let flow = s.engine.begin_oauth(Provider::Microsoft, None).unwrap();
        visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
        block_on(flow.finish())
    };
    s.server.call(json!({ "op": "refuse", "command": "EXAMINE", "answer": "BAD User is authenticated but not connected." }));
    let e = sign_in().unwrap_err();
    assert!(matches!(e, Error::SignIn(_)) && e.to_string().contains("Forwarding and IMAP"), "{e}");
    assert!(s.store.accounts().unwrap().is_empty() && s.secrets.get("account:me@test.dev").unwrap().is_none());

    for (answer, says) in [("NO [ALERT] Application-specific password required: https://support.google.com/x (Failure)", "apppasswords"), ("NO [WEBALERT https://accounts.google.com/signin?token=private] Web login required.", "in the browser")] {
        s.server.call(json!({ "op": "refuse", "command": "AUTHENTICATE", "answer": answer }));
        let e = block_on(s.engine.add_account(login("testpass", s.server.settings()))).unwrap_err().incoming.unwrap();
        assert!(matches!(e, Error::SignIn(_)) && e.to_string().contains(says) && !e.to_string().contains("private"), "{e}");
    }
    s.server.call(json!({ "op": "refuse" }));

    // It can receive but not send: worth having, and the account says so until a send works.
    s.server.call(json!({ "op": "smtp", "mode": "nosend" }));
    s.server.call(json!({ "op": "tokens", "set": { "graph": 403 } }));
    s.server.call(json!({ "op": "tokens", "set": { "claims": { "preferred_username": "me@test.dev", "tid": "9188040d-6c67-4c5b-b112-36a304b66dad" } } }));
    let account = sign_in().unwrap();
    let SignIn { engine, store, secrets, server } = s;
    let a = App { engine, store, secrets, account: account.id, server };
    let notice = |a: &App| a.store.account(a.account).unwrap().unwrap().error.unwrap_or_default();
    a.until("the notice", |a| a.status() == AccountStatus::Ok && notice(a).contains("receive mail but not send"));
    a.send(draft("x@people.dev", "Hi", "x"));
    a.until("the refusal", |a| a.store.outbox().unwrap().first().is_some_and(|o| o.error.as_deref().is_some_and(|e| e.contains("not send it"))));
    a.server.call(json!({ "op": "smtp", "mode": "" }));
    a.send(draft("x@people.dev", "Hi again", "x"));
    a.until("the notice to go", |a| a.server.received().len() == 1 && notice(a).is_empty());
}

/// Outlook.com lets many mailboxes send only through Graph.
#[test]
fn a_mailbox_without_smtp_sends_through_graph() {
    let s = oauth();
    s.server.call(json!({ "op": "smtp", "mode": "nosend" }));
    let flow = s.engine.begin_oauth(Provider::Microsoft, None).unwrap();
    visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
    let account = block_on(flow.finish()).unwrap();
    assert_eq!(s.secrets.get("account:me@test.dev").unwrap().as_deref(), Some("refresh-2"));
    let asked = s.server.call(json!({ "op": "tokens" }))["requests"].clone();
    // One service per token, and the check itself sends nothing.
    assert!(asked[0]["scope"].as_str().is_some_and(|s| s.contains("IMAP") && !s.contains("graph")));
    assert!(asked[1]["scope"].as_str().is_some_and(|s| !s.contains("IMAP") && s.contains("graph")));
    assert!(s.server.received().is_empty());

    let SignIn { engine, store, secrets, server } = s;
    let a = App { engine, store, secrets, account: account.id, server };
    a.until("the first sync", |a| a.status() == AccountStatus::Ok);
    assert!(a.store.account(a.account).unwrap().unwrap().error.is_none());
    let mut d = draft("x@people.dev", "Hi", "x");
    d.bcc = vec!["hidden@people.dev".into()];
    a.send(d);
    a.until("the mail", |a| a.server.received().len() == 1 && a.store.outbox().unwrap().is_empty());
    let raw = a.server.received()[0]["raw"].as_str().unwrap().to_string();
    assert!(raw.starts_with("Bcc: hidden@people.dev\r\n") && raw.contains("x@people.dev") && raw.contains("Subject: Hi"), "{raw}");

    // No clear answer: said, and never repeated on its own.
    a.server.call(json!({ "op": "tokens", "set": { "graph": 503 } }));
    a.send(draft("x@people.dev", "Again", "x"));
    a.until("the doubt", |a| a.store.outbox().unwrap().first().is_some_and(|o| o.error.as_deref().is_some_and(|e| e.contains("may have been sent"))));
    assert_eq!(a.server.received().len(), 1);
}

#[test]
fn a_certificate_nobody_vouches_for_is_the_users_choice() {
    let s = Fixture::start(&["STARTTLS", "AUTH-PLAIN", "SASL-IR"], storage(&[]), "starttls");
    let store = Store::open_in_memory().unwrap();
    let engine = Engine::start(store.clone(), Arc::new(MemorySecrets::default()), Config::default()).unwrap();
    #[allow(clippy::result_large_err)]
    let add = |incoming: Endpoint, outgoing: Endpoint| block_on(engine.add_account(login("testpass", ServerSettings::imap(incoming, outgoing, "testuser"))));
    let certificate = |e: Option<Error>| match e { Some(Error::Certificate(c)) => *c, e => panic!("{e:?}") };
    let tls = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    let starttls = |port| Endpoint::new("127.0.0.1", port, Security::StartTls);
    let trusting = |e: Endpoint, c: &Certificate| Endpoint { trusted: Some(c.sha256.clone()), ..e };

    let e = add(tls(s.imaps), tls(s.smtps)).unwrap_err();
    let (i, o) = (certificate(e.incoming), certificate(e.outgoing));
    assert_eq!((i.problem, i.issued_to.as_str(), i.issued_by.as_str(), i.host.as_str(), i.sha256.len()), (CertificateProblem::SelfSigned, "127.0.0.1", "127.0.0.1", "127.0.0.1", 64));
    assert!(i.expires.unwrap() > now_ms() && i == o && i.problem.may_be_trusted());
    // Nobody signed in before that was settled.
    assert!(!s.log().iter().any(|l| l.contains("AUTHENTICATE") || l.contains("LOGIN")));

    // The same over STARTTLS, where both servers have certificates of their own.
    let e = add(starttls(s.imap), starttls(s.smtp)).unwrap_err();
    let (i2, o2) = (certificate(e.incoming), certificate(e.outgoing));
    let a = add(trusting(starttls(s.imap), &i2), trusting(starttls(s.smtp), &o2)).unwrap();
    assert!(store.account(a.id).unwrap().unwrap().settings.incoming.trusted.is_some());
    // Trust in one certificate is not trust in another.
    let e = add(trusting(starttls(s.imap), &Certificate { sha256: "00".repeat(32), ..i2.clone() }), trusting(starttls(s.smtp), &o2)).unwrap_err();
    assert!(certificate(e.incoming).problem == CertificateProblem::Changed && e.outgoing.is_none());

    add(trusting(tls(s.imaps), &i), trusting(tls(s.smtps), &o)).unwrap();
    s.call(json!({ "op": "cert", "name": "changed" }));
    let e = add(trusting(tls(s.imaps), &i), trusting(tls(s.smtps), &o)).unwrap_err();
    assert_eq!((certificate(e.incoming).problem, certificate(e.outgoing).problem), (CertificateProblem::Changed, CertificateProblem::Changed));
    for (name, problem) in [("expired", CertificateProblem::Expired), ("future", CertificateProblem::NotYetValid), ("issued", CertificateProblem::UnknownIssuer)] {
        s.call(json!({ "op": "cert", "name": name }));
        let c = certificate(add(tls(s.imaps), tls(s.smtps)).unwrap_err().incoming);
        assert_eq!(c.problem, problem);
        if name == "issued" { assert_eq!((c.issued_to.as_str(), c.issued_by.as_str()), ("mail.test.dev", "Private CA")); }
    }
}

#[test]
fn pop_brings_in_mail_and_never_touches_the_server() {
    let a = App::pop(Fixture::pop(&usual()));
    // Outside the window: known, but not here.
    assert_eq!(a.subjects(View::Inbox), ["Invoice", "Big sale", "Lunch"]);
    assert_eq!((a.find("Lunch").unwrap().count, a.find("Big sale").unwrap().category), (2, Category::Promotions));
    let mut events = a.store.subscribe();
    let news = |events: &mut tokio::sync::broadcast::Receiver<Event>| { let mut v = vec![]; while let Ok(e) = events.try_recv() { if let Event::NewMail { subject, .. } = e { v.push(subject); } } v };

    // What happens here stays here, and nothing waits for a server.
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    let undo = a.store.act(Action::Trash, &[a.id("Big sale")]).unwrap();
    a.store.undo(&undo).unwrap();
    a.store.act(Action::Trash, &[a.id("Big sale")]).unwrap();
    a.store.act(Action::MarkRead, &[a.id("Invoice")]).unwrap();
    assert!(a.clean());
    a.server.call(json!({ "op": "popLog" }));
    a.server.call(json!({ "op": "popAdd", "id": "u9", "raw": mail("b1", "Ana <ana@people.dev>", "News", 0.1).raw() }));
    a.engine.sync_now();
    a.until("the new mail", |a| a.find("News").is_some());
    assert_eq!(news(&mut events), ["News"]);
    assert_eq!((a.subjects(View::Inbox), a.view(View::Archive).len(), a.view(View::Trash).len()), (vec!["News".to_string(), "Invoice".into()], 1, 1));
    assert!(!a.find("Invoice").unwrap().unread);

    let log = a.server.call(json!({ "op": "popLog" }));
    let log: Vec<&str> = log["log"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(log.iter().filter(|l| l.starts_with("RETR")).count(), 1, "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("DELE") || l.starts_with("RSET")));

    // Another app empties the mailbox. The mail stays here; only the attachments are out of reach.
    let m = a.messages(a.id("Invoice")).remove(0);
    let part = m.attachments[0].part.clone();
    let data = block_on(a.engine.attachment(m.id, part.clone())).unwrap();
    assert_eq!(data, { let imap = start(FULL, &usual()); let m = imap.messages(imap.id("Invoice")).remove(0); block_on(imap.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap() });
    a.server.call(json!({ "op": "popSet", "set": { "box": [] } }));
    a.engine.sync_now();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(a.view(View::Inbox).len(), 2);
    assert!(block_on(a.engine.attachment(m.id, part)).unwrap_err().to_string().contains("no longer has this message"));
    assert_eq!(a.server.call(json!({ "op": "popLog" }))["refused"], json!(0));
}

#[test]
fn pop_copes_with_renamed_repeated_and_damaged_mail() {
    let server = Fixture::pop(&(0..30).map(|i| mail(["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "m9", "n0", "n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9", "o0", "o1", "o2", "o3", "o4", "o5", "o6", "o7", "o8", "o9"][i], "Ana <ana@people.dev>", "Many", 1.0 + i as f64)).collect::<Vec<_>>());
    // Neither TOP nor AUTH PLAIN, and one message that the server cannot deliver.
    server.call(json!({ "op": "popSet", "set": { "top": false, "plain": false, "damaged": "u3" } }));
    let a = App::pop(server);
    assert_eq!(a.view(View::Inbox).len(), 29);
    assert!(a.store.accounts().unwrap()[0].error.as_deref().unwrap().contains("could not deliver 1 message"));
    a.server.call(json!({ "op": "popSet", "set": { "damaged": "", "top": true } }));
    a.engine.sync_now();
    a.until("the last one", |a| a.view(View::Inbox).len() == 30 && a.store.accounts().unwrap()[0].error.is_none());

    // The server gives every message a new name. None may come back from the archive or be announced.
    a.store.act(Action::Archive, &a.view(View::Inbox).iter().map(|t| t.id).collect::<Vec<_>>()).unwrap();
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "popRename" }));
    a.server.call(json!({ "op": "popAdd", "id": "z", "raw": mail("z1", "Ana <ana@people.dev>", "Fresh", 0.1).raw() }));
    a.engine.sync_now();
    a.until("the new mail", |a| a.find("Fresh").is_some() && a.status() == AccountStatus::Ok);
    assert_eq!((a.view(View::Inbox).len(), a.view(View::Archive).len()), (1, 30));
    while let Ok(e) = events.try_recv() { assert!(!matches!(e, Event::NewMail { .. })); }
}

#[test]
fn pop_files_sent_mail_here_with_its_attachments() {
    let a = App::pop(Fixture::pop(&usual()));
    let file = OutgoingFile { filename: "a.txt".into(), mime: "text/plain".into(), data: b"\xff\x00raw\r\nbytes".to_vec() };
    a.send(Draft { attachments: vec![file.clone()], ..draft("me@test.dev", "To myself", "x") });
    a.until("the sent copy", |a| a.subjects(View::Sent) == ["To myself"]);
    let m = a.messages(a.view(View::Sent)[0].id).remove(0);
    assert_eq!((m.attachments[0].filename.as_str(), block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap()), ("a.txt", file.data));
    // Forwarding needs the original's attachment again.
    a.send(Draft { mode: ReplyMode::Forward, source_id: Some(m.id), ..draft("x@people.dev", "Fwd", "") });
    a.until("the forward", |a| a.server.received().len() == 2);
    assert_eq!(a.server.received()[1]["files"][0]["name"], json!("a.txt"));

    // Mail to yourself arrives as well.
    let raw = a.server.received()[0]["raw"].clone();
    a.server.call(json!({ "op": "popAdd", "id": "self", "raw": raw }));
    a.engine.sync_now();
    a.until("its arrival", |a| a.find("To myself").is_some());
}

#[test]
fn pop_sign_in_is_encrypted_and_explained() {
    let s = Fixture::pop(&usual());
    let engine = Engine::start(Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), Config::default()).unwrap();
    let with = |incoming: Endpoint| ServerSettings { incoming, ..s.pop_settings() };
    let e = block_on(engine.add_account(login("wrong", s.pop_settings()))).unwrap_err();
    assert!(matches!((e.incoming, e.outgoing), (Some(Error::SignIn(_)), Some(Error::SignIn(_)))));
    s.call(json!({ "op": "popLog" }));
    for (port, security) in [(s.pop, Security::StartTls), (s.pops, Security::Tls)] {
        let ep = Endpoint::new("127.0.0.1", port, security);
        let Some(Error::Certificate(c)) = block_on(engine.add_account(login("testpass", with(ep.clone())))).unwrap_err().incoming else { panic!("no certificate") };
        let log = s.call(json!({ "op": "popLog" }))["log"].to_string();
        assert!(!log.contains("AUTH") && !log.contains("USER"), "{log}");
        let account = block_on(engine.add_account(login("testpass", with(Endpoint { trusted: Some(c.sha256), ..ep })))).unwrap();
        block_on(engine.remove_account(account.id)).unwrap();
        s.call(json!({ "op": "popLog" }));
    }
}

#[test]
fn an_account_can_move_between_protocols_and_keeps_its_mail() {
    let a = App::pop(Fixture::pop(&usual()));
    let kept = a.store.message(a.messages(a.id("Lunch"))[0].id).unwrap().unwrap();
    a.server.call(json!({ "op": "popAdd", "id": "u9", "raw": mail("only", "Ana <ana@people.dev>", "Only here", 0.1).raw() }));
    a.engine.sync_now();
    a.until("the new mail", |a| a.find("Only here").is_some());
    let change = |s: ServerSettings| { assert_eq!(block_on(a.engine.add_account(login("testpass", s))).unwrap().id, a.account); a.until("the sync", |a| a.status() == AccountStatus::Ok); };

    change(a.server.settings());
    assert_eq!(a.subjects(View::Inbox), ["Only here", "Invoice", "Big sale", "Lunch"]);
    assert_eq!(a.store.message(kept.id).unwrap().unwrap(), kept);
    let file = |a: &App| { let m = a.messages(a.id("Invoice")).remove(0); block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap() };
    let data = file(&a);
    // Now changes reach the server, except for the mail it does not have, which stays all the same.
    a.store.act(Action::Archive, &[a.id("Lunch"), a.id("Only here")]).unwrap();
    a.until("the change", |a| a.clean() && a.server.ids("Archive").len() == 2);
    assert_eq!(a.subjects(View::Archive), ["Only here", "Lunch"]);

    change(a.server.pop_settings());
    assert_eq!((a.subjects(View::Archive), a.subjects(View::Inbox)), (vec!["Only here".to_string(), "Lunch".into()], vec!["Invoice".to_string(), "Big sale".into()]));
    assert_eq!(file(&a), data);
}

fn is(a: &str, b: &str) -> (String, String) { (a.into(), b.into()) }

#[test]
fn jmap_keeps_both_sides_in_step() {
    let mut mail = usual();
    mail.extend((0..12).map(|i| self::mail(["c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "d0", "d1"][i], "Bo <bo@people.dev>", "Row", 50.0 + i as f64)));
    let a = App::jmap(Fixture::jmap(&mail));
    assert_eq!(a.subjects(View::Inbox)[..3], ["Invoice", "Big sale", "Lunch"]);
    assert_eq!((a.view(View::Inbox).len(), a.find("Lunch").unwrap().count, a.find("Big sale").unwrap().category), (15, 2, Category::Promotions));
    // The password goes to the session and what it names, not to the address that only points there.
    let requests = a.server.call(json!({ "op": "jmap" }))["requests"].clone();
    for r in requests.as_array().unwrap() { assert!(r[1] != "/.well-known/jmap" || r[2] == "", "{r}"); }
    // The same attachment as over IMAP.
    let m = a.messages(a.id("Invoice")).remove(0);
    let imap = start(FULL, &usual());
    let same = imap.messages(imap.id("Invoice")).remove(0);
    assert_eq!((&m.text, &m.html, m.attachments.len()), (&same.text, &same.html, same.attachments.len()));
    assert_eq!(block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap(), block_on(imap.engine.attachment(same.id, same.attachments[0].part.clone())).unwrap());

    // From here to there.
    let (lunch, sale) = (a.id("Lunch"), a.id("Big sale"));
    a.store.act(Action::MarkRead, &[lunch]).unwrap();
    a.store.act(Action::Star, &[lunch]).unwrap();
    a.store.act(Action::Archive, &[lunch]).unwrap();
    let undo = a.store.act(Action::Trash, &[sale]).unwrap();
    a.until("the changes", |a| a.clean());
    assert_eq!((a.there("a1"), a.there("a2"), a.there("n1").0), (is("Archive", "$seen"), is("Archive", "$flagged,$seen"), "Trash".into()));
    a.store.undo(&undo).unwrap();
    a.until("the undo", |a| a.clean());
    assert_eq!(a.there("n1"), is("Inbox", ""));

    // From there to here, by push alone.
    a.until("the push channel", |a| a.server.call(json!({ "op": "jmap" }))["streams"] == 1);
    let mut events = a.store.subscribe();
    let raw = |id, subject| self::mail(id, "Ana <ana@people.dev>", subject, 0.1).raw();
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("b1", "News") }));
    a.until("the new mail", |a| a.find("News").is_some());
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("b2", "Imported"), "received": date(24.0 * 30.0) }));
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("b3", "Elsewhere"), "to": "Pw" }));
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("b4", "Unfinished"), "keywords": { "$draft": true } }));
    a.server.call(json!({ "op": "jmapPatch", "id": "<n1@x>", "patch": { "keywords/$flagged": true, "mailboxIds": { "Pt": true } } }));
    a.server.call(json!({ "op": "jmapPatch", "id": "<a2@x>", "patch": { "mailboxIds": { "Pi": true }, "keywords/$seen": null } }));
    a.server.call(json!({ "op": "jmapPatch", "id": "<c0@x>", "patch": { "mailboxIds": { "Pw": true } } }));
    a.server.call(json!({ "op": "jmapDestroy", "id": "<c1@x>" }));
    a.until("the other changes", |a| a.find("Imported").is_some() && a.view(View::Inbox).iter().filter(|t| t.subject == "Row").count() == 10);
    assert!(a.find("Lunch").unwrap().unread && a.find("Elsewhere").is_none() && a.find("Unfinished").is_none());
    assert_eq!(a.subjects(View::Trash), ["Big sale"]);
    let mut news = vec![];
    while let Ok(e) = events.try_recv() { if let Event::NewMail { subject, .. } = e { news.push(subject); } }
    assert_eq!(news, ["News"]);

    // Without the push channel, asking still works.
    a.server.call(json!({ "op": "jmapCut" }));
    a.until("the loss", |a| a.server.call(json!({ "op": "jmap" }))["streams"] == 0);
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("b5", "Asked for") }));
    a.engine.sync_now();
    a.until("the mail", |a| a.find("Asked for").is_some());
}

#[test]
fn jmap_recovers_when_the_server_forgets_or_the_line_drops() {
    let a = App::jmap(Fixture::jmap(&usual()));
    a.server.call(json!({ "op": "jmapSet", "set": { "push": false } }));
    a.engine.shutdown();
    a.store.act(Action::Trash, &[a.id("Invoice")]).unwrap();
    // Meanwhile the server loses its history, and another app was busy.
    a.server.call(json!({ "op": "jmapDestroy", "id": "<n1@x>" }));
    a.server.call(json!({ "op": "jmapPatch", "id": "<a1@x>", "patch": { "keywords/$seen": true } }));
    a.server.call(json!({ "op": "jmapAdd", "raw": mail("b1", "Ana <ana@people.dev>", "News", 0.1).raw() }));
    a.server.call(json!({ "op": "jmapSet", "set": { "forget": true } }));
    let engine = Engine::start(a.store.clone(), a.secrets.clone(), Config::default()).unwrap();
    a.until("the new state", |a| a.find("News").is_some() && a.clean() && a.status() == AccountStatus::Ok);
    assert_eq!(a.subjects(View::Inbox), ["News", "Lunch"]);
    assert!(a.messages(a.id("Lunch"))[0].seen && !a.messages(a.id("Lunch"))[1].seen);
    assert_eq!(a.view(View::Trash).len(), 1);

    // A change that the server refuses waits and is explained.
    a.server.call(json!({ "op": "jmapSet", "set": { "refuse": "Read only today" } }));
    a.store.act(Action::Archive, &[a.id("News")]).unwrap();
    a.until("the notice", |a| a.store.accounts().unwrap()[0].error.as_deref().is_some_and(|e| e.contains("Read only today")));
    a.server.call(json!({ "op": "jmapSet", "set": { "refuse": null } }));
    engine.sync_now();
    a.until("the change", |a| a.clean() && a.store.accounts().unwrap()[0].error.is_none());
    assert_eq!(a.there("b1").0, "Archive");
    engine.shutdown();
}

#[test]
fn jmap_sends_once_and_files_it_in_sent() {
    let a = App::jmap(Fixture::jmap(&usual()));
    let file = OutgoingFile { filename: "a.txt".into(), mime: "text/plain".into(), data: b"abc".to_vec() };
    a.send(Draft { bcc: vec!["secret@people.dev".into()], attachments: vec![file], ..draft("x@people.dev", "Hello", "x") });
    a.until("the sent copy", |a| a.subjects(View::Sent) == ["Hello"] && a.store.outbox().unwrap().is_empty());
    let state = a.server.call(json!({ "op": "jmap" }));
    let sent = &state["sent"][0];
    assert_eq!(sent["to"], json!(["x@people.dev", "secret@people.dev"]));
    assert!(!sent["raw"].as_str().unwrap().contains("secret@"));
    let own: Vec<_> = state["emails"].as_array().unwrap().iter().filter(|e| e["in"] == "Sent" || e["in"] == "Drafts").collect();
    assert_eq!((own.len(), &own[0]["in"], &own[0]["flags"]), (1, &json!("Sent"), &json!("$seen")));
    let m = a.messages(a.view(View::Sent)[0].id).remove(0);
    assert_eq!(block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap(), b"abc");

    // The same message arrives as well: one row, in the inbox, and it can be archived.
    a.server.call(json!({ "op": "jmapAdd", "raw": sent["raw"] }));
    a.until("its arrival", |a| a.find("Hello").is_some());
    a.store.act(Action::Archive, &[a.id("Hello")]).unwrap();
    a.until("the change", |a| a.clean());
    std::thread::sleep(Duration::from_millis(300));
    assert!(a.find("Hello").is_none() && a.view(View::Archive).len() == 1);
    let copies = a.server.call(json!({ "op": "jmap" }))["emails"].as_array().unwrap().iter().filter(|e| e["id"] == m.message_id.as_str()).map(|e| e["in"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(copies, ["Sent", "Archive"]);

    // Refused: said so, and nothing is left behind.
    a.send(Draft { cc: vec!["nobody@people.dev".into()], ..draft("x@people.dev", "Refused", "x") });
    assert!(a.failure().contains("refused nobody@people.dev"));
    assert!(!a.server.call(json!({ "op": "jmap" }))["emails"].to_string().contains("Drafts"));
    a.store.cancel_send(a.store.outbox().unwrap()[0].id).unwrap();
    // Unknown: never tried again by itself.
    a.server.call(json!({ "op": "jmapSet", "set": { "submit": "vanish" } }));
    a.send(draft("x@people.dev", "Unsure", "x"));
    assert!(a.failure().contains("may have been sent"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(a.server.call(json!({ "op": "jmap" }))["sent"].as_array().unwrap().len(), 2);
}

#[test]
fn jmap_takes_large_mail_without_its_attachments() {
    let big = "QUJD".repeat(19).to_string() + "\r\n";
    let raw = format!("From: Ana <ana@people.dev>\r\nTo: me@test.dev\r\nSubject: =?utf-8?Q?Caf=C3=A9?=\r\nMessage-ID: <big@x>\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Look inside</p>\r\n--B\r\nContent-Type: application/zip; name=\"big.zip\"\r\nContent-Disposition: attachment; filename=\"big.zip\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}--B--\r\n", date(1.0), big.repeat(30_000));
    let a = App::jmap(Fixture::jmap(&[]));
    a.server.call(json!({ "op": "jmapAdd", "raw": raw }));
    a.until("the message", |a| a.find("Café").is_some());
    let m = a.messages(a.id("Café")).remove(0);
    assert!(m.html.contains("<p>Look inside</p>") && m.text.contains("Look inside") && m.message_id == "<big@x>");
    assert_eq!((m.attachments.len(), m.attachments[0].filename.as_str(), m.attachments[0].size), (1, "big.zip", 57 * 30_000));
    assert_eq!(block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap().len(), 57 * 30_000);
}

#[test]
fn jmap_sign_in_by_password_or_token_and_never_in_the_clear() {
    let s = Fixture::jmap(&usual());
    let store = Store::open_in_memory().unwrap();
    let engine = Engine::start(store.clone(), Arc::new(MemorySecrets::default()), Config::default()).unwrap();
    let refused = |password: &str, settings: ServerSettings| block_on(engine.add_account(login(password, settings))).unwrap_err();
    let at = |url: String| ServerSettings { jmap_url: Some(url), ..s.jmap_settings() };
    assert!(matches!(refused("wrong", s.jmap_settings()), Refused { incoming: Some(Error::SignIn(_)), outgoing: None, other: None }));
    assert!(why(refused("testpass", at("http://jmap.test.dev/session".into())).incoming).contains("https://"));
    s.call(json!({ "op": "jmap" }));
    assert!(why(refused("testpass", at(format!("http://127.0.0.1:{}/lost", s.jmap))).incoming).contains("leads nowhere"));
    s.call(json!({ "op": "jmapSet", "set": { "canSend": false } }));
    assert!(matches!(refused("testpass", s.jmap_settings()), Refused { incoming: None, outgoing: Some(Error::SignIn(_)), other: None }));

    s.call(json!({ "op": "jmapSet", "set": { "canSend": true, "token": "short-token" } }));
    let account = block_on(engine.add_account(login("short-token", s.jmap_settings()))).unwrap();
    assert_eq!(account.settings.jmap_url.as_deref(), Some(format!("http://127.0.0.1:{}/jmap/session", s.jmap).as_str()));
    block_on(engine.remove_account(account.id)).unwrap();

    // A server of its own: a last request of the account above must not look like one to a place nobody trusts.
    let s = Fixture::jmap(&usual());
    s.call(json!({ "op": "jmapSet", "set": { "token": "short-token" } }));
    let tls = ServerSettings { jmap_url: Some(format!("https://127.0.0.1:{}/.well-known/jmap", s.jmaps)), ..s.jmap_settings() };
    s.call(json!({ "op": "jmap" }));
    let Some(Error::Certificate(c)) = refused("short-token", tls.clone()).incoming else { panic!("no certificate") };
    assert_eq!((c.problem, s.call(json!({ "op": "jmap" }))["requests"].clone()), (CertificateProblem::SelfSigned, json!([])));
    let trusted = ServerSettings { incoming: Endpoint { trusted: Some(c.sha256), ..tls.incoming.clone() }, ..tls };
    let account = block_on(engine.add_account(login("short-token", trusted))).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while store.account(account.id).unwrap().unwrap().status != AccountStatus::Ok { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(50)); }
}

// ------------------------------------------------------------------ folders

/// INBOX, Sent and Trash of [`storage`], and folders of the user's own.
fn with_folders(inbox: &[Mail], folders: Value) -> Value {
    let mut s = storage(inbox);
    s[""]["folders"].as_object_mut().unwrap().extend(folders.as_object().unwrap().clone());
    s
}
fn all(m: &[Mail]) -> Value { json!(m.iter().map(Mail::stored).collect::<Vec<_>>()) }
fn ana(id: &'static str, subject: &'static str, hours: f64) -> Mail { mail(id, "Ana <ana@people.dev>", subject, hours) }
impl App {
    fn folders(&self) -> Vec<String> { self.store.user_folders().unwrap().into_iter().map(|f| f.name).collect() }
    fn own(&self, name: &str) -> i64 { self.store.user_folders().unwrap().into_iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no folder {name}")).id }
    /// What a folder shows, newest first. Nothing if there is no such folder.
    fn within(&self, name: &str) -> Vec<String> {
        let Some(f) = self.store.user_folders().unwrap().into_iter().find(|f| f.name == name) else { return vec![] };
        self.store.threads(&ThreadQuery { folder: Some(f.id), ..ThreadQuery::new(View::Inbox) }).unwrap().threads.into_iter().map(|t| t.subject).collect()
    }
    fn found(&self, subject: &str) -> ThreadSummary { self.store.search(&format!("subject:\"{subject}\""), None, 5).unwrap().into_iter().next().unwrap_or_else(|| panic!("no {subject}")) }
    fn bodies(&self) -> usize { self.server.log().iter().filter(|l| l.contains("BODY.PEEK")).count() }
    fn settled(&self, what: &str) { self.until(what, |a| a.clean() && a.store.folder_changes(a.account).unwrap().is_empty()) }
}
fn refusals(next: impl FnMut() -> Option<Event>) -> Vec<String> { std::iter::from_fn(next).filter_map(|e| if let Event::Refused { text, .. } = e { Some(text) } else { None }).collect() }
fn office() -> Value {
    json!({ "Clients": { "messages": all(&[ana("c1", "Contract", 5.0), ana("c2", "Terms", 6.0), ana("c0", "Before", 24.0 * 400.0)]), "folders": { "A&APE-o &- S&APY-hne": { "messages": all(&[ana("y1", "Yearly", 7.0)]) } } },
        "Travel": { "messages": [] }, "Drafts": { "special-use": "\\Drafts", "messages": all(&[ana("d1", "Unfinished", 1.0)]) }, "Spam": { "messages": all(&[ana("s1", "Win", 1.0)]) } })
}

#[test]
fn folders_of_the_user_appear_with_their_mail() {
    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
    let mut events = a.store.subscribe();
    a.until("the folders", |a| a.within("Clients").len() == 2 && a.within("Clients/Año & Söhne").len() == 1);
    assert_eq!((a.folders(), a.within("Clients")), (["Clients", "Clients/Año & Söhne", "Travel"].map(String::from).to_vec(), vec!["Contract".to_string(), "Terms".into()]));
    // Nowhere else, but a search finds it.
    assert_eq!((a.view(View::Inbox).len(), a.subjects(View::Archive)), (3, vec![]));
    assert_eq!((a.found("Yearly").folders, a.store.folder_unread().unwrap()[&a.own("Clients")]), (vec![a.own("Clients/Año & Söhne")], 2));
    assert!(a.store.search("Unfinished", None, 9).unwrap().is_empty() && a.store.search("Win", None, 9).unwrap().is_empty());
    // Mail that a rule on the server files is there without a fuss.
    a.server.call(json!({ "op": "append", "path": "Travel", "raw": ana("t1", "Tickets", 0.0).raw() }));
    a.engine.sync_now();
    a.until("the tickets", |a| a.within("Travel") == ["Tickets"]);
    assert!(!std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, Event::NewMail { subject, .. } if subject == "Tickets")));
    // Nothing new means nothing read.
    a.server.log();
    a.engine.sync_now();
    a.until("another look", |a| a.server.log().iter().any(|l| l.contains("STATUS")));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!a.server.log().iter().any(|l| l.contains("SELECT \"Clients")));
}

#[test]
fn folders_follow_what_other_apps_do() {
    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
    a.until("the folders", |a| a.within("Clients").len() == 2 && a.within("Clients/Año & Söhne").len() == 1);
    a.bodies();
    let op = |v: Value| { a.server.call(v); a.engine.sync_now(); };
    op(json!({ "op": "flag", "path": "Clients", "id": "<c1@x>", "flag": "\\Seen" }));
    a.until("the flag", |a| !a.found("Contract").unread);
    // From the inbox into a folder, from there into another, and back.
    op(json!({ "op": "move", "path": "INBOX", "id": "<f1@x>", "to": "Travel" }));
    a.until("the move", |a| a.within("Travel") == ["Invoice"] && a.find("Invoice").is_none());
    op(json!({ "op": "move", "path": "Travel", "id": "<f1@x>", "to": "Clients" }));
    a.until("the second move", |a| a.within("Clients").contains(&"Invoice".into()) && a.within("Travel").is_empty());
    op(json!({ "op": "rename", "path": "Clients", "to": "Customers" }));
    a.until("the new name", |a| a.within("Customers").len() == 3 && a.within("Customers/Año & Söhne") == ["Yearly"]);
    assert!(!a.folders().contains(&"Clients".into()));
    // All of that without downloading anything twice.
    assert_eq!(a.bodies(), 0);
    op(json!({ "op": "move", "path": "Customers", "id": "<f1@x>", "to": "INBOX" }));
    a.until("the way back", |a| a.find("Invoice").is_some() && a.within("Customers").len() == 2);
    op(json!({ "op": "delete", "path": "Customers", "id": "<c2@x>" }));
    a.until("the deletion", |a| a.store.search("Terms", None, 9).unwrap().is_empty());
    op(json!({ "op": "move", "path": "Customers", "id": "<c1@x>", "to": "Trash" }));
    a.until("the bin", |a| a.subjects(View::Trash) == ["Contract"]);
    op(json!({ "op": "remove", "path": "Customers/Año & Söhne" }));
    a.until("the folder to go", |a| a.folders() == ["Customers", "Travel"] && a.store.search("Yearly", None, 9).unwrap().is_empty());
    a.server.call(json!({ "op": "renumber", "path": "INBOX" }));
    a.until("a new line", |a| a.status() == AccountStatus::Ok && a.view(View::Inbox).len() == 3);
}

#[test]
fn mail_moves_into_folders_and_out_again() {
    for plugins in [FULL.to_vec(), FULL.iter().copied().filter(|p| *p != "MOVE").collect()] {
        let a = App::connecting(Fixture::start(&plugins, with_folders(&usual(), office()), ""));
        a.until("the folders", |a| a.within("Clients").len() == 2 && a.within("Clients/Año & Söhne").len() == 1);
        a.bodies();
        let (lunch, year) = (a.id("Lunch"), a.own("Clients/Año & Söhne"));
        a.store.act(Action::Move(year), &[lunch]).unwrap();
        assert!(a.find("Lunch").is_none() && a.within("Clients/Año & Söhne").len() == 2);
        a.settled("the move");
        assert_eq!(a.server.ids("Clients/Año & Söhne"), ["<a1@x>", "<a2@x>", "<y1@x>"]);
        // Into a folder that does not exist yet, with everything in one go.
        let new = a.store.create_folder(a.account, "Reisen/Köln").unwrap();
        let undo = a.store.act(Action::Move(new), &[lunch]).unwrap();
        a.settled("the new folder");
        assert_eq!(a.server.ids("Reisen/Köln"), ["<a1@x>", "<a2@x>"]);
        a.store.undo(&undo).unwrap();
        a.settled("the way back");
        assert_eq!((a.server.ids("Reisen/Köln").len(), a.server.ids("Clients/Año & Söhne").len()), (0, 3));
        // The rest works from a folder as from anywhere.
        let (contract, terms, yearly) = (a.found("Contract").id, a.found("Terms").id, a.found("Yearly").id);
        a.store.act(Action::MarkRead, &[contract]).unwrap();
        a.store.act(Action::Star, &[contract]).unwrap();
        a.store.act(Action::Archive, &[terms]).unwrap();
        a.store.act(Action::Trash, &[yearly]).unwrap();
        a.store.act(Action::MoveToInbox, &[lunch]).unwrap();
        a.settled("all of it");
        let (_, flags) = a.server.list("Clients").into_iter().find(|m| m.0 == "<c1@x>").unwrap();
        assert!(flags.contains(&"\\Seen".into()) && flags.contains(&"\\Flagged".into()), "{flags:?}");
        assert_eq!((a.server.ids("Archive"), a.server.ids("Trash")), (vec!["<c2@x>".to_string()], vec!["<y1@x>".to_string()]));
        assert!(a.server.ids("INBOX").contains(&"<a1@x>".into()) && a.find("Lunch").is_some());
        assert_eq!(a.bodies(), 0);
    }
}

#[test]
fn a_move_the_server_refuses_is_taken_back() {
    // No safe way to move anything.
    let plain: Vec<&str> = FULL.iter().copied().filter(|p| !["MOVE", "UIDPLUS"].contains(p)).collect();
    let a = App::connecting(Fixture::start(&plain, with_folders(&usual(), office()), ""));
    let mut events = a.store.subscribe();
    a.until("the folders", |a| a.within("Clients").len() == 2);
    a.store.act(Action::Move(a.own("Travel")), &[a.id("Lunch")]).unwrap();
    a.until("Lunch to be back", |a| a.find("Lunch").is_some() && a.clean());
    assert!(refusals(|| events.try_recv().ok()).concat().contains("no safe way") && a.server.ids("INBOX").len() == 5);

    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
    let mut events = a.store.subscribe();
    a.until("the folders", |a| a.within("Clients").len() == 2);
    a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "NO [OVERQUOTA] Too much mail" }));
    a.store.act(Action::MarkRead, &[a.id("Lunch")]).unwrap();
    a.store.act(Action::Move(a.own("Travel")), &[a.id("Lunch")]).unwrap();
    a.until("Lunch to be back", |a| a.find("Lunch").is_some_and(|t| !t.unread) && a.clean());
    assert!(refusals(|| events.try_recv().ok()).concat().contains("Too much mail"));
    for (command, f) in [("CREATE", (|a| { a.store.create_folder(a.account, "New").unwrap(); }) as fn(&App)), ("RENAME", |a| a.store.rename_folder(a.own("Clients"), "Customers").unwrap()), ("DELETE", |a| a.store.delete_folder(a.own("Travel")).unwrap())] {
        a.server.call(json!({ "op": "refuse", "command": command, "answer": "NO Not today" }));
        f(&a);
        assert_ne!(a.folders(), ["Clients", "Clients/Año & Söhne", "Travel"]);
        a.until(command, |a| a.folders() == ["Clients", "Clients/Año & Söhne", "Travel"]);
        assert!(refusals(|| events.try_recv().ok()).concat().contains("Not today"), "{command}");
    }
    assert_eq!(a.within("Clients").len(), 2);
}

#[test]
fn folders_are_made_renamed_and_deleted_on_the_server() {
    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
    let mut events = a.store.subscribe();
    a.until("the folders", |a| a.within("Clients").len() == 2 && a.within("Clients/Año & Söhne").len() == 1);
    a.bodies();
    a.store.rename_folder(a.own("Clients"), "Kunden").unwrap();
    a.store.rename_folder(a.own("Kunden/Año & Söhne"), "Jahr").unwrap();
    a.store.delete_folder(a.own("Travel")).unwrap();
    // The line drops before the server has heard of it.
    a.server.call(json!({ "op": "drop" }));
    a.settled("the changes");
    let there: Vec<String> = serde_json::from_value(a.server.call(json!({ "op": "folders" }))).unwrap();
    assert!(there.contains(&"Kunden/Jahr".into()) && !there.iter().any(|f| f.starts_with("Clients") || f == "Travel"), "{there:?}");
    a.engine.sync_now();
    a.until("another look", |a| a.within("Kunden").len() == 2 && a.within("Kunden/Jahr") == ["Yearly"]);
    assert_eq!(a.bodies(), 0);
    // It looks empty here, but old mail is in it.
    for subject in ["Contract", "Terms"] { a.store.act(Action::Archive, &[a.found(subject).id]).unwrap(); }
    a.store.act(Action::Archive, &[a.found("Yearly").id]).unwrap();
    a.settled("an empty folder");
    a.store.delete_folder(a.own("Kunden/Jahr")).unwrap();
    a.store.delete_folder(a.own("Kunden")).unwrap();
    a.until("the refusal", |a| a.folders() == ["Kunden"] && a.store.folder_changes(a.account).unwrap().is_empty());
    assert!(refusals(|| events.try_recv().ok()).concat().contains("does not show"));
    assert_eq!(a.server.ids("Kunden"), ["<c0@x>"]);
}

#[test]
fn a_big_folder_does_not_hold_up_the_inbox() {
    let big: Vec<Mail> = (0..700).map(|i| ana(Box::leak(format!("b{i}").into_boxed_str()), Box::leak(format!("Big {i}").into_boxed_str()), 2.0 + f64::from(i) / 10.0)).rev().collect();
    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), json!({ "Big": { "messages": all(&big) } })), ""));
    a.until("the first part", |a| a.within("Big").len() >= 25);
    // Newest first, and new mail comes in between.
    assert_eq!(a.within("Big")[0], "Big 0");
    a.server.append(&ana("now", "Right now", 0.0));
    a.until("the new mail", |a| a.find("Right now").is_some());
    let count = |a: &App| a.store.search_in("subject:Big", None, Some(a.own("Big")), None, 1000).unwrap().len();
    assert!(count(&a) < 700, "too late to tell");
    a.until("the rest", |a| count(a) == 700);
}

fn gmail(inbox: &[Mail], labels: &[(&str, &[&str])]) -> App {
    let plugins = [FULL, &["X-GM-EXT-1", "categories", "labels"]].concat();
    let stored = |m: &Mail| { let mut v = m.stored(); v["X-GM-LABELS"] = json!(labels.iter().find(|l| l.0 == m.id).map_or(&[][..], |l| l.1)); v };
    let lonely = ana("z9", "Only archived", 6.0);
    let archive: Vec<Value> = inbox.iter().chain([&lonely]).map(stored).collect();
    let storage = json!({ "INBOX": { "messages": inbox.iter().map(stored).collect::<Vec<_>>() }, "": { "separator": "/", "folders": { "Clients": { "folders": { "A&APE-o": { "messages": all(inbox) } } }, "Travel": {}, "[Gmail]": { "flags": ["\\Noselect"], "folders": {
        "All Mail": { "special-use": "\\All", "messages": archive }, "Sent Mail": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash" }, "Spam": { "special-use": "\\Junk" } } } } } });
    App::new(Fixture::start(&plugins, storage, ""))
}

#[test]
fn gmail_labels_go_both_ways() {
    let a = gmail(&usual(), &[("f1", &["Clients/A&APE-o", "Travel"]), ("z9", &["Travel", "\\Important"])]);
    assert!(a.store.accounts().unwrap()[0].labels);
    assert_eq!(a.folders(), ["Clients", "Clients/Año", "Travel"]);
    assert_eq!((a.within("Travel"), a.within("Clients/Año")), (vec!["Invoice".to_string(), "Only archived".into()], vec!["Invoice".to_string()]));
    assert_eq!((a.find("Invoice").unwrap().folders.len(), a.subjects(View::Archive)), (2, vec!["Only archived".to_string()]));
    // Labels are not read as folders: that would be everything once more.
    assert!(!a.server.log().iter().any(|l| l.contains("SELECT \"Clients")));
    let there = |a: &App, path: &str, id: &str| -> Vec<String> { serde_json::from_value::<Vec<String>>(a.server.call(json!({ "op": "labels", "path": path, "id": id }))).unwrap().iter().map(|l| ugot_core::folders::decode(l)).collect() };

    let (invoice, lunch, lonely) = (a.id("Invoice"), a.id("Lunch"), a.found("Only archived").id);
    a.store.act(Action::Unlabel(a.own("Clients/Año")), &[invoice]).unwrap();
    a.store.act(Action::Label(a.own("Clients/Año")), &[lonely]).unwrap();
    let new = a.store.create_folder(a.account, "Größe \"XL\"");
    assert!(new.is_err());
    let new = a.store.create_folder(a.account, "Größe & XL").unwrap();
    a.store.act(Action::Label(new), &[lunch]).unwrap();
    a.settled("the labels");
    assert_eq!(there(&a, "INBOX", "<f1@x>"), ["Travel", "\\Inbox"]);
    assert!(there(&a, "[Gmail]/All Mail", "<z9@x>").contains(&"Clients/Año".into()));
    assert!(["<a1@x>", "<a2@x>"].iter().all(|id| there(&a, "INBOX", id).contains(&"Größe & XL".into())));
    a.engine.sync_now();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((a.within("Größe & XL"), a.find("Invoice").unwrap().folders), (vec!["Lunch".to_string()], vec![a.own("Travel")]));

    // Moving is a label and out of the inbox.
    let undo = a.store.act(Action::Move(a.own("Travel")), &[lunch]).unwrap();
    a.settled("the move");
    assert!(!a.server.ids("INBOX").contains(&"<a1@x>".into()) && a.find("Lunch").is_none() && a.within("Travel").contains(&"Lunch".into()));
    a.store.undo(&undo).unwrap();
    a.settled("the way back");
    assert!(a.server.ids("INBOX").contains(&"<a1@x>".into()) && !there(&a, "INBOX", "<a1@x>").contains(&"Travel".into()));

    // Changed in Gmail itself.
    a.server.call(json!({ "op": "labels", "path": "INBOX", "id": "<f1@x>", "set": ["\\Inbox", "Clients", "Brand new"] }));
    a.server.call(json!({ "op": "make", "path": "Brand new" }));
    a.engine.sync_now();
    a.until("the other labels", |a| a.within("Brand new") == ["Invoice"] && a.within("Clients") == ["Invoice"] && !a.within("Travel").contains(&"Invoice".into()));

    // Without its label the mail stays.
    a.store.delete_folder(a.own("Clients/Año")).unwrap();
    a.settled("the deletion");
    assert!(a.view(View::Archive).iter().any(|t| t.subject == "Only archived") && !a.folders().contains(&"Clients/Año".into()));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "command": "UID STORE [0-9]+ [+]X-GM", "answer": "NO Label too long" }));
    a.store.act(Action::Label(a.own("Clients")), &[lonely]).unwrap();
    a.until("the label to go", |a| a.clean() && a.found("Only archived").folders == [a.own("Travel")]);
    assert!(refusals(|| events.try_recv().ok()).concat().contains("too long"));
}

#[test]
fn jmap_mailboxes_of_the_user() {
    let a = App::jmap(Fixture::jmap(&usual()));
    let boxes = |a: &App| -> Vec<String> { let mut v: Vec<String> = serde_json::from_value(a.server.call(json!({ "op": "jmapBoxes" }))).unwrap(); v.sort(); v.retain(|b| !["Archive", "Drafts", "Inbox", "Sent", "Trash"].contains(&b.as_str())); v };
    assert_eq!(a.folders(), ["Work"]);
    a.server.call(json!({ "op": "jmapBox", "box": { "id": "Px", "name": "Año", "parentId": "Pw" } }));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("w1", "Shift", 1.0).raw(), "to": "Px" }));
    a.until("the mail in it", |a| a.within("Work/Año") == ["Shift"]);
    // In the inbox and in a mailbox of the user at once.
    a.server.call(json!({ "op": "jmapPatch", "id": "<f1@x>", "patch": { "mailboxIds": { "Pi": true, "Pw": true } } }));
    a.until("both", |a| a.within("Work") == ["Invoice"] && a.find("Invoice").is_some());
    assert_eq!((a.view(View::Inbox).len(), a.subjects(View::Archive)), (3, vec![]));

    let (lunch, invoice) = (a.id("Lunch"), a.id("Invoice"));
    let undo = a.store.act(Action::Move(a.own("Work/Año")), &[lunch]).unwrap();
    a.store.act(Action::Archive, &[invoice]).unwrap();
    a.settled("the move");
    assert_eq!((a.there("a1").0, a.there("f1").0), ("Año".into(), "Archive,Work".into()));
    a.store.undo(&undo).unwrap();
    a.settled("the way back");
    assert_eq!(a.there("a1").0, "Inbox");
    let new = a.store.create_folder(a.account, "Work/Deep/Er").unwrap();
    a.store.act(Action::Move(new), &[lunch]).unwrap();
    a.store.rename_folder(a.own("Work/Año"), "Year").unwrap();
    a.settled("the new mailbox");
    assert_eq!((boxes(&a), a.there("a2").0), (["Deep/Er", "Work", "Work/Deep", "Work/Year"].map(String::from).to_vec(), "Er".into()));
    a.engine.sync_now();
    a.until("the same here", |a| a.folders() == ["Work", "Work/Deep", "Work/Deep/Er", "Work/Year"] && a.within("Work/Deep/Er") == ["Lunch"]);

    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "jmapSet", "set": { "refuse": "Read only today" } }));
    a.store.act(Action::Move(a.own("Work")), &[lunch]).unwrap();
    a.store.rename_folder(a.own("Work"), "Play").unwrap();
    a.until("both to be taken back", |a| a.clean() && a.within("Work/Deep/Er") == ["Lunch"]);
    let said = refusals(|| events.try_recv().ok());
    assert!(said.len() == 2 && said.iter().all(|s| s.contains("Read only today")), "{said:?}");
    a.server.call(json!({ "op": "jmapSet", "set": { "refuse": null } }));
    a.store.act(Action::Trash, &[a.found("Shift").id]).unwrap();
    a.store.delete_folder(a.own("Work/Year")).unwrap();
    a.settled("the end of it");
    assert_eq!((a.there("w1").0.as_str(), boxes(&a).contains(&"Work/Year".into())), ("Trash", false));
}

// ------------------------------------------------------- outages and health

mod health {
    use super::*;
    use ugot_core::health::{Health, Lane, State};
    use ugot_mail::health::{Pace, NOTIFY};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// The network of the Mac: 0 for none, otherwise which one.
    type Net = Arc<AtomicUsize>;
    struct Out { a: App, net: Net, events: Mutex<tokio::sync::broadcast::Receiver<Event>> }
    impl std::ops::Deref for Out { type Target = App; fn deref(&self) -> &App { &self.a } }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn quick(net: &Net) -> Pace {
        let net = net.clone();
        Pace { poll: ms(300), retry: ms(150), longest: ms(600), rejected: ms(60_000), answer: ms(500), tick: ms(40), alarm: ms(700), send_alarm: ms(700), network: Arc::new(move || Some(net.load(SeqCst)).filter(|n| *n > 0).map(|n| n.to_string())) }
    }
    fn out(server: Fixture, settings: ServerSettings, change: impl Fn(&mut Pace)) -> Out {
        let net: Net = Arc::new(AtomicUsize::new(1));
        let mut pace = quick(&net);
        change(&mut pace);
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let events = Mutex::new(store.subscribe());
        let engine = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace, ..server.services() }).unwrap();
        let account = block_on(engine.add_account(login("testpass", settings))).unwrap().id;
        let o = Out { a: App { engine, store, secrets, account, server }, net, events };
        o.until("the first sync", |a| a.get().state == State::Ok);
        o
    }
    fn imap(change: impl Fn(&mut Pace)) -> Out { let s = Fixture::start(FULL, storage(&usual()), ""); let set = s.settings(); out(s, set, change) }
    impl App {
        fn health(&self) -> Health { self.store.health(self.account) }
        fn get(&self) -> Lane { self.health().receiving }
        fn put(&self) -> Lane { self.health().sending }
        fn gate(&self, what: &str, mode: &str) { self.server.call(json!({ "op": "gate", "what": what, "mode": mode })); }
        fn tries(&self, what: &str) -> i64 { self.server.call(json!({ "op": "tries", "what": what })).as_i64().unwrap() }
        fn out_status(&self) -> Option<(SendStatus, bool)> { self.store.outgoing().unwrap().first().map(|o| (o.status, o.tried)) }
    }
    impl Out {
        fn alerts(&self) -> Vec<(String, String)> {
            let mut e = self.events.lock().unwrap();
            let mut v = vec![];
            while let Ok(e) = e.try_recv() { if let Event::Alert { tag, title, .. } = e { v.push((tag, title)); } }
            v
        }
        fn waits_in(&self, state: State) { self.until(&format!("{state:?}"), |a| { let l = a.get(); l.state == state && l.trouble.is_some() && l.detail.is_some() }); }
        /// Mail that arrives after the outage shows that it is really over.
        fn recovers(&self) {
            self.until("recovery", |a| { let l = a.get(); l.state == State::Ok && l.trouble.is_none() && l.detail.is_none() });
            self.until("the account to be well", |a| a.status() == AccountStatus::Ok);
        }
    }

    #[test]
    fn a_server_that_goes_away_and_comes_back() {
        let a = imap(|_| ());
        let before = a.get().ok_at.unwrap();
        a.until("another answer at rest", |a| a.get().ok_at.unwrap() > before);
        a.gate("imap", "down");
        a.waits_in(State::Silent);
        let (last, began) = (a.get().ok_at.unwrap(), a.get().trouble.unwrap());
        assert!(a.get().detail.unwrap().contains("could not reach"), "{:?}", a.get());
        a.until("a time for the next try", |a| a.get().next_try.is_some());
        std::thread::sleep(ms(500));
        assert_eq!((a.get().ok_at, a.get().trouble), (Some(last), Some(began)), "an attempt is not an answer");
        assert_eq!(a.put().trouble, None, "only getting mail fails");
        a.gate("imap", "ok");
        a.recovers();
        a.server.append(&mail("back", "Eve <eve@people.dev>", "We are back", 0.0));
        a.until("new mail", |a| a.find("We are back").is_some());
        let states: Vec<State> = a.store.incidents().iter().rev().map(|i| i.state).collect();
        assert_eq!(states, [State::Silent, State::Ok]);
    }

    #[test]
    fn a_bridge_that_was_quit_is_named() {
        let s = Fixture::start(FULL, storage(&usual()), "");
        let set = ServerSettings { bridge: true, ..s.settings() };
        let a = out(s, set.clone(), |_| ());
        a.gate("imap", "down"); a.gate("smtp", "down");
        a.waits_in(State::NoBridge);
        assert!(a.get().detail.unwrap().contains("Start it on this computer"), "{:?}", a.get());
        // The same words when the account is added or signed in to again.
        let r = block_on(a.engine.add_account(login("testpass", set.clone()))).unwrap_err();
        assert!(matches!((&r.incoming, &r.outgoing), (Some(Error::NoBridge), Some(Error::NoBridge))), "{r:?}");
        a.gate("imap", "ok"); a.gate("smtp", "ok");
        a.recovers();
        // It runs, but says nothing: that is something else.
        a.gate("imap", "hang");
        a.waits_in(State::Silent);
    }

    #[test]
    fn a_silent_line_is_found_out_and_never_called_up_to_date() {
        let a = imap(|_| ());
        a.gate("imap", "hang");
        a.waits_in(State::Silent);
        assert!(a.get().detail.unwrap().contains("stopped answering"), "{:?}", a.get());
        a.gate("imap", "ok");
        a.recovers();
        // Also without IDLE, where resting says nothing about the line.
        let s = Fixture::start(&["SPECIAL-USE", "UIDPLUS", "MOVE", "AUTH-PLAIN", "SASL-IR"], storage(&usual()), "");
        let set = s.settings();
        let b = out(s, set, |_| ());
        b.gate("imap", "hang");
        b.waits_in(State::Silent);
    }

    #[test]
    fn busy_is_not_the_same_as_gone_and_a_refused_login_is_not_repeated() {
        let a = imap(|_| ());
        a.gate("imap", "busy");
        a.waits_in(State::Busy);
        assert!(a.get().detail.unwrap().contains("Too many connections"));
        a.server.call(json!({ "op": "refuse", "command": "AUTHENTICATE", "answer": "NO [AUTHENTICATIONFAILED] Invalid credentials" }));
        a.gate("imap", "ok");
        a.waits_in(State::SignIn);
        assert_eq!(a.status(), AccountStatus::SignIn);
        let n = a.tries("imap");
        a.engine.sync_now();
        a.net.store(2, SeqCst);
        std::thread::sleep(ms(400));
        assert!(a.tries("imap") <= n + 1, "at most once for another network");
        a.server.call(json!({ "op": "refuse" }));
        // The user asks for this one.
        a.engine.check(a.account);
        a.recovers();
    }

    #[test]
    fn offline_is_the_mac_and_the_network_coming_back_is_noticed_at_once() {
        // Without the network watch both waits would be far too long.
        let a = imap(|p| (p.poll, p.retry, p.longest) = (ms(60_000), ms(60_000), ms(60_000)));
        a.gate("", "down");
        a.net.store(0, SeqCst);
        a.waits_in(State::Offline);
        assert!(!a.store.network().unwrap().online);
        a.send(draft("x@people.dev", "From the train", "x"));
        a.until("the message to wait", |a| a.out_status() == Some((SendStatus::Queued, true)));
        a.gate("", "ok");
        a.net.store(2, SeqCst);
        a.recovers();
        a.until("it to go out", |a| a.server.received().len() == 1 && a.out_status().is_none());
        assert!(a.store.network().unwrap().online && a.put().trouble.is_none() && a.health().sent_at.is_some());
        let mac: Vec<State> = a.store.incidents().iter().rev().filter(|i| i.account_id.is_none()).map(|i| i.state).collect();
        assert_eq!(mac, [State::Offline, State::Ok]);
    }

    #[test]
    fn another_network_replaces_a_line_that_may_be_dead() {
        let a = imap(|p| (p.poll, p.retry) = (ms(60_000), ms(60_000)));
        let n = a.tries("imap");
        a.net.store(2, SeqCst);
        a.until("a new line", |a| a.tries("imap") > n && a.get().state == State::Ok);
        assert!(a.store.incidents().is_empty(), "nothing the user needs to know");
    }

    #[test]
    fn try_now_does_not_wait() {
        let a = imap(|p| (p.retry, p.longest) = (ms(60_000), ms(60_000)));
        a.gate("imap", "down");
        a.waits_in(State::Silent);
        a.gate("imap", "ok");
        std::thread::sleep(ms(200));
        assert!(a.get().trouble.is_some());
        a.engine.check(a.account);
        a.recovers();
        a.until("word from the sending server", |a| a.put().state == State::Ok);
        assert!(a.health().sent_at.is_none() && a.server.received().is_empty());
    }

    #[test]
    fn only_sending_fails_and_the_message_goes_out_later_once() {
        let a = imap(|_| ());
        for mode in ["down", "hang", "busy"] {
            a.gate("smtp", mode);
            a.send(draft("x@people.dev", mode, "x"));
            let want = if mode == "busy" { State::Busy } else { State::Silent };
            a.until("trouble with sending", |a| a.put().state == want && a.out_status() == Some((SendStatus::Queued, true)));
            assert_eq!(a.get().trouble, None, "mail still comes in");
            assert!(a.store.outbox().unwrap()[0].error.is_some());
            a.gate("smtp", "ok");
            a.until("it to be sent", |a| a.out_status().is_none());
            a.until("sending to be well", |a| a.put().state == State::Ok);
        }
        let got: Vec<String> = a.server.received().iter().map(|r| r["subject"].as_str().unwrap().into()).collect();
        assert_eq!(got, ["down", "hang", "busy"]);
    }

    #[test]
    fn refusals_are_shown_and_a_message_can_be_tried_again() {
        let a = imap(|_| ());
        // About this one message: sending itself is fine.
        a.send(draft("nobody@people.dev", "To nobody", "x"));
        assert!(a.failure().contains("nobody@people.dev"));
        assert_eq!(a.put().trouble, None);
        a.until("the user to be told", |a| a.store.setting::<Vec<i64>>("told_unsent").unwrap().is_some_and(|t| t.len() == 1));
        a.store.cancel_send(a.store.outbox().unwrap()[0].id).unwrap();
        // "Later" is not "no".
        a.server.call(json!({ "op": "smtp", "mode": "later" }));
        a.send(draft("x@people.dev", "Greylisted", "x"));
        a.until("another try to be planned", |a| a.out_status() == Some((SendStatus::Queued, true)));
        a.server.call(json!({ "op": "smtp", "mode": "" }));
        a.until("it to be sent", |a| a.server.received().len() == 1);
        // A refused login waits for the user, then the same message goes out.
        a.server.call(json!({ "op": "smtp", "mode": "refuse" }));
        let id = a.send(draft("x@people.dev", "Locked out", "x"));
        a.failure();
        a.until("the user to be told", |a| a.store.setting::<Vec<i64>>("told_unsent").unwrap().is_some_and(|t| t == [id]));
        assert_eq!((a.put().state, a.get().state), (State::SignIn, State::Ok));
        a.server.call(json!({ "op": "smtp", "mode": "" }));
        a.store.send_again(id).unwrap();
        a.until("it to be sent", |a| a.server.received().len() == 2 && a.put().state == State::Ok);
        let alerts: Vec<String> = a.alerts().into_iter().map(|x| x.1).collect();
        assert_eq!(alerts, ["A message was not sent"; 2]);
    }

    #[test]
    fn sending_heals_without_a_message() {
        let a = imap(|_| ());
        a.gate("smtp", "down");
        let id = a.send(draft("x@people.dev", "Never mind", "x"));
        a.until("trouble", |a| a.put().trouble.is_some() && a.out_status() == Some((SendStatus::Queued, true)));
        a.until("taking it back", |a| a.store.cancel_send(id).unwrap().is_some());
        a.gate("smtp", "ok");
        a.until("it to be over", |a| a.put().state == State::Ok);
        assert!(a.server.received().is_empty());
    }

    #[test]
    fn the_user_is_told_once_and_only_when_it_lasts() {
        // Long enough for a slow computer to be back in time.
        let a = imap(|p| p.alarm = ms(1500));
        a.gate("imap", "down");
        a.waits_in(State::Silent);
        a.gate("imap", "ok");
        a.recovers();
        assert!(a.alerts().is_empty(), "a short outage is no news");
        a.gate("imap", "down");
        std::thread::sleep(ms(2200));
        a.gate("imap", "ok");
        a.recovers();
        std::thread::sleep(ms(200));
        assert_eq!(a.alerts(), [("status:me@test.dev".to_string(), "me@test.dev is not getting mail".to_string()), ("status:me@test.dev".into(), "Mail is coming in again".into())]);
        // Not while the Mac is offline, and not when the user does not want it.
        a.gate("imap", "down");
        a.net.store(0, SeqCst);
        std::thread::sleep(ms(1200));
        a.store.set_setting(NOTIFY, &false).unwrap();
        a.net.store(1, SeqCst);
        std::thread::sleep(ms(2200));
        a.gate("imap", "ok");
        a.recovers();
        assert!(a.alerts().is_empty());
    }

    #[test]
    fn pop_and_jmap_tell_the_same_story() {
        let s = Fixture::pop(&usual());
        let set = s.pop_settings();
        let p = out(s, set, |_| ());
        let s = Fixture::jmap(&usual());
        let set = s.jmap_settings();
        let j = out(s, set, |_| ());
        for (a, what) in [(&p, "pop"), (&j, "jmap")] {
            for (mode, state) in [("down", State::Silent), ("busy", State::Busy), ("hang", State::Silent)] {
                a.gate(what, mode);
                a.waits_in(state);
                a.gate(what, "ok");
                a.recovers();
            }
        }
        // With JMAP the same server also sends.
        j.gate("jmap", "down");
        j.send(draft("x@people.dev", "Both ways", "x"));
        j.until("both to fail", |a| a.put().trouble.is_some() && a.get().trouble.is_some());
        j.gate("jmap", "ok");
        j.until("it to be sent", |a| a.out_status().is_none() && a.put().state == State::Ok);
        assert_eq!(j.server.call(json!({ "op": "jmap" }))["sent"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn starting_during_an_outage_does_not_say_all_is_well() {
        let a = imap(|_| ());
        let (store, secrets) = (a.store.clone(), a.secrets.clone());
        let last = a.get().ok_at;
        a.engine.shutdown();
        a.gate("imap", "hang");
        let engine = Engine::start_with(store.clone(), secrets, Config::default(), Services { pace: quick(&a.net), ..a.server.services() }).unwrap();
        assert_eq!(store.health(a.account).receiving.state, State::Connecting);
        a.waits_in(State::Silent);
        assert!(a.get().ok_at >= last);
        engine.shutdown();
    }

    #[test]
    fn the_first_download_says_how_far_it_is() {
        let many: Vec<Mail> = (0..60).map(|i| { let id: &'static str = Box::leak(format!("m{i}").into_boxed_str()); mail(id, "Ana <ana@people.dev>", id, i as f64) }).collect();
        let s = Fixture::start(FULL, storage(&many), "");
        let net: Net = Arc::new(AtomicUsize::new(1));
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let mut events = store.subscribe();
        let engine = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace: quick(&net), ..s.services() }).unwrap();
        let seen = std::thread::spawn({ let store = store.clone(); move || { let mut v = vec![]; while let Ok(_) = block_on(events.recv()) { let h = store.health(1); if h.receiving.state == State::Fetching { v.extend(h.progress); } if h.receiving.state == State::Ok { break; } } v } });
        let account = block_on(engine.add_account(login("testpass", s.settings()))).unwrap().id;
        let a = App { engine, store, secrets, account, server: s };
        a.until("the first sync", |a| a.get().state == State::Ok);
        let seen = seen.join().unwrap();
        assert!(seen.iter().any(|p| p.1 == 60 && p.0 > 0 && p.0 < 60), "{seen:?}");
        assert_eq!(a.health().progress, None);
    }
}

// -------------------------------------------- spam, blocking, deleting for good

/// With a junk folder that has recent and old mail in it.
fn with_junk(plugins: &[&str], inbox: &[Mail]) -> App {
    let bad = |id, subject, hours| mail(id, "Prince <prince@spam.dev>", subject, hours);
    App::new(Fixture::start(plugins, with_folders(inbox, json!({ "Junk": { "special-use": "\\Junk", "messages": all(&[bad("s1", "You won", 1.0), bad("s2", "Won last year", 24.0 * 60.0)]) } })), ""))
}

#[test]
fn spam_goes_both_ways_without_a_sound() {
    let a = with_junk(FULL, &usual());
    let mut events = a.store.subscribe();
    a.until("the junk", |a| a.subjects(View::Spam) == ["You won"]);
    assert!(a.folders().is_empty() && a.store.search("won", None, 5).unwrap().is_empty());
    let (invoice, won) = (a.id("Invoice"), a.view(View::Spam)[0].id);
    let undo = a.store.act(Action::Spam, &[invoice]).unwrap();
    a.until("the report", |a| a.clean() && a.server.ids("Junk") == ["<f1@x>", "<s1@x>", "<s2@x>"]);
    a.store.undo(&undo).unwrap();
    a.store.act(Action::NotSpam, &[won]).unwrap();
    a.until("both in the inbox", |a| a.clean() && a.server.ids("Junk") == ["<s2@x>"] && a.server.ids("INBOX").len() == 6);
    assert!(a.find("You won").is_some() && a.find("Invoice").is_some());
    // Another app reports one: it is found there, not lost.
    a.server.call(json!({ "op": "move", "path": "INBOX", "id": "<n1@x>", "to": "Junk" }));
    a.engine.sync_now();
    a.until("the other app's report", |a| a.subjects(View::Spam) == ["Big sale"]);
    assert!(!std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, Event::NewMail { .. })));
}

#[test]
fn a_junk_folder_is_made_only_when_it_is_needed() {
    let a = start(FULL, &usual());
    let there = |a: &App| serde_json::from_value::<Vec<String>>(a.server.call(json!({ "op": "folders" }))).unwrap();
    assert!(!there(&a).iter().any(|f| f == "Junk"));
    a.store.act(Action::Spam, &[a.id("Invoice")]).unwrap();
    a.until("the new junk folder", |a| a.clean() && there(a).iter().any(|f| f == "Junk"));
    assert_eq!(a.server.ids("Junk"), ["<f1@x>"]);
}

#[test]
fn emptying_the_bin_erases_exactly_that() {
    let a = with_junk(FULL, &usual());
    a.store.act(Action::Trash, &[a.id("Invoice")]).unwrap();
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.until("the bin", |a| a.clean() && a.server.ids("Trash").len() == 3);
    // One is rescued in another app before we empty it.
    a.server.call(json!({ "op": "move", "path": "Trash", "id": "<f1@x>", "to": "INBOX" }));
    a.server.log();
    let (ids, n) = a.store.discarded(View::Trash, None, None).unwrap();
    assert_eq!((ids.len(), n), (3, 2));
    a.store.purge(&ids).unwrap();
    a.until("an empty bin", |a| a.clean() && a.server.ids("Trash").is_empty());
    a.until("the rescued one", |a| a.find("Invoice").is_some());
    assert_eq!(a.server.ids("INBOX"), ["<f1@x>", "<n1@x>", "<old@x>"]);
    let log = a.server.log();
    assert!(log.iter().any(|l| l.contains("UID EXPUNGE")) && !log.iter().any(|l| l.ends_with(" EXPUNGE")));
    // Thrown away and erased before the server heard of either.
    a.store.act(Action::Trash, &[a.id("Big sale")]).unwrap();
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.until("gone at once", |a| a.clean() && a.server.ids("INBOX") == ["<f1@x>", "<old@x>"] && a.server.ids("Trash").is_empty());
}

#[test]
fn what_the_server_will_not_erase_comes_back() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "UIDPLUS").collect();
    let a = with_junk(&plugins, &usual());
    let events = std::cell::RefCell::new(a.store.subscribe());
    a.until("the junk", |a| a.view(View::Spam).len() == 1);
    a.store.purge(&a.store.discarded(View::Spam, None, None).unwrap().0).unwrap();
    // The answer can be here before anyone looks, so what is waited for is the refusal and not the empty folder.
    a.until("the refusal", |_| refusals(|| events.borrow_mut().try_recv().ok()).iter().any(|r| r.contains("no safe way")));
    a.until("it back", |a| a.view(View::Spam).len() == 1);
    assert!(a.server.ids("Junk").len() == 2);
}

#[test]
fn blocked_mail_is_moved_on_the_server() {
    let a = start(FULL, &usual());
    a.store.block("pest@x.dev", Role::Trash).unwrap();
    let mut events = a.store.subscribe();
    a.server.append(&mail("p1", "Pest <Pest@x.dev>", "Again", 0.0));
    a.until("the bin", |a| a.server.ids("Trash") == ["<p1@x>"] && a.clean());
    assert!(a.find("Again").is_none() && !std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, Event::NewMail { .. })));
}

#[test]
fn gmail_has_its_own_spam_folder() {
    let a = gmail(&[ana("g1", "Offer", 1.0), ana("g2", "Real", 2.0)], &[]);
    a.store.act(Action::Spam, &[a.id("Offer")]).unwrap();
    a.until("Gmail's spam", |a| a.clean() && a.server.ids("[Gmail]/Spam") == ["<g1@x>"]);
    a.store.purge(&a.store.discarded(View::Spam, None, None).unwrap().0).unwrap();
    a.until("erased", |a| a.clean() && a.server.ids("[Gmail]/Spam").is_empty());
}

#[test]
fn the_source_is_the_message_as_it_came() {
    let raw = invoice();
    let same = |v: Vec<u8>| { let s = String::from_utf8_lossy(&v).into_owned(); assert!(s.contains("Message-ID: <f1@x>") && s.contains("UERGREFUQQ=="), "{s}") };
    let a = start(FULL, &[raw]);
    same(block_on(a.engine.source(a.messages(a.id("Invoice"))[0].id)).unwrap());
    let a = App::pop(Fixture::pop(&[invoice()]));
    same(block_on(a.engine.source(a.messages(a.id("Invoice"))[0].id)).unwrap());
    let a = App::jmap(Fixture::jmap(&[invoice()]));
    same(block_on(a.engine.source(a.messages(a.id("Invoice"))[0].id)).unwrap());
}

#[test]
fn jmap_spam_and_the_empty_bin() {
    let a = App::jmap(Fixture::jmap(&usual()));
    let (sale, lunch) = (a.id("Big sale"), a.id("Lunch"));
    a.store.act(Action::Spam, &[sale]).unwrap();
    a.until("a junk mailbox", |a| a.clean() && a.there("n1").0 == "Junk");
    a.server.call(json!({ "op": "jmapAdd", "raw": mail("s9", "Prince <prince@spam.dev>", "You won", 0.0).raw(), "to": "Junk" }));
    a.until("new spam", |a| a.subjects(View::Spam).len() == 2);
    a.store.act(Action::NotSpam, &[sale]).unwrap();
    a.store.act(Action::Trash, &[lunch]).unwrap();
    a.until("both", |a| a.clean() && a.there("n1").0 == "Inbox" && a.there("a1").0 == "Trash");
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.store.purge(&a.store.discarded(View::Spam, None, None).unwrap().0).unwrap();
    a.until("empty", |a| a.clean() && ["a1", "a2", "s9"].iter().all(|id| a.there(id).0.is_empty()));
    assert_eq!(a.there("n1").0, "Inbox");
}

#[test]
fn pop_deletes_for_good_only_here() {
    let a = App::pop(Fixture::pop(&usual()));
    a.store.act(Action::Trash, &[a.id("Invoice")]).unwrap();
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.server.call(json!({ "op": "popAdd", "id": "u9", "raw": ana("p9", "Newer", 0.0).raw() }));
    a.engine.sync_now();
    a.until("newer mail", |a| a.find("Newer").is_some());
    assert!(a.find("Invoice").is_none() && a.view(View::Trash).is_empty());
}

fn answer(id: &str, to: &str, extra: &str, body: &str) -> String {
    format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: Re: Offer\r\nMessage-ID: <{id}@x>\r\nReferences: {to}\r\nIn-Reply-To: {to}\r\nDate: {}\r\n{extra}\r\n\r\n{body}", date(-0.01).replace("+0000", "+0800").replace(" GMT", " +0800"))
}
/// Sends "Offer" with a reminder and waits for its copy.
fn offer(a: &App) -> Reminder {
    a.send(Draft { remind_at: Some(now_ms() + 3 * 86_400_000), ..draft("ana@people.dev", "Offer", "What do you think?") });
    a.until("the reminder", |a| a.store.reminders().unwrap().iter().any(|r| r.thread_id.is_some()));
    a.store.reminders().unwrap().remove(0)
}

#[test]
fn a_reminder_outlives_a_restart_and_automatic_answers_but_not_a_reply() {
    let mut a = start(FULL, &usual());
    let r = offer(&a);
    let thread = r.thread_id.unwrap();
    let put = |a: &App, raw: String| a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
    put(&a, answer("away", &r.message_id, "Auto-Submitted: auto-replied\r\nContent-Type: text/plain", "I am away"));
    a.until("the automatic answer", |a| a.messages(thread).len() == 2);
    assert_eq!(a.store.reminders().unwrap().len(), 1);

    // The answer comes while Ugot is closed, and so does the time of the reminder.
    a.engine.shutdown();
    a.store.change_reminder(&r, Some(now_ms())).unwrap();
    put(&a, answer("yes", &r.message_id, "Content-Type: text/plain", "Yes"));
    a.engine = Engine::start(a.store.clone(), a.secrets.clone(), Config::default()).unwrap();
    a.until("the reply", |a| a.messages(thread).len() == 3);
    assert!(a.store.reminders().unwrap().is_empty() && a.store.wake_reminders(now_ms()).unwrap().is_empty());
    assert_eq!(a.store.offset_of("ana@people.dev").unwrap().unwrap().0, 480);

    // And without any answer it is due, once.
    let r = offer(&a);
    a.store.change_reminder(&r, Some(now_ms())).unwrap();
    a.until("the reminder to be due", |a| a.store.wake_reminders(now_ms()).unwrap().len() == 1);
    assert!(a.view(View::Inbox)[0].id == r.thread_id.unwrap() && a.store.wake_reminders(now_ms()).unwrap().is_empty());
    assert_eq!(a.server.received().len(), 2, "nothing is sent by itself");
}

#[test]
fn a_bounce_is_told_at_once() {
    let a = start(FULL, &usual());
    let r = offer(&a);
    let body = format!("--R\r\nContent-Type: text/plain\r\n\r\nNo such user\r\n--R\r\nContent-Type: message/delivery-status\r\n\r\nReporting-MTA: dns; x\r\n\r\nFinal-Recipient: rfc822; ana@people.dev\r\nAction: failed\r\nStatus: 5.1.1\r\n\r\n--R\r\nContent-Type: message/rfc822\r\n\r\nMessage-ID: {}\r\nSubject: Offer\r\n\r\nx\r\n--R--\r\n", r.message_id);
    a.server.call(json!({ "op": "append", "path": "INBOX", "raw": format!("From: Mail Delivery <mailer-daemon@test.dev>\r\nTo: me@test.dev\r\nSubject: Undelivered\r\nMessage-ID: <b@x>\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/report; report-type=delivery-status; boundary=R\r\n\r\n{body}", date(-0.01)) }));
    a.until("the bounce", |a| a.store.wake_reminders(now_ms()).unwrap().first().is_some_and(|r| r.bounced));
}

#[test]
fn reminders_work_with_pop_and_jmap() {
    for (a, op) in [(App::pop(Fixture::pop(&usual())), "popAdd"), (App::jmap(Fixture::jmap(&usual())), "jmapAdd")] {
        let r = offer(&a);
        a.server.call(json!({ "op": op, "id": "yes", "raw": answer("yes", &r.message_id, "Content-Type: text/plain", "Yes") }));
        a.engine.sync_now();
        a.until("the reply to end it", |a| a.store.reminders().unwrap().is_empty());
        assert_eq!(a.messages(r.thread_id.unwrap()).len(), 2);
    }
}
