//! Knowing whether mail comes in and goes out, and noticing when that may have
//! changed: the network went, came back or is another one, or the Mac slept.

use crate::{jmap_sync, lock, one_line, smtp, Error, Result, Shared};
use ugot_core::{health::{scrub, Health, Incident, Network, State}, now_ms, Account, AuthKind, Event, Protocol, Provider, SendStatus};
use std::{collections::{HashMap, HashSet}, sync::Arc, time::{Duration, Instant}};

/// How long everything waits. Tests are in more of a hurry.
#[doc(hidden)]
#[derive(Clone)]
pub struct Pace {
    /// Between two checks of an account whose server does not report news by itself.
    pub poll: Duration,
    /// The first pause after a failure. It doubles up to `longest`.
    pub retry: Duration,
    pub longest: Duration,
    /// Repeating a rejected login can lock the mailbox.
    pub rejected: Duration,
    /// How long changed mail that no folder has is looked for.
    pub grace: Duration,
    /// Longest silence accepted from a server that owes an answer.
    pub answer: Duration,
    /// How long an account may be searched on its server.
    pub search: Duration,
    /// How often the network and the clock are looked at.
    pub tick: Duration,
    /// How long mail does not come in, with the Mac awake and online, before the user is told.
    pub alarm: Duration,
    /// The same for a message that does not go out.
    pub send_alarm: Duration,
    /// What names the way out of this Mac, or `None` without one.
    pub network: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}
impl Default for Pace {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self { poll: s(120), retry: s(5), longest: s(300), rejected: s(30 * 60), grace: s(10), answer: crate::net::IO, search: s(90), tick: s(3), alarm: s(15 * 60), send_alarm: s(5 * 60), network: Arc::new(way_out) }
    }
}
impl std::fmt::Debug for Pace { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Pace") } }
impl Pace {
    pub fn pause(&self, failures: u32) -> Duration { (self.retry * (1 << failures.saturating_sub(1).min(10))).min(self.longest) }
}

/// Setting, `bool`: whether to tell the user when mail stops coming in or going out. On if missing.
pub const NOTIFY: &str = "notify_trouble";
/// Messages in the outbox the user was told about.
const TOLD: &str = "told_unsent";
/// The clock went this much further than the time the Mac was awake.
const SLEPT: i64 = 20_000;

/// The primary network service: its router, addresses and interface. A tunnel
/// without a default route, such as a tailnet, is not a way out. Asks the system, not the network.
#[cfg(target_os = "macos")]
fn way_out() -> Option<String> {
    use system_configuration::dynamic_store::SCDynamicStoreBuilder;
    let store = SCDynamicStoreBuilder::new("Ugot").build();
    let at = |k: &str| store.get(k).map(|v| format!("{v:?}"));
    let (four, six) = (at("State:/Network/Global/IPv4"), at("State:/Network/Global/IPv6"));
    (four.is_some() || six.is_some()).then(|| format!("{four:?} {six:?}"))
}
/// The address this computer would use to reach the internet. Connecting a UDP socket only looks up the route and sends
/// nothing; the two addresses are kept for documentation and belong to nobody.
#[cfg(any(target_os = "linux", windows))]
fn way_out() -> Option<String> {
    let from = |own: &str, to: &str| { let s = std::net::UdpSocket::bind(own).ok()?; s.connect(to).ok()?; s.local_addr().ok().map(|a| a.ip()).filter(|a| !a.is_loopback() && !a.is_unspecified()) };
    let (four, six) = (from("0.0.0.0:0", "192.0.2.1:9"), from("[::]:0", "[2001:db8::1]:9"));
    // The router too: another network may hand out the same address.
    let router: String = if cfg!(windows) { String::new() } else { std::fs::read_to_string("/proc/net/route").unwrap_or_default().lines().filter_map(|l| { let mut f = l.split_whitespace(); let (card, to, by) = (f.next()?, f.next()?, f.next()?); (to == "00000000").then(|| format!(" {card} {by}")) }).collect() };
    (four.is_some() || six.is_some()).then(|| format!("{four:?} {six:?}{router}"))
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn way_out() -> Option<String> { Some(String::new()) }

impl Shared {
    pub(crate) fn state_of(&self, e: &Error) -> State {
        match e {
            Error::NoBridge => State::NoBridge,
            Error::Network(_) if (self.services.pace.network)().is_none() => State::Offline,
            Error::Network(_) | Error::Unsure(_) => State::Silent,
            Error::Busy(_) => State::Busy,
            Error::SignIn(_) => State::SignIn,
            _ => State::Problem,
        }
    }

    fn change(&self, account: i64, sending: bool, f: impl FnOnce(&mut Health)) {
        let Ok((before, now)) = self.store.update_health(account, f) else { return };
        let (b, n) = if sending { (&before.sending, &now.sending) } else { (&before.receiving, &now.receiving) };
        // Written down when it begins, turns into something else and ends, not at every try.
        let news = match (b.trouble, n.trouble) { (None, None) => false, (Some(_), Some(_)) => b.state != n.state, _ => true };
        if news { let _ = self.store.add_incident(Incident { at: now_ms(), account_id: Some(account), sending, state: n.state, detail: n.detail.as_deref().map(scrub) }); }
        let calm = |h: &Health| { let mut h = h.clone(); (h.receiving.ok_at, h.sending.ok_at) = (None, None); h };
        if calm(&before) != calm(&now) { self.store.emit(Event::Changed); }
    }

    /// An attempt begins. In trouble it stays trouble until the server answers.
    pub fn receiving_starts(&self, account: i64) {
        self.change(account, false, |h| {
            let l = &mut h.receiving;
            if l.trouble.is_some() { l.next_try = None; } else { l.state = State::Connecting; }
        });
    }
    pub fn fetching(&self, account: i64, done: usize, total: usize) { self.check_moves(account); self.change(account, false, |h| { h.receiving.state = State::Fetching; h.receiving.trouble = None; h.receiving.detail = None; h.progress = (total > 0).then_some((done, total)); }); }
    pub fn received(&self, account: i64) { self.change(account, false, |h| { h.receiving.ok(now_ms()); h.progress = None; }); self.let_in(account); }
    /// A sign of life while resting.
    pub fn heard(&self, account: i64) { let _ = self.store.update_health(account, |h| if h.receiving.state == State::Ok { h.receiving.ok_at = Some(now_ms()) }); }
    pub fn not_received(&self, account: &Account, e: &Error, pause: Duration) {
        let state = self.state_of(e);
        self.change(account.id, false, |h| { h.receiving.failed(state, one_line(&e.to_string(), 400), now_ms() + pause.as_millis() as i64, now_ms()); h.progress = None; });
    }
    /// The sending server took a message, or would have.
    pub fn can_send(&self, account: i64, sent: bool) { self.change(account, true, |h| { h.sending.ok(now_ms()); if sent { h.sent_at = Some(now_ms()); } }); }
    pub fn not_sent(&self, account: &Account, e: &Error, pause: Duration) {
        let state = self.state_of(e);
        self.change(account.id, true, |h| h.sending.failed(state, one_line(&e.to_string(), 400), now_ms() + pause.as_millis() as i64, now_ms()));
    }

    /// Signs in to the sending server and leaves again.
    pub async fn try_sending(self: Arc<Self>, id: i64) {
        let Ok(Some(account)) = self.store.account(id) else { return };
        // Its provider said no, and only the user can change that.
        if self.cannot_send(id).is_some() || !lock(&self.probing).insert(id) { return; }
        let _ = self.store.update_health(id, |h| if h.sending.trouble.is_some() { h.sending.next_try = None });
        let r: Result<()> = async {
            if account.settings.protocol == Protocol::Jmap { return jmap_sync::may_send(&self, &account).await; }
            let s: smtp::Smtp = self.smtp(&account).await?;
            s.quit().await;
            Ok(())
        }.await;
        match r.map_err(Error::explained) {
            Ok(()) => self.can_send(id, false),
            // There is a second way for these, which only a real message can try.
            Err(Error::SignIn(_)) if account.provider == Provider::Microsoft && account.auth == AuthKind::OAuth => {}
            Err(e) => {
                let n = { let mut t = lock(&self.tries); let n = t.entry(-id).or_default(); *n += 1; *n };
                self.not_sent(&account, &e, if matches!(e, Error::SignIn(_)) { self.services.pace.rejected } else { self.services.pace.pause(n) });
            }
        }
        if self.store.health(id).sending.trouble.is_none() { lock(&self.tries).remove(&-id); }
        lock(&self.probing).remove(&id);
    }

    /// Whatever connection there was may be dead, so everyone starts afresh.
    fn renew(&self) {
        for w in lock(&self.workers).values() { w.wake.renew(); }
        for id in lock(&self.workers).keys() { let _ = self.store.update_health(*id, |h| if h.sending.trouble.is_some() && h.sending.state != State::SignIn { h.sending.next_try = Some(now_ms()) }); }
        let _ = self.store.hurry_postponed(None);
    }
}

#[derive(Default)]
struct Alarm { lasted: Duration, told: bool }

/// Looks at the clock and the network, and tells the user about what does not heal by itself.
pub(crate) async fn watch(shared: Arc<Shared>) {
    let pace = shared.services.pace.clone();
    let mut net = (pace.network)();
    let _ = shared.store.set_network(Network { online: net.is_some(), since: now_ms() });
    let (mut awake, mut clock, mut doubt) = (Instant::now(), now_ms(), false);
    let (mut accounts, mut messages) = (HashMap::<i64, Alarm>::new(), HashMap::<i64, Duration>::new());
    loop {
        tokio::time::sleep(pace.tick).await;
        let passed = awake.elapsed();
        let slept = now_ms() - clock - passed.as_millis() as i64 > SLEPT;
        (awake, clock) = (Instant::now(), now_ms());
        let now = (pace.network)();
        // Between two networks there is none for a moment.
        if now.is_none() && net.is_some() && !doubt { doubt = true; continue; }
        doubt = false;
        if now.is_some() != net.is_some() {
            let _ = shared.store.set_network(Network { online: now.is_some(), since: clock });
            let _ = shared.store.add_incident(Incident { at: clock, account_id: None, sending: false, state: if now.is_some() { State::Ok } else { State::Offline }, detail: None });
        }
        if now != net || slept { log::info!("{}", if slept { "woke up" } else { "the network changed" }); shared.renew(); }
        net = now;
        for id in lock(&shared.workers).keys().copied().collect::<Vec<_>>() {
            let l = shared.store.health(id).sending;
            let due = l.trouble.is_some() && l.state != State::SignIn && l.next_try.is_some_and(|t| t <= clock);
            // Otherwise the message itself is the try.
            if due && !shared.store.outgoing().is_ok_and(|o| o.iter().any(|o| o.account_id == id && o.tried && o.status != SendStatus::Failed)) {
                shared.tasks.keep(tokio::spawn(crate::net::PATIENCE.scope(pace.answer, shared.clone().try_sending(id))));
            }
        }
        if net.is_some() { alarms(&shared, passed, &mut accounts, &mut messages); }
    }
}

fn alarms(shared: &Shared, passed: Duration, accounts: &mut HashMap<i64, Alarm>, messages: &mut HashMap<i64, Duration>) {
    let (store, pace) = (&shared.store, &shared.services.pace);
    let wanted = store.setting::<bool>(NOTIFY).ok().flatten().unwrap_or(true);
    let all = store.accounts().unwrap_or_default();
    let (mut lost, mut back) = (vec![], vec![]);
    accounts.retain(|id, _| all.iter().any(|a| a.id == *id));
    for a in &all {
        let l = store.health(a.id).receiving;
        if l.trouble.is_none() {
            // Trying to connect is no answer yet.
            if l.state == State::Ok || l.state == State::Fetching { if accounts.remove(&a.id).is_some_and(|x| x.told) { back.push(a.title().to_string()); } }
            continue;
        }
        let x = accounts.entry(a.id).or_default();
        x.lasted += passed;
        if x.lasted >= pace.alarm && !x.told && wanted { x.told = true; lost.push((a.title().to_string(), l.state)); }
    }
    let alert = |tag: String, title: String, text: String| store.emit(Event::Alert { tag, title, text });
    let names = |v: &[String]| v.join(", ");
    match &lost[..] {
        [] => {}
        [(name, s)] => alert(format!("status:{name}"), t!("{name} is not getting mail"), if *s == State::SignIn { t!("It needs you to sign in again.").into() } else { t!("Ugot keeps trying. Mail that was sent to you is not lost.").into() }),
        many => alert("status:all".into(), n!(many.len(), "{n} account is not getting mail", "{n} accounts are not getting mail"), t!("{}. Ugot keeps trying.", names(&many.iter().map(|x| x.0.clone()).collect::<Vec<_>>()))),
    }
    if !back.is_empty() && wanted { alert(if let [one] = &back[..] { format!("status:{one}") } else { "status:all".into() }, t!("Mail is coming in again").into(), names(&back)); }

    let Ok(out) = store.outgoing() else { return };
    messages.retain(|id, _| out.iter().any(|o| o.id == *id));
    let known: HashSet<i64> = store.setting(TOLD).ok().flatten().unwrap_or_default();
    let mut told: HashSet<i64> = known.iter().copied().filter(|id| out.iter().any(|o| o.id == *id)).collect();
    for o in out.iter().filter(|o| o.tried) {
        let lasted = messages.entry(o.id).or_default();
        *lasted += passed;
        let failed = o.status == SendStatus::Failed;
        if !failed && *lasted < pace.send_alarm || !wanted || !told.insert(o.id) { continue; }
        let name = all.iter().find(|a| a.id == o.account_id).map(|a| a.title().to_string()).unwrap_or_default();
        alert(format!("unsent:{}", o.id), t!("A message was not sent").into(), if failed { t!("{name}: open the outbox to see why.") } else { t!("{name}: Ugot keeps trying. It waits in the outbox.") });
    }
    if told != known { let _ = store.set_setting(TOLD, &told); }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn asks_the_system_and_gets_the_same_answer_twice() { assert_eq!(super::way_out(), super::way_out()); }
    #[test]
    fn waits_longer_after_every_failure_up_to_a_limit() {
        let p = super::Pace::default();
        assert_eq!([0, 1, 2, 3, 6, 7, 60].map(|n| p.pause(n).as_secs()), [5, 5, 10, 20, 160, 300, 300]);
    }
}
