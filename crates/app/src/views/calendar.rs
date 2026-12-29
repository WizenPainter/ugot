//! The calendar: what is shown of it, what the keys do, and making, moving and removing events. The drawing and the
//! mouse are in `grid`, the chosen event in `side`, whom a change is told in `guests`, mail in `marks`.

mod add;
mod flights;
mod form;
mod grid;
mod guests;
mod hand;
mod invite;
mod list;
mod marks;
mod meet;
mod month;
pub(crate) mod next;
mod find;
mod offer;
mod share;
mod side;

use ugot_core::calendar::{changes::Change, habits::{self, Habits}, usual, words::{self, blank, long, span, span_of_days, span_there}};

use super::palette::{self, Entry, Step};
use crate::app::{Place, Ugot, Undoable};
use crate::calendar::{date, moment, spot, typed, week_of, week_start, whole_day, MS, SNAP};
use crate::commands::Cmd;
use crate::format;
use crate::theme::{self, Tone};
use crate::zones::{self, Zone};
use chrono::{Datelike, Weekday};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};
use ugot_core::calendar::{Calendar, EventDraft, Occurrence, Planned, Scope};
use ugot_core::{now_ms, Store};
use gpui_kit::component::menu::ContextMenuExt;
use hand::Under;

actions!(naming, [Forget, Before, After, More]);
pub fn bind(cx: &mut App) {
    form::bind(cx);
    let typed = Some("TypedEvent > Input");
    cx.bind_keys([KeyBinding::new("escape", Forget, Some("NamingEvent")), KeyBinding::new("escape", Forget, Some("NamingEvent > Input")), KeyBinding::new("cmd-enter", More, typed), KeyBinding::new("up", Before, typed), KeyBinding::new("down", After, typed), KeyBinding::new("tab", After, typed), KeyBinding::new("shift-tab", Before, typed)])
}

/// Kept: the time zones beside the hours, the nearest to the days first. Nothing stands for this computer's own.
const ZONES: &str = "calendar_zones";
const DAYS: &str = "calendar_days";
/// Columns of hours.
const MOST: usize = 3;
/// How long it takes to glide to other days.
const GLIDE: Duration = Duration::from_millis(160);

/// Something moved, made longer, or drawn on empty time with the mouse.
pub(super) struct Drag { what: Hold, from: Point<Pixels>, at: Point<Pixels>, /// It has left the spot where the button went down.
    moved: bool, start: i64, end: i64, all_day: bool, /// Only the event in the panel is changed by it, which is kept later.
    edit: bool }
#[derive(Clone)]
pub(super) enum Hold { /// Where it began, as day and minute, or as a day alone.
    New(i32, i32, bool), /// An event, and how far into it the pointer is, in minutes.
    Move(Box<Occurrence>, i32), Top(Box<Occurrence>), Bottom(Box<Occurrence>), /// Scheduled mail, and how far into it.
    Mail(Planned, i32) }

/// A new event in one line: what it can mean, which of that is meant, and where the user was looking before.
struct Writing { /// A mail that time is found for. Then only the time is written, or drawn on the days.
    title: Option<String>, input: Entity<InputState>, lines: Vec<typed::Typed>, at: usize, slot: i64, before: (f64, f32), _sub: Subscription }
/// An event as it would be: held, typed, or changed and not kept yet. What is in the panel can be taken in the hand.
struct Ghost { start: i64, end: i64, all_day: bool, tone: Tone, title: SharedString, o: Option<Occurrence> }
impl Ghost { fn up(&self) -> bool { self.all_day || self.end - self.start >= MS } }

pub struct Cal {
    zones: Vec<Zone>,
    pub(super) days: i32,
    /// The first day shown, also between two, and the hour at the top.
    left: f64,
    top: f32,
    glide: Option<(f64, f64, Instant)>,
    settling: Option<Task<()>>,
    /// Where days and hours were drawn last.
    area: Rc<Cell<Bounds<Pixels>>>,
    pub(super) calendars: Vec<Calendar>,
    pub(super) events: Vec<Occurrence>,
    loaded: Option<(i32, i32)>,
    /// Something changed since.
    pub stale: bool,
    /// Counts what may have changed in the calendar.
    pub changes: u64,
    pub(super) invited: Option<invite::Invited>,
    flown: Option<flights::Flown>,
    /// The events that are flights: the number and the picture of the airline.
    flying: Vec<(i64, String, ugot_core::calendar::flights::Logo)>,
    /// How wide the card above a mail was drawn last.
    card: Rc<Cell<Pixels>>,
    /// The event chosen, and when it starts.
    pub chosen: Option<(i64, i64)>,
    drag: Option<Drag>,
    writing: Option<Writing>,
    panel: Option<side::Panel>,
    /// Changed, while the question about it is open.
    pending: Option<EventDraft>,
    /// What the right button of the mouse went down on, and the event that was copied.
    under: Option<hand::Under>,
    copied: Option<hand::Copied>,
    /// The month that the small one in the sidebar was turned to, by its first day. Otherwise the one looked at.
    small: Option<i32>,
    /// What was in the panel then. It comes back if nothing is answered.
    asked: Option<side::Panel>,
    /// An event just changed, which may have another number and time now.
    follow: Option<(i64, i64, String)>,
    pub(super) planned: Vec<Planned>,
    /// How each calendar is drawn, and for which theme.
    tones: (u64, Vec<(i64, Tone)>),
    /// The same for the colors of single events.
    shades: Vec<(u32, Tone)>,
    /// How wide one clock beside the hours is.
    clock: f32,
    minute: i64,
    /// Times that are being chosen for a message.
    offer: Option<offer::Offer>,
    /// The next event, and for which minute and state of the calendar it was looked up.
    next: ((i64, u64), Option<Occurrence>),
    ahead: Option<Task<()>>,
}
impl Cal {
    pub fn new(store: &Store) -> Self {
        let habits = Habits::read(store);
        habits.hold();
        let ids: Vec<String> = store.setting(ZONES).ok().flatten().unwrap_or_default();
        let mut zones: Vec<Zone> = ids.iter().filter_map(|id| if id.is_empty() { Some(Zone::here()) } else { Zone::by_id(id) }).take(MOST).collect();
        if zones.is_empty() { zones.push(Zone::here()) }
        let days: i32 = store.setting(DAYS).ok().flatten().filter(|d| (1..=9).contains(d) || *d == month::MONTH).unwrap_or(7);
        let mut this = Self { zones, days, left: 0., top: habits.work.map_or(7.5, |w| (w.0 as f32 / 60. - 0.5).max(0.)), glide: None, settling: None, area: Default::default(), flying: vec![], calendars: vec![], events: vec![], loaded: None, stale: true, changes: 0, invited: None, flown: None, card: Default::default(), chosen: None, drag: None, writing: None, panel: None, pending: None, under: None, copied: None, small: None, asked: None, shades: vec![], follow: None, planned: vec![], tones: (0, vec![]), clock: 56., minute: 0, offer: None, next: ((0, u64::MAX), None), ahead: None };
        this.left = f64::from(this.first_for(this.today()));
        this
    }
    fn zone(&self) -> &Zone { &self.zones[0] }
    fn today(&self) -> i32 { spot(self.zone(), now_ms()).0 }
    /// A week begins where weeks begin; so many days begin with the one asked for.
    fn first_for(&self, day: i32) -> i32 { if self.is_month() { let d = date(day); week_of(crate::calendar::number(d.with_day(1).unwrap_or(d)), first_weekday()) } else if self.days == 7 { week_of(day, first_weekday()) } else { day } }
    /// Where it is going, or is.
    fn heading(&self) -> i32 { self.glide.map_or(self.left, |g| g.1).round() as i32 }
    /// How far the glide has come. True while it goes on.
    fn step(&mut self) -> bool {
        let Some((from, to, since)) = self.glide else { return false };
        let t = (since.elapsed().as_secs_f64() / GLIDE.as_secs_f64()).min(1.);
        self.left = to + (from - to) * (1. - t).powi(3);
        if t >= 1. { (self.left, self.glide) = (to, None) }
        self.glide.is_some()
    }
    fn go_to(&mut self, first: i32, cx: &App) {
        let to = f64::from(first);
        // From far away only the end of the way is seen.
        let from = self.left.clamp(to - f64::from(self.days), to + f64::from(self.days));
        if cx.reduce_motion() || from == to { (self.left, self.glide) = (to, None) } else { (self.left, self.glide) = (from, Some((from, to, Instant::now()))) }
        (self.settling, self.small) = (None, None);
    }
    /// What is needed around the days shown, read again when it is not there or has changed.
    fn load(&mut self, store: &Store) -> ugot_core::Result<()> {
        let (a, b) = (self.left.floor() as i32 - 1, self.left.ceil() as i32 + self.days + 1);
        if !self.stale && self.loaded.is_some_and(|l| l.0 <= a && l.1 >= b) { return Ok(()) }
        let (from, to) = (a - 14, b + 21);
        // Marked first: what cannot be read is not tried again on every frame.
        (self.loaded, self.stale) = (Some((from, to)), false);
        self.calendars = store.calendars()?;
        let (a, b) = (moment(self.zone(), from, 0), moment(self.zone(), to, 0));
        self.events = store.occurrences(a - MS, b + MS)?;
        if !habits::now().declined { self.events.retain(|o| o.answer != Some(ugot_core::calendar::Answer::No)) }
        self.planned = store.planned(a, b)?;
        self.flying = store.flying(a - 2 * MS, b + 2 * MS)?;
        self.tones.1.clear();
        if let Some((id, start, title)) = self.follow.take() { self.chosen = self.events.iter().find(|o| (o.event_id, o.event.start) == (id, start)).or(self.events.iter().find(|o| o.event.start == start && o.event.title == title)).map(|o| (o.event_id, o.event.start)) }
        Ok(())
    }
    fn tint(&mut self, cx: &App) {
        if self.tones.0 != theme::stamp() { self.shades.clear() }
        let own: Vec<u32> = self.events.iter().map(|o| &o.event).chain(self.panel.as_ref().map(|p| &p.draft)).chain(self.pending.as_ref()).filter_map(|e| e.color).collect();
        for color in own { if !self.shades.iter().any(|s| s.0 == color) { self.shades.push((color, theme::tone(color, cx))) } }
        if self.tones.0 == theme::stamp() && self.tones.1.len() == self.calendars.len() { return }
        self.tones = (theme::stamp(), self.calendars.iter().map(|c| (c.id, theme::tone(c.color, cx))).collect());
    }
    fn tone(&self, calendar: i64) -> Tone { self.tones.1.iter().find(|t| t.0 == calendar).or(self.tones.1.first()).map_or_else(|| Tone { bar: blue(), wash: blue(), hover: blue(), text: white(), small: white(), open: blue(), old: blue(), old_text: white(), full: blue() }, |t| t.1) }
    /// An event may have a color of its own.
    fn tone_of(&self, e: &EventDraft) -> Tone { e.color.and_then(|c| self.shades.iter().find(|s| s.0 == c)).map_or_else(|| self.tone(e.calendar_id), |s| s.1) }
    /// Somewhere else than it is kept: held by the mouse, or moved in the panel.
    fn gone(&self, o: &Occurrence) -> bool {
        let same = |h: &Occurrence| (h.event_id, h.original_start) == (o.event_id, o.original_start);
        self.drag.as_ref().is_some_and(|d| d.moved && matches!(&d.what, Hold::Move(h, _) | Hold::Top(h) | Hold::Bottom(h) if same(h))) || self.panel.as_ref().is_some_and(|p| !p.new && p.moved() && same(&p.o))
    }
    fn ghost(&self) -> Option<Ghost> {
        let titled = |t: &str| if t.trim().is_empty() { t!("New event").into() } else { named(t) };
        let of = |d: &EventDraft| Ghost { start: d.start, end: d.end, all_day: d.all_day, tone: self.tone_of(d), title: named(&d.title), o: None };
        if let Some(d) = self.drag.as_ref().filter(|d| d.moved) {
            let (tone, title) = match &d.what { Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) => (self.tone_of(&o.event), if o.event_id == 0 { titled(&o.event.title) } else { named(&o.event.title) }), Hold::Mail(Planned::Mail { subject, .. }, _) => (self.tone(0), subject.clone().into()), _ => (self.tone(self.home()), t!("New event").into()) };
            return Some(Ghost { start: d.start, end: d.end, all_day: d.all_day, tone, title, o: None })
        }
        if let Some(w) = &self.writing { return w.lines.get(w.at).filter(|t| t.unread.is_empty()).map(|t| Ghost { start: t.start, end: t.end, all_day: t.all_day, tone: self.tone(self.home()), title: titled(&t.title), o: None }) }
        if let Some(d) = &self.pending { return Some(of(d)) }
        self.panel.as_ref().filter(|p| p.moved()).map(|p| Ghost { title: if p.new { titled(&p.draft.title) } else { named(&p.draft.title) }, o: p.held(), ..of(&p.draft) })
    }
    /// The calendar a new event goes to.
    fn home(&self) -> i64 { let own = habits::now().calendar; self.calendars.iter().find(|c| c.writable && Some(c.id) == own).or(self.calendars.iter().find(|c| c.writable && c.shown)).or(self.calendars.iter().find(|c| c.writable)).map_or(1, |c| c.id) }
    fn writable(&self, o: &Occurrence) -> bool { self.calendars.iter().any(|c| c.id == o.event.calendar_id && c.writable) }
    fn chosen(&self) -> Option<&Occurrence> { let (id, at) = self.chosen?; self.events.iter().find(|o| (o.event_id, o.event.start) == (id, at)) }
    fn show_event(&mut self, d: &EventDraft, cx: &App) { let at = if d.all_day { moment(self.zone(), whole_day(d.start), (self.top * 60.) as i32 + 1) } else { d.start }; self.show_time(at, cx) }
    /// Brings a time into view, where it is not.
    fn show_time(&mut self, at: i64, cx: &App) {
        let (day, minute) = spot(self.zone(), at);
        let first = self.heading();
        // In the month its own days count, not the ones around it.
        let hidden = if self.is_month() { date(day).month() != date(self.month()).month() } else { day < first || day >= first + self.days };
        if hidden { let to = self.first_for(day); self.go_to(to, cx) }
        let (hour, tall) = (minute as f32 / 60., grid::hours_high(self.area.get()));
        // What is typed would be under the field in the lower part, and an offered time under the card.
        let tall = if self.offer.is_some() { (tall - 4.).max(1.2) } else if self.writing.is_some() { tall * 0.6 } else { tall };
        if hour < self.top || hour + 1. > self.top + tall { self.top = hour - (tall / 3.).min((tall - 1.).max(0.)) }
    }
}
fn first_weekday() -> Weekday {
    if let Some(d) = habits::now().first.and_then(|d| Weekday::try_from(d).ok()) { return d }
    static FIRST: std::sync::OnceLock<Weekday> = std::sync::OnceLock::new();
    *FIRST.get_or_init(|| week_start(&region()))
}
/// Below a line whose day is not understood.
fn which_day(odd: &str) -> String { t!("Which day is “{}”? Return opens the details, and there you choose it.", odd) }
/// Where the user is, as the system says: "de-DE".
pub fn region() -> String { std::env::var("UGOT_TEST_REGION").ok().filter(|_| cfg!(feature = "driver")).or_else(sys_locale::get_locale).unwrap_or_default() }
/// The name of a day, from Monday, 0.
pub(super) fn day_of_week(d: i32) -> String { format::write_there(date(week_of(0, Weekday::Mon) + d).and_time(Default::default()), "%A") }
pub(super) fn named(title: &str) -> SharedString { words::named(title).into() }

impl Ugot {
    pub(crate) fn chosen_event(&self) -> Option<&Occurrence> { self.cal.chosen() }
    /// The red line moves on by itself.
    pub(crate) fn tick_calendar(&mut self, cx: &mut Context<Self>) {
        self.look_ahead(cx);
        let m = now_ms() / 60_000;
        if self.place == Place::Calendar && self.cal.minute != m { self.cal.minute = m; cx.notify() }
    }
    pub(crate) fn go_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.cal.stale = true; if self.place != Place::Calendar { self.run(Cmd::GoCalendar, window, cx) } cx.notify() }
    /// The days are needed even where there is no room for them beside the message.
    pub(super) fn offering(&self) -> bool { self.cal.offer.is_some() }
    /// The words of all languages and the cities of all time zones are read once, which took the first letters 70 ms.
    fn warm_words(cx: &mut Context<Self>) { cx.background_spawn(async { drop((typed::read("tomorrow 9am", now_ms(), 0, None, &Zone::here()), zones::find("nowhere"))) }).detach() }
    fn home_calendar(&mut self) -> i64 { if self.cal.calendars.is_empty() { self.cal.calendars = self.store.calendars().unwrap_or_default() } self.cal.home() }

    /// True when the command was one for the calendar, or means something else there.
    pub(crate) fn run_calendar(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let here = self.place == Place::Calendar;
        if here && self.cal.offer.is_some() && self.cal.drag.is_none() {
            match cmd {
                Cmd::Back => { self.end_offer(false, window, cx); return true }
                Cmd::CalEdit => { self.enter_offer(window, cx); return true }
                Cmd::CalDelete => { if let Some(o) = &mut self.cal.offer { o.slots.pop(); } cx.notify(); return true }
                Cmd::CalCreate | Cmd::CalNew | Cmd::CalMonth | Cmd::CalDown | Cmd::CalUp | Cmd::CalPaste => return true,
                _ => {}
            }
        }
        match cmd {
            Cmd::FreeTimes => self.start_offer(window, cx),
            Cmd::GoCalendar => {
                if !here { self.cal.stale = true }
                Self::warm_words(cx);
                self.go(Place::Calendar, self.scope.clone(), window, cx)
            }
            Cmd::CalCreate if here => self.write_event(None, window, cx),
            Cmd::CalFlight => self.new_flight(window, cx),
            Cmd::CalNew => { if !here { self.go_calendar(window, cx) } self.new_in_full(window, cx) }
            // The event has the name of the mail.
            Cmd::BlockTime => { let Some(s) = self.open.as_ref().map(|t| named(&t.summary.subject).to_string()) else { return true }; self.go_calendar(window, cx); self.write_event(Some(s), window, cx) }
            Cmd::CalCreate => { Self::warm_words(cx); let s = self.new_event_step(); palette::show(self, s, window, cx) }
            Cmd::CalDate => { let s = self.date_step(); palette::show(self, s, window, cx) }
            Cmd::CalJoin => self.join_next(cx),
            Cmd::InviteYes => self.answer_invitation(ugot_core::calendar::Answer::Yes, cx),
            Cmd::InviteMaybe => self.answer_invitation(ugot_core::calendar::Answer::Maybe, cx),
            Cmd::InviteNo => self.answer_invitation(ugot_core::calendar::Answer::No, cx),
            Cmd::CalAdd => self.add_calendar(window, cx),
            Cmd::CalZones => { let s = self.zones_step(); palette::show(self, s, window, cx) }
            Cmd::Search if here => { let s = self.find_event_step(cx); palette::show(self, s, window, cx) }
            Cmd::Back if here => {
                if self.cancel_drag(window, cx) || self.cal.drag.take().is_some() { cx.notify(); return true }
                if self.cal.writing.is_some() { self.forget_naming(window, cx) } else if self.cal.panel.as_ref().is_some_and(|p| p.new || p.changed()) { self.leave_panel(window, cx) } else { self.cal.chosen = None }
                cx.notify();
            }
            _ if !crate::commands::in_calendar(cmd) => return false,
            _ if !here => return true,
            Cmd::CalToday => {
                let (first, now) = (self.cal.first_for(self.cal.today()), now_ms());
                self.cal.go_to(first, cx);
                self.cal.show_time(now, cx);
            }
            Cmd::CalNext | Cmd::CalPrevious if self.cal.is_month() => { let first = self.cal.month(); let to = self.cal.first_for(if cmd == Cmd::CalNext { first + 31 } else { first - 1 }); self.cal.go_to(to, cx) }
            Cmd::CalNext | Cmd::CalPrevious => { let by = if cmd == Cmd::CalNext { self.cal.days } else { -self.cal.days }; let to = self.cal.heading() + by; self.cal.go_to(to, cx) }
            Cmd::CalDay => self.show_days(1, cx),
            Cmd::CalWeek => self.show_days(7, cx),
            Cmd::CalMonth => self.show_days(month::MONTH, cx),
            Cmd::Days(n) => self.show_days(i32::from(n), cx),
            Cmd::CalDown | Cmd::CalUp => self.step_event(cmd == Cmd::CalDown, cx),
            Cmd::CalEdit => if let Some(o) = self.cal.chosen().cloned() { if self.may_change(&o, cx) { self.edit_panel(window, cx) } },
            Cmd::CalDelete => if let Some(o) = self.cal.chosen().cloned() { if self.may_change(&o, cx) { self.remove_event(o, window, cx) } },
            Cmd::CalCopy => if let Some(o) = self.cal.chosen().cloned() { self.copy_event(&o, cx) },
            Cmd::CalCut => if let Some(o) = self.cal.chosen().cloned() { self.cut_event(o, window, cx) },
            Cmd::CalPaste => self.paste_event(None, window, cx),
            Cmd::CalDuplicate => if let Some(o) = self.cal.chosen().cloned() { self.duplicate_event(&o, window, cx) },
            Cmd::CalEarlier => self.nudge(-SNAP, 0, 0, window, cx),
            Cmd::CalLater => self.nudge(SNAP, 0, 0, window, cx),
            Cmd::CalDayBefore => self.nudge(0, -1, 0, window, cx),
            Cmd::CalDayAfter => self.nudge(0, 1, 0, window, cx),
            Cmd::CalShorter => self.nudge(0, 0, -SNAP, window, cx),
            Cmd::CalLonger => self.nudge(0, 0, SNAP, window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }
    /// Something was set about the calendar. The days looked at stay, by weeks that may begin with another day.
    pub(crate) fn new_habits(&mut self, cx: &mut Context<Self>) {
        self.cal.stale = true;
        let day = if self.cal.is_month() { self.cal.month() } else { self.cal.heading() + 3 };
        if self.cal.is_month() || self.cal.days == 7 { (self.cal.left, self.cal.glide) = (f64::from(self.cal.first_for(day)), None) }
        cx.notify()
    }
    pub(super) fn show_days(&mut self, n: i32, cx: &mut Context<Self>) {
        // The day looked at stays: the chosen event's, today if it is there, or the first.
        let (first, today) = (self.cal.heading(), self.cal.today());
        let day = self.cal.chosen().map(|o| if o.event.all_day { whole_day(o.event.start) } else { spot(self.cal.zone(), o.event.start).0 }).unwrap_or(if (first..first + self.cal.days).contains(&today) { today } else { first });
        self.cal.days = n;
        let _ = self.store.set_setting(DAYS, &n);
        (self.cal.left, self.cal.glide) = (f64::from(self.cal.first_for(day)), None);
        cx.notify();
    }
    /// To the next or previous event; the first time to what is on now or next.
    fn step_event(&mut self, down: bool, cx: &mut Context<Self>) {
        let (first, now) = (moment(self.cal.zone(), self.cal.heading(), 0), now_ms());
        let events: Vec<&Occurrence> = self.cal.events.iter().filter(|o| !o.cancelled).collect();
        let at = self.cal.chosen.and_then(|c| events.iter().position(|o| (o.event_id, o.event.start) == c));
        let i = match at {
            Some(i) => if down { Some(i + 1) } else { i.checked_sub(1) },
            None if (first..first + i64::from(self.cal.days) * MS).contains(&now) => events.iter().position(|o| !o.event.all_day && o.event.end > now),
            None => events.iter().position(|o| !o.event.all_day && o.event.start >= first)
        };
        let Some(o) = i.and_then(|i| events.get(i)) else { return };
        let (key, d) = ((o.event_id, o.event.start), o.event.clone());
        self.cal.chosen = Some(key);
        self.cal.show_event(&d, cx);
    }

    // ---------------------------------------------------------- changing

    fn may_change(&mut self, o: &Occurrence, cx: &mut Context<Self>) -> bool {
        let ok = self.cal.writable(o);
        if !ok { self.say(t!("This calendar can only be read"), None, false, cx) }
        ok
    }
    /// The chosen event moved by minutes, by days, or made longer.
    fn nudge(&mut self, minutes: i32, days: i32, longer: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.cal.chosen().cloned() else { return };
        if !self.may_change(&o, cx) { return }
        let mut d = o.event.clone();
        if d.all_day {
            if days == 0 && longer == 0 { return }
            (d.start, d.end) = (d.start + i64::from(days) * MS, (d.end + i64::from(days + longer.signum()) * MS).max(d.start + i64::from(days + 1) * MS));
        } else {
            let z = self.cal.zone();
            let (day, m) = spot(z, d.start);
            let start = moment(z, day + days, m + minutes);
            (d.start, d.end) = (start, (start + d.end - d.start + i64::from(longer) * 60_000).max(start + i64::from(SNAP) * 60_000));
        }
        self.change_event(o, d, window, cx)
    }
    /// Keeps a change, and asks first which ones it is for if the event repeats.
    fn change_event(&mut self, o: Occurrence, to: EventDraft, window: &mut Window, cx: &mut Context<Self>) { self.change_online(o, to, None, window, cx) }
    fn change_online(&mut self, o: Occurrence, to: EventDraft, online: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if o.event == to && online.is_none() { return }
        // Seen where it would go until it is there, or not.
        self.cal.pending = Some(to.clone());
        self.which(&o, t!("Change||an event"), move |this, o, scope, window, cx| this.settle_online(Change::Set(Box::new(o.clone()), scope, to.clone()), online, window, cx), window, cx)
    }
    fn remove_event(&mut self, o: Occurrence, window: &mut Window, cx: &mut Context<Self>) {
        if self.remove_trip(&o, window, cx) { return }
        self.which(&o, t!("Delete"), |this, o, scope, window, cx| this.settle_event(Change::Remove(Box::new(o.clone()), scope), window, cx), window, cx)
    }
    fn which(&mut self, o: &Occurrence, title: &'static str, run: impl Fn(&mut Ugot, &Occurrence, Scope, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        if o.event.repeats.is_empty() { run(self, o, Scope::This, window, cx); return cx.notify() }
        let run = Rc::new(run);
        let entries = [(Scope::This, t!("Only this one")), (Scope::Following, t!("This one and all that follow")), (Scope::All, t!("All of them"))].into_iter().map(|(scope, label)| {
            let (run, o) = (run.clone(), o.clone());
            Entry::new("", label, move |this, window, cx| { run(this, &o, scope, window, cx); cx.notify() })
        }).collect();
        palette::show(self, Step { title: title.into(), placeholder: t!("This event repeats. Which ones?").into(), entries, ..Default::default() }, window, cx)
    }
    fn forget_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.cal.writing.take() { (self.cal.left, self.cal.top, self.cal.glide) = (w.before.0, w.before.1, None) }
        self.focus.focus(window, cx);
        cx.notify()
    }
    /// Empty, with the alerts that events of its calendar have.
    fn fresh(&self, calendar: i64, start: i64, end: i64, all_day: bool, z: &Zone) -> EventDraft { EventDraft { alerts: usual::alerts(&self.store, calendar, all_day), ..blank(calendar, start, end, all_day, z) } }
    /// With all there is to say about it.
    fn new_in_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.flight_written(window, cx) { return }
        let (written, odd) = (self.written(), self.odd_written());
        if written.is_none() && self.save_panel(window, cx) { return }
        let calendar = self.home_calendar();
        let title = self.cal.writing.take().and_then(|w| w.title.or(Some(w.input.read(cx).value().trim().to_string()))).unwrap_or_default();
        let d = written.unwrap_or_else(|| {
            // On the days that are looked at.
            let (first, today, slot) = (self.cal.heading(), self.cal.today(), self.slot());
            let day = if self.cal.is_month() { self.cal.month() } else { first };
            let start = if self.cal.chosen().is_some() || (first..first + self.cal.days).contains(&today) { slot } else { moment(self.cal.zone(), day, 9 * 60) };
            EventDraft { title, ..self.fresh(calendar, start, start + i64::from(typed::usual()) * 60_000, false, self.cal.zone()) }
        });
        match odd { Some(odd) => self.open_odd(d, odd, window, cx), None => self.open_new(d, window, cx) }
    }

    // ------------------------------------------------------------ typing

    fn slot(&self) -> i64 { match self.cal.chosen() { Some(o) if self.place == Place::Calendar && !o.event.all_day => o.event.end, _ => typed::next_slot(now_ms()) } }
    /// One line that is read while it is typed. What it means stands on the days themselves until Enter.
    fn write_event(&mut self, title: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_panel(window, cx) { return }
        // It would lie on the field. ⌘Z still undoes.
        self.toast = None;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(match &title { Some(t) => t!("When? Tomorrow 2pm for 1 h, or draw it on the days: {}", named(t)), None => t!("Lunch with Ana tomorrow 1pm 45m").into() }));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, f, e: &InputEvent, window, cx| match e {
            InputEvent::Change => {
                let text = f.read(cx).value().to_string();
                let flight = this.flight_line(&text);
                let Some(w) = &mut this.cal.writing else { return };
                (w.lines, w.at) = (typed::read(&text, now_ms(), w.slot, None, &Zone::here()), 0);
                if let Some(f) = flight.filter(|_| w.title.is_none()) { w.lines.insert(0, f) }
                if let Some(t) = &w.title { for l in w.lines.iter_mut().filter(|l| l.title.is_empty() || !l.unread.is_empty()) { l.title = t.clone() } }
                this.show_written(cx)
            }
            InputEvent::PressEnter { .. } => this.keep_written(window, cx),
            _ => {}
        });
        self.cal.writing = Some(Writing { title, input, lines: vec![], at: 0, slot: self.slot(), before: (f64::from(self.cal.heading()), self.cal.top), _sub: sub });
        cx.notify();
    }
    fn show_written(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.written().filter(|_| self.odd_written().is_none()) { self.cal.show_event(&d, cx) }
        cx.notify()
    }
    /// The day that was typed and not understood.
    fn odd_written(&self) -> Option<String> { let w = self.cal.writing.as_ref()?; w.lines.get(w.at).map(|t| t.unread.clone()).filter(|t| !t.is_empty()) }
    /// With the day marked that has to be chosen.
    fn open_odd(&mut self, d: EventDraft, odd: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new(d, window, cx);
        if let Some(p) = &mut self.cal.panel { p.odd[0] = Some(odd) }
    }
    fn written(&self) -> Option<EventDraft> { let w = self.cal.writing.as_ref()?; w.lines.get(w.at).map(|t| self.draft_of(t, self.cal.home())) }
    fn draft_of(&self, t: &typed::Typed, calendar: i64) -> EventDraft { EventDraft { title: t.title.clone(), repeats: t.repeats.clone(), ..self.fresh(calendar, t.start, t.end, t.all_day, &t.zone.clone().unwrap_or_else(Zone::here)) } }
    fn choose_written(&mut self, by: i32, cx: &mut Context<Self>) { if let Some(w) = self.cal.writing.as_mut().filter(|w| !w.lines.is_empty()) { w.at = (w.at as i32 + by).rem_euclid(w.lines.len() as i32) as usize; self.show_written(cx) } }
    fn keep_written(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.flight_written(window, cx) { return }
        let Some(d) = self.written() else { return };
        if self.odd_written().is_some() { return self.new_in_full(window, cx) }
        self.cal.writing = None;
        self.focus.focus(window, cx);
        self.settle_event(Change::Add(d), window, cx)
    }

    /// The same from anywhere else, where what it came to stands below on both clocks.
    fn new_event_step(&mut self) -> Step {
        let (calendar, zones) = (self.home_calendar(), self.cal.zones.clone());
        let (slot, store) = (self.slot(), self.store.clone());
        let here = Zone::here();
        let line = move |t: typed::Typed| {
            if !t.unread.is_empty() {
                let (mut d, odd) = (blank(calendar, t.start, t.end, t.all_day, t.zone.as_ref().unwrap_or(&here)), t.unread);
                (d.title, d.repeats, d.alerts) = (t.title.clone(), t.repeats, usual::alerts(&store, calendar, t.all_day));
                return Entry::new("", named(&t.title), { let odd = odd.clone(); move |this, window, cx| {
                    if this.place != Place::Calendar { this.go_calendar(window, cx) }
                    if !this.save_panel(window, cx) { this.open_odd(d.clone(), odd.clone(), window, cx) }
                } }).hint(which_day(&odd))
            }
            let time = if t.all_day { span_of_days(t.start, t.end) } else { span(&here, t.start, t.end) };
            // The place named, or the other clock beside the hours.
            let there = t.zone.as_ref().or(zones.iter().find(|z| z.offset(t.start) != here.offset(t.start))).filter(|z| !t.all_day && z.offset(t.start) != here.offset(t.start));
            let hint = match there { Some(z) => span_there(z, t.start, t.end), None if t.offered => t!("The next free half hour. Add a time to choose another").into(), None => String::new() };
            let mut d = blank(calendar, t.start, t.end, t.all_day, t.zone.as_ref().unwrap_or(&here));
            (d.title, d.repeats, d.alerts) = (t.title.clone(), t.repeats, usual::alerts(&store, calendar, t.all_day));
            let e = Entry::new(t.ask.unwrap_or_default(), format!("{} · {time}", if t.title.is_empty() { t!("New event").into() } else { named(&t.title) }), move |this, window, cx| this.settle_event(Change::Add(d.clone()), window, cx));
            e.hint(hint)
        };
        let here = Zone::here();
        Step { title: t!("New event").into(), placeholder: t!("Lunch with Ana tomorrow 1pm 45m").into(), only_typed: true, note: t!("A time, a length, a place on earth and “every Monday” are understood, in any order.").into(),
            entries: vec![Entry::text(t!("Call Ken fri 9am Singapore time for 30 min")), Entry::text(t!("Trade fair 24 dec")), Entry::text(t!("Stand-up every weekday 9:15 15m"))],
            typed: Some(Rc::new(move |text| flights::typed_entry(text).into_iter().chain(typed::read(text, now_ms(), slot, None, &here).into_iter().map(&line)).collect())), ..Default::default() }
    }
    fn date_step(&self) -> Step {
        let go = |day: i32| move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| {
            if this.place != Place::Calendar { this.run(Cmd::GoCalendar, window, cx) }
            let first = this.cal.first_for(day);
            this.cal.go_to(first, cx);
            cx.notify();
        };
        let label = |day: i32| format::write_there(date(day).and_time(Default::default()), format::LONG_DAY);
        let today = self.cal.today();
        let entries = [(t!("Today"), today), (t!("Tomorrow"), today + 1), (t!("Next week"), week_of(today, first_weekday()) + 7), (t!("In a month"), today + 30)].into_iter().map(|(l, d)| Entry::new("", l, go(d)).hint(label(d))).collect();
        Step { title: t!("Go to a date").into(), placeholder: t!("24 dec, next friday, in 3 weeks…").into(), entries, only_typed: true,
            typed: Some(Rc::new(move |text| match typed::day(text) { Some(d) => vec![Entry::new("", label(d), go(d))], None => vec![Entry::text(t!("Not a date I understand yet"))] })), ..Default::default() }
    }

    // ------------------------------------------------------------- zones

    fn set_zones(&mut self, zones: Vec<Zone>, cx: &mut Context<Self>) {
        self.cal.zones = zones;
        (self.cal.stale, self.cal.drag) = (true, None);
        let here = Zone::here().id;
        let ids: Vec<&str> = self.cal.zones.iter().map(|z| if z.id == here { "" } else { z.id.as_str() }).collect();
        if let Err(e) = self.store.set_setting(ZONES, &ids) { log::warn!("time zones not saved: {e}") }
        cx.notify();
    }
    fn add_zone(&mut self, z: Zone, cx: &mut Context<Self>) {
        let mut all = self.cal.zones.clone();
        if all.iter().any(|x| x.id == z.id && x.name == z.name) { return self.say(t!("{} is already there||a time zone", z.name), None, false, cx) }
        if all.len() == MOST { all.pop(); }
        all.push(z);
        self.set_zones(all, cx)
    }
    /// The days go by this clock from now on.
    pub(super) fn swap_zone(&mut self, i: usize, cx: &mut Context<Self>) { let mut all = self.cal.zones.clone(); if i > 0 && i < all.len() { let z = all.remove(i); all.insert(0, z); self.set_zones(all, cx) } }
    fn zones_step(&self) -> Step {
        let now = now_ms();
        let mut entries = vec![];
        for (i, z) in self.cal.zones.iter().enumerate().skip(1) { entries.push(Entry::new(t!("Beside the hours"), t!("Swap with {}||a time zone", z.name), move |this, _, cx| this.swap_zone(i, cx)).hint(z.clock(now).format("%H:%M").to_string())) }
        if self.cal.zones.len() > 1 { for (i, z) in self.cal.zones.iter().enumerate() { entries.push(Entry::new(t!("Beside the hours"), t!("Remove {}||a time zone", z.name), move |this, _, cx| { let mut all = this.cal.zones.clone(); if all.len() > 1 && i < all.len() { all.remove(i); this.set_zones(all, cx) } })) } }
        let add = move |z: Zone| { let hint = format!("{} · {}", z.clock(now).format("%H:%M"), zones::difference(z.offset(now), zones::here(now))); Entry::new(t!("Add"), z.name.clone(), move |this, _, cx| this.add_zone(z.clone(), cx)).hint(hint) };
        let here = Zone::here();
        if !self.cal.zones.iter().any(|z| z.id == here.id) { entries.push(add(here)) }
        for id in ["Europe/London", "Europe/Madrid", "America/New_York", "America/Los_Angeles", "Asia/Kolkata", "Asia/Singapore", "Asia/Tokyo", "Australia/Sydney"] { if let Some(z) = Zone::by_id(id).filter(|z| !self.cal.zones.iter().any(|x| x.id == z.id)) { entries.push(add(z)) } }
        Step { title: t!("Time zones").into(), placeholder: t!("City or country").into(), entries, only_typed: true,
            typed: Some(Rc::new(move |text| { let f = zones::find(&zones::plain(text)).zones; let f: Vec<Entry> = f.into_iter().filter(|z| !z.id.is_empty()).map(add).collect(); if f.is_empty() { vec![Entry::text(t!("No place I know. Try the largest city nearby."))] } else { f } })), ..Default::default() }
    }
}
