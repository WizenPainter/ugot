//! Limits on failed sign-ins and on open connections.

use std::{
    collections::HashMap,
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// Whom to count. One IPv6 customer has a whole /64, so that is one.
pub fn neighbourhood(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

/// After `most` failures within `window`, an address is refused until `window` after its first failure.
pub struct Failures { most: u32, window: Duration, room: usize, seen: Mutex<HashMap<IpAddr, (u32, Instant)>> }

impl Failures {
    pub fn new(most: u32, window: Duration, room: usize) -> Self { Self { most, window, room, seen: Mutex::default() } }

    pub fn blocked(&self, ip: IpAddr, now: Instant) -> bool {
        lock(&self.seen).get(&neighbourhood(ip)).is_some_and(|(n, since)| *n >= self.most && now.duration_since(*since) < self.window)
    }

    /// Counts a failure and says whether this one used up the last chance.
    pub fn failed(&self, ip: IpAddr, now: Instant) -> bool {
        let mut seen = lock(&self.seen);
        let key = neighbourhood(ip);
        if seen.len() >= self.room && !seen.contains_key(&key) {
            seen.retain(|_, (_, since)| now.duration_since(*since) < self.window);
            if seen.len() >= self.room {
                if let Some(oldest) = seen.iter().min_by_key(|(_, (_, since))| *since).map(|(k, _)| *k) { seen.remove(&oldest); }
            }
        }
        let e = seen.entry(key).or_insert((0, now));
        if now.duration_since(e.1) >= self.window { *e = (0, now) }
        e.0 += 1;
        e.0 == self.most
    }

    pub fn succeeded(&self, ip: IpAddr) { lock(&self.seen).remove(&neighbourhood(ip)); }
}

/// Counts what is open, in all and for each key.
pub struct Slots<K> { all: usize, each: usize, open: Mutex<HashMap<K, usize>> }

pub struct Slot<K: Eq + Hash + Clone> { slots: Arc<Slots<K>>, key: K }

impl<K: Eq + Hash + Clone> Slots<K> {
    pub fn new(all: usize, each: usize) -> Arc<Self> { Arc::new(Self { all, each, open: Mutex::default() }) }

    pub fn take(self: &Arc<Self>, key: K) -> Option<Slot<K>> {
        let mut open = lock(&self.open);
        if open.values().sum::<usize>() >= self.all || open.get(&key).is_some_and(|n| *n >= self.each) { return None }
        *open.entry(key.clone()).or_default() += 1;
        Some(Slot { slots: self.clone(), key })
    }
}

impl<K: Eq + Hash + Clone> Drop for Slot<K> {
    fn drop(&mut self) {
        let mut open = lock(&self.slots.open);
        if let Some(n) = open.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 { open.remove(&self.key); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WINDOW: Duration = Duration::from_secs(900);
    fn ip(s: &str) -> IpAddr { s.parse().unwrap() }

    #[test]
    fn an_address_is_refused_after_too_many_failures_and_let_in_again_later() {
        let (f, t) = (Failures::new(3, WINDOW, 100), Instant::now());
        assert!(!f.failed(ip("192.0.2.1"), t));
        assert!(!f.failed(ip("192.0.2.1"), t));
        assert!(!f.blocked(ip("192.0.2.1"), t));
        assert!(f.failed(ip("192.0.2.1"), t));
        assert!(f.blocked(ip("192.0.2.1"), t + WINDOW / 2));
        assert!(!f.blocked(ip("192.0.2.2"), t));
        assert!(!f.blocked(ip("192.0.2.1"), t + WINDOW));
        assert!(!f.failed(ip("192.0.2.1"), t + WINDOW), "counting starts again");
    }

    #[test]
    fn success_forgets_failures() {
        let (f, t) = (Failures::new(2, WINDOW, 100), Instant::now());
        f.failed(ip("192.0.2.1"), t);
        f.succeeded(ip("192.0.2.1"));
        assert!(!f.failed(ip("192.0.2.1"), t));
    }

    #[test]
    fn one_network_of_ipv6_counts_as_one_and_mapped_ipv4_as_ipv4() {
        let (f, t) = (Failures::new(2, WINDOW, 100), Instant::now());
        f.failed(ip("2001:db8:1:2::1"), t);
        f.failed(ip("2001:db8:1:2:ffff::9"), t);
        assert!(f.blocked(ip("2001:db8:1:2::77"), t));
        assert!(!f.blocked(ip("2001:db8:1:3::1"), t));
        f.failed(ip("::ffff:192.0.2.1"), t);
        f.failed(ip("192.0.2.1"), t);
        assert!(f.blocked(ip("192.0.2.1"), t));
    }

    #[test]
    fn many_addresses_do_not_fill_the_memory() {
        let (f, t) = (Failures::new(2, WINDOW, 50), Instant::now());
        for i in 0..5000u32 { f.failed(IpAddr::V4(i.into()), t + Duration::from_millis(i as u64)); }
        assert_eq!(lock(&f.seen).len(), 50);
    }

    #[test]
    fn slots_are_given_back() {
        let s = Slots::new(3, 2);
        let a = s.take(1).unwrap();
        let _b = s.take(1).unwrap();
        assert!(s.take(1).is_none(), "two for each");
        let _c = s.take(2).unwrap();
        assert!(s.take(3).is_none(), "three in all");
        drop(a);
        assert!(s.take(3).is_some());
    }
}
