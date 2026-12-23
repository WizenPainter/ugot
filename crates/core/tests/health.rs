use ugot_core::{health::*, *};

fn world() -> (Store, i64) {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    (s, a)
}

#[test]
fn trouble_keeps_its_beginning_and_ends_with_an_answer() {
    let (s, a) = world();
    assert_eq!(s.health(a), Health::default());
    s.update_health(a, |h| h.receiving.ok(100)).unwrap();
    s.update_health(a, |h| h.receiving.failed(State::Silent, "gone".into(), 300, 200)).unwrap();
    let (before, now) = s.update_health(a, |h| h.receiving.failed(State::Offline, "no route".into(), 500, 400)).unwrap();
    assert_eq!((before.receiving.state, now.receiving.trouble, now.receiving.ok_at, now.receiving.next_try), (State::Silent, Some(200), Some(100), Some(500)));
    assert_eq!(s.health(a).sending, Lane::default());
    s.update_health(a, |h| h.receiving.ok(600)).unwrap();
    assert_eq!(s.health(a).receiving, Lane { state: State::Ok, ok_at: Some(600), ..Lane::default() });
}

#[test]
fn current_means_a_recent_answer() {
    let mut h = Health::default();
    assert!(!h.is_current(1_000));
    h.receiving.ok(1_000);
    assert!(h.is_current(2_000) && !h.is_current(1_000 + CURRENT));
    h.receiving.state = State::Connecting;
    assert!(h.is_current(2_000));
    h.receiving.failed(State::SignIn, "no".into(), 0, 1_500);
    assert_eq!(h.warning(2_000, |t| t.to_string()).unwrap(), "sign-in needed, last checked 1000");
}

#[test]
fn a_removed_account_leaves_nothing_and_a_damaged_note_does_no_harm() {
    let (s, a) = world();
    s.update_health(a, |h| h.receiving.ok(1)).unwrap();
    s.delete_account(a).unwrap();
    assert_eq!(s.health(a), Health::default());
    s.update_health(a, |h| h.receiving.ok(1)).unwrap();
    assert_eq!(s.health(a), Health::default(), "a worker that was still busy");
    let (s, a) = world();
    s.set_setting(&format!("health:{a}"), &"damaged").unwrap();
    s.update_health(a, |h| h.sending.ok(5)).unwrap();
    assert_eq!(s.health(a).sending.ok_at, Some(5));
    for i in 0..300 { s.add_incident(Incident { at: i, account_id: Some(a), sending: false, state: State::Ok, detail: None }).unwrap(); }
    let all = s.incidents();
    assert_eq!((all.len(), all[0].at), (200, 299));
}

#[test]
fn postponed_mail_hurries_but_mail_for_later_does_not() {
    let (s, a) = world();
    let d = Draft { account_id: a, to: vec!["x@test.dev".into()], ..Draft::default() };
    let far = now_ms() + 86_400_000;
    let (later, stuck) = (s.enqueue(&d, far).unwrap(), s.enqueue(&d, 0).unwrap());
    s.claim_due(now_ms()).unwrap();
    assert!(s.send_again(stuck).is_err(), "it is on its way");
    s.send_postponed(stuck, far, "no answer").unwrap();
    assert!(s.claim_due(now_ms()).unwrap().is_empty());
    s.hurry_postponed(Some(a + 1)).unwrap();
    assert!(s.claim_due(now_ms()).unwrap().is_empty(), "another account");
    s.hurry_postponed(Some(a)).unwrap();
    assert_eq!(s.claim_due(now_ms()).unwrap().iter().map(|o| o.id).collect::<Vec<_>>(), [stuck]);
    s.send_failed(stuck, "no such user").unwrap();
    s.hurry_postponed(None).unwrap();
    assert!(s.claim_due(now_ms()).unwrap().is_empty(), "refused is not postponed");
    s.send_again(stuck).unwrap();
    assert_eq!(s.claim_due(now_ms()).unwrap().len(), 1);
    assert!(s.outgoing().unwrap().iter().any(|o| o.id == later && !o.tried));
}
