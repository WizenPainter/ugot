//! A made-up Proton Mail Bridge for tests: the same gRPC interface, sign-in steps and banners, with invented mail.
//! Accounts: me@example.com (password "correct horse"), code@ (then 123456), two@ (then 123456 and "mailbox"), free@, human@.

use base64::prelude::*;
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_rustls::{
    rustls::{
        pki_types::{pem::PemObject, PrivateKeyDer},
        ServerConfig,
    },
    server::TlsStream,
    TlsAcceptor,
};
use tokio_stream::{wrappers::ReceiverStream, StreamExt};
use tonic::{transport::server::Connected, Request, Response, Status};
use ugot_server::bridge_pb::{
    bridge_server::{Bridge, BridgeServer},
    login_event::Event as L,
    user_event::Event as U,
    *,
};

const PASS: &str = "bridge\"pass\\word";
const TOKEN: &str = "a-token";

#[derive(Default)]
struct Inner { user: Option<String>, pending: String, person: bool, events: Option<mpsc::Sender<Result<StreamEvent, Status>>> }
struct Fake { inner: Arc<Mutex<Inner>>, imap: u16, smtp: u16 }

fn login(e: L) -> StreamEvent { StreamEvent { event: Some(stream_event::Event::Login(LoginEvent { event: Some(e) })) } }
fn user(e: U) -> StreamEvent { StreamEvent { event: Some(stream_event::Event::User(UserEvent { event: Some(e) })) } }
fn error(t: LoginErrorType) -> StreamEvent { login(L::Error(LoginErrorEvent { r#type: t as i32, message: "<b>told</b>".into() })) }

impl Fake {
    fn send(&self, list: Vec<StreamEvent>) {
        let Some(tx) = self.inner.lock().unwrap().events.clone() else { return };
        tokio::spawn(async move { for e in list { tokio::time::sleep(Duration::from_millis(50)).await; let _ = tx.send(Ok(e)).await; } });
    }
    fn finish(&self) {
        let mut i = self.inner.lock().unwrap();
        i.user = Some(std::mem::take(&mut i.pending));
        drop(i);
        let id = "id".to_string();
        self.send(vec![
            login(L::Finished(LoginFinishedEvent { user_id: id.clone(), was_signed_out: false })),
            user(U::SyncStartedEvent(SyncStartedEvent { user_id: id.clone() })),
            user(U::SyncProgressEvent(SyncProgressEvent { user_id: id.clone(), progress: 0.42, elapsed_ms: 1, remaining_ms: 2 })),
            user(U::SyncFinishedEvent(SyncFinishedEvent { user_id: id })),
        ]);
    }
}
fn secret(r: &LoginRequest) -> String { String::from_utf8(BASE64_STANDARD.decode(&r.password).unwrap()).unwrap() }
type Done = Result<Response<()>, Status>;

#[tonic::async_trait]
impl Bridge for Fake {
    async fn gui_ready(&self, _: Request<()>) -> Result<Response<GuiReadyResponse>, Status> { Ok(Response::new(GuiReadyResponse::default())) }
    async fn set_is_autostart_on(&self, _: Request<bool>) -> Done { Ok(Response::new(())) }
    async fn set_is_telemetry_disabled(&self, r: Request<bool>) -> Done { assert!(r.into_inner()); Ok(Response::new(())) }
    async fn set_is_automatic_update_on(&self, r: Request<bool>) -> Done { assert!(!r.into_inner()); Ok(Response::new(())) }
    async fn version(&self, _: Request<()>) -> Result<Response<String>, Status> { Ok(Response::new("0.0.0-fake".into())) }
    async fn mail_server_settings(&self, _: Request<()>) -> Result<Response<ImapSmtpSettings>, Status> {
        Ok(Response::new(ImapSmtpSettings { imap_port: self.imap.into(), smtp_port: self.smtp.into(), use_ssl_for_imap: false, use_ssl_for_smtp: false }))
    }
    async fn trigger_reset(&self, _: Request<()>) -> Done {
        self.inner.lock().unwrap().user = None;
        self.send(vec![StreamEvent { event: Some(stream_event::Event::App(AppEvent { event: Some(app_event::Event::ResetFinished(ResetFinishedEvent {})) })) }]);
        Ok(Response::new(()))
    }
    async fn login(&self, r: Request<LoginRequest>) -> Done {
        let r = r.into_inner();
        let mut i = self.inner.lock().unwrap();
        i.pending = r.username.clone();
        let person = std::mem::replace(&mut i.person, true) && r.use_hv_details == Some(true);
        drop(i);
        if secret(&r) != "correct horse" { self.send(vec![error(LoginErrorType::UsernamePasswordError)]); return Ok(Response::new(())) }
        match r.username.as_str() {
            "me@example.com" => self.finish(),
            "human@example.com" if person => self.finish(),
            "human@example.com" => self.send(vec![login(L::HvRequested(LoginHvRequestedEvent { hv_url: "https://verify.proton.me/?methods=captcha&token=x".into() }))]),
            "code@example.com" | "two@example.com" => self.send(vec![login(L::TfaRequested(LoginTfaRequestedEvent { username: r.username }))]),
            _ => self.send(vec![error(LoginErrorType::FreeUser)]),
        }
        Ok(Response::new(()))
    }
    async fn login2_fa(&self, r: Request<LoginRequest>) -> Done {
        let r = r.into_inner();
        if secret(&r) != "123456" { self.send(vec![error(LoginErrorType::TfaError)]) }
        else if r.username == "two@example.com" { self.send(vec![login(L::TwoPasswordRequested(LoginTwoPasswordsRequestedEvent { username: r.username }))]) }
        else { self.finish() }
        Ok(Response::new(()))
    }
    async fn login2_passwords(&self, r: Request<LoginRequest>) -> Done {
        if secret(&r.into_inner()) == "mailbox" { self.finish() } else { self.send(vec![error(LoginErrorType::TwoPasswordsError)]) }
        Ok(Response::new(()))
    }
    async fn login_abort(&self, _: Request<LoginAbortRequest>) -> Done { Ok(Response::new(())) }
    async fn get_user_list(&self, _: Request<()>) -> Result<Response<UserListResponse>, Status> {
        let users = self.inner.lock().unwrap().user.iter().map(|u| User {
            id: "id".into(), username: u.clone(), state: UserState::Connected as i32, password: PASS.into(), addresses: vec![u.clone(), "Other@example.com".into()], ..User::default()
        }).collect();
        Ok(Response::new(UserListResponse { users }))
    }
    async fn remove_user(&self, _: Request<String>) -> Done { self.inner.lock().unwrap().user = None; Ok(Response::new(())) }
    async fn send_bad_event_user_feedback(&self, _: Request<UserBadEventFeedbackRequest>) -> Done { Ok(Response::new(())) }
    type RunEventStreamStream = ReceiverStream<Result<StreamEvent, Status>>;
    async fn run_event_stream(&self, _: Request<EventStreamRequest>) -> Result<Response<Self::RunEventStreamStream>, Status> {
        let (tx, rx) = mpsc::channel(10);
        // Like the real one, it quits when its window goes away.
        let gone = tx.clone();
        tokio::spawn(async move { gone.closed().await; std::process::exit(0) });
        self.inner.lock().unwrap().events = Some(tx);
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

struct Io(TlsStream<TcpStream>);
impl Connected for Io { type ConnectInfo = (); fn connect_info(&self) {} }
impl AsyncRead for Io { fn poll_read(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.0).poll_read(c, b) } }
impl AsyncWrite for Io {
    fn poll_write(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &[u8]) -> Poll<std::io::Result<usize>> { Pin::new(&mut self.0).poll_write(c, b) }
    fn poll_flush(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.0).poll_flush(c) }
    fn poll_shutdown(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.0).poll_shutdown(c) }
}

fn known(u: &str, inner: &Mutex<Inner>) -> bool { inner.lock().unwrap().user.as_deref().is_some_and(|me| me.eq_ignore_ascii_case(u) || u.eq_ignore_ascii_case("other@example.com")) }

/// Enough IMAP for a client to sign in, look around, fetch, append and wait.
async fn imap(s: TcpStream, inner: Arc<Mutex<Inner>>) -> std::io::Result<()> {
    let mut s = BufReader::new(s);
    s.write_all(b"* OK [CAPABILITY AUTH=PLAIN ID IDLE IMAP4rev1 STARTTLS] Proton Mail Bridge 0.0.0 - gluon session ID 1\r\n").await?;
    let mail = b"From: a@example.com\r\nTo: me@example.com\r\nSubject: invented\r\nMessage-ID: <1@example.com>\r\nDate: Thu, 24 Dec 2026 10:00:00 +0000\r\n\r\nA {5} \"quoted\" body\r\n";
    let mut inside = false;
    loop {
        let mut l = String::new();
        if s.read_line(&mut l).await? == 0 { return Ok(()) }
        let l = l.trim_end().to_string();
        let (tag, rest) = l.split_once(' ').unwrap_or((&l, ""));
        let up = rest.to_ascii_uppercase();
        let say: String = if up.starts_with("LOGIN ") {
            let want = format!("\"{}\"", PASS.replace('\\', "\\\\").replace('"', "\\\""));
            let (u, p) = rest[6..].split_once(' ').unwrap_or_default();
            inside = p == want && known(u.trim_matches('"'), &inner);
            if inside { format!("{tag} OK [CAPABILITY AUTH=PLAIN ID IDLE IMAP4rev1 MOVE STARTTLS UIDPLUS UNSELECT] Logged in\r\n") } else { format!("{tag} NO no such user\r\n") }
        } else if up == "LOGOUT" { s.write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes()).await?; return Ok(()) }
        else if up == "CAPABILITY" { format!("* CAPABILITY AUTH=PLAIN ID IDLE IMAP4rev1 MOVE STARTTLS UIDPLUS UNSELECT\r\n{tag} OK done\r\n") }
        else if !inside { format!("{tag} NO sign in\r\n") }
        else if up.starts_with("SELECT") || up.starts_with("EXAMINE") { format!("* FLAGS (\\Seen)\r\n* 1 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 7]\r\n* OK [UIDNEXT 2]\r\n{tag} OK [READ-WRITE] SELECT\r\n") }
        else if up.starts_with("LIST") { format!("* LIST () \"/\" \"INBOX\"\r\n* LIST (\\Sent) \"/\" \"Sent\"\r\n{tag} OK done\r\n") }
        else if up.contains("SEARCH") { format!("* SEARCH 1\r\n{tag} OK done\r\n") }
        else if up.contains("FETCH") {
            s.write_all(format!("* 1 FETCH (UID 1 FLAGS () BODY[] {{{}}}\r\n", mail.len()).as_bytes()).await?;
            s.write_all(mail).await?;
            format!(")\r\n{tag} OK done\r\n")
        } else if up.starts_with("APPEND") {
            let n: usize = up.rsplit('{').next().and_then(|n| n.trim_end_matches(['}', '+']).parse().ok()).unwrap_or(0);
            s.write_all(b"+ go\r\n").await?;
            let mut b = vec![0; n + 2];
            s.read_exact(&mut b).await?;
            format!("{tag} OK [APPENDUID 7 {n}] done\r\n")
        } else if up == "IDLE" {
            s.write_all(b"+ idling\r\n").await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            s.write_all(b"* 2 EXISTS\r\n").await?;
            let mut done = String::new();
            s.read_line(&mut done).await?;
            format!("{tag} OK {}\r\n", done.trim())
        } else { format!("{tag} OK done\r\n") };
        s.write_all(say.as_bytes()).await?;
    }
}

/// Takes messages, and appends what was sent to the file in FAKE_SENT.
async fn smtp(s: TcpStream, inner: Arc<Mutex<Inner>>) -> std::io::Result<()> {
    let mut s = BufReader::new(s);
    s.write_all(b"220 127.0.0.1 ESMTP Service Ready\r\n").await?;
    let mut inside = false;
    let mut l = String::new();
    loop {
        l.clear();
        if s.read_line(&mut l).await? == 0 { return Ok(()) }
        let up = l.trim_end().to_ascii_uppercase();
        let say: &str = if up.starts_with("EHLO") { "250-Hello\r\n250-PIPELINING\r\n250-8BITMIME\r\n250-STARTTLS\r\n250 AUTH PLAIN LOGIN" }
        else if up.starts_with("AUTH PLAIN ") {
            let raw = String::from_utf8(BASE64_STANDARD.decode(l[11..].trim()).unwrap()).unwrap();
            let f: Vec<&str> = raw.split('\0').collect();
            inside = known(f[1], &inner) && f[2] == PASS;
            if inside { "235 2.0.0 Authentication succeeded" } else { "535 no" }
        } else if up == "QUIT" { s.write_all(b"221 2.0.0 Bye\r\n").await?; return Ok(()) }
        else if !inside { "502 5.7.0 Please authenticate first" }
        else if up == "DATA" {
            s.write_all(b"354 go\r\n").await?;
            let mut all = String::new();
            loop {
                l.clear();
                if s.read_line(&mut l).await? == 0 { return Ok(()) }
                if l == ".\r\n" { break }
                all += &l;
            }
            if let Ok(f) = std::env::var("HOME") { std::fs::write(std::path::Path::new(&f).join("sent.eml"), all)?; }
            "250 2.0.0 OK: queued"
        } else { "250 2.0.0 OK" };
        s.write_all(format!("{say}\r\n").as_bytes()).await?;
    }
}

#[tokio::main]
async fn main() {
    let inner = Arc::new(Mutex::new(Inner::default()));
    let (i, s, g) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
    let fake = Fake { inner: inner.clone(), imap: i.local_addr().unwrap().port(), smtp: s.local_addr().unwrap().port() };
    let port = g.local_addr().unwrap().port();
    let other = inner.clone();
    tokio::spawn(async move { loop { let (c, _) = i.accept().await.unwrap(); tokio::spawn(imap(c, inner.clone())); } });
    tokio::spawn(async move { loop { let (c, _) = s.accept().await.unwrap(); tokio::spawn(smtp(c, other.clone())); } });

    // A certificate that signs itself and calls itself an authority, as Bridge's does.
    let key = rcgen::KeyPair::generate().unwrap();
    let mut p = rcgen::CertificateParams::new(["127.0.0.1".to_string()]).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let cert = p.self_signed(&key).unwrap();
    let mut tls = ServerConfig::builder_with_provider(ugot_server::tls::provider()).with_safe_default_protocol_versions().unwrap().with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap()).unwrap();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(tls));

    let dir = std::path::PathBuf::from(std::env::var("XDG_CONFIG_HOME").unwrap()).join("protonmail/bridge-v3");
    std::fs::create_dir_all(&dir).unwrap();
    let address = serde_json::json!({ "port": port, "cert": cert.pem(), "token": TOKEN, "fileSocketPath": "" });
    std::fs::write(dir.join("new"), address.to_string()).unwrap();
    std::fs::rename(dir.join("new"), dir.join("grpcServerConfig.json")).unwrap();

    let incoming = tokio_stream::wrappers::TcpListenerStream::new(g).then(move |c| { let a = acceptor.clone(); async move { a.accept(c?).await.map(Io) } });
    #[allow(clippy::result_large_err)]
    let check = |r: Request<()>| if r.metadata().get("server-token").is_some_and(|t| t == TOKEN) { Ok(r) } else { Err(Status::unauthenticated("invalid server token")) };
    tonic::transport::Server::builder().add_service(BridgeServer::with_interceptor(fake, check)).serve_with_incoming(incoming).await.unwrap();
}
