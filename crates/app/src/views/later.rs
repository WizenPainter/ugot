//! Sending at a chosen time, reminders for mail nobody answers, and answering introductions.

use super::palette::{self, Entry, Step};
use super::settings::Settings;
use crate::app::{Ugot, Place, Undoable};
use crate::commands::{key_label, Cmd};
use crate::theme::px;
use crate::when::{self, When};
use crate::zones::{self, Zone};
use crate::{format, who};
use chrono::Timelike;
use ugot_core::{Role, *};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Selectable, Sizable};
use ugot_core::lang::mark;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

const UNDO: &str = "undo_send";
/// How long a message waits so that it can be taken back.
pub fn undo_seconds(store: &Store) -> u64 { store.setting(UNDO).ok().flatten().unwrap_or(10).min(60) }
pub(super) fn undo_choices(store: &Store, cx: &mut Context<Settings>) -> Vec<Button> {
    let now = undo_seconds(store);
    [(0, t!("Off")), (5, t!("5 seconds")), (10, t!("10 seconds")), (20, t!("20 seconds")), (30, t!("30 seconds"))].map(|(s, label)| Button::new(("undo-send", s as usize)).small().label(label).selected(now == s)
        .on_click(cx.listener(move |this, _, _, cx| { if let Err(e) = this.services.store.set_setting(UNDO, &s) { this.fail(e, cx) } cx.notify() }))).into()
}

/// What to do with the time, and the words it was chosen by.
type Pick = Rc<dyn Fn(&mut Ugot, i64, &str, &mut Window, &mut Context<Ugot>)>;
struct Ask { title: &'static str, /// Where the last choice is kept.
    last: &'static str, ready: &'static [(&'static str, &'static str)], morning: u32, theirs: Option<(String, Zone)>, note: &'static str }

fn line(w: &When, typed: &str, label: Option<&str>, theirs: Option<&(String, Zone)>, now: i64, pick: &Pick) -> Entry {
    let (first, second) = match (&w.zone, theirs) {
        (Some(z), _) => { let (there, mine, short) = zones::both(w.at, z, now); (there, if label.is_some() { short } else { mine }) }
        // Said in the user's own time: what that is for them.
        (None, Some((name, z))) => { let mine = format::future_date(w.at, now); (mine, t!("{} for {name} · {}", format::write_there(z.clock(w.at), format::WEEKDAY_AND_TIME), zones::difference(z.offset(w.at), zones::here(w.at)))) }
        (None, None) => (format::future_date(w.at, now), if label.is_some() { String::new() } else { format::long_date(w.at) }),
    };
    let (at, typed, pick) = (w.at, typed.to_string(), pick.clone());
    let run = move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| if at <= now_ms() { this.say(t!("That time has just passed"), None, true, cx) } else { pick(this, at, &typed, window, cx) };
    let e = match label { Some(l) => Entry::new("", l.to_string(), run).hint(if second.is_empty() { first } else { format!("{first} · {second}") }), None => Entry::new("", first, run).hint(second) };
    Entry { section: w.ask.clone().unwrap_or_default().into(), ..e }
}

fn step(store: &Store, a: Ask, pick: Pick) -> Step {
    let now = now_ms();
    let last: Option<String> = store.setting(a.last).ok().flatten();
    let zone = a.theirs.as_ref().map(|t| &t.1);
    let mut entries = vec![];
    let mut seen = vec![];
    let ready = a.ready.iter().map(|(l, t)| (ugot_core::lang::tr(l).to_string(), t.to_string()));
    // The first of the ready ones is what Enter does, unless something was chosen before.
    let last = last.filter(|t| !a.ready.iter().any(|r| r.1 == t)).map(|t| (t!("As last time: {}", format::shorten(&t, 40)), t));
    for (label, typed) in last.into_iter().chain(ready) {
        let Some(w) = when::find(&typed, now, zone, a.morning).into_iter().next().filter(|w| w.at < now + 90 * 86_400_000 && !seen.contains(&w.at)) else { continue };
        seen.push(w.at);
        entries.push(line(&When { ask: None, ..w }, &typed, Some(&label), a.theirs.as_ref(), now, &pick));
    }
    let (morning, theirs, keep, key) = (a.morning, a.theirs, store.clone(), a.last);
    let pick: Pick = Rc::new(move |this, at, typed, window, cx| { let _ = keep.set_setting(key, &typed); pick(this, at, typed, window, cx) });
    Step { title: a.title.into(), placeholder: t!("tomorrow morning Singapore time, fri 9am PST, in 2 hours…").into(), entries, only_typed: true, note: ugot_core::lang::tr(a.note).into(), typed: Some(Rc::new(move |typed| {
        let now = now_ms();
        let all = when::find(typed, now, theirs.as_ref().map(|t| &t.1), morning);
        if all.is_empty() { return vec![Entry::text(t!("Not a time I understand yet")).hint(t!("mon 8:30 madrid · 24 dec 14:00 · 9:00 UTC+5:30"))] }
        all.iter().map(|w| line(w, typed, None, theirs.as_ref(), now, &pick)).collect()
    })), ..Default::default() }
}

const HONEST: &str = if cfg!(target_os = "macos") { mark("This Mac sends it, so it must be awake with Ugot open. If it is up to 3 hours late, it goes out as soon as Ugot runs again; later than that you are asked first.") } else { mark("This computer sends it, so it must be awake with Ugot open. If it is up to 3 hours late, it goes out as soon as Ugot runs again; later than that you are asked first.") };
const SENDING: &[(&str, &str)] = &[(mark("Tomorrow morning"), "tomorrow morning"), (mark("Tomorrow morning, their time"), "tomorrow morning their time"), (mark("In an hour"), "in an hour"), (mark("Tomorrow afternoon"), "tomorrow afternoon"), (mark("Monday morning"), "next monday")];
const REMINDING: &[(&str, &str)] = &[(mark("In 3 days"), "in 3 days"), (mark("Tomorrow"), "tomorrow"), (mark("In a week"), "in a week"), (mark("In 2 weeks"), "in 2 weeks"), (mark("In a month"), "in a month")];
const REMINDER: &str = mark("It comes back to the top of the inbox if nobody but you has written by then. Out-of-office notes do not count as a reply. Nothing is sent by itself.");

/// "since Mon", or with the date when that is longer ago.
fn since(r: &Reminder, now: i64) -> String { let d = format::short_date(r.since, now); t!("since {}", if d.contains(':') || (now - r.since) < 6 * 86_400_000 { d } else { format::write(&format::local(r.since), format::DAY) }) }
fn state(r: &Reminder, now: i64) -> String {
    if r.bounced { t!("It could not be delivered").into() } else if r.due { t!("No reply {}", since(r, now)) }
    else if r.due_at <= now { t!("Checking for a reply first").into() } else { t!("Until {}", format::future_date(r.due_at, now)) }
}

impl Ugot {
    pub(super) fn run_later(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Cmd::SendLater => {
                let Some(c) = self.composer.clone() else { return self.say(t!("Open a message you are writing to send it later"), None, false, cx) };
                let theirs = c.read(cx).their_zone();
                let s = step(&self.store, Ask { title: t!("Send later"), last: "later_last", ready: SENDING, morning: when::AT_WORK, theirs, note: HONEST }, Rc::new(|this, at, _, _, cx| if let Some(c) = this.composer.clone() { c.update(cx, |c, cx| c.send_at(at, cx)) }));
                palette::show(self, s, window, cx)
            }
            Cmd::Remind if self.composer.is_some() => {
                let s = self.reminder_step(Rc::new(|this, at, typed, window, cx| if let Some(c) = this.composer.clone() { c.update(cx, |c, cx| { c.remind_at(Some(at), typed, cx); c.focus_body(window, cx) }) }));
                palette::show(self, s, window, cx)
            }
            Cmd::Remind => match self.open.as_ref().map(|t| t.summary.id) {
                Some(_) if !self.waits() => self.say(t!("The last message here is not from you. Snooze brings a conversation back later"), None, false, cx),
                Some(id) => self.ask_reminder(id, window, cx),
                None => {}
            },
            Cmd::Snippets => { let s = super::snippets::step(&self.store); palette::show(self, s, window, cx) }
            Cmd::IntroReply => match self.intro() {
                Some(d) => { self.show(true, window, cx); self.compose(d, window, cx); if let Some(c) = self.composer.clone() { c.update(cx, |c, cx| c.select_body(window, cx)) } }
                None => self.say(t!("Nobody else is in this conversation to be introduced to"), None, false, cx),
            },
            Cmd::GoReminders => if self.waiting.is_empty() { self.say(t!("You are not waiting for any reply. {} on a message you sent sets a reminder", key_label(Cmd::Remind)), None, false, cx) } else { self.go(Place::Reminders, self.scope.clone(), window, cx) },
            _ => {}
        }
    }
    fn reminder_step(&self, pick: Pick) -> Step { step(&self.store, Ask { title: t!("If nobody replies"), last: "remind_last", ready: REMINDING, morning: when::EARLY, theirs: None, note: REMINDER }, pick) }
    /// Whether the last word in the open conversation is the user's own.
    pub(super) fn waits(&self) -> bool { self.open.as_ref().is_some_and(|t| t.messages.iter().rev().find(|m| m.role != Role::Trash).is_some_and(|m| who::is_mine(m, &self.accounts)) || self.reminder(t.summary.id).is_some()) }
    fn reminder(&self, thread: i64) -> Option<&Reminder> { self.waiting.iter().find(|r| r.thread_id == Some(thread)) }

    /// Another time for the reminder there is, or a first one.
    fn ask_reminder(&mut self, thread: i64, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.reminder(thread).cloned();
        let s = self.reminder_step(Rc::new(move |this, at, _, window, cx| {
            let done = match &old { Some(r) => this.store.change_reminder(r, Some(at)), None => this.store.remind(thread, at) };
            this.settled(done, thread, t!("Back {} if nobody replies", format::future_date(at, now_ms())), window, cx)
        }));
        palette::show(self, s, window, cx)
    }
    fn settled(&mut self, done: ugot_core::Result<actions::Undo>, thread: i64, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.order();
        if let Some(u) = self.check(done, cx) { self.say(text, Some(Undoable::Mail(u, vec![thread])), false, cx) }
        self.reload(cx);
        self.move_on(was);
        self.show(false, window, cx);
    }
    fn change(&mut self, r: &Reminder, window: &mut Window, cx: &mut Context<Self>) {
        let (r, id) = (r.clone(), r.thread_id.unwrap_or(0));
        let s = self.reminder_step(Rc::new(move |this, at, _, window, cx| { let done = this.store.change_reminder(&r, Some(at)); this.settled(done, id, t!("Back {} if nobody replies", format::future_date(at, now_ms())), window, cx) }));
        palette::show(self, s, window, cx)
    }
    fn forget(&mut self, r: &Reminder, window: &mut Window, cx: &mut Context<Self>) { let done = self.store.change_reminder(r, None); self.pinned = None; self.settled(done, r.thread_id.unwrap_or(0), if r.due { t!("Done") } else { t!("Reminder taken off") }.into(), window, cx) }
    pub(super) fn reminder_done(&mut self, thread: i64, window: &mut Window, cx: &mut Context<Self>) { if let Some(r) = self.reminder(thread).cloned() { self.forget(&r, window, cx) } }
    /// An answer to everyone the first message went to. The user writes and sends it.
    pub(super) fn follow_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.open else { return };
        let mine = self.reminder(t.summary.id).and_then(|r| t.messages.iter().find(|m| m.message_id == r.message_id));
        if let Some(d) = mine.and_then(|m| self.answer_to(Cmd::ReplyAll, m)) { self.compose(d, window, cx) }
    }

    /// Those whose time has come, each told once.
    pub(crate) fn wake_reminders(&mut self, cx: &mut Context<Self>) {
        let due = match self.store.wake_reminders(now_ms()) { Ok(d) if !d.is_empty() => d, Ok(_) => return, Err(e) => return log::warn!("reminders: {e}") };
        let now = chrono::Local::now();
        for r in due { if let Some(n) = notice(&r, &self.store, &self.daily.prefs, now.hour() * 60 + now.minute()) { crate::notify::show(n, cx) } }
    }

    // -------------------------------------------------------------- drawing

    pub(super) fn due_mark(&self, thread: i64, cx: &App) -> Option<Div> {
        let r = self.reminder(thread).filter(|r| r.due)?;
        let c = cx.theme().colors;
        let tone = if r.bounced { c.danger } else { c.warning };
        Some(h_flex().flex_none().gap_1().px(px(5.)).rounded_sm().text_xs().bg(tone.opacity(0.18)).text_color(c.foreground).child(Icon::new(IconName::Bell).xsmall()).child(if r.bounced { t!("Not delivered").into() } else { state(r, now_ms()) }))
    }
    pub(super) fn waiting_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let r = self.reminder(self.open.as_ref()?.summary.id)?.clone();
        let (c, now) = (cx.theme().colors, now_ms());
        let row = h_flex().flex_none().flex_wrap().mx_6().mb_2().px_3().py_1().gap_1().rounded_md();
        let (again, done) = (r.clone(), r.clone());
        let again = Button::new("remind-again").ghost().small().label(if r.due { t!("Remind me again") } else { t!("Change") }).tooltip(key_label(Cmd::Remind)).on_click(cx.listener(move |this, _, window, cx| this.change(&again, window, cx)));
        let done = Button::new("reminder-done").ghost().small().label(if r.due { t!("Done") } else { t!("Take off") }).on_click(cx.listener(move |this, _, window, cx| this.forget(&done, window, cx)));
        Some(if r.due {
            row.bg(if r.bounced { c.danger } else { c.warning }.opacity(0.15)).child(div().flex_1().min_w(px(140.)).child(state(&r, now)))
                .child(Button::new("follow-up").small().icon(IconName::Reply).label(t!("Follow up")).on_click(cx.listener(|this, _, window, cx| this.follow_up(window, cx)))).child(again).child(done)
        } else {
            row.bg(c.muted).text_color(c.muted_foreground).child(div().flex_1().min_w(px(140.)).child(if r.due_at <= now { state(&r, now) } else { t!("Comes back {} if nobody replies", format::future_date(r.due_at, now)) })).child(again).child(done)
        })
    }
    pub(super) fn reminder_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let (c, now, ids) = (cx.theme().colors, now_ms(), self.ids(&self.scope));
        v_flex().id("reminders").flex_1().min_h_0().overflow_y_scroll().children(self.waiting.iter().filter(|r| ids.as_ref().is_none_or(|i| i.contains(&r.account_id))).enumerate().map(|(i, r)| {
            let (open, change, done) = (r.thread_id, r.clone(), r.clone());
            v_flex().id(("reminder", i)).px_3().py_2().gap_1().border_b_1().border_color(c.border).cursor_pointer().hover(|s| s.bg(c.muted.opacity(0.6)))
                .child(div().truncate().child(if r.subject.is_empty() { t!("(no subject)").into() } else { r.subject.clone() }))
                .child(div().truncate().text_color(c.muted_foreground).child(self.store.names_of(&r.to).unwrap_or_default().iter().map(|a| who::clean(a.display())).collect::<Vec<_>>().join(", ")))
                .child(h_flex().gap_2().text_xs().when(r.due, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(if r.bounced { c.danger } else { c.warning }))).child(div().flex_1().text_color(if r.due { c.foreground } else { c.muted_foreground }).child(state(r, now))))
                .when(r.thread_id.is_none(), |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("Its copy in Sent is not here yet"))))
                .child(h_flex().flex_wrap().pt_1().gap_2().child(Button::new(("r-change", i)).xsmall().outline().label(if r.due { t!("Remind me again") } else { t!("Change") }).on_click(cx.listener(move |this, _, window, cx| { cx.stop_propagation(); this.change(&change, window, cx) })))
                    .child(Button::new(("r-done", i)).xsmall().ghost().label(if r.due { t!("Done") } else { t!("Take off") }).on_click(cx.listener(move |this, _, window, cx| { cx.stop_propagation(); this.forget(&done, window, cx) }))))
                .on_click(cx.listener(move |this, _, window, cx| if let Some(id) = open { this.go(Place::Mail(ugot_core::View::Sent), this.scope.clone(), window, cx); this.show_mail(id, window, cx) }))
        })).into_any_element()
    }

    // -------------------------------------------------------------- outbox

    /// "Thu 09:00 for Wei · 14 h ahead", as it is at that moment. Nothing when their clocks show the user's time.
    pub(crate) fn for_them(&self, to: &[String], at: i64) -> Option<String> {
        let all = super::clock::theirs(&self.store, &self.store.names_of(to).ok()?, at);
        (!all.is_empty()).then(|| all.iter().take(3).map(|t| t!("{} for {} · {}", format::write_there(t.zone.clock(at), format::WEEKDAY_AND_TIME), t.names[0], zones::difference(t.zone.offset(at), zones::here(at)))).collect::<Vec<_>>().join("  ·  "))
    }
    /// Another time for a message in the outbox.
    pub(super) fn change_time(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.outbox.iter().find(|o| o.id == id) else { return };
        let old = o.planned.unwrap_or(o.send_at);
        let theirs = self.store.names_of(&o.draft.to).ok().and_then(|n| super::clock::theirs(&self.store, &n, now_ms()).into_iter().next()).map(|t| (t.names[0].clone(), t.zone));
        let s = step(&self.store, Ask { title: t!("Send at"), last: "later_last", ready: SENDING, morning: when::AT_WORK, theirs, note: HONEST }, Rc::new(move |this, at, _, _, cx| {
            // Back to a time that has passed would be sending it.
            if this.check(this.store.reschedule(id, at), cx).is_some() { let undo = (old > now_ms() + 60_000).then_some(Undoable::Time(id, old)); this.say(t!("Will be sent {}", format::future_date(at, now_ms())), undo, false, cx) }
            this.reload(cx)
        }));
        palette::show(self, s, window, cx)
    }

    // ------------------------------------------------------- introductions

    /// The answer to somebody who brings the user together with others: they go to Bcc, the others to To.
    pub(super) fn intro(&self) -> Option<Draft> {
        let t = self.open.as_ref()?;
        let m = t.messages.iter().rev().find(|m| m.role != Role::Trash)?;
        if m.unsubscribe.is_some() || !reads_like_an_introduction(&m.subject, &m.text) { return None }
        let me = |e: &str| who::is_me(e, &self.accounts);
        let mut others: Vec<&Address> = vec![];
        for a in m.to.iter().chain(&m.cc) { if !me(&a.email) && !a.email.eq_ignore_ascii_case(&m.from.email) && !others.iter().any(|o| o.email.eq_ignore_ascii_case(&a.email)) { others.push(a) } }
        if me(&m.from.email) || others.is_empty() || others.len() > 5 { return None }
        let thanks = |a: &Address| crate::snippets::Snippet { body: "{first_name}".into(), ..Default::default() }.fill(&a.name, "").body;
        let known = |s: String| if s.starts_with('{') { String::new() } else { format!(" {s}") };
        let names: Vec<String> = others.iter().map(|a| thanks(a)).filter(|n| !n.starts_with('{')).collect();
        let body = t!("Thank you{} for the introduction, moving you to Bcc.\n\nHi{}, nice to meet you.", known(thanks(&m.from)), if names.is_empty() { String::new() } else { format!(" {}", names.join(t!(" and "))) });
        Some(Draft { account_id: m.account_id, source_id: Some(m.id), mode: ReplyMode::Reply, subject: format::prefixed(t!("Re:"), &m.subject), to: others.iter().map(|a| a.email.clone()).collect(), bcc: vec![m.from.email.clone()], body, ..Default::default() })
    }
}

fn reads_like_an_introduction(subject: &str, text: &str) -> bool {
    let t = format!(" {} {} ", zones::plain(subject), zones::plain(&text.lines().take_while(|l| !l.starts_with('>')).take(60).collect::<Vec<_>>().join(" ")));
    [" intro ", " intro:", " introduction", " introducing ", " introduce ", " meet ", " connect you", " connecting you", " connect the two", " put you in touch", " putting you in touch", " <> ", " te presento ", " les presento ", " os presento ", " presentaros", " presentarte ", " ponerlos en contacto", " poneros en contacto"].iter().any(|w| t.contains(w))
}

pub(crate) fn notice(r: &Reminder, store: &Store, prefs: &crate::notify::Prefs, minute: u32) -> Option<SystemNotification> {
    // The same rules as for new mail; it is in the inbox in any case.
    let e = Event::NewMail { account_id: r.account_id, thread_id: r.thread_id.unwrap_or(0), from: String::new(), subject: r.subject.clone(), snippet: String::new() };
    let n = prefs.notice(&e, minute)?;
    let who = store.names_of(&r.to).unwrap_or_default().first().map(|a| format::shorten(&who::clean(a.display()), 60)).unwrap_or_default();
    let action = |id: &'static str, label: &'static str| SystemNotificationAction { id: id.into(), label: label.into() };
    Some(SystemNotification { tag: if r.thread_id.is_some() { n.tag } else { "reminders".into() }, title: if r.bounced { t!("Your message to {who} was not delivered") } else { t!("No reply from {who} {}", since(r, now_ms())) }.into(),
        body: if prefs.discreet { t!("Open Ugot to follow up").into() } else { n.body.lines().next().unwrap_or_default().to_string().into() }, actions: if r.thread_id.is_some() { vec![action("follow-up", t!("Follow up")), action("done", t!("Done"))] } else { vec![] } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Services;
    use crate::snippets::{self, Snippet};
    use core::prelude::v1::test;

    fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); crate::theme::start(store.clone(), cx); crate::commands::bind(cx); super::super::composer::bind(cx); super::super::palette::bind(cx) });
        let (services, _) = Services::start(store, std::sync::Arc::new(MemorySecrets::default()), true);
        let slot = Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view({ let slot = slot.clone(); move |window, cx| {
            let v = cx.new(|cx| Ugot::new(services, window, cx));
            *slot.borrow_mut() = Some(v.clone());
            gpui_kit::component::Root::new(v, window, cx)
        }});
        let v = slot.borrow_mut().take().unwrap();
        (v, cx)
    }
    fn new(this: &mut Ugot, to: &str, window: &mut Window, cx: &mut Context<Ugot>) {
        let d = Draft { account_id: this.accounts[0].id, to: vec![to.into()], subject: "Hello".into(), body: "Text".into(), ..Default::default() };
        this.compose(d, window, cx)
    }

    #[gpui_kit::test]
    fn sends_at_the_chosen_time_and_it_can_be_changed(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let at = now_ms() + 2 * 86_400_000;
        v.update_in(cx, |this, window, cx| { new(this, "jonas@weber.example", window, cx); this.composer.clone().unwrap().update(cx, |c, cx| { c.remind_at(Some(at - 86_400_000), "in 3 days", cx); c.send_at(at, cx) }) });
        cx.run_until_parked();
        v.update_in(cx, |this, window, cx| {
            let o = this.outbox[0].clone();
            assert!(this.composer.is_none() && o.planned == Some(at) && o.send_at == at);
            // Counted from when it leaves, not from when it was typed.
            assert!(o.draft.remind_at.unwrap() > at + 2 * 86_400_000);
            this.store.reschedule(o.id, at + 1).unwrap();
            this.undo_last(window, cx);
        });
        cx.run_until_parked();
        // Undo brings it back to change, with everything it had.
        v.update_in(cx, |this, _, _| assert!(this.outbox.is_empty() && this.composer.is_some()));
    }

    #[gpui_kit::test]
    fn the_field_never_guesses(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, _, _| {
            let theirs = Some(("Jonas".to_string(), Zone::by_id("Asia/Singapore").unwrap()));
            let ask = Ask { title: "", last: "later_last", ready: SENDING, morning: when::AT_WORK, theirs, note: HONEST };
            let s = step(&this.store, ask, Rc::new(|_, _, _, _, _| {}));
            assert!(s.only_typed && s.entries.iter().any(|e| e.label.contains("their time")));
            let typed = s.typed.unwrap();
            let lines = |t: &str| typed(t);
            assert!(matches!(lines("fri 9am narnia")[0].then, palette::Then::Nothing));
            assert_eq!((lines("fri 9am CST").len(), lines("fri 9am mexico").len(), lines("fri 9am singapore").len()), (3, 5, 1));
            assert!(lines("fri 9am mexico")[0].section.contains("several time zones"));
            assert!(lines("fri 9am their time")[0].label.ends_with("in Singapore"));
            assert!(lines("tomorrow 9am")[0].hint.contains("for Jonas"));
        });
    }

    #[gpui_kit::test]
    fn undo_send_lasts_as_long_as_the_user_wants(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        for (seconds, offered) in [(30i64, true), (0, false)] {
            v.update_in(cx, |this, window, cx| { this.store.set_setting(UNDO, &seconds).unwrap(); new(this, "marta@studio.example", window, cx); this.composer.clone().unwrap().update(cx, |c, cx| c.send_for_test(cx)) });
            cx.run_until_parked();
            v.update_in(cx, |this, window, cx| {
                let left = this.outbox[0].send_at - now_ms();
                assert!((left - seconds * 1000).abs() < 3000 && this.outbox[0].planned.is_none(), "{left}");
                assert_eq!(this.toast.as_ref().is_some_and(|t| t.undo), offered);
                if offered { this.undo_last(window, cx); assert!(this.outbox.is_empty() && this.composer.is_some()); this.composer = None }
            });
        }
    }

    /// By Undo, by Edit in the outbox and by Cancel there: closed without a change, the text is in Drafts, once.
    #[gpui_kit::test]
    fn what_is_taken_back_is_never_lost(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        for way in 0..3 {
            let had = v.update_in(cx, |this, window, cx| { new(this, "marta@studio.example", window, cx); this.composer.clone().unwrap().update(cx, |c, cx| c.send_for_test(cx)); this.store.drafts().unwrap().len() });
            cx.run_until_parked();
            v.update_in(cx, |this, window, cx| {
                let id = this.outbox[0].id;
                match way { 0 => this.undo_last(window, cx), 1 => this.take_back(id, window, cx), _ => this.cancel_waiting(id, cx) }
                let kept = |this: &Ugot| this.store.drafts().unwrap().iter().filter(|d| d.body == "Text").count();
                assert_eq!((kept(this), this.store.drafts().unwrap().len(), this.composer.is_some()), (1, had + 1, way < 2), "{way}");
                this.put_away_composer(cx);
                assert_eq!(kept(this), 1, "{way}");
                if way < 2 { assert_eq!(this.toast.as_ref().unwrap().text, "Draft saved") }
                for d in this.store.drafts().unwrap() { if d.body == "Text" { this.store.delete_draft(d.id).unwrap() } }
            });
        }
    }

    /// A letter that Ugot has written, such as an invitation.
    #[gpui_kit::test]
    fn what_ugot_wrote_is_kept_before_it_is_shown(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let d = Draft { account_id: this.accounts[0].id, to: vec!["marta@studio.example".into()], body: "Invited".into(), ..Default::default() };
            let kept = |this: &Ugot| this.store.drafts().unwrap().iter().filter(|d| d.body == "Invited").count();
            this.compose_kept(d, window, cx);
            assert_eq!(kept(this), 1);
            this.put_away_composer(cx);
            assert_eq!((kept(this), this.toast.as_ref().unwrap().text.as_ref()), (1, "Draft saved"));
        });
    }

    #[gpui_kit::test]
    fn a_snippet_with_a_hole_is_not_sent_unasked(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let s = Snippet { name: "Hi".into(), body: "Hi {first_name}, about {topic}".into(), cc: vec!["olu@adeyemi.example".into()], subject: "Not used".into() };
        v.update_in(cx, |this, window, cx| {
            snippets::save(&this.store, std::slice::from_ref(&s)).unwrap();
            new(this, "jonas@weber.example", window, cx);
            this.composer.clone().unwrap().update(cx, |c, cx| { c.insert_snippet(&s, Some(0..4), window, cx) });
        });
        cx.run_until_parked();
        v.update_in(cx, |this, _, cx| this.composer.clone().unwrap().update(cx, |c, cx| c.send_for_test(cx)));
        cx.run_until_parked();
        v.update_in(cx, |this, _, cx| {
            let c = this.composer.clone().unwrap();
            assert!(this.outbox.is_empty());
            let d = c.read(cx).draft_for_test();
            assert_eq!((d.body.as_str(), d.subject.as_str(), d.cc.len()), ("Hi Jonas, about {topic}", "Hello", 1));
            c.update(cx, |c, cx| c.send_for_test(cx));
        });
        cx.run_until_parked();
        v.update_in(cx, |this, _, _| assert_eq!(this.outbox.len(), 1, "the second time is the user's word"));
    }

    #[gpui_kit::test]
    fn a_reminder_shows_up_and_is_done(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            // The user wrote last nowhere in the inbox, so Sent.
            this.go(Place::Mail(ugot_core::View::Sent), crate::app::Scope::All, window, cx);
            let a = this.accounts[0].id;
            let folder = this.store.folders(a).unwrap().into_iter().find(|f| f.role == Role::Sent).unwrap().id;
            let id = this.store.ingest(&IncomingMessage { account_id: a, folder_id: folder, uid: 90_000, role: Role::Sent, seen: true, flagged: false, message_id: "<offer@x>".into(), references: vec![], subject: "Offer".into(), from: Address::new("Alex", "alex@example.com"),
                reply_to: vec![], to: vec![Address::new("Jonas Weber", "jonas@weber.example")], cc: vec![], bcc: vec![], date: now_ms() - 3 * 86_400_000, text: "Well?".into(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default() }).unwrap().unwrap();
            let thread = this.store.message(id).unwrap().unwrap().thread_id;
            this.reload(cx);
            this.show_mail(thread, window, cx);
            assert!(this.waits());
            this.store.remind(thread, now_ms() - 1).unwrap();
            this.wake_reminders(cx);
            this.go(Place::Mail(ugot_core::View::Inbox), crate::app::Scope::All, window, cx);
            assert!(this.rows[0].id == thread && this.waiting[0].due && this.due_mark(thread, cx).is_some());
            assert!(state(&this.waiting[0], now_ms()).starts_with("No reply since "));
            this.show_mail(thread, window, cx);
            this.follow_up(window, cx);
            assert_eq!(this.composer.clone().unwrap().read(cx).draft_for_test().to, ["jonas@weber.example"]);
            assert!(this.outbox.is_empty());
            this.composer = None;
            this.reminder_done(thread, window, cx);
            assert!(this.waiting.is_empty() && this.rows[0].id != thread);
            this.undo_last(window, cx);
            assert!(this.waiting[0].due);
        });
    }

    #[test]
    fn introductions() {
        for (s, t) in [("Intro: Alex <> Bo", ""), ("Bo", "Alex, meet Bo."), ("Hola", "Alex, te presento a Bo"), ("Hello", "I would like to introduce you to Bo")] { assert!(reads_like_an_introduction(s, t), "{s} {t}") }
        for (s, t) in [("Lunch", "See you at noon"), ("Re: Plan", "Fine.\n> Alex, meet Bo.")] { assert!(!reads_like_an_introduction(s, t), "{s} {t}") }
    }
}
