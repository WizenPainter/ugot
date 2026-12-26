//! Ugot Server: Proton Mail Bridge on a server of your own, reachable from all your devices.
//! It checks a device password, signs in to Bridge with Bridge's own password, and then copies bytes.

pub mod api;
pub mod bridge;
#[allow(clippy::all, dead_code)]
#[rustfmt::skip]
pub mod bridge_pb;
pub mod config;
pub mod gate;
pub mod imap;
pub mod invite;
pub mod limit;
pub mod net;
pub mod qr;
pub mod smtp;
pub mod state;
pub mod tls;
pub mod web;

pub type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;

/// Writes one line to the server's log. Never pass it a password, an address or anything out of a mail.
#[macro_export]
macro_rules! say {
    ($($t:tt)*) => { println!($($t)*) };
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("the system gives random numbers");
    b
}

/// `n` letters and digits that cannot be mistaken for each other, five bits of chance each.
pub fn random_word(n: usize) -> String {
    const ABC: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz023456789";
    (0..n).map(|_| ABC[(random::<1>()[0] & 31) as usize] as char).collect()
}

pub fn unix_now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
