//! One verified connection with bounded reads, shared by IMAP, POP and SMTP.

use crate::{trust::Judge, Error, Result};
use ugot_core::{Endpoint, Security};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    rustls::pki_types::ServerName,
    TlsConnector,
};

const CONNECT: Duration = Duration::from_secs(20);
/// Longest silence accepted from a server that owes an answer.
pub const IO: Duration = Duration::from_secs(60);
tokio::task_local! { pub static PATIENCE: Duration; }
/// [`IO`], unless this task has less patience.
pub fn patience() -> Duration { PATIENCE.try_with(|p| *p).unwrap_or(IO) }
fn connect() -> Duration { CONNECT.min(patience()) }

trait Stream: AsyncRead + AsyncWrite + Send + Sync + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Sync + Unpin> Stream for T {}

pub struct Conn {
    io: BufReader<Box<dyn Stream>>,
    host: String,
    trusted: Option<String>,
}

async fn timed<T>(limit: Duration, f: impl std::future::Future<Output = std::io::Result<T>>) -> Result<T> {
    match timeout(limit, f).await {
        Ok(r) => r.map_err(|e| Error::Network(e.to_string())),
        Err(_) => Err(Error::Network("the server stopped answering".into())),
    }
}

impl Conn {
    /// Opens the connection, encrypted at once for [`Security::Tls`]. For
    /// [`Security::StartTls`] the caller must get to [`Conn::upgrade`] before sending anything private.
    pub async fn open(ep: &Endpoint) -> Result<Self> {
        let host = ep.host.trim().trim_end_matches('.').to_string();
        let unreachable = |e: String| Error::Network(format!("could not reach {host}: {e}"));
        let addrs: Vec<_> = timed(connect(), tokio::net::lookup_host((host.as_str(), ep.port))).await.map_err(|e| unreachable(e.to_string()))?.collect();
        if ep.security == Security::None && !addrs.iter().all(|a| a.ip().is_loopback()) {
            return Err(Error::Server(format!("{host} is another computer, so the connection must be encrypted")));
        }
        // The first failure tells the most; IPv6 often fails after it for lack of a route.
        let mut why = None;
        let mut tcp = None;
        for a in addrs.iter().take(6) {
            match timeout(connect() / 2, TcpStream::connect(a)).await {
                Ok(Ok(s)) => { tcp = Some(s); break; }
                Ok(Err(e)) => { why.get_or_insert(e.to_string()); }
                Err(_) => { why.get_or_insert("timed out".into()); }
            }
        }
        let tcp = tcp.ok_or_else(|| unreachable(why.unwrap_or_else(|| "no address found".into())))?;
        let _ = tcp.set_nodelay(true);
        let conn = Self { io: BufReader::with_capacity(32 * 1024, Box::new(tcp)), host, trusted: ep.trusted.clone() };
        if ep.security == Security::Tls { conn.upgrade().await } else { Ok(conn) }
    }

    pub async fn upgrade(self) -> Result<Self> {
        // Anything already here was sent in the clear and could have been injected.
        if !self.io.buffer().is_empty() { return Err(Error::Server("the server spoke out of turn before encryption".into())); }
        let name = ServerName::try_from(self.host.clone()).map_err(|_| Error::Server(format!("{} is not a valid server name", self.host)))?;
        let judge = Judge::new(&self.host, self.trusted.as_deref())?;
        let tls = TlsConnector::from(Arc::new(judge.config()?)).connect(name, self.io.into_inner());
        let tls = match timeout(connect(), tls).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return Err(judge.objection().unwrap_or_else(|| Error::Server(format!("no secure connection to {}: {e}", self.host)))),
            Err(_) => return Err(Error::Network(format!("{} did not finish the secure handshake", self.host))),
        };
        Ok(Self { io: BufReader::with_capacity(32 * 1024, Box::new(tls)), host: self.host, trusted: self.trusted })
    }

    /// Resolves when something can be read. Safe to cancel.
    pub async fn readable(&mut self) -> Result<()> {
        match self.io.fill_buf().await {
            Ok([]) => Err(closed()),
            Ok(_) => Ok(()),
            Err(e) => Err(Error::Network(e.to_string())),
        }
    }

    /// Reads one line, with its line break, onto the end of `out`. If that makes `out`
    /// longer than `max`, only the end of the line is kept and the answer is false.
    pub async fn line(&mut self, out: &mut Vec<u8>, max: usize) -> Result<bool> {
        let (mut whole, mut read) = (true, 0);
        loop {
            let buf = timed(patience(), self.io.fill_buf()).await?;
            if buf.is_empty() { return Err(closed()); }
            let end = buf.iter().position(|b| *b == b'\n').map(|i| i + 1);
            let n = end.unwrap_or(buf.len());
            if out.len() + n > max { whole = false; out.drain(..out.len().saturating_sub(32)); }
            out.extend_from_slice(&buf[..n]);
            self.io.consume(n);
            read += n;
            if end.is_some() { return Ok(whole); }
            if read > HARD_LIMIT { return Err(too_much()); }
        }
    }

    pub async fn exact(&mut self, out: &mut Vec<u8>, mut n: usize, keep: bool) -> Result<()> {
        if n > HARD_LIMIT { return Err(too_much()); }
        while n > 0 {
            let buf = timed(patience(), self.io.fill_buf()).await?;
            if buf.is_empty() { return Err(closed()); }
            let take = n.min(buf.len());
            if keep { out.extend_from_slice(&buf[..take]); }
            self.io.consume(take);
            n -= take;
        }
        Ok(())
    }

    pub async fn send(&mut self, data: &[u8]) -> Result<()> {
        for chunk in data.chunks(64 * 1024) { timed(patience(), self.io.write_all(chunk)).await?; }
        timed(patience(), self.io.flush()).await
    }
}

/// Oversized answers are skipped up to here; beyond it the connection is dropped.
pub const HARD_LIMIT: usize = 64 << 20;
fn closed() -> Error { Error::Network("the server closed the connection".into()) }
fn too_much() -> Error { Error::Server("the server sent more than Ugot accepts".into()) }
