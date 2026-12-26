//! Runs Proton Mail Bridge and talks to it over the gRPC interface that its own window uses.

use crate::{
    bridge_pb::{
        app_event, bridge_client::BridgeClient, keychain_event, login_event, stream_event, update_event, user_event, EventStreamRequest, LoginAbortRequest, LoginErrorType, LoginRequest, StreamEvent,
        User, UserBadEventFeedbackRequest, UserState,
    },
    config::Config,
    gate::Passport,
    say, Result,
};
use base64::prelude::*;
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpStream, UnixStream},
    process::{Child, Command},
    sync::watch,
    time::{sleep, timeout, Instant},
};
use tokio_rustls::{
    rustls::{
        self,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::CryptoProvider,
        pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime},
        ClientConfig, DigitallySignedStruct, SignatureScheme,
    },
    TlsConnector,
};
use tonic::{
    metadata::{Ascii, MetadataValue},
    service::{interceptor::InterceptedService, Interceptor},
    transport::{Channel, Endpoint},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Port { Imap, Smtp }

/// Where the sign-in to Proton stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Start,
    Working,
    /// The two-factor code is next.
    Code,
    /// The separate password of the mailbox is next.
    Mailbox,
    /// Proton wants to see that this is a person, at this address.
    Human(String),
}

/// Something that went wrong: a word for programs, which stays the same, and a sentence for the owner.
#[derive(Clone, Debug, PartialEq)]
pub struct Trouble { pub kind: &'static str, pub text: String }
impl Trouble { pub fn new(kind: &'static str, text: impl Into<String>) -> Self { Self { kind, text: text.into() } } }
impl std::fmt::Display for Trouble { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.text) } }
impl std::error::Error for Trouble {}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub up: bool,
    pub version: String,
    pub imap: u16,
    pub smtp: u16,
    /// Bridge found no place for its key and would keep its secrets unencrypted.
    pub no_keychain: bool,
    pub offline: bool,
    pub step: Step,
    /// The name being signed in, for the steps after the first.
    pub user: String,
    /// What went wrong last.
    pub trouble: Option<Trouble>,
    /// How much of the mail is here, from 0 to 1, while it is being fetched.
    pub sync: Option<f64>,
    /// A newer version, and whether Proton refuses this one.
    pub update: Option<(String, bool)>,
    resets: u32,
}

/// Shows Bridge's token with every call.
#[derive(Clone)]
struct Token(MetadataValue<Ascii>);
impl Interceptor for Token {
    fn call(&mut self, mut r: tonic::Request<()>) -> Result<tonic::Request<()>, tonic::Status> {
        r.metadata_mut().insert("server-token", self.0.clone());
        Ok(r)
    }
}
type Client = BridgeClient<InterceptedService<Channel, Token>>;

/// What Bridge writes for its window: where it listens and how to know it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Address { port: u16, cert: String, token: String, #[serde(default)] file_socket_path: String }

pub struct Bridge {
    bin: PathBuf,
    data: PathBuf,
    keys: PathBuf,
    small: bool,
    client: Mutex<Option<Client>>,
    status: watch::Sender<Status>,
    /// When Bridge was last told to fetch everything again.
    again: Mutex<Option<Instant>>,
}

impl Bridge {
    pub fn new(c: &Config) -> Arc<Self> {
        Arc::new(Self { bin: c.bridge.clone(), data: c.data.clone(), keys: c.keys.clone(), small: c.small, client: Mutex::default(), status: watch::channel(Status::default()).0, again: Mutex::default() })
    }

    pub fn status(&self) -> Status { self.status.borrow().clone() }

    fn client(&self) -> Result<Client> { self.client.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| Trouble::new("bridge_down", "Proton Mail Bridge is not running. It is started again by itself.").into()) }

    fn environment(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("HOME", self.data.join("home")),
            ("XDG_CONFIG_HOME", self.data.join("config")),
            ("XDG_DATA_HOME", self.data.join("share")),
            ("XDG_CACHE_HOME", self.data.join("cache")),
            ("GNUPGHOME", self.keys.join("gnupg")),
            ("PASSWORD_STORE_DIR", self.keys.join("pass")),
        ]
    }

    fn command(&self, bin: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(bin);
        c.env_clear().envs(self.environment()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        for keep in ["PATH", "TMPDIR", "TZ", "GOMEMLIMIT", "SSL_CERT_FILE"] {
            if let Some(v) = std::env::var_os(keep) { c.env(keep, v); }
        }
        // Bridge would take up to 2 GB for the first fetch, by the memory of the whole machine.
        if self.small { c.env("BRIDGE_SYNC_FORCE_MINIMUM_SPEC", "1").env("GOMEMLIMIT", "900MiB"); }
        c
    }

    /// Makes the folders Bridge and its key store live in.
    pub fn folders(&self) -> Result<()> {
        for (_, dir) in self.environment() { private_dir(&dir)?; }
        Ok(())
    }

    /// Makes the `pass` store in which Bridge keeps the key of its vault.
    pub async fn prepare_keychain(&self) -> Result<()> {
        if self.keys.join("pass/.gpg-id").exists() { return Ok(()) }
        const NAME: &str = "Ugot Server";
        let gpg = self.command("gpg").args(["--batch", "--passphrase", "", "--quick-generate-key", NAME, "default", "default", "never"]).status().await?;
        if !gpg.success() { return Err("gpg could not make a key".into()) }
        if !self.command("pass").args(["init", NAME]).status().await?.success() { return Err("pass could not make its store".into()) }
        say!("keys: made a new key for Bridge's vault");
        Ok(())
    }

    /// Keeps Bridge running until `quit`.
    pub async fn run(self: Arc<Self>, mut quit: watch::Receiver<bool>) {
        let mut pause = Duration::from_secs(1);
        while !*quit.borrow() {
            let began = Instant::now();
            match self.once(&mut quit).await {
                Ok(()) if *quit.borrow() => return,
                Ok(()) => say!("bridge: it stopped"),
                Err(e) => say!("bridge: {e}"),
            }
            if began.elapsed() > Duration::from_secs(300) { pause = Duration::from_secs(1) }
            tokio::select! { _ = sleep(pause) => {} _ = quit.wait_for(|q| *q) => {} }
            pause = (pause * 2).min(Duration::from_secs(60));
        }
    }

    async fn once(&self, quit: &mut watch::Receiver<bool>) -> Result<()> {
        let file = self.data.join("config/protonmail/bridge-v3/grpcServerConfig.json");
        let _ = fs::remove_file(&file);
        let mut child = self.command(&self.bin).args(["--grpc", "--no-window", "--log-level", "warn"]).spawn().map_err(|e| format!("{}: {e}", self.bin.display()))?;
        let worked = tokio::select! {
            r = self.attend(&file) => r,
            s = child.wait() => Err(format!("Proton Mail Bridge ended by itself ({}). Its own log is in {}", s?, self.data.join("share/protonmail/bridge-v3/logs").display()).into()),
            _ = quit.wait_for(|q| *q) => Ok(()),
        };
        // Bridge quits in good order when its window goes away, which is what this looks like to it.
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.status.send_modify(|s| { s.up = false; s.step = Step::Start; s.sync = None });
        end(&mut child).await;
        worked
    }

    /// Connects, sets Bridge up, and follows its events until it ends.
    async fn attend(&self, file: &Path) -> Result<()> {
        let mut client = timeout(Duration::from_secs(90), async {
            loop {
                if let Ok(c) = connect(file).await { return c }
                sleep(Duration::from_millis(200)).await;
            }
        }).await.map_err(|_| "Proton Mail Bridge did not get ready within 90 seconds")?;
        // What it finds out about the key store while starting is in the events that follow.
        self.status.send_modify(|s| s.no_keychain = false);
        let mut events = client.run_event_stream(EventStreamRequest { client_platform: "Linux".into() }).await?.into_inner();
        client.gui_ready(()).await?;
        // A new image brings a new Bridge, so it does not replace itself. No usage reports to Proton either.
        client.set_is_automatic_update_on(false).await?;
        client.set_is_autostart_on(false).await?;
        client.set_is_telemetry_disabled(true).await?;
        let version = client.version(()).await?.into_inner();
        let ports = client.mail_server_settings(()).await?.into_inner();
        if ports.use_ssl_for_imap || ports.use_ssl_for_smtp { return Err("Bridge is set to TLS on its own ports, which is not supported here".into()) }
        self.status.send_modify(|s| *s = Status { up: true, version: version.clone(), imap: ports.imap_port as u16, smtp: ports.smtp_port as u16, resets: s.resets, ..Status::default() });
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = Some(client.clone());
        say!("bridge: {version} is running");
        while let Some(e) = events.message().await? { self.heard(e, &mut client).await; }
        Ok(())
    }

    async fn heard(&self, e: StreamEvent, client: &mut Client) {
        let set = |f: &dyn Fn(&mut Status)| self.status.send_modify(f);
        match e.event {
            Some(stream_event::Event::Login(l)) => {
                let Some(l) = l.event else { return };
                set(&|s| after(s, &l));
            }
            Some(stream_event::Event::App(a)) => match a.event {
                Some(app_event::Event::InternetStatus(i)) => set(&|s| s.offline = !i.connected),
                Some(app_event::Event::ResetFinished(_)) => set(&|s| s.resets += 1),
                _ => {}
            },
            Some(stream_event::Event::Update(u)) => match u.event {
                Some(update_event::Event::ManualReady(v)) => set(&|s| s.update = Some((v.version.clone(), false))),
                Some(update_event::Event::Force(v)) => {
                    say!("bridge: Proton no longer accepts this version, a new image is needed");
                    set(&|s| s.update = Some((v.version.clone(), true)));
                }
                _ => {}
            },
            Some(stream_event::Event::Keychain(k)) => {
                if matches!(k.event, Some(keychain_event::Event::HasNoKeychain(_) | keychain_event::Event::RebuildKeychain(_))) {
                    say!("bridge: the key store does not work, so no sign-in is accepted");
                    set(&|s| s.no_keychain = true);
                }
            }
            Some(stream_event::Event::User(u)) => match u.event {
                Some(user_event::Event::SyncStartedEvent(_)) => set(&|s| s.sync = Some(0.0)),
                Some(user_event::Event::SyncProgressEvent(p)) => set(&|s| s.sync = Some(p.progress.clamp(0.0, 1.0))),
                Some(user_event::Event::SyncFinishedEvent(_)) => { say!("bridge: all mail is here"); set(&|s| s.sync = None); }
                Some(user_event::Event::UserDisconnected(_)) => {
                    say!("bridge: Proton ended the sign-in");
                    set(&|s| s.trouble = Some(Trouble::new("signed_out", "Proton ended the sign-in. Sign in again.")));
                }
                Some(user_event::Event::UserBadEvent(b)) => {
                    // Bridge stops here until somebody decides. Fetching everything again is what its window suggests.
                    let soon = {
                        let mut last = self.again.lock().unwrap_or_else(|e| e.into_inner());
                        let soon = last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600));
                        if !soon { *last = Some(Instant::now()) }
                        soon
                    };
                    say!("bridge: it lost track of changes{}", if soon { " again, sign out and in on the setup page" } else { ", fetching all mail again" });
                    if soon { set(&|s| s.trouble = Some(Trouble::new("lost_track", "Bridge lost track of changes in your mailbox. Remove the account below and sign in again."))) }
                    let _ = client.send_bad_event_user_feedback(UserBadEventFeedbackRequest { user_id: b.user_id, do_resync: !soon }).await;
                }
                _ => {}
            },
            None => {}
        }
    }

    pub async fn users(&self) -> Result<Vec<User>> { Ok(self.client()?.get_user_list(()).await.map_err(said)?.into_inner().users) }

    /// How to sign in to Bridge as this address. `None` when it is not one of the account's, an error when nobody is signed in.
    pub async fn passport(&self, user: &str, port: Port, device: String) -> Result<Option<Passport>> {
        let users = self.users().await?;
        let mut there = users.into_iter().filter(|u| u.state == UserState::Connected as i32).peekable();
        if there.peek().is_none() { return Err("Nobody is signed in to Proton".into()) }
        let s = self.status();
        let port = if port == Port::Imap { s.imap } else { s.smtp };
        Ok(there.find_map(|u| {
            let address = u.addresses.iter().find(|a| a.eq_ignore_ascii_case(user))?.clone();
            Some(Passport { device: device.clone(), port, user: address, password: String::from_utf8(u.password).ok()? })
        }))
    }

    /// The first step of signing in to Proton. `human` when the owner has just shown Proton that they are a person.
    pub async fn login(&self, user: String, password: String, human: bool) -> Result<()> {
        if self.status().no_keychain { return Err(Trouble::new("key_store", "The key store does not work, so Bridge would keep its secrets unencrypted. See the README.").into()) }
        // An account that Proton signed out may sign in again, also under another of its addresses.
        let same = |u: &User| u.state == UserState::SignedOut as i32 && (u.username.eq_ignore_ascii_case(&user) || u.addresses.iter().any(|a| a.eq_ignore_ascii_case(&user)));
        if !self.users().await?.iter().all(same) { return Err(Trouble::new("other_account", "One server is for one Proton account. Remove the other one first.").into()) }
        let mut client = self.client()?;
        self.status.send_modify(|s| s.user = user.clone());
        let r = LoginRequest { username: user, password: encoded(&password), use_hv_details: Some(human) };
        self.step(async move { client.login(r).await }).await
    }

    pub async fn code(&self, code: &str) -> Result<()> {
        let mut client = self.client()?;
        let r = LoginRequest { username: self.status().user, password: encoded(code), use_hv_details: None };
        self.step(async move { client.login2_fa(r).await }).await
    }

    pub async fn mailbox(&self, password: &str) -> Result<()> {
        let mut client = self.client()?;
        let r = LoginRequest { username: self.status().user, password: encoded(password), use_hv_details: None };
        self.step(async move { client.login2_passwords(r).await }).await
    }

    pub async fn cancel(&self) -> Result<()> {
        let username = self.status().user;
        self.client()?.login_abort(LoginAbortRequest { username }).await.map_err(said)?;
        self.status.send_modify(|s| { s.step = Step::Start; s.trouble = None; s.user.clear() });
        Ok(())
    }

    /// Sends one step and waits for Bridge's event that says what is next.
    async fn step(&self, call: impl std::future::Future<Output = Result<tonic::Response<()>, tonic::Status>>) -> Result<()> {
        let before = self.status().step;
        if before == Step::Working { return Err(Trouble::new("busy", "The last step is still running.").into()) }
        self.status.send_modify(|s| { s.step = Step::Working; s.trouble = None });
        if let Err(e) = call.await {
            self.status.send_modify(|s| s.step = before);
            return Err(said(e));
        }
        let mut seen = self.status.subscribe();
        // If it takes longer, the page keeps showing that it is at work.
        let _ = timeout(Duration::from_secs(60), seen.wait_for(|s| s.step != Step::Working)).await;
        Ok(())
    }

    /// Signs out at Proton and deletes the account's mail and keys here.
    pub async fn remove_account(&self) -> Result<()> {
        for u in self.users().await? { self.client()?.remove_user(u.id).await.map_err(said)?; }
        for _ in 0..120 {
            if self.users().await?.is_empty() {
                self.status.send_modify(|s| { s.step = Step::Start; s.trouble = None; s.sync = None; s.user.clear() });
                return Ok(());
            }
            sleep(Duration::from_millis(500)).await;
        }
        Err("Bridge did not remove the account within a minute.".into())
    }

    /// Lets Bridge clear its vault.
    pub async fn reset(&self) -> Result<()> {
        let (mut seen, before) = (self.status.subscribe(), self.status().resets);
        self.client()?.trigger_reset(()).await.map_err(said)?;
        timeout(Duration::from_secs(60), seen.wait_for(|s| s.resets != before)).await.map_err(|_| "Bridge did not reset within a minute")??;
        Ok(())
    }
}

fn after(s: &mut Status, e: &login_event::Event) {
    use login_event::Event::*;
    s.trouble = None;
    s.step = match e {
        TfaRequested(_) | TfaOrFidoRequested(_) => Step::Code,
        TwoPasswordRequested(_) => Step::Mailbox,
        // Only Proton's own pages become a link.
        HvRequested(h) if h.hv_url.starts_with("https://verify.proton.me/") => Step::Human(h.hv_url.clone()),
        HvRequested(_) => { s.trouble = Some(Trouble::new("strange_check", "Proton asked for a check that cannot be shown here.")); Step::Start }
        FidoRequested(_) => { s.trouble = Some(Trouble::new("security_key", "This account only allows security keys as the second factor. Add an authenticator app in Proton's settings, then try again.")); Step::Start }
        Finished(_) | AlreadyLoggedIn(_) => { say!("bridge: signed in to Proton"); Step::Start }
        Error(e) => {
            let t = LoginErrorType::try_from(e.r#type).unwrap_or(LoginErrorType::UsernamePasswordError);
            let (kind, text, next) = match t {
                LoginErrorType::UsernamePasswordError => ("password", "Proton did not accept this name and password. It wants the password of your Proton account, not one from Bridge or from this page.", Step::Start),
                LoginErrorType::FreeUser => ("free", "Proton Mail Bridge needs a paid Proton plan.", Step::Start),
                LoginErrorType::ConnectionError => ("connection", "Proton cannot be reached from this server.", Step::Start),
                LoginErrorType::TfaError => ("code", "That code was not right.", Step::Code),
                LoginErrorType::TwoPasswordsError => ("mailbox", "That was not the mailbox password.", Step::Mailbox),
                LoginErrorType::HvError => ("check", "Proton did not accept the check. Sign in again, and finish the new check before you come back.", Step::Start),
                _ => ("unfinished", "The sign-in was not finished. Start again.", Step::Start),
            };
            s.trouble = Some(Trouble::new(kind, if e.message.is_empty() { text.into() } else { format!("{text} Bridge says: {:.300}", e.message) }));
            next
        }
    };
}

fn encoded(password: &str) -> Vec<u8> { BASE64_STANDARD.encode(password).into_bytes() }
fn said(s: tonic::Status) -> Box<dyn std::error::Error + Send + Sync> { Trouble::new("bridge", format!("Bridge says: {:.300}", s.message())).into() }

pub fn private_dir(dir: &Path) -> std::io::Result<()> { fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) }

async fn end(child: &mut Child) {
    if timeout(Duration::from_secs(8), child.wait()).await.is_err() { let _ = child.kill().await; }
}

/// Bridge makes a new certificate at each start and writes it to a file only we can read. No other will do.
#[derive(Debug)]
struct Only(CertificateDer<'static>, Arc<CryptoProvider>);
impl ServerCertVerifier for Only {
    fn verify_server_cert(&self, c: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if *c == self.0 { Ok(ServerCertVerified::assertion()) } else { Err(rustls::Error::General("not Bridge's certificate".into())) }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> { rustls::crypto::verify_tls12_signature(m, c, d, &self.1.signature_verification_algorithms) }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> { rustls::crypto::verify_tls13_signature(m, c, d, &self.1.signature_verification_algorithms) }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.1.signature_verification_algorithms.supported_schemes() }
}

async fn connect(file: &Path) -> Result<Client> {
    let a: Address = serde_json::from_slice(&fs::read(file)?)?;
    let provider = crate::tls::provider();
    let only = Only(CertificateDer::from_pem_slice(a.cert.as_bytes())?, provider.clone());
    let mut c = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?.dangerous().with_custom_certificate_verifier(Arc::new(only)).with_no_client_auth();
    c.alpn_protocols = vec![b"h2".to_vec()];
    let (tls, socket, port) = (TlsConnector::from(Arc::new(c)), a.file_socket_path, a.port);
    let name = ServerName::try_from("127.0.0.1")?;
    let channel = Endpoint::from_static("http://127.0.0.1").connect_timeout(Duration::from_secs(5)).connect_with_connector(tower::service_fn(move |_| {
        let (tls, socket, name) = (tls.clone(), socket.clone(), name.clone());
        async move {
            let io: Box<dyn crate::net::Stream> = if socket.is_empty() { Box::new(TcpStream::connect(("127.0.0.1", port)).await?) } else { Box::new(UnixStream::connect(socket).await?) };
            Ok::<_, std::io::Error>(TokioIo::new(tls.connect(name, io).await?))
        }
    })).await?;
    Ok(BridgeClient::with_interceptor(channel, Token(a.token.parse()?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_pb::*;

    #[test]
    fn steps_of_the_sign_in() {
        use login_event::Event as E;
        let error = |t: LoginErrorType| E::Error(LoginErrorEvent { r#type: t as i32, message: String::new() });
        let mut s = Status::default();
        for (e, step, trouble) in [
            (E::TfaRequested(LoginTfaRequestedEvent::default()), Step::Code, false),
            (error(LoginErrorType::TfaError), Step::Code, true),
            (error(LoginErrorType::TfaAbort), Step::Start, true),
            (E::TwoPasswordRequested(LoginTwoPasswordsRequestedEvent::default()), Step::Mailbox, false),
            (error(LoginErrorType::TwoPasswordsError), Step::Mailbox, true),
            (E::HvRequested(LoginHvRequestedEvent { hv_url: "https://verify.proton.me/?x".into() }), Step::Human("https://verify.proton.me/?x".into()), false),
            (E::HvRequested(LoginHvRequestedEvent { hv_url: "https://verify.proton.me.example.com/".into() }), Step::Start, true),
            (E::Finished(LoginFinishedEvent::default()), Step::Start, false),
        ] {
            after(&mut s, &e);
            assert_eq!((&s.step, s.trouble.is_some()), (&step, trouble), "{e:?}");
        }
    }
}
