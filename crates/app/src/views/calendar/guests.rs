//! The guests of an event: nobody hears about a change unless the user pressed the button that says so. Every way of adding,
//! changing, deleting and undoing goes through `settle_event` and `undo_event`.

use super::*;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{v_flex, ActiveTheme, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use ugot_core::calendar::{changes::{self, Back, Question, Told, Undone}, Guest};

impl Ugot {
    /// Does it, after asking where there are guests.
    pub(super) fn settle_event(&mut self, c: Change, window: &mut Window, cx: &mut Context<Self>) { self.settle_online(c, None, window, cx) }
    pub(super) fn settle_online(&mut self, c: Change, online: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let r = changes::question_online(&self.store, &c, online);
        match self.check(r, cx) {
            None => { self.cal.pending = None; cx.notify() }
            Some((guests, None)) => self.keep_change(c, online, Told::Nobody, guests, window, cx),
            Some((guests, Some(q))) => self.ask_guests(q, move |this, told, window, cx| this.keep_change(c.clone(), online, told, guests.clone(), window, cx), window, cx),
        }
    }
    /// Closing it is no answer, and nothing happens then. Enter answers only where the focus was put on a button.
    fn ask_guests(&mut self, q: Question, run: impl Fn(&mut Ugot, Told, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        // Cancelled, the keyboard comes back to the days, also when a menu asked for this that is gone by then.
        if self.cal.panel.is_none() { self.focus.focus(window, cx) }
        // Where nobody hears of it, deleting asks as everywhere.
        if let [(label, Told::Nobody)] = q.ways[..] { if label == t!("Delete") { return self.confirm(q.title, q.text, label, move |this, window, cx| run(this, Told::Nobody, window, cx), window, cx) } }
        let (me, run, q) = (cx.weak_entity(), Rc::new(run), Rc::new(q));
        window.open_dialog(cx, move |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            dialog.w(px(440.)).entrance(DialogEntrance::None).on_ok(|_, _, _| false).title(q.title.clone()).child(v_flex().id("guest-question").test_support().gap_4()
                .child(div().text_color(muted).child(q.text.clone()))
                .child(v_flex().gap_2().children(q.ways.iter().enumerate().map(|(i, (label, told))| {
                    let (me, run, told) = (me.clone(), run.clone(), *told);
                    // Cancel comes first for the keyboard: an Enter pressed in haste must not mail anybody.
                    Button::new(("guests", i)).tab_index(1).w_full().map(|b| if told == Told::Nobody { b.outline() } else { b.primary() }).label(*label)
                        .on_click(move |_, window, cx| { window.close_dialog(cx); let _ = me.update(cx, |this, cx| run(this, told, window, cx)); })
                })).child(Button::new("guests-cancel").w_full().ghost().label(t!("Cancel")).on_click(|_, window, cx| window.close_dialog(cx)))))
        });
    }

    fn keep_change(&mut self, c: Change, online: Option<bool>, told: Told, guests: Vec<Guest>, window: &mut Window, cx: &mut Context<Self>) {
        self.cal.pending = None;
        let r = changes::keep_online(&self.store, &c, told, &guests, self.cal.zone(), online);
        let Some(mut k) = self.check(r, cx) else { return };
        self.cal.asked = None;
        match &c {
            Change::Add(_) => self.cal.chosen = k.event,
            Change::Set(o, _, d) => self.cal.follow = Some((o.event_id, d.start, d.title.clone())),
            Change::Remove(..) => self.cal.chosen = None,
            Change::Flight(id, w) => if let Some(t) = self.flight_kept(*id, w, window, cx) { if told != Told::Service { k.text = t } },
        }
        self.cal.stale = true;
        self.say(k.text, k.undo.then_some(Undoable::Event(k.back)), false, cx);
        if let Some(e) = k.trouble { self.say(e, None, true, cx) }
        if let (Change::Add(d) | Change::Set(_, _, d), true) = (&c, self.place == Place::Calendar) { self.cal.show_event(d, cx) }
        // Each is the user's to send. There are two when somebody is no longer invited: the second waits in the drafts.
        let mut letters = k.letters;
        if letters.len() > 1 {
            let rest = letters.split_off(1);
            let n = rest.len();
            for d in rest { let r = self.store.save_draft(&d); self.check(r, cx); }
            self.say(n!(n, "One more message to a guest is in your drafts", "{n} more messages to guests are in your drafts"), None, false, cx)
        }
        if let Some(d) = letters.pop() { self.compose_kept(d, window, cx) }
        cx.notify();
    }

    /// Undo of an event. Where guests have heard about it already, they would hear again, so that is asked first and it stays undoable.
    pub(crate) fn undo_event(&mut self, text: SharedString, back: Back, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let r = changes::undo(&self.store, &text, &back);
        let q = match self.check(r, cx) { None => return false, Some(Undone::Done(said)) => { self.undone(said, cx); return true } Some(Undone::Ask(q)) => q };
        self.undo.push((text.clone(), Undoable::Event(back.clone())));
        self.toast = None;
        self.ask_guests(q, move |this, _, _, cx| {
            let r = changes::undo_and_tell(&this.store, &text, &back);
            let Some(said) = this.check(r, cx) else { return };
            this.undo.pop();
            this.undone(said, cx)
        }, window, cx);
        false
    }
    fn undone(&mut self, said: String, cx: &mut Context<Self>) {
        (self.cal.stale, self.cal.chosen) = (true, None);
        self.say(said, None, false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    /// Undo has to name the time that the event has then: in the message, in what is drawn and in the store.
    #[gpui_kit::test]
    fn undo_says_what_it_did(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let (v, cx) = cx.add_window_view(|window, cx| Ugot::new(services, window, cx));
        v.update_in(cx, |this, window, cx| {
            let z = Zone::here();
            let day = spot(&z, now_ms()).0 + 1;
            let calendar = this.home_calendar();
            let timed = |h: i32| (moment(&z, day, h * 60), moment(&z, day, h * 60 + 60), false);
            let whole = |a: i32, b: i32| (crate::calendar::whole(day + a), crate::calendar::whole(day + b), true);
            let steps = [timed(9), whole(0, 1), whole(1, 4), timed(11), timed(15), whole(2, 3)];
            this.settle_event(Change::Add(EventDraft { title: "Fair".into(), ..blank(calendar, steps[0].0, steps[0].1, false, &z) }), window, cx);
            let of = |all: Vec<Occurrence>| { let f: Vec<_> = all.into_iter().filter(|o| o.event.title == "Fair").collect(); assert_eq!(f.len(), 1); f[0].clone() };
            let stored = || of(store.occurrences(moment(&z, day - 2, 0), moment(&z, day + 8, 0)).unwrap());
            for s in &steps[1..] {
                let o = stored();
                let to = EventDraft { start: s.0, end: s.1, all_day: s.2, ..o.event.clone() };
                this.settle_event(Change::Set(Box::new(o), Scope::All, to), window, cx);
            }
            for s in steps[..5].iter().rev() {
                this.undo_last(window, cx);
                let now = stored().event;
                assert_eq!((now.start, now.end, now.all_day), *s);
                this.cal.stale = true;
                this.cal.load(&store).unwrap();
                assert_eq!(of(this.cal.events.clone()).event, now, "what is drawn");
                let time = if s.2 { span_of_days(s.0, s.1) } else { span(&z, s.0, s.1) };
                assert_eq!(this.toast.as_ref().unwrap().text.to_string(), format!("Undone: Fair is {time} again"));
            }
        });
    }

    /// An .ics file dropped on the window asks first, and comes in only then.
    #[gpui_kit::test]
    fn a_dropped_file_is_offered(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let (_root, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); gpui_kit::component::Root::new(v, window, cx) });
        let dir = std::env::temp_dir().join(format!("ugot-dropped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("club.ics"), dir.join("notes.txt"));
        std::fs::write(&file, "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//EN\r\nBEGIN:VEVENT\r\nUID:a1\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20270105T180000Z\r\nDTEND:20270105T190000Z\r\nSUMMARY:Club night\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").unwrap();
        std::fs::write(&other, "x").unwrap();
        let there = || store.occurrences(1_798_000_000_000, 1_800_000_000_000).unwrap().iter().filter(|o| o.event.title == "Club night").count();
        let mut drop = |path: &std::path::Path| {
            let position = point(px(700.), px(300.));
            cx.simulate_event(FileDropEvent::Entered { position, paths: ExternalPaths([path.to_path_buf()].into_iter().collect()) });
            cx.simulate_event(FileDropEvent::Pending { position });
            cx.simulate_event(FileDropEvent::Submit { position });
            cx.run_until_parked();
            cx.update(|window, cx| gpui_kit::component::WindowExt::has_active_dialog(window, cx))
        };
        assert!(!drop(&other), "not a calendar");
        assert!(drop(&file) && there() == 0, "it asks before anything comes in");
        // From "Cancel" to the other button, which is pressed when the key is let go.
        cx.simulate_keystrokes("tab");
        let keystroke = Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(KeyUpEvent { keystroke });
        for _ in 0..50 { cx.run_until_parked(); if there() > 0 { break } std::thread::sleep(std::time::Duration::from_millis(20)) }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(there(), 1);
    }

    /// macOS invites nobody for an app, so a meeting of the Mac asks before it goes, and offers no undo that would lose its guests.
    #[gpui_kit::test]
    fn a_meeting_of_the_mac_goes_for_good(cx: &mut TestAppContext) {
        use ugot_core::calendar::{ics, sync::{Item, Remote, Source, What}, Origin};
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let source = store.save_calendar_source(&Source { id: 0, origin: Origin::System, account_id: None, title: "Mac".into(), address: String::new(), username: String::new(), secret: String::new(), mails: false, checked_at: None, error: None }).unwrap();
        let k = store.found_calendars(source.id, &[Remote { remote_id: "home".into(), name: "Home".into(), color: None, writable: true }]).unwrap()[0].id;
        for (id, guests) in [("Meeting", "ORGANIZER:mailto:ann@test.example\r\nATTENDEE:mailto:bo@test.example\r\n"), ("Dentist", "")] {
            let file = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{id}\r\nDTSTART:20270105T180000Z\r\nSUMMARY:{id}\r\n{guests}END:VEVENT\r\nEND:VCALENDAR\r\n");
            let found = ics::read(&file, "UTC").unwrap().events.remove(0);
            store.came_down(k, &[Item { remote_id: id.into(), etag: "1".into(), raw: None, what: What::Event { found, whole: true } }], None, "").unwrap();
        }
        let there = |title: &str| store.occurrences(1_798_000_000_000, 1_800_000_000_000).unwrap().into_iter().find(|o| o.event.title == title);
        let mut view = None;
        let (_root, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); view = Some(v.clone()); gpui_kit::component::Root::new(v, window, cx) });
        let view = view.unwrap();
        for (title, asks) in [("Dentist", false), ("Meeting", true)] {
            let c = Change::Remove(Box::new(there(title).unwrap()), Scope::All);
            cx.update(|window, cx| view.update(cx, |this, cx| this.settle_event(c.clone(), window, cx)));
            cx.run_until_parked();
            assert_eq!((cx.update(|window, cx| window.has_active_dialog(cx)), there(title).is_some()), (asks, asks), "{title}");
            if asks { cx.update(|window, cx| view.update(cx, |this, cx| this.keep_change(c, None, Told::Nobody, vec![], window, cx))) }
            assert!(there(title).is_none());
            view.update(cx, |this, _| assert_eq!(this.toast.as_ref().unwrap().undo, !asks, "{title}"));
        }
    }

    /// A flight asks as any other event: about guests when it changes, and before it goes. Until the answer nothing happens.
    #[gpui_kit::test]
    fn a_flight_with_a_guest_asks(cx: &mut TestAppContext) {
        use ugot_core::calendar::flights::{Choices, Part, Wish};
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        crate::calendar::demo::fill(&store, true).unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let trip = store.trips(0, i64::MAX).unwrap().remove(0);
        let fly = trip.events.iter().find(|e| e.0 == Part::Fly).unwrap().1;
        let there = || store.occurrences(trip.flight.departs - 5 * MS, trip.flight.arrives + 5 * MS).unwrap().into_iter().find(|o| o.event_id == fly);
        let mut view = None;
        let (_root, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); view = Some(v.clone()); gpui_kit::component::Root::new(v, window, cx) });
        let view = view.unwrap();
        let late = |h: i64| { let mut f = trip.flight.clone(); (f.departs, f.arrives) = (f.departs + h * 3_600_000, f.arrives + h * 3_600_000); Change::Flight(trip.id, Wish::Change(Box::new(f), Box::new(Choices::clone(&trip.choices)))) };
        for (c, guest, asks) in [(late(1), false, false), (late(2), true, true), (Change::Flight(trip.id, Wish::Remove), true, true)] {
            let before = there().unwrap();
            if guest { store.change_event(fly, before.original_start, Scope::All, &EventDraft { guests: vec![Guest { email: "bo@people.example".into(), name: "Bo".into(), answer: ugot_core::calendar::Answer::Waiting, organizer: false }], ..before.event }).unwrap(); }
            let before = there().unwrap();
            cx.update(|window, cx| view.update(cx, |this, cx| this.settle_event(c.clone(), window, cx)));
            cx.run_until_parked();
            assert_eq!((cx.update(|window, cx| window.has_active_dialog(cx)), there().is_some_and(|o| o.event == before.event)), (asks, asks));
            if asks { cx.update(|window, cx| { window.close_dialog(cx); view.update(cx, |this, cx| this.keep_change(c, None, Told::Nobody, vec![], window, cx)) }) }
            cx.run_until_parked();
            assert!(there().is_none_or(|o| o.event != before.event));
            cx.update(|window, cx| view.update(cx, |this, cx| if this.toast.is_some() { this.undo_last(window, cx); }));
            assert_eq!(there().unwrap().event, before.event, "undone");
        }
    }

    /// Where an answer cannot be taken back, the host is still told of it.
    #[gpui_kit::test]
    fn an_answer_that_stays_is_still_sent(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        crate::calendar::demo::fill(&store, true).unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let (v, cx) = cx.add_window_view(|window, cx| Ugot::new(services, window, cx));
        let mail = store.threads(&ugot_core::ThreadQuery { limit: 100, ..ugot_core::ThreadQuery::new(ugot_core::View::Inbox) }).unwrap().threads.into_iter().find(|t| t.subject.contains("Kitchen samples")).unwrap();
        let mail = store.thread(mail.id).unwrap().unwrap().messages[0].id;
        let waiting = |to: &str| store.outbox().unwrap().iter().filter(|o| o.draft.to.iter().any(|t| t == to)).map(|o| o.send_at).collect::<Vec<_>>();
        for gone in [false, true] {
            let (d, u) = store.answer_invitation(mail, ugot_core::calendar::Answer::Yes, None).unwrap();
            let (host, at) = (d.to[0].clone(), now_ms() + 60_000);
            let id = store.enqueue(&d, at).unwrap();
            assert_eq!(waiting(&host), [at]);
            if gone { let o = store.occurrences(now_ms(), now_ms() + 30 * MS).unwrap().into_iter().find(|o| o.event.title == "Kitchen samples").unwrap(); store.remove_event(o.event_id, o.original_start, Scope::All).unwrap(); }
            let drafts = store.drafts().unwrap().len();
            let done = v.update_in(cx, |this, window, cx| this.undo_it("Yes".into(), Undoable::Answer(id, u), window, cx));
            assert_eq!(store.drafts().unwrap().len(), drafts, "an answer is no draft");
            assert_eq!((done, waiting(&host)), (!gone, if gone { vec![at] } else { vec![] }));
            v.update(cx, |this, _| assert_eq!(this.toast.as_ref().unwrap().text.starts_with("Undone"), !gone));
        }
    }
}
