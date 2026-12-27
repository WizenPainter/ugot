//! From the final review of 0.1.5.
use super::*;

fn told(events: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> { refusals(|| events.try_recv().ok()) }
fn wait(a: &App, secs: u64, f: impl Fn(&App) -> bool) -> bool { let end = Instant::now() + Duration::from_secs(secs); while !f(a) { if Instant::now() > end { return false; } std::thread::sleep(Duration::from_millis(30)); } true }
fn shown(a: &App) -> String { [View::Inbox, View::Archive, View::Trash, View::Spam].into_iter().map(|v| (v, a.subjects(v))).filter(|x| !x.1.is_empty()).map(|(v, s)| format!("{v:?}={s:?}")).collect::<Vec<_>>().join(" ") }

/// The junk folder is no longer to be seen, as when Gmail is told not to show it. The person empties Spam here.
#[test]
fn u1_the_junk_folder_is_hidden() {
    let mut wrong = vec![];
    for google in [true, false] {
        let mails = [ana("g1", "Offer 1", 1.0), ana("g2", "Offer 2", 2.0), ana("g3", "Offer 3", 3.0), ana("g4", "Real", 4.0)];
        let (a, junk) = if google { (gmail(&mails, &[]), "[Gmail]/Spam") } else { (App::new(Fixture::start(FULL, with_folders(&mails, json!({ "Archive": { "special-use": "\\Archive" }, "Junk": { "special-use": "\\Junk" } })), "")), "Junk") };
        for s in ["Offer 1", "Offer 2", "Offer 3"] { a.store.act(Action::Spam, &[a.id(s)]).unwrap(); }
        a.until("spam", |a| a.clean() && a.server.ids(junk).len() == 3);
        a.again();
        let mut events = a.store.subscribe();
        a.server.call(json!({ "op": "remove", "path": junk }));
        a.engine.shutdown();
        let mut a = a;
        a.engine = Engine::start_with(a.store.clone(), a.secrets.clone(), Config::default(), a.server.services()).unwrap();
        for _ in 0..3 { a.again(); std::thread::sleep(Duration::from_millis(200)); }
        println!("U1 google {google}: hidden, shown {}", shown(&a));
        for round in 1..=3 {
            let ids = [View::Spam, View::Trash].into_iter().flat_map(|v| a.store.discarded(v, None, None).unwrap().0).collect::<Vec<_>>();
            let n = a.store.purge(&ids).unwrap();
            let ended = wait(&a, 10, App::clean);
            for _ in 0..4 { a.again(); std::thread::sleep(Duration::from_millis(200)); }
            println!("U1 google {google}: round {round}, {n} deleted for good, ended {ended}, shown {}, told {:?}", shown(&a), told(&mut events));
            if shown(&a).contains("Offer") { wrong.push(format!("google {google}, round {round}: {}", shown(&a))); }
            for t in [View::Archive, View::Inbox].into_iter().flat_map(|v| a.view(v)).filter(|t| t.subject.starts_with("Offer")).collect::<Vec<_>>() { a.store.act(Action::Trash, &[t.id]).unwrap(); }
            let ended = wait(&a, 10, App::clean);
            println!("U1 google {google}: thrown away again, ended {ended}, shown {}", shown(&a));
        }
    }
    assert!(wrong.is_empty(), "deleted for good, and shown again: {wrong:#?}");
}
