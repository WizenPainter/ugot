//! The guests of an event: nobody hears about a change unless the user pressed the button that says so. Every way of adding,
//! changing, deleting and undoing goes through `settle_event` and `undo_event`.

use super::*;
use crate::who;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{v_flex, ActiveTheme, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use std::collections::HashSet;
use ugot_core::calendar::{EventUndo, Guest, GuestMail};
use ugot_core::Draft;

#[derive(Clone)]
pub(in crate::views) enum Change { Add(EventDraft), Set(Box<Occurrence>, Scope, EventDraft), Remove(Box<Occurrence>, Scope) }
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::views) enum Told { Nobody, /// The service of the calendar mails them.
    Service, /// The user gets a mail to send.
    Letter }
/// What undo has to know about a change: whose event it was, and whether its guests heard.
#[derive(Clone, Default)]
pub struct Heard { id: i64, calendar: i64, told: bool, who: Vec<String>, /// What undo says when an event got its old time again. The words for the change would name the time that is gone.
    back: String }

/// What guests see of an event.
fn matters(a: &EventDraft, b: &EventDraft) -> bool {
    let who = |d: &EventDraft| d.guests.iter().map(|g| g.email.to_lowercase()).collect::<HashSet<_>>();
    (&a.title, a.start, a.end, a.all_day, &a.zone, &a.place, &a.notes, &a.repeats, a.calendar_id) != (&b.title, b.start, b.end, b.all_day, &b.zone, &b.place, &b.notes, &b.repeats, b.calendar_id) || who(a) != who(b)
}
/// "Ana, Ken and 3 more".
fn listed(who: &[String]) -> String {
    match who { [] => t!("the guests").into(), [a] => a.clone(), [a, b] => t!("{a} and {b}"), [a, b, rest @ ..] => n!(rest.len(), "{a}, {b} and {n} more", "{a}, {b} and {n} more") }
}
fn short(g: &Guest) -> String { if g.name.trim().is_empty() { g.email.clone() } else { who::clean(&g.name) } }

struct Question { title: String, text: String, /// Its words, and what it means. The first is the one that writes to somebody.
    ways: Vec<(&'static str, Told)> }

/// macOS lets no app invite anybody, so a meeting that is made anew would be without its guests.
fn no_way_back() -> &'static str { t!("Undo cannot bring it back, because macOS lets no app invite its guests again.") }

impl Ugot {
    /// Who can mail them, and whom, if anybody would want to know.
    fn hearing(&self, c: &Change) -> ugot_core::Result<(GuestMail, Vec<Guest>)> {
        let new = |d: &EventDraft| d.guests.iter().filter(|g| !g.organizer && !who::is_me(&g.email, &self.accounts)).cloned().collect::<Vec<_>>();
        Ok(match c {
            Change::Add(d) => (self.store.guest_mail(d.calendar_id, None)?, new(d)),
            Change::Remove(o, _) => (self.store.guest_mail(o.event.calendar_id, Some(o.event_id))?, self.store.guests_ready(o.event_id)?),
            Change::Set(o, _, d) => {
                let mut mode = self.store.guest_mail(o.event.calendar_id, Some(o.event_id))?;
                if mode != GuestMail::Always && d.calendar_id != o.event.calendar_id { mode = self.store.guest_mail(d.calendar_id, None)? }
                let mut all = self.store.guests_ready(o.event_id)?;
                // Of somebody else's event the user is a guest, who writes to nobody.
                if !all.is_empty() || new(&o.event).is_empty() { for g in new(d) { if !all.iter().any(|x| x.email.eq_ignore_ascii_case(&g.email)) { all.push(g) } } }
                if !matters(&o.event, d) { all.clear() }
                (mode, all)
            }
        })
    }
    /// Does it, after asking where there are guests.
    pub(super) fn settle_event(&mut self, c: Change, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.hearing(&c);
        let Some((mode, guests)) = self.check(r, cx) else { self.cal.pending = None; return cx.notify() };
        let last = self.gone_for_good(&c);
        if guests.is_empty() && mode != GuestMail::Always && last {
            let Change::Remove(o, _) = &c else { return };
            let q = Question { title: t!("Delete {}?", named(&o.event.title)), text: no_way_back().into(), ways: vec![(t!("Delete"), Told::Nobody)] };
            return self.ask_guests(q, move |this, told, window, cx| this.keep_change(c.clone(), told, vec![], window, cx), window, cx)
        }
        if guests.is_empty() && mode != GuestMail::Always { return self.keep_change(c, Told::Nobody, vec![], window, cx) }
        let names: Vec<String> = guests.iter().map(short).collect();
        let (who, calendar) = (listed(&names), match &c { Change::Set(o, ..) | Change::Remove(o, _) => o.event.calendar_id, Change::Add(d) => d.calendar_id });
        let service = match self.cal.calendars.iter().find(|k| k.id == calendar).map(|k| k.origin) { Some(ugot_core::calendar::Origin::Google) => "Google", Some(ugot_core::calendar::Origin::Microsoft) => "Microsoft", Some(ugot_core::calendar::Origin::System) => "macOS", _ => t!("The calendar's server") };
        let text = match mode {
            GuestMail::Always => t!("{service} mails {who} with every change of this event. It cannot be changed without that."),
            GuestMail::Service => t!("{service} can mail {who} about it."),
            GuestMail::Ugot => t!("Ugot can write a message to {who} for you. It leaves only when you send it."),
        };
        let text = if last { format!("{text} {}", no_way_back()) } else { text };
        let (tell, quiet, title) = match &c {
            Change::Add(d) => (if mode == GuestMail::Ugot { t!("Save and write to them") } else { t!("Save and invite them") }, t!("Save without telling them"), t!("Invite the guests to {}?", named(&d.title))),
            Change::Set(o, ..) => (if mode == GuestMail::Ugot { t!("Save and write to them") } else { t!("Save and tell the guests") }, t!("Save without telling them"), t!("Tell the guests that {} has changed?", named(&o.event.title))),
            Change::Remove(o, _) => (if mode == GuestMail::Ugot { t!("Delete and write to them") } else { t!("Delete and tell the guests") }, t!("Delete without telling them"), t!("Tell the guests that {} is cancelled?", named(&o.event.title))),
        };
        let mut ways = vec![(tell, if mode == GuestMail::Ugot { Told::Letter } else { Told::Service })];
        if mode != GuestMail::Always { ways.push((quiet, Told::Nobody)) }
        self.ask_guests(Question { title, text, ways }, move |this, told, window, cx| this.keep_change(c.clone(), told, guests.clone(), window, cx), window, cx)
    }
    /// Closing it is no answer, and nothing happens then. Enter answers only where the focus was put on a button.
    fn ask_guests(&mut self, q: Question, run: impl Fn(&mut Ugot, Told, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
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

    fn gone_for_good(&self, c: &Change) -> bool { if let Change::Remove(o, scope) = c { self.store.gone_for_good(o.event_id, o.original_start, *scope).unwrap_or(false) } else { false } }
    fn keep_change(&mut self, c: Change, told: Told, guests: Vec<Guest>, window: &mut Window, cx: &mut Context<Self>) {
        let (s, service, last) = (self.store.clone(), told == Told::Service, self.gone_for_good(&c));
        self.cal.pending = None;
        let mut heard = Heard { told: service, who: guests.iter().map(short).collect(), ..Default::default() };
        let time = |z: &Zone, d: &EventDraft| if d.all_day { span_of_days(d.start, d.end) } else { span(z, d.start, d.end) };
        let (text, undo) = match &c {
            Change::Add(d) => {
                let Some(id) = self.check(if service { s.add_event_and_tell(d) } else { s.add_event(d) }, cx) else { return };
                (heard.id, heard.calendar, self.cal.chosen) = (id, d.calendar_id, Some((id, d.start)));
                (format!("{} · {}", named(&d.title), time(self.cal.zone(), d)), Undoable::NewEvent(heard))
            }
            Change::Set(o, scope, d) => {
                let r = if service { s.change_event_and_tell(o.event_id, o.original_start, *scope, d) } else { s.change_event(o.event_id, o.original_start, *scope, d) };
                let Some(u) = self.check(r, cx) else { return };
                (heard.id, heard.calendar) = (o.event_id, o.event.calendar_id);
                self.cal.follow = Some((o.event_id, d.start, d.title.clone()));
                if (o.event.start, o.event.end, o.event.all_day) != (d.start, d.end, d.all_day) { heard.back = t!("Undone: {} is {} again||an event, its time", named(&o.event.title), time(self.cal.zone(), &o.event)) }
                let text = if (o.event.start, o.event.end, o.event.all_day) == (d.start, d.end, d.all_day) { t!("Event changed").to_string() } else { t!("{} is now {}||an event, its time", named(&d.title), time(self.cal.zone(), d)) };
                (text, Undoable::Event(u, heard))
            }
            Change::Remove(o, scope) => {
                let r = if service { s.remove_event_and_tell(o.event_id, o.original_start, *scope) } else { s.remove_event(o.event_id, o.original_start, *scope) };
                let Some(u) = self.check(r, cx) else { return };
                (heard.id, heard.calendar, self.cal.chosen) = (o.event_id, o.event.calendar_id, None);
                (t!("{} deleted||an event", named(&o.event.title)), Undoable::Event(u, heard))
            }
        };
        let letters = if told == Told::Letter { let r = match &undo { Undoable::Event(u, _) => self.store.news_for_guests(u), _ => self.store.invite_guests(self.cal.chosen.map_or(0, |c| c.0)).map(|d| d.into_iter().collect()) }; self.check(r, cx).unwrap_or_default() } else { vec![] };
        self.cal.stale = true;
        let text = if service { t!("{text} · the guests will be told") } else { text.into() };
        self.say(text, (!last).then_some(undo), false, cx);
        if let (Change::Add(d) | Change::Set(_, _, d), true) = (&c, self.place == Place::Calendar) { self.cal.show_event(d, cx) }
        // Each is the user's to send. There are two when somebody is no longer invited: the second waits in the drafts.
        let mut letters: Vec<Draft> = letters.into_iter().map(|l| self.event_letter(&c, l)).collect();
        if letters.len() > 1 {
            let rest = letters.split_off(1);
            let n = rest.len();
            for d in rest { let r = self.store.save_draft(&d); self.check(r, cx); }
            self.say(n!(n, "One more message to a guest is in your drafts", "{n} more messages to guests are in your drafts"), None, false, cx)
        }
        if let Some(d) = letters.pop() { self.compose(d, window, cx) }
        cx.notify();
    }
    /// The engine's mail, which carries the event for other calendars, with the time as it is where the guests are.
    fn event_letter(&self, c: &Change, l: Draft) -> Draft {
        let off = l.attachments.iter().any(|a| a.mime.contains("CANCEL"));
        let d = match c { Change::Add(d) => d, Change::Set(o, _, d) => if off { &o.event } else { d }, Change::Remove(o, _) => &o.event };
        let first = match c {
            Change::Remove(..) => t!("This will not take place:"), _ if off => t!("You are no longer expected at this:"),
            Change::Add(_) => t!("I would like to invite you:"), Change::Set(..) => t!("This has changed:"),
        };
        let mut when = vec![];
        if d.all_day { when.push(span_of_days(d.start, d.end)) } else {
            let mut zones: Vec<Zone> = l.to.iter().filter_map(|g| Some(zones::of(&self.store, g)?.0)).collect();
            zones.push(Zone::here());
            for z in zones { let line = t!("{} {}||time, place", span(&z, d.start, d.end), z.place()); if !when.contains(&line) { when.push(line) } }
        }
        let body = [vec![first.to_string(), String::new(), named(&d.title).to_string()], when, vec![d.place.clone()].into_iter().filter(|p| !p.is_empty()).collect()].concat().join("\n");
        Draft { body, ..l }
    }

    /// Undo of an event. Where guests have heard about it already, they would hear again, so that is asked first and it stays undoable.
    pub(crate) fn undo_event(&mut self, text: SharedString, u: Undoable, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (undo, h) = match u.clone() { Undoable::Event(u, h) => (Some(u), h), Undoable::NewEvent(h) => (None, h), _ => return false };
        let back = |s: &Store, tell: bool, undo: Option<EventUndo>| match (undo, tell) {
            (Some(u), false) => s.undo_event(u), (Some(u), true) => s.undo_event_and_tell(u),
            (None, false) => s.remove_event(h.id, 0, Scope::All).map(|_| ()), (None, true) => s.remove_event_and_tell(h.id, 0, Scope::All).map(|_| ()),
        };
        // Whether the service has told them already, so that they would have to hear again.
        let passed = match &undo { Some(u) => self.store.undo_tells(u), None => self.store.calendar_uploads(h.calendar).map(|p| h.told && !p.iter().any(|p| p.id == h.id)) };
        let Some(passed) = self.check(passed, cx) else { return false };
        let r = if passed { Ok(false) } else { match back(&self.store, false, undo.clone()) {
            Ok(()) => Ok(true),
            Err(_) if self.store.guest_mail(h.calendar, Some(h.id)).is_ok_and(|m| m == GuestMail::Always) => Ok(false),
            Err(e) => Err(e),
        } };
        let Some(done) = self.check(r, cx) else { return false };
        let said: SharedString = if h.back.is_empty() { t!("Undone: {text}").into() } else { h.back.clone().into() };
        if done { self.undone(said, cx); return true }
        self.undo.push((text.clone(), u));
        self.toast = None;
        let q = Question { title: t!("Undo this and mail the guests again?").into(), text: t!("{} already heard about it, so taking it back means another mail to them.", listed(&h.who)), ways: vec![(t!("Undo and tell the guests"), Told::Service)] };
        let s = self.store.clone();
        self.ask_guests(q, move |this, _, _, cx| {
            let r = match undo.clone() { Some(u) => s.undo_event_and_tell(u), None => s.remove_event_and_tell(h.id, 0, Scope::All).map(|_| ()) };
            if this.check(r, cx).is_none() { return }
            this.undo.pop();
            this.undone(said.clone(), cx)
        }, window, cx);
        false
    }
    fn undone(&mut self, said: SharedString, cx: &mut Context<Self>) {
        (self.cal.stale, self.cal.chosen) = (true, None);
        self.say(said, None, false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn guests_hear_only_what_they_would_see() {
        let d = blank(1, 0, 3_600_000, false, &Zone::fixed(0).unwrap());
        assert!(!matters(&d, &EventDraft { alerts: vec![5], free: true, ..d.clone() }));
        assert!(matters(&d, &EventDraft { start: 60_000, ..d.clone() }) && matters(&d, &EventDraft { title: "x".into(), ..d.clone() }));
        let g = |email: &str, answer| Guest { email: email.into(), name: String::new(), answer, organizer: false };
        use ugot_core::calendar::Answer::*;
        let with = |g| EventDraft { guests: vec![g], ..d.clone() };
        assert!(matters(&d, &with(g("ana@x.example", Waiting))) && !matters(&with(g("ana@x.example", Waiting)), &with(g("Ana@x.example", Yes))));
        let names = |n: usize| listed(&["Ana", "Bo", "Cy", "Di"][..n].iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!([names(0), names(1), names(2), names(4)], ["the guests", "Ana", "Ana and Bo", "Ana, Bo and 2 more"]);
    }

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
            if asks { cx.update(|window, cx| view.update(cx, |this, cx| this.keep_change(c, Told::Nobody, vec![], window, cx))) }
            assert!(there(title).is_none());
            view.update(cx, |this, _| assert_eq!(this.toast.as_ref().unwrap().undo, !asks, "{title}"));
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
            let done = v.update_in(cx, |this, window, cx| this.undo_it("Yes".into(), Undoable::Answer(id, u), window, cx));
            assert_eq!((done, waiting(&host)), (!gone, if gone { vec![at] } else { vec![] }));
            v.update(cx, |this, _| assert_eq!(this.toast.as_ref().unwrap().text.starts_with("Undone"), !gone));
        }
    }
}
