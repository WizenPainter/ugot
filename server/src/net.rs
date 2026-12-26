//! Reading lines with limits, and copying bytes between a client and Bridge.

use std::{
    io,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::Instant,
};

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A connection that is read line by line.
pub struct Wire<S> { s: S, buf: Vec<u8> }

#[derive(Debug, PartialEq)]
pub enum Line { Is(Vec<u8>), TooLong, End }

impl<S: Stream> Wire<S> {
    pub fn new(s: S) -> Self { Self { s, buf: Vec::new() } }

    async fn more(&mut self) -> io::Result<bool> {
        let mut b = [0; 4096];
        let n = self.s.read(&mut b).await?;
        self.buf.extend_from_slice(&b[..n]);
        Ok(n > 0)
    }

    /// The next line without its end. After `TooLong` the connection is of no more use.
    pub async fn line(&mut self, most: usize) -> io::Result<Line> {
        let mut from = 0;
        loop {
            if let Some(i) = self.buf[from..].iter().position(|b| *b == b'\n').map(|i| i + from) {
                if i > most { return Ok(Line::TooLong) }
                let mut line: Vec<u8> = self.buf.drain(..=i).collect();
                line.pop();
                if line.last() == Some(&b'\r') { line.pop(); }
                return Ok(Line::Is(line));
            }
            if self.buf.len() > most { return Ok(Line::TooLong) }
            from = self.buf.len();
            if !self.more().await? { return Ok(Line::End) }
        }
    }

    /// Exactly `n` bytes. The caller has checked that `n` is small.
    pub async fn exactly(&mut self, n: usize) -> io::Result<Vec<u8>> {
        while self.buf.len() < n {
            if !self.more().await? { return Err(io::ErrorKind::UnexpectedEof.into()) }
        }
        Ok(self.buf.drain(..n).collect())
    }

    pub async fn send(&mut self, data: impl AsRef<[u8]>) -> io::Result<()> {
        self.s.write_all(data.as_ref()).await?;
        self.s.flush().await
    }

    /// The connection, and what was read from it but not used.
    pub fn into_parts(self) -> (S, Vec<u8>) { (self.s, self.buf) }
}

/// Copies both ways until one side ends, nothing moves for `idle`, or `stop` is done.
pub async fn splice(client: Wire<impl Stream>, bridge: Wire<impl Stream>, idle: Duration, stop: impl std::future::Future<Output = ()>) {
    let ((client, from_client), (bridge, from_bridge)) = (client.into_parts(), bridge.into_parts());
    let ((cr, cw), (br, bw)) = (tokio::io::split(client), tokio::io::split(bridge));
    let (start, last) = (Instant::now(), AtomicU64::new(0));
    let (mut up, mut down) = (std::pin::pin!(copy(cr, bw, from_client, start, &last)), std::pin::pin!(copy(br, cw, from_bridge, start, &last)));
    let quiet = async {
        loop {
            let until = start + Duration::from_millis(last.load(Ordering::Relaxed)) + idle;
            if until <= Instant::now() { return }
            tokio::time::sleep_until(until).await;
        }
    };
    // When one side is done, what the other still has to say gets a moment.
    let rest = Duration::from_secs(5);
    tokio::select! {
        _ = &mut up => { let _ = tokio::time::timeout(rest, down).await; }
        _ = &mut down => {}
        _ = quiet => {}
        _ = stop => {}
    }
}

async fn copy(mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin, first: Vec<u8>, start: Instant, last: &AtomicU64) {
    let _: io::Result<()> = async {
        to.write_all(&first).await?;
        to.flush().await?;
        let mut buf = vec![0; 16 * 1024];
        loop {
            let n = from.read(&mut buf).await?;
            if n == 0 { return to.shutdown().await }
            to.write_all(&buf[..n]).await?;
            to.flush().await?;
            last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
    }.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn lines_are_split_and_bounded() {
        let (a, mut b) = duplex(100_000);
        b.write_all(b"one\r\ntwo\n\r\n12345rest\n").await.unwrap();
        let mut w = Wire::new(a);
        assert_eq!(w.line(10).await.unwrap(), Line::Is(b"one".to_vec()));
        assert_eq!(w.line(10).await.unwrap(), Line::Is(b"two".to_vec()));
        assert_eq!(w.line(10).await.unwrap(), Line::Is(vec![]));
        assert_eq!(w.exactly(5).await.unwrap(), b"12345");
        assert_eq!(w.line(3).await.unwrap(), Line::TooLong);
        let (a, mut b) = duplex(100_000);
        b.write_all(&vec![b'x'; 50_000]).await.unwrap();
        let mut w = Wire::new(a);
        assert_eq!(w.line(8192).await.unwrap(), Line::TooLong, "without waiting for its end");
        assert!(w.buf.len() < 8192 + 4096 + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn copying_ends_when_nothing_moves_or_when_told_to() {
        let ((a, mut client), (b, mut bridge)) = (duplex(1000), duplex(1000));
        let t = Instant::now();
        let run = tokio::spawn(splice(Wire { s: a, buf: b"early".to_vec() }, Wire::new(b), Duration::from_secs(60), std::future::pending()));
        let mut got = [0; 5];
        bridge.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"early");
        tokio::time::sleep(Duration::from_secs(50)).await;
        bridge.write_all(b"hello").await.unwrap();
        client.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
        run.await.unwrap();
        assert_eq!(t.elapsed().as_secs(), 110);

        let ((a, _client), (b, _bridge)) = (duplex(1000), duplex(1000));
        let t = Instant::now();
        splice(Wire::new(a), Wire::new(b), Duration::from_secs(60), tokio::time::sleep(Duration::from_secs(3))).await;
        assert_eq!(t.elapsed().as_secs(), 3);
    }
}
