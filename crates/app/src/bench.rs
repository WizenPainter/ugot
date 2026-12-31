//! `ugot --bench FILE`: how long keys take on a mailbox of 100,000 invented messages. Only with the feature `bench`.
//!
//! A time runs from the key press to the end of drawing the frame that shows what it did. The
//! screen shows that frame at its next refresh, up to 16 ms later, which is not included.

use crate::app::{Ugot, Place, Scope};
use ugot_core::*;
use ugot_core::View;
use gpui_kit::*;
use std::{path::Path, time::{Duration, Instant}};

const MESSAGES: i64 = 100_000;
const WORDS: &[&str] = &["invoice", "meeting", "harbour", "window", "contract", "kitchen", "survey", "Thursday", "delivery", "garden", "proposal", "budget", "review", "photo", "ticket", "holiday", "update", "question", "report", "draft", "station", "lease", "payment", "team", "project",
    "schedule", "north", "second", "level", "please", "before", "after", "between", "around", "small", "large", "quiet", "early", "the", "a", "of", "and", "for", "with", "your", "our", "is", "was", "will", "have"];

/// The same mailbox every time.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn of(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
    fn words(&mut self, n: usize) -> String { (0..n).map(|_| WORDS[self.of(WORDS.len())]).collect::<Vec<_>>().join(" ") }
}

fn person(i: usize) -> Address {
    const FIRST: &[&str] = &["Ana", "Bo", "Carla", "Dan", "Eve", "Farid", "Greta", "Hugo", "Ines", "Jonas", "Klara", "Luis", "Marta", "Nils", "Olu", "Priya", "Quinn", "Rosa", "Sven", "Tom"];
    const LAST: &[&str] = &["Lind", "Weber", "Moreau", "Becker", "Nair", "Adeyemi", "Ruiz", "Olsen", "Kaya", "Novak", "Rossi", "Silva", "Meyer"];
    Address::new(format!("{} {}", FIRST[i % FIRST.len()], LAST[i / FIRST.len() % LAST.len()]), if i % 4 == 0 { format!("news{i}@shop{}.example", i % 300) } else { format!("person{i}@company{}.example", i % 700) })
}

pub struct Maker { dice: Dice, accounts: Vec<(Account, Vec<Folder>)>, n: i64, recent: Vec<(usize, String, String, usize)> }
impl Maker {
    fn new(s: &Store, n: i64) -> ugot_core::Result<Self> {
        let mut accounts = vec![];
        for a in s.accounts()? { let f = s.folders(a.id)?; accounts.push((a, f)) }
        Ok(Self { dice: Dice(0x9E37_79B9_7F4A_7C15 ^ n as u64), accounts, n, recent: vec![] })
    }
    fn message(&mut self, date: i64, fresh: bool) -> IncomingMessage {
        self.n += 1;
        let n = self.n;
        let d = &mut self.dice;
        // Two of five answer something recent, and a few conversations grow very long.
        let (acc, refs, subject, who) = match self.recent.len() {
            0 => (0, vec![], d.words(5), 1),
            k if d.of(5) < 2 => { let i = if d.of(3) == 0 { 0 } else { d.of(k) }; let r = &self.recent[i]; (r.0, vec![r.1.clone()], format!("Re: {}", r.2), r.3) }
            _ => { let w = d.of(12_000); let count = 2 + d.of(6); (d.of(self.accounts.len()), vec![], d.words(count), if d.of(3) == 0 { w % 60 } else { w }) }
        };
        let id = format!("<made-{n}@example.com>");
        if refs.is_empty() { self.recent.push((acc, id.clone(), subject.clone(), who)); if self.recent.len() > 400 { let i = 1 + d.of(399); self.recent.remove(i); } }
        if n % 9_000 == 0 && !self.recent.is_empty() { self.recent.remove(0); }
        let (account, folders) = &self.accounts[acc];
        let me = Address::new("Alex Rivera", account.email.clone());
        let role = if fresh { ugot_core::Role::Inbox } else { match d.of(100) { 0..=21 => ugot_core::Role::Inbox, 22..=79 => ugot_core::Role::Archive, 80..=95 => ugot_core::Role::Sent, _ => ugot_core::Role::Trash } };
        let text = { let n = 20 + d.of(180); d.words(n) };
        let html = match d.of(20) {
            0 => format!("<html><head><style>td{{font:14px Georgia}}</style></head><body><table width=600>{}</table></body></html>", (0..160).map(|i| format!("<tr><td style=\"padding:12px;background:#f{}f3ef\"><h2>{}</h2><p>{}</p><a href=\"https://shop.example/{i}\">{}</a><img src=\"https://shop.example/{i}.png\" width=80 height=60></td></tr>", i % 10, d.words(4), d.words(28), d.words(2))).collect::<String>()),
            1..=10 => format!("<div style=\"font-family:Arial\">{}</div><blockquote>{}</blockquote>", (0..8).map(|_| format!("<p>{}</p>", d.words(24))).collect::<String>(), d.words(200)),
            _ => String::new(),
        };
        let from = person(who);
        let list = who % 4 == 0;
        IncomingMessage {
            account_id: account.id, folder_id: folders.iter().find(|f| f.role == role).map_or(0, |f| f.id), uid: n as u32, role, seen: !fresh && d.of(12) != 0, flagged: d.of(60) == 0, message_id: id, references: refs, subject,
            from: if role == ugot_core::Role::Sent { me.clone() } else { from.clone() }, reply_to: vec![], to: vec![if role == ugot_core::Role::Sent { from } else { me }], cc: if d.of(6) == 0 { (0..3).map(|_| person(d.of(12_000))).collect() } else { vec![] }, bcc: vec![], date, text, html,
            attachments: if d.of(12) == 0 { vec![Attachment { part: "2".into(), filename: format!("{}.pdf", d.words(2)), mime: "application/pdf".into(), size: 90_000 }] } else { vec![] },
            category: None, unsubscribe: list.then(|| "https://shop.example/leave?u=1".into()), list_id: list, bulk: list, extra: Default::default(),
        }
    }
}

/// Makes the mailbox once; later runs use a copy of it.
pub fn store(path: &Path) -> ugot_core::Result<Store> {
    let made = path.with_extension("made");
    let key = [7; 32];
    if !made.exists() {
        let t = Instant::now();
        let _ = std::fs::remove_file(path);
        let s = Store::open(path, &key)?;
        for (i, (email, provider)) in [("alex@work.example", Provider::Imap), ("alex@studio.example", Provider::Google), ("alex@home.example", Provider::Google), ("alex@hot.example", Provider::Microsoft)].into_iter().enumerate() {
            let e = Endpoint::new("imap.example.com", 993, Security::Tls);
            let a = s.save_account(NewAccount { email: email.into(), name: "Alex Rivera".into(), provider, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, email) })?;
            s.set_account_place(a.id, ["Work", "Studio", "Home", "Hotmail"][i], if i < 2 { "Work" } else { "Personal" })?;
            for r in ugot_core::Role::NEEDED.iter().chain([&ugot_core::Role::Spam]) { s.add_folder(a.id, r.as_str(), *r)?; }
            use ugot_core::folders::{FolderStyle, FoundFolder};
            s.set_folder_style(a.id, &FolderStyle { delimiter: "/".into(), prefix: "".into(), ..Default::default() }, provider == Provider::Google)?;
            s.found_folders(a.id, &(0..25).map(|i| FoundFolder { path: format!("Folder {i}"), name: format!("Folder {i}"), kind: Default::default() }).collect::<Vec<_>>())?;
            s.set_account_status(a.id, AccountStatus::Ok, None)?;
            crate::demo::heal(&s, a.id);
        }
        let (mut m, now) = (Maker::new(&s, 0)?, now_ms());
        let messages = std::env::var("BENCH_MESSAGES").ok().and_then(|n| n.parse().ok()).unwrap_or(MESSAGES);
        for i in 0..messages {
            // Two years, more of it lately.
            let age = (messages - i) as f64 / messages as f64;
            s.ingest(&m.message(now - (age * age * 730. * 86_400_000.) as i64 - 60_000, false))?;
            if i % 10_000 == 9_999 { eprintln!("made {} in {:.0?}", i + 1, t.elapsed()) }
        }
        for (n, a) in s.accounts()?.iter().enumerate() {
            let own: Vec<i64> = s.user_folders()?.iter().filter(|f| f.account_id == a.id).map(|f| f.id).collect();
            let old = s.thread_ids(&ThreadQuery { accounts: Some(vec![a.id]), ..ThreadQuery::new(View::Archive) })?;
            for (f, some) in own.iter().zip(old.chunks(150)) { s.act(if a.labels { actions::Action::Label(*f) } else { actions::Action::Move(*f) }, some)?; }
            for m in s.dirty(a.id)? { s.clear_dirty(m.id, m.version)?; }
            eprintln!("filed {n}");
        }
        drop(s);
        std::fs::copy(path, &made).map_err(|e| Error::Invalid(e.to_string()))?;
    } else if std::env::var_os("BENCH_KEEP").is_none() {
        for x in ["db-wal", "db-shm"] { let _ = std::fs::remove_file(path.with_extension(x)); }
        std::fs::copy(&made, path).map_err(|e| Error::Invalid(e.to_string()))?;
    }
    let s = Store::open(path, &key)?;
    if std::env::var_os("BENCH_PARTS").is_some() { parts(&s); std::process::exit(0) }
    Ok(s)
}

#[derive(Default)]
struct Times(Vec<(&'static str, Vec<f64>)>);
impl Times {
    fn add(&mut self, what: &'static str, t: Duration) {
        let ms = t.as_secs_f64() * 1000.;
        match self.0.iter_mut().find(|x| x.0 == what) { Some(x) => x.1.push(ms), None => self.0.push((what, vec![ms])) }
    }
    fn print(&mut self) {
        println!("{:<44} {:>4} {:>8} {:>8} {:>8}", "ms from key to drawn frame", "n", "median", "p95", "worst");
        for (what, v) in &mut self.0 {
            v.sort_by(f64::total_cmp);
            let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
            println!("{what:<44} {:>4} {:>8.1} {:>8.1} {:>8.1}", v.len(), at(0.5), at(0.95), at(1.));
        }
    }
}

/// What each question to the database costs, to see where a slow key comes from.
fn parts(s: &Store) {
    let q = |v, category, limit| ThreadQuery { category, limit, ..ThreadQuery::new(v) };
    let find = |q| drop(s.find(&ugot_core::search::Look { query: ugot_core::search::Query::read(q), limit: 200, excerpts: 30, ..Default::default() }));
    let each: &[(&str, &dyn Fn())] = &[
        ("accounts", &|| drop(s.accounts())), ("groups", &|| drop(s.groups())), ("unread_counts", &|| drop(s.unread_counts())), ("user_folders", &|| drop(s.user_folders())), ("folder_unread", &|| drop(s.folder_unread())),
        ("drafts, outbox", &|| { let _ = (s.drafts(), s.outbox()); }), ("setting", &|| drop(s.setting::<bool>("always_images"))),
        ("inbox tab, 100", &|| drop(s.threads(&q(View::Inbox, Some(Category::Primary), 100)))), ("inbox tab, 1 (the scan)", &|| drop(s.threads(&q(View::Inbox, Some(Category::Primary), 1)))), ("inbox tab, all ids", &|| drop(s.thread_ids(&q(View::Inbox, Some(Category::Primary), 0)))),
        ("archive, 100", &|| drop(s.threads(&q(View::Archive, None, 100)))), ("archive, 1", &|| drop(s.threads(&q(View::Archive, None, 1)))), ("sent, 1", &|| drop(s.threads(&q(View::Sent, None, 1)))),
        ("search 'i'", &|| drop(s.search("i", None, 200))), ("search 'inv'", &|| drop(s.search("inv", None, 200))), ("search 'invoice'", &|| drop(s.search("invoice", None, 200))), ("search 'the'", &|| drop(s.search("the", None, 200))),
        ("find 'i'", &|| find("i")), ("find 'inv'", &|| find("inv")), ("find 'invoice -meeting'", &|| find("invoice -meeting")), ("find 'has:pdf'", &|| find("has:pdf")),
    ];
    let big = s.search("re", None, 100_000).unwrap().into_iter().max_by_key(|t| t.count).unwrap();
    let c = crate::html::Colors { text: "#000".into(), muted: "#000".into(), border: "#000".into(), accent: "#000".into(), chip: "#000".into() };
    for _ in 0..3 {
        let t = Instant::now();
        let open = s.thread(big.id).unwrap().unwrap();
        let read = t.elapsed();
        let html = crate::html::conversation(&open.messages, false, &c, &crate::html::Around { accounts: &[], known: &Default::default(), unsure: &Default::default() });
        println!("the longest conversation: {} messages, read {read:.1?}, page of {} KB {:.1?}", open.messages.len(), html.len() / 1024, t.elapsed() - read);
    }
    println!("{:<30} {:>8} ms", "one question", "median");
    for (what, f) in each {
        let mut v: Vec<f64> = (0..9).map(|_| { let t = Instant::now(); f(); t.elapsed().as_secs_f64() * 1000. }).collect();
        v.sort_by(f64::total_cmp);
        println!("{what:<30} {:>8.2}", v[4]);
    }
}

fn busy_weeks(s: &Store) -> ugot_core::Result<()> {
    use crate::{calendar::{moment, spot, week_of}, zones::Zone};
    use ugot_core::calendar::EventDraft;
    let z = Zone::here();
    let (monday, mut dice) = (week_of(spot(&z, now_ms()).0, chrono::Weekday::Mon), Dice(77));
    let cals = [s.calendars()?[0].id, s.add_calendar("Second")?, s.add_calendar("Third")?];
    let mut n = 0;
    for day in monday - 7..monday + 21 {
        for i in 0..if (day - monday).rem_euclid(7) < 5 { 13 } else { 7 } {
            let start = moment(&z, day, 8 * 60 + dice.of(44) as i32 * 15);
            s.add_event(&EventDraft { calendar_id: cals[i % 3], title: dice.words(3), start, end: start + (1 + dice.of(7) as i64) * 900_000, zone: z.id.clone(), place: if i % 3 == 0 { dice.words(2) } else { String::new() }, all_day: false, notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() })?;
            if (monday..monday + 7).contains(&day) { n += 1 }
        }
    }
    println!("events in the week: {n}");
    Ok(())
}

struct Bench { window: AnyWindowHandle, view: Entity<Ugot>, times: Times }
impl Bench {
    fn draw(&self, cx: &mut AsyncApp) { let _ = self.window.update(cx, |_, window, cx| { window.draw(cx).clear(cx) }); }
    async fn rest(&self, ms: u64, cx: &mut AsyncApp) { cx.background_executor().timer(Duration::from_millis(ms)).await }
    /// Until nothing is under way any more, so that the next time starts clean.
    async fn calm(&self, cx: &mut AsyncApp) { self.rest(90, cx).await; self.shown(cx).await; }
    async fn shown(&self, cx: &mut AsyncApp) {
        loop {
            if !self.view.read_with(cx, |v, _| v.busy()) { break }
            self.rest(1, cx).await;
        }
        self.draw(cx);
    }
    fn keys(&self, keys: &str, cx: &mut AsyncApp) {
        for k in keys.split(' ') { let k = Keystroke::parse(k.to_string().leak()).unwrap_or_else(|_| panic!("{k} is no key")); let _ = self.window.update(cx, |_, window, cx| { window.dispatch_keystroke(k, cx); }); }
    }
    async fn time(&mut self, what: &'static str, keys: &str, cx: &mut AsyncApp) {
        let t = Instant::now();
        self.keys(keys, cx);
        self.shown(cx).await;
        self.times.add(what, t.elapsed());
        if std::env::var_os("BENCH_SLOW").is_some() && t.elapsed() > Duration::from_millis(8) { eprintln!("  slow: {keys} in \"{what}\", {:.1?}", t.elapsed()) }
        self.calm(cx).await;
    }
    fn with(&self, cx: &mut AsyncApp, f: impl FnOnce(&mut Ugot, &mut Window, &mut Context<Ugot>)) { let _ = self.window.update(cx, |_, window, cx| self.view.update(cx, |v, cx| f(v, window, cx))); }
    /// Presses by the clock, whether or not the last one is done, as a held key or a person in a hurry does.
    async fn hurry(&mut self, what: &'static str, keys: &[&str], n: usize, every: u64, cx: &mut AsyncApp) {
        let start = Instant::now();
        for i in 0..n {
            let due = start + Duration::from_millis(every * i as u64);
            if let Some(w) = due.checked_duration_since(Instant::now()) { cx.background_executor().timer(w).await }
            self.keys(keys[i % keys.len()], cx);
            self.shown(cx).await;
            self.times.add(what, due.elapsed());
            if due.elapsed() > Duration::from_millis(60) { eprintln!("  slow: {} at {i} in \"{what}\", {:.0?} after it was due", keys[i % keys.len()], due.elapsed()) }
        }
        self.calm(cx).await;
    }
    /// Weeks of about 80 events each, many of them side by side.
    async fn calendar(&mut self, cx: &mut AsyncApp) {
        self.with(cx, |v, _, _| if let Err(e) = busy_weeks(&v.store) { panic!("{e}") });
        self.keys("escape", cx); self.keys("g i", cx); self.calm(cx).await;
        self.time("calendar opens (g c)", "g c", cx).await;
        for _ in 0..6 { self.keys("g i", cx); self.calm(cx).await; self.time("calendar opens again (g c)", "g c", cx).await }
        for _ in 0..60 {
            self.with(cx, |_, _, cx| cx.notify());
            let t = Instant::now();
            self.draw(cx);
            self.times.add("calendar: one frame of a full week", t.elapsed());
        }
        for _ in 0..30 { self.time("calendar: next event (down)", "down", cx).await }
        self.keys("escape", cx); self.calm(cx).await;
        for _ in 0..10 { self.time("calendar: next week (j)", "j", cx).await; self.time("calendar: week before (k)", "k", cx).await }
        for _ in 0..6 { self.time("calendar: day (d)", "d", cx).await; self.time("calendar: week (w)", "w", cx).await }
        for _ in 0..6 { self.time("calendar: month (m)", "m", cx).await; self.time("calendar: month after (j)", "j", cx).await; self.keys("k", cx); self.calm(cx).await; self.keys("w", cx); self.calm(cx).await }
        self.keys("down", cx); self.calm(cx).await;
        for i in 0..20 { self.time("calendar: move an event (alt-down)", if i % 2 == 0 { "alt-down" } else { "alt-up" }, cx).await }
        self.keys("escape", cx); self.keys("escape", cx); self.calm(cx).await;
        self.keys("c", cx); self.calm(cx).await;
        for c in "lunch tomorrow 1pm 45m".chars() { self.time("calendar: typing an event, each letter", &if c == ' ' { "space".to_string() } else { c.to_string() }, cx).await }
        self.keys("escape", cx); self.keys("escape", cx); self.keys("g i", cx); self.calm(cx).await;
    }
    async fn run(&mut self, began: Instant, cx: &mut AsyncApp) {
        self.shown(cx).await;
        self.times.add("start of the program to the list", std::env::var("BENCH_T0").ok().and_then(|t| t.parse::<i64>().ok()).map_or(began.elapsed(), |t| Duration::from_millis((now_ms() - t).max(0) as u64)));
        if std::env::var_os("BENCH_START").is_some() { return }
        if std::env::var_os("BENCH_CALENDAR").is_some() { return self.calendar(cx).await }
        self.rest(1500, cx).await;
        for _ in 0..60 { self.time("next (j)", "j", cx).await }
        for _ in 0..30 { self.time("previous (k)", "k", cx).await }
        self.hurry("j held down, 30 a second", &["j"], 150, 33, cx).await;
        self.hurry("k held down, 30 a second", &["k"], 100, 33, cx).await;
        for _ in 0..25 {
            let t = Instant::now();
            self.keys("j", cx);
            self.shown(cx).await;
            loop { let ready = self.view.read_with(cx, |v, _| v.page.as_ref().is_none_or(|p| p.ready())); if ready || t.elapsed() > Duration::from_secs(3) { break } self.rest(1, cx).await }
            self.times.add("next, until the mail is laid out", t.elapsed());
            self.calm(cx).await;
        }
        for _ in 0..30 { self.time("archive (e)", "e", cx).await }
        for _ in 0..30 { self.time("undo (z)", "z", cx).await }
        for _ in 0..20 { self.time("delete", "backspace", cx).await }
        for _ in 0..20 { self.time("star (s)", "s", cx).await }
        self.hurry("archive, 8 a second", &["e"], 40, 125, cx).await;
        for _ in 0..5 {
            self.with(cx, |v, _, cx| { let ids = v.thread_query(500).map(|q| v.store.thread_ids(&q).unwrap().into_iter().take(500).collect::<Vec<_>>()).unwrap_or_default(); v.marked.set(ids); cx.notify() });
            self.calm(cx).await;
            self.time("archive 500 selected", "e", cx).await;
            self.time("undo 500", "z", cx).await;
        }
        for _ in 0..4 { for k in ["cmd-2", "cmd-3", "cmd-5", "cmd-1"] { self.time("switch account (cmd-1 to 9)", k, cx).await } }
        for _ in 0..12 { self.time("switch tab", "tab", cx).await }
        for _ in 0..4 { for (n, k) in [("go to archive", "g e"), ("go to sent", "g t"), ("go to starred", "g s"), ("go to inbox", "g i")] { self.time(n, k, cx).await } }
        let folders: Vec<_> = self.view.read_with(cx, |v, _| v.store.user_folders().unwrap_or_default().iter().step_by(9).map(|f| (f.account_id, f.id)).collect());
        for (a, f) in folders {
            let t = Instant::now();
            self.with(cx, |v, window, cx| v.go(Place::Folder(f), Scope::Account(a), window, cx));
            self.shown(cx).await;
            self.times.add("open a folder", t.elapsed());
            self.calm(cx).await;
        }
        self.keys("g i", cx); self.with(cx, |v, window, cx| v.go(Place::Mail(View::Inbox), Scope::All, window, cx)); self.calm(cx).await;
        for _ in 0..8 { self.time("only unread", "shift-u", cx).await }
        for word in ["invoice", "the", "garden b", "from:ana"] {
            self.keys("/", cx); self.calm(cx).await;
            for c in word.chars() { self.time("search, each letter", &if c == ' ' { "space".to_string() } else if c == ':' { ":".into() } else { c.to_string() }, cx).await }
            self.time("end of search", "escape", cx).await;
            self.with(cx, |v, window, cx| { v.focus.clone().focus(window, cx); v.run(crate::commands::Cmd::Back, window, cx) }); self.calm(cx).await;
        }
        for _ in 0..6 {
            self.time("command palette opens", "cmd-k", cx).await;
            for c in ["i", "n", "v", "o"] { self.time("command palette, each letter", c, cx).await }
            self.keys("escape", cx); self.keys("escape", cx); self.calm(cx).await;
        }
        for _ in 0..6 {
            for (n, k) in [("write a message (c)", "c"), ("sender's card (p)", "p"), ("settings", "cmd-,"), ("reply (r)", "r")] {
                self.time(n, k, cx).await;
                self.keys("escape", cx); self.calm(cx).await;
                self.with(cx, |v, window, cx| { v.composer = None; v.settings = None; v.focus.clone().focus(window, cx) }); self.calm(cx).await;
            }
        }
        for _ in 0..6 { for (n, k) in [("newsletters (g n)", "g n"), ("get to zero (shift-e)", "shift-e")] { self.time(n, k, cx).await; self.keys("escape", cx); self.calm(cx).await } }
        let mut long: Vec<_> = self.view.read_with(cx, |v, _| v.store.search("re", None, 100_000).unwrap()).into_iter().map(|t| (t.count, t.id)).collect();
        long.sort_unstable_by(|a, b| b.cmp(a));
        let hundred = long.iter().rposition(|t| t.0 >= 100).unwrap_or(0);
        for (what, after, id) in [("open 100 messages in one conversation", "  until they are laid out", long[hundred].1), ("open 1,200 messages in one conversation", "   until they are laid out", long[0].1)] {
            for _ in 0..4 {
                let t = Instant::now();
                self.with(cx, |v, window, cx| v.show_mail(id, window, cx));
                self.shown(cx).await;
                self.times.add(what, t.elapsed());
                loop { let ready = self.view.read_with(cx, |v, _| v.page.as_ref().is_none_or(|p| p.ready())); if ready || t.elapsed() > Duration::from_secs(20) { break } self.rest(1, cx).await }
                self.times.add(after, t.elapsed());
                self.rest(300, cx).await;
                self.keys("j", cx);
                self.rest(300, cx).await;
            }
        }
        self.calendar(cx).await;
        // A thousand messages arrive as they do from a server, in batches, while the user goes on.
        let store = self.view.read_with(cx, |v, _| v.store.clone());
        let work = std::thread::spawn(move || {
            let mut m = Maker::new(&store, 10 * MESSAGES).unwrap();
            let t = Instant::now();
            for i in 0..1000 {
                if let Some(id) = store.ingest(&m.message(now_ms(), true)).unwrap() { if i % 5 == 0 { store.announce(id).unwrap(); } }
                if i % 25 == 24 { store.emit(Event::Changed); std::thread::sleep(Duration::from_millis(60)); }
            }
            t.elapsed()
        });
        self.hurry("keys while 1,000 messages arrive", &["j", "j", "e", "j", "k", "s"], 60, 110, cx).await;
        while !work.is_finished() { self.hurry("keys while 1,000 messages arrive", &["j", "j", "e", "j", "k", "s"], 6, 110, cx).await }
        println!("(they took {:.1?})", work.join().unwrap());
    }
}

pub fn start(view: Entity<Ugot>, began: Instant, window: &mut Window, cx: &mut App) {
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        let mut b = Bench { window, view, times: Times::default() };
        b.run(began, cx).await;
        b.times.print();
        std::process::exit(0);
    }).detach();
}
