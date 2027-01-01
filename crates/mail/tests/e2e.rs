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

#[path = "e2e/seek.rs"]
mod seek;

const FULL: &[&str] = &["ID", "IDLE", "SPECIAL-USE", "UIDPLUS", "MOVE", "UNSELECT", "ENABLE", "LITERALPLUS", "SASL-IR", "AUTH-PLAIN", "XOAUTH2"];

fn login(password: &str, settings: ServerSettings) -> Login { Login { email: "Me@test.dev".into(), name: "Jay".into(), password: password.into(), outgoing_password: None, settings } }

fn why(e: Option<Error>) -> String { e.map(|e| e.to_string()).unwrap_or_default() }

/// Counted from one moment, or the same mail written twice would be another one whenever a second ends in between.
fn date(hours_ago: f64) -> String {
    static START: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let start = *START.get_or_init(now_ms);
    mail_parser::DateTime::from_timestamp((start - (hours_ago * 3.6e6) as i64) / 1000).to_rfc822()
}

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
        Services { microsoft: s.clone(), outlook_smtp: s.smtp.clone(), google: s, graph_send: format!("http://127.0.0.1:{}/graph", self.web), pace: Default::default(), ..Services::default() }
    }
}

struct App { engine: Engine, store: Store, secrets: Arc<MemorySecrets>, account: i64, server: Arc<Fixture> }
impl Drop for App { fn drop(&mut self) { self.engine.shutdown(); } }
impl App {
    fn new(server: Fixture) -> Self {
        let app = Self::connecting(server);
        app.until("the first sync", |a| a.status() == AccountStatus::Ok);
        app
    }
    fn connecting(server: impl Into<Arc<Fixture>>) -> Self { let server = server.into(); let s = server.settings(); Self::adding(server, s) }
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
    fn adding(server: impl Into<Arc<Fixture>>, settings: ServerSettings) -> Self {
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let engine = Engine::start(store.clone(), secrets.clone(), Config::default()).unwrap();
        let account = block_on(engine.add_account(login("testpass", settings))).unwrap().id;
        Self { engine, store, secrets, account, server: server.into() }
    }
    fn until(&self, what: &str, f: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(12);
        while !f(self) {
            assert!(Instant::now() < end, "timed out waiting for {what}; {}; account: {:?}; log: {:#?}", self.stuck(), self.store.accounts(), self.server.log());
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    /// Whether it is Ugot that waits, or the server that does not answer, not even to somebody new.
    fn stuck(&self) -> String {
        use std::{io::{Read, Write}, net::TcpStream};
        let (port, jmap) = self.store.account(self.account).ok().flatten().map_or((0, false), |a| (a.settings.incoming.port, a.settings.protocol == Protocol::Jmap));
        let (now, began, mut b) = (ugot_core::now_ms(), Instant::now(), [0; 80]);
        let greeting = TcpStream::connect(("127.0.0.1", port)).and_then(|mut s| { s.set_read_timeout(Some(Duration::from_secs(3)))?; if jmap { s.write_all(b"GET /.well-known/jmap HTTP/1.1\r\nHost: a\r\n\r\n")?; } s.read(&mut b) }).map(|n| String::from_utf8_lossy(&b[..n]).into_owned());
        let trail = if jmap { self.server.call(json!({ "op": "jmapTrail" })).to_string() } else { String::new() };
        // What the system knows about the lines to that port: one that only Ugot believes in has no other end.
        let lines = Command::new("netstat").arg("-an").output().map(|o| String::from_utf8_lossy(&o.stdout).lines()
            .filter(|l| [':', '.'].iter().any(|c| l.contains(&format!("127.0.0.1{c}{port} "))) && !l.contains("TIME_WAIT")).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>());
        format!("a new line gets {greeting:?} after {:?}; lines: {lines:?}; gates: {}; it is {now}, receiving: {:?}; checks: {:?}", began.elapsed(), self.server.call(json!({ "op": "gates" })), self.store.health(self.account).receiving, self.engine.checks()) + &if jmap { format!("; the last questions: {trail}") } else { trail }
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
    let a = App { engine, store, secrets, account, server: s.into() };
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

/// Ugot does not wait for ever. What was cut off may have left, so it is never sent again by itself.
#[test]
fn a_message_cut_off_by_quitting_is_not_sent_twice() {
    let a = start(FULL, &[]);
    a.server.call(json!({ "op": "smtp", "mode": "slow", "ms": 9000 }));
    a.send(draft("x@people.dev", "Slow", "x"));
    a.until("the upload", |a| a.server.received().len() == 1);
    let began = Instant::now();
    a.engine.shutdown();
    assert!(began.elapsed() > Duration::from_millis(4500) && began.elapsed() < Duration::from_millis(5500), "{:?}", began.elapsed());
    a.server.call(json!({ "op": "smtp", "mode": "" }));
    let engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), a.server.services()).unwrap();
    let o = a.store.outbox().unwrap().remove(0);
    assert!(o.status == SendStatus::Failed && o.error.unwrap().starts_with("Interrupted while sending"));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((a.server.received().len(), a.store.outbox().unwrap().len()), (1, 1));
    let began = Instant::now();
    engine.shutdown();
    assert!(began.elapsed() < Duration::from_millis(500), "nothing was on its way: {:?}", began.elapsed());
}

/// Before a restart for an update. Mail written meanwhile stays until sending goes on.
#[test]
fn sending_pauses_once_what_is_on_its_way_has_left() {
    let a = start(FULL, &[]);
    a.server.call(json!({ "op": "smtp", "mode": "slow" }));
    a.send(draft("x@people.dev", "Slow", "x"));
    a.until("the upload", |a| a.server.received().len() == 1);
    assert!(!a.engine.pause_sending(Duration::from_millis(50)), "not that long");
    assert!(a.engine.pause_sending(Duration::from_secs(20)) && a.store.outbox().unwrap().is_empty());
    a.send(draft("x@people.dev", "Later", "x"));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((a.server.received().len(), a.store.outbox().unwrap().len()), (1, 1));
    a.engine.go_on_sending();
    a.until("the second", |a| a.server.received().len() == 2);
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
            drop(c);
            // The one for sending. A server that vanishes while it connects can leave it with a line that nobody answers.
            let _ = l.accept();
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
    let a = App { engine, store: s.store, secrets: s.secrets, account: account.id, server: s.server.into() };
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

/// A refresh token belongs to the registration that got it. Another one in a later Ugot, or one of the user's own, ends nothing.
#[test]
fn an_account_keeps_the_registration_it_signed_in_with() {
    let s = oauth();
    let flow = s.engine.begin_oauth(Provider::Google, None).unwrap();
    assert_eq!(param(&flow.url, "prompt"), "select_account consent");
    visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
    let account = block_on(flow.finish()).unwrap();
    assert_eq!(account.settings.client, Some(OAuthClient { id: "client-1".into(), secret: Some("shh".into()) }));
    s.engine.shutdown();
    let start = |google: Option<OAuthClient>| Engine::start_with(s.store.clone(), s.secrets.clone(), Config { google, ..Config::default() }, s.server.services()).unwrap();
    let last = || s.server.call(json!({ "op": "tokens" }))["requests"].as_array().unwrap().last().cloned().unwrap();
    let renewed = |n: usize| { for _ in 0..200 { if s.server.call(json!({ "op": "tokens" }))["requests"].as_array().unwrap().len() > n { return } std::thread::sleep(Duration::from_millis(50)); } panic!("never renewed") };
    let count = || s.server.call(json!({ "op": "tokens" }))["requests"].as_array().unwrap().len();
    for google in [Some(OAuthClient { id: "client-2".into(), secret: Some("new".into()) }), None] {
        let n = count();
        let engine = start(google);
        renewed(n);
        assert_eq!((&last()["grant_type"], &last()["client_id"], &last()["client_secret"]), (&json!("refresh_token"), &json!("client-1"), &json!("shh")));
        engine.shutdown();
    }
    // That registration is gone: only signing in again helps, and it says so.
    s.server.call(json!({ "op": "tokens", "set": { "mode": "deleted_client" } }));
    let engine = start(Some(OAuthClient { id: "client-2".into(), secret: None }));
    for _ in 0..200 { if s.store.accounts().unwrap()[0].status == AccountStatus::SignIn { break } std::thread::sleep(Duration::from_millis(50)); }
    let a = s.store.accounts().unwrap().remove(0);
    assert_eq!((a.status, a.error.as_deref()), (AccountStatus::SignIn, Some("The sign-in of this account has ended. Sign in again.")));
    // Then the new one counts.
    s.server.call(json!({ "op": "tokens", "set": { "mode": "ok" } }));
    let flow = engine.begin_oauth_again(&a).unwrap();
    assert_eq!((param(&flow.url, "client_id"), param(&flow.url, "login_hint")), ("client-2".into(), "me@test.dev".into()));
    visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
    assert_eq!(block_on(flow.finish()).unwrap().settings.client.unwrap().id, "client-2");
    engine.shutdown();
}

/// An account from before registrations were kept remembers the first one that works.
#[test]
fn an_older_account_learns_its_registration() {
    let s = oauth();
    let google = s.server.services().google;
    let old = NewAccount { email: "me@test.dev".into(), name: "Jay".into(), provider: Provider::Google, auth: AuthKind::OAuth, settings: ServerSettings::imap(google.imap, google.smtp, "me@test.dev") };
    let a = s.store.save_account(old).unwrap();
    s.secrets.set(&a.secret_key(), "refresh-1").unwrap();
    s.engine.shutdown();
    let engine = Engine::start_with(s.store.clone(), s.secrets.clone(), Config { google: Some(OAuthClient { id: "client-1".into(), secret: None }), ..Config::default() }, s.server.services()).unwrap();
    for _ in 0..200 { if s.store.accounts().unwrap()[0].settings.client.is_some() { break } std::thread::sleep(Duration::from_millis(50)); }
    assert_eq!(s.store.accounts().unwrap()[0].settings.client.as_ref().unwrap().id, "client-1");
    engine.shutdown();
}

/// From an app password to signing in at Google, in the same account. Somebody else's mailbox is refused.
#[test]
fn an_app_password_can_give_way_to_a_sign_in() {
    let s = oauth();
    let google = s.server.services().google;
    let settings = ServerSettings::imap(google.imap, google.smtp, "testuser");
    let a = block_on(s.engine.add_account(login("testpass", settings))).unwrap();
    assert_eq!((a.provider, &a.auth), (Provider::Google, &AuthKind::Password));
    let again = || { let flow = s.engine.begin_oauth_again(&a).unwrap(); visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state"))); block_on(flow.finish()) };
    s.server.call(json!({ "op": "tokens", "set": { "claims": { "email": "other@test.dev" } } }));
    let e = again().unwrap_err().to_string();
    assert!(e.contains("other@test.dev") && e.contains("me@test.dev"), "{e}");
    assert_eq!(s.store.accounts().unwrap()[0].auth, AuthKind::Password, "nothing changed");
    s.server.call(json!({ "op": "tokens", "set": { "claims": {} } }));
    let b = again().unwrap();
    assert_eq!((b.id, &b.auth, s.store.accounts().unwrap().len()), (a.id, &AuthKind::OAuth, 1));
    s.engine.shutdown();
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

    // Refused by the organization, on the way back or when the code is handed in.
    let flow = s.engine.begin_oauth(Provider::Google, None).unwrap();
    visit(&flow.url, &format!("state={}&error=admin_policy_enforced", param(&flow.url, "state")));
    assert!(block_on(flow.finish()).unwrap_err().to_string().contains("Your organization does not let Ugot in"));
    s.server.call(json!({ "op": "tokens", "set": { "mode": "admin_policy_enforced" } }));
    let flow = s.engine.begin_oauth(Provider::Google, None).unwrap();
    visit(&flow.url, &format!("state={}&code=abc", param(&flow.url, "state")));
    assert!(block_on(flow.finish()).unwrap_err().to_string().contains("Your organization does not let Ugot in"));
    s.server.call(json!({ "op": "tokens", "set": { "mode": "ok" } }));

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
    let a = App { engine, store, secrets, account: account.id, server: server.into() };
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
    let a = App { engine, store, secrets, account: account.id, server: server.into() };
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

/// Whoever knows the Message-ID of a mail can send another with the same. It takes nothing from the first, sent or received, and is seen itself.
#[test]
fn pop_another_mail_with_a_known_id_replaces_nothing() {
    let file = |id: &str, from: &str, subject: &str, name: &str, data: &str| format!("Message-ID: {id}\r\nFrom: {from}\r\nTo: me@test.dev\r\nSubject: {subject}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\n{subject}\r\n--B\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename={name}\r\n\r\n{data}\r\n--B--\r\n", date(0.0));
    let a = App::pop(Fixture::pop(&[]));
    let add = |id: &str, raw: String| { a.server.call(json!({ "op": "popAdd", "id": id, "raw": raw })); a.again(); };
    let plans = file("<n1@x>", "ana@people.dev", "Plans", "plans.txt", "ours");
    add("n1", plans.clone());
    a.send(Draft { attachments: vec![OutgoingFile { filename: "contract.txt".into(), mime: "text/plain".into(), data: b"signed".to_vec() }], ..draft("x@people.dev", "Contract", "x") });
    a.until("the sent copy", |a| a.subjects(View::Sent) == ["Contract"]);
    let sent = a.messages(a.view(View::Sent)[0].id).remove(0);
    add("evil", file(&sent.message_id, "eve@evil.dev", "Changed", "evil.txt", "evil"));
    add("evil2", file("<n1@x>", "eve@evil.dev", "Other", "evil.txt", "evil"));
    // The same once more under another name of the server is not there twice.
    add("n1b", plans);
    let get = |id: i64| { let m = a.store.message(id).unwrap().unwrap(); (m.subject, m.role, m.attachments[0].filename.clone(), String::from_utf8(block_on(a.engine.attachment(id, m.attachments[0].part.clone())).unwrap()).unwrap()) };
    let all = |a: &App| { let mut v: Vec<i64> = [View::Inbox, View::Sent].iter().flat_map(|v| a.view(*v)).flat_map(|t| a.messages(t.id)).map(|m| m.id).collect(); v.sort(); v.dedup(); v };
    let mut got: Vec<_> = all(&a).into_iter().map(get).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    let is = |s: &str, r, f: &str, d: &str| (s.to_string(), r, f.to_string(), d.to_string());
    assert_eq!(got, [is("Changed", Role::Inbox, "evil.txt", "evil"), is("Contract", Role::Sent, "contract.txt", "signed"), is("Other", Role::Inbox, "evil.txt", "evil"), is("Plans", Role::Inbox, "plans.txt", "ours")]);
}

/// A mail with a text, the same as HTML with a link, and one file. All forgeries here know the Message-ID.
fn with_file(from: &str, subject: &str, text: &str, link: &str, data: &str) -> String {
    format!("Message-ID: <n1@x>\r\nFrom: {from}\r\nTo: me@test.dev\r\nSubject: {subject}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n--A\r\nContent-Type: text/plain\r\n\r\n{text}\r\n--A\r\nContent-Type: text/html\r\n\r\n<p>{text} <a href=\"https://{link}\">Pay</a></p>\r\n--A--\r\n--B\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=invoice.txt\r\n\r\n{data}\r\n--B--\r\n", date(1.0))
}
impl App {
    /// Every message that has a file, with its text and what is in the file, whatever view it is in.
    fn with_files(&self) -> Vec<(String, String, String)> {
        let mut ids: Vec<i64> = [View::Inbox, View::Sent, View::Archive].iter().flat_map(|v| self.view(*v)).flat_map(|t| self.messages(t.id)).map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        ids.into_iter().map(|id| self.store.message(id).unwrap().unwrap()).filter(|m| !m.attachments.is_empty()).map(|m| { let id = m.id; (m.from.email, m.text.trim().to_string(), block_on(self.engine.attachment(id, m.attachments[0].part.clone())).map_or_else(|e| e.to_string(), |d| String::from_utf8(d).unwrap().trim().to_string())) }).collect()
    }
}
fn trio(from: &str, text: &str, data: &str) -> (String, String, String) { (from.into(), text.into(), data.into()) }
/// The same sender, subject and text. Only the file, or a link in the HTML, is another.
#[test]
fn pop_a_forgery_with_the_same_text_is_seen_and_opens_nothing_under_the_real_one() {
    let a = App::pop(Fixture::pop(&[]));
    let add = |id: &str, raw: String| { a.server.call(json!({ "op": "popAdd", "id": id, "raw": raw })); a.again(); };
    let (ana, text) = ("ana@people.dev", "Please pay");
    add("z", with_file(ana, "Invoice", text, "shop.dev", "account 1"));
    add("b", with_file(ana, "Invoice", text, "shop.dev", "account 666"));
    add("a", with_file(ana, "Invoice", text, "evil.dev", "account 1"));
    // Really the same, under one more name.
    add("0", with_file(ana, "Invoice", text, "shop.dev", "account 1"));
    // And one whose file only says something else.
    add("1", with_file(ana, "Invoice", text, "shop.dev", "account 6"));
    assert_eq!(a.with_files(), [trio(ana, text, "account 1"), trio(ana, text, "account 666"), trio(ana, text, "account 1")]);
}
/// Somebody who knows the Message-ID sends another mail with it. The real one keeps its own file, the other is seen as well, and each can be answered,
/// moved and deleted on its own, also after the folder was numbered anew.
#[test]
fn a_forged_mail_does_not_take_the_place_of_the_real_one() {
    let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] }, "Work": { "messages": [] } })), ""));
    let arrives = |raw: String| { a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw })); a.again(); };
    let (ana, eve) = (trio("ana@people.dev", "Please pay", "account 1"), trio("eve@evil.dev", "Pay here now", "account 666"));
    arrives(with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"));
    arrives(with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666"));
    assert_eq!(a.with_files(), [ana.clone(), eve.clone()]);
    a.again();
    a.server.call(json!({ "op": "renumber", "path": "INBOX" }));
    a.again();
    a.settled("the new numbers");
    let mut got = a.with_files();
    got.sort();
    assert_eq!(got, [ana.clone(), eve.clone()], "numbered anew");
    let t = a.view(View::Inbox)[0].id;
    let of = |from: &str| a.messages(t).into_iter().find(|m| m.from.email == from).unwrap().id;
    // An answer to it has the id by which others know it.
    a.send(Draft { mode: ReplyMode::Reply, source_id: Some(of("eve@evil.dev")), ..draft("eve@evil.dev", "Re: Invoice", "Who are you?") });
    a.until("the answer", |a| a.server.received().len() == 1);
    let raw = a.server.received()[0]["raw"].as_str().unwrap().to_string();
    assert!(raw.contains("In-Reply-To: <n1@x>") && raw.contains("References: <n1@x>") && !raw.contains("ugot.local"), "{raw}");
    // Another app moves the forged one, and then it is deleted for good here.
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "eve@evil.dev", "to": "Work" })), true);
    a.again();
    a.settled("its new place");
    let mut got: Vec<_> = a.messages(t).into_iter().filter(|m| m.role != Role::Sent).map(|m| (m.from.email, m.role)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(got, [("ana@people.dev".to_string(), Role::Inbox), ("eve@evil.dev".to_string(), Role::Folder)]);
    let raws = |path: &str| a.server.call(json!({ "op": "raws", "path": path })).as_array().map_or(0, Vec::len);
    assert_eq!((raws("INBOX"), raws("Work")), (1, 1));
}
/// The answer to a move into the bin got lost. Another app takes the letter out again, and one just like it is in the bin. While Ugot looks where the letter is,
/// the person deletes it for good. It is in the archive, so that stays, and so does the one like it.
#[test]
fn one_like_it_in_the_bin_is_not_erased_after_a_lost_move() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
    let mut events = a.store.subscribe();
    let raw = a.server.call(json!({ "op": "raws", "path": "INBOX" }))[0].clone();
    let t = a.id("Lunch");
    let id = a.messages(t)[0].id;
    a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "CUT AFTER DOWN" }));
    a.store.act(Action::Trash, &[t]).unwrap();
    a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) == 1);
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": "Archive" })), true);
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw }));
    a.server.log();
    a.server.call(json!({ "op": "pause", "command": "UID SEARCH HEADER", "ms": 400 }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.until("the search", |a| { a.engine.sync_now(); a.server.log().iter().any(|l| l.contains("UID SEARCH HEADER")) });
    assert_eq!(a.store.purge(&[id]).unwrap(), 1);
    a.until("the end", |a| { a.engine.sync_now(); a.clean() });
    assert_eq!((a.server.ids("Trash").len(), a.server.ids("Archive").len(), a.subjects(View::Archive)), (1, 1, vec!["Lunch".to_string()]));
    assert_eq!(refusals(|| events.try_recv().ok()).len(), 1);
}
/// A letter without an id is moved, the answer gets lost, and it is deleted for good before Ugot is back. No search finds it, so it stays, and the person is
/// told once. From the inbox it is shown there still. From one bin to the other it is shown in Spam, but the bin is not read, so there only the server shows it.
#[test]
fn without_an_id_and_deleted_after_a_lost_move_is_told() {
    for (before, action, to, shown) in [(None, Action::Trash, "Trash", (1, 0)), (None, Action::Spam, "Spam", (1, 0)), (Some(Action::Trash), Action::Spam, "Spam", (0, 1)), (Some(Action::Spam), Action::Trash, "Trash", (0, 0))] {
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Spam": { "special-use": "\\Junk", "messages": [] } })), ""));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("zz", "Lunch", 1.0).raw().replace("Message-ID: <zz@x>\r\n", "") }));
        a.again();
        let t = a.id("Lunch");
        let id = a.messages(t)[0].id;
        if let Some(b) = before { a.store.act(b, &[t]).unwrap(); a.settled("the first bin"); a.again(); }
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "CUT AFTER DOWN" }));
        a.store.act(action, &[t]).unwrap();
        a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) == 1);
        assert_eq!(a.store.purge(&[id]).unwrap(), 1);
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        assert_eq!((a.server.ids(to).len(), (a.subjects(View::Inbox).len(), a.subjects(View::Spam).len())), (1, shown), "{before:?} to {to}");
        assert_eq!(refusals(|| events.try_recv().ok()).len(), 1, "{before:?} to {to}");
    }
}
/// Two copies of a letter are in the bin, and after a lost move Ugot knows the second by its id only. Another app takes the first, which was the chosen one, out
/// again, and then the person deletes it for good. The second is the only one in the bin now, but not the only one, so both stay (seed 7054452). If nobody took one out, one goes.
#[test]
fn one_like_it_in_the_bin_is_not_erased_when_the_other_was_saved() {
    for (to, saved) in [("Archive", true), ("Work", true), ("INBOX", true), ("", false)] {
        let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive", "messages": [] }, "Work": { "messages": [] } })), ""));
        let raw = a.server.call(json!({ "op": "raws", "path": "INBOX" }))[0].clone();
        let t = a.id("Lunch");
        let id = a.messages(t)[0].id;
        a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "CUT AFTER DOWN" }));
        a.store.act(Action::Trash, &[t]).unwrap();
        a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) == 1);
        a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("it to be found", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        // With both still in the bin, and nowhere else, it does not matter which one goes: they are the same in everything. The other is shown, and the person is told.
        if saved { assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": to })), true); }
        assert_eq!(a.store.purge(&[id]).unwrap(), 1);
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        let left = |p: &str| if p.is_empty() { 0 } else { a.server.ids(p).len() };
        assert_eq!((a.server.ids("Trash").len(), left(to)), (1, usize::from(saved)), "to {to}");
        assert_eq!(refusals(|| events.try_recv().ok()).len(), 1, "to {to}");
    }
}
/// Ugot is looking for a letter that is to go to the bin. Just then it is deleted for good, and another app takes it out of the bin. It is found where that app
/// has put it, and that place belongs to the older wish: it stays there (seed 25056).
#[test]
fn deleted_while_it_was_looked_for_and_saved_by_another_app() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
    let mut events = a.store.subscribe();
    let t = a.id("Lunch");
    let id = a.messages(t)[0].id;
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Trash" })), true);
    a.store.act(Action::Trash, &[t]).unwrap();
    a.server.log();
    a.server.call(json!({ "op": "pause", "command": "UID SEARCH HEADER", "ms": 600 }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.until("the search", |a| { a.engine.sync_now(); a.server.log().iter().any(|l| l.contains("UID SEARCH HEADER")) });
    assert_eq!(a.store.purge(&[id]).unwrap(), 1);
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": "Archive" })), true);
    a.until("the end", |a| { a.engine.sync_now(); a.clean() });
    assert_eq!((a.server.ids("Archive").len(), a.server.ids("Trash").len()), (1, 0));
    assert_eq!(refusals(|| events.try_recv().ok()).len(), 1);
}
/// Two mails have one id, so Ugot knows the second by one that it made up. Both are deleted for good, and another app has just saved the second. The first is
/// erased before the second is looked for, and that one is told all the same (seeds 204318 and 22240).
#[test]
fn of_two_mails_with_one_id_that_are_both_deleted_the_saved_one_is_told() {
    let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
    for raw in [with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"), with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666")] {
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
        a.again();
    }
    let t = a.view(View::Inbox)[0].id;
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    a.again();
    let ids: Vec<i64> = a.store.thread_in(t, View::Trash).unwrap().unwrap().messages.iter().map(|m| m.id).collect();
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    assert_eq!(a.store.purge(&ids).unwrap(), 2);
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "eve@evil.dev", "to": "Archive" })), true);
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.until("the end", |a| { a.engine.sync_now(); a.clean() });
    assert_eq!((a.server.ids("Archive").len(), a.server.ids("Trash").len()), (1, 0));
    assert_eq!(refusals(|| events.try_recv().ok()).len(), 1);
}
/// Without MOVE: the copies are in the bin, and the server refuses to erase the originals. The letters stay in the inbox, and the person is told of both: that
/// it was refused, and that they may be in the bin as well. Deleted for good later, those copies stay there (seed 20071073).
#[test]
fn a_copy_that_a_refusal_left_in_the_bin_is_told() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0), ana("p2", "Dinner", 2.0)], json!({})), ""));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "command": "UID EXPUNGE", "answer": "NO Not today" }));
    a.store.act(Action::Trash, &[a.id("Lunch"), a.id("Dinner")]).unwrap();
    a.until("the refusal", |a| { a.engine.sync_now(); a.clean() });
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((a.server.ids("INBOX").len(), a.server.ids("Trash").len(), a.subjects(View::Inbox).len()), (2, 2, 2));
    assert!(told.iter().any(|t| t.contains("Not today")) && told.iter().any(|t| t.contains("2 messages were moved. Please look in “Trash”")), "{told:?}");
}
/// Without MOVE: the copy is in the bin, and the server refuses to erase the original. Just then it is deleted for good. The copy
/// is still there, whatever becomes of the original, and the person is told where (seed 7043341).
#[test]
fn deleted_while_the_original_was_refused_the_copy_is_told() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0)], json!({})), ""));
    let mut events = a.store.subscribe();
    let t = a.id("Lunch");
    let id = a.messages(t)[0].id;
    a.server.log();
    a.server.call(json!({ "op": "refuse", "command": "UID EXPUNGE", "answer": "NO Not today" }));
    a.server.call(json!({ "op": "pause", "command": "UID COPY", "ms": 600 }));
    a.store.act(Action::Trash, &[t]).unwrap();
    a.until("the copy", |a| a.server.log().iter().any(|l| l.contains("UID COPY")));
    assert_eq!(a.store.purge(&[id]).unwrap(), 1);
    a.until("the end", |a| { a.engine.sync_now(); a.clean() });
    let told = refusals(|| events.try_recv().ok());
    assert!(!a.server.ids("Trash").is_empty() && told.iter().any(|t| t.contains("Please look in “Trash”")), "{told:?}");
}
/// Another app puts a second letter into the inbox that has the same id and header and says something else, and the server gives new numbers. For a moment Ugot
/// takes the second for the first. If the line drops just then and the first is deleted for good, the second must not go in its place.
#[test]
fn one_with_the_same_header_is_not_erased_after_new_numbers() {
    for before in [false, true] {
        let raw = |text: &str| ana("p1", "Lunch", 1.0).raw().split("\r\n\r\n").next().unwrap().to_string() + "\r\n\r\n" + text;
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Trash": { "special-use": "\\Trash", "messages": [] } })), ""));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw("The real one") }));
        a.again();
        let t = a.id("Lunch");
        let id = a.messages(t)[0].id;
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        if before { a.store.act(Action::Trash, &[t]).unwrap(); }
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw("Another one") }));
        a.server.call(json!({ "op": "renumber", "path": "INBOX" }));
        assert!(a.server.call(json!({ "op": "raws", "path": "INBOX" }))[0].as_str().unwrap().ends_with("Another one"), "it has to come first");
        a.server.call(json!({ "op": "refuse", "command": "UID FETCH .*BODY.PEEK\\[\\]", "answer": "CUT DOWN" }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the cut", |a| { a.engine.sync_now(); a.server.call(json!({ "op": "cuts" })) == 1 });
        if !before { a.store.act(Action::Trash, &[t]).unwrap(); }
        assert_eq!(a.store.dirty(a.account).unwrap()[0].uid, Some(101), "the number of the other one");
        assert_eq!(a.store.purge(&[id]).unwrap(), 1);
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        let left: Vec<String> = ["INBOX", "Trash"].iter().flat_map(|p| a.server.call(json!({ "op": "raws", "path": p })).as_array().unwrap().clone()).map(|r| r.as_str().unwrap().rsplit("\r\n\r\n").next().unwrap().to_string()).collect();
        assert_eq!(left, ["Another one", "The real one"]);
        assert_eq!(refusals(|| events.try_recv().ok()).len(), 1);
    }
}
/// Two mails with one id are in the bin. One is deleted for good, but another app has just taken it out. It stays, is shown where it is now, and the person is told.
#[test]
fn of_two_mails_with_one_id_the_one_that_another_app_saves_is_told() {
    for (who, data) in [("ana@people.dev", "account 1"), ("eve@evil.dev", "account 666")] { for to in ["Archive", "Work"] {
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] }, "Work": { "messages": [] } })), ""));
        for raw in [with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"), with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666")] {
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
            a.again();
        }
        let t = a.view(View::Inbox)[0].id;
        a.store.act(Action::Trash, &[t]).unwrap();
        a.settled("the bin");
        a.again();
        let id = a.store.thread_in(t, View::Trash).unwrap().unwrap().messages.into_iter().find(|m| m.from.email == who).unwrap().id;
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        assert_eq!(a.store.purge(&[id]).unwrap(), 1);
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": who, "to": to })), true);
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        let there: Vec<_> = a.messages(t).into_iter().filter(|m| m.role != Role::Trash).map(|m| (m.from.email.clone(), m.role, String::from_utf8(block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap()).unwrap().trim().to_string())).collect();
        let raws = |path: &str| a.server.call(json!({ "op": "raws", "path": path })).as_array().unwrap().iter().filter(|r| r.as_str().unwrap().contains(who)).count();
        assert_eq!((raws(to), raws("Trash"), there), (1, 0, vec![(who.to_string(), if to == "Work" { Role::Folder } else { Role::Archive }, data.to_string())]), "{who} to {to}");
        assert_eq!(a.store.thread_in(t, View::Trash).unwrap().unwrap().messages.iter().filter(|m| m.role == Role::Trash).count(), 1, "the other one");
        assert_eq!(refusals(|| events.try_recv().ok()).len(), 1, "{who} to {to}");
    } }
}
/// Not solved, only written down: a forgery that knows the Message-ID, says the same in the same words, and has a file with the same name and size, arrives in
/// another folder than the real mail. It looks like a copy of it, as with a filter or a label, so it takes its place, and the file that opens is the forged one.
/// Nothing is shown twice, and the real mail stays on the server. In the same folder the real one keeps its place. To tell them apart, every file of every copy
/// would have to be downloaded. If this test fails because "account 1" opens, that is better than now.
#[test]
fn a_forgery_with_the_same_text_name_and_size_still_takes_the_place_from_another_folder() {
    let of = |data: &str| with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", data);
    // One byte more is enough to be seen.
    for (forged, shown) in [("account 66", vec!["account 1", "account 66"]), ("account 6", vec!["account 6"])] {
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
        for (path, data) in [("Archive", "account 1"), ("INBOX", forged)] { a.server.call(json!({ "op": "append", "path": path, "raw": of(data) })); a.again(); }
        assert_eq!(a.with_files().into_iter().map(|x| x.2).collect::<Vec<_>>(), shown);
        assert!(a.server.call(json!({ "op": "raws", "path": "Archive" }))[0].as_str().unwrap().contains("account 1"));
    }
}
/// Both are in the bin. The one that is deleted for good goes, and the other stays.
#[test]
fn of_two_mails_with_one_id_only_the_chosen_one_is_erased() {
    let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
    for raw in [with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", "account 1"), with_file("eve@evil.dev", "Invoice", "Pay here now", "evil.dev", "account 666")] {
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
        a.again();
    }
    let t = a.view(View::Inbox)[0].id;
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    let raws = |path: &str| a.server.call(json!({ "op": "raws", "path": path })).as_array().unwrap().iter().map(|r| r.as_str().unwrap().contains("eve@evil.dev")).collect::<Vec<_>>();
    assert_eq!((raws("INBOX").len(), raws("Trash").len()), (0, 2));
    let mut events = a.store.subscribe();
    let eve = a.store.thread_in(t, View::Trash).unwrap().unwrap().messages.into_iter().find(|m| m.from.email == "eve@evil.dev").unwrap().id;
    assert_eq!(a.store.purge(&[eve]).unwrap(), 1);
    a.engine.sync_now();
    a.settled("the end");
    assert_eq!((raws("Trash"), refusals(|| events.try_recv().ok())), (vec![false], vec![]));
}
/// All the same as far as anybody can see: name, size and text. The real one is still there, so its file is opened from there.
#[test]
fn a_forged_file_of_the_same_size_does_not_open_under_the_real_mail() {
    let a = App::new(Fixture::start(FULL, storage(&[]), ""));
    for data in ["account 1", "account 6"] {
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": with_file("ana@people.dev", "Invoice", "Please pay", "shop.dev", data) }));
        a.again();
    }
    assert_eq!(a.with_files(), [trio("ana@people.dev", "Please pay", "account 1")]);
}
/// The other app in the walks does not count a copy that it never made, because Ugot had just moved the mail away.
#[test]
fn another_app_that_comes_too_late_makes_no_copy() {
    let s = Fixture::start(FULL, storage(&usual()), "");
    let n = |path: &str| s.call(json!({ "op": "raws", "path": path })).as_array().unwrap().iter().filter(|r| r.as_str().unwrap().contains("<p1@x>")).count();
    for copy in [true, false] {
        s.call(json!({ "op": "append", "path": "INBOX", "raw": ana("p1", "Lunch", 1.0).raw() }));
        let before = n("Trash");
        assert_eq!(s.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Trash", "copy": copy, "late": true })), false);
        assert_eq!((n("INBOX"), n("Trash")), (0, before + 1));
        s.call(json!({ "op": "append", "path": "INBOX", "raw": ana("p1", "Lunch", 1.0).raw() }));
        assert_eq!(s.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Trash", "copy": copy })), true);
        if copy { s.call(json!({ "op": "delete", "path": "INBOX", "id": "<p1@x>" })); }
    }
}
/// What servers and mailing lists make of a mail is still that mail: a mark in the subject, a line at the end, or the HTML written anew.
#[test]
fn ordinary_copies_are_not_shown_twice() {
    let plain = |subject: &str, text: &str, html: &str| format!("Message-ID: <n1@x>\r\nFrom: me@test.dev\r\nTo: list@people.dev\r\nSubject: {subject}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n--A\r\nContent-Type: text/plain\r\n\r\n{text}\r\n--A\r\nContent-Type: text/html\r\n\r\n{html}\r\n--A--\r\n", date(1.0));
    let first = plain("Plans", "See you all on Monday", "<p>See you all on Monday</p>");
    for (what, copy) in [("the same", first.clone()), ("a list", plain("[Team] Plans", "See you all on Monday\r\n--\r\nTo leave this list write to bye@people.dev", "<p>See you all on Monday</p><hr>To leave this list write to bye@people.dev")),
        ("other HTML", plain("Plans", "See you all on Monday", "<html><head><style>p { margin: 0 }</style></head><body><div class=\"x\"><p>See you all <span>on Monday</span></p></div></body></html>"))] {
        for (from, to) in [("Sent", "INBOX"), ("INBOX", "Archive"), ("INBOX", "INBOX")] {
            let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive", "messages": [] } })), ""));
            a.server.call(json!({ "op": "append", "path": from, "raw": first }));
            a.again();
            a.server.call(json!({ "op": "append", "path": to, "raw": copy }));
            a.again();
            a.again();
            let mut ids: Vec<i64> = [View::Inbox, View::Sent, View::Archive].iter().flat_map(|v| a.view(*v)).flat_map(|t| a.messages(t.id)).map(|m| m.id).collect();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), 1, "{what}, from {from} to {to}");
        }
    }
}

/// Sent, and then Ugot was closed before the copy was in Sent. At the next chance it gets there, with POP as with JMAP, and nothing is sent.
#[test]
fn pop_and_jmap_catch_up_on_a_copy_for_sent() {
    for a in [App::pop(Fixture::pop(&usual())), App::jmap(Fixture::jmap(&usual()))] {
        let id = a.store.enqueue(&Draft { account_id: a.account, ..draft("x@people.dev", "Offer", "x") }, now_ms() + 3_600_000).unwrap();
        let raw = format!("Message-ID: {}\r\nFrom: me@test.dev\r\nTo: x@people.dev\r\nSubject: Offer\r\nDate: {}\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nHello\r\n--B\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=a.txt\r\n\r\nfile\r\n--B--\r\n", a.store.outbox().unwrap()[0].message_id, date(0.0));
        assert!(a.store.sent_unfiled(id, raw.as_bytes()).unwrap().is_some());
        a.store.emit(Event::Outbox);
        a.until("the copy", |a| a.store.unfiled().unwrap().is_empty() && a.subjects(View::Sent) == ["Offer"]);
        let m = a.messages(a.view(View::Sent)[0].id).remove(0);
        assert_eq!(block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).unwrap(), b"file");
        assert!(a.server.received().is_empty() && a.store.outbox().unwrap().is_empty());
    }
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

/// Everything as Proton Mail Bridge has it: its folders, its extensions, and its answers in [`Fixture`].
fn bridge(inbox: &[Mail]) -> App {
    let storage = json!({ "INBOX": { "messages": all(inbox) }, "": { "separator": "/", "folders": { "Sent": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash" }, "Archive": { "special-use": "\\Archive" }, "Spam": { "special-use": "\\Junk" },
        "All Mail": { "special-use": "\\All", "messages": all(inbox) }, "Folders": { "flags": ["\\Noselect"], "folders": { "Work": {} } }, "Labels": { "flags": ["\\Noselect"], "folders": { "Blue": {} } } } } });
    App::new(Fixture::with(json!({ "plugins": ["ID", "IDLE", "SPECIAL-USE", "UIDPLUS", "MOVE", "UNSELECT", "AUTH-PLAIN"], "storage": storage, "bridge": true })))
}
impl App {
    /// Everything is read once more, from the inbox to the last folder.
    fn again(&self) {
        // Not by the time of the last answer: with JMAP that is new after any sign of life, before anything was read.
        self.engine.check(self.account);
        self.until("another look", |a| a.engine.checks()[&a.account].over());
    }
    fn well(&self) -> bool { self.status() == AccountStatus::Ok && self.store.health(self.account).receiving.trouble.is_none() && self.store.incidents().is_empty() }
}

#[test]
fn proton_bridge_and_its_empty_folders() {
    let a = bridge(&[]);
    for _ in 0..3 { a.again(); assert!(a.well(), "{:?}", a.store.health(a.account)); }
    assert_eq!(a.folders(), ["Work", "Blue"]);
    // The first message, there and gone again, in the inbox and in a folder.
    for round in 0..2 {
        a.server.append(&mail("p1", "Ana <ana@people.dev>", "First", 1.0));
        a.server.call(json!({ "op": "append", "path": "Folders/Work", "raw": mail("p2", "Bo <bo@people.dev>", "Filed", 1.0).raw() }));
        a.until("the first message", |a| a.find("First").is_some());
        a.again();
        a.until("the one in the folder", |a| a.within("Work") == ["Filed"]);
        a.again();
        assert!(a.well() && a.find("First").is_some(), "{round}");
        a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<p1@x>" }));
        a.server.call(json!({ "op": "delete", "path": "Folders/Work", "id": "<p2@x>" }));
        a.until("the empty inbox", |a| a.find("First").is_none());
        a.again();
        a.until("the empty folder", |a| a.within("Work").is_empty());
        a.again();
        assert!(a.well(), "{round} {:?}", a.store.incidents());
    }
    // Changes go through as well, to the archive and into a new folder, which Bridge takes only inside "Folders".
    a.server.append(&mail("p3", "Ana <ana@people.dev>", "Keep", 1.0));
    a.server.append(&mail("p4", "Ana <ana@people.dev>", "Plan", 1.0));
    a.until("two more", |a| a.find("Keep").is_some() && a.find("Plan").is_some());
    a.store.act(Action::Archive, &[a.id("Keep")]).unwrap();
    let new = a.store.create_folder(a.account, "Plans").unwrap();
    a.store.act(Action::Move(new), &[a.id("Plan")]).unwrap();
    a.settled("the changes");
    assert_eq!((a.server.ids("Archive"), a.server.ids("Folders/Plans"), a.server.ids("INBOX").len()), (vec!["<p3@x>".to_string()], vec!["<p4@x>".to_string()], 0));
    a.again();
    assert!(a.well() && a.subjects(View::Archive) == ["Keep"] && a.within("Plans") == ["Plan"]);
}

/// A label is put on mail that stays where it is. What Ugot shows is what Proton has, whoever changed it.
#[test]
fn proton_labels_are_not_places() {
    let a = bridge(&[mail("p1", "Ana <ana@people.dev>", "Lunch", 1.0), mail("p2", "Bo <bo@people.dev>", "Plan", 2.0), mail("p3", "Cy <cy@people.dev>", "Trip", 3.0)]);
    let (blue, work, lunch, plan) = (a.own("Blue"), a.own("Work"), a.id("Lunch"), a.id("Plan"));
    let on = |a: &App| (a.server.ids("INBOX").len(), a.server.ids("Labels/Blue"), a.server.ids("Folders/Work"), a.server.ids("Archive"));
    let ids = |v: &[&str]| v.iter().map(|s| format!("<{s}@x>")).collect::<Vec<_>>();
    a.store.act(Action::Label(blue), &[lunch, plan]).unwrap();
    a.settled("the label");
    assert_eq!((on(&a), a.subjects(View::Inbox).len(), a.within("Blue")), ((3, ids(&["p1", "p2"]), vec![], vec![]), 3, vec!["Lunch".into(), "Plan".into()]));
    // Moving into a folder, and to the archive, keeps the label here and there.
    a.store.act(Action::Move(work), &[lunch]).unwrap();
    a.store.act(Action::Archive, &[plan]).unwrap();
    a.settled("the moves");
    a.again();
    assert_eq!((on(&a), a.within("Blue"), a.within("Work")), ((1, ids(&["p1", "p2"]), ids(&["p1"]), ids(&["p2"])), vec!["Lunch".into(), "Plan".into()], vec!["Lunch".into()]));
    a.store.act(Action::Unlabel(blue), &[plan]).unwrap();
    a.settled("the label is off");
    a.again();
    assert_eq!((on(&a), a.within("Blue"), a.subjects(View::Archive)), ((1, ids(&["p1"]), ids(&["p1"]), ids(&["p2"])), vec!["Lunch".into()], vec!["Plan".into()]));

    // In Proton's own app: one label more and one less.
    a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": mail("p3", "Cy <cy@people.dev>", "Trip", 3.0).raw() }));
    a.server.call(json!({ "op": "delete", "path": "Labels/Blue", "id": "<p1@x>" }));
    a.until("the change", |a| { a.again(); a.within("Blue") == ["Trip"] });
    assert!(a.subjects(View::Inbox) == ["Trip"] && a.within("Work") == ["Lunch"]);
    // One that is nowhere but under the label is there too, and is not lost when the label goes.
    a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": mail("p4", "Di <di@people.dev>", "Alone", 4.0).raw() }));
    a.until("the lone one", |a| { a.again(); a.within("Blue") == ["Trip", "Alone"] });
    let new = a.store.create_label(a.account, "Red & big").unwrap();
    a.store.act(Action::Label(new), &[a.id("Trip")]).unwrap();
    a.store.delete_folder(blue).unwrap();
    a.settled("the end of the label");
    a.until("the folders", |a| a.store.folder_changes(a.account).unwrap().is_empty());
    a.again();
    assert_eq!((a.server.ids("Labels/Red & big"), a.server.ids("Archive").len(), a.folders()), (ids(&["p3"]), 2, vec!["Work".into(), "Red & big".into()]));
    let mut archive = a.subjects(View::Archive);
    archive.sort();
    assert!(archive == ["Alone", "Plan"] && a.subjects(View::Inbox) == ["Trip"] && a.well(), "{archive:?} {:?}", a.store.incidents());
}

/// Bridge lost its cache: every folder starts empty, under other numbers, and fills slowly. What is known only here stays with the mail,
/// and old mail is no news. The same holds for any server that is put back from a backup.
#[test]
fn a_mailbox_that_is_filled_again() {
    let m = [mail("p1", "Ana <ana@people.dev>", "Lunch", 1.0), mail("p2", "Jay <me@test.dev>", "Plan", 2.0), mail("p3", "Cy <cy@people.dev>", "Trip", 3.0), mail("x1", "Ad <ad@shop.dev>", "Sale", 4.0), mail("old", "Old <old@people.dev>", "Ancient", 24.0 * 400.0)];
    for a in [bridge(&m), App::connecting(Fixture::start(FULL, with_folders(&m, json!({ "Folders": { "folders": { "Work": {} } } })), ""))] {
        let work = |a: &App| a.store.user_folders().unwrap().into_iter().find(|f| f.name.ends_with("Work")).map(|f| f.id);
        a.until("the folder", |a| work(a).is_some() && a.subjects(View::Inbox).len() == 4);
        let (lunch, plan, trip) = (a.id("Lunch"), a.id("Plan"), a.id("Trip"));
        a.store.act(Action::Move(work(&a).unwrap()), &[trip]).unwrap();
        a.settled("the move");
        a.again();
        // Blocked only now, so what is here stays. If it came again as if it were new, it would go to the bin.
        a.store.block("ad@shop.dev", ugot_core::Role::Trash).unwrap();
        let later = now_ms() + 3_600_000;
        a.store.act(Action::Snooze(later), &[lunch]).unwrap();
        a.store.remind(plan, later).unwrap();
        let mut events = a.store.subscribe();
        for path in ["INBOX", "Folders/Work"] { a.server.call(json!({ "op": "rebuild", "path": path })); }
        // Moved here while nothing is there. It is done once the mail is back.
        a.store.act(Action::Archive, &[plan]).unwrap();
        a.until("the empty folders", |a| a.folder(Role::Inbox).last_uid.is_some_and(|u| u < 3) && a.status() == AccountStatus::Ok);
        a.again();
        assert_eq!((a.subjects(View::Snoozed), a.subjects(View::Inbox), a.store.threads(&ThreadQuery { folder: work(&a), ..ThreadQuery::new(View::Inbox) }).unwrap().threads.len()), (vec!["Lunch".to_string()], vec!["Sale".to_string()], 1));
        a.server.append(&mail("n1", "Di <di@people.dev>", "News", 0.0));
        for _ in 0..5 {
            for path in ["INBOX", "Folders/Work"] { a.server.call(json!({ "op": "refill", "path": path, "n": 1 })); }
            a.again();
        }
        a.settled("the change that waited");
        a.again();
        assert_eq!((a.id("News") > 0, a.server.ids("Archive"), a.server.ids("Folders/Work")), (true, vec!["<p2@x>".to_string()], vec!["<p3@x>".to_string()]));
        let snoozed = a.view(View::Snoozed);
        assert_eq!((snoozed.len(), snoozed[0].id, a.store.reminders().unwrap().len(), a.subjects(View::Inbox)), (1, lunch, 1, vec!["News".to_string(), "Sale".to_string()]));
        assert_eq!((a.view(View::Archive)[0].id, a.store.thread(trip).unwrap().unwrap().summary.folders.len()), (plan, 1));
        let news: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|e| if let Event::NewMail { subject, .. } = e { Some(subject) } else { None }).collect();
        assert_eq!(news, ["News"]);
        assert!(a.store.search("Ancient", None, 9).unwrap().is_empty() && a.server.ids("Trash").is_empty());
    }
}

/// Proton only takes mail out of Spam when it is erased there, and keeps what has a star or a label. "Forever" has to mean it, for these and no others.
/// Also if the server is slow to say that it has given the label, or never does, and more is done here meanwhile. Then Ugot gives it once more.
#[test]
fn proton_deletes_for_good() {
    for answer in ["quick", "slow", "lost"] {
        let a = bridge(&[mail("s1", "Win <win@shop.dev>", "Prize", 1.0), mail("s2", "Win <win@shop.dev>", "Second prize", 2.0), mail("t1", "Bo <bo@people.dev>", "Old plan", 3.0), mail("t2", "Bo <bo@people.dev>", "Older plan", 4.0), mail("p1", "Ana <ana@people.dev>", "Lunch", 5.0)]);
        let id = |s| a.id(s);
        let (prize, second, plan, older, lunch) = (id("Prize"), id("Second prize"), id("Old plan"), id("Older plan"), id("Lunch"));
        match answer { "slow" => { a.server.call(json!({ "op": "pause", "command": "UID COPY", "ms": 700 })); } "lost" => { a.server.call(json!({ "op": "refuse", "command": "UID COPY", "answer": "CUT AFTER" })); } _ => {} }
        a.store.act(Action::Label(a.own("Blue")), &[plan, lunch]).unwrap();
        if answer != "quick" { a.until("the label", |a| !a.server.ids("Labels/Blue").is_empty()); }
        a.store.act(Action::Star, &[plan]).unwrap();
        a.store.act(Action::Spam, &[prize, second]).unwrap();
        a.store.act(Action::Trash, &[plan, older]).unwrap();
        a.settled("the bins");
        assert!(answer == "quick" || a.server.log().iter().filter(|l| l.contains("UID COPY")).count() > 1, "{answer}");
        let erase = |view, thread| { let ids = a.store.discarded(view, None, Some(&[thread])).unwrap().0; assert_eq!(a.store.purge(&ids).unwrap(), 1); };
        erase(View::Spam, prize);
        erase(View::Trash, plan);
        a.until("the end of both", |a| a.clean() && a.server.ids("All Mail").len() == 3);
        let kept = |path: &str| { let mut v = a.server.ids(path); v.sort(); v };
        assert_eq!((kept("All Mail"), kept("Spam"), kept("Trash"), kept("Labels/Blue"), kept("INBOX")), (vec!["<p1@x>".into(), "<s2@x>".into(), "<t2@x>".into()], vec!["<s2@x>".into()], vec!["<t2@x>".into()], vec!["<p1@x>".into()], vec!["<p1@x>".to_string()]));
        assert_eq!((a.subjects(View::Spam), a.subjects(View::Trash)), (vec!["Second prize".to_string()], vec!["Older plan".to_string()]));
        a.again();
        assert!(a.well() && a.within("Blue") == ["Lunch"]);
    }
}

/// Mail from before the time that Ugot keeps stays on the server, and is all that is left there.
#[test]
fn proton_bridge_with_only_older_mail_left() {
    let a = bridge(&[mail("old", "Old <old@people.dev>", "Ancient", 24.0 * 400.0), mail("p1", "Ana <ana@people.dev>", "Lunch", 1.0)]);
    assert_eq!(a.subjects(View::Inbox), ["Lunch"]);
    a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<p1@x>" }));
    a.until("the end of it", |a| a.subjects(View::Inbox).is_empty());
    a.again();
    assert!(a.well() && a.server.ids("INBOX") == ["<old@x>"], "{:?}", a.store.incidents());
}

/// "No such message" where there are some: nothing here goes away, the user is told, and the other folders are read all the same.
#[test]
fn a_refusal_is_not_an_empty_folder() {
    let a = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
    a.until("the folders", |a| a.within("Clients").len() == 2);
    let (inbox, sent) = (a.subjects(View::Inbox), mail("o1", "Jay <me@test.dev>", "Out", 1.0));
    for (n, command) in ["UID SEARCH UID", "UID FETCH [0-9]+:. [(]UID FLAGS[)]"].into_iter().enumerate() {
        a.server.call(json!({ "op": "refuse", "command": command, "answer": "NO no such message", "path": "INBOX" }));
        let id = ["w1", "w2"][n];
        if n == 0 { a.server.call(json!({ "op": "append", "path": "Sent", "raw": sent.raw() })); }
        a.server.call(json!({ "op": "append", "path": "Travel", "raw": ana(id, ["Boat", "Train"][n], 1.0).raw() }));
        for _ in 0..4 { a.engine.check(a.account); std::thread::sleep(Duration::from_millis(300)); }
        a.until("the other folders", |a| a.within("Travel").len() == n + 1 && a.subjects(View::Sent).contains(&"Out".to_string()));
        a.until("the trouble", |a| a.store.health(a.account).receiving.trouble.is_some());
        assert!(a.store.health(a.account).receiving.detail.unwrap().contains("no such message"));
        assert_eq!((a.subjects(View::Inbox), a.within("Clients").len()), (inbox.clone(), 2), "{command}");
        a.server.call(json!({ "op": "refuse" }));
        a.engine.check(a.account);
        a.until("the recovery", |a| a.status() == AccountStatus::Ok && a.store.health(a.account).receiving.trouble.is_none());
    }
    assert_eq!(a.subjects(View::Inbox), inbox);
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
    use ugot_mail::{check::Step, health::{Pace, NOTIFY}};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// The network of the Mac: 0 for none, otherwise which one.
    type Net = Arc<AtomicUsize>;
    struct Out { a: App, net: Net, events: Mutex<tokio::sync::broadcast::Receiver<Event>> }
    impl std::ops::Deref for Out { type Target = App; fn deref(&self) -> &App { &self.a } }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn quick(net: &Net) -> Pace {
        let net = net.clone();
        Pace { poll: ms(300), retry: ms(150), longest: ms(600), rejected: ms(60_000), grace: ms(10_000), answer: ms(500), search: ms(3000), tick: ms(40), alarm: ms(700), send_alarm: ms(700), network: Arc::new(move || Some(net.load(SeqCst)).filter(|n| *n > 0).map(|n| n.to_string())) }
    }
    fn out(server: Fixture, settings: ServerSettings, change: impl Fn(&mut Pace)) -> Out { let s = server.services(); with(server, settings, s, change) }
    /// Neither Google nor Microsoft, which put sent mail in Sent themselves.
    fn elsewhere(s: &Fixture) -> Services { let mut o = s.services(); for p in [&mut o.google, &mut o.microsoft] { (p.imap, p.smtp) = (Fixture::endpoint(1), Fixture::endpoint(1)); } o }
    fn host() -> Out { let s = Fixture::start(FULL, storage(&usual()), ""); let (set, all) = (s.settings(), elsewhere(&s)); with(s, set, all, |_| ()) }
    fn with(server: Fixture, settings: ServerSettings, services: Services, change: impl Fn(&mut Pace)) -> Out { with_store(Store::open_in_memory().unwrap(), server, settings, services, change) }
    fn with_store(store: Store, server: Fixture, settings: ServerSettings, services: Services, change: impl Fn(&mut Pace)) -> Out {
        let net: Net = Arc::new(AtomicUsize::new(1));
        let mut pace = quick(&net);
        change(&mut pace);
        let secrets = Arc::new(MemorySecrets::default());
        let events = Mutex::new(store.subscribe());
        let engine = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace, ..services }).unwrap();
        let account = block_on(engine.add_account(login("testpass", settings))).unwrap().id;
        let o = Out { a: App { engine, store, secrets, account, server: server.into() }, net, events };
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

    /// The line is lost, and the next ones are met as `how` says.
    fn lose(a: &Out, how: serde_json::Value) -> Instant {
        a.server.call(how);
        a.gate("imap", "hang"); a.gate("imap", "ok");
        Instant::now()
    }

    #[test]
    fn a_line_without_another_end_is_given_up() {
        // Given up after 2 s, or half a second if somebody waits.
        let a = imap(|p| p.answer = ms(6000));
        let n = a.tries("imap");
        let began = lose(&a, json!({ "op": "greet", "what": "imap", "deaf": 1 }));
        a.until("another line", |a| a.tries("imap") == n + 2);
        let took = began.elapsed();
        assert!(took > ms(1900) && took < ms(5000), "{took:?}");
        a.recovers();
        assert!(a.store.incidents().is_empty(), "nobody has to know: {:?}", a.store.incidents());

        let began = lose(&a, json!({ "op": "greet", "what": "imap", "deaf": 1 }));
        a.until("the silent line", |a| a.tries("imap") == n + 3);
        a.engine.check(a.account);
        a.until("another line", |a| a.tries("imap") == n + 4);
        assert!(began.elapsed() < ms(1900), "Refresh waited {:?}", began.elapsed());
        over(&a);
        assert_eq!(step(&a), Step::Done { but: None });
    }

    #[test]
    fn pop_and_sending_give_up_a_silent_line_too() {
        let patient = |p: &mut Pace| p.answer = ms(6000);
        let s = Fixture::pop(&usual());
        let set = s.pop_settings();
        let p = out(s, set, |c| { patient(c); c.poll = ms(60_000) });
        let n = p.tries("pop");
        p.server.call(json!({ "op": "greet", "what": "pop", "deaf": 1 }));
        let began = Instant::now();
        p.engine.check(p.account);
        over(&p);
        assert_eq!((step(&p), p.tries("pop")), (Step::Done { but: None }, n + 2));
        assert!(began.elapsed() < ms(1900), "Refresh waited {:?}", began.elapsed());

        let a = imap(patient);
        let n = a.tries("smtp");
        a.server.call(json!({ "op": "greet", "what": "smtp", "deaf": 1 }));
        a.send(draft("x@people.dev", "Once", "x"));
        a.until("it to be sent", |a| a.store.outbox().unwrap().is_empty());
        assert_eq!((a.server.received().len(), a.tries("smtp")), (1, n + 2), "one message over the second line");
        // Always slow, longer than the first line is given.
        a.server.call(json!({ "op": "greet", "what": "smtp", "late": 2600 }));
        a.send(draft("x@people.dev", "Slowly", "x"));
        a.until("it to be sent", |a| a.store.outbox().unwrap().is_empty());
        std::thread::sleep(ms(500));
        assert_eq!((a.server.received().len(), a.put().trouble), (2, None), "nobody has to know");
    }

    #[test]
    fn a_server_that_is_always_slow_to_greet_is_still_reached() {
        let a = imap(|p| p.answer = ms(6000));
        let n = a.tries("imap");
        lose(&a, json!({ "op": "greet", "what": "imap", "late": 2600 }));
        a.until("the slow line", |a| a.tries("imap") == n + 1);
        // However often somebody asks.
        let end = Instant::now() + ms(2500);
        while Instant::now() < end { a.engine.check(a.account); std::thread::sleep(ms(50)); }
        over(&a);
        a.recovers();
        assert_eq!((step(&a), a.tries("imap")), (Step::Done { but: None }, n + 2));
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

    /// The server takes the message, but not the copy for Sent. The copy waits, also over a restart, the person hears of it once, and nothing is sent again.
    #[test]
    fn a_copy_that_does_not_get_into_sent_is_kept_until_it_does() {
        let a = host();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "command": "APPEND", "answer": "NO [OVERQUOTA] Full" }));
        a.send(draft("x@people.dev", "Offer", "x"));
        let mut told = vec![];
        let end = Instant::now() + Duration::from_secs(12);
        while told.is_empty() { assert!(Instant::now() < end, "nobody was told"); told = refusals(|| events.try_recv().ok()); std::thread::sleep(Duration::from_millis(20)); }
        assert!(told.len() == 1 && told[0].contains("“Offer” was sent") && a.store.outbox().unwrap().is_empty(), "{told:?}");
        // It is no reason to wait with quitting.
        let began = Instant::now();
        a.engine.shutdown();
        assert!(began.elapsed() < Duration::from_millis(900), "{:?}", began.elapsed());
        assert_eq!((a.server.received().len(), a.store.unfiled().unwrap().len(), a.server.ids("Sent").len()), (1, 1, 0));
        a.server.call(json!({ "op": "refuse" }));
        let engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), elsewhere(&a.server)).unwrap();
        a.until("the copy", |a| a.server.ids("Sent").len() == 1 && a.store.unfiled().unwrap().is_empty() && a.subjects(View::Sent) == ["Offer"]);
        assert_eq!((a.server.received().len(), refusals(|| events.try_recv().ok()).len()), (1, 0));
        engine.shutdown();
    }
    /// The server has saved the copy, but quitting comes before its answer. It is looked for, and not saved twice.
    #[test]
    fn a_copy_whose_answer_got_lost_is_in_sent_once() {
        let a = host();
        a.server.call(json!({ "op": "refuse", "command": "APPEND", "answer": "MUTE" }));
        a.send(draft("x@people.dev", "Offer", "x"));
        a.until("the copy", |a| a.server.ids("Sent").len() == 1);
        assert!(a.store.outbox().unwrap().is_empty());
        let began = Instant::now();
        a.engine.shutdown();
        assert!(began.elapsed() < Duration::from_millis(5900), "{:?}", began.elapsed());
        assert_eq!(a.store.unfiled().unwrap().len(), 1);
        let engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), elsewhere(&a.server)).unwrap();
        a.until("it to be found", |a| a.store.unfiled().unwrap().is_empty());
        assert_eq!((a.server.ids("Sent").len(), a.server.received().len()), (1, 1));
        engine.shutdown();
    }
    /// Another app files it in a folder. Just as Ugot reads that folder, where the inbox still has it for all it knows, the person throws it away.
    #[test]
    fn thrown_away_while_the_folder_is_read_in_which_another_app_put_it() {
        let s = Fixture::start(FULL, with_folders(&usual(), office()), "");
        let set = s.settings();
        let a = out(s, set, |p| p.grace = ms(300));
        a.until("the folders", |a| a.within("Travel").is_empty() && a.within("Clients").len() == 2);
        a.again();
        let t = a.id("Invoice");
        let has = a.messages(t)[0].message_id.clone();
        let heard = |what: &str| a.until(what, |a| a.server.log().iter().any(|l| l.contains(what)));
        a.server.log();
        // The inbox was read already, so Ugot hears of it in the folder first.
        a.server.call(json!({ "op": "pause", "command": "STATUS \"Clients\"", "ms": 300 }));
        a.engine.check(a.account);
        heard("STATUS \"Clients\"");
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": has, "to": "Travel" })), true);
        a.server.call(json!({ "op": "pause", "command": "UID FETCH .*ENVELOPE", "ms": 300 }));
        heard("ENVELOPE");
        a.store.act(Action::Trash, &[t]).unwrap();
        a.until("the end", |a| a.clean());
        a.again();
        let raws = |path: &str| a.server.call(json!({ "op": "raws", "path": path })).as_array().map_or(0, Vec::len);
        assert_eq!((raws("Travel"), raws("Trash"), a.view(View::Trash).len()), (0, 1, 1));
    }
    /// How often it was tried to put a copy in Sent.
    fn appends(a: &Out, n: &mut usize) -> usize { *n += a.server.log().iter().filter(|l| l.contains("APPEND")).count(); *n }
    /// A full mailbox gets the message three times and not again before an hour has passed. A refused sign-in is not repeated until the account gets mail again.
    /// To be offline for a while is no news.
    #[test]
    fn a_copy_for_sent_does_not_wear_out_the_server() {
        let mut n = 0;
        let a = host();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "command": "APPEND", "answer": "NO [OVERQUOTA] Full" }));
        a.server.log();
        a.send(draft("x@people.dev", "Offer", "x"));
        let end = Instant::now() + Duration::from_secs(12);
        while refusals(|| events.try_recv().ok()).is_empty() { assert!(Instant::now() < end, "nobody was told"); std::thread::sleep(ms(20)); }
        assert_eq!(appends(&a, &mut n), 3);
        n = 0;
        a.server.log();
        std::thread::sleep(ms(2500));
        assert_eq!(appends(&a, &mut n), 0, "it goes on sending it");
        // The person can look at it, save it and have it tried at once.
        let c = a.engine.unfiled().unwrap().remove(0);
        assert_eq!((c.subject.as_str(), &c.to[..], c.account_id, c.trying), ("Offer", &["x@people.dev".to_string()][..], a.account, false));
        let raw = a.engine.unfiled_source(c.id).unwrap().unwrap();
        assert!(raw.len() == c.size && String::from_utf8_lossy(&raw).contains("Subject: Offer"));
        a.server.call(json!({ "op": "refuse" }));
        a.engine.file_again(c.id);
        a.until("the copy", |a| a.server.ids("Sent").len() == 1 && a.engine.unfiled().unwrap().is_empty());
        assert!(a.engine.unfiled_source(c.id).unwrap().is_none());

        let a = host();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "command": "(LOGIN|AUTHENTICATE)", "answer": "NO [AUTHENTICATIONFAILED] No" }));
        a.server.log();
        a.send(draft("x@people.dev", "Offer", "x"));
        a.until("the message to leave", |a| a.server.received().len() == 1);
        std::thread::sleep(ms(3000));
        let tries = a.server.log().iter().filter(|l| l.contains("LOGIN") || l.contains("AUTHENTICATE")).count();
        assert!(tries <= 4, "{tries} sign-ins");
        a.server.call(json!({ "op": "refuse" }));
        a.engine.check(a.account);
        a.until("the copy", |a| a.server.ids("Sent").len() == 1 && a.engine.unfiled().unwrap().is_empty());
        assert_eq!((refusals(|| events.try_recv().ok()), a.server.received().len()), (vec![], 1));

        let a = host();
        let mut events = a.store.subscribe();
        a.gate("imap", "down");
        a.send(draft("x@people.dev", "Offer", "x"));
        a.until("the message to leave", |a| a.server.received().len() == 1);
        std::thread::sleep(ms(3000));
        a.gate("imap", "ok");
        a.until("the copy", |a| a.server.ids("Sent").len() == 1 && a.engine.unfiled().unwrap().is_empty());
        assert_eq!(refusals(|| events.try_recv().ok()), Vec::<String>::new());
    }
    /// Many leave at the same moment, and each copy is put in Sent by one, not by two.
    #[test]
    fn each_copy_is_filed_by_one() {
        let a = host();
        a.server.log();
        for i in 0..40 { a.send(draft("x@people.dev", &format!("Offer {i}"), "x")); }
        // The outbox looks again all the time, also in the very moment in which one has left.
        let (store, stop) = (a.store.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let end = stop.clone();
        let busy = std::thread::spawn(move || while !end.load(SeqCst) { store.emit(Event::Outbox); std::thread::sleep(Duration::from_micros(50)); });
        a.until("all copies", |a| a.server.received().len() == 40 && a.store.unfiled().unwrap().is_empty());
        stop.store(true, SeqCst);
        busy.join().unwrap();
        let log = a.server.log();
        let count = |what: &str| log.iter().filter(|l| l.contains(what)).count();
        // One line for each: there is no search while Sent is empty.
        assert_eq!((a.server.ids("Sent").len(), count("APPEND"), count("LOGOUT")), (40, 40, 40));
    }
    /// It has left, and then the disk is full. It does not look unsent, not even after a new start, and the copy gets to Sent all the same.
    #[test]
    fn what_was_sent_while_the_disk_was_full_is_not_sent_again() {
        for (full, quota, still) in [("INSERT ON unfiled", false, false), ("INSERT ON unfiled", true, false), ("DELETE ON outbox", true, false), ("INSERT ON unfiled", true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("mail.db");
            let store = Store::open(&path, &[7; 32]).unwrap();
            let sql = |s: &str| rusqlite::Connection::open(&path).unwrap().execute_batch(&format!("PRAGMA key = \"x'{}'\"; PRAGMA busy_timeout = 5000; {s}", "07".repeat(32))).unwrap();
            let s = Fixture::start(FULL, storage(&usual()), "");
            let (set, all) = (s.settings(), elsewhere(&s));
            let a = with_store(store, s, set, all, |_| ());
            let mut events = a.store.subscribe();
            sql(&format!("CREATE TRIGGER full BEFORE {full} BEGIN SELECT RAISE(ABORT, 'disk full'); END"));
            if quota { a.server.call(json!({ "op": "refuse", "command": "APPEND", "answer": "NO [OVERQUOTA] Full" })); }
            a.send(draft("x@people.dev", "Offer", "x"));
            if quota {
                a.until("the message to leave", |a| a.server.received().len() == 1);
                let (mut told, end) = (vec![], Instant::now() + Duration::from_secs(12));
                while told.is_empty() { assert!(Instant::now() < end, "nobody was told"); told = refusals(|| events.try_recv().ok()); std::thread::sleep(ms(20)); }
                assert!(told.len() == 1 && told[0].contains("nor on this computer"), "{told:?}");
                // The server has room again, and in one case the disk is as full as before.
                if !still { sql("DROP TRIGGER full"); }
                a.server.call(json!({ "op": "refuse" }));
                std::thread::sleep(ms(200));
                a.store.emit(Event::Outbox);
            }
            a.until("the copy", |a| a.server.ids("Sent").len() == 1 && a.store.unfiled().unwrap().is_empty() && a.store.outbox().unwrap().is_empty());
            a.engine.shutdown();
            let engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), elsewhere(&a.server)).unwrap();
            std::thread::sleep(ms(300));
            assert_eq!((a.store.outbox().unwrap().len(), a.server.received().len(), a.server.ids("Sent").len()), (0, 1, 1));
            engine.shutdown();
        }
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

    fn step(a: &App) -> Step { a.engine.checks()[&a.account].step.clone() }
    fn failed(a: &App) -> Option<State> { if let Step::Failed { state, .. } = step(a) { Some(state) } else { None } }
    fn over(a: &App) { a.until("the end of the check", |a| a.engine.checks()[&a.account].over()) }

    #[test]
    fn a_check_tells_what_came_of_it() {
        // Nothing comes in by itself here.
        let slow = |p: &mut Pace| p.poll = ms(60_000);
        let quiet = ["SPECIAL-USE", "UIDPLUS", "MOVE", "AUTH-PLAIN", "SASL-IR"];
        let s = Fixture::start(&quiet, storage(&usual()), "");
        let set = s.settings();
        let i = out(s, set, slow);
        let s = Fixture::pop(&usual());
        let set = s.pop_settings();
        let p = out(s, set, slow);
        let s = Fixture::jmap(&usual());
        let set = s.jmap_settings();
        let j = out(s, set, slow);
        for a in [&i, &p, &j] {
            assert!(a.engine.checks().is_empty());
            a.engine.check(a.account);
            over(a);
            assert_eq!((step(a), a.engine.checks()[&a.account].new), (Step::Done { but: None }, 0));
            assert_eq!(a.get().state, State::Ok);
        }
        let news = mail("news", "Eve <eve@people.dev>", "News", 0.0);
        i.server.append(&news);
        i.engine.sync_now();
        over(&i);
        assert_eq!((step(&i), i.engine.checks()[&i.account].new, i.find("News").is_some()), (Step::Done { but: None }, 1, true));
        for (a, what) in [(&i, "imap"), (&p, "pop"), (&j, "jmap")] {
            for (mode, state) in [("hang", State::Silent), ("down", State::Silent), ("busy", State::Busy)] {
                a.gate(what, mode);
                a.engine.check(a.account);
                assert_ne!(step(a), Step::Done { but: None }, "what was found before does not answer it");
                over(a);
                assert_eq!(failed(a), Some(state), "{what} {mode}: {:?}", step(a));
                a.gate(what, "ok");
                a.engine.check(a.account);
                over(a);
                assert_eq!(step(a), Step::Done { but: None }, "{what} after {mode}");
            }
        }
        i.gate("imap", "down");
        i.net.store(0, SeqCst);
        i.waits_in(State::Offline);
        i.engine.check(i.account);
        over(&i);
        assert_eq!(failed(&i), Some(State::Offline));
    }

    #[test]
    fn a_check_of_a_refused_account_or_folder_says_so() {
        let a = imap(|p| p.poll = ms(60_000));
        a.server.call(json!({ "op": "refuse", "command": "AUTHENTICATE", "answer": "NO [AUTHENTICATIONFAILED] Invalid credentials" }));
        a.gate("imap", "down"); a.gate("imap", "ok");
        a.waits_in(State::SignIn);
        let n = a.tries("imap");
        a.engine.sync_now();
        assert_eq!((failed(&a), a.tries("imap")), (Some(State::SignIn), n), "left alone, and said so at once");
        a.engine.check(a.account);
        over(&a);
        assert_eq!(failed(&a), Some(State::SignIn));
        assert!(a.tries("imap") > n);
        a.server.call(json!({ "op": "refuse" }));
        a.engine.check(a.account);
        over(&a);
        assert_eq!(step(&a), Step::Done { but: None });

        let b = App::connecting(Fixture::start(FULL, with_folders(&usual(), office()), ""));
        b.until("the folders", |a| a.within("Clients").len() == 2);
        b.server.call(json!({ "op": "refuse", "command": "UID (SEARCH|FETCH)", "answer": "NO not now", "path": "Travel" }));
        b.server.call(json!({ "op": "append", "path": "Travel", "raw": ana("t1", "Boat", 1.0).raw() }));
        b.engine.check(b.account);
        over(&b);
        assert_eq!(step(&b), Step::Done { but: Some("The folder Travel could not be read".into()) });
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
        let a = App { engine, store, secrets, account, server: s.into() };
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

// ---------------------------------------------------------------- review of `bridge`: these fail

/// An ordinary server whose own folders are called Folders and Labels, as after a copy of a Proton mailbox. Nothing here is Bridge.
fn copied_from_proton(blue: &[Mail]) -> App {
    App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" }, "Folders": { "flags": ["\\Noselect"], "folders": { "Work": {} } }, "Labels": { "flags": ["\\Noselect"], "folders": { "Blue": { "messages": all(blue) } } } })), ""))
}
impl App {
    /// Everything the server still has of this message, wherever it is.
    fn anywhere(&self, id: &str) -> Vec<String> {
        let paths: Vec<String> = serde_json::from_value(self.server.call(json!({ "op": "folders" }))).unwrap();
        paths.into_iter().filter(|p| !["Folders", "Labels"].contains(&p.as_str()) && self.server.ids(p).contains(&id.to_string())).collect()
    }
}

/// Taking the label off mail that is nowhere else has to archive it. It is erased first, and then there is nothing to copy.
#[test]
fn review_unlabel_of_a_lone_message_archives_it() {
    let a = bridge(&[ana("p1", "Lunch", 1.0)]);
    a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": ana("p4", "Alone", 4.0).raw() }));
    a.until("the lone one", |a| { a.again(); a.within("Blue") == ["Alone"] });
    a.store.act(Action::Unlabel(a.own("Blue")), &[a.found("Alone").id]).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while a.server.ids("Archive").is_empty() && Instant::now() < end { a.again(); std::thread::sleep(Duration::from_millis(200)); }
    let here = a.store.search("Alone", None, 5).unwrap().len();
    assert_eq!((a.server.ids("Archive"), here), (vec!["<p4@x>".to_string()], 1), "log: {:#?}", a.server.log());
}
/// The same on a server that is not Bridge: the only copy is erased for good.
#[test]
fn review_unlabel_elsewhere_erases_the_only_copy() {
    let a = copied_from_proton(&[ana("b1", "Only copy", 4.0)]);
    a.until("the folder", |a| a.folders().iter().any(|f| f.ends_with("Blue")) && !a.store.search("Only copy", None, 5).unwrap().is_empty());
    let blue = a.store.user_folders().unwrap().into_iter().find(|f| f.name.ends_with("Blue")).unwrap().id;
    a.store.act(Action::Unlabel(blue), &[a.found("Only copy").id]).unwrap();
    let end = Instant::now() + Duration::from_secs(16);
    while a.anywhere("<b1@x>").as_slice() != ["Archive"] && Instant::now() < end { a.again(); std::thread::sleep(Duration::from_millis(200)); }
    assert_eq!((a.anywhere("<b1@x>"), a.store.search("Only copy", None, 5).unwrap().len()), (vec!["Archive".to_string()], 1), "log: {:#?}", a.server.log());
}
/// There a "label" is a folder with mail in it, and deleting it takes along mail that Ugot has never shown.
#[test]
fn review_deleting_a_folder_called_label_keeps_its_mail() {
    let a = copied_from_proton(&[ana("b1", "Recent", 4.0), ana("b0", "Before", 24.0 * 400.0)]);
    a.until("the folder", |a| !a.store.search("Recent", None, 5).unwrap().is_empty());
    let blue = a.store.user_folders().unwrap().into_iter().find(|f| f.name.ends_with("Blue")).unwrap().id;
    let refused = a.store.delete_folder(blue).is_err();
    if !refused { a.until("the change", |a| a.store.folder_changes(a.account).unwrap().is_empty()); a.again(); }
    assert!(!a.anywhere("<b0@x>").is_empty(), "refused here: {refused}; log: {:#?}", a.server.log());
}
/// Ugot never reads Trash, so it does not know that its numbers changed. Without a Message-ID nothing else tells two messages apart.
#[test]
fn review_emptying_a_renumbered_bin_erases_only_what_was_chosen() {
    let raw = |subject: &str, h: f64| ana("zz", "zz", h).raw().replace("Message-ID: <zz@x>\r\n", "").replace("Subject: zz", &format!("Subject: {subject}"));
    let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw("Chosen", 1.0) }));
    a.until("the mail", |a| a.find("Chosen").is_some());
    a.store.act(Action::Trash, &[a.id("Chosen")]).unwrap();
    a.settled("the bin");
    // Another app throws something away, and then the server numbers its Trash anew.
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw("Not chosen", 2.0) }));
    a.server.call(json!({ "op": "shuffle", "path": "Trash" }));
    a.again();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    let end = Instant::now() + Duration::from_secs(8);
    while !a.clean() && Instant::now() < end { a.again(); }
    let left: Vec<String> = serde_json::from_value(a.server.call(json!({ "op": "raws", "path": "Trash" }))).unwrap();
    assert!(left.iter().any(|r| r.contains("Subject: Not chosen")), "left in Trash: {left:#?}; log: {:#?}", a.server.log());
}
/// Bridge without its cache lists its folders before there is mail in them. What only Ugot knows has to wait for that mail too.
#[test]
fn review_a_folder_that_comes_back_keeps_what_is_known_here() {
    let a = bridge(&[ana("p1", "Lunch", 1.0), ana("p3", "Trip", 3.0)]);
    let trip = a.id("Trip");
    a.store.act(Action::Move(a.own("Work")), &[trip]).unwrap();
    a.settled("the move");
    a.again();
    a.store.act(Action::Snooze(now_ms() + 3_600_000), &[trip]).unwrap();
    // For a moment there is no such folder, then it is there and empty, then it has its mail.
    a.server.call(json!({ "op": "remove", "path": "Folders/Work" }));
    for path in ["INBOX", "Sent", "Archive"] { a.server.call(json!({ "op": "renumber", "path": path })); }
    a.again();
    a.server.call(json!({ "op": "make", "path": "Folders/Work" }));
    a.again();
    a.server.call(json!({ "op": "append", "path": "Folders/Work", "raw": ana("p3", "Trip", 3.0).raw() }));
    a.until("the mail", |a| { a.again(); a.folders().iter().any(|f| f.ends_with("Work")) && !a.store.search("Trip", None, 5).unwrap().is_empty() });
    // (The stand-in then lists "Folders" as a folder that can be opened. What is lost is lost before that.)
    assert_eq!(a.view(View::Snoozed).iter().map(|t| t.id).collect::<Vec<_>>(), [trip]);
}

/// The line drops at every step of taking the label off mail that is nowhere else. It is never erased before it is in the archive.
#[test]
fn proton_a_label_comes_off_last() {
    for (path, command, answer) in [("Labels/Blue", "UID COPY", "CUT"), ("Labels/Blue", "UID COPY", "CUT AFTER"), ("Archive", "UID FETCH", "CUT"), ("Labels/Blue", "UID STORE .*Deleted", "CUT"), ("Labels/Blue", "UID EXPUNGE", "CUT"), ("Labels/Blue", "UID EXPUNGE", "CUT AFTER"), ("Labels/Blue", "UID EXPUNGE", "NO not now")] {
        let a = bridge(&[]);
        a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": ana("p4", "Alone", 4.0).raw() }));
        a.until("the lone one", |a| { a.again(); a.within("Blue") == ["Alone"] });
        a.server.log();
        a.server.call(json!({ "op": "refuse", "path": path, "command": command, "answer": answer }));
        a.store.act(Action::Unlabel(a.own("Blue")), &[a.found("Alone").id]).unwrap();
        a.settled("the change");
        let log = a.server.log().join("\n");
        assert!(log.contains("CONNECT") == answer.starts_with("CUT"), "{path} {command} {answer}: {log}");
        assert!(a.server.ids("Archive").len() == 1 && a.subjects(View::Archive) == ["Alone"], "{path} {command} {answer}: {log}");
        assert_eq!(a.server.ids("Labels/Blue").is_empty(), answer != "NO not now", "{path} {command} {answer}: {log}");
    }
}
/// Two messages with one Message-ID: Bridge has a name of its own for each, so the label comes off the right one. Without that name nothing is guessed.
#[test]
fn proton_twins_keep_their_labels() {
    for named in [true, false] {
        let twin = |body: &str| ana("p1", "Lunch", 1.0).body(body).extra(&if named { format!("X-Pm-Internal-Id: {body}==\r\nContent-Type: text/plain") } else { "Content-Type: text/plain".into() });
        let a = bridge(&[twin("one")]);
        for t in ["one", "two"] { a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": twin(t).raw() })); }
        a.until("the label", |a| { a.again(); a.within("Blue") == ["Lunch"] });
        a.store.act(Action::Unlabel(a.own("Blue")), &[a.id("Lunch")]).unwrap();
        a.settled("the change");
        let left: Vec<String> = serde_json::from_value(a.server.call(json!({ "op": "raws", "path": "Labels/Blue" }))).unwrap();
        assert_eq!((left.len(), left.iter().any(|r| r.ends_with("two")), a.server.ids("INBOX").len()), (if named { 1 } else { 2 }, true, 1), "{left:#?}");
    }
}
/// Without MOVE a message is copied, and erased only once the copy is certain. One without an id has nothing but its number.
#[test]
fn moving_by_copy_erases_nothing_that_did_not_arrive() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("zz", "Nameless", 2.0).raw().replace("Message-ID: <zz@x>\r\n", "") }));
    a.until("both", |a| a.find("Nameless").is_some() && a.find("Lunch").is_some());
    a.store.act(Action::Archive, &[a.id("Nameless"), a.id("Lunch")]).unwrap();
    a.settled("the move");
    a.again();
    assert_eq!((a.server.ids("INBOX").len(), a.server.ids("Archive").len(), a.subjects(View::Archive).len(), a.subjects(View::Inbox).len()), (0, 2, 2, 0));
}
/// Taken out of the bin and deleted for good, after the server numbered the bin anew: without an id both are refused, and the user is told.
#[test]
fn a_renumbered_bin_gives_back_only_what_is_certain() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 3.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    let raw = |s: &str| ana("zz", "zz", 1.0).raw().replace("Message-ID: <zz@x>\r\n", "").replace("Subject: zz", &format!("Subject: {s}"));
    a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw("Nameless") }));
    a.until("both", |a| a.find("Nameless").is_some() && a.find("Lunch").is_some());
    let (nameless, lunch) = (a.id("Nameless"), a.id("Lunch"));
    a.store.act(Action::Trash, &[nameless]).unwrap();
    a.settled("one in the bin");
    a.store.act(Action::Trash, &[lunch]).unwrap();
    a.settled("both in the bin");
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw("Other") }));
    a.server.call(json!({ "op": "shuffle", "path": "Trash" }));
    a.again();
    let mut events = a.store.subscribe();
    a.store.act(Action::Restore, &[nameless, lunch]).unwrap();
    a.settled("the way back");
    assert_eq!((a.server.ids("INBOX"), a.server.ids("Trash").len(), a.subjects(View::Trash)), (vec!["<p1@x>".to_string()], 2, vec!["Nameless".to_string()]));
    assert!(refusals(|| events.try_recv().ok()).concat().contains("told apart"));
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.settled("the refusal");
    assert!(a.server.ids("Trash").len() == 2 && a.subjects(View::Trash) == ["Nameless"] && refusals(|| events.try_recv().ok()).concat().contains("told apart"));
}
/// Two in the bin with one id, and the bin was numbered anew: which one was chosen nobody can tell, so both stay.
#[test]
fn twins_in_a_renumbered_bin_both_stay() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": ana("p1", "Dinner", 2.0).raw() }));
    a.server.call(json!({ "op": "shuffle", "path": "Trash" }));
    a.again();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.settled("the refusal");
    assert_eq!((a.server.ids("Trash").len(), a.subjects(View::Trash)), (2, vec!["Lunch".to_string()]));
}

// ---------------------------------------------------------------- second review of `bridge`

/// Mail that was only under a label is thrown away, and at once that is taken back. It must not stay in the bin, where Proton erases it after a month.
#[test]
fn review2_undo_of_throwing_away_a_lone_message() {
    let a = bridge(&[ana("p1", "Lunch", 1.0)]);
    a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": ana("p4", "Alone", 4.0).raw() }));
    a.until("the lone one", |a| { a.again(); a.within("Blue") == ["Alone"] });
    let undo = a.store.act(Action::Trash, &[a.found("Alone").id]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.store.undo(&undo).unwrap();
    a.settled("the way back");
    a.again();
    assert_eq!((a.server.ids("Trash"), a.subjects(View::Trash), refusals(|| events.try_recv().ok())), (vec![], vec![], vec![]), "log: {:#?}", a.server.log());
}
/// The label comes off by mistake, and at once that is taken back.
#[test]
fn review2_undo_of_unlabel_gives_the_label_back() {
    let a = bridge(&[ana("p1", "Lunch", 1.0)]);
    a.server.call(json!({ "op": "append", "path": "Labels/Blue", "raw": ana("p4", "Alone", 4.0).raw() }));
    a.until("the lone one", |a| { a.again(); a.within("Blue") == ["Alone"] });
    let undo = a.store.act(Action::Unlabel(a.own("Blue")), &[a.found("Alone").id]).unwrap();
    a.settled("the change");
    let mut events = a.store.subscribe();
    a.store.undo(&undo).unwrap();
    a.settled("the way back");
    a.again();
    assert_eq!((a.server.ids("Labels/Blue"), a.within("Blue"), refusals(|| events.try_recv().ok())), (vec!["<p4@x>".to_string()], vec!["Alone".to_string()], vec![]), "log: {:#?}", a.server.log());
}
/// Mail is filed while there is no connection, and when it is back Bridge does not list the folder for a moment. The change has to wait, as one for a label does.
#[test]
fn review2_a_move_waits_for_a_folder_that_is_away() {
    let a = bridge(&[ana("p1", "Lunch", 1.0), ana("p3", "Trip", 3.0)]);
    a.store.act(Action::Move(a.own("Work")), &[a.id("Lunch")]).unwrap();
    a.settled("the first move");
    a.again();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.act(Action::Move(a.own("Work")), &[a.id("Trip")]).unwrap();
    a.server.call(json!({ "op": "remove", "path": "Folders/Work" }));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the folder to be away", |a| a.folders() == ["Blue"]);
    a.again();
    a.server.call(json!({ "op": "make", "path": "Folders/Work" }));
    a.until("the folder to be back", |a| { a.again(); a.folders().iter().any(|f| f.ends_with("Work")) });
    a.again();
    assert_eq!((a.server.ids("Folders/Work"), refusals(|| events.try_recv().ok())), (vec!["<p3@x>".to_string()], vec![]), "log: {:#?}", a.server.log());
}
/// The same where nothing else is known of the folder: no mail has been in it yet.
#[test]
fn a_move_waits_for_an_empty_folder_that_is_away() {
    let a = bridge(&[ana("p1", "Lunch", 1.0)]);
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.act(Action::Move(a.own("Work")), &[a.id("Lunch")]).unwrap();
    a.server.call(json!({ "op": "remove", "path": "Folders/Work" }));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the folder to be away", |a| a.folders() == ["Blue"]);
    a.again();
    assert!(!a.clean() && a.server.ids("INBOX") == ["<p1@x>"]);
    a.server.call(json!({ "op": "make", "path": "Folders/Work" }));
    a.until("the move", |a| { a.again(); a.clean() });
    assert_eq!((a.server.ids("Folders/Work"), a.within("Work"), refusals(|| events.try_recv().ok())), (vec!["<p1@x>".to_string()], vec!["Lunch".to_string()], vec![]));
}
/// What was in the bin before the update has a number but nothing that says under which UIDVALIDITY. With a Message-ID it still can be deleted for good and taken out.
#[test]
fn review2_the_bin_from_before_the_update() {
    let names: [&'static str; 6] = ["m1", "m2", "m3", "m4", "m5", "m6"];
    let mail: Vec<Mail> = names.iter().enumerate().map(|(i, n)| ana(n, n, 1.0 + i as f64)).collect();
    // Bridge gives each its own id.
    let named: Vec<Mail> = names.iter().enumerate().map(|(i, n)| ana(n, n, 1.0 + i as f64).extra(&format!("X-Pm-Internal-Id: {n}==\r\nContent-Type: text/plain"))).collect();
    for proton in [true, false] {
        let a = if proton { bridge(&named) } else { App::new(Fixture::start(FULL, with_folders(&mail, json!({ "Archive": { "special-use": "\\Archive" } })), "")) };
        a.until("all", |a| a.view(View::Inbox).len() == 6);
        if proton { a.store.act(Action::Label(a.own("Blue")), &[a.id("m1")]).unwrap(); a.settled("the label"); a.store.act(Action::Star, &[a.id("m1")]).unwrap(); a.settled("the star"); }
        let all: Vec<i64> = names.iter().map(|n| a.id(n)).collect();
        a.store.act(Action::Trash, &all).unwrap();
        a.settled("the bin");
        // As the older Ugot left it.
        // (Settled after each step, because the stand-in keeps two copies where Bridge has one.)
        let bin = a.folder(Role::Trash).id;
        for id in a.store.discarded(View::Trash, None, None).unwrap().0 { let uid = a.store.location(id).unwrap().unwrap().1; a.store.set_position(id, bin, Some(uid)).unwrap(); }
        a.server.log();
        a.store.act(Action::Restore, &all[5..]).unwrap();
        a.settled("the way back");
        assert_eq!(a.server.ids("INBOX"), ["<m6@x>"]);
        assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 5);
        a.settled("the end");
        let log = a.server.log();
        eprintln!("proton {proton}: {} searches by Message-ID for 5 old messages", log.iter().filter(|l| l.contains("HEADER Message-ID")).count());
        assert_eq!((a.server.ids("Trash").len(), a.subjects(View::Trash).len()), (0, 0), "proton: {proton}; {log:#?}");
        if proton { assert_eq!(a.server.ids("All Mail").len() + a.server.ids("Labels/Blue").len(), 1); }
    }
}
/// Without MOVE, and with a server that answers OK but says nothing about the copy and has made none. An older message with the same id is in the archive.
#[test]
fn review2_an_older_twin_is_not_taken_for_the_copy() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0).body("the original")], json!({ "Archive": { "special-use": "\\Archive", "messages": all(&[ana("p1", "Lunch", 24.0 * 400.0).body("an older one")]) } })), ""));
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "OK COPY completed" }));
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !a.clean() && Instant::now() < end { a.again(); }
    let left: Vec<String> = ["INBOX", "Archive"].iter().flat_map(|p| serde_json::from_value::<Vec<String>>(a.server.call(json!({ "op": "raws", "path": p }))).unwrap()).collect();
    assert!(left.iter().any(|r| r.contains("the original")), "{left:#?}; log: {:#?}", a.server.log());
}
/// Without MOVE, and the server copies but will not erase. Each try must not leave one more copy.
#[test]
fn review2_a_refused_erasure_does_not_pile_up_copies() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID EXPUNGE", "answer": "NO not now" }));
    a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
    for _ in 0..4 { a.again(); }
    assert!(a.server.ids("Archive").len() <= 1, "{} copies", a.server.ids("Archive").len());
}
/// Deleted for good here without a connection, and meanwhile taken out of the bin on the phone. If the inbox was numbered anew as well, that must not turn into erasing it there.
#[test]
fn review2_a_rescue_counts_when_the_inbox_begins_anew() {
    let mut lost = vec![];
    for proton in [true, false] {
        let mail = [ana("p1", "Lunch", 1.0), ana("p2", "Other", 2.0)];
        let a = if proton { bridge(&mail) } else { App::new(Fixture::start(FULL, with_folders(&mail, json!({ "Archive": { "special-use": "\\Archive" } })), "")) };
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.settled("the bin");
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
        a.server.call(json!({ "op": "move", "path": "Trash", "id": "<p1@x>", "to": "INBOX" }));
        for path in ["INBOX", "Trash"] { a.server.call(json!({ "op": "renumber", "path": path })); }
        a.server.log();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.engine.sync_now();
        a.until("the connection", |a| a.clean());
        for _ in 0..3 { a.again(); }
        lost.extend((a.server.ids("INBOX") != ["<p1@x>", "<p2@x>"]).then(|| format!("proton: {proton}; dirty {:?}; log: {:#?}", a.store.dirty(a.account).unwrap(), a.server.log())));
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
/// Two in the bin with one id, one of them is chosen, and the line drops right after the server has erased it. The other one is not next.
#[test]
fn review2_a_dropped_line_does_not_erase_the_twin() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": ana("p1", "Dinner", 2.0).raw() }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID EXPUNGE", "answer": "CUT AFTER" }));
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.settled("the end");
    let left: Vec<String> = serde_json::from_value(a.server.call(json!({ "op": "raws", "path": "Trash" }))).unwrap();
    assert!(left.len() == 1 && left[0].contains("Subject: Dinner"), "{left:#?}; log: {:#?}", a.server.log());
}

/// Two copies with one id: the chosen one is erased, the line drops, and the others with its id are not next.
#[test]
fn jmap_erases_only_the_chosen_copy() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("p1", "Dinner", 2.0).raw(), "to": "Trash" }));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("p1", "Lunch", 1.0).raw(), "to": "Sent" }));
    for _ in 0..2 { a.again(); }
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.subjects(View::Trash)), ("Trash", vec!["Lunch".to_string()]));
    a.server.call(json!({ "op": "jmapSet", "set": { "vanish": true } }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.until("the end", |a| a.clean());
    a.again();
    let left = a.server.call(json!({ "op": "jmap" }))["emails"].as_array().unwrap().len();
    assert_eq!((left, a.subjects(View::Trash).len()), (2, 0));
}

/// Without MOVE every move is a copy and an erasure.
fn moving(with: bool) -> App {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| with || *p != "MOVE").collect();
    let a = App::new(Fixture::start(&plugins, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Work": {} })), ""));
    a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
    a
}
/// The line drops at each step of a move. The mail arrives once, and nobody is bothered. Only if the server copied it and could not say so,
/// there is one more, and the person is told.
#[test]
fn a_dropped_line_leaves_no_second_copy() {
    let (mut wrong, mut n) = (vec![], 0);
    for with in [false, true] {
        let a = moving(with);
        let mut events = a.store.subscribe();
        for (to, action) in [("Archive", Action::Archive), ("Trash", Action::Trash), ("Junk", Action::Spam), ("Work", Action::Move(a.own("Work")))] {
            for command in if with { &["UID MOVE"][..] } else { &["UID COPY", "UID STORE .*Deleted", "UID EXPUNGE"] } {
                for answer in ["CUT", "CUT AFTER"] {
                    n += 1;
                    let id: &'static str = format!("c{n}").leak();
                    a.server.append(&ana(id, id, 1.0));
                    a.engine.sync_now();
                    a.until("the mail", |a| a.find(id).is_some());
                    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": command, "answer": answer }));
                    a.store.act(action, &[a.id(id)]).unwrap();
                    a.until("the move", |a| { a.engine.sync_now(); a.clean() });
                    let of = |path: &str| a.server.ids(path).iter().filter(|i| **i == format!("<{id}@x>")).count();
                    let (there, left, told) = (of(to), of("INBOX"), refusals(|| events.try_recv().ok()));
                    if (there, left, told.len()) != if (*command, answer) == ("UID COPY", "CUT AFTER") { (2, 0, 1) } else { (1, 0, 0) } { wrong.push(format!("{to}, {answer} {command}: {there} there, {left} left, told {told:?}")); }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// Reported as junk or thrown away, copied by the server, and the line drops. Meanwhile the person deletes it for good, or takes it back.
/// Whether a copy arrived only the server knew, so nothing is guessed, and what is left is told.
#[test]
fn a_copy_without_an_answer_is_not_left_in_silence() {
    let mut wrong = vec![];
    for (view, action, with) in [(View::Spam, Action::Spam, false), (View::Trash, Action::Trash, false), (View::Spam, Action::Spam, true), (View::Trash, Action::Trash, true)] {
        for (back, restart) in [(false, false), (false, true), (true, false)] {
            let a = moving(with);
            let mut events = a.store.subscribe();
            a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": if with { "UID MOVE" } else { "UID COPY" }, "answer": "CUT AFTER DOWN" }));
            let undo = a.store.act(action, &[a.id("Lunch")]).unwrap();
            a.until("the dropped line", |a| a.store.health(a.account).receiving.trouble.is_some());
            if back { a.store.undo(&undo).unwrap(); } else { assert_eq!(a.store.purge(&a.store.discarded(view, None, None).unwrap().0).unwrap(), 1); }
            if restart { a.engine.shutdown(); }
            a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
            let again = restart.then(|| Engine::start(a.store.clone(), a.secrets.clone(), Config::default()).unwrap());
            if !restart { a.engine.sync_now(); }
            a.until("the end", |a| a.clean());
            let there: Vec<&str> = ["INBOX", "Junk", "Trash", "Archive"].into_iter().filter(|p| !a.server.ids(p).is_empty()).collect();
            let told = refusals(|| events.try_recv().ok());
            let copy = if view == View::Spam { "Junk" } else { "Trash" };
            let want = match (with, back) { (false, false) => vec![copy], (false, true) => vec!["INBOX", copy], (true, false) => vec![], (true, true) => vec![copy] };
            if (there.clone(), told.len()) != (want.clone(), want.len().min(1)) { wrong.push(format!("{view:?}, MOVE: {with}, taken back: {back}, restart: {restart}: in {there:?}, told {told:?}")); }
            if let Some(e) = again { e.shutdown(); }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// With JMAP: thrown away, and the answer gets lost. Another app then puts it back in the inbox, or the person does. There it stays.
#[test]
fn a_move_without_an_answer_with_jmap() {
    let mut wrong = vec![];
    for back in [false, true] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "jmapSet", "set": { "lose": true } }));
        let undo = a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.until("the bin", |a| a.there("p1").0 == "Trash");
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        if back { a.store.undo(&undo).unwrap(); } else {
            assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
            a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { "Pi": true } } }));
        }
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.engine.sync_now();
        a.until("the end", |a| a.clean());
        a.again();
        let now = (a.there("p1").0, a.subjects(View::Inbox).len(), refusals(|| events.try_recv().ok()).len());
        if now != ("Inbox".into(), 1, usize::from(!back)) { wrong.push(format!("taken back: {back}: {now:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// Thrown away and deleted for good without a connection. Ugot puts it into the bin first, and before it is erased another app takes it out again.
#[test]
fn a_rescue_between_the_bin_and_the_end_counts_with_jmap() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "jmapSet", "set": { "between": ["<p1@x>", { "mailboxIds": { "Pi": true } }] } }));
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the end", |a| a.clean());
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.subjects(View::Inbox).len(), refusals(|| events.try_recv().ok()).len()), ("Inbox", 1, 1));
}
/// Another app threw it away as well. Ugot saw it in the bin, and the line drops before it is erased. Then the other app takes it out again.
#[test]
fn a_rescue_after_a_look_into_the_bin_counts_with_jmap() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let mut events = a.store.subscribe();
    let gate = |mode: &str| { a.server.call(json!({ "op": "gate", "what": "jmap", "mode": mode })); };
    let put = |b: &str| { a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { b: true } } })); };
    gate("down");
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    put("Pt");
    a.server.call(json!({ "op": "jmapSet", "set": { "loseAt": 1 } }));
    gate("ok");
    a.engine.sync_now();
    a.until("the look", |a| a.store.dirty(a.account).unwrap().iter().any(|m| m.erasing));
    // The fixture waits with this until the line is down.
    gate("down");
    std::thread::sleep(Duration::from_millis(900));
    put("Pi");
    gate("ok");
    a.engine.sync_now();
    a.until("the end", |a| a.clean());
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.subjects(View::Inbox).len(), refusals(|| events.try_recv().ok()).len()), ("Inbox", 1, 1));
}
/// The same, and all that the server tells of changes is known already. Then the mark that Ugot made before it erased has to do.
#[test]
fn the_mark_of_an_erasure_is_enough_with_jmap() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let mut events = a.store.subscribe();
    let gate = |mode: &str| { a.server.call(json!({ "op": "gate", "what": "jmap", "mode": mode })); };
    let put = |b: &str| { a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { b: true } } })); };
    a.again();
    gate("down");
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    put("Pt");
    a.server.call(json!({ "op": "jmapSet", "set": { "loseAt": 1 } }));
    gate("ok");
    a.engine.sync_now();
    a.until("the look", |a| a.store.dirty(a.account).unwrap().iter().any(|m| m.erasing));
    // The fixture waits with this until the line is down.
    gate("down");
    std::thread::sleep(Duration::from_millis(900));
    put("Pi");
    // Here a state is the number of changes so far, and there were two.
    let key = format!("jmap_state:{}", a.account);
    let state: Option<String> = a.store.setting(&key).unwrap().flatten();
    a.store.set_setting(&key, &Some((state.unwrap().parse::<usize>().unwrap() + 2).to_string())).unwrap();
    gate("ok");
    a.engine.sync_now();
    a.until("the end", |a| a.clean());
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((a.there("p1").0.as_str(), told.len()), ("Inbox", 1), "{told:?}");
}
/// The answer to a move got lost, another app moved the mail, and the person put it somewhere else and then back where Ugot had sent it.
/// That is a choice. Only marking it as read is none, and then the other app comes first.
#[test]
fn going_back_to_the_first_place_counts_with_jmap() {
    for done in [1, 2] { for (what, phone, want) in [("back", "Pt", "Work"), ("undo", "Pw", "Archive"), ("read", "Pt", "Trash")] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        a.until("the folder", |a| a.store.user_folders().unwrap().iter().any(|f| f.name == "Work"));
        let gate = |mode: &str| { a.server.call(json!({ "op": "gate", "what": "jmap", "mode": mode })); };
        let (t, work) = (a.id("Lunch"), Action::Move(a.own("Work")));
        gate("down");
        a.store.act(if what == "undo" { Action::Archive } else { work }, &[t]).unwrap();
        a.server.call(json!({ "op": "jmapSet", "set": { "loseAll": done } }));
        a.server.call(json!({ "op": "jmap" }));
        gate("ok");
        a.engine.sync_now();
        a.until("asked", |a| a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|m| m == "Email/set"));
        gate("down");
        std::thread::sleep(Duration::from_millis(500));
        a.server.call(json!({ "op": "jmapSet", "set": { "loseAll": 0 } }));
        a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { phone: true } } }));
        match what {
            "back" => { a.store.act(Action::Archive, &[t]).unwrap(); a.store.act(work, &[t]).unwrap(); }
            "undo" => { let u = a.store.act(Action::Trash, &[t]).unwrap(); a.store.undo(&u).unwrap(); }
            _ => { a.store.act(Action::MarkRead, &[t]).unwrap(); }
        }
        gate("ok");
        a.engine.sync_now();
        a.until("the end", |a| a.clean());
        a.again();
        assert_eq!(a.there("p1").0, want, "{what}, done {done}");
    } }
}
/// Another app moved it and Ugot has not found it yet when the person deletes it for good. It is not forgotten: it shows where it is, and the person is told.
/// Nor is one with its id erased.
#[test]
fn mail_without_a_place_is_not_forgotten() {
    for to in ["Work", "Trash"] {
        let a = moving(true);
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        let t = a.id("Lunch");
        a.store.set_adrift(a.messages(t)[0].id).unwrap();
        a.store.act(Action::Trash, &[t]).unwrap();
        assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
        a.server.call(json!({ "op": "move", "path": "INBOX", "id": "<p1@x>", "to": to }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.engine.sync_now();
        a.until("it is shown", |a| a.clean() && if to == "Work" { a.within("Work") == ["Lunch"] } else { a.subjects(View::Trash) == ["Lunch"] });
        let told = refusals(|| events.try_recv().ok());
        assert_eq!((a.server.ids(to).len(), told.len()), (1, 1), "{to}: {told:?}");
    }
}
/// What was on a server that the account no longer uses is deleted without a word, whether that was before the change or after it.
#[test]
fn mail_of_an_earlier_server_goes_without_a_notice() {
    let a = start(FULL, &[ana("p1", "Lunch", 1.0), ana("p2", "Dinner", 2.0)]);
    let new = start(FULL, &[ana("p3", "Other", 3.0)]);
    let mut events = a.store.subscribe();
    let delete = |s: &str| { a.store.act(Action::Trash, &[a.id(s)]).unwrap(); assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1); };
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    delete("Lunch");
    // The name of the host tells one server from another.
    let there = new.server.settings();
    block_on(a.engine.add_account(login("testpass", ServerSettings { incoming: Endpoint { host: "localhost".into(), ..there.incoming.clone() }, ..there }))).unwrap();
    a.until("the other server", |a| a.find("Other").is_some() && a.clean());
    delete("Dinner");
    a.until("the end", |a| a.clean());
    a.again();
    let told = refusals(|| events.try_recv().ok());
    assert!(told.is_empty() && a.subjects(View::Inbox) == ["Other"], "{told:?}, {:?}", a.subjects(View::Inbox));
}
/// The server does not say what it calls the copy, and just before Ugot looks for it, another app puts a letter with the same id into the bin.
/// Ugot may take that one for the copy, so deleting for good must not erase it.
#[test]
fn a_copy_found_by_its_id_is_not_certain() {
    let plugins: Vec<&str> = FULL.iter().copied().filter(|p| *p != "MOVE").collect();
    let a = App::new(Fixture::with(json!({ "plugins": plugins, "nocopyuid": true, "storage": with_folders(&[ana("p1", "Lunch", 1.0)], json!({})) })));
    let mut events = a.store.subscribe();
    a.until("the mail", |a| a.find("Lunch").is_some());
    let raw = a.server.call(json!({ "op": "raws", "path": "INBOX" }))[0].as_str().unwrap().to_string();
    a.server.call(json!({ "op": "before", "command": "UID SEARCH HEADER", "path": "Trash", "raw": format!("{raw}\r\nTWIN") }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.until("the move", |a| a.clean());
    let bin = || a.server.call(json!({ "op": "raws", "path": "Trash" })).as_array().unwrap().iter().map(|r| r.as_str().unwrap().contains("TWIN")).collect::<Vec<_>>();
    assert_eq!((a.server.ids("INBOX").len(), bin()), (0, vec![false, true]));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.until("the end", |a| a.clean());
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((bin(), told.len()), (vec![false, true], 1), "{told:?}; log: {:#?}", a.server.log());
}
/// The same, but the server had not copied it yet, and another app puts one exactly like it into the bin. That one is not the copy.
#[test]
fn a_twin_is_not_taken_for_the_copy() {
    let a = moving(false);
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID COPY", "answer": "CUT DOWN" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.until("the dropped line", |a| a.store.health(a.account).receiving.trouble.is_some());
    let raw = a.server.call(json!({ "op": "raws", "path": "INBOX" }))[0].clone();
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the end", |a| a.clean());
    let (left, told) = (["INBOX", "Trash"].iter().map(|p| a.server.ids(p).len()).sum::<usize>(), refusals(|| events.try_recv().ok()));
    assert_eq!((left, told.len()), (2, 1), "{told:?}; log: {:#?}", a.server.log());
}

// -------------------------------------------- nothing is erased that nobody chose

/// Random orders of throwing away, deleting for good, undoing, rescuing elsewhere, twins, renumbering, dropped lines, refusals and restarts,
/// with four kinds of servers. Each message has a mark of its own, or the same one if it is an exact duplicate, and those are counted.
/// What nobody has chosen must still be on the server. What was chosen is gone, or the person was told. In the end nothing waits.
/// `UGOT_SEED=7` runs one of them, `UGOT_SEEDS=3000` more than usual.
/// `UGOT_FROM=5000` starts there, so that several processes can share the work.
mod walk {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::{BTreeMap, BTreeSet};
    use ugot_mail::health::Pace;

    struct Dice(u64);
    impl Dice {
        fn next(&mut self, n: usize) -> usize { self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15); let mut z = self.0; z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9); z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB); ((z ^ (z >> 31)) % n as u64) as usize }
        fn of<'a, T>(&mut self, v: &'a [T]) -> Option<&'a T> { if v.is_empty() { None } else { Some(&v[self.next(v.len())]) } }
        fn one_in(&mut self, n: usize) -> bool { self.next(n) == 0 }
    }
    /// What the server has: the id (none for some, but Bridge always makes one), subject and date, and the mark.
    #[derive(Clone)]
    struct Sent { id: Option<usize>, subject: String, date: String, mark: String }
    /// In the text only, because a subject may repeat the mark of another.
    fn body(mark: &str) -> String { format!("This is {mark}.") }
    /// What a notice calls this folder. One about a doubtful move says where to look, so it is about a mail that is there twice, and about no other (seed 7176197).
    fn called(path: &str) -> String { match path { "Junk" => "Spam", "[Gmail]/All Mail" => "Archive", "[Gmail]/Sent Mail" => "Sent", "INBOX" => "Inbox", p => p.rsplit('/').next().unwrap() }.into() }
    fn is(raw: &str, mark: &str) -> bool { raw.ends_with(&body(mark)) || raw.contains(&format!("{}\r\n", body(mark))) }

    /// Of the copies with one mark: how many came, how often the person asked to delete one, how many of these may go, how many another app has saved, and how many in all.
    #[derive(Clone, Copy, Default, Debug)]
    struct Count { came: usize, asked: usize, may_go: usize, saved: usize, moved: usize }
    impl Count { fn must_stay(&self) -> usize { self.came - self.may_go.min(self.came.saturating_sub(self.saved)) } }

    #[derive(Default)]
    struct Tally { asked: usize, erased: usize, told: usize, /// Chosen, and nobody else has touched the letter, nor is there one like it. And how many of these are still there.
        free: usize, idle: usize, /// Chosen where only the person did anything, and what of it took two tries.
        alone: usize, twice: usize, /// Another one went, and all of it is the same.
        swapped: usize, why: BTreeMap<String, usize> }

    /// The one that the person deletes for good, where that can be known, and what became of the telling.
    struct Chosen { row: i64, mark: String, own: Option<String>, open: bool }
    /// All there are: the name that only the server knows, where it is, and what is in it.
    #[derive(serde::Deserialize)]
    struct Copies { all: Vec<(String, Vec<String>, String)>, died: BTreeMap<String, String> }
    fn is_bin(place: &str) -> bool { ["Trash", "Junk", "Spam"].contains(&place.rsplit('/').next().unwrap()) }

    /// A label is only on it, and comes off before it goes.
    fn only_binned(places: &[String]) -> bool { places.iter().any(|p| is_bin(p)) && places.iter().all(|p| is_bin(p) || p.starts_with("Labels/")) }

    pub const KINDS: [&str; 5] = ["with MOVE", "without MOVE", "Bridge", "JMAP", "Gmail"];
    /// The seeds are dealt to the first four, and the others walk the same ones as well.
    const DEALT: u64 = 4;
    fn storage(kind: usize) -> Value {
        if kind == 4 { json!({ "INBOX": {}, "": { "separator": "/", "folders": { "[Gmail]": { "flags": ["\\Noselect"], "folders": { "All Mail": { "special-use": "\\All" }, "Sent Mail": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash" }, "Spam": { "special-use": "\\Junk" } } } } } }) }
        else if kind == 2 { json!({ "INBOX": {}, "": { "separator": "/", "folders": { "Sent": { "special-use": "\\Sent" }, "Trash": { "special-use": "\\Trash" }, "Archive": { "special-use": "\\Archive" }, "Spam": { "special-use": "\\Junk" },
            "All Mail": { "special-use": "\\All" }, "Folders": { "flags": ["\\Noselect"], "folders": { "Work": {} } }, "Labels": { "flags": ["\\Noselect"], "folders": { "Blue": {} } } } } }) }
        else { with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Work": {} })) }
    }
    fn server(kind: usize) -> Fixture {
        if kind == 3 { return Fixture::jmap(&[]); }
        let plugins: Vec<&str> = FULL.iter().copied().filter(|p| kind != 1 || *p != "MOVE").chain(["X-GM-EXT-1", "categories", "labels"].into_iter().filter(|_| kind == 4)).collect();
        Fixture::with(json!({ "plugins": plugins, "storage": storage(kind), "bridge": kind == 2, "gmail": kind == 4 }))
    }

    /// Two alike in the bin, the row knows the second by its id only. Online all the time, another app saves the first to `to`, then the letter is deleted for good.
    fn twins(kind: usize, to: &str, make: bool) -> (Vec<Vec<String>>, Vec<String>) {
        let a = App::new(server(kind));
        let raw = |n: usize| format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: Lunch\r\nMessage-ID: <w1@x>\r\nDate: {}\r\n{}Content-Type: text/plain\r\n\r\nSee you there\r\n", date(1.0), if kind == 2 { format!("X-Pm-Internal-Id: own{n}==\r\n") } else { String::new() });
        let (one, two, when) = (raw(1), raw(2), date(1.0));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": one, "date": when }));
        a.again();
        let t = a.id("Lunch");
        let id = a.messages(t)[0].id;
        if kind == 1 {
            // Without MOVE a lost answer leaves the original as well, so here another app threw it away.
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<w1@x>", "to": "Trash" })), true);
            a.again();
        } else {
            a.server.call(json!({ "op": "refuse", "command": "UID MOVE", "answer": "CUT AFTER DOWN" }));
            a.store.act(Action::Trash, &[t]).unwrap();
            a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) == 1);
        }
        a.server.call(json!({ "op": "append", "path": "Trash", "raw": two, "date": when }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("it to be found", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        let mut events = a.store.subscribe();
        if make { a.server.call(json!({ "op": "make", "path": to })); }
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<w1@x>", "to": to })), true);
        assert_eq!(a.store.purge(&[id]).unwrap(), 1);
        a.until("the end", |a| a.clean());
        a.again();
        let c: Copies = serde_json::from_value(a.server.call(json!({ "op": "copies" }))).unwrap();
        (c.all.into_iter().map(|x| x.1).filter(|x| !x.is_empty()).collect(), refusals(|| events.try_recv().ok()))
    }
    /// Two alike in the bin, and another app saves the one that Ugot does not go by. Wherever that is, both stay, and the person is told: in a folder that Ugot knows, in
    /// one that was made just now, and with Bridge also if it is only under a label.
    #[test]
    fn of_two_alike_none_goes_when_one_was_saved_anywhere() {
        for (kind, to, make) in [(0, "Work", false), (2, "Folders/Work", false), (0, "Keep", true), (1, "Keep", true), (2, "Folders/Keep", true), (0, "Trash/Keep", true), (2, "Labels/Blue", false), (2, "Labels/Keep", true)] {
            let r = twins(kind, to, make);
            assert!(r.0.len() == 2 && !r.1.is_empty(), "{} to {to}: {r:?}", KINDS[kind]);
        }
    }
    /// Deleted for good while another app has saved it to a folder that cannot be opened for a while.
    #[test]
    fn saved_where_nobody_can_look_is_told() {
        for offline in [true, false] {
            let a = App::new(server(0));
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("p1", "Lunch", 1.0).raw() }));
            a.again();
            let t = a.id("Lunch");
            let id = a.messages(t)[0].id;
            a.store.act(Action::Trash, &[t]).unwrap();
            a.settled("the bin");
            a.again();
            let mut events = a.store.subscribe();
            if offline { a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" })); }
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": "Work" })), true);
            a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE|STATUS) \"?Work", "answer": "NO [UNAVAILABLE] Not now" }));
            a.store.purge(&[id]).unwrap();
            a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
            a.until("the end", |a| { a.engine.sync_now(); a.clean() });
            a.server.call(json!({ "op": "refuse" }));
            a.again(); a.again();
            let told = refusals(|| events.try_recv().ok());
            assert!(!told.is_empty(), "stays, and nobody was told; offline {offline}");
        }
    }
    /// To oneself, thrown away with another app. Then deleted for good in Ugot, as often as it takes.
    #[test]
    fn to_oneself_and_thrown_away_with_another_app_it_can_be_deleted_for_good() {
        let a = App::new(server(0));
        let raw = ana("p1", "Lunch", 1.0).raw();
        for p in ["Sent", "INBOX"] { a.server.call(json!({ "op": "append", "path": p, "raw": raw, "date": date(1.0) })); a.again(); }
        a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Trash" }));
        a.again();
        for _ in 0..4 {
            let bin = a.store.discarded(View::Trash, None, None).unwrap().0;
            if bin.is_empty() { let all = everywhere(&a); let Some(m) = all.first() else { break }; a.store.act(Action::Trash, &[m.thread_id]).unwrap(); a.settled("the bin"); a.again(); }
            a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
            a.until("the end", |a| { a.engine.sync_now(); a.clean() });
            a.again();
        }
        assert_eq!((a.server.ids("Trash").len(), a.server.ids("Sent").len()), (0, 0));
    }
    /// Thrown away with another app, then the bin is emptied in Ugot. What that asks of the server.
    #[test]
    #[ignore = "measures only"]
    fn what_emptying_the_bin_costs() {
        let n = number("UGOT_MAILS").unwrap_or(30) as usize; let (boxes, each) = (number("UGOT_BOXES").unwrap_or(10) as usize, number("UGOT_EACH").unwrap_or(60) as usize);
        let m = |who: String| json!({ "raw": format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {who}\r\nMessage-ID: <{who}@x>\r\nDate: {}\r\nContent-Type: text/plain\r\n\r\n{who}", date(1.0)), "flags": ["\\Seen"] });
        let mut s = with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" } }));
        s["INBOX"]["messages"] = json!((0..n).map(|i| m(format!("in{i}"))).collect::<Vec<_>>());
        for b in 0..boxes { s[""]["folders"][format!("F{b}")] = json!({ "messages": (0..each).map(|i| m(format!("f{b}n{i}"))).collect::<Vec<_>>() }); }
        // One big folder, with old mail that Ugot does not load.
        let big = number("UGOT_BIG").unwrap_or(0) as usize;
        if big > 0 { s[""]["folders"]["Big"] = json!({ "messages": (0..big).map(|i| { let mut m = m(format!("big{i}")); m["internaldate"] = json!(date(24.0 * 900.0)); m }).collect::<Vec<_>>() }); }
        let boxes = boxes + usize::from(big > 0);
        let a = App::new(Fixture::start(FULL, s, ""));
        let long = |what: &str, f: &dyn Fn(&App) -> bool| { let end = Instant::now() + Duration::from_secs(300); while !f(&a) { assert!(Instant::now() < end, "{what}"); std::thread::sleep(Duration::from_millis(50)); } };
        long("the inbox", &|a| a.server.call(json!({ "op": "list", "path": "INBOX" })).as_array().unwrap().len() == n && a.store.user_folders().unwrap().len() == boxes);
        long("all", &|a| { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(300)); everywhere(a).len() >= n });
        a.server.call(json!({ "op": "moveUid", "path": "INBOX", "uid": "1:*", "to": "Trash" }));
        long("the bin", &|a| { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(100)); a.store.discarded(View::Trash, None, None).unwrap().0.len() == n });
        a.engine.check(a.account);
        long("a look", &|a| a.engine.checks()[&a.account].over());
        a.server.log();
        let begin = Instant::now();
        a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
        // New mail comes in the middle of it.
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("new", "Just now", 0.0).raw() }));
        let mut new = None;
        while !a.clean() || new.is_none() { if new.is_none() && a.find("Just now").is_some() { new = Some((begin.elapsed(), a.store.dirty(a.account).unwrap().len())); } assert!(begin.elapsed() < Duration::from_secs(600)); std::thread::sleep(Duration::from_millis(10)); }
        let (t, log) = (begin.elapsed(), a.server.log());
        let c = |w: &str| log.iter().filter(|l| l.contains(w)).count();
        eprintln!("mails {n} boxes {boxes} each {each}: {t:?}, new mail after {new:?} left to do, {} commands, SELECT {}, SEARCH HEADER {}, SEARCH ALL {}, FETCH ENVELOPE {}, left {}", log.len(), c("SELECT")+c("EXAMINE"), c("SEARCH HEADER"), c("SEARCH ALL"), c("(UID ENVELOPE)"), a.server.ids("Trash").len());
    }
    /// Another app has deleted it from the server. Ugot is asked for new mail all the time.
    #[test]
    fn what_another_app_deleted_is_given_up_while_ugot_is_asked_again_and_again() {
        let a = App::new(server(0));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("p1", "Lunch", 1.0).raw() }));
        a.again();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<p1@x>" }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        let begin = Instant::now();
        while !a.clean() && begin.elapsed() < Duration::from_secs(40) { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(50)); }
        assert!(a.clean());
    }
    /// The person archives it, another app has filed it in a folder that cannot be opened for a while.
    #[test]
    fn filed_where_nobody_can_look_the_archiving_waits() {
        let a = App::new(server(0));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": ana("p1", "Lunch", 1.0).raw() }));
        a.again();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
        a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Work" }));
        a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE|STATUS) \"?Work", "answer": "NO [UNAVAILABLE] Not now" }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        let begin = Instant::now();
        // Longer than Ugot looks for one that is nowhere.
        while !a.clean() && begin.elapsed() < Duration::from_secs(14) { a.engine.sync_now(); std::thread::sleep(Duration::from_millis(100)); }
        let mid = everywhere(&a).len();
        a.server.call(json!({ "op": "refuse" }));
        a.again(); a.again();
        a.settled("the archive");
        assert_eq!((mid, a.server.ids("Archive").len(), a.server.ids("Work").len(), refusals(|| events.try_recv().ok()).len()), (1, 1, 0, 0));
    }
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    /// `n` is the copy, as Bridge names it, and `end` makes the text another one.
    fn letter(id: &str, n: usize, kind: usize, end: &str) -> String { static AT: std::sync::OnceLock<String> = std::sync::OnceLock::new(); let at = AT.get_or_init(|| date(1.0)); format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {id}\r\nMessage-ID: <{id}@x>\r\nDate: {at}\r\n{}Content-Type: text/plain\r\n\r\nSee you there{end}\r\n", if kind == 2 { format!("X-Pm-Internal-Id: own{id}{n}==\r\n") } else { String::new() }) }
    /// The phone throws these away. Each is in the bin as often as there are ends.
    fn binned(a: &App, kind: usize, ids: &[&str], ends: &[&str]) {
        for id in ids { a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter(id, 0, kind, ends[0]), "date": date(1.0) })); }
        a.again();
        for id in ids {
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": format!("<{id}@x>"), "to": "Trash" })), true);
            for (n, e) in ends.iter().enumerate().skip(1) { a.server.call(json!({ "op": "append", "path": "Trash", "raw": letter(id, n, kind, e), "date": date(1.0) })); }
        }
        a.until("the bin", |a| { a.engine.sync_now(); std::thread::sleep(ms(100)); let there = a.view(View::Trash); ids.iter().all(|id| there.iter().any(|t| t.subject == *id)) });
        a.again();
    }
    fn empty(a: &App) -> usize { let ids = a.store.discarded(View::Trash, None, None).unwrap().0; a.store.purge(&ids).unwrap() }
    /// The same until nothing waits, and what the person was told.
    fn emptied(a: &App) -> (usize, Vec<String>) {
        let mut events = a.store.subscribe();
        let n = empty(a);
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        a.again();
        (n, refusals(|| events.try_recv().ok()))
    }
    /// Bridge that is only just filling its cache leaves a folder out of its list, or one line cannot be read. Another app has saved the letter there, and what is in the
    /// bin is the other copy, so both stay. A folder that is really gone holds nothing up.
    #[test]
    fn a_folder_that_the_list_leaves_out_is_asked_as_well() {
        for (broken, before) in [(false, false), (false, true), (true, false)] {
            let a = App::new(server(0));
            binned(&a, 0, &["w1"], &["", ""]);
            if before { a.server.call(json!({ "op": "unlist", "path": "Work" })); a.again(); }
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<w1@x>", "to": "Work" })), true);
            a.server.call(json!({ "op": "unlist", "path": "Work", "broken": broken }));
            let mut events = a.store.subscribe();
            empty(&a);
            a.until("the end", |a| a.clean());
            assert_eq!((a.server.ids("Trash").len(), a.server.ids("Work").len(), refusals(|| events.try_recv().ok()).len()), (1, 1, 1), "broken {broken}, before {before}");
        }
        let a = App::new(server(0));
        binned(&a, 0, &["w1", "w2"], &[""]);
        a.server.call(json!({ "op": "unlist", "path": "Work" }));
        a.server.call(json!({ "op": "close", "path": "Work" }));
        let (_, told) = emptied(&a);
        assert!(a.server.ids("Trash").len() == 2 && told.iter().all(|t| t.contains("the folder “Work” could not be read")) && !told.is_empty(), "{told:?}");
        a.server.call(json!({ "op": "close" }));
        a.server.call(json!({ "op": "unlist" }));
        a.server.call(json!({ "op": "remove", "path": "Work" }));
        assert_eq!((emptied(&a), a.server.ids("Trash").len()), ((2, vec![]), 0));
    }
    /// While one folder does not open, nothing is erased that was only found by its id, and the person hears which folder it is.
    #[test]
    fn the_folder_that_does_not_open_is_named() {
        let a = App::new(server(0));
        a.server.call(json!({ "op": "make", "path": "Templates" }));
        a.server.call(json!({ "op": "close", "path": "Templates" }));
        binned(&a, 0, &["w1"], &[""]);
        for _ in 0..2 { assert_eq!((emptied(&a), a.server.ids("Trash").len()), ((1, vec!["The mail server did not accept a change to 1 message: the folder “Templates” could not be read".into()]), 1)); }
        a.server.call(json!({ "op": "close" }));
        assert_eq!((emptied(&a), a.server.ids("Trash").len()), ((1, vec![]), 0));
    }
    /// B is in the bin more than once, and not quite the same or too often, so it stays. While Ugot looks for A in all folders, another app saves the other B. That the
    /// last one is alone then does not make it certain: nobody has looked for B.
    #[test]
    fn what_becomes_certain_while_others_are_looked_for_stays() {
        for ends in [&["", " "][..], &["", "", "", "", "", ""][..]] {
            let a = App::new(server(0));
            binned(&a, 0, &["b1"], ends);
            binned(&a, 0, &["a1"], &[""]);
            a.server.call(json!({ "op": "pause", "command": "LIST", "ms": 1500 }));
            let mut events = a.store.subscribe();
            assert_eq!(empty(&a), 2);
            std::thread::sleep(ms(700));
            for _ in 1..ends.len() { a.server.call(json!({ "op": "shift", "path": "Trash", "has": if ends[1] == " " { "See you there \r\n" } else { "<b1@x>" }, "to": "Work" })); }
            a.until("the end", |a| a.clean());
            assert_eq!((a.server.ids("Trash"), a.server.ids("Work").len()), (vec!["<b1@x>".to_string()], ends.len() - 1));
            assert_eq!(refusals(|| events.try_recv().ok()).len(), 1);
        }
    }
    /// Proton keeps what has a label, and the list leaves that label out just when the letter is deleted for good. It is asked for by name and comes off. When it cannot
    /// be asked the letter stays in the bin, and the person is told (seed 910150).
    #[test]
    fn a_label_that_the_list_leaves_out_comes_off_as_well() {
        for (phone, before, shut) in [(false, false, false), (false, true, false), (true, false, false), (true, true, false), (false, true, true), (true, false, true)] {
            let a = App::new(server(2));
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w1", 0, 2, ""), "date": date(1.0) }));
            a.again();
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "ownw10==", "to": "Labels/Blue", "copy": true })), true);
            a.again(); a.again();
            if phone { a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "ownw10==", "to": "Trash" })); } else { a.store.act(Action::Trash, &[a.view(View::Inbox)[0].id]).unwrap(); a.settled("the bin"); }
            a.until("the bin", |a| { a.engine.sync_now(); std::thread::sleep(ms(100)); a.store.discarded(View::Trash, None, None).unwrap().0.len() == 1 });
            a.server.call(json!({ "op": "unlist", "path": "Labels/Blue" }));
            if before { a.again(); }
            if shut { a.server.call(json!({ "op": "close", "path": "Labels/Blue" })); }
            let (n, told) = emptied(&a);
            let there = (a.server.ids("Trash").len(), if shut { 1 } else { a.server.ids("Labels/Blue").len() });
            assert_eq!((n, there, told.len()), (1, if shut { (1, 1) } else { (0, 0) }, usize::from(shut)), "phone {phone}, before {before}, shut {shut}: {told:?}");
            if shut { assert!(told[0].contains("Blue"), "{told:?}"); }
        }
    }
    /// Whenever one folder is opened the server hangs up, while something waits that has to be looked for in all of them. New mail comes in all the same, and in the end
    /// the person is told which folder it was, or it is counted, so that it ends.
    #[test]
    fn a_folder_that_costs_the_line_holds_up_neither_new_mail_nor_the_bin() {
        for purge in [true, false] {
            let a = App::new(server(0));
            binned(&a, 0, &["w1"], &[""]);
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w2", 0, 0, "") }));
            a.again();
            let mut events = a.store.subscribe();
            a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE) \"?Work", "answer": "CUT ALWAYS" }));
            if purge { empty(&a); } else {
                a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
                a.store.act(Action::Archive, &[a.id("w2")]).unwrap();
                a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<w2@x>" }));
                a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
            }
            let begin = Instant::now();
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("n1", 0, 0, "") }));
            while a.find("n1").is_none() { assert!(begin.elapsed() < Duration::from_secs(10), "purge {purge}: new mail does not come in"); a.engine.sync_now(); std::thread::sleep(ms(50)); }
            if !purge {
                // How it ends shows the test below. Here a dropped line has to count as in vain.
                let tried = |a: &App| a.store.setting::<BTreeMap<i64, (u32, i64)>>(&format!("looked_for:{}", a.account)).unwrap().unwrap_or_default();
                while tried(&a).values().all(|x| x.0 < 2) { assert!(begin.elapsed() < Duration::from_secs(40), "it is never counted"); a.engine.sync_now(); std::thread::sleep(ms(50)); }
                continue;
            }
            while !a.clean() { assert!(begin.elapsed() < Duration::from_secs(40), "it waits for ever"); a.engine.sync_now(); std::thread::sleep(ms(50)); }
            assert_eq!(refusals(|| events.try_recv().ok()), ["The mail server did not accept a change to 1 message: the folder “Work” could not be read"], "purge {purge}");
            assert_eq!(a.server.ids("Trash").len(), 1);
        }
    }
    /// An account that waits less, and says how much less.
    fn quick(grace: u64, server: Fixture) -> App {
        let (store, secrets, set) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), server.settings());
        let engine = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace: Pace { poll: ms(300), retry: ms(40), longest: ms(150), grace: ms(grace), ..Pace::default() }, ..server.services() }).unwrap();
        let account = block_on(engine.add_account(login("testpass", set))).unwrap().id;
        let a = App { engine, store, secrets, account, server: server.into() };
        a.until("the first sync", |a| a.status() == AccountStatus::Ok);
        a
    }
    /// Lines that were made so far.
    fn lines(a: &App) -> u64 { a.server.call(json!({ "op": "gates" }))["imap"]["tries"].as_u64().unwrap() }
    fn asking(a: &App, secs: u64, f: impl Fn(&App) -> bool) -> bool { let end = Instant::now() + Duration::from_secs(secs); while !f(a) && Instant::now() < end { a.engine.sync_now(); std::thread::sleep(ms(50)); } f(a) }
    const SHUT: &str = "The folder Work could not be read";

    /// Whatever it is that costs the line each time while a letter is deleted for good: new mail comes in, also in the other folders. If it is a folder, the letter stays and
    /// the person is told which one it was.
    #[test]
    fn what_costs_the_line_while_erasing_holds_up_no_mail() {
        for (kind, command, name) in [(2, "(SELECT|EXAMINE) \"?Labels/Blue", "Blue”"), (0, "(SELECT|EXAMINE) \"?Trash", "“Trash”"), (0, "UID EXPUNGE", "")] { for phone in [false, true] {
            let (a, what) = (App::new(server(kind)), format!("{command}, phone {phone}"));
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w1", 0, kind, ""), "date": date(1.0) }));
            a.again();
            if kind == 2 { a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "ownw10==", "to": "Labels/Blue", "copy": true })); a.again(); a.again(); }
            if phone { a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<w1@x>", "to": "Trash" })); } else { a.store.act(Action::Trash, &[a.view(View::Inbox)[0].id]).unwrap(); a.settled("the bin"); }
            a.until("the bin", |a| { a.engine.sync_now(); std::thread::sleep(ms(100)); a.store.discarded(View::Trash, None, None).unwrap().0.len() == 1 });
            let mut events = a.store.subscribe();
            a.server.call(json!({ "op": "refuse", "command": command, "answer": "CUT ALWAYS" }));
            empty(&a);
            let work = if kind == 2 { "Folders/Work" } else { "Work" };
            for (id, path) in [("n1", "INBOX"), ("n2", work)] { a.server.call(json!({ "op": "append", "path": path, "raw": letter(id, 0, kind, "") })); }
            assert!(asking(&a, 10, |a| a.find("n1").is_some()), "{what}: new mail does not come in, {:?}", a.status());
            assert!(asking(&a, 20, |a| a.within("Work").len() == 1), "{what}: nor does that in a folder, {:?}", a.status());
            if name.is_empty() { assert!(!a.clean(), "{what}"); a.server.call(json!({ "op": "refuse" })); }
            assert!(asking(&a, 20, App::clean), "{what}: it waits for ever");
            let told = refusals(|| events.try_recv().ok());
            assert!(told.len() == usize::from(!name.is_empty()) && told.iter().all(|t| t.contains(name)), "{what}: {told:?}");
            assert_eq!(a.server.ids("Trash").len(), told.len(), "{what}");
        } }
    }
    /// The line drops again and again while a healthy folder is read, or looked through, or on opening it. That is no fault of the folder: when the line is good again all
    /// of it comes in, without waiting, and with nobody asking twice.
    #[test]
    fn a_bad_line_shuts_no_healthy_folder_out() {
        for command in ["UID ", "(SELECT|EXAMINE) \"?Work", "STATUS \"?Work"] { for again in [false, true] {
            let mut a = App::new(server(0));
            a.server.call(json!({ "op": "append", "path": "Work", "raw": letter("o1", 0, 0, "") }));
            a.until("the first", |a| { a.engine.sync_now(); std::thread::sleep(ms(50)); a.within("Work").len() == 1 });
            a.server.call(json!({ "op": "append", "path": "Work", "raw": letter("o2", 0, 0, "") }));
            let opening = command != "UID ";
            a.server.call(if opening { json!({ "op": "refuse", "command": command, "answer": "CUT ALWAYS" }) } else { json!({ "op": "refuse", "path": "Work", "command": command, "answer": "CUT ALWAYS" }) });
            let before = lines(&a);
            assert!(asking(&a, 15, |a| lines(a) > before + 5 || opening && a.store.account(a.account).unwrap().unwrap().error.as_deref() == Some(SHUT)), "{command}");
            // While it is left alone, that is said where the account is shown.
            if opening { assert_eq!((a.status(), a.store.account(a.account).unwrap().unwrap().error.as_deref()), (AccountStatus::Ok, Some(SHUT)), "{command}"); }
            a.server.call(json!({ "op": "refuse" }));
            a.server.call(json!({ "op": "append", "path": "Work", "raw": letter("o3", 0, 0, "") }));
            if again { a.engine.shutdown(); a.engine = start(&a.store, &a.secrets, &a.server); } else { a.engine.check(a.account); }
            let end = Instant::now() + Duration::from_secs(8);
            while a.within("Work").len() < 3 { assert!(Instant::now() < end, "{command}, again {again}: {:?}", a.within("Work")); std::thread::sleep(ms(20)); }
            a.until("no word of it", |a| a.store.account(a.account).unwrap().unwrap().error.is_none());
        } }
    }
    /// What is held against a folder, and against what is sent: how often the line dropped.
    fn held(a: &App) -> (Value, u32) { (a.store.setting(&format!("dropped:{}", a.account)).unwrap().unwrap_or(json!({})), a.store.setting(&format!("held:{}", a.account)).unwrap().unwrap_or(0)) }
    const PLAIN: [&str; 2] = ["(SELECT|EXAMINE|STATUS) \"?Work", "UID (MOVE|STORE)"];
    /// Something waits to be sent, and something to be read in a folder.
    fn waiting(command: &str) -> App {
        let a = quick(250, server(0));
        for (id, path) in [("w1", "INBOX"), ("o1", "Work")] { a.server.call(json!({ "op": "append", "path": path, "raw": letter(id, 0, 0, "") })); }
        a.until("the first", |a| { a.engine.sync_now(); std::thread::sleep(ms(50)); a.find("w1").is_some() && a.within("Work").len() == 1 });
        a.settled("the first");
        if command == PLAIN[1] { a.store.act(Action::Archive, &[a.id("w1")]).unwrap(); } else { a.server.call(json!({ "op": "append", "path": "Work", "raw": letter("o2", 0, 0, "") })); }
        a
    }
    /// A phone closes the app while the server is still to answer, again and again. Neither the folder nor the change is to blame.
    #[test]
    fn an_app_that_is_closed_holds_it_against_nothing() {
        for command in PLAIN {
            let mut a = waiting("");
            a.engine.shutdown();
            if command == PLAIN[1] { a.store.act(Action::Archive, &[a.id("w1")]).unwrap(); }
            a.server.call(json!({ "op": "refuse", "command": command, "answer": "SILENT" }));
            for n in 0..5 {
                a.server.log();
                a.engine = start(&a.store, &a.secrets, &a.server);
                let asked = |l: &String| if command == PLAIN[0] { l.contains("Work") } else { l.contains("UID MOVE") || l.contains("UID STORE") };
                a.until("the question", |a| a.server.log().iter().any(asked));
                std::thread::sleep(ms(100));
                a.engine.shutdown();
                assert_eq!(held(&a), (json!({}), 0), "{command}, {n}");
            }
        }
    }
    /// A phone lets the app stand still while another one is open, and the line is gone when it goes on. The server stops and wakes this whole process for that, so the test
    /// has one of its own.
    #[test]
    #[cfg(unix)]
    fn an_app_that_stood_still_holds_it_against_nothing() {
        let r = Command::new(std::env::current_exe().unwrap()).args(["--exact", "walk::stands_still", "--ignored", "--nocapture"]).output().unwrap();
        let said = String::from_utf8_lossy(&r.stdout).to_string() + &String::from_utf8_lossy(&r.stderr);
        assert!(r.status.success() && said.contains("1 passed"), "{said}");
    }
    #[test]
    #[cfg(unix)]
    #[ignore = "stops its own process, run by the one above"]
    fn stands_still() {
        for command in PLAIN {
            let a = waiting("");
            let before = lines(&a);
            a.server.call(json!({ "op": "refuse", "command": command, "answer": "ASIDE" }));
            if command == PLAIN[1] { a.store.act(Action::Archive, &[a.id("w1")]).unwrap(); } else { a.engine.sync_now(); }
            let end = Instant::now() + Duration::from_secs(60);
            while lines(&a) < before + 5 { assert!(Instant::now() < end, "{command}: {} lines", lines(&a) - before); assert_eq!(held(&a), (json!({}), 0), "{command}"); std::thread::sleep(ms(20)); }
            a.server.call(json!({ "op": "refuse" }));
            a.until("the end", App::clean);
            assert_eq!(held(&a), (json!({}), 0), "{command}");
        }
    }
    /// The same for a big folder that is read for the first time over lines that all drop after a while. Nobody is needed who asks for it again.
    #[test]
    fn a_big_folder_fills_over_short_lines() {
        let a = quick(250, server(0));
        a.server.call(json!({ "op": "refuse", "path": "Work", "command": "UID FETCH .*BODYSTRUCTURE", "answer": "CUT AFTER ALWAYS" }));
        let before = lines(&a);
        for n in 0..200 { a.server.call(json!({ "op": "append", "path": "Work", "raw": letter(&format!("m{n}"), 0, 0, "") })); }
        assert!(asking(&a, 10, |a| lines(a) > before), "it is not read");
        a.until("more lines to drop", |a| lines(a) > before + 5);
        a.server.call(json!({ "op": "refuse" }));
        a.until("all of it", |a| a.store.search("See you there", None, 1000).unwrap().len() == 200);
    }
    /// The same while a folder is asked for a letter that is deleted for good. The inbox and Sent are read all the time, and are never counted out.
    #[test]
    fn a_bad_line_in_the_inbox_keeps_nothing_from_being_deleted() {
        for place in ["INBOX", "Sent"] { for command in ["UID SEARCH HEADER", "(SELECT|EXAMINE)"] {
            let a = App::new(server(0));
            binned(&a, 0, &["w1"], &[""]);
            a.server.call(json!({ "op": "append", "path": place, "raw": letter("k1", 0, 0, "") }));
            a.again();
            let mut events = a.store.subscribe();
            let before = lines(&a);
            a.server.call(if command.starts_with('U') { json!({ "op": "refuse", "path": place, "command": command, "answer": "CUT ALWAYS" }) } else { json!({ "op": "refuse", "command": format!("{command} \"?{place}"), "answer": "CUT ALWAYS" }) });
            empty(&a);
            assert!(asking(&a, 15, |a| lines(a) > before + 4), "{place}, {command}");
            a.server.call(json!({ "op": "refuse" }));
            assert!(asking(&a, 15, App::clean), "{place}, {command}");
            assert_eq!((a.server.ids("Trash").len(), refusals(|| events.try_recv().ok())), (0, vec![]), "{place}, {command}");
        } }
    }
    /// Archived here, and filed by another app in a folder that costs the line each time. In the end it is no longer waited for. Then that folder is tried only now and then, and the
    /// letter does not count as deleted: once the folder opens, it is shown there.
    #[test]
    fn a_folder_that_costs_the_line_is_left_in_peace() {
        let a = quick(50, server(0));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w1", 0, 0, "") }));
        a.until("the letter", |a| a.find("w1").is_some());
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.store.act(Action::Archive, &[a.id("w1")]).unwrap();
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<w1@x>", "to": "Work" })), true);
        a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE) \"?Work", "answer": "CUT ALWAYS" }));
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        let end = Instant::now() + Duration::from_secs(40);
        while !a.clean() { assert!(Instant::now() < end, "it waits for ever"); std::thread::sleep(ms(50)); }
        assert_eq!(refusals(|| events.try_recv().ok()), ["The mail server did not accept a change to 1 message: the folder “Work” could not be read"]);
        // By now it rests for 16 times as long as at first, which is 4.8 seconds here.
        let (before, begin, mut bad) = (lines(&a), Instant::now(), 0);
        while begin.elapsed() < Duration::from_secs(10) { bad += usize::from(a.status() != AccountStatus::Ok); std::thread::sleep(ms(50)); }
        let more = lines(&a) - before;
        assert!(more <= 5 && bad < 40, "{more} new lines in 10 seconds, trouble {bad} times of 200");
        a.server.call(json!({ "op": "refuse" }));
        a.until("the letter again", |a| a.within("Work").len() == 1);
    }
    /// A letter is in a folder that the server does not open any more, or that costs the line each time, and something is done with it here. That does not wait for ever: it
    /// is taken back, and the person is told which folder it was. New mail comes in meanwhile.
    #[test]
    fn a_change_to_what_is_in_a_folder_that_never_opens_does_not_wait_for_ever() {
        for (cut, purge) in [(false, false), (true, false), (false, true), (true, true)] {
            let f = Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Work": {} })), "");
            let (store, secrets, set) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), f.settings());
            let engine = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace: Pace { poll: ms(300), retry: ms(40), longest: ms(150), grace: ms(50), ..Pace::default() }, ..f.services() }).unwrap();
            let account = block_on(engine.add_account(login("testpass", set))).unwrap().id;
            let a = App { engine, store, secrets, account, server: f.into() };
            a.server.call(json!({ "op": "append", "path": "Work", "raw": letter("w1", 0, 0, "") }));
            a.until("the letter", |a| { a.engine.sync_now(); std::thread::sleep(ms(50)); a.within("Work").len() == 1 });
            let mut events = a.store.subscribe();
            if cut { a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE) \"?Work", "answer": "CUT ALWAYS" })); } else { a.server.call(json!({ "op": "close", "path": "Work" })); }
            let id = a.found("w1").id;
            a.store.act(if purge { Action::Trash } else { Action::Archive }, &[id]).unwrap();
            if purge { empty(&a); }
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("n1", 0, 0, "") }));
            let begin = Instant::now();
            while a.find("n1").is_none() { assert!(begin.elapsed() < Duration::from_secs(5), "cut {cut}, purge {purge}: new mail does not come in"); std::thread::sleep(ms(20)); }
            while !a.clean() { assert!(begin.elapsed() < Duration::from_secs(20), "cut {cut}, purge {purge}: it waits for ever"); std::thread::sleep(ms(50)); }
            let told = refusals(|| events.try_recv().ok());
            assert!(told.len() == 1 && (purge && !cut || told[0].contains("“Work”")), "cut {cut}, purge {purge}: {told:?}");
            assert_eq!(a.server.ids("Work").len(), 1);
        }
    }
    /// Archived here while offline, and gone from the server. One folder never opens, so they may be there. New mail comes in all the same, they are not looked for all
    /// the time, and in the end the person is told, once, also if Ugot was started again in between. They are not forgotten.
    #[test]
    fn a_folder_that_never_opens_holds_up_neither_new_mail_nor_changes_for_ever() {
        let n = 20;
        let mut s = with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" }, "Shut": {} }));
        for b in 0..39 { s[""]["folders"][format!("F{b}")] = json!({ "messages": [] }); }
        let f = Fixture::start(FULL, s, "");
        let (store, secrets, set) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()), f.settings());
        let go = |store: &Store, secrets: &Arc<MemorySecrets>, f: &Fixture| Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace: Pace { poll: ms(300), retry: ms(40), longest: ms(150), grace: ms(150), ..Pace::default() }, ..f.services() }).unwrap();
        let engine = go(&store, &secrets, &f);
        let account = block_on(engine.add_account(login("testpass", set))).unwrap().id;
        let mut a = App { engine, store, secrets, account, server: f.into() };
        for i in 0..n { a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter(&format!("m{i}"), 0, 0, "") })); }
        a.until("all", |a| { a.engine.sync_now(); std::thread::sleep(ms(100)); a.view(View::Inbox).len() == n });
        a.server.call(json!({ "op": "close", "path": "Shut" }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        let mut events = a.store.subscribe();
        let all: Vec<i64> = (0..n).map(|i| a.id(&format!("m{i}"))).collect();
        a.store.act(Action::Archive, &all).unwrap();
        for i in 0..n { a.server.call(json!({ "op": "delete", "path": "INBOX", "id": format!("<m{i}@x>") })); }
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        let begin = Instant::now();
        // How often in vain, and since when.
        let tried = |a: &App| a.store.setting::<BTreeMap<i64, (u32, i64)>>(&format!("looked_for:{}", a.account)).unwrap().unwrap_or_default();
        a.until("the first look", |a| tried(a).len() == n);
        let was = tried(&a);
        a.engine.shutdown();
        a.engine = go(&a.store, &a.secrets, &a.server);
        a.server.log();
        for round in 0..3 {
            let (name, begin) = (format!("new{round}"), Instant::now());
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter(&name, 0, 0, "") }));
            while a.find(&name).is_none() { assert!(begin.elapsed() < Duration::from_secs(5), "{name} does not come in"); std::thread::sleep(ms(20)); }
        }
        while !a.clean() {
            assert!(begin.elapsed() < Duration::from_secs(40), "it waits for ever");
            for (id, (_, since)) in tried(&a) { assert_eq!(since, was[&id].1, "it began anew"); }
            std::thread::sleep(ms(50));
        }
        let (took, asked) = (begin.elapsed(), a.server.log().iter().filter(|l| l.ends_with("SELECT \"F7\"")).count());
        assert!(took > ms(8000), "given up after {took:?}");
        eprintln!("given up after {took:?}, one folder opened {asked} times");
        assert_eq!(refusals(|| events.try_recv().ok()), ["The mail server did not accept a change to 20 messages: the folder “Shut” could not be read"]);
        for i in 0..n { assert!(a.store.find_message(a.account, &format!("<m{i}@x>")).unwrap().is_some()); }
    }
    /// A bin in which all is there twice: one notice, which says what is true, and the second time the rest goes.
    #[test]
    fn a_bin_with_everything_twice_says_so_once() {
        let a = App::new(server(0));
        let ids: Vec<String> = (0..20).map(|i| format!("m{i}")).collect();
        binned(&a, 0, &ids.iter().map(String::as_str).collect::<Vec<_>>(), &["", ""]);
        assert_eq!((emptied(&a), a.server.ids("Trash").len()), ((20, vec!["20 messages were there more than once. One copy of each was deleted, others are still in “Trash”. Delete them there as well".into()]), 20));
        assert_eq!((emptied(&a), a.server.ids("Trash").len()), ((20, vec![]), 0));
    }
    /// Several that are the same, and the line drops while one is erased: never do more go than were chosen.
    #[test]
    fn of_several_alike_no_more_go_than_were_chosen_when_the_line_drops() {
        for (kind, n) in [(0, 5), (1, 3), (2, 2)] { for (command, answer) in [("UID STORE .*Deleted", "CUT AFTER DOWN"), ("UID EXPUNGE", "CUT DOWN"), ("UID EXPUNGE", "CUT AFTER DOWN")] {
            let a = App::new(server(kind));
            binned(&a, kind, &["w1"], &vec![""; n]);
            let (cuts, mut chosen) = (a.server.call(json!({ "op": "cuts" })), 0);
            a.server.call(json!({ "op": "refuse", "command": command, "answer": answer }));
            for round in 0..n + 1 {
                let before = a.server.ids("Trash").len();
                let mut events = a.store.subscribe();
                let asked = empty(&a);
                chosen += asked;
                if round == 0 { a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) != cuts); a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" })); }
                a.until("the end", |a| { a.engine.sync_now(); a.clean() });
                a.again();
                let (left, told) = (a.server.ids("Trash").len(), refusals(|| events.try_recv().ok()));
                assert!(left + chosen >= n, "{} {n} copies, {command} {answer}, round {round}: {left} left", KINDS[kind]);
                assert!(asked == 0 || left < before || !told.is_empty(), "{} {n} copies, {command} {answer}, round {round}: nothing went, and nobody was told", KINDS[kind]);
            }
        } }
    }
    /// Proton keeps what has a label. Two different letters have the same id, both are under one label, and both are deleted for good at once: the label comes off both. The
    /// second is called something else here, and was looked for by that name, so it stayed under the label without a word (seeds 601362 and 61000110).
    #[test]
    fn the_label_comes_off_every_letter_with_the_same_id() {
        let a = App::new(server(2));
        for (n, text) in ["See you there", "The train is late"].into_iter().enumerate() {
            a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w1", n, 2, "").replace("See you there", text), "date": date(1.0) }));
            a.again();
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": format!("ownw1{n}=="), "to": "Labels/Blue", "copy": true })), true);
        }
        a.again();
        let all: Vec<i64> = a.view(View::Inbox).iter().map(|t| t.id).collect();
        a.store.act(Action::Trash, &all).unwrap();
        a.settled("the bin");
        assert_eq!((a.server.ids("Trash").len(), a.server.ids("Labels/Blue").len()), (2, 2));
        assert_eq!((emptied(&a), a.server.ids("Trash").len(), a.server.ids("Labels/Blue").len()), ((2, vec![]), 0, 0));
    }
    /// With Proton another app takes a letter out of the inbox and leaves it under a label only, while a change made here still waits. It is found there and shown (seed 8000052).
    #[test]
    fn what_is_only_under_a_label_now_is_found_there() {
        let a = quick(250, server(2));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("w1", 0, 2, ""), "date": date(1.0) }));
        a.again(); a.again();
        let id = a.view(View::Inbox)[0].id;
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.store.act(Action::Archive, &[id]).unwrap();
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "ownw10==", "to": "Labels/Blue" })), true);
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.until("the change that waited", |a| { a.engine.sync_now(); std::thread::sleep(ms(100)); a.clean() });
        a.again();
        assert_eq!((a.server.ids("Labels/Blue").len(), everywhere(&a).len()), (1, 1));
    }
    /// The same letter is in Gmail's All Mail twice, and another app erases the one that Ugot goes by. The other is still shown (seed 12280).
    #[test]
    fn of_two_alike_in_one_folder_the_other_is_shown_when_one_goes() {
        let a = App::new(server(4));
        for _ in 0..2 { a.server.call(json!({ "op": "append", "path": "[Gmail]/All Mail", "raw": letter("w1", 0, 4, ""), "date": date(1.0) })); a.again(); }
        let uid = a.store.location(a.messages(a.view(View::Archive)[0].id)[0].id).unwrap().unwrap().1;
        assert_eq!(a.server.call(json!({ "op": "strike", "path": "[Gmail]/All Mail", "uid": uid })), true);
        a.again(); a.again();
        assert_eq!((a.view(View::Archive).len(), a.server.ids("[Gmail]/All Mail").len()), (1, 1));
    }
    /// Looking through many folders takes longer than a minute, and nothing else is to be done. The bin is emptied all the same. As soon as new mail is there, it ends.
    #[test]
    fn many_slow_folders_do_not_keep_the_bin_from_being_emptied() {
        for news in [false, true] {
            let a = App::new(server(0));
            for n in 0..30 { a.server.call(json!({ "op": "make", "path": format!("F{n}") })); }
            binned(&a, 0, &["w1"], &[""]);
            a.again();
            let mut events = a.store.subscribe();
            a.server.call(json!({ "op": "late", "command": "SELECT \"F", "ms": 2300 }));
            let begin = Instant::now();
            empty(&a);
            if news { std::thread::sleep(ms(5000)); a.server.call(json!({ "op": "append", "path": "INBOX", "raw": letter("n1", 0, 0, "") })); }
            while !a.clean() { assert!(begin.elapsed() < Duration::from_secs(150)); std::thread::sleep(ms(100)); }
            a.server.call(json!({ "op": "late" }));
            let (took, told) = (begin.elapsed(), refusals(|| events.try_recv().ok()));
            assert_eq!((a.server.ids("Trash").len(), told.len()), if news { (1, 1) } else { (0, 0) }, "{took:?} {told:?}");
            assert!(news && took < ms(66_000) || !news && took > ms(61_000), "{took:?}");
        }
    }
    /// One person, no other app, and a line that holds: what is deleted for good goes, also where one letter came twice, and the other copy stays. Only where a list has
    /// changed its copy is that refused, and the person told: Ugot shows both as one letter with the text of the first. `UGOT_WAYS` takes more ways to the bin.
    #[test]
    fn deleting_for_good_works_in_ordinary_use() {
        let raw = |id: bool, subject: &str, end: &str| format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\n{}Date: {}\r\nContent-Type: text/plain\r\n\r\nSee you there{end}\r\n", if id { "Message-ID: <w1@x>\r\n" } else { "" }, date(1.0));
        let (one, list, bare) = (raw(true, "Lunch", ""), raw(true, "[club] Lunch", "\r\n--\r\nTo leave the club, write to club@list.dev"), raw(false, "Lunch", ""));
        let cases: [(&str, Vec<(bool, &String)>); 7] = [("one letter", vec![(false, &one)]), ("to oneself, Sent first", vec![(true, &one), (false, &one)]), ("to oneself, Inbox first", vec![(false, &one), (true, &one)]),
            ("twice the same", vec![(false, &one), (false, &one)]), ("direct and from a list", vec![(false, &one), (false, &list)]), ("without an id", vec![(false, &bare)]), ("without an id, twice", vec![(false, &bare), (false, &bare)])];
        let ways: &[&str] = if std::env::var_os("UGOT_WAYS").is_some() { &["the bin", "the archive and the bin", "at once"] } else { &["the bin"] };
        let cases = &cases;
        std::thread::scope(|s| for kind in 0..5 { s.spawn(move || for (name, mails) in cases { for &way in ways {
            // With Gmail one to oneself is one message, which is in both.
            if kind == 4 && mails.iter().any(|m| m.0) { continue; }
            let a = if kind == 3 { App::jmap(server(kind)) } else { App::new(server(kind)) };
            for (n, (sent, raw)) in mails.iter().enumerate() {
                let raw = if kind == 2 { format!("X-Pm-Internal-Id: own{n}==\r\n{raw}") } else { raw.to_string() };
                let to = match (kind, sent) { (3, false) => "Inbox", (_, false) => "INBOX", _ => "Sent" };
                a.server.call(if kind == 3 { json!({ "op": "jmapAdd", "raw": raw, "to": to }) } else { json!({ "op": "append", "path": to, "raw": raw, "date": date(1.0) }) });
                a.again();
            }
            let copies = || { let c: Copies = serde_json::from_value(a.server.call(json!({ "op": if kind == 3 { "jmapAll" } else { "copies" } }))).unwrap(); c.all.into_iter().map(|x| x.1.into_iter().filter(|p| kind != 2 || p != "All Mail").collect::<Vec<_>>()).filter(|x| !x.is_empty()).collect::<Vec<_>>() };
            let before = copies().len();
            let mut events = a.store.subscribe();
            let t = a.view(View::Inbox)[0].id;
            if way == "the archive and the bin" { a.store.act(Action::Archive, &[t]).unwrap(); a.settled("the archive"); }
            a.store.act(Action::Trash, &[t]).unwrap();
            if way != "at once" { a.settled("the bin"); a.again(); }
            let asked = a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
            a.until("the end", |a| { a.engine.sync_now(); a.clean() });
            a.again();
            let told = refusals(|| events.try_recv().ok());
            let what = (KINDS[kind], *name, way, copies(), &told);
            assert_eq!((asked, before), (1, mails.len()), "{what:?}");
            if *name == "direct and from a list" { assert!(copies().len() == 2 && told.len() == 1 && told[0].contains("told apart"), "{what:?}"); } else { assert!(copies().len() == mails.len() - 1 && told.is_empty(), "{what:?}"); }
        } }); });
    }
    struct Walk<'a> { a: App, d: Dice, kind: usize, all: BTreeMap<String, Sent>, count: BTreeMap<String, Count>, steps: Vec<String>, events: tokio::sync::broadcast::Receiver<Event>, told: usize, copied: usize, down: bool, /// Another app has just moved this one, and nothing here can know.
        away: Option<String>, moved: Option<String>, undo: Option<ugot_core::actions::Undo>, /// Only the person does anything, and every answer arrives. Then all that was chosen has to go.
        alone: bool, /// With the scenes that go wrong more often, and how many folders another app has made.
        rough: bool, new: usize, again: bool, erased: BTreeMap<String, i64>, /// Which are old, all copies seen so far with their mark, which of them may go now, which were ever chosen, saved or touched by another app, and are gone.
        old: usize, /// For what was added later, so that the steps of a seed stay what they were.
        more: Dice, both: Dice, falls: Dice, extra: bool, seen: BTreeMap<String, String>, may: BTreeSet<String>, ever: BTreeSet<String>, saved: BTreeSet<String>, touched: BTreeSet<String>, gone: BTreeSet<String>, /// Chosen, but nobody can say which one of these it was.
        any: Vec<String>, absent: Option<String>, known: BTreeMap<i64, String>, /// Those that were in two places, as after a copy whose answer got lost.
        doubled: BTreeSet<(String, String)>, /// Said once that it may be there twice, and so often it was deleted since and is still there.
        twice: BTreeMap<String, usize>, chosen: Vec<Chosen>, untold: Vec<(usize, usize)>, /// Told, when, and not yet known of which.
        /// Told, when, and whether that was the doubt about a move, which holds as long as there are two.
        spare: Vec<(usize, Option<String>)>, looks: usize, tally: &'a mut Tally }
    impl Walk<'_> {
        fn call(&self, v: Value) -> Value { self.a.server.call(v) }
        fn say(&mut self, s: impl Into<String>) { let s = s.into(); self.call(json!({ "op": if self.kind == 3 { "jmapTell" } else { "tell" }, "what": s })); self.steps.push(s); }
        fn story(&self) -> Vec<String> { serde_json::from_value(self.call(json!({ "op": if self.kind == 3 { "jmapStory" } else { "story" } }))).unwrap() }
        fn what(&self) -> &'static str { if self.kind == 3 { "jmap" } else { "imap" } }
        fn inbox(&self) -> &'static str { if self.kind == 3 { "Inbox" } else { "INBOX" } }
        fn junk(&self) -> &'static str { match self.kind { 2 => "Spam", 4 => "[Gmail]/Spam", _ => "Junk" } }
        fn trash(&self) -> &'static str { if self.kind == 4 { "[Gmail]/Trash" } else { "Trash" } }
        fn archive(&self) -> &'static str { if self.kind == 4 { "[Gmail]/All Mail" } else { "Archive" } }
        fn sent(&self) -> &'static str { if self.kind == 4 { "[Gmail]/Sent Mail" } else { "Sent" } }
        /// Gmail has labels instead, which tests of their own look after.
        fn work(&self) -> &'static str { match self.kind { 2 => "Folders/Work", 4 => self.archive(), _ => "Work" } }
        fn copies(&self) -> Copies { let mut c: Copies = serde_json::from_value(self.call(json!({ "op": if self.kind == 3 { "jmapAll" } else { "copies" } }))).unwrap(); if self.kind == 2 { for x in &mut c.all { x.1.retain(|p| p != "All Mail"); } c.all.retain(|x| !x.1.is_empty()); } c }
        fn mark(&self, raw: &str) -> Option<String> { self.all.keys().find(|m| is(raw, m)).cloned() }
        /// Which copy on the server each of these is for Ugot, by all the numbers that it ever had.
        fn whose(&self, ids: &[i64]) -> Vec<Option<String>> {
            let (s, account) = (&self.a.store, self.a.account);
            let dirty = s.dirty(account).unwrap();
            let folders: Vec<(i64, String, Option<u32>)> = s.folders(account).unwrap().into_iter().map(|f| (f.id, f.path, f.uid_validity)).chain(s.user_folders().unwrap().into_iter().map(|f| (f.id, f.path, None))).collect();
            let placed: Vec<(i64, i64, u32)> = folders.iter().flat_map(|f| s.placed(f.0).unwrap().into_iter().map(|m| (m.id, f.0, m.uid))).chain(dirty.iter().filter_map(|m| Some((m.id, m.folder_id?, m.uid?)))).collect();
            if self.kind == 3 {
                let ever: Vec<String> = serde_json::from_value(self.call(json!({ "op": "jmapEver" }))).unwrap();
                let number = |id: &str| { let h = Sha256::digest(id); u32::from_be_bytes([h[0], h[1], h[2], h[3]]).max(1) };
                return ids.iter().map(|id| { let n = placed.iter().find(|p| p.0 == *id)?.2; ever.iter().find(|e| number(e) == n).cloned() }).collect();
            }
            let at: Vec<String> = ids.iter().map(|id| placed.iter().find(|p| p.0 == *id).and_then(|p| { let f = folders.iter().find(|f| f.0 == p.1)?; let v = f.2.or(dirty.iter().find(|m| m.id == *id).and_then(|m| m.validity))?; Some(format!("{}|{v}|{}", f.1, p.2)) }).unwrap_or_default()).collect();
            serde_json::from_value(self.call(json!({ "op": "whose", "places": at }))).unwrap()
        }
        /// Every message on the server, and where it is.
        fn everything(&self) -> Vec<(Vec<String>, String)> { serde_json::from_value(self.call(json!({ "op": if self.kind == 3 { "jmapEverything" } else { "everything" } }))).unwrap() }
        fn there(&self) -> Vec<(Vec<String>, String)> { if [2, 4].contains(&self.kind) { self.copies().all.into_iter().map(|x| (x.1, x.2)).collect() } else { self.everything() } }
        /// How many there are with this mark.
        fn left(there: &[(Vec<String>, String)], mark: &str) -> usize {
            there.iter().filter(|x| is(&x.1, mark)).count()
        }
        fn marks_in(&self, place: &str) -> Vec<String> { self.there().iter().filter(|x| x.0.iter().any(|b| b == place)).filter_map(|x| self.all.keys().find(|m| is(&x.1, m)).cloned()).collect() }
        fn put(&mut self, place: &str, m: Sent) {
            let c = self.count.entry(m.mark.clone()).or_default();
            c.came += 1;
            let id = m.id.map(|i| format!("Message-ID: <w{i}@x>\r\n")).unwrap_or_default();
            // Exact duplicates are messages of their own for Proton.
            let own = if self.kind == 2 { format!("X-Pm-Internal-Id: {}{}==\r\n", m.mark, c.came) } else { String::new() };
            let raw = format!("From: Ana <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {}\r\n{id}Date: {}\r\n{own}Content-Type: text/plain\r\n\r\n{}", m.subject, m.date, body(&m.mark));
            let date = m.date.clone();
            self.all.insert(m.mark.clone(), m);
            if self.kind == 3 { self.call(json!({ "op": "jmapAdd", "raw": raw, "to": place })); } else { self.call(json!({ "op": "append", "path": place, "raw": raw, "date": date })); }
        }
        fn view(&self, v: View) -> Vec<ThreadSummary> { self.a.view(v) }
        fn act(&mut self, name: &str, action: Action, t: &ThreadSummary) -> ugot_core::actions::Undo { self.say(format!("{name} {}", t.subject)); self.a.store.act(action, &[t.id]).unwrap() }

        /// The person deletes these for good. What they see is what they choose.
        fn erase(&mut self, ids: &[i64]) {
            let there = self.there();
            // Where Ugot has not told the server yet that it was thrown away, what was chosen is that one.
            let waits: Vec<i64> = self.a.store.dirty(self.a.account).unwrap().into_iter().map(|d| d.id).collect();
            let (whose, copies) = (self.whose(ids), self.copies());
            let shown: Vec<(i64, String)> = ids.iter().filter_map(|id| Some((*id, self.a.store.message(*id).unwrap()?.text))).collect();
            let all = self.a.store.purge(ids).unwrap() == ids.len();
            // Of a bin that was never read Ugot notes only with this how it is numbered.
            let after = self.whose(ids);
            let whose: Vec<Option<String>> = whose.into_iter().zip(after).map(|(before, after)| before.or(after)).collect();
            for (id, text) in shown {
                // It had just left the bin, so nothing was done. Ugot may also have erased it already, and show another one like it there (seed 54356).
                if !all && self.a.store.message(id).unwrap().is_some_and(|m| m.role != Role::Gone) { continue; }
                let mark = self.all.keys().find(|m| text.contains(*m)).unwrap().clone();
                self.erased.insert(mark.clone(), id);
                let c = self.count.get_mut(&mark).unwrap();
                c.asked += 1;
                self.tally.asked += 1;
                // Ugot may have lost its number, as after a move whose answer never came. If there is only one with this text, it is that one.
                // With new numbers one with the same id and another text may be under its number until all of it was read. That one was not chosen.
                let known = whose[ids.iter().position(|i| *i == id).unwrap()].clone().filter(|o| copies.all.iter().all(|x| x.0 != *o || is(&x.2, &mark)));
                let waiting = waits.contains(&id);
                // What it was before still holds if it is where Ugot shows it. If not, Ugot has found another one in the bin.
                let known = known.or(self.known.get(&id).filter(|o| copies.all.iter().any(|x| x.0 == **o && (waiting || only_binned(&x.1)))).cloned());
                let all: Vec<_> = copies.all.iter().filter(|x| is(&x.2, &mark)).collect();
                let own = known.clone().or(match &all[..] { [one] => Some(one.0.clone()), _ => None });
                self.say(format!("erase {mark}: {known:?}, waiting {waiting}, saved meanwhile {:?}, there {:?}", self.absent, all.iter().map(|x| (&x.0, &x.1)).collect::<Vec<_>>()));
                match &own {
                    // In a bin and nowhere else, or on its way there, and no other app has taken it since. Otherwise it may not go, unless that app throws it away again.
                    Some(o) => {
                        self.ever.insert(o.clone());
                        // Known by its id alone, and one like it is outside the bins: this may be the other one, so neither may go.
                        let vague = self.rough && self.kind != 3 && self.a.store.dirty(self.a.account).unwrap().iter().any(|d| d.id == id && (d.traced || d.uid.is_none())) && copies.all.iter().any(|x| x.0 != *o && is(&x.2, &mark) && !x.1.iter().any(|b| is_bin(b)));
                        if vague { self.say(format!("{o} must stay")); } else if copies.all.iter().find(|x| x.0 == *o).is_some_and(|x| only_binned(&x.1) || waiting && self.absent.as_ref() != Some(o)) { self.may.insert(o.clone()); self.saved.remove(o); }
                        // That one has gone already, and the person was told that it may not have, so it was still shown. What is meant now is what is in the bin, and that is another
                        // one just like it (seed 200002183). Chosen once only, nothing of this holds, see `chosen_once_only_one_goes`.
                        else if self.kind != 3 && copies.all.iter().all(|x| x.0 != *o) && all.iter().any(|x| only_binned(&x.1)) { self.any.push(mark.clone()); }
                    }
                    None => if waiting && self.away.as_ref() != Some(&mark) || copies.all.iter().any(|x| is(&x.2, &mark) && only_binned(&x.1)) { self.any.push(mark.clone()); }
                }
                // Back already, and chosen once more before the person was told: one word is enough.
                for c in self.chosen.iter_mut().filter(|c| c.row == id) { c.open = false; }
                let chosen = &self.chosen;
                self.untold.retain(|u| chosen[u.0].row != id);
                self.chosen.push(Chosen { row: id, mark: mark.clone(), own, open: true });
                let c = self.count.get_mut(&mark).unwrap();
                // Saved by another app before, and Ugot only does not know yet: that counts more.
                let bins = there.iter().any(|x| is(&x.1, &mark) && x.0.iter().any(|b| is_bin(b)));
                if c.saved == 0 || bins || waits.contains(&id) && self.away.as_ref() != Some(&mark) { (c.may_go, c.saved) = (c.may_go + 1, c.saved.saturating_sub(1)); }
            }
        }
        /// Another app takes one out of a bin, or with JMAP only puts it into a folder as well. Then nobody has chosen it any more. Tells where to.
        fn rescue(&mut self) -> Option<&'static str> {
            let from = if self.d.one_in(5) { self.junk() } else { self.trash() };
            self.other_app(from, None)
        }
        /// Another app moves one, or makes a copy, which then is one more.
        fn other_app(&mut self, from: &'static str, which: Option<&str>) -> Option<&'static str> {
            let marks: Vec<String> = self.marks_in(from).into_iter().filter(|m| which.is_none_or(|w| w == m)).collect();
            let m = self.d.of(&marks)?.clone();
            let places = if from == self.inbox() { vec![self.archive(), self.work(), self.trash()] } else { vec![self.inbox(), self.inbox(), self.archive(), self.work(), self.sent()] };
            let to = *self.d.of(&places).unwrap();
            if self.kind < 2 && from == self.inbox() && self.d.one_in(2) {
                if self.call(json!({ "op": "shift", "path": from, "has": body(&m), "to": to, "copy": true })) != true { return None; }
                self.count.get_mut(&m).unwrap().came += 1;
                self.see();
                self.say(format!("another copy of {m} from {from} to {to}"));
                return Some(to);
            }
            let both = self.kind == 3 && self.d.one_in(2);
            self.takes(from, &m, to, both).then_some(to)
        }
        /// Another app moves one of these, or puts it there as well.
        fn takes(&mut self, from: &str, m: &str, to: &str, both: bool) -> bool {
            // Both at once: the server may say yes to Ugot, and to the other app as well.
            // So it is with a move whose line dropped halfway: this may be Ugot's own copy, while the original still waits.
            // So it is with a copy whose answer got lost: this may be Ugot's own, while the original still waits.
            if (!self.down || self.a.store.copying(self.a.account).next.is_some()) && !self.a.clean() { self.copied += 1; }
            let done = if self.kind == 3 { self.call(json!({ "op": "jmapShift", "from": from, "has": body(m), "to": to, "both": both })) } else { self.call(json!({ "op": "shift", "path": from, "has": body(m), "to": to })) };
            if done != true { return false; }
            let own: String = serde_json::from_value(self.call(json!({ "op": if self.kind == 3 { "jmapShifted" } else { "shifted" } }))).unwrap();
            self.touched.insert(own.clone());
            if to != self.trash() { self.may.remove(&own); self.saved.insert(own.clone()); } else { self.saved.remove(&own); if self.ever.contains(&own) { self.may.insert(own.clone()); } }
            // One that had to stay because one like it was outside the bins may go once that is in the bin too, if it still waits. Then one of them is left (seed 41009).
            if to == self.trash() {
                let same: Vec<(String, Vec<String>)> = self.copies().all.into_iter().filter(|x| is(&x.2, m)).map(|x| (x.0, x.1)).collect();
                if same.iter().all(|x| x.1.iter().any(|b| is_bin(b))) { for x in &same { if self.chosen.iter().any(|c| c.open && c.own.as_ref() == Some(&x.0)) && !self.saved.contains(&x.0) { self.may.insert(x.0.clone()); } } }
            }
            self.say(format!("that was {own}"));
            self.moved = Some(own);
            // Thrown away there is not saved, and what was saved before is not saved twice, also when the person has thrown it into the junk in between.
            // No more are saved than there are outside the bins.
            let out = self.there().iter().filter(|x| is(&x.1, m) && x.0.iter().any(|b| !is_bin(b) && b != "All Mail" && !b.starts_with("Labels/"))).count();
            let c = self.count.get_mut(m).unwrap();
            if !is_bin(to) { c.saved = (c.saved + 1).min(out.max(c.saved)); }
            // Saved, and then thrown away once more by the other app: that is its own decision, and what the person chose holds again.
            else if c.moved + c.asked > 0 { self.copied += 1; (c.saved, c.may_go) = (c.saved.saturating_sub(1), (c.may_go + 1).min(c.asked)); }
            c.moved += 1;
            self.say(format!("{} {m} from {from} to {to}", if both { "copy" } else { "rescue" }));
            true
        }
        fn renumber(&mut self, place: &str) {
            let op = *self.d.of(&["shuffle", "renumber"]).unwrap();
            if self.kind == 3 { self.call(json!({ "op": "jmapSet", "set": { "forget": true } })); } else { self.call(json!({ "op": op, "path": place })); }
            self.say(format!("{op} {place}"));
        }
        /// One more of what is there already: another letter with the same id, the same but for its text, or exactly the same.
        fn twin(&mut self, of: Option<String>, place: &str, exact: bool) {
            let known: Vec<String> = self.all.keys().cloned().collect();
            let of = of.unwrap_or_else(|| self.d.of(&known).unwrap().clone());
            let m = self.all[&of].clone();
            let mark = format!("mark{}x", self.all.len());
            let twin = match self.d.next(4) { _ if exact => m, 0 => m, 1 | 2 => Sent { mark, ..m }, _ => Sent { subject: format!("Twin {mark}"), mark, ..m } };
            self.say(format!("{} in {place}, twin of {of}, {}", twin.mark, twin.subject));
            self.put(place, twin);
        }
        fn gate(&mut self, down: bool) {
            if down == self.down { return; }
            self.down = down;
            self.call(json!({ "op": "gate", "what": self.what(), "mode": if down { "down" } else { "ok" } }));
            if !down { self.a.engine.sync_now(); }
            self.say(format!("offline: {down}"));
        }
        /// The line drops during the next such command, or the server refuses it until something else happens.
        fn fault(&mut self, erasing: bool) {
            if self.kind == 3 {
                let set = match self.d.next(if erasing { 2 } else { 5 }) { 3 => json!({ "lose": true }), 4 => json!({ "loseAt": 1 + self.d.next(3), "loseAfter": 0 }), 0 | 1 if erasing || self.d.one_in(2) => json!({ "vanish": true }), _ => json!({ "refuse": "Not today" }) };
                self.say(format!("{set}"));
                self.call(json!({ "op": "jmapSet", "set": set }));
                return;
            }
            let command = if erasing { "UID EXPUNGE" } else { self.d.of(&["UID EXPUNGE", "UID (MOVE|COPY)", "UID STORE", "UID FETCH", "UID SEARCH"]).unwrap() };
            let answer = *self.d.of(&["CUT", "CUT AFTER", "CUT AFTER", "CUT ALWAYS", "CUT AFTER ALWAYS", "NO Not today"]).unwrap();
            self.call(json!({ "op": "refuse", "command": command, "answer": answer }));
            self.say(format!("{answer} {command}"));
        }
        fn calm(&mut self) { self.call(json!({ "op": "refuse" })); self.call(json!({ "op": "unlist" })); if self.kind == 3 { self.call(json!({ "op": "jmapSet", "set": { "refuse": null, "vanish": false, "lose": false, "loseAt": 0 } })); } }

        /// The line drops while one is moved. Before Ugot is back, another app moves or copies the same one, and the person thinks again.
        fn halfway(&mut self, t: &ThreadSummary) {
            self.gate(true);
            // Another app may have moved it, and Ugot heard of that since the list was read.
            let Some(text) = self.a.store.thread(t.id).unwrap().and_then(|t| t.messages.first().map(|m| m.text.clone())) else { return };
            let Some(mark) = self.all.keys().find(|m| text.contains(*m)).cloned() else { return };
            self.calm();
            if self.kind == 3 { let set = if self.d.one_in(2) { json!({ "lose": true }) } else { json!({ "loseAt": 1, "loseAfter": 0 }) }; self.say(format!("{set}")); self.call(json!({ "op": "jmapSet", "set": set })); }
            else { let answer = *self.d.of(&["CUT DOWN", "CUT AFTER DOWN"]).unwrap(); self.say(answer); self.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID (MOVE|COPY)", "answer": answer })); }
            let what = *self.d.of(&[Action::Trash, Action::Trash, Action::Archive, Action::Spam]).unwrap();
            let filed = |w: &Self| { let there = w.there(); (there.iter().filter(|x| x.0.iter().any(|b| b == w.archive()) && is(&x.1, &mark)).count(), Self::left(&there, &mark)) };
            let was = filed(self);
            let undo = self.act("halfway", what, t);
            let cuts = |w: &Self| if w.kind == 3 { json!(0) } else { w.call(json!({ "op": "cuts" })) };
            let before = cuts(self);
            self.gate(false);
            let end = Instant::now() + Duration::from_millis(if self.kind == 3 { 80 } else { 500 });
            while cuts(self) == before && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
            // It must not close by itself later on.
            self.calm();
            if self.kind != 3 && cuts(self) == before { std::thread::sleep(Duration::from_millis(150)); }
            self.down = false;
            self.gate(true);
            // Of two exactly alike, Ugot's own may have reached the archive before the line dropped. Then that one is the letter the person has, and the
            // one that another app takes out of the inbox now is the other. A copy whose original still waits is one more, and says nothing.
            let through = filed(self) == (was.0 + 1, was.1);
            let from = self.inbox();
            if self.d.next(3) > 0 && self.other_app(from, Some(&mark)).is_some_and(|to| !is_bin(to)) {
                // Which one that was is known now. Ugot cannot know that it has gone.
                self.absent = self.moved.clone();
                if !self.marks_in(from).contains(&mark) && !through { self.away = Some(mark); }
            }
            match self.d.next(3) {
                0 => { self.a.store.undo(&undo).unwrap(); self.say("undo"); }
                1 => {
                    if what == Action::Archive { self.act("trash", Action::Trash, t); }
                    let ids = self.a.store.discarded(if what == Action::Spam { View::Spam } else { View::Trash }, None, Some(&[t.id])).unwrap().0;
                    self.erase(&ids);
                }
                _ => {}
            }
            (self.away, self.absent) = (None, None);
            if self.d.next(3) > 0 { self.gate(false); }
        }

        /// What went wrong before, more often than by chance: a letter that is there twice, whose move nobody answered or that another app threw away. Then another
        /// app saves one, perhaps in a folder it has just made, under a label, or where nobody can look for a while. Right after that it is deleted for good.
        fn scene(&mut self) -> Result<(), String> {
            let inbox = self.view(View::Inbox);
            let Some(t) = self.d.of(&inbox).cloned() else { self.step(); return Ok(()) };
            let Some(mark) = self.a.store.thread(t.id).unwrap().and_then(|t| self.all.keys().find(|k| t.messages.first().is_some_and(|m| m.text.contains(*k))).cloned()) else { return Ok(()) };
            self.calm();
            self.gate(false);
            let (from, trash, sent) = (self.inbox(), self.trash(), self.sent());
            let rest = |w: &Self, ms: u64| { let end = Instant::now() + Duration::from_millis(ms); while Instant::now() < end { w.a.engine.sync_now(); std::thread::sleep(Duration::from_millis(15)); if w.a.clean() { break; } } };
            let read = |w: &Self| { w.a.engine.check(w.a.account); let end = Instant::now() + Duration::from_secs(2); while Instant::now() < end && !w.a.engine.checks().get(&w.a.account).is_some_and(|c| c.over()) { std::thread::sleep(Duration::from_millis(5)); } };
            // To oneself: one is in Sent as well.
            if self.d.one_in(3) { self.twin(Some(mark.clone()), sent, true); read(self); }
            let way = self.d.next(4);
            self.say(format!("scene {way} with {mark}"));
            match way {
                0 if self.kind != 3 => {
                    let cuts = self.call(json!({ "op": "cuts" }));
                    self.call(json!({ "op": "refuse", "command": "UID (MOVE|COPY)", "answer": "CUT AFTER DOWN" }));
                    self.act("trash", Action::Trash, &t);
                    let end = Instant::now() + Duration::from_secs(2);
                    while self.call(json!({ "op": "cuts" })) == cuts && Instant::now() < end { self.a.engine.sync_now(); std::thread::sleep(Duration::from_millis(5)); }
                    self.twin(Some(mark.clone()), trash, true);
                    self.calm();
                    self.down = true;
                    self.gate(false);
                }
                1 => { if !self.takes(from, &mark, trash, false) { return Ok(()); } if self.d.one_in(2) { self.twin(Some(mark.clone()), trash, true); } }
                _ => { self.act("trash", Action::Trash, &t); if way == 2 { self.twin(Some(mark.clone()), trash, true); } }
            }
            rest(self, 1500);
            read(self);
            self.look()?;
            // Filed there by the other app, while the person archives it here: that wish waits, and is not forgotten.
            // With JMAP the other app may also erase the one that Ugot goes by, and Ugot is just asking for the other one.
            let ids = self.a.store.discarded(View::Trash, None, Some(&[t.id])).unwrap().0;
            // Without an id Ugot cannot know of the other one.
            let ours = if self.kind == 3 && self.all[&mark].id.is_some() && self.copies().all.iter().filter(|x| is(&x.2, &mark)).count() > 1 && self.d.one_in(2) { self.whose(&ids).into_iter().next().flatten().filter(|o| self.seen.get(o) == Some(&mark)) } else { None };
            // A folder that was made just now is only missed as long as Ugot has no reason to ask for all of them.
            let new = self.kind != 4 && self.d.one_in(3);
            let quiet = ours.is_none() && self.d.one_in(if new { 4 } else { 2 });
            let to = match self.d.next(6) { _ if new => self.fresh(), 2 if self.kind == 2 => "Labels/Blue".into(), 3 => self.archive().to_string(), _ => self.work().to_string() };
            let shut = self.kind < 3 && self.d.one_in(3);
            if quiet { self.gate(true); }
            if let Some(own) = &ours {
                self.call(json!({ "op": "jmapSet", "set": { "hold": "Email/get" } }));
                self.call(json!({ "op": "jmapGone", "id": own }));
                self.say(format!("another app erases {own}"));
                self.gone.insert(own.clone());
                self.touched.insert(own.clone());
                self.count.get_mut(&mark).unwrap().came -= 1;
                self.a.engine.sync_now();
                std::thread::sleep(Duration::from_millis(150));
            } else if self.d.next(5) > 0 { self.takes(trash, &mark, &to, false); }
            if shut { self.call(json!({ "op": "refuse", "command": format!("(SELECT|EXAMINE|STATUS) \"?{to}"), "answer": "NO [UNAVAILABLE] Not now" })); self.say(format!("{to} is shut")); }
            // Bridge that is only just filling its cache leaves folders out. Of one that was never listed nobody can know, so that is not asked for.
            if self.kind < 3 && !new && self.extra && self.more.one_in(3) { let broken = self.more.one_in(3); self.call(json!({ "op": "unlist", "path": to, "broken": broken })); self.say(format!("{to} is not listed, broken {broken}")); }
            // Under two labels as well: the list leaves out one of them, and the other one, or the same, does not open. UGOT_MORE=1 plays as before that.
            if self.kind == 2 && !new && !shut && self.extra && number("UGOT_MORE") != Some(1) && self.both.one_in(3) {
                for l in ["Labels/Blue", "Labels/Red"] { self.call(json!({ "op": "make", "path": l })); self.call(json!({ "op": "shift", "path": trash, "has": body(&mark), "to": l, "copy": true })); }
                self.call(json!({ "op": "unlist", "path": "Labels/Blue" }));
                let l = ["Labels/Blue", "Labels/Red", ""][self.both.next(3)];
                if !l.is_empty() { self.call(json!({ "op": "refuse", "command": format!("(SELECT|EXAMINE|STATUS) \"?{l}"), "answer": "NO [UNAVAILABLE] Not now" })); }
                self.say(format!("under two labels, Labels/Blue is not listed, shut: {l}"));
            }
            // By place: after a copy whose answer got lost one letter is in two.
            let places = |w: &Self| w.copies().all.iter().filter(|x| is(&x.2, &mark)).map(|x| x.1.len()).sum::<usize>();
            let (told, before) = (self.told, places(self));
            self.erase(&ids);
            // Another app had erased the chosen one just before, so there was nothing left to do, and nothing to tell (seeds 26131, 31499 and 35159).
            let gone = self.chosen.last().is_some_and(|c| c.mark == mark && c.own.as_ref().is_some_and(|o| self.gone.contains(o)));
            // Nor is that one counted among those that are still there at the end (seed 66068).
            if gone { self.count.get_mut(&mark).unwrap().asked -= 1; }
            // Another letter with the same subject may be the one that was in the bin.
            let asked = matches!(&ids[..], [id] if self.a.store.message(*id).unwrap().is_some_and(|m| m.role == Role::Gone && m.text.contains(&mark)));
            if ours.is_some() { self.call(json!({ "op": "jmapSet", "set": { "hold": null } })); }
            self.gate(false);
            // First on its own, without being asked to look at everything.
            let end = Instant::now() + Duration::from_millis(500);
            while !self.a.clean() && Instant::now() < end { std::thread::sleep(Duration::from_millis(10)); }
            rest(self, 2500);
            let done = self.a.clean();
            self.look()?;
            // Told right after it is back in its place, as in `end`.
            if done && self.told == told { std::thread::sleep(Duration::from_millis(30)); self.look()?; }
            let after = places(self);
            // Without an id it cannot be found where it was saved, and is shown there as new mail.
            let named = self.kind == 3 || self.all[&mark].id.is_some();
            if asked && !gone && named && done && after >= before && self.told == told { return Err(format!("{mark} was deleted for good, all {after} are still there, and nobody was told")); }
            self.calm();
            // The same with a wish that is no deletion.
            if self.kind < 3 && self.d.one_in(3) { self.waits()?; }
            Ok(())
        }
        /// A letter is archived here, and before the server hears of it another app files it where nobody can look for a while. The wish waits.
        fn waits(&mut self) -> Result<(), String> {
            let inbox = self.view(View::Inbox);
            let Some(t) = self.d.of(&inbox).cloned() else { return Ok(()) };
            let Some(m) = self.a.store.thread(t.id).unwrap().filter(|t| t.messages.len() == 1).map(|t| t.messages[0].clone()) else { return Ok(()) };
            let Some(mark) = self.all.keys().find(|k| m.text.contains(*k)).cloned() else { return Ok(()) };
            if self.all[&mark].id.is_none() || self.there().iter().filter(|x| is(&x.1, &mark)).count() != 1 { return Ok(()); }
            let (from, to) = (self.inbox(), self.work());
            self.gate(true);
            self.act("archive", Action::Archive, &t);
            if !self.takes(from, &mark, to, false) { self.gate(false); return Ok(()); }
            self.call(json!({ "op": "refuse", "command": format!("(SELECT|EXAMINE|STATUS) \"?{to}"), "answer": "NO [UNAVAILABLE] Not now" }));
            self.say(format!("{to} is shut"));
            self.gate(false);
            let end = Instant::now() + Duration::from_millis(900);
            while Instant::now() < end { self.a.engine.sync_now(); std::thread::sleep(Duration::from_millis(30)); }
            if self.a.store.message(m.id).unwrap().is_none() { return Err(format!("{mark} is in a folder that cannot be read, and Ugot has forgotten it")); }
            self.calm();
            self.a.again();
            self.look()
        }
        /// New mail is in a healthy folder, and the line drops several times when that is opened, looked through or read. Then the line is good, and all of it has to come in soon.
        fn falling(&mut self) -> Result<(), String> {
            let path = self.work();
            if self.down || self.steps.iter().any(|s| *s == format!("{path} stays shut")) { return Ok(()); }
            self.calm();
            let mut marks = vec![];
            for _ in 0..1 + self.falls.next(3) {
                let n = self.all.len();
                marks.push(format!("mark{n}x"));
                self.put(path, Sent { id: Some(100 + n), subject: format!("Falling {n}"), date: date(1.0), mark: format!("mark{n}x") });
            }
            let (command, within) = [(format!("(SELECT|EXAMINE) \"?{path}"), None), (format!("STATUS \"?{path}"), None), ("UID SEARCH".into(), Some(path)), ("UID FETCH".into(), Some(path))][self.falls.next(4)].clone();
            let (answer, n) = (["CUT ALWAYS", "CUT AFTER ALWAYS"][self.falls.next(2)], 2 + self.falls.next(5) as u64);
            self.say(format!("{marks:?} in {path}, {answer} {command}, {n} lines"));
            self.call(json!({ "op": "refuse", "command": command, "path": within, "answer": answer }));
            let before = lines(&self.a);
            asking(&self.a, 3, |a| lines(a) >= before + n);
            self.calm();
            self.say("the line is good");
            if !asking(&self.a, 12, |a| { let all = everywhere(a); marks.iter().all(|k| all.iter().any(|m| m.text.contains(k.as_str()))) }) { return Err(format!("{marks:?} in {path}, and the line is good, but Ugot does not show all of it")); }
            self.look()
        }
        /// A folder that another app has made just now.
        fn fresh(&mut self) -> String {
            let n = self.new;
            self.new += 1;
            let path = format!("{}Fresh{n}", if self.kind == 2 { "Folders/" } else { "" });
            if self.kind == 3 { self.call(json!({ "op": "jmapBox", "box": { "id": format!("Pf{n}"), "name": path } })); } else { self.call(json!({ "op": "make", "path": path })); }
            path
        }

        fn step(&mut self) {
            let binned: Vec<(View, ThreadSummary)> = [View::Trash, View::Spam].into_iter().flat_map(|v| self.view(v).into_iter().map(move |t| (v, t))).collect();
            let inbox = self.view(View::Inbox);
            let n = self.d.next(32);
            if self.alone && !matches!(n, 0..=6 | 13 | 14 | 26) {
                // Something may be on its way when it is deleted, but not when the line goes or Ugot is started again.
                // A change in a folder that stays shut is given up after 60 times the grace, which is 15 seconds here (seed 100028184).
                let settled = |w: &Self| { let end = Instant::now() + Duration::from_secs(20); while !w.a.clean() && Instant::now() < end { w.a.engine.sync_now(); std::thread::sleep(ms(30)); } w.a.until("all of it to arrive", |a| a.clean()) };
                if n > 28 { settled(self); self.a.engine.shutdown(); self.a.engine = start(&self.a.store, &self.a.secrets, &self.a.server); return self.say("restart"); }
                let Some((view, t)) = self.d.of(&binned).cloned() else { return };
                let ids = self.a.store.discarded(view, None, (n > 8).then_some(&[t.id][..])).unwrap().0;
                let away = self.d.one_in(3);
                if away { settled(self); self.gate(true); }
                self.erase(&ids);
                if away { self.gate(false); }
                return;
            }
            match n {
                0..=3 => if let Some(t) = self.d.of(&inbox).cloned() { self.undo = Some(self.act("trash", Action::Trash, &t)); },
                4 => if let Some(t) = self.d.of(&inbox).cloned() { self.act("spam", Action::Spam, &t); },
                5 => if let Some(t) = self.d.of(&inbox).cloned() { self.act("archive", Action::Archive, &t); },
                6 => {
                    let all = [inbox, self.view(View::Archive), self.view(View::Trash)].concat();
                    let work = self.a.store.user_folders().unwrap().into_iter().find(|f| f.name == "Work");
                    if let (Some(t), Some(w)) = (self.d.of(&all).cloned(), work) { self.say(format!("move {}", t.subject)); let _ = self.a.store.act(Action::Move(w.id), &[t.id]); }
                }
                // Deleting for good, and whatever can happen around that.
                7..=12 => if let Some((view, t)) = self.d.of(&binned).cloned() {
                    let ids = if self.d.one_in(5) { self.say("empty the bin"); self.a.store.discarded(view, None, None).unwrap().0 } else { self.a.store.discarded(view, None, Some(&[t.id])).unwrap().0 };
                    // Ugot may have heard of something in between.
                    if ids.is_empty() { return; }
                    let (quiet, saved) = (self.d.next(3) > 0, self.d.next(3) > 0);
                    let lost = self.d.one_in(5);
                    if lost || self.d.one_in(3) { let text = self.a.store.message(ids[0]).unwrap().map(|m| m.text).unwrap_or_default(); let mark = self.all.keys().find(|m| text.contains(*m)).cloned(); let trash = self.trash(); self.twin(mark, trash, lost); }
                    // The answer gets lost, and there is one more that is exactly the same.
                    if lost && self.kind != 3 { self.call(json!({ "op": "refuse", "path": self.trash(), "command": "UID EXPUNGE", "answer": "CUT AFTER" })); self.say("CUT AFTER UID EXPUNGE in Trash"); } else if lost || self.d.one_in(3) { self.fault(true); }
                    if quiet { self.gate(true); }
                    self.erase(&ids);
                    let mut anew = false;
                    if saved { if let Some(to) = self.rescue() { if self.d.next(3) > 0 { self.renumber(to); anew = true; } } }
                    // Both at once is what makes Ugot find it again in the other folder.
                    if quiet { if self.d.next(4) < if anew { 3 } else { 1 } { let trash = self.trash(); self.renumber(trash); } self.gate(false); }
                },
                13 => if let Some(u) = self.undo.take() { self.a.store.undo(&u).unwrap(); self.say("undo"); },
                14 => if let Some((v, t)) = self.d.of(&binned).cloned() { self.act("restore", if v == View::Trash { Action::Restore } else { Action::NotSpam }, &t); },
                15 | 16 => if let Some(to) = self.rescue() { if self.d.one_in(2) { self.renumber(to); } },
                17 | 18 => { let place = *self.d.of(&[self.inbox(), self.trash(), self.archive()]).unwrap(); self.twin(None, place, false); }
                19 => { let place = *self.d.of(&[self.inbox(), self.trash(), self.archive(), self.work()]).unwrap(); self.renumber(place); }
                20 => self.fault(false),
                // While something is under way, here or not.
                23..=25 => { let from = self.inbox(); if let Some(to) = self.other_app(from, None) { if self.d.one_in(4) { self.renumber(to); } } }
                26 => { self.say("all of the inbox"); let all: Vec<i64> = inbox.iter().map(|t| t.id).collect(); let what = *self.d.of(&[Action::Trash, Action::Archive]).unwrap(); self.undo = Some(self.a.store.act(what, &all).unwrap()); }
                27..=30 => if let Some(t) = self.d.of(&inbox).cloned() { self.halfway(&t); },
                21 => { let down = !self.down; self.gate(down); }
                22 if self.kind == 2 => {
                    let blue = self.a.store.user_folders().unwrap().into_iter().find(|f| f.name == "Blue");
                    if let (Some(t), Some(b)) = (self.d.of(&inbox).cloned(), blue) { let on = self.d.next(3) > 0; self.act(if on { "label" } else { "unlabel" }, if on { Action::Label(b.id) } else { Action::Unlabel(b.id) }, &t); }
                }
                _ => { self.a.engine.shutdown(); self.a.engine = start(&self.a.store, &self.a.secrets, &self.a.server); self.say("restart"); }
            }
        }
        /// The person is told of so many. That is of those which came back just now.
        fn pay(&mut self, n: usize, doubt: Option<String>) { let now = self.looks; for _ in 0..n { if let Some(i) = self.untold.iter().position(|u| u.1 + 1 >= now) { self.untold.remove(i); } else { self.spare.push((now, doubt.clone())); } } }
        /// What is there now, by the names that only the server knows. Which one each row is stays known when Ugot loses its number, as with a move whose
        /// answer never came: it is moved, and keeps its name.
        fn see(&mut self) -> Copies {
            let ids: Vec<i64> = everywhere(&self.a).into_iter().map(|m| m.id).collect();
            let (whose, c) = (self.whose(&ids), self.copies());
            for (id, own) in ids.iter().zip(whose) { if let Some(own) = own.filter(|o| self.a.store.message(*id).unwrap().is_none_or(|m| c.all.iter().all(|x| x.0 != *o || self.all.keys().find(|k| m.text.contains(*k)).is_none_or(|k| is(&x.2, k))))) { self.known.insert(*id, own); } }
            for x in &c.all { if self.kind != 3 && x.1.iter().filter(|p| !p.starts_with("Labels/") && !p.ends_with("/All Mail")).count() > 1 { for p in &x.1 { self.doubled.insert((x.0.clone(), called(p))); } } if !self.seen.contains_key(&x.0) { if let Some(m) = self.mark(&x.2) { self.seen.insert(x.0.clone(), m); } } } c }
        /// Each one that is gone: was it chosen? And each one that was chosen and did not go: was the person told?
        fn judge(&mut self, settled: bool) -> Result<(), String> {
            // First here, then there: what Ugot has erased since is no longer there then.
            let roles: Vec<Option<Role>> = self.chosen.iter().map(|c| self.a.store.message(c.row).unwrap().map(|m| m.role)).collect();
            let now = self.see();
            let here: BTreeMap<&str, &Vec<String>> = now.all.iter().map(|x| (x.0.as_str(), &x.1)).collect();
            let mut wrong = vec![];
            for (own, mark) in &self.seen {
                if here.contains_key(own.as_str()) || !self.gone.insert(own.clone()) { continue; }
                let from = now.died.get(own).map_or("nowhere", String::as_str);
                if self.may.remove(own) { continue; }
                // Exactly the same letter was chosen, which is still there. Nobody could tell which is which, and nothing is lost.
                let same = self.may.iter().find(|o| self.seen[*o] == *mark && here.contains_key(o.as_str())).cloned();
                if let Some(o) = same.filter(|_| is_bin(from) && !self.saved.contains(own)) { self.may.remove(&o); self.ever.remove(&o); self.tally.swapped += 1; continue; }
                if is_bin(from) && !self.saved.contains(own) { if let Some(i) = self.any.iter().position(|m| m == mark) { self.any.remove(i); continue; } }
                wrong.push(format!("{own} with {mark}, erased from {from}, {}", if self.saved.contains(own) { "which another app had saved" } else if self.ever.contains(own) { "chosen before" } else { "never chosen" }));
            }
            if !wrong.is_empty() { return Err(format!("this copy is gone, and nobody chose it: {wrong:?}")); }
            // First those that nobody else touched. For them there has to be a word, see `end`.
            let touched: Vec<bool> = self.chosen.iter().map(|c| self.seen.iter().any(|(o, m)| *m == c.mark && self.touched.contains(o))).collect();
            let mut order: Vec<_> = self.chosen.iter_mut().enumerate().filter(|c| c.1.open).collect();
            order.sort_by_key(|c| touched[c.0]);
            for (i, c) in order {
                let role = roles[i];
                if role == Some(Role::Gone) { continue; }
                c.open = false;
                let there = match &c.own { Some(o) => here.contains_key(o.as_str()) && self.ever.contains(o), None => role.is_some() };
                self.steps.push(format!("look {}: {} as {:?} is {role:?}, still there: {there}", self.looks, c.mark, c.own));
                if there { let fits = |f: &dyn Fn(&(usize, Option<String>)) -> bool| self.spare.iter().position(|s| f(s));
                    let now = self.looks;
                    // That it may be there twice holds as long as one is left, however often the other is deleted (seed 40008129).
                    let twice = fits(&|s| s.1.as_ref().is_some_and(|f| c.own.as_ref().is_some_and(|o| self.doubled.contains(&(o.clone(), f.clone())))));
                    if twice.is_some() { *self.twice.entry(c.own.clone().unwrap()).or_default() += 1; continue; }
                    if let Some(n) = fits(&|s| s.1.is_none() && s.0 + 1 >= now).or(fits(&|s| s.0 + 1 >= now)) { self.spare.remove(n); } else if !touched[i] { self.untold.push((i, self.looks)); } }
            }
            if settled { self.may.clear(); self.any.clear(); self.saved.clear(); }
            Ok(())
        }
        /// Whether something is gone that nobody has chosen. When nothing waits any more, all that was chosen is settled.
        fn look(&mut self) -> Result<(), String> {
            while let Ok(e) = self.events.try_recv() { if let Event::Refused { text, .. } = e { *self.tally.why.entry(text.rsplit(": ").next().unwrap().into()).or_default() += 1; let n = text.split(' ').find_map(|w| w.parse::<usize>().ok()).unwrap_or(1); self.told += n; self.pay(n, text.contains("not certain").then(|| text.split(['“', '”']).nth(1).unwrap_or_default().to_string())); self.say(format!("told at look {}: {text}", self.looks)); } }
            self.looks += 1;
            let settled = self.a.clean();
            self.judge(settled)?;
            let there = self.there();
            let mut missing = vec![];
            for (mark, c) in &mut self.count {
                let left = Self::left(&there, mark);
                if left < c.must_stay() { missing.push(format!("{mark}: {left} left, {c:?}")); }
                if settled { (c.may_go, c.saved) = (c.came.saturating_sub(left), 0); }
            }
            if missing.is_empty() { Ok(()) } else { Err(format!("gone, and nobody chose it: {missing:?}")) }
        }
        /// What is on the server is shown here too, whatever its date. Of letters with one id only one is, and when the person deletes that for good, the others are not looked for.
        fn shown(&self) -> Result<(), String> {
            let texts: Vec<String> = everywhere(&self.a).into_iter().map(|m| m.text).collect();
            let hidden: Vec<String> = self.copies().all.iter().filter_map(|x| Some((self.mark(&x.2)?, &x.1))).filter(|(m, _)| { let id = self.all[m].id; id.is_some() && self.all.values().filter(|s| s.id == id).count() == 1 && !self.chosen.iter().any(|c| c.mark == *m) && !texts.iter().any(|t| t.contains(m.as_str())) }).map(|(m, at)| format!("{m} in {at:?}")).collect();
            if hidden.is_empty() { Ok(()) } else { Err(format!("on the server, but Ugot does not show it: {hidden:?}")) }
        }
        fn end(&mut self) -> Result<(), String> {
            self.calm();
            self.call(json!({ "op": "close" }));
            // A cut that follows its answer comes a moment later, and would close the server for good.
            std::thread::sleep(Duration::from_millis(120));
            self.down = true;
            self.gate(false);
            self.say("the end");
            self.a.until("the server again", |a| { a.again(); a.store.health(a.account).receiving.trouble.is_none() });
            self.a.again();
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                // As if a week had passed, after which nobody waits for a folder to be filled again.
                for id in self.a.store.folders(self.a.account).unwrap().into_iter().map(|f| f.id).chain(self.a.store.user_folders().unwrap().into_iter().map(|f| f.id)) { self.a.store.give_up(id).unwrap(); }
                self.a.again();
                if self.a.clean() && self.a.store.health(self.a.account).receiving.trouble.is_none() { break; }
                if Instant::now() > end { return Err(format!("still waiting: {:?}", self.a.store.dirty(self.a.account).unwrap())); }
                std::thread::sleep(Duration::from_millis(40));
            }
            self.look()?;
            // Told right after it is back in its place.
            if !self.untold.is_empty() { std::thread::sleep(Duration::from_millis(30)); self.look()?; }
            let silent: Vec<String> = self.untold.iter().map(|u| &self.chosen[u.0]).filter(|c| !self.seen.iter().any(|(o, m)| *m == c.mark && self.touched.contains(o))).map(|c| format!("{} as {:?}, now {:?}", c.mark, c.own, self.a.store.message(c.row).unwrap().map(|m| m.role))).collect();
            if !silent.is_empty() { return Err(format!("chosen, not gone, untouched by anybody, and the person was not told of this one: {silent:?}")); }
            self.shown()?;
            let there = self.there();
            // Without an id nobody can find what another app has saved. It is shown again as new mail, and that has to do.
            let kept: Vec<(String, usize)> = self.count.iter().filter(|(m, c)| self.all[*m].id.is_some() || c.moved == 0).map(|(m, c)| { let left = Self::left(&there, m); (m.clone(), c.asked.saturating_sub(c.came.saturating_sub(left)).min(left)) }).filter(|x| x.1 > 0).collect();
            let n: usize = kept.iter().map(|x| x.1).sum();
            self.tally.told += n;
            // A server's answer can leave a doubt about what Ugot did itself. The person hears of it and deletes it once more, and then it goes.
            if n > 0 && self.alone {
                if self.again { return Err(format!("deleted twice, and nobody else was there, but it stays: {kept:?}")); }
                self.again = true;
                for (mark, _) in &kept {
                    let id = self.erased[mark];
                    // Taken for something else by then, it is there as another one.
                    let Some(m) = self.a.store.message(id).unwrap() else { return Err(format!("still there, and Ugot has forgotten that it was to go: {kept:?}")) };
                    let t = m.thread_id;
                    self.a.store.act(Action::Trash, &[t]).unwrap();
                    self.a.until("the bin once more", |a| { a.engine.sync_now(); a.clean() });
                    self.a.store.purge(&[id]).unwrap();
                    self.count.get_mut(mark).unwrap().may_go += 1;
                    self.say(format!("erase {mark} once more"));
                }
                self.end()?;
                // The first time is what counts.
                self.tally.erased -= n;
                self.tally.twice += n;
                return Ok(());
            }
            let alone = |m: &str| self.count[m].moved == 0 && self.count[m].came == 1 && self.all.values().filter(|x| x.id.is_some() && x.id == self.all[m].id).count() < 2;
            let idle: Vec<&str> = kept.iter().map(|x| x.0.as_str()).filter(|m| alone(m)).collect();
            self.tally.idle += idle.len();
            self.tally.free += self.count.iter().filter(|(m, c)| c.asked > 0 && alone(m)).count();
            if !idle.is_empty() && number("UGOT_IDLE").is_some() { eprintln!("untouched, but kept: {idle:?}\n{:#?}\n{:#?}", self.steps, if self.kind == 3 { self.call(json!({ "op": "jmapStory" })) } else { json!(null) }); }
            let asked = self.count.values().map(|c| c.asked).sum::<usize>();
            self.tally.erased += asked - n;
            if self.alone { self.tally.alone += asked; }
            // The first time is among those that were told.
            let twice: usize = self.twice.values().map(|n| n - 1).sum();
            if n > self.told + self.copied + twice { return Err(format!("chosen, but still there, and nobody was told: {kept:?}, told {}", self.told)); }
            Ok(())
        }
    }
    fn start(store: &Store, secrets: &Arc<MemorySecrets>, server: &Fixture) -> Engine {
        let ms = Duration::from_millis;
        let pace = Pace { retry: ms(40), longest: ms(150), grace: ms(250), ..Pace::default() };
        Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace, ..server.services() }).unwrap()
    }

    fn begin<'a>(server: &Arc<Fixture>, seed: u64, kind: usize, tally: &'a mut Tally) -> (Walk<'a>, u64, u64) {
        server.call(json!({ "op": "gate", "what": if kind == 3 { "jmap" } else { "imap" }, "mode": "ok" }));
        if kind != 3 { let all: Vec<String> = serde_json::from_value(server.call(json!({ "op": "folders" }))).unwrap(); for path in all.iter().filter(|p| p.contains("Fresh")) { server.call(json!({ "op": "remove", "path": path })); } }
        server.call(json!({ "op": "clear" }));
        // Answers as slow as they come, less so for IMAP, which asks many times as often, and connecting like Windows, whatever this runs on. Dice of its own, so the steps of a seed stay as they were.
        let mut line = Dice(!seed);
        let (slow, again) = (number("UGOT_SLOW").unwrap_or(if kind == 3 { [0, 0, 0, 10, 30, 80] } else { [0, 0, 0, 2, 5, 10] }[line.next(6)]), number("UGOT_AGAIN").unwrap_or([0, 0, 500][line.next(3)]));
        server.call(json!({ "op": "line", "what": if kind == 3 { "jmap" } else { "imap" }, "slow": slow, "again": again }));
        if kind == 3 { server.call(json!({ "op": "jmapStory" })); }
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let engine = start(&store, &secrets, server);
        let events = store.subscribe();
        let account = block_on(engine.add_account(login("testpass", if kind == 3 { server.jmap_settings() } else { server.settings() }))).unwrap().id;
        let a = App { engine, store, secrets, account, server: server.clone() };
        a.until("the first sync", |a| a.status() == AccountStatus::Ok);
        let mut w = Walk { a, d: Dice(seed), kind, all: BTreeMap::new(), count: BTreeMap::new(), steps: vec![], events, told: 0, copied: 0, twice: BTreeMap::new(), down: false, away: None, undo: None, alone: (seed / DEALT) % 5 == 1 || number("UGOT_ALONE").is_some(), rough: !ONCE_WRONG.contains(&seed) && !WRONG_LATER.contains(&seed) && number("UGOT_OLD").is_none(), new: 0, again: false, erased: BTreeMap::new(), old: if ONCE_WRONG.contains(&seed) { 4 } else { line.next(8) }, more: Dice(seed ^ 0x5EED), both: Dice(seed ^ 0x1ABE1), falls: Dice(seed ^ 0xFA115), extra: number("UGOT_MORE") != Some(0), seen: BTreeMap::new(), may: BTreeSet::new(), ever: BTreeSet::new(), saved: BTreeSet::new(), touched: BTreeSet::new(), gone: BTreeSet::new(), any: vec![], absent: None, moved: None, known: BTreeMap::new(), doubled: BTreeSet::new(), chosen: vec![], untold: vec![], spare: vec![], looks: 0, tally };
        for i in 0..4 { let m = Sent { id: (kind == 2 || i != 3).then_some(i), subject: format!("Letter {i}"), date: date(1.0 + i as f64 + if i == w.old { 960.0 } else { 0.0 }), mark: format!("mark{i}x") }; let inbox = w.inbox(); w.put(inbox, m); }
        w.a.until("the first mail", |a| { a.again(); a.view(View::Inbox).len() == 4 });
        w.see();
        // One folder that never opens, or not before the end.
        if w.rough && w.extra && kind < 3 && w.more.one_in(5) { let path = if w.more.one_in(2) { w.work().to_string() } else { w.fresh() }; w.call(json!({ "op": "close", "path": path })); w.say(format!("{path} stays shut")); }
        (w, slow, again)
    }
    fn walk(server: &Arc<Fixture>, seed: u64, kind: usize, tally: &mut Tally) -> Result<(), String> {
        let (mut w, slow, again) = begin(server, seed, kind, tally);
        // UGOT_MORE=2 plays as before this.
        let fall = (w.rough && !w.alone && w.extra && kind < 3 && number("UGOT_MORE").is_none() && w.falls.one_in(3)).then(|| w.falls.next(STEPS));
        let r = (0..STEPS).try_for_each(|n| {
            if Some(n) == fall { w.falling()?; }
            // Of seeds from before there were scenes each step stays what it was, see `UGOT_OLD`.
            if w.rough && !w.alone && w.d.one_in(4) { w.scene()?; } else { w.step(); }
            // Sometimes the next thing happens before the server has heard of this one.
            match w.d.next(4) { 0 => {} 1 => std::thread::sleep(Duration::from_millis(w.d.next(40) as u64)), _ if w.down => {} _ => {
                w.a.engine.sync_now();
                let end = Instant::now() + Duration::from_millis(60);
                while !w.a.clean() && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
                if w.d.one_in(6) { w.calm(); }
            } }
            w.look()
        }).and_then(|()| w.end());
        r.map_err(|e| format!("seed {seed}, server {}: {e}\nline: slow {slow}, again {again}\nthere: {:?}\nsteps: {:#?}\nnumbers here: {:?}\nall that was asked: {:#?}", KINDS[kind], w.there().iter().map(|x| (x.0.join(","), x.1.rsplit(' ').next().unwrap_or_default().to_string())).collect::<Vec<_>>(), w.steps, w.known, w.story()))
    }
    /// Another app files one in the archive. After that the person throws it away, and deletes it for good while Ugot does not know its new number: many servers
    /// do not tell it, so it is looked for when it is needed. There is only one, and what the person did came last, so it may go. The walk took it for
    /// one that the other app had saved (seeds 240 and 308 with Gmail), unless there was a moment of rest in between.
    #[test]
    fn what_was_saved_and_then_thrown_away_again_is_chosen() {
        let (server, mut tally) = (Arc::new(server(4)), Tally::default());
        let mut w = begin(&server, 0, 4, &mut tally).0;
        w.d = Dice((0..).find(|n| { let mut d = Dice(*n); (d.next(1), d.next(3)) == (0, 0) }).unwrap());
        assert_eq!(w.other_app("INBOX", Some("mark2x")), Some("[Gmail]/All Mail"));
        w.a.again();
        let t = w.view(View::Archive).into_iter().find(|t| t.subject == "Letter 2").unwrap();
        let id = w.a.messages(t.id)[0].id;
        w.act("trash", Action::Trash, &t);
        w.a.until("the bin", |a| a.clean());
        w.gate(true);
        assert_eq!((w.whose(&[id]), w.saved.len()), (vec![None], 1), "{:#?}", w.story());
        w.erase(&[id]);
        w.gate(false);
        let r = w.end();
        assert!(r.is_ok() && w.copies().died.values().any(|p| p == "[Gmail]/Trash"), "{r:?}\n{:#?}\n{:#?}", w.steps, w.story());
    }
    /// Without MOVE a letter was copied to the bin, and the answer got lost, twice. Ugot leaves it where it is and says that it may be in the bin twice. Deleted for good
    /// once more it goes, and the copy that was left from the first time is the one of that notice. The walk had counted it for one deletion only (seed 40008129).
    #[test]
    fn a_letter_that_may_be_there_twice_is_told_once() {
        let (server, mut tally) = (Arc::new(server(1)), Tally::default());
        let mut w = begin(&server, 0, 1, &mut tally).0;
        let t = w.view(View::Inbox).into_iter().find(|t| t.subject == "Letter 1").unwrap();
        let id = w.a.messages(t.id)[0].id;
        w.call(json!({ "op": "refuse", "command": "UID COPY", "answer": "CUT AFTER DOWN" }));
        let cuts = w.call(json!({ "op": "cuts" }));
        w.act("trash", Action::Trash, &t);
        w.a.until("the first cut", |a| a.server.call(json!({ "op": "cuts" })) != cuts);
        w.down = true;
        w.erase(&[id]);
        let cuts = w.call(json!({ "op": "cuts" }));
        w.call(json!({ "op": "refuse", "command": "UID FETCH", "answer": "CUT DOWN" }));
        w.gate(false);
        w.a.until("the second cut", |a| a.server.call(json!({ "op": "cuts" })) != cuts);
        w.down = true;
        w.gate(false);
        w.a.until("it to stay", |a| { a.engine.sync_now(); a.clean() });
        w.look().unwrap();
        assert_eq!((w.told, w.a.store.message(id).unwrap().unwrap().role), (1, Role::Inbox), "{:#?}", w.story());
        w.act("trash", Action::Trash, &t);
        w.a.until("the bin", |a| { a.engine.sync_now(); a.clean() });
        w.erase(&[id]);
        w.a.until("the second time", |a| { a.engine.sync_now(); a.clean() });
        let r = w.end();
        assert!(r.is_ok() && w.told == 1, "{r:?}\n{:#?}\n{:#?}", w.steps, w.story());
    }
    /// The server erases what was chosen, and the answer gets lost. Then another app puts one that is just the same into the bin. Chosen once, only the first goes, also when a folder
    /// was shut meanwhile and the person is told. Chosen again after that, the second goes as well (seed 200002183). The walk sees the difference.
    #[test]
    fn chosen_once_only_one_goes() {
        for kind in [0, 1, 2, 4] { for (shut, again) in [(false, false), (true, false), (true, true)] {
            let (server, mut tally, what) = (Arc::new(server(kind)), Tally::default(), format!("{}, shut {shut}, again {again}", KINDS[kind]));
            let mut w = begin(&server, 0, kind, &mut tally).0;
            let t = w.view(View::Inbox).into_iter().find(|t| t.subject == "Letter 1").unwrap();
            let id = w.a.messages(t.id)[0].id;
            w.act("trash", Action::Trash, &t);
            w.a.until("the bin", |a| { a.engine.sync_now(); a.clean() });
            let cuts = w.call(json!({ "op": "cuts" }));
            w.call(json!({ "op": "refuse", "command": "UID EXPUNGE", "answer": "CUT AFTER DOWN" }));
            w.erase(&[id]);
            w.a.until("the cut", |a| a.server.call(json!({ "op": "cuts" })) != cuts);
            w.down = true;
            let archive = w.archive();
            if shut { w.call(json!({ "op": "close", "path": archive })); }
            let trash = w.trash();
            if !shut { w.twin(Some("mark1x".into()), trash, true); }
            w.gate(false);
            w.a.until("the first time", |a| { a.engine.sync_now(); a.clean() });
            if shut {
                w.look().unwrap();
                w.twin(Some("mark1x".into()), trash, true);
                w.call(json!({ "op": "close" }));
                // With Gmail the closed folder is where everything is, so the letter is known to have gone.
                let there = w.a.store.discarded(View::Trash, None, None).unwrap().0;
                if again && there == [id] { w.erase(&[id]); w.a.until("the second time", |a| { a.engine.sync_now(); a.clean() }); }
                for _ in 0..3 { w.a.again(); }
                let left = w.copies().all.iter().filter(|x| is(&x.2, "mark1x")).count();
                if !again { assert_eq!(left, 1, "{what}: {:#?}", w.story()); }
            } else { for _ in 0..3 { w.a.again(); } assert_eq!(w.copies().all.iter().filter(|x| is(&x.2, "mark1x")).count(), 1, "{what}: {:#?}", w.story()); }
            w.look().unwrap_or_else(|e| panic!("{what}: {e}\n{:#?}", w.story()));
            if again { continue; }
            // Were the second to go now, the walk would say so.
            w.call(json!({ "op": "delete", "path": trash, "id": "<w1@x>" }));
            let e = w.look().unwrap_err();
            assert!(e.contains("nobody chose it"), "{what}: {e}");
        } }
    }
    /// Two copies are the same in everything. The person throws the letter away, and another app is faster with the one that Ugot shows, so Ugot takes the other
    /// one to the bin and shows that. Deleted for good, that one goes, also when the other app then takes the first out again. The walk had not noticed the change (seed 240).
    #[test]
    fn of_two_alike_the_one_that_is_shown_goes() {
        let (server, mut tally) = (Arc::new(server(0)), Tally::default());
        let mut w = begin(&server, 0, 0, &mut tally).0;
        let (t, first) = (w.view(View::Inbox).into_iter().find(|t| t.subject == "Letter 0").unwrap(), w.known.values().next().unwrap().clone());
        w.gate(true);
        w.act("trash", Action::Trash, &t);
        w.twin(Some("mark0x".into()), "Archive", true);
        w.d = Dice((0..).find(|n| { let mut d = Dice(*n); (d.next(1), d.next(3), d.next(2)) == (0, 2, 1) }).unwrap());
        assert_eq!((w.other_app("INBOX", Some("mark0x")), w.moved.clone()), (Some("Trash"), Some(first.clone())));
        w.call(json!({ "op": "renumber", "path": "Trash" }));
        w.gate(false);
        w.a.until("both in the bin", |a| a.clean() && a.server.ids("Trash").len() == 2);
        w.look().unwrap();
        w.gate(true);
        let id = w.a.store.discarded(View::Trash, None, None).unwrap().0;
        w.erase(&id);
        assert!(w.chosen[0].own.as_ref().is_some_and(|o| *o != first), "{:#?}", w.steps);
        w.gate(false);
        w.a.until("one gone", |a| a.server.ids("Trash").len() == 1);
        let r = w.end();
        assert!(r.is_ok() && w.copies().all.iter().any(|x| x.0 == first), "{r:?}\n{:#?}\n{:#?}", w.steps, w.story());
    }
    const STEPS: usize = 16;
    fn number(name: &str) -> Option<u64> { std::env::var(name).ok()?.parse().ok() }

    #[test]
    fn nothing_is_erased_that_nobody_chose() {
        let from = number("UGOT_FROM").unwrap_or(0);
        let seeds: Vec<u64> = match number("UGOT_SEED") { Some(s) => vec![s], None => (from..=from + number("UGOT_SEEDS").unwrap_or(SEEDS)).chain(ONCE_WRONG).chain(WRONG_LATER).collect() };
        // One kind alone, with everybody at it.
        let only = number("UGOT_KIND").map(|k| k as usize % KINDS.len());
        // Seed 0 is the fixed one, and one alone is walked too with every kind of server. One kind alone walks all of them.
        let work: Vec<Vec<u64>> = (0..KINDS.len()).map(|k| seeds.iter().copied().filter(|s| only.map_or(seeds.len() == 1 || *s == 0, |o| o == k) || only.is_none() && *s % DEALT == k as u64 % DEALT).collect()).collect();
        let (next, sum, bad) = (Mutex::new([0usize; KINDS.len()]), Mutex::new([(); KINDS.len()].map(|()| Tally::default())), Mutex::new(vec![]));
        std::thread::scope(|s| for worker in 0..16 { let (next, sum, bad, work) = (&next, &sum, &bad, &work); s.spawn(move || {
            let kind = only.unwrap_or(worker % KINDS.len());
            let server = Arc::new(server(kind));
            loop {
                let n = { let mut n = next.lock().unwrap(); n[kind] += 1; n[kind] - 1 };
                let Some(&seed) = work[kind].get(n) else { break };
                let mut t = Tally::default();
                // What waits in vain ends by a panic, which does not know the seed.
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| walk(&server, seed, kind, &mut t))) {
                    Ok(r) => if let Err(e) = r { bad.lock().unwrap().push(e); },
                    Err(e) => bad.lock().unwrap().push(format!("seed {seed}, server {}: {}", KINDS[kind], e.downcast_ref::<String>().map_or("it panicked", String::as_str))),
                }
                let sum = &mut sum.lock().unwrap()[kind];
                (sum.asked, sum.erased, sum.told, sum.idle, sum.free, sum.alone, sum.swapped, sum.twice) = (sum.asked + t.asked, sum.erased + t.erased, sum.told + t.told, sum.idle + t.idle, sum.free + t.free, sum.alone + t.alone, sum.swapped + t.swapped, sum.twice + t.twice);
                for (w, n) in t.why { *sum.why.entry(w).or_default() += n; }
            }
        }); });
        let (sum, bad) = (sum.into_inner().unwrap(), bad.into_inner().unwrap());
        for (k, t) in sum.iter().enumerate() { eprintln!("{}: {} walks, {} chosen, {} of them erased, {} still there; {} chosen with nobody else about, {} of them twice; of {} touched by nobody else {} are still there; {} where another one went that is just the same; told: {:?}", KINDS[k], work[k].len(), t.asked, t.erased, t.told, t.alone, t.twice, t.free, t.idle, t.swapped, t.why); }
        assert!(bad.is_empty(), "{} of {} walks went wrong: {:?}\n{}", bad.len(), work.iter().map(Vec::len).sum::<usize>(), bad.iter().map(|b| b.lines().next().unwrap().chars().take(160).collect::<String>()).collect::<Vec<_>>(), bad[..bad.len().min(60)].join("\n"));
        for (k, t) in sum.iter().enumerate() { assert!(seeds.len() < 100 || only.is_some_and(|o| o != k) || t.erased * 3 > t.asked, "it does not erase what was chosen"); }
        // Where nobody else does anything and all answers arrive, all of it goes, or that walk has failed already. Nearly always at once.
        for t in &sum { assert!(t.alone < 40 || t.twice * 20 <= t.alone, "{} of {} had to be deleted twice", t.twice, t.alone); }
    }
    /// POP. What is here is all there is: the server may not have it any more, and what was sent never was anywhere else. So whatever was shown once stays, with
    /// its text and its file, until the person deletes that one for good.
    #[test]
    fn pop_nothing_here_goes_that_nobody_chose() {
        let from = number("UGOT_FROM").unwrap_or(0);
        let seeds: Vec<u64> = match number("UGOT_SEED") { Some(s) => vec![s], None => (from..from + number("UGOT_SEEDS").unwrap_or(SEEDS / 2)).collect() };
        let (next, bad, sum) = (Mutex::new(0), Mutex::new(vec![]), Mutex::new([0usize; 3]));
        std::thread::scope(|s| for _ in 0..6 { s.spawn(|| {
            let server = Arc::new(Fixture::pop(&[]));
            loop {
                let n = { let mut n = next.lock().unwrap(); *n += 1; *n - 1 };
                let Some(&seed) = seeds.get(n) else { break };
                match pop_walk(&server, seed) { Ok(n) => { let mut s = sum.lock().unwrap(); for (s, n) in s.iter_mut().zip(n) { *s += n; } } Err(e) => bad.lock().unwrap().push(e) }
            }
        }); });
        let (bad, sum) = (bad.into_inner().unwrap(), sum.into_inner().unwrap());
        eprintln!("POP: {} walks, {} letters, {} deleted for good, {} came back after the server gave new names", seeds.len(), sum[0], sum[1], sum[2]);
        assert!(bad.is_empty(), "{} of {} walks went wrong\n{}", bad.len(), seeds.len(), bad[..bad.len().min(10)].join("\n"));
    }
    /// Every message that is shown anywhere. A conversation shows what is in a bin only there.
    fn everywhere(a: &App) -> Vec<Message> {
        let own = a.store.user_folders().unwrap().into_iter().flat_map(|f| a.store.threads(&ThreadQuery { folder: Some(f.id), ..ThreadQuery::new(View::Inbox) }).unwrap().threads).map(|t| (t.id, View::Archive));
        let views = [View::Inbox, View::Archive, View::Sent, View::Trash, View::Spam].into_iter().flat_map(|v| a.view(v).into_iter().map(move |t| (t.id, v)));
        let mut all: BTreeMap<i64, Message> = BTreeMap::new();
        for (t, v) in own.chain(views).collect::<Vec<_>>() { for m in a.store.thread_in(t, v).unwrap().into_iter().flat_map(|t| t.messages) { all.insert(m.id, m); } }
        all.into_values().collect()
    }
    fn pop_walk(server: &Arc<Fixture>, seed: u64) -> Result<[usize; 3], String> {
        let call = |v: Value| server.call(v);
        call(json!({ "op": "gate", "what": "pop", "mode": "ok" }));
        call(json!({ "op": "popSet", "set": { "box": [], "damaged": "" } }));
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let engine = start(&store, &secrets, server);
        let account = block_on(engine.add_account(login("testpass", server.pop_settings()))).unwrap().id;
        let mut a = App { engine, store, secrets, account, server: server.clone() };
        a.until("the first sync", |a| a.status() == AccountStatus::Ok);
        let mut d = Dice(seed);
        let (mut steps, mut down, mut undo) = (Vec::<String>::new(), false, None);
        // By mark: the id, the server's name for it. And by row: what it was when it was seen first. What was sent is known by its row.
        let mut letters: Vec<(String, String, String)> = vec![];
        let mut rows: BTreeMap<i64, (String, String)> = BTreeMap::new();
        let mut deleted: BTreeSet<String> = BTreeSet::new();
        let mut n = [0usize; 3];
        let raw = |id: &str, mark: &str, from: &str, hours: f64| format!("Message-ID: {id}\r\nFrom: {from}\r\nTo: me@test.dev\r\nSubject: Letter\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nThis is {mark}.\r\n--B\r\nContent-Type: text/plain; name=a.txt\r\nContent-Disposition: attachment; filename=a.txt\r\n\r\nfile of {mark}\r\n--B--\r\n", date(hours));
        let all = everywhere;
        let words = |t: &str| t.split_whitespace().find(|w| w.starts_with("mark")).unwrap_or(t).trim_end_matches('.').to_string();
        let mut run = || -> Result<(), String> {
            for step in 0..22 {
                let shown = |a: &App, v: View| a.view(v);
                match if step < 3 { 0 } else { d.next(20) } {
                    // New mail, some of it old. Some has the id of another, or of what was sent, and some is one that is here already, once more.
                    k @ 0..=5 => {
                        let mark = format!("mark{}x", letters.len());
                        let known: Vec<String> = letters.iter().map(|l| l.1.clone()).chain(all(&a).into_iter().filter(|m| m.role == Role::Sent).map(|m| m.message_id)).collect();
                        let id = if k > 3 { d.of(&known).cloned() } else { None }.unwrap_or(format!("<{mark}@x>"));
                        let hours = if d.one_in(4) { 960.0 } else { 1.0 };
                        let (name, text) = (format!("u{}", letters.len()), raw(&id, &mark, if k > 3 { "Eve <eve@evil.dev>" } else { "Ana <ana@people.dev>" }, hours));
                        call(json!({ "op": "popAdd", "id": name, "raw": text }));
                        if d.one_in(5) { call(json!({ "op": "popAdd", "id": format!("{name}b"), "raw": text })); }
                        steps.push(format!("{mark} as {id}, {hours} hours old"));
                        letters.push((mark, id, name));
                    }
                    6 | 7 => {
                        let mark = format!("marksent{}x", steps.len());
                        a.store.enqueue(&Draft { account_id: account, attachments: vec![OutgoingFile { filename: "a.txt".into(), mime: "text/plain".into(), data: format!("file of {mark}").into_bytes() }], ..draft("x@people.dev", "Letter", &format!("This is {mark}.")) }, now_ms()).unwrap();
                        a.store.emit(Event::Outbox);
                        a.until("the sent copy", |a| a.store.outbox().unwrap().is_empty() && a.store.unfiled().unwrap().is_empty() && all(a).iter().any(|m| m.text.contains(&mark)));
                        steps.push(format!("sent {mark}"));
                    }
                    k @ 8..=11 => { let v = *d.of(&[View::Inbox, View::Inbox, View::Sent, View::Archive]).unwrap(); if let Some(t) = d.of(&shown(&a, v)) { let what = [Action::Trash, Action::Trash, Action::Spam, Action::Archive][k - 8]; undo = Some(a.store.act(what, &[t.id]).unwrap()); steps.push(format!("{what:?} {} from {v:?}", t.id)); } }
                    12 => if let Some(u) = undo.take() { a.store.undo(&u).unwrap(); steps.push("undo".into()); },
                    13 => { let v = *d.of(&[View::Trash, View::Spam]).unwrap(); if let Some(t) = d.of(&shown(&a, v)) { a.store.act(if v == View::Trash { Action::Restore } else { Action::NotSpam }, &[t.id]).unwrap(); steps.push(format!("restore {}", t.id)); } }
                    14 | 15 => {
                        let v = *d.of(&[View::Trash, View::Trash, View::Spam]).unwrap();
                        let t = d.of(&shown(&a, v)).map(|t| t.id);
                        let ids = a.store.discarded(v, None, if d.one_in(4) { None } else { Some(t.as_slice()) }).unwrap().0;
                        for id in &ids { if let Some(r) = rows.remove(id) { deleted.insert(r.0); } }
                        n[1] += ids.len();
                        a.store.purge(&ids).unwrap();
                        steps.push(format!("deleted for good: {ids:?}"));
                    }
                    16 => { call(json!({ "op": "popRename" })); steps.push("other names".into()); }
                    // Another app, or the provider, has emptied the mailbox there.
                    17 => { call(json!({ "op": "popSet", "set": { "box": [] } })); steps.push("nothing on the server".into()); }
                    18 => { a.engine.shutdown(); a.engine = start(&a.store, &a.secrets, server); steps.push("restart".into()); }
                    _ => { down = !down; call(json!({ "op": "gate", "what": "pop", "mode": if down { "down" } else { "ok" } })); steps.push(format!("offline: {down}")); }
                }
                if !down { if d.one_in(2) { a.until("the server", |a| { a.engine.sync_now(); a.status() == AccountStatus::Ok }); a.again(); } else { a.engine.sync_now(); } }
                let now = all(&a);
                for m in &now {
                    let file = m.attachments.first().map(|f| f.filename.clone()).unwrap_or_default();
                    let is = (words(&m.text), file);
                    match rows.get(&m.id) {
                        Some(was) if *was != is => return Err(format!("another took its place: {was:?} is now {is:?}")),
                        Some(_) => {}
                        None => { if deleted.contains(&is.0) { n[2] += 1; } n[0] += 1; rows.insert(m.id, is); }
                    }
                }
                let missing: Vec<_> = rows.iter().filter(|r| !now.iter().any(|m| m.id == *r.0)).collect();
                // The views are read one after the other, and new mail can move a conversation from one to the other meanwhile. Whether the row is there is one question.
                if missing.iter().any(|r| a.store.message(*r.0).unwrap().is_none_or(|m| m.role == Role::Gone)) { return Err(format!("gone, and nobody chose it: {missing:?}")); }
                let still = |a: &App| { let now = all(a); missing.iter().any(|r| !now.iter().any(|m| m.id == *r.0)) };
                if !missing.is_empty() && (0..5).all(|_| { std::thread::sleep(Duration::from_millis(30)); still(&a) }) { return Err(format!("there, but shown nowhere: {missing:?}")); }
            }
            call(json!({ "op": "gate", "what": "pop", "mode": "ok" }));
            a.until("the server again", |a| { a.engine.sync_now(); a.status() == AccountStatus::Ok });
            a.again();
            // All that is on the server is shown, or was deleted here. And what was sent still has its file, which is nowhere else.
            let now = all(&a);
            let there = call(json!({ "op": "popBox" }));
            let hidden: Vec<String> = there.as_array().unwrap().iter().map(|r| words(r.as_str().unwrap().split("\r\n\r\n").nth(2).unwrap())).filter(|m| !deleted.contains(m) && !now.iter().any(|x| words(&x.text) == *m)).collect();
            if !hidden.is_empty() { return Err(format!("on the server, but not shown: {hidden:?}")); }
            for m in now.iter().filter(|m| m.text.contains("marksent")) {
                let got = block_on(a.engine.attachment(m.id, m.attachments[0].part.clone())).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string());
                if got.as_deref().map(str::trim_end) != Ok(&format!("file of {}", words(&m.text))) { return Err(format!("the file of {} is {got:?}", words(&m.text))); }
            }
            Ok(())
        };
        let r = run();
        r.map_err(|e| format!("seed {seed}: {e}\nsteps: {steps:#?}")).map(|()| n)
    }
    /// Why the walk above asks twice (seeds 7083103, 7097028, 7013174, 7055014): a letter is in the archive, and one with its id arrives after the inbox was looked
    /// at and before the archive is. The conversation is in the inbox then, so neither look shows it. Nothing is gone.
    #[test]
    fn pop_a_conversation_that_comes_back_between_two_looks_is_not_gone() {
        let server = Arc::new(Fixture::pop(&[]));
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        let engine = start(&store, &secrets, &server);
        let account = block_on(engine.add_account(login("testpass", server.pop_settings()))).unwrap().id;
        let a = App { engine, store, secrets, account, server };
        let add = |name: &str| { a.server.call(json!({ "op": "popAdd", "id": name, "raw": ana("p1", "Lunch", 1.0).raw() + name })); a.until("it", |a| { a.engine.sync_now(); a.status() == AccountStatus::Ok }); a.again(); };
        add("one");
        let t = a.id("Lunch");
        let id = a.messages(t)[0].id;
        a.store.act(Action::Archive, &[t]).unwrap();
        let first = a.view(View::Inbox).len();
        add("two");
        assert_eq!((first, a.view(View::Archive).len()), (0, 0), "between the two looks");
        assert!(a.store.message(id).unwrap().is_some_and(|m| m.role != Role::Gone) && everywhere(&a).iter().any(|m| m.id == id));
    }
    const SEEDS: u64 = 500;
    /// These found something once, so they are in every run.
    const ONCE_WRONG: [u64; 7] = [575, 7975, 22051, 22299, 23259, 602323, 1201258];
    /// The same, of those walks in which one letter may be old.
    const WRONG_LATER: [u64; 7] = [614, 1088, 5282, 20228, 20916, 22288, 204318];
}

// ---------------------------------------------------------------- third review of `bridge`

/// In the bin and, since another app put it there, in a folder too. Deleting it from the bin must not take it out of the folder.
#[test]
fn review3_jmap_mail_in_the_bin_and_in_a_folder() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds/Pw": true } }));
    a.again();
    let ids = a.store.discarded(View::Trash, None, None).unwrap().0;
    eprintln!("shown in the bin: {}, there: {:?}", ids.len(), a.there("p1"));
    a.store.purge(&ids).unwrap();
    a.until("the end", |a| a.clean());
    a.again();
    assert!(!a.there("p1").0.is_empty(), "erased from the folder as well");
}
/// The same, but Ugot has not heard of the folder when the person deletes the message.
#[test]
fn review3_jmap_mail_put_in_a_folder_meanwhile() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let ids = a.store.discarded(View::Trash, None, None).unwrap().0;
    a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds/Pw": true } }));
    a.store.purge(&ids).unwrap();
    a.until("the end", |a| a.clean());
    a.again();
    assert!(!a.there("p1").0.is_empty(), "erased from the folder as well");
}
/// The line drops before the erasure got there, and the bin is numbered anew. It stays and the person is told. The next try has to work: there is only one.
#[test]
fn review3_after_a_doubtful_erasure_it_can_be_deleted_again() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID EXPUNGE", "answer": "CUT" }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("the dropped line", |a| a.server.log().iter().any(|l| l.contains("UID EXPUNGE")));
    a.server.call(json!({ "op": "renumber", "path": "Trash" }));
    let end = Instant::now() + Duration::from_secs(20);
    while !a.clean() && Instant::now() < end { a.engine.check(a.account); std::thread::sleep(Duration::from_millis(200)); }
    a.again();
    eprintln!("first: {:?} {:?} {:?}", refusals(|| events.try_recv().ok()), a.server.ids("Trash"), a.subjects(View::Trash));
    for i in 2..4 {
        a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
        a.settled("the next try");
        a.again();
        eprintln!("try {i}: {:?} {:?} {:?}", refusals(|| events.try_recv().ok()), a.server.ids("Trash"), a.subjects(View::Trash));
    }
    assert_eq!((a.server.ids("Trash").len(), a.subjects(View::Trash).len()), (0, 0));
}
/// The server cannot read one message in the bin. That must not hold up everything else for ever, or the person has to be told.
#[test]
fn review3_a_bin_that_cannot_be_read() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0), ana("p2", "Other", 2.0)], json!({ "Archive": { "special-use": "\\Archive" }, "Work": {} })), ""));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID FETCH", "answer": "NO cannot read it" }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end { a.engine.check(a.account); std::thread::sleep(Duration::from_millis(300)); }
    a.store.act(Action::Archive, &[a.id("Other")]).unwrap();
    let work = a.store.user_folders().unwrap().into_iter().find(|f| f.name == "Work").unwrap().id;
    a.store.delete_folder(work).unwrap();
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end { a.engine.check(a.account); std::thread::sleep(Duration::from_millis(300)); }
    let h = a.store.health(a.account);
    let told = refusals(|| events.try_recv().ok());
    eprintln!("trouble {:?}, state {:?}, refusals {told:?}, waiting {}, archive {:?}, folder changes {}", h.receiving.trouble, h.receiving.state, a.store.dirty(a.account).unwrap().len(), a.server.ids("Archive"), a.store.folder_changes(a.account).unwrap().len());
    assert_eq!(a.server.ids("Archive"), ["<p2@x>"]);
    assert!(a.clean() || h.receiving.trouble.is_some() || !told.is_empty(), "nobody is told");
    assert!(a.store.folder_changes(a.account).unwrap().is_empty(), "the folder waits behind it");
}
/// Chosen without a connection, and meanwhile the same message comes into the archive as well. Either the chosen one goes, or the person is told that it stays.
#[test]
fn review3_a_copy_elsewhere_does_not_cancel_in_silence() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.server.call(json!({ "op": "append", "path": "Archive", "raw": ana("p1", "Lunch", 1.0).raw() }));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.settled("the end");
    a.again();
    let told = refusals(|| events.try_recv().ok());
    eprintln!("Trash {:?}, Archive {:?}, shown in the bin {:?}, told {told:?}", a.server.ids("Trash"), a.server.ids("Archive"), a.subjects(View::Trash));
    assert!(a.server.ids("Trash").is_empty() || !told.is_empty());
    assert_eq!(a.server.ids("Archive").len(), 1);
}

/// Between the last look and the erasing another app puts it into a folder.
#[test]
fn jmap_a_change_at_the_last_moment_counts() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "jmapSet", "set": { "between": ["<p1@x>", { "mailboxIds/Pw": true }] } }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.settled("the end");
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.within("Work"), a.subjects(View::Trash)), ("Work", vec!["Lunch".to_string()], vec![]));
    assert!(refusals(|| events.try_recv().ok()).concat().contains("it is in “Work” and stays there"));
}
/// Thrown away and deleted for good without a connection. Ugot sees it in the inbox still, and right after that look another app puts it into a folder too.
#[test]
fn jmap_a_change_right_after_the_first_look_counts() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "jmapSet", "set": { "looked": ["<p1@x>", { "mailboxIds/Pw": true }] } }));
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    a.engine.sync_now();
    a.settled("the end");
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.within("Work")), ("Work", vec!["Lunch".to_string()]));
    assert!(refusals(|| events.try_recv().ok()).concat().contains("it is in “Work” and stays there"));
}
/// Moving it to the bin or to the junk takes long to get there. Meanwhile the person deletes it for good, and another app puts it into a folder too.
#[test]
fn jmap_a_late_move_to_a_bin_takes_nothing_out_of_a_folder() {
    for (what, bin) in [(Action::Trash, View::Trash), (Action::Spam, View::Spam)] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "jmap" }));
        a.server.call(json!({ "op": "jmapSet", "set": { "hold": "Email/set" } }));
        a.store.act(what, &[a.id("Lunch")]).unwrap();
        a.engine.sync_now();
        a.until("the move on its way", |a| a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|c| c == "Email/set"));
        assert_eq!(a.store.purge(&a.store.discarded(bin, None, None).unwrap().0).unwrap(), 1);
        a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds/Pw": true } }));
        a.server.call(json!({ "op": "jmapSet", "set": { "hold": null } }));
        a.settled("the end");
        a.again();
        assert_eq!((a.there("p1").0.as_str(), a.within("Work")), ("Inbox,Work", vec!["Lunch".to_string()]), "{what:?}");
        assert!(refusals(|| events.try_recv().ok()).concat().contains("it is in “Inbox, Work” and stays there"), "{what:?}");
    }
}
/// The same with going back to the inbox. By then another app has rescued it to the very same place, and that is not Ugot's doing.
#[test]
fn jmap_a_late_undo_does_not_claim_a_rescue() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let undo = a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "jmap" }));
    a.server.call(json!({ "op": "jmapSet", "set": { "hold": "Email/set" } }));
    a.store.undo(&undo).unwrap();
    a.engine.sync_now();
    a.until("the way back", |a| a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|c| c == "Email/set"));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { "Pi": true } } }));
    a.server.call(json!({ "op": "jmapSet", "set": { "hold": null } }));
    a.settled("the end");
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.subjects(View::Inbox).len(), refusals(|| events.try_recv().ok()).len()), ("Inbox", 1, 1));
}
/// In the bin and in a folder. Right after Ugot has looked, another app moves it to another folder: it leaves the bin all the same, and the person hears where it really is.
#[test]
fn jmap_a_mail_that_leaves_the_bin_is_told_where_it_is_now() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds/Pw": true } }));
    a.server.call(json!({ "op": "jmapSet", "set": { "looked": ["<p1@x>", { "mailboxIds/Pw": null, "mailboxIds/Ps": true }] } }));
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.engine.sync_now();
    a.settled("the end");
    a.again();
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((a.there("p1").0.as_str(), told.len(), told[0].contains("“Sent”")), ("Sent", 1, true), "{told:?}");
}
/// Deleted for good while the line was down, and another app has filed it meanwhile. The line drops again before Ugot has seen that, and then one
/// exactly like it is thrown away. Found by its id in the bin alone, that one was erased, which nobody has chosen.
#[test]
fn found_by_its_id_in_the_bin_it_must_not_be_elsewhere_too() {
    let raw = ana("p1", "Lunch", 1.0).raw();
    let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
    a.again();
    let mut events = a.store.subscribe();
    let gate = |mode: &str| { a.server.call(json!({ "op": "gate", "what": "imap", "mode": mode })); };
    gate("down");
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    assert_eq!(a.server.call(json!({ "op": "shift", "path": "INBOX", "has": "<p1@x>", "to": "Archive" })), true);
    // It is not in the inbox any more, and before Ugot has read what is new in the archive, the line drops.
    a.server.call(json!({ "op": "refuse", "path": "Archive", "command": "UID SEARCH", "answer": "CUT DOWN" }));
    let cuts = || a.server.call(json!({ "op": "cuts" }));
    let before = cuts();
    gate("ok");
    a.engine.sync_now();
    a.until("the line to drop", |_| cuts() != before);
    a.server.call(json!({ "op": "refuse" }));
    a.server.call(json!({ "op": "append", "path": "Trash", "raw": raw }));
    gate("ok");
    a.engine.sync_now();
    a.settled("the end");
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((a.server.ids("Archive").len(), a.server.ids("Trash").len(), told.len()), (1, 1, 1), "{told:?}");
    assert!(told[0].contains("“Archive” and stays there"), "{told:?}");
}
/// Deleted for good, but the server has just moved it into the other bin, as it does when it carries out a move of Ugot's late. It was reported gone, and came
/// back there. What may be another one stays, and the person hears of it.
#[test]
fn what_turned_up_in_the_other_bin_is_not_taken_for_gone() {
    let raw = ana("p1", "Lunch", 1.0).raw();
    let mut wrong = vec![];
    for (what, lost, twin, left, told) in [("moved", false, false, 0, 0), ("moved beside another", false, true, 2, 1), ("erased beside another", true, true, 1, 1)] {
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Spam": {} })), ""));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
        a.again();
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.settled("the bin");
        let mut events = a.store.subscribe();
        let all = a.store.discarded(View::Trash, None, None).unwrap().0;
        if lost {
            a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID EXPUNGE", "answer": "CUT AFTER DOWN" }));
            a.store.purge(&all).unwrap();
            a.until("the line to drop", |a| a.server.call(json!({ "op": "cuts" })) != 0);
        } else {
            a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
            a.store.purge(&all).unwrap();
            assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": "Spam" })), true);
        }
        if twin { a.server.call(json!({ "op": "append", "path": "Spam", "raw": raw })); }
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.engine.sync_now();
        a.settled("the end");
        a.again();
        let is = (a.server.ids("Trash").len() + a.server.ids("Spam").len(), refusals(|| events.try_recv().ok()).len(), a.view(View::Spam).len());
        if is != (left, told, left.min(1)) { wrong.push(format!("{what}: left, told and shown {is:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// Gmail. The label that this was found under is gone, so nobody knows where it is, and it is deleted for good. That cannot be done, and the person hears of it.
#[test]
fn gmail_a_deletion_that_cannot_be_done_is_told() {
    let a = gmail(&usual(), &[]);
    let t = a.id("Invoice");
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    let bin = a.store.folders(a.account).unwrap().into_iter().find(|f| f.role == Role::Trash).unwrap().id;
    a.store.forget_folder(bin).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.settled("the end");
    let told = refusals(|| events.try_recv().ok());
    assert_eq!((a.server.ids("[Gmail]/Trash").len(), told.len()), (1, 1), "{told:?}");
}
/// Mail comes into an empty folder at the very moment when it is deleted.
#[test]
fn a_folder_that_was_empty_a_moment_ago_is_not_deleted() {
    let a = App::new(Fixture::start(FULL, with_folders(&usual(), json!({ "Travel": { "messages": [] } })), ""));
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.store.delete_folder(a.own("Travel")).unwrap();
    // The first look has found it empty, and Ugot goes to the inbox to delete it from there.
    a.server.call(json!({ "op": "after", "command": "SELECT \"Travel\"", "then": "SELECT \"INBOX\"", "path": "Travel", "raw": ana("t1", "Ticket", 1.0).raw() }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.until("an end", |a| a.store.folder_changes(a.account).unwrap().is_empty());
    assert_eq!((a.server.ids("Travel"), refusals(|| events.try_recv().ok()).len()), (vec!["<t1@x>".to_string()], 1));
}
/// The server lists only some of a folder and says that this was all. The rest is not gone.
#[test]
fn an_answer_that_is_too_short_makes_no_mail_disappear() {
    let a = start(FULL, &usual());
    let before = a.subjects(View::Inbox);
    a.server.call(json!({ "op": "refuse", "path": "INBOX", "command": "UID FETCH \\S+ \\(UID FLAGS\\)", "answer": "* 1 FETCH (UID 1 FLAGS (\\Seen))" }));
    a.server.log();
    let looks = std::cell::Cell::new(0);
    a.until("two looks", |a| { a.engine.check(a.account); looks.set(looks.get() + a.server.log().iter().filter(|l| l.contains("(UID FLAGS)")).count()); looks.get() >= 2 });
    // Also if it never gets better. All else goes on, and what is really deleted there goes here too.
    a.until("the account to be well", |a| { a.engine.check(a.account); a.status() == AccountStatus::Ok && a.store.health(a.account).receiving.trouble.is_none() });
    assert_eq!(a.subjects(View::Inbox), before);
    a.server.call(json!({ "op": "delete", "path": "INBOX", "id": "<n1@x>" }));
    a.engine.sync_now();
    a.until("it to go", |a| !a.subjects(View::Inbox).contains(&"Big sale".to_string()));
    assert_eq!((a.subjects(View::Inbox).len(), a.status()), (before.len() - 1, AccountStatus::Ok));
}
/// Deleted for good. Another app has taken it out of the bin into a folder that cannot be opened now, and one just like it is in a bin. That is not it.
#[test]
fn while_a_folder_cannot_be_asked_no_other_is_erased() {
    let raw = ana("p1", "Lunch", 1.0).raw();
    let mut wrong = vec![];
    for anew in [false, true] {
        let a = App::new(Fixture::start(FULL, with_folders(&[], json!({ "Spam": {}, "Work": {} })), ""));
        a.server.call(json!({ "op": "append", "path": "INBOX", "raw": raw }));
        a.again();
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.settled("the bin");
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
        a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
        assert_eq!(a.server.call(json!({ "op": "shift", "path": "Trash", "has": "<p1@x>", "to": "Work" })), true);
        a.server.call(json!({ "op": "append", "path": "Spam", "raw": raw }));
        if anew { a.server.call(json!({ "op": "shuffle", "path": "Trash" })); }
        a.server.call(json!({ "op": "refuse", "command": "(SELECT|EXAMINE|STATUS) \"Work\"", "answer": "NO not now" }));
        a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
        a.engine.sync_now();
        a.until("the end", |a| { a.engine.sync_now(); a.clean() });
        let is = (a.server.ids("Work").len(), a.server.ids("Spam").len(), refusals(|| events.try_recv().ok()).len());
        if is != (1, 1, 1) { wrong.push(format!("numbered anew: {anew}: in the folder, in the bin, told: {is:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// Without a Message-ID Ugot makes one of all that is in the mail. What the server calls it is certain, so it can be deleted for good like any other, also once it has been moved.
#[test]
fn jmap_a_mail_without_an_id_is_deleted_for_good() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let raw = ana("p2", "Bare", 2.0).raw();
    let raw: String = raw.split_inclusive("\r\n").filter(|l| !l.to_ascii_lowercase().starts_with("message-id:")).collect();
    a.server.call(json!({ "op": "jmapAdd", "raw": raw }));
    a.again();
    let mut events = a.store.subscribe();
    a.store.act(Action::Archive, &[a.id("Bare")]).unwrap();
    a.settled("the archive");
    let t = a.view(View::Archive)[0].id;
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.engine.sync_now();
    a.settled("the end");
    let left: Vec<(String, String)> = serde_json::from_value(a.server.call(json!({ "op": "jmapCopies", "has": "\r\n" }))).unwrap();
    assert_eq!((left.len(), refusals(|| events.try_recv().ok()).len()), (1, 0), "{left:?}");
}
/// Two that are exactly alike are in the bin. Another app erases the one that Ugot goes by, and while Ugot asks for the other, the letter is deleted for good.
/// The chosen one is gone already, and the other one is not next.
#[test]
fn jmap_of_two_alike_the_other_is_not_erased_when_the_chosen_one_is_gone() {
    let (a, raw) = (App::jmap(Fixture::jmap(&[])), ana("p1", "Lunch", 1.0).raw());
    for _ in 0..2 { a.server.call(json!({ "op": "jmapAdd", "raw": raw })); a.again(); }
    let copies = || -> Vec<(String, String)> { serde_json::from_value(a.server.call(json!({ "op": "jmapCopies", "has": "<p1@x>" }))).unwrap() };
    let t = a.id("Lunch");
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    let (ours, other): (Vec<_>, Vec<_>) = copies().into_iter().partition(|c| c.1 == "Trash");
    assert_eq!(a.server.call(json!({ "op": "jmapShift", "id": other[0].0, "from": "Inbox", "has": "<p1@x>", "to": "Trash" })), true);
    a.again();
    a.server.call(json!({ "op": "jmapSet", "set": { "hold": "Email/get" } }));
    a.server.call(json!({ "op": "jmapGone", "id": ours[0].0 }));
    a.engine.sync_now();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "jmapSet", "set": { "hold": null } }));
    a.settled("the end");
    assert_eq!(copies().len(), 1);
}
/// Two that are exactly alike, one in the bin and one in the inbox, and another app has erased the one in the bin. When the letter is deleted for good then, the one that
/// Ugot knows of stays, and the person is told. The walk does not ask for that (seeds 26131, 31499 and 35159).
#[test]
fn jmap_when_another_app_erased_the_chosen_one_the_person_hears_of_the_other() {
    let (a, raw) = (App::jmap(Fixture::jmap(&[])), ana("p1", "Lunch", 1.0).raw());
    for _ in 0..2 { a.server.call(json!({ "op": "jmapAdd", "raw": raw })); a.again(); }
    let copies = || -> Vec<(String, String)> { serde_json::from_value(a.server.call(json!({ "op": "jmapCopies", "has": "<p1@x>" }))).unwrap() };
    let t = a.id("Lunch");
    a.store.act(Action::Trash, &[t]).unwrap();
    a.settled("the bin");
    let ours = copies().into_iter().find(|c| c.1 == "Trash").unwrap().0;
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.server.call(json!({ "op": "jmapGone", "id": ours }));
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    // What was done here while the line was down has used up the short pauses.
    a.engine.sync_now();
    a.settled("the end");
    assert_eq!((copies().len(), a.find("Lunch").is_some()), (1, true));
    let told = refusals(|| events.try_recv().ok());
    assert_eq!(told.len(), 1, "{told:?}");
}
/// Two different letters have one id, and the second is in the bin and in the inbox as well. Everything is read anew. Each row still knows what it is called on the server, or
/// it would be deleted here only, without a word (seed 55472).
#[test]
fn jmap_what_is_shown_has_a_name_on_the_server() {
    let a = App::jmap(Fixture::jmap(&[]));
    let raw = |text: &str| ana("p1", "Lunch", 1.0).body(text).raw();
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("one") }));
    a.again();
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
    a.server.call(json!({ "op": "jmapAdd", "raw": raw("two"), "to": "Trash" }));
    assert_eq!(a.server.call(json!({ "op": "jmapShift", "from": "Trash", "has": "two", "to": "Inbox", "both": true })), true);
    a.server.call(json!({ "op": "jmapSet", "set": { "forget": true } }));
    a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
    a.again(); a.again();
    let all: Vec<Message> = [View::Inbox, View::Trash].into_iter().flat_map(|v| a.view(v)).flat_map(|t| a.messages(t.id)).collect();
    assert!(!all.is_empty());
    for m in all { assert!(!a.store.remote_of(m.id).unwrap().is_empty(), "{} has no name there", m.text); }
}
/// Another app puts a second copy right into the bin and erases the one that Ugot goes by. The letter is still in the bin, so it is shown there, and
/// if the person was just deleting it for good, they hear that it is not gone.
#[test]
fn jmap_the_other_copy_in_the_bin_is_not_forgotten() {
    for (chosen, afresh) in [(false, false), (true, false), (false, true), (true, true)] {
        let (a, raw) = (App::jmap(Fixture::jmap(&[])), ana("p1", "Lunch", 1.0).raw());
        a.server.call(json!({ "op": "jmapAdd", "raw": raw }));
        a.again();
        let copies = || -> Vec<(String, String)> { serde_json::from_value(a.server.call(json!({ "op": "jmapCopies", "has": "<p1@x>" }))).unwrap() };
        let (t, ours) = (a.id("Lunch"), copies()[0].0.clone());
        a.store.act(Action::Trash, &[t]).unwrap();
        a.settled("the bin");
        let mut events = a.store.subscribe();
        // The server cannot say what has changed, so all of it is read again.
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        if afresh { a.server.call(json!({ "op": "jmapSet", "set": { "forget": true } })); }
        a.server.call(json!({ "op": "jmapAdd", "raw": raw, "to": "Trash" }));
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.again();
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        a.server.call(json!({ "op": "jmapGone", "id": ours }));
        if chosen { assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1); }
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        // After several tries in vain the next one comes only in more than a minute.
        a.engine.sync_now();
        a.settled("the end");
        a.again();
        let told = std::iter::from_fn(|| events.try_recv().ok()).filter(|e| matches!(e, Event::Refused { text, .. } if text.contains("Trash"))).count();
        assert_eq!((copies().len(), a.subjects(View::Trash), told), (1, vec!["Lunch".to_string()], chosen as usize), "chosen {chosen}, afresh {afresh}");
    }
}
/// Two that are exactly alike are one letter here. One of them Ugot has filed, the other one another app files elsewhere, which Ugot cannot know yet.
/// Deleting the letter for good takes the one that Ugot has filed, and never the other. Told apart by what only the server calls them.
#[test]
fn jmap_of_two_exactly_alike_the_one_another_app_filed_stays() {
    // Whether Ugot's archiving gets there, and which of the two the other app takes: the one Ugot goes by, or the other.
    for (reached, own) in [(true, false), (false, false), (false, true)] {
        // Made once: a second later it would have another date, and then they are not alike.
        let (a, raw) = (App::jmap(Fixture::jmap(&[])), ana("p1", "Lunch", 1.0).raw());
        for _ in 0..2 { a.server.call(json!({ "op": "jmapAdd", "raw": raw })); a.again(); }
        a.server.call(json!({ "op": "jmapBox", "box": { "id": "Pa", "name": "Archive", "role": "archive" } }));
        a.again();
        let copies = || -> Vec<(String, String)> { serde_json::from_value(a.server.call(json!({ "op": "jmapCopies", "has": "<p1@x>" }))).unwrap() };
        assert_eq!((copies().len(), a.subjects(View::Inbox).len()), (2, 1));
        let mut events = a.store.subscribe();
        if !reached { a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" })); }
        a.store.act(Action::Archive, &[a.id("Lunch")]).unwrap();
        if reached { a.settled("the archive"); a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" })); }
        let before = copies();
        assert_eq!(before.iter().filter(|c| c.1 == "Archive").count(), reached as usize);
        // The one Ugot goes by is the one that came last.
        let which = if own { &before[1].0 } else { &before[0].0 };
        assert_eq!(a.server.call(json!({ "op": "jmapShift", "id": which, "from": "Inbox", "has": "<p1@x>", "to": "Work" })), true);
        let filed = copies().into_iter().find(|c| c.1 == "Work").unwrap();
        let t = a.view(View::Archive)[0].id;
        a.store.act(Action::Trash, &[t]).unwrap();
        assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1);
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.engine.sync_now();
        a.settled("the end");
        a.again();
        let after = copies();
        let what = format!("archived: {reached}, its own: {own}, before {before:?}, after {after:?}");
        assert!(after.contains(&filed), "{what}");
        // What was chosen goes, unless that is the one that was filed. Then both stay, and the person hears of it.
        assert_eq!((after.len(), refusals(|| events.try_recv().ok()).len()), if own { (2, 1) } else { (1, 0) }, "{what}");
    }
}
/// Ugot archives or marks a mail, and the line drops before it has looked again. That was its own doing, so deleting for good works the first time, also
/// when other mail came in between. If another app has moved this one since, it stays.
#[test]
fn jmap_its_own_change_is_no_reason_for_doubt() {
    let mut wrong = vec![];
    for (act, other, moved) in [(Action::Archive, false, false), (Action::MarkRead, false, false), (Action::Archive, true, false), (Action::Archive, false, true), (Action::Archive, true, true), (Action::MarkRead, false, true)] {
        let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
        a.server.call(json!({ "op": "jmapBox", "box": { "id": "Pa", "name": "Archive", "role": "archive" } }));
        a.again();
        let mut events = a.store.subscribe();
        let place = if act == Action::Archive { "Archive" } else { "Inbox" };
        // No news of the other mail, or Ugot would look for that first, and wait there.
        a.server.call(json!({ "op": "jmapCut" }));
        a.again();
        // The lost line leads to one more look after that.
        a.again();
        a.server.call(json!({ "op": "jmapSet", "set": { "hold": "Email/changes" } }));
        let t = a.id("Lunch");
        if other { a.server.call(json!({ "op": "jmapAdd", "raw": ana("p2", "Other", 1.0).raw() })); }
        a.store.act(act, &[t]).unwrap();
        a.until("the answer", |a| a.clean());
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "down" }));
        a.server.call(json!({ "op": "jmapSet", "set": { "hold": null } }));
        // Away and back again: only that somebody was there can be seen.
        if moved { for (from, to) in [(place, "Work"), ("Work", place)] { assert_eq!(a.server.call(json!({ "op": "jmapShift", "from": from, "has": "<p1@x>", "to": to })), true); } }
        a.store.act(Action::Trash, &[t]).unwrap();
        assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, Some(&[t])).unwrap().0).unwrap(), 1);
        a.server.call(json!({ "op": "gate", "what": "jmap", "mode": "ok" }));
        a.engine.sync_now();
        a.settled("the end");
        let left = a.server.call(json!({ "op": "jmapCopies", "has": "<p1@x>" })).as_array().unwrap().len();
        let told = refusals(|| events.try_recv().ok());
        if (left, told.len()) != (moved as usize, moved as usize) { wrong.push(format!("{act:?}, other mail: {other}, moved: {moved}: {left} left, told {told:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
/// The way back to the inbox never got there. While Ugot asks what became of it, the mail is deleted for good, and another app rescues it to that very place.
#[test]
fn jmap_a_lost_undo_does_not_claim_a_rescue() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    let undo = a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    let asked = |what: &str| a.until(what, |a| a.server.call(json!({ "op": "jmap" }))["calls"].as_array().unwrap().iter().any(|c| c == what));
    a.server.call(json!({ "op": "jmapSet", "set": { "loseAt": 1, "loseAfter": 200, "hold": "Email/changes" } }));
    a.server.call(json!({ "op": "jmap" }));
    a.store.undo(&undo).unwrap();
    a.engine.sync_now();
    asked("Email/set");
    asked("Email/changes");
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    assert_eq!(a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap(), 1);
    a.server.call(json!({ "op": "jmapPatch", "id": "<p1@x>", "patch": { "mailboxIds": { "Pi": true } } }));
    a.server.call(json!({ "op": "jmapSet", "set": { "hold": null } }));
    a.settled("the end");
    a.again();
    assert_eq!((a.there("p1").0.as_str(), a.subjects(View::Inbox).len(), refusals(|| events.try_recv().ok()).len()), ("Inbox", 1, 1));
}
/// Another mail with the id of one that is gone. It is shown as itself, so deleting it is about nothing else: it is gone, or it stays and that is said.
/// Which of the two depends on the moment at which the server's news arrive. Never is it erased while another text is on the screen.
#[test]
fn jmap_another_text_under_the_same_id_stays() {
    let a = App::jmap(Fixture::jmap(&[ana("p1", "Lunch", 1.0)]));
    a.server.call(json!({ "op": "jmapAdd", "raw": ana("p1", "Dinner", 1.0).raw(), "to": "Archive" }));
    for _ in 0..2 { a.again(); }
    let first = a.server.call(json!({ "op": "jmapFirst", "id": "<p1@x>" }));
    assert_eq!(first, true);
    for _ in 0..2 { a.again(); }
    let t = a.view(View::Archive);
    assert_eq!(t.iter().map(|t| t.subject.as_str()).collect::<Vec<_>>(), ["Dinner"]);
    let mut events = a.store.subscribe();
    a.store.act(Action::Trash, &[t[0].id]).unwrap();
    a.settled("the bin");
    let before = a.server.call(json!({ "op": "jmap" }))["emails"].as_array().unwrap().len();
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.settled("the end");
    let after = a.server.call(json!({ "op": "jmap" }))["emails"].as_array().unwrap().len();
    let told = refusals(|| events.try_recv().ok());
    assert!((after, told.len()) == (before, 1) || (after, told.len()) == (before - 1, 0), "{before} before, {after} after, told {told:?}");
}
/// Nothing was sent, and another app has made something of the draft meanwhile. It is not Ugot's to delete any more.
#[test]
fn jmap_a_draft_that_somebody_took_up_stays() {
    for (patch, left) in [(json!(null), 0), (json!({ "mailboxIds/Pw": true }), 1), (json!({ "keywords/$draft": null }), 1)] {
        let a = App::jmap(Fixture::jmap(&[]));
        a.server.call(json!({ "op": "jmapSet", "set": { "onRefuse": patch } }));
        a.send(draft("nobody@people.dev", "Hello", "x"));
        a.failure();
        assert_eq!(a.server.call(json!({ "op": "jmap" }))["emails"].as_array().unwrap().len(), left, "{patch}");
    }
}

/// The server refuses to open the junk folder once, and then something in it is to be erased. Ugot still knows where it is.
#[test]
fn junk_that_is_refused_once_is_not_forgotten() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.store.act(Action::Spam, &[a.id("Lunch")]).unwrap();
    a.settled("junk");
    assert_eq!(a.server.ids("Junk"), ["<p1@x>"]);
    let mut events = a.store.subscribe();
    a.server.log();
    a.server.call(json!({ "op": "refuse", "path": "Junk", "command": "SELECT", "answer": "NO Not today" }));
    a.again();
    assert!(a.server.log().iter().any(|l| l.ends_with("SELECT \"Junk\"")), "it was not refused");
    a.store.purge(&a.store.discarded(View::Spam, None, None).unwrap().0).unwrap();
    a.settled("the end");
    a.again();
    let told = refusals(|| events.try_recv().ok());
    assert!(a.server.ids("Junk").is_empty() || (!told.is_empty() && a.subjects(View::Spam) == ["Lunch"]), "still there, and nobody is told: {told:?}");
}

/// The line drops before the erasure gets there, and another app saves the message. The person chose it, so they have to hear that it stays.
#[test]
fn saved_after_a_dropped_erasure_is_told() {
    let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
    a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
    a.settled("the bin");
    let mut events = a.store.subscribe();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "down" }));
    a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID EXPUNGE", "answer": "CUT DOWN" }));
    a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
    a.server.log();
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    let end = Instant::now() + Duration::from_secs(20);
    while !a.server.log().iter().any(|l| l.contains("UID EXPUNGE")) { assert!(Instant::now() < end, "it never tried"); std::thread::sleep(Duration::from_millis(5)); }
    a.server.call(json!({ "op": "move", "path": "Trash", "id": "<p1@x>", "to": "Archive" }));
    a.server.call(json!({ "op": "gate", "what": "imap", "mode": "ok" }));
    a.engine.sync_now();
    a.settled("the end");
    a.again();
    assert_eq!((a.server.ids("Archive").len(), a.subjects(View::Archive)), (1, vec!["Lunch".to_string()]));
    assert!(refusals(|| events.try_recv().ok()).concat().contains("it is in “Archive” and stays there"));
}

/// There is something at the number, but the answer cannot be read. That is not the same as nothing.
#[test]
fn an_unreadable_answer_is_not_an_empty_place() {
    for answer in ["* 1 FETCH (UID 1 BODY[HEADER] NIL)", "* 1 FETCH (BODY[HEADER] \"Subject: x\")", "* 1 FETCH NIL"] {
        let a = App::new(Fixture::start(FULL, with_folders(&[ana("p1", "Lunch", 1.0)], json!({ "Archive": { "special-use": "\\Archive" } })), ""));
        a.store.act(Action::Trash, &[a.id("Lunch")]).unwrap();
        a.settled("the bin");
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "refuse", "path": "Trash", "command": "UID FETCH", "answer": answer }));
        a.store.purge(&a.store.discarded(View::Trash, None, None).unwrap().0).unwrap();
        a.settled("the end");
        assert_eq!((a.server.ids("Trash").len(), a.subjects(View::Trash).len(), refusals(|| events.try_recv().ok()).len()), (1, 1, 1), "{answer}");
    }
}

#[test]
fn an_invitation_is_known_on_arrival_and_the_answer_has_its_buttons() {
    use ugot_core::calendar::{Answer, InvitationState};
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//x//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:lunch-1@people.dev\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nSUMMARY:Lunch at the café\r\nORGANIZER;CN=Ana:mailto:ana@people.dev\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@test.dev\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let invited = || {
        use base64::{prelude::BASE64_STANDARD, Engine as _};
        mail("i1", "Ana <ana@people.dev>", "Invitation", 1.0).extra("MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=B")
            .body(&format!("--B\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nCome\r\n--B\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Come</p>\r\n--B\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--B--\r\n", BASE64_STANDARD.encode(ics)))
    };
    for kind in ["imap", "pop", "jmap"] {
        let mail = [invited(), usual().remove(1)];
        let a = match kind { "imap" => start(FULL, &mail), "pop" => App::pop(Fixture::pop(&mail)), _ => App::jmap(Fixture::jmap(&mail)) };
        a.until("the mail", |a| a.find("Invitation").is_some());
        let m = a.messages(a.id("Invitation")).remove(0);
        let i = block_on(a.engine.invitation(m.id)).unwrap().unwrap_or_else(|| panic!("nothing over {kind}"));
        assert!(i.state == InvitationState::New && i.event.title == "Lunch at the café" && i.by_organizer && i.answer == Some(Answer::Waiting), "{i:?}");
        assert!(block_on(a.engine.invitation(a.messages(a.id("Lunch"))[0].id)).unwrap().is_none());
        if kind != "imap" { continue }
        let (d, _) = block_on(a.engine.answer_invitation(m.id, Answer::Maybe, None)).unwrap();
        // Again from the calendar, without the mail.
        let id = block_on(a.engine.invitation(m.id)).unwrap().unwrap().event_id.unwrap();
        let (no, u) = block_on(a.engine.answer_event(id, None, Answer::No)).unwrap();
        assert!(no.to == ["ana@people.dev"] && a.store.invitation(m.id).unwrap().unwrap().answer == Some(Answer::No));
        a.store.undo_event(u).unwrap();
        assert_eq!(a.store.invitation(m.id).unwrap().unwrap().answer, Some(Answer::Maybe));
        std::thread::sleep(Duration::from_millis(300));
        assert!(a.server.received().is_empty() && a.store.outbox().unwrap().is_empty(), "only the user's click sends");
        a.send(d);
        a.until("the answer", |a| a.server.received().len() == 1);
        let sent = a.server.received()[0].to_string();
        let raw = sent.replace("\\r\\n", "\n").replace("\\\"", "\"");
        assert!(raw.contains("multipart/alternative") && !raw.contains("multipart/mixed") && !raw.to_lowercase().contains("content-disposition: attachment") && raw.contains("ana@people.dev"), "{raw}");
        let flat = raw.replace("\n\t", " ").replace("\n ", " ");
        assert!(flat.lines().any(|l| l.to_lowercase().starts_with("content-type: text/calendar") && l.contains("REPLY") && l.contains("utf-8")), "{raw}");
    }
}

/// An invitation from before Ugot kept them is still in the mail as a file.
#[test]
fn an_old_invitation_is_read_from_its_file() {
    let ics = "BEGIN:VCALENDAR\r\nMETHOD:CANCEL\r\nBEGIN:VEVENT\r\nUID:1@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:Gone\r\nORGANIZER:mailto:bo@people.dev\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let a = start(FULL, &[mail("i1", "Bo <bo@people.dev>", "Old", 1.0).extra("MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B").body(&format!("--B\r\nContent-Type: text/plain\r\n\r\nx\r\n--B\r\nContent-Type: text/calendar; name=\"invite.ics\"\r\nContent-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n{ics}\r\n--B--\r\n"))]);
    let m = a.messages(a.id("Old")).remove(0);
    a.store.forget_invitations().unwrap();
    assert!(a.store.invitation(m.id).unwrap().is_none());
    assert_eq!(block_on(a.engine.invitation(m.id)).unwrap().unwrap().state, ugot_core::calendar::InvitationState::Gone);
    assert!(a.store.invitation(m.id).unwrap().is_some());
}



#[path = "review/walk.rs"]
mod review_walk;
#[path = "review/two.rs"]
mod review_two;
#[path = "review/three.rs"]
mod review_three;

/// Not a test of Ugot but of the system: how often somebody who connects while a server goes away and comes back holds a
/// line that nobody else knows of. For walk.yml, with `--ignored --nocapture`.
#[test]
#[ignore = "says how the system behaves"]
fn lines_without_another_end() {
    use std::{io::{ErrorKind, Read}, net::TcpStream, sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst}};
    let server = Fixture::start(FULL, storage(&[]), "");
    let (port, over) = (server.imap, AtomicBool::new(false));
    let [made, refused, closed, greeted, silent] = std::array::from_fn(|_| AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..8 { s.spawn(|| while !over.load(SeqCst) {
            let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else { refused.fetch_add(1, SeqCst); std::thread::sleep(Duration::from_millis(5)); continue };
            made.fetch_add(1, SeqCst);
            c.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            let how = match c.read(&mut [0; 80]) {
                Ok(n) if n > 0 => &greeted,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => &silent,
                _ => &closed,
            };
            how.fetch_add(1, SeqCst);
        }); }
        for _ in 0..400 {
            for mode in ["down", "ok"] { server.call(json!({ "op": "gate", "what": "imap", "mode": mode })); std::thread::sleep(Duration::from_millis(25)); }
        }
        over.store(true, SeqCst);
    });
    let [made, refused, closed, greeted, silent] = [made, refused, closed, greeted, silent].map(|n| n.into_inner());
    eprintln!("{made} lines made, {refused} refused; {greeted} greeted, {closed} closed, {silent} silent for 8 s");
}
