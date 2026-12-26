//! Accepts mail connections, checks who it is, and connects them to Bridge.

use crate::{
    bridge::{Bridge, Port},
    imap,
    limit::{Failures, Slots},
    net::{splice, Wire},
    say, smtp,
    state::State,
    tls::Tls,
};
use std::{
    future::Future,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

/// Time for the TLS handshake, and for everything up to the sign-in.
const HANDSHAKE: Duration = Duration::from_secs(10);
const GREETING: Duration = Duration::from_secs(60);
const BRIDGE: Duration = Duration::from_secs(20);
/// Longer than the 29 minutes after which IMAP clients renew IDLE.
const IDLE: Duration = Duration::from_secs(35 * 60);

/// How to get in to Bridge.
pub struct Passport { pub device: String, pub port: u16, pub user: String, pub password: String }

pub enum Verdict { Welcome(Passport), Wrong, Blocked, NotReady }

pub trait Judge: Sync {
    fn check(&self, user: &str, password: &str) -> impl Future<Output = Verdict> + Send;
}

pub struct Gate {
    pub state: Arc<State>,
    pub bridge: Arc<Bridge>,
    pub host: String,
    page: Option<u16>,
    failures: Failures,
    waiting: Arc<Slots<IpAddr>>,
    open: Arc<Slots<String>>,
}

struct Visitor<'a> { gate: &'a Gate, ip: IpAddr, port: Port }

impl Judge for Visitor<'_> {
    async fn check(&self, user: &str, password: &str) -> Verdict {
        let g = self.gate;
        // One device with an old password does not lock out the others at its address. Nobody guesses 100 random bits, so the block
        // is there to save work, and only the password of a device that is here is worth the work.
        let blocked = g.failures.blocked(self.ip, Instant::now());
        if blocked && !g.state.may_be_device(password) { return Verdict::Blocked }
        let Some(device) = g.state.check_device(password).await else {
            if blocked { return Verdict::Blocked }
            if g.failures.failed(self.ip, Instant::now()) { say!("{:?}: {} is refused for a while after too many failed sign-ins", self.port, self.ip); }
            sleep(Duration::from_secs(1)).await;
            return Verdict::Wrong;
        };
        if !blocked { g.failures.succeeded(self.ip) }
        match g.bridge.passport(user, self.port, device).await {
            Ok(Some(p)) => Verdict::Welcome(p),
            Ok(None) => Verdict::Wrong,
            Err(_) => Verdict::NotReady,
        }
    }
}

impl Gate {
    pub fn new(state: Arc<State>, bridge: Arc<Bridge>, host: String, page: Option<u16>) -> Arc<Self> {
        Arc::new(Self { state, bridge, host, page, failures: Failures::new(10, Duration::from_secs(15 * 60), 10_000), waiting: Slots::new(100, 20), open: Slots::new(200, 60) })
    }

    pub async fn serve(self: Arc<Self>, l: TcpListener, tls: Arc<Tls>, port: Port) {
        loop {
            let (tcp, from) = match l.accept().await {
                Ok(c) => c,
                Err(e) => { say!("{port:?}: {e}"); sleep(Duration::from_millis(200)).await; continue }
            };
            let ip = from.ip().to_canonical();
            let Some(slot) = self.waiting.take(crate::limit::neighbourhood(ip)) else { continue };
            let (gate, tls) = (self.clone(), tls.clone());
            tokio::spawn(async move {
                let _ = tcp.set_nodelay(true);
                let Ok(Ok(s)) = timeout(HANDSHAKE, tls.mail().accept(tcp)).await else { return };
                gate.connection(s, ip, port, slot).await;
            });
        }
    }

    async fn connection<S: crate::net::Stream>(&self, s: S, ip: IpAddr, port: Port, waiting: impl Send) {
        let mut client = Wire::new(s);
        let judge = Visitor { gate: self, ip, port };
        let greeted = async {
            Ok::<_, std::io::Error>(match port {
                Port::Imap => imap::greet(&mut client, &judge, self.page).await?,
                Port::Smtp => smtp::greet(&mut client, &self.host, &judge).await?.map(|p| (String::new(), p)),
            })
        };
        // Removals are watched from before the check, so that none is missed.
        let mut removals = self.state.removals();
        let Ok(Ok(Some((tag, pass)))) = timeout(GREETING, greeted).await else { return };
        drop(waiting);
        let later = match port {
            Port::Imap => format!("{tag} NO [UNAVAILABLE] Proton Mail Bridge does not answer, try again later\r\n"),
            Port::Smtp => "454 4.7.0 Proton Mail Bridge does not answer, try again later\r\n".into(),
        };
        let slot = self.open.take(pass.device.clone());
        let entered = async {
            let mut b = Wire::new(TcpStream::connect(("127.0.0.1", pass.port)).await?);
            let hello = match port {
                Port::Imap => imap::enter(&mut b, &tag, &pass).await?,
                Port::Smtp => smtp::enter(&mut b, &pass).await?.then(|| b"235 2.7.0 Signed in\r\n".to_vec()),
            };
            Ok::<_, std::io::Error>(hello.map(|h| (b, h)))
        };
        let (Some(_slot), Ok(Ok(Some((bridge, hello))))) = (slot, timeout(BRIDGE, entered).await) else {
            say!("{port:?}: Bridge refused or did not answer, or too many connections are open");
            let _ = timeout(HANDSHAKE, client.send(later)).await;
            return;
        };
        if client.send(hello).await.is_err() { return }
        let removed = async {
            while self.state.knows(&pass.device) {
                if removals.changed().await.is_err() { return }
            }
        };
        splice(client, bridge, IDLE, removed).await;
    }
}
