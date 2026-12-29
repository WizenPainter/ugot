// Wrote the files beside it: put at the end of crates/mail/tests/calendar.rs of the tag v0.1.6 and run with OUT=<folder>. Not built here.
#[test]
fn zz_write() {
    let out = std::path::PathBuf::from(std::env::var("OUT").unwrap());
    let t = zones::rfc3339("2027-03-01T09:00:00Z").unwrap();
    let week = 7 * D;
    // ---- Google
    let (gw, g) = google_server(goo());
    { let mut g = g.lock().unwrap();
      let mk = |title: &str, n: i64, more: Value| { let mut v = gev(title, t + n * 2 * H); merge(&mut v, &more); v };
      g.put("clinic", mk("G Clinic", 0, json!({ "visibility": "private", "colorId": "11" })));
      g.put("secret", mk("G Secret", 1, json!({ "visibility": "confidential" })));
      g.put("wait", mk("G Wait", 2, json!({ "visibility": "private", "colorId": "3" })));
      let mut f = mk("G Flight", 3, json!({})); f["start"]["timeZone"] = "Europe/Madrid".into(); f["end"]["timeZone"] = "Asia/Tokyo".into(); g.put("flight", f);
      g.put("open", mk("G Open", 4, json!({ "visibility": "public", "colorId": "99" })));
      g.put("lunch", mk("G Lunch", 5, json!({})));
      let r = json!({ "visibility": "private", "colorId": "5", "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=5"] });
      g.put("class", mk("G Class", 6, r.clone()));
      g.put("choir", mk("G Choir", 7, r.clone()));
      let once = |of: &str, title: &str, n: i64| { let at = t + n * 2 * H + week; let mut v = gev(title, at); merge(&mut v, &json!({ "recurringEventId": of, "originalStartTime": { "dateTime": iso(at) }, "visibility": "private", "colorId": "7", "iCalUID": format!("{of}@google.com") })); (format!("{of}_{}", iso(at).replace(['-', ':'], "")), v) };
      let (id, v) = once("class", "G Class late", 6); g.put(&id, v);
      let (id, v) = once("choir", "G Choir late", 7); g.put(&id, v); }
    // ---- Microsoft, which 0.1.6 did not ask for these two
    let m = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "ms@test.dev".into(), ..Ms::default() }));
    fn strip(v: &mut Value) { match v { Value::Object(m) => { m.remove("sensitivity"); m.remove("originalEndTimeZone"); m.values_mut().for_each(strip) } Value::Array(a) => a.iter_mut().for_each(strip), _ => {} } }
    let mw = { let m = m.clone(); Web::start(move |q| { let mut r = graph(&m, q); if q.method == "GET" { if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) { strip(&mut v); r.body = v.to_string() } } r }) };
    { let mut m = m.lock().unwrap();
      let mk = |title: &str, n: i64, more: Value| { let mut v = mev(title, t + n * 2 * H + D); v["organizer"]["emailAddress"]["address"] = "ms@test.dev".into(); v["sensitivity"] = "normal".into(); v["originalEndTimeZone"] = "UTC".into(); merge(&mut v, &more); v };
      m.put("clinic", mk("M Clinic", 0, json!({ "sensitivity": "private" })));
      m.put("secret", mk("M Secret", 1, json!({ "sensitivity": "personal" })));
      m.put("wait", mk("M Wait", 2, json!({ "sensitivity": "private" })));
      m.put("flight", mk("M Flight", 3, json!({ "originalEndTimeZone": "Tokyo Standard Time", "showAs": "oof" })));
      m.put("lunch", mk("M Lunch", 5, json!({})));
      for (id, title, n) in [("class", "M Class", 6), ("choir", "M Choir", 7)] {
          let at = t + n * 2 * H + D;
          let mut v = mk(title, n, json!({ "sensitivity": "private", "recurrence": { "pattern": { "type": "weekly", "interval": 1, "daysOfWeek": ["tuesday"], "firstDayOfWeek": "monday" }, "range": { "type": "numbered", "numberOfOccurrences": 5, "startDate": &iso(at)[..10] } } }));
          let mut x = mk(&format!("{title} late"), n, json!({ "sensitivity": "private" }));
          let day = iso(at + week)[..10].to_string();
          x["id"] = format!("{id}~{day}").into(); x["type"] = "exception".into(); x["occurrenceId"] = format!("OID.{id}.{day}").into(); x["originalStart"] = iso(at + week).into(); x["seriesMasterId"] = id.into();
          x["start"] = json!({ "dateTime": format!("{}.0000000", &iso(at + week)[..19]), "timeZone": "UTC" }); x["end"] = json!({ "dateTime": format!("{}.0000000", &iso(at + week + H)[..19]), "timeZone": "UTC" });
          v["exceptionOccurrences"] = json!([x]); v["cancelledOccurrences"] = json!([]); m.put(id, v);
      } }
    // ---- CalDAV
    let (dw, d) = dav_server(Dav::default());
    { let mut d = d.lock().unwrap();
      let at = |n: i64| t + n * 2 * H + 2 * D;
      d.put("clinic.ics", &event("clinic@x", "D Clinic", at(0), "CLASS:PRIVATE\r\nCOLOR:red\r\n"));
      d.put("secret.ics", &event("secret@x", "D Secret", at(1), "CLASS:CONFIDENTIAL\r\nCOLOR:papayawhip\r\n"));
      d.put("wait.ics", &event("wait@x", "D Wait", at(2), "CLASS:PRIVATE\r\nCOLOR:purple\r\n"));
      let z = |n: i64, k: i64| format!("DTSTART;TZID=Europe/Madrid:{}\r\nDTEND;TZID=Asia/Tokyo:{}\r\n", calendar::repeats::write_time(zones::local(at(n), &zones::zone("Europe/Madrid").unwrap())), calendar::repeats::write_time(zones::local(at(n) + k * H, &zones::zone("Asia/Tokyo").unwrap())));
      let e = event("flight@x", "D Flight", at(3), ""); let (a, b) = (e.find("DTSTART").unwrap(), e.find("SUMMARY").unwrap()); d.put("flight.ics", &format!("{}{}{}", &e[..a], z(3, 12), &e[b..]));
      d.put("lunch.ics", &event("lunch@x", "D Lunch", at(5), ""));
      for (id, title, n) in [("class", "D Class", 6), ("choir", "D Choir", 7)] {
          let a = event(&format!("{id}@x"), title, at(n), "RRULE:FREQ=WEEKLY;COUNT=5\r\nCLASS:CONFIDENTIAL\r\nCOLOR:gold\r\n");
          let b = event(&format!("{id}@x"), &format!("{title} late"), at(n) + week, &format!("RECURRENCE-ID:{}Z\r\nCLASS:CONFIDENTIAL\r\nCOLOR:gold\r\n", stamp(at(n) + week)));
          let (from, to) = (b.find("BEGIN:VEVENT").unwrap(), b.find("END:VCALENDAR").unwrap());
          d.put(&format!("{id}.ics"), &a.replace("END:VCALENDAR", &format!("{}END:VCALENDAR", &b[from..to])));
      } }
    // ---- the Mac
    let mac = Mac::new(Access::Allowed, Access::Allowed);
    let on = |title: &str, n: i64| draft(0, title, t + n * 2 * H + 3 * D);
    mac.has("lunch", on("S Lunch", 0)); mac.has("wait", on("S Wait", 1)); mac.has("away", on("S Away", 2));
    mac.has("call", EventDraft { place: "https://discord.gg/abcdef".into(), ..on("S Call", 3) });

    let mut s = Services { system: System(Some(mac.clone())), google_calendar: gw.url("/cal/"), graph_calendar: mw.url("/me/"), ..Services::default() };
    (s.google.auth_url, s.google.token_url, s.microsoft.auth_url, s.microsoft.token_url) = (gw.url("/auth"), gw.url("/token"), mw.url("/auth"), mw.url("/token"));
    let path = out.join("0.1.6.db");
    let _ = std::fs::remove_file(&path);
    let (store, secrets) = (Store::open(&path, &[7; 32]).unwrap(), Arc::new(MemorySecrets::default()));
    let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
    let engine = Engine::start_with(store.clone(), secrets.clone(), Config { google: client(), microsoft: client(), google_calendar: true, ..Config::default() }, s).unwrap();
    let u = Ugot { engine, store, secrets };
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    for (mail, p) in [("me@test.dev", Provider::Google), ("ms@test.dev", Provider::Microsoft)] { let a = u.store.save_account(NewAccount { email: mail.into(), name: String::new(), provider: p, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), mail) }).unwrap(); sign_in(&u, a.id).unwrap(); }
    connect(&u, &dw);
    block_on(u.engine.add_system_calendars()).unwrap();
    let kept: BTreeMap<String, String> = u.store.calendar_sources().unwrap().iter().filter(|s| !s.secret.is_empty()).map(|s| (s.secret.clone(), u.secrets.get(&s.secret).unwrap().unwrap())).collect();
    u.engine.shutdown();
    std::thread::sleep(Duration::from_millis(500));
    // Without the network: nobody hears of these before the update.
    let all = u.store.occurrences(t - D, t + 40 * D).unwrap();
    println!("{:#?}", all.iter().map(|o| (o.event.title.clone(), o.event.start)).collect::<Vec<_>>());
    for title in ["G Wait", "M Wait", "D Wait", "S Wait", "S Call"] { let o = all.iter().find(|o| o.event.title == title).unwrap(); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: format!("{title} 2"), ..o.event.clone() }).unwrap(); }
    for title in ["G Choir late", "M Choir late", "D Choir late"] { let o = all.iter().find(|o| o.event.title == title).unwrap(); u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { title: format!("{title} 2"), ..o.event.clone() }).unwrap(); }
    let o = all.iter().find(|o| o.event.title == "S Away").unwrap(); u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    let state = json!({ "dav_port": dw.port, "secrets": kept,
        "google": { "n": g.lock().unwrap().n, "events": g.lock().unwrap().events }, "microsoft": { "n": m.lock().unwrap().n, "events": m.lock().unwrap().events },
        "dav": { "n": d.lock().unwrap().n, "files": d.lock().unwrap().files }, "mac": mac.events.lock().unwrap().iter().map(|e| json!([e.0, e.1, e.2])).collect::<Vec<_>>() });
    std::fs::write(out.join("0.1.6.json"), serde_json::to_string_pretty(&state).unwrap()).unwrap();
}

/// The second one, 0.1.6-waits: every kind of change waits, and then 0.1.6 sends all of it. What it asked of the services is written down too.
#[test]
fn zz_waits() {
    let out = std::path::PathBuf::from(std::env::var("OUT").unwrap());
    let t = zones::rfc3339("2027-03-01T06:00:00Z").unwrap();
    const NAMES: [&str; 12] = ["PrivAlert", "PrivPlace", "PrivMove", "Flight", "Flight2", "Invited", "Meeting", "Series", "Cut", "Gone", "Open", "PrivLater"];
    let private = |n: &str| n.starts_with("Priv") || n == "Invited" || n == "Series";
    let series = |n: &str| ["Series", "Cut", "Open"].contains(&n);
    // ---- Google
    let (gw, g) = google_server(goo());
    { let mut g = g.lock().unwrap();
      for (i, n) in NAMES.iter().enumerate() {
          let s = t + i as i64 * H; let mut v = gev(&format!("G {n}"), s);
          if private(n) { v["visibility"] = "private".into(); v["colorId"] = "11".into() }
          if n.starts_with("Flight") { v["start"]["timeZone"] = "Europe/Madrid".into(); v["end"] = json!({ "dateTime": iso(s + 13 * H), "timeZone": "Asia/Tokyo" }) }
          if series(n) { v["recurrence"] = json!(["RRULE:FREQ=DAILY;COUNT=5"]) }
          if *n == "Invited" || *n == "Meeting" { let (h, o) = if *n == "Invited" { ("ann", "me") } else { ("me", "bo") }; v["organizer"] = json!({ "email": format!("{h}@test.dev"), "self": h == "me" }); v["attendees"] = json!([{ "email": format!("{h}@test.dev"), "organizer": true, "self": h == "me", "responseStatus": "accepted" }, { "email": format!("{o}@test.dev"), "self": o == "me", "responseStatus": "needsAction" }]); v["conferenceData"] = json!({ "conferenceId": "abc", "entryPoints": [{ "entryPointType": "video", "uri": "https://meet.google.com/abc" }] }) }
          g.put(&n.to_lowercase(), v);
      }
      // One private time in a series that is not.
      let at = t + 10 * H + D; let mut v = gev("G Secret time", at);
      merge(&mut v, &json!({ "recurringEventId": "open", "originalStartTime": { "dateTime": iso(at) }, "visibility": "private", "iCalUID": "open@google.com" }));
      g.put(&format!("open_{}", iso(at).replace(['-', ':'], "")), v); }
    // ---- Microsoft
    let m = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "ms@test.dev".into(), ..Ms::default() }));
    fn strip(v: &mut Value) { match v { Value::Object(m) => { m.remove("sensitivity"); m.remove("originalEndTimeZone"); m.values_mut().for_each(strip) } Value::Array(a) => a.iter_mut().for_each(strip), _ => {} } }
    let mw = { let m = m.clone(); Web::start(move |q| { let mut r = graph(&m, q); if q.method == "GET" { if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) { strip(&mut v); r.body = v.to_string() } } r }) };
    { let mut m = m.lock().unwrap();
      for (i, n) in NAMES.iter().enumerate() {
          let s = t + i as i64 * H; let mut v = mev(&format!("M {n}"), s);
          v["organizer"]["emailAddress"]["address"] = "ms@test.dev".into(); v["sensitivity"] = if private(n) { "private" } else { "normal" }.into(); v["originalEndTimeZone"] = "UTC".into();
          if n.starts_with("Flight") { v["originalStartTimeZone"] = "Romance Standard Time".into(); v["end"]["dateTime"] = iso(s + 13 * H)[..19].into(); v["originalEndTimeZone"] = "Tokyo Standard Time".into() }
          if series(n) { v["recurrence"] = json!({ "pattern": { "type": "daily", "interval": 1 }, "range": { "type": "numbered", "numberOfOccurrences": 5, "startDate": &iso(s)[..10], "recurrenceTimeZone": "UTC" } }) }
          if *n == "Invited" || *n == "Meeting" { let (h, o) = if *n == "Invited" { ("ann", "ms") } else { ("ms", "bo") }; v["isOrganizer"] = (h == "ms").into(); v["organizer"] = json!({ "emailAddress": { "address": format!("{h}@test.dev"), "name": h } }); v["attendees"] = json!([person(&format!("{o}@test.dev"), "none")]); v["isOnlineMeeting"] = true.into(); v["onlineMeeting"] = json!({ "joinUrl": "https://teams.microsoft.com/l/meetup-join/abc" }) }
          if *n == "Open" { let at = s + D; let day = iso(at)[..10].to_string(); let mut x = mev("M Secret time", at); merge(&mut x, &json!({ "id": format!("open~{day}"), "type": "exception", "occurrenceId": format!("OID.open.{day}"), "originalStart": iso(at), "seriesMasterId": "open", "sensitivity": "private", "originalEndTimeZone": "UTC", "organizer": { "emailAddress": { "address": "ms@test.dev", "name": "Me" } } })); v["exceptionOccurrences"] = json!([x]); v["cancelledOccurrences"] = json!([]) }
          m.put(&n.to_lowercase(), v);
      } }
    // ---- CalDAV
    let (dw, d) = dav_server(Dav::default());
    { let mut d = d.lock().unwrap();
      for (i, n) in NAMES.iter().enumerate() {
          let s = t + i as i64 * H; let mut more = String::new();
          if private(n) { more += "CLASS:PRIVATE\r\nCOLOR:tomato\r\n" }
          if series(n) { more += "RRULE:FREQ=DAILY;COUNT=5\r\n" }
          if *n == "Invited" { more += "ORGANIZER:mailto:ann@test.dev\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@test.dev\r\nCONFERENCE;VALUE=URI:https://meet.google.com/abc\r\n" }
          if *n == "Meeting" { more += "ORGANIZER:mailto:me@test.dev\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:bo@test.dev\r\n" }
          let mut f = event(&format!("{}@x", n.to_lowercase()), &format!("D {n}"), s, &more);
          if n.starts_with("Flight") { let (a, b) = (f.find("DTSTART").unwrap(), f.find("SUMMARY").unwrap()); let z = |n: &str, ms: i64| calendar::repeats::write_time(zones::local(ms, &zones::zone(n).unwrap())); f = format!("{}DTSTART;TZID=Europe/Madrid:{}\r\nDTEND;TZID=Asia/Tokyo:{}\r\n{}", &f[..a], z("Europe/Madrid", s), z("Asia/Tokyo", s + 13 * H), &f[b..]) }
          if *n == "Open" { let x = event("open@x", "D Secret time", s + D, &format!("RECURRENCE-ID:{}Z\r\nCLASS:PRIVATE\r\n", stamp(s + D))); let (a, b) = (x.find("BEGIN:VEVENT").unwrap(), x.find("END:VCALENDAR").unwrap()); f = f.replace("END:VCALENDAR", &format!("{}END:VCALENDAR", &x[a..b])) }
          d.put(&format!("{}.ics", n.to_lowercase()), &f);
      } }

    let services = || { let mut s = Services { system: System(None), google_calendar: gw.url("/cal/"), graph_calendar: mw.url("/me/"), ..Services::default() }; (s.google.auth_url, s.google.token_url, s.microsoft.auth_url, s.microsoft.token_url) = (gw.url("/auth"), gw.url("/token"), mw.url("/auth"), mw.url("/token")); s };
    let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
    let config = || Config { google: client(), microsoft: client(), google_calendar: true, ..Config::default() };
    let path = out.join("0.1.6-waits.db");
    let _ = std::fs::remove_file(&path);
    let (store, secrets) = (Store::open(&path, &[7; 32]).unwrap(), Arc::new(MemorySecrets::default()));
    let u = Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), config(), services()).unwrap(), store, secrets };
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    for (mail, p) in [("me@test.dev", Provider::Google), ("ms@test.dev", Provider::Microsoft)] { let a = u.store.save_account(NewAccount { email: mail.into(), name: String::new(), provider: p, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), mail) }).unwrap(); sign_in(&u, a.id).unwrap(); }
    connect(&u, &dw);
    let kept: BTreeMap<String, String> = u.store.calendar_sources().unwrap().iter().filter(|s| !s.secret.is_empty()).map(|s| (s.secret.clone(), u.secrets.get(&s.secret).unwrap().unwrap())).collect();
    u.engine.shutdown();
    std::thread::sleep(Duration::from_millis(500));
    // Without the network.
    let own = u.store.calendars().unwrap()[0].id;
    let nth = |title: &str, n: usize| u.store.occurrences(t - D, t + 40 * D).unwrap().into_iter().filter(|o| o.event.title == title).nth(n).unwrap_or_else(|| panic!("no {title}"));
    for p in ["G", "M", "D"] {
        let change = |title: &str, n: usize, sc: Scope, tell: bool, f: &dyn Fn(&mut EventDraft)| {
            let o = nth(&format!("{p} {title}"), n); let mut d = o.event.clone(); f(&mut d);
            if tell { u.store.change_event_and_tell(o.event_id, o.original_start, sc, &d) } else { u.store.change_event(o.event_id, o.original_start, sc, &d) }.unwrap_or_else(|e| panic!("{p} {title}: {e}"));
        };
        let k = nth(&format!("{p} Meeting"), 0).event.calendar_id;
        change("PrivAlert", 0, Scope::All, false, &|d| d.alerts = vec![30]);
        change("PrivPlace", 0, Scope::All, false, &|d| d.place = "Room 2".into());
        change("PrivMove", 0, Scope::All, false, &|d| d.calendar_id = own);
        change("PrivLater", 0, Scope::All, false, &|d| { d.start += D; d.end += D });
        change("Flight", 0, Scope::All, false, &|d| d.alerts = vec![30]);
        change("Flight2", 0, Scope::All, false, &|d| d.place = "Gate 4".into());
        change("Invited", 0, Scope::All, false, &|d| d.alerts = vec![30]);
        change("Meeting", 0, Scope::All, p != "D", &|d| d.place = "Room 3".into());
        change("Series", 1, Scope::This, false, &|d| { d.start += H; d.end += H });
        change("Series", 2, Scope::This, false, &|d| d.place = "Room 4".into());
        change("Cut", 2, Scope::Following, false, &|d| d.place = "Room 5".into());
        change("Secret time", 0, Scope::This, false, &|d| d.place = "Room 6".into());
        let o = nth(&format!("{p} Gone"), 0); u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
        let me = if p == "M" { "ms" } else { "me" };
        let new = EventDraft { guests: [me, "bo"].iter().enumerate().map(|(i, n)| Guest { email: format!("{n}@test.dev"), name: String::new(), answer: if i == 0 { Answer::Yes } else { Answer::Waiting }, organizer: i == 0 }).collect(), ..draft(k, &format!("{p} New"), t + 15 * H) };
        if p == "D" { u.store.add_event(&new) } else { u.store.add_event_and_tell(&new) }.unwrap();
    }
    let mut state = json!({ "dav_port": dw.port, "secrets": kept, "mac": [],
        "google": { "n": g.lock().unwrap().n, "events": g.lock().unwrap().events }, "microsoft": { "n": m.lock().unwrap().n, "events": m.lock().unwrap().events },
        "dav": { "n": d.lock().unwrap().n, "files": d.lock().unwrap().files } });
    // The database as it is now, with nothing left beside it.
    drop(u);
    std::thread::sleep(Duration::from_millis(500));
    { let s = Store::open(&path, &[7; 32]).unwrap(); drop(s); }
    std::thread::sleep(Duration::from_millis(500));
    for x in ["-wal", "-shm"] { println!("beside it: {x} {:?}", std::fs::metadata(out.join(format!("0.1.6-waits.db{x}"))).map(|m| m.len())) }
    let copy = out.join("sends.db");
    std::fs::copy(&path, &copy).unwrap();
    for w in [&gw, &mw, &dw] { w.forget() }
    let (store, secrets) = (Store::open(&copy, &[7; 32]).unwrap(), Arc::new(MemorySecrets::default()));
    for (k, v) in &kept { secrets.set(k, v).unwrap() }
    let u = Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), config(), services()).unwrap(), store, secrets };
    for _ in 0..2 { for s in u.store.calendar_sources().unwrap() { u.refresh(&s); assert_eq!(u.store.source_uploads(s.id).unwrap(), 0) } }
    state["sent"] = json!({ "google": sent(&gw), "microsoft": sent(&mw), "caldav": sent(&dw) });
    std::fs::write(out.join("0.1.6-waits.json"), serde_json::to_string_pretty(&state).unwrap()).unwrap();
}

// `sent` is the one of crates/mail/tests/calendar.rs.
