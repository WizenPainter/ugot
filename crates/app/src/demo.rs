//! `ugot --demo`: an in-memory mailbox of invented mail, for trying the app
//! and testing it without touching a real account.

use ugot_core::*;
use ugot_core::health::{Incident, Network, State};

pub fn store() -> Result<Store> {
    let s = Store::open_in_memory()?;
    let ep = |host: &str, port| Endpoint::new(host, port, Security::Tls);
    let mut folders = vec![];
    for (email, provider) in [("alex@example.com", Provider::Imap), ("alex.demo@example.org", Provider::Google), ("alex@example.net", Provider::Microsoft)] {
        let a = s.save_account(NewAccount { email: email.into(), name: "Alex Rivera".into(), provider, auth: AuthKind::Password,
            settings: ServerSettings::imap(ep("imap.example.com", 993), ep("smtp.example.com", 465), email) })?;
        let (label, group) = match provider { Provider::Google => ("Gmail", "Personal"), Provider::Microsoft => ("Hotmail", "Work/Clients"), _ => ("Studio", "Work") };
        if label == "Studio" { s.set_account_profile(a.id, "Alex Rivera", "Alex Rivera\nRivera Studio")? }
        s.set_account_place(a.id, label, group)?;
        for r in Role::NEEDED.iter().chain([&Role::Spam]) { s.add_folder(a.id, r.as_str(), *r)?; }
        s.set_account_status(a.id, AccountStatus::Ok, None)?;
        heal(&s, a.id);
        folders.push((a.clone(), s.folders(a.id)?));
    }
    let now = now_ms();
    let mut uid = 0;
    let mut add = |acc: usize, role: Role, from: (&str, &str), subject: &str, text: &str, html: &str, hours: i64, seen: bool, cat: Option<Category>, refs: Vec<String>| -> Result<String> {
        uid += 1;
        let (a, f) = &folders[acc];
        let id = format!("<demo-{uid}@example.com>");
        let plan = subject.contains("floor plan");
        let list = matches!(cat, Some(Category::Promotions | Category::Updates));
        s.ingest(&IncomingMessage {
            account_id: a.id, folder_id: f.iter().find(|f| f.role == role).unwrap().id, uid, role, seen, flagged: uid % 17 == 3,
            message_id: id.clone(), references: refs, subject: subject.into(), from: Address::new(from.0, from.1), reply_to: if from.1.contains("parcel") { vec![Address::new("Parcel claims", "claims@pay-parcel.example")] } else { vec![] },
            to: vec![if role == Role::Sent { Address::new("Marta Lind", "marta@studio.example") } else { Address::new("Alex Rivera", a.email.clone()) }], cc: if plan { vec![Address::new("Ines Moreau", "ines@moreau.example"), Address::new("Tom Becker", "tom@becker.example"), Address::new("", "permits@town.example")] } else { vec![] },
            bcc: if plan && role == Role::Sent { vec![Address::new("Olu Adeyemi", "olu@adeyemi.example")] } else { vec![] }, date: now - hours * 3_600_000, text: text.into(), html: html.into(),
            attachments: if subject.contains("floor plan") { vec![Attachment { part: "2".into(), filename: "Floor plan.pdf".into(), mime: "application/pdf".into(), size: 482_113 }] } else { vec![] },
            category: cat, unsubscribe: list.then(|| "mailto:leave@lists.example.com?subject=unsubscribe".into()), list_id: list, bulk: list, extra: Extra { utc_offset: match from.0 { "Jonas Weber" => Some(480), "Priya Nair" => Some(330), _ => None }, ..Default::default() },
        })?;
        Ok(id)
    };
    let one = add(0, Role::Inbox, ("Marta Lind", "marta@studio.example"), "Updated floor plan for the second level", "Hi Alex,\n\nHere is the floor plan with the kitchen moved to the north side. Could you check the window positions before Thursday?\n\nThe survey is at https://studio.example/survey?id=42.\n\nMarta", "", 30, true, None, vec![])?;
    let two = add(0, Role::Sent, ("Alex Rivera", "alex@example.com"), "Re: Updated floor plan for the second level", "Looks good. The east window is 20 cm too far left, I think.\n\nAlex", "", 26, true, None, vec![one.clone()])?;
    add(0, Role::Inbox, ("Marta Lind", "marta@studio.example"), "Re: Updated floor plan for the second level", "You're right, fixed now. New version attached.\n\nMarta", "", 1, false, None, vec![one, two])?;
    add(1, Role::Inbox, ("Jonas Weber", "jonas@weber.example"), "Dinner on Friday?", "Are you two free on Friday? I found a small place by the harbour.\n\nJonas", "", 3, false, None, vec![])?;
    let sale = r#"<html><head><meta http-equiv="refresh" content="0;url=https://evil.example/"><style>body{background:#f3efe6}</style></head><body><table width="100%" style="padding:24px"><tr><td align="center"><h1 style="font-family:Georgia;color:#234">Autumn boots, 30% off</h1><p>Two days only, in store and online.</p><img src="https://images.example/boots.jpg" width="320" height="200" alt="Brown boots"><p><a target="_blank" href="https://shop.example/boots?utm=1" style="background:#234;color:#fff;padding:10px 22px;text-decoration:none">See the boots</a></p><img src="https://track.example/pixel.gif" width="1" height="1"><script>document.body.innerHTML='SCRIPT RAN'</script></td></tr></table></body></html>"#;
    add(1, Role::Inbox, ("Northline Shoes", "news@northline.example"), "Autumn boots, 30% off", "Autumn boots, 30% off. Two days only.", sale, 5, false, Some(Category::Promotions), vec![])?;
    add(2, Role::Inbox, ("Parcel Service (help@parcel.example)", "no-reply@parcel-track.example"), "Your parcel arrives tomorrow", "Your parcel arrives tomorrow between 10:00 and 13:00.", "<p>Your parcel arrives <b>tomorrow</b> between 10:00 and 13:00.</p>", 7, false, Some(Category::Updates), vec![])?;
    let people = [("Ines Moreau", "ines@moreau.example"), ("Tom Becker", "tom@becker.example"), ("Priya Nair", "priya@nair.example"), ("Olu Adeyemi", "olu@adeyemi.example"),
        ("Carla Ruiz", "carla@ruiz.example"), ("Hugo Lindqvist", "hugo@lindqvist.example"), ("Mina Park", "mina@park.example")];
    let topics = [
        ("Notes from this morning", "Three things from this morning: the stairs move to the left, the client wants oak, and we need a date for the site visit."),
        ("Invoice for October", "Attached is the invoice for October. The travel costs are on a separate line this time, as you asked."),
        ("Question about the lease", "The landlord would extend the lease by two years if we answer this week. Does that still suit you?"),
        ("Photos from the weekend", "I sorted the photos from the weekend. The ones by the lake came out best, have a look when you have a minute."),
        ("Draft of the contract", "Here is the draft of the contract. I marked the two paragraphs I am not sure about in yellow."),
        ("Moving the meeting to 15:00", "Could we move the meeting to 15:00? The train from Hamburg gets in later than planned."),
        ("Samples have arrived", "The tile samples are here. The grey one is darker than in the catalogue, so please come and see it in daylight."),
        ("Lunch next week?", "I am in town from Tuesday to Thursday next week. Lunch near your office?"),
    ];
    let cats = [None, None, Some(Category::Updates), None, Some(Category::Social), Some(Category::Promotions)];
    for i in 0..400i64 {
        let (p, t) = (people[(i * 3 % 7) as usize], topics[(i * 5 % 8) as usize]);
        add((i % 3) as usize, Role::Inbox, p, t.0, &format!("Hi Alex,\n\n{}\n\n{}", t.1, p.0.split(' ').next().unwrap_or_default()), "", 10 + i * 5, i > 9, cats[(i * 11 % 6) as usize], vec![])?;
    }
    let bait = r#"<p>Dear customer, your account is <b>limited</b>.</p><p><img src="https://evil.example/seen.gif"><a href="https://evil.example/login">Confirm your details</a></p>"#;
    add(0, Role::Spam, ("Account Service", "help@secure-login.example"), "Your account is limited", "Dear customer, confirm your details.", bait, 6, false, None, vec![])?;
    add(1, Role::Spam, ("Lucky Draw", "win@prizes.example"), "You have won", "Claim your prize today.", "", 30, true, None, vec![])?;
    drop(add);
    file(&s, &folders)?;
    let account_id = folders[0].0.id;
    s.save_draft(&Draft { account_id, to: vec!["ines@moreau.example".into()], subject: "Question about the lease".into(), body: "Hi Ines,\n\nCould you send me the signed copy?\n\nAlex".into(), author: Author::Ai, ..Default::default() })?;
    Ok(s)
}

/// Folders and labels of the user's own, with some mail in them.
fn file(s: &Store, accounts: &[(Account, Vec<Folder>)]) -> Result<()> {
    use ugot_core::{actions::Action, folders::{FolderStyle, FoundFolder}};
    let names: [&[&str]; 3] = [&["Clients", "Clients/Lind", "Clients/Moreau", "Suppliers"], &["Family", "Receipts", "Travel", "Travel/Lisbon"], &["Contracts", "Household"]];
    for ((a, _), names) in accounts.iter().zip(names) {
        s.set_folder_style(a.id, &FolderStyle { delimiter: "/".into(), prefix: "".into(), ..Default::default() }, a.provider == Provider::Google)?;
        s.found_folders(a.id, &names.iter().map(|n| FoundFolder { path: n.to_string(), name: n.to_string(), kind: Default::default() }).collect::<Vec<_>>())?;
        let own: Vec<UserFolder> = s.user_folders()?.into_iter().filter(|f| f.account_id == a.id).collect();
        // Older mail, so that the first page of the inbox stays as it is.
        let old: Vec<i64> = s.threads(&ThreadQuery { accounts: Some(vec![a.id]), limit: 1000, ..ThreadQuery::new(View::Inbox) })?.threads.iter().skip(60).map(|t| t.id).collect();
        for (f, some) in own.iter().zip(old.chunks(7)) { s.act(Action::Move(f.id), some)?; }
        if a.labels { for (f, some) in own.iter().rev().zip(old.chunks(5)) { s.act(Action::Label(f.id), &some[..2])?; } }
        s.act(Action::MarkUnread, &old[..1])?;
        for m in s.dirty(a.id)? { s.clear_dirty(m.id, m.version)?; }
    }
    // And some that show in the list at once.
    let gmail = &accounts[1].0;
    let label = |name: &str| s.user_folders().map(|v| v.into_iter().find(|f| f.name == name).map_or(0, |f| f.id));
    let top: Vec<i64> = s.threads(&ThreadQuery { accounts: Some(vec![gmail.id]), limit: 12, ..ThreadQuery::new(View::Inbox) })?.threads.iter().map(|t| t.id).collect();
    s.act(Action::Label(label("Family")?), &top[..1])?;
    s.act(Action::Label(label("Travel/Lisbon")?), &top[..1])?;
    s.act(Action::Label(label("Receipts")?), &top[3..5])?;
    for m in s.dirty(gmail.id)? { s.clear_dirty(m.id, m.version)?; }
    Ok(())
}

pub fn heal(s: &Store, id: i64) {
    let _ = s.set_account_status(id, AccountStatus::Ok, None);
    let _ = s.update_health(id, |h| { h.receiving.ok(now_ms()); h.sending.ok(now_ms()); h.progress = None; h.sent_at.get_or_insert(now_ms() - 5_400_000); });
    if s.network().is_some_and(|n| !n.online) { let _ = s.set_network(Network { online: true, since: now_ms() }); }
}
/// There is no server here to answer now and then.
pub fn breathe(s: &Store, accounts: &[Account]) {
    for a in accounts { if s.health(a.id).receiving.ok_at.is_some_and(|t| now_ms() - t > 120_000) { let _ = s.update_health(a.id, |h| if h.receiving.state == State::Ok { h.receiving.ok_at = Some(now_ms()) } else if h.receiving.trouble.is_some() { h.receiving.next_try = Some(now_ms() + 40_000) }); } }
}

/// For the window tests: series of other people on two CalDAV servers, one that is known to write to the host and one that nobody knows yet, a
/// private event, and a calendar of this Mac, which keeps nothing private. The first server answers after a moment.
#[cfg(feature = "driver")]
fn club(s: &Store) -> Result<()> {
    use ugot_core::{calendar::{days::{date, moment, spot}, repeats::write_time, sync::{Item, Remote, Source, What}, Answer, Entry, EventDraft, Found, Guest, Origin}, zones::Zone};
    let z = Zone::here();
    let monday = { let t = spot(&z, now_ms()).0; t - chrono::Datelike::weekday(&date(t)).num_days_from_monday() as i32 };
    let draft = |calendar_id, title: &str, day: i32, minute: i32| { let start = moment(&z, monday + day, minute); EventDraft { calendar_id, title: title.into(), start, end: start + 3_600_000, zone: z.id.clone(), ..Default::default() } };
    s.add_event(&EventDraft { private: true, ..draft(s.calendars()?[0].id, "Doctor", 1, 840) })?;
    let source = |origin, title: &str, username: &str| s.save_calendar_source(&Source { id: 0, origin, account_id: None, title: title.into(), address: format!("https://{title}.example/"), username: username.into(), secret: String::new(), mails: false, checked_at: None, error: None });
    let found = |id, name: &str, color| s.found_calendars(id, &[Remote { remote_id: name.into(), name: name.into(), color: Some(color), writable: true }]).map(|k| k[0].id);
    found(source(Origin::System, "mac", "")?.id, "On this Mac", 0x0EA5E9)?;
    let mut known = 0;
    for (club, name, title, minute, color) in [("evenings", "Evenings", "Reading group", 1020, 0x7C3AED), ("choir", "Choir", "Rehearsal", 1200, 0xDB2777)] {
        let (me, host) = (format!("alex@{club}.example"), format!("ann@{club}.example"));
        let src = source(Origin::CalDav, club, &me)?;
        let k = found(src.id, name, color)?;
        if club == "evenings" { s.server_serves(src.id, true)?; known = k }
        let guest = |name: &str, email: &str, organizer| Guest { email: email.into(), name: name.into(), answer: Answer::Yes, organizer };
        let d = EventDraft { repeats: "FREQ=DAILY;COUNT=30".into(), guests: vec![guest("Ann Berg", &host, true), guest("Alex Rivera", &me, false)], ..draft(k, title, -7, minute) };
        let at = |t: i64| write_time(t / 1000);
        let raw = ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//club//EN", "BEGIN:VEVENT", &format!("UID:{club}@example"), &format!("DTSTART:{}Z", at(d.start)), &format!("DTEND:{}Z", at(d.end)), &format!("SUMMARY:{title}"), "RRULE:FREQ=DAILY;COUNT=30",
            &format!("ORGANIZER;CN=Ann Berg:mailto:{host}"), &format!("ATTENDEE;CN=Ann Berg;PARTSTAT=ACCEPTED:mailto:{host}"), &format!("ATTENDEE;CN=Alex Rivera;PARTSTAT=ACCEPTED:mailto:{me}"), "END:VEVENT", "END:VCALENDAR", ""].join("\r\n");
        let entry = Entry { me: Some(me), ..Entry::new(d) };
        s.came_down(k, &[Item { remote_id: format!("{club}.ics"), etag: "1".into(), raw: Some(raw), what: What::Event { found: Found { uid: format!("{club}@example"), entry, times: vec![] }, whole: true } }], None, "")?;
    }
    let s = s.clone();
    std::thread::spawn(move || while let Ok(all) = s.calendar_uploads(known) {
        for p in all { let name = p.remote_id.clone().unwrap_or_else(|| format!("new-{}", p.id)); if s.went_up(&p, &name, "2", None, false, &[]).is_err() { return } }
        std::thread::sleep(std::time::Duration::from_millis(1500));
    });
    Ok(())
}

/// `ugot --demo offline|outage|signin|busy|sending|fetching`: what trouble looks like.
pub fn trouble(s: &Store, what: &str) -> Result<()> {
    let (accounts, now) = (s.accounts()?, now_ms());
    let min = |n: i64| now - n * 60_000;
    let fail = |a: &Account, sending: bool, state: State, detail: &str, since: i64| -> Result<()> {
        s.update_health(a.id, |h| { let l = if sending { &mut h.sending } else { &mut h.receiving }; l.ok_at = Some(since - 60_000); l.failed(state, detail.into(), now + 38_000, since) })?;
        s.add_incident(Incident { at: since, account_id: Some(a.id), sending, state, detail: Some(detail.into()) })
    };
    let [studio, gmail, hotmail] = &accounts[..] else { return Ok(()) };
    let send = |a: &Account, subject: &str| s.enqueue(&Draft { account_id: a.id, to: vec!["marta@example.com".into()], subject: subject.into(), body: "See you there.".into(), ..Draft::default() }, 0);
    match what {
        "offline" => {
            s.set_network(Network { online: false, since: min(12) })?;
            s.add_incident(Incident { at: min(12), account_id: None, sending: false, state: State::Offline, detail: None })?;
            for a in &accounts { fail(a, false, State::Offline, "could not reach the server: no route to host", min(12))? }
        }
        "signin" => { fail(gmail, false, State::SignIn, "The mail server refused this sign-in (Invalid credentials)", min(3))? }
        "busy" => fail(hotmail, false, State::Busy, "the server is not taking connections: Too many connections", min(4))?,
        "sending" => {
            fail(studio, true, State::Silent, "could not reach smtp.example.com: timed out", min(6))?;
            let (a, b) = (send(studio, "Floor plan for Thursday")?, send(gmail, "Dinner on Friday")?);
            s.claim_due(now)?;
            s.send_postponed(a, now + 38_000, "could not reach smtp.example.com: timed out")?;
            s.send_failed(b, "Nothing was sent, because the server refused marta@example.com: 550 No such user")?;
        }
        #[cfg(feature = "driver")]
        "club" => club(s)?,
        "fetching" => { s.update_health(hotmail.id, |h| { h.receiving = Default::default(); h.receiving.state = State::Fetching; h.progress = Some((125, 840)) })?; }
        _ => {
            s.add_incident(Incident { at: min(95), account_id: Some(gmail.id), sending: false, state: State::Busy, detail: Some("Too many connections".into()) })?;
            s.add_incident(Incident { at: min(93), account_id: Some(gmail.id), sending: false, state: State::Ok, detail: None })?;
            fail(hotmail, false, State::Silent, "could not reach imap.example.com: timed out", min(9))?;
        }
    }
    Ok(())
}
