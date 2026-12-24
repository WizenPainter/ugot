#![allow(dead_code)]
use ugot_ai::{Error, *};
use ugot_core::*;
use futures::executor::block_on;
use serde_json::Value;
use std::{io::{BufRead, BufReader, Read, Write}, net::TcpListener, sync::{mpsc, Arc, Mutex}, time::Duration};

#[derive(Debug, Clone)]
pub struct Request { pub method: String, pub path: String, pub headers: Vec<(String, String)>, pub body: Value }
impl Request {
    pub fn header(&self, k: &str) -> Option<&str> { self.headers.iter().find(|h| h.0 == k).map(|h| h.1.as_str()) }
}

pub struct Answer { pub status: u16, pub headers: String, pub body: Vec<u8>, pub piece: usize, pub hang: bool }
pub fn sse(body: &str) -> Answer { Answer { status: 200, headers: "content-type: text/event-stream\r\n".into(), body: body.into(), piece: 3, hang: false } }
pub fn json(status: u16, body: Value) -> Answer { Answer { status, headers: "content-type: application/json\r\n".into(), body: body.to_string().into(), piece: 4096, hang: false } }

/// A provider that gives scripted answers and records what it was asked.
pub struct Server { pub url: String, pub port: u16, pub seen: Arc<Mutex<Vec<Request>>>, pub closed: mpsc::Receiver<()> }

pub fn serve(answers: Vec<Answer>) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(vec![]));
    let (log, (tx, closed)) = (seen.clone(), mpsc::channel());
    std::thread::spawn(move || for a in answers {
        let Ok((mut s, _)) = l.accept() else { return };
        s.set_nodelay(true).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let mut first = line.split_whitespace().map(String::from);
        let (method, path) = (first.next().unwrap(), first.next().unwrap());
        let mut headers = vec![];
        loop {
            let mut h = String::new();
            r.read_line(&mut h).unwrap();
            let Some((k, v)) = h.trim().split_once(':') else { break };
            headers.push((k.to_lowercase(), v.trim().to_string()));
        }
        let n = headers.iter().find(|h| h.0 == "content-length").map_or(0, |h| h.1.parse().unwrap());
        let mut body = vec![0; n];
        r.read_exact(&mut body).unwrap();
        log.lock().unwrap().push(Request { method, path, headers, body: serde_json::from_slice(&body).unwrap_or(Value::Null) });
        // Each piece is its own HTTP chunk, so the client sees these exact cuts.
        let mut write = || -> std::io::Result<()> {
            write!(s, "HTTP/1.1 {} X\r\n{}transfer-encoding: chunked\r\nconnection: close\r\n\r\n", a.status, a.headers)?;
            for p in a.body.chunks(a.piece) { write!(s, "{:x}\r\n", p.len())?; s.write_all(p)?; s.write_all(b"\r\n")?; s.flush()?; }
            if a.hang {
                s.set_read_timeout(Some(Duration::from_secs(10)))?;
                let gone = match r.read(&mut [0]) { Ok(n) => n == 0, Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) };
                if gone { let _ = tx.send(()); }
                return Ok(());
            }
            s.write_all(b"0\r\n\r\n")
        };
        // The client may hang up while pieces are still being written.
        if write().is_err() { let _ = tx.send(()); }
    });
    Server { url: format!("http://127.0.0.1:{port}"), port, seen, closed }
}

pub struct World { pub ai: Assistant, pub store: Store, pub secrets: Arc<MemorySecrets>, pub account: i64 }

pub fn world() -> World {
    let store = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = store.save_account(NewAccount { email: "me@test.dev".into(), name: "Eva Guzmán".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap();
    for (p, r) in [("INBOX", Role::Inbox), ("Sent", Role::Sent)] { store.add_folder(a.id, p, r).unwrap(); }
    let secrets = Arc::new(MemorySecrets::default());
    World { ai: Assistant::new(store.clone(), secrets.clone()).unwrap(), store, secrets, account: a.id }
}

impl World {
    /// Points a preset at the test server, with a key unless it is a local one.
    pub fn using(self, preset: &str, base: &str, model: &str) -> Self {
        self.ai.configure(ProviderConfig { preset: preset.into(), base_url: base.into(), model: model.into() }, Some("sk-secret-123".into())).unwrap();
        self
    }
    pub fn mail(&self, id: &str, reply_to: &str, subject: &str, text: &str, html: &str) -> i64 { self.mail_from(Address::new("Ana", "ana@people.dev"), id, reply_to, subject, text, html) }
    pub fn mail_from(&self, from: Address, id: &str, reply_to: &str, subject: &str, text: &str, html: &str) -> i64 {
        let folder = self.store.folders(self.account).unwrap().into_iter().find(|f| f.role == Role::Inbox).unwrap();
        let date = 1_760_000_000_000 + id.bytes().map(i64::from).sum::<i64>() * 1000;
        let m = self.store.ingest(&IncomingMessage { account_id: self.account, folder_id: folder.id, uid: date as u32, role: Role::Inbox, seen: false, flagged: false, message_id: format!("<{id}>"),
            references: if reply_to.is_empty() { vec![] } else { vec![format!("<{reply_to}>")] }, subject: subject.into(), from, reply_to: vec![], to: vec![Address::new("Eva", "me@test.dev")], cc: vec![], bcc: vec![],
            date, text: text.into(), html: html.into(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default() }).unwrap().unwrap();
        self.store.message(m).unwrap().unwrap().thread_id
    }
}

/// Everything a reply gives, on an executor that is not tokio.
pub fn collect(mut r: Reply) -> (String, Vec<Chunk>, Option<Error>) {
    block_on(async {
        let (mut text, mut other) = (String::new(), vec![]);
        while let Some(c) = r.next().await {
            match c {
                Ok(Chunk::Text(t)) => text += &t,
                Ok(c) => other.push(c),
                Err(e) => { assert!(r.next().await.is_none()); return (text, other, Some(e)); }
            }
        }
        (text, other, None)
    })
}
