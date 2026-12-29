//! A flight in the panel at the right: adding one, the question when to be at the airport, and the card of one in the calendar.
//! Above a mail it offers the flights in it. What anything means is worked out in `ugot_core::calendar::flights`.

use super::*;
use super::{form::{Earlier, Field, Later}, side::Panel};
use crate::theme::px;
use crate::views::{settings::Tab, tick::Tick};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{days::EPOCH, edit, flights::{airports::{self, shown, Airport}, pass, mail::Hint, typed as written, Ask, Choices, Connection, Flight, Luggage, Offer, OfferState, Part, Plan, Reason, Seen, Sketch, Stop, Trip, Wish}, EventUndo};

const MIN: i64 = 60_000;
/// A day of a flight, as the days here are counted.
fn day_here(d: i64) -> i32 { d.clamp(-700_000, 2_000_000) as i32 + EPOCH }

pub(super) struct Flying { what: What, /// Unfolded: why just then, and what is rarely changed.
    why: bool, more: bool }
enum What { Form(Box<Form>), Card(Box<Card>) }
/// One in the calendar, as it was read in this state of the calendar.
struct Card { trip: Trip, of: u64, /// The flights before and after it.
    next: Vec<(String, Connection)>, asking: bool, trouble: Option<String> }
/// One being added or changed. Its times are those of the event in the panel.
struct Form {
    trip: Option<i64>, mail: Option<i64>,
    /// What is known about it and has no field here.
    base: Sketch, hint: Option<Hint>,
    number: Entity<InputState>, code: Entity<InputState>, seat: Entity<InputState>,
    places: [Entity<InputState>; 2], picked: [Option<&'static Airport>; 2],
    /// Below which of the two the airports are listed, and the line the keys are on.
    open: Option<(usize, usize)>,
    choices: Choices, /// By the user, and not only as usual.
    touched: bool,
    now: Option<(Flight, Result<Plan, String>)>,
    /// In the user's mail and not in the calendar.
    offers: Vec<Offer>,
    /// The service that is on, what it found, and what there is to say about that.
    service: Option<&'static str>, several: Vec<Seen>, said: Option<(String, bool)>, work: Option<Task<()>>,
    _subs: Vec<Subscription>,
}
/// The flights in the mail that is open.
pub(super) struct Flown { of: (i64, i64, u64), offers: Vec<(Offer, Option<(Flight, Choices, Plan)>)>, /// Boarding passes that hang on it, by message. None is read before the click.
    passes: Vec<(i64, ugot_core::Attachment)>, /// The user took over what it says about luggage.
    hint: bool, /// How wide it was drawn last.
    wide: Rc<Cell<Pixels>> }

/// After a colon the languages of Europe go on in small letters, but German has nouns.
fn said_after(s: &str) -> String { let mut c = s.chars(); match c.next() { Some(f) if ugot_core::lang::now().code != "de" => f.to_lowercase().chain(c).collect(), _ => s.into() } }
/// A flight that was typed where a new event is made from elsewhere.
pub(super) fn typed_entry(text: &str) -> Option<Entry> {
    let s = written::read(text, now_ms())?;
    let hint = s.flight().map(|f| t!("{}, by the clocks there", both_times(&f))).unwrap_or_default();
    Some(Entry::new(t!("Add a flight"), titled(&s), move |this, window, cx| this.open_flight(s.clone(), None, None, window, cx)).hint(hint))
}
fn zone_of(a: Option<&Airport>) -> Option<Zone> { a.and_then(|a| Zone::named(a.zone, a.city)) }
fn there(ms: i64, at: &Stop) -> chrono::NaiveDateTime { zone_of(at.airport()).unwrap_or_else(Zone::here).clock(ms) }
fn hour(ms: i64, at: &Stop) -> String { format::hour(there(ms, at)) }
fn day_of(ms: i64, at: &Stop) -> String { format::write_there(there(ms, at), format::WEEKDAY_AND_DAY) }
fn label(a: &Airport) -> String { format!("{} {}", a.code, a.called()) }
fn minutes(m: i32) -> String { edit::length(i64::from(m) * MIN) }
/// "Frankfurt am Main → São Paulo", as far as it is known.
fn way(s: &Sketch) -> String { [&s.from, &s.to].into_iter().filter(|x| !x.code.is_empty()).map(Stop::city).collect::<Vec<_>>().join(" → ") }
fn titled(s: &Sketch) -> String { [shown(&s.number), way(s)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ") }
/// Both ends by the clocks there.
fn both_times(f: &Flight) -> String {
    let (a, b) = (day_of(f.departs, &f.from), day_of(f.arrives, &f.to));
    if a == b { format!("{a}, {} – {}", hour(f.departs, &f.from), hour(f.arrives, &f.to)) } else { format!("{a}, {} – {b}, {}", hour(f.departs, &f.from), hour(f.arrives, &f.to)) }
}

impl Form {
    fn number(&self, cx: &App) -> Option<String> { airports::number(self.number.read(cx).value().trim(), "") }
    fn flight(&self, d: &EventDraft, cx: &App) -> Option<Flight> {
        let [Some(a), Some(b)] = self.picked else { return None };
        let stop = |was: &Stop, a: &Airport| if was.code == a.code { was.clone() } else { Stop::new(a.code) };
        let text = |f: &Entity<InputState>| f.read(cx).value().trim().to_string();
        (d.end != d.start).then_some(())?;
        Some(Flight { number: self.number(cx)?, from: stop(&self.base.from, a), to: stop(&self.base.to, b), departs: d.start, arrives: d.end, boards: self.base.boards, code: text(&self.code).to_uppercase(), travellers: self.base.travellers.clone(), seat: text(&self.seat), desk: String::new(), belt: String::new() })
    }
    fn missing(&self, d: &EventDraft, cx: &App) -> Vec<&'static str> {
        [(self.number(cx).is_none(), t!("flight number")), (self.picked[0].is_none(), t!("where from")), (self.picked[1].is_none(), t!("where to")), (d.end == d.start, t!("when it lands"))].into_iter().filter(|x| x.0).map(|x| x.1).collect()
    }
    fn blank(&self, cx: &App) -> bool { [&self.number, &self.places[0], &self.places[1]].iter().all(|f| f.read(cx).value().trim().is_empty()) }
    fn found(&self, i: usize, cx: &App) -> Vec<&'static Airport> { let text = self.places[i].read(cx).value(); if text.trim().is_empty() { vec![] } else { airports::search(&text, 6) } }
}
/// The clocks of both ends. What they show stays, and a landing that nobody has said yet stays unsaid.
fn set_zones(d: &mut EventDraft, (a, b): (&Zone, &Zone), (na, nb): (&Zone, &Zone)) {
    let ((day, m), (last, n), unsaid) = (edit::from(d, a), edit::to(d, b), d.end == d.start);
    (d.zone, d.end_zone) = (na.id.clone(), if na.id == nb.id { String::new() } else { nb.id.clone() });
    d.start = moment(na, day, m);
    d.end = if unsaid { d.start } else { moment(nb, last, n) };
    // Over midnight, or over the date line.
    if d.end < d.start { d.end = moment(nb, last + 1, n) }
}

impl Ugot {
    fn form(&mut self) -> Option<&mut Form> { match self.cal.panel.as_mut()?.flying.as_mut()?.what { What::Form(ref mut f) => Some(f), What::Card(_) => None } }
    fn trip_card(&mut self) -> Option<&mut Card> { match self.cal.panel.as_mut()?.flying.as_mut()?.what { What::Card(ref mut c) => Some(c), What::Form(_) => None } }

    // ------------------------------------------------------------ adding

    pub(super) fn new_flight(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.open_flight(Sketch::default(), None, None, window, cx) }
    /// What is typed as an event may be a flight. True when it was.
    pub(super) fn flight_written(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.cal.writing.as_ref().filter(|w| w.title.is_none() && w.at == 0).and_then(|w| written::read(&w.input.read(cx).value(), now_ms())) else { return false };
        self.open_flight(s, None, None, window, cx);
        true
    }
    /// How that stands below the line that is typed, and on the days.
    pub(super) fn flight_line(&self, text: &str) -> Option<typed::Typed> {
        let s = written::read(text, now_ms())?;
        let z = zone_of(s.from.airport()).unwrap_or_else(Zone::here);
        let start = moment(&z, s.day.map_or_else(|| self.cal.today() + 1, day_here), s.leaves.unwrap_or(720));
        let whole = s.flight().ok();
        let ask = whole.as_ref().map_or_else(|| t!("A flight. Return opens it").into(), |f| t!("A flight: {}, by the clocks there. Return opens it", both_times(f)));
        let (start, end) = whole.map_or((start, start + 60 * MIN), |f| (f.departs, f.arrives));
        Some(typed::Typed { title: titled(&s), start, end, all_day: false, zone: None, ask: Some(ask), repeats: String::new(), offered: false, sized: true })
    }
    fn open_flight(&mut self, s: Sketch, mail: Option<i64>, hint: Option<Hint>, window: &mut Window, cx: &mut Context<Self>) {
        if self.place != Place::Calendar { self.go_calendar(window, cx) }
        if self.cal.writing.is_none() && self.save_panel(window, cx) { return }
        let calendar = self.home_calendar();
        let a = zone_of(s.from.airport()).unwrap_or_else(|| self.cal.zone().clone());
        let first = self.cal.heading();
        let day = s.day.map_or_else(|| (self.cal.today() + 1).max(if self.cal.is_month() { self.cal.month() } else { first }), day_here);
        let at = moment(&a, day, s.leaves.unwrap_or(720));
        let d = self.fresh(calendar, at, at, false, &a);
        self.open_new(d, window, cx);
        let f = self.form_for(&s, None, mail, hint, window, cx);
        let blank = s.number.is_empty();
        if let Some(p) = &mut self.cal.panel { p.flying = Some(Flying { what: What::Form(Box::new(f)), why: false, more: false }) }
        self.lay_sketch(&s, window, cx);
        if let Some(f) = self.form() {
            let first = if blank { f.number.clone() } else if f.picked[0].is_none() { f.places[0].clone() } else if f.picked[1].is_none() { f.places[1].clone() } else { return self.focus.focus(window, cx) };
            first.update(cx, |s, cx| s.focus(window, cx))
        }
    }
    /// The times of a sketch, by the clocks of its airports.
    fn lay_sketch(&mut self, s: &Sketch, window: &mut Window, cx: &mut Context<Self>) {
        let whole = s.flight().ok();
        let s = s.clone();
        self.retime(move |d, a, b| {
            let na = zone_of(s.from.airport()).unwrap_or_else(|| a.clone());
            let nb = zone_of(s.to.airport()).unwrap_or_else(|| if s.from.airport().is_some() { na.clone() } else { b.clone() });
            set_zones(d, (a, b), (&na, &nb));
            if let Some(f) = whole { (d.start, d.end) = (f.departs, f.arrives) } else if let Some(m) = s.lands { edit::end_time(d, &nb, m) }
        }, window, cx)
    }
    fn form_for(&mut self, s: &Sketch, trip: Option<i64>, mail: Option<i64>, hint: Option<Hint>, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let field = |text: String, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text));
        let picked = [s.from.airport(), s.to.airport()];
        let number = field(shown(&s.number), "LH 506", window, cx);
        let places = [(0, t!("City or airport it leaves from")), (1, t!("City or airport it lands at"))].map(|(i, hint)| field(picked[i].map(label).unwrap_or_default(), hint, window, cx));
        let (code, seat) = (field(s.code.clone(), t!("Reservation code"), window, cx), field(s.seat.clone(), t!("Seat"), window, cx));
        let mut subs = vec![cx.subscribe_in(&number, window, |this, f, e: &InputEvent, window, cx| match e {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                // The whole flight in one line, as it stands in many a mail.
                let read = written::read(&format!("flight {}", f.read(cx).value()), now_ms()).filter(|s| s.from.airport().is_some() || s.day.is_some());
                if let Some(s) = read { this.fill_flight(s, window, cx) } else if this.form().is_some_and(|f| f.service.is_some()) { this.look_up(window, cx) }
                else if let Some(f) = this.form() { f.places[0].clone().update(cx, |s, cx| s.focus(window, cx)) }
            }
            _ => {}
        })];
        for (i, f) in places.iter().enumerate() { subs.push(cx.subscribe_in(f, window, move |this, f, e: &InputEvent, window, cx| this.place_event(i, f, e, window, cx))) }
        for f in [&code, &seat] { subs.push(cx.subscribe_in(f, window, |this, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = e { this.keep_flight(window, cx); } else { cx.notify() })) }
        let service = self.engine().and_then(|e| e.flight_services().into_iter().find(|s| s.flights && s.on)).map(|s| s.name);
        let empty = s.number.is_empty() && trip.is_none();
        let offers = if empty { self.store.flight_offers(now_ms()).unwrap_or_default().into_iter().filter(|o| o.state == OfferState::New).take(3).collect() } else { vec![] };
        Form { trip, mail, base: s.clone(), hint, number, code, seat, places, picked, open: None, choices: self.store.usual_choices(), touched: false, now: None, offers, service, several: vec![], said: s.unsure.then(|| (t!("The mail gives these times in another time zone. Compare them with your booking.").into(), true)), work: None, _subs: subs }
    }
    /// More is known now than was typed. What the user chose stays.
    fn fill_flight(&mut self, s: Sketch, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.form() else { return };
        let (trip, mail, hint, choices, touched) = (old.trip, old.mail, old.hint.clone(), old.choices.clone(), old.touched);
        let text = |f: &Entity<InputState>, cx: &App| f.read(cx).value().trim().to_string();
        let (code, seat, base) = (old.code.clone(), old.seat.clone(), old.base.clone());
        let or = |new: String, old: String| if new.is_empty() { old } else { new };
        let s = Sketch { code: or(s.code.clone(), text(&code, cx)), seat: or(s.seat.clone(), text(&seat, cx)), travellers: if s.travellers.is_empty() { base.travellers } else { s.travellers.clone() }, ..s };
        let f = self.form_for(&s, trip, mail, hint, window, cx);
        if let Some(w) = self.cal.panel.as_mut().and_then(|p| p.flying.as_mut()) { w.what = What::Form(Box::new(Form { choices, touched, ..f })) }
        // The day that was chosen counts where none is named.
        let day = self.cal.panel.as_ref().map(|p| edit::from(&p.draft, &self.both_clocks(p).0).0);
        let s = Sketch { day: s.day.or(day.map(|d| i64::from(d - EPOCH))), ..s };
        if s.flight().is_err() { if let (Some(d), Some(m)) = (s.day, s.leaves) { self.retime(move |x, a, _| edit::start(x, a, day_here(d), m), window, cx) } }
        self.lay_sketch(&s, window, cx);
        self.focus.focus(window, cx)
    }
    /// One of those in the mail, or the first part of it.
    fn fill_offer(&mut self, o: &Offer, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.form() { (f.mail, f.hint) = (Some(o.message_id), o.luggage.clone()) }
        self.fill_flight(o.flight.clone(), window, cx)
    }

    // ------------------------------------------------------------ airports

    fn place_event(&mut self, i: usize, f: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let text = f.read(cx).value().to_string();
        let Some(w) = self.form() else { return };
        let written = w.picked[i].is_some_and(|a| label(a) == text);
        match e {
            InputEvent::Focus => f.update(cx, |s, cx| s.select_all(window, cx)),
            // Written by Ugot itself.
            InputEvent::Change if written => {}
            InputEvent::Change => { (w.picked[i], w.open) = (None, (!text.trim().is_empty()).then_some((i, 0))); cx.notify() }
            // Whoever goes on means the first line, as with every list here.
            InputEvent::Blur | InputEvent::PressEnter { .. } => {
                let at = w.open.take().filter(|o| o.0 == i).map(|o| o.1);
                if let Some(a) = at.and_then(|at| self.form()?.found(i, cx).get(at).copied()) { self.pick_airport(i, a, window, cx) }
                if let InputEvent::PressEnter { .. } = e {
                    let next = self.form().filter(|w| w.picked[i].is_some()).map(|w| if i == 0 { w.places[1].clone() } else { w.code.clone() });
                    if let Some(n) = next { n.update(cx, |s, cx| s.focus(window, cx)) }
                }
                cx.notify()
            }
        }
    }
    fn step_airport(&mut self, by: i32, cx: &mut Context<Self>) {
        let Some((i, at)) = self.form().and_then(|f| f.open) else { return };
        let n = self.form().map_or(0, |f| f.found(i, cx).len()) as i32;
        if n > 0 { if let Some(f) = self.form() { f.open = Some((i, (at as i32 + by).rem_euclid(n) as usize)) } }
        cx.notify()
    }
    fn pick_airport(&mut self, i: usize, a: &'static Airport, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form() else { return };
        (f.picked[i], f.open) = (Some(a), None);
        let (field, picked) = (f.places[i].clone(), f.picked);
        field.update(cx, |s, cx| s.set_value(label(a), window, cx));
        self.retime(move |d, a, b| {
            let na = zone_of(picked[0]).unwrap_or_else(|| a.clone());
            let nb = zone_of(picked[1]).unwrap_or_else(|| na.clone());
            set_zones(d, (a, b), (&na, &nb))
        }, window, cx)
    }

    // ------------------------------------------------------------ a service

    /// Only here is anybody asked, and the line below the button says who and what.
    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(e), Some(p)) = (self.engine(), &self.cal.panel) else { return };
        let day = i64::from(edit::from(&p.draft, &self.both_clocks(p).0).0 - EPOCH);
        let Some(f) = self.form() else { return };
        let Some(number) = f.number(cx) else { f.said = Some((t!("A flight number is two letters or digits of the airline and up to four digits, such as LH 506").into(), true)); return cx.notify() };
        (f.said, f.several) = (None, vec![]);
        f.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = e.look_up_flight(&number, day).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(f) = this.form() else { return };
                f.work = None;
                match r {
                    Ok(all) if all.is_empty() => f.said = Some((t!("Nothing found. Far ahead that is normal. Fill it in yourself.").into(), false)),
                    Ok(all) if all.len() == 1 => this.fill_flight(all[0].flight.sketch(), window, cx),
                    Ok(all) => f.several = all,
                    Err(e) => f.said = Some((e.to_string(), true)),
                }
                cx.notify()
            });
        }));
        cx.notify()
    }
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.engine() else { return };
        let Some(c) = self.trip_card() else { return };
        let (id, code) = (c.trip.id, c.trip.flight.from.code.clone());
        (c.asking, c.trouble) = (true, None);
        cx.spawn(async move |this, cx| {
            let r = e.refresh_flight(id).await;
            let busy = e.airport_busy(&code).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.trip_card().filter(|c| c.trip.id == id) { (c.asking, c.trouble, c.of) = (false, r.err().or(busy.err()).map(|e| e.to_string()), u64::MAX) }
                cx.notify()
            });
        }).detach();
        cx.notify()
    }

    // ------------------------------------------------------------ keeping

    /// What belongs to the event that the panel is about.
    pub(super) fn flying_of(&self, o: &Occurrence) -> Option<Flying> {
        if o.event_id == 0 { return None }
        let card = self.card_of(self.store.trip_of(o.event_id).ok()??);
        // Going from one part to the next leaves open what was.
        let was = self.cal.panel.as_ref().and_then(|p| p.flying.as_ref()).filter(|f| matches!(&f.what, What::Card(c) if c.trip.id == card.trip.id)).map(|f| (f.why, f.more));
        let (why, more) = was.unwrap_or_default();
        Some(Flying { what: What::Card(Box::new(card)), why, more })
    }
    fn card_of(&self, trip: Trip) -> Card {
        let f = &trip.flight;
        let next = self.store.connections(f.departs - 2 * MS, f.arrives + 2 * MS).unwrap_or_default().into_iter().filter_map(|(a, b, c)| match trip.id { id if id == a => Some((f.to.city().to_string(), c)), id if id == b => Some((f.from.city().to_string(), c)), _ => None }).collect();
        Card { next, of: self.cal.changes, asking: false, trouble: None, trip }
    }
    /// Before each drawing: what is typed is worked out, and the card is read again when the calendar has changed.
    pub(super) fn fit_flight(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        match p.flying.as_ref().map(|f| &f.what) {
            Some(What::Card(c)) if c.of != self.cal.changes => {
                let (id, asking, trouble) = (c.trip.id, c.asking, c.trouble.clone());
                let new = self.store.trip(id).ok().flatten().map(|t| Card { asking, trouble, ..self.card_of(t) });
                if let Some(p) = &mut self.cal.panel { match new { Some(n) => if let Some(c) = &mut p.flying { c.what = What::Card(Box::new(n)) }, None => p.flying = None } }
            }
            Some(What::Form(f)) => {
                let flight = f.flight(&p.draft, cx);
                if f.now.as_ref().map(|n| &n.0) == flight.as_ref() { return }
                let choices = match &flight { Some(x) if !f.touched => self.store.flight_choices(x, &[]).unwrap_or_else(|_| f.choices.clone()), _ => f.choices.clone() };
                let now = flight.map(|x| { let r = self.store.flight_plan(&x, &choices).map_err(|e| e.to_string()); (x, r) });
                let title = titled(&Sketch { number: f.number(cx).unwrap_or_default(), from: Stop::new(f.picked[0].map_or("", |a| a.code)), to: Stop::new(f.picked[1].map_or("", |a| a.code)), ..Sketch::default() });
                if let Some(f) = self.form() { (f.now, f.choices) = (now, choices) }
                if let Some(p) = self.cal.panel.as_mut().filter(|p| p.new) { p.draft.title = title }
            }
            _ => {}
        }
    }
    /// One click on a reason or a choice. A flight in the calendar follows at once.
    fn choose_flight(&mut self, f: impl FnOnce(&mut Choices), window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.form() { w.touched = true; f(&mut w.choices); w.now = None; return cx.notify() }
        let Some(c) = self.trip_card() else { return };
        let (id, flight, mut choices) = (c.trip.id, c.trip.flight.clone(), c.trip.choices.clone());
        f(&mut choices);
        if choices == c.trip.choices { return }
        self.settle_event(Change::Flight(id, Wish::Change(Box::new(flight), Box::new(choices))), window, cx)
    }
    /// After a flight was changed, taken from a mail or deleted. Gives what to say, where the form was open.
    pub(super) fn flight_kept(&mut self, id: i64, w: &Wish, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        if self.place != Place::Calendar { self.cal.changes += 1; return None }
        if *w == Wish::Remove { (self.cal.chosen, self.cal.panel) = (None, None); self.cal.changes += 1; return None }
        if !self.has_flight_form() { self.trip_moved(id, cx); return None }
        self.cal.panel = None;
        self.cal.changes += 1;
        self.focus.focus(window, cx);
        self.go_part(id, |all| all.iter().find(|e| e.0 == Part::Fly).map(|e| e.1), cx);
        let Wish::Change(f, c) = w else { return None };
        Some(added(f, c, &self.store.flight_plan(f, c).ok()?, true))
    }
    /// The event that is chosen has other times now, or is no longer there.
    fn trip_moved(&mut self, id: i64, cx: &mut Context<Self>) {
        let was = self.cal.chosen.map(|c| c.0);
        self.cal.changes += 1;
        self.go_part(id, |all| all.iter().find(|e| Some(e.1) == was).or(all.iter().find(|e| e.0 == Part::Fly)).map(|e| e.1), cx)
    }
    /// Chooses an event of a trip.
    fn go_part(&mut self, id: i64, which: impl FnOnce(&[(Part, i64)]) -> Option<i64>, cx: &mut Context<Self>) {
        let Some(t) = self.store.trip(id).ok().flatten() else { self.cal.chosen = None; return cx.notify() };
        let Some(event) = which(&t.events) else { return };
        self.cal.stale = true;
        let store = self.store.clone();
        // Far from the days that were read it is read with the days it is on.
        let f = &t.flight;
        let all = store.occurrences(f.departs - 3 * MS, f.arrives + 3 * MS);
        let Some(o) = self.check(all, cx).and_then(|all| all.into_iter().find(|o| o.event_id == event)) else { return };
        self.cal.chosen = Some((event, o.event.start));
        self.cal.show_event(&o.event, cx);
        let r = self.cal.load(&store);
        self.check(r, cx);
        cx.notify()
    }
    pub(super) fn has_flight_form(&self) -> bool { self.cal.panel.as_ref().and_then(|p| p.flying.as_ref()).is_some_and(|f| matches!(f.what, What::Form(_))) }
    /// True when it stays, or there was something to keep.
    pub(super) fn keep_flight(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.fit_flight(cx);
        let Some(p) = &self.cal.panel else { return false };
        let (draft, new) = (p.draft.clone(), p.new);
        let Some(f) = self.form() else { return false };
        if new && f.blank(cx) { self.cal.panel = None; self.focus.focus(window, cx); cx.notify(); return true }
        let (missing, now, choices, trip, mail) = (f.missing(&draft, cx), f.now.clone(), f.choices.clone(), f.trip, f.mail);
        if self.unread() { self.say(t!("Not a time I understand yet"), None, true, cx); return true }
        let (flight, plan) = match now { Some((f, Ok(p))) => (f, p), Some((_, Err(e))) => { self.say(e, None, true, cx); return true } None => { self.say(t!("Still missing: {}", missing.join(", ")), None, true, cx); return true } };
        if let Some(id) = trip { self.settle_event(Change::Flight(id, Wish::Change(Box::new(flight), Box::new(choices))), window, cx); return true }
        let r = self.store.add_flight(draft.calendar_id, &flight, &choices, mail);
        let Some((id, u)) = self.check(r, cx) else { return true };
        self.cal.panel = None;
        self.cal.changes += 1;
        self.focus.focus(window, cx);
        self.go_part(id, |all| all.iter().find(|e| e.0 == Part::Fly).map(|e| e.1), cx);
        self.say(added(&flight, &choices, &plan, false), Some(Undoable::Event(u.into())), false, cx);
        true
    }
    /// Escape from changing a flight goes back to its card.
    pub(super) fn leave_flight(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.form().is_none_or(|f| f.trip.is_none()) { return false }
        self.cal.panel = None;
        self.focus.focus(window, cx);
        cx.notify();
        true
    }
    fn edit_flight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.trip_card() else { return };
        let (id, s, choices) = (c.trip.id, c.trip.flight.sketch(), c.trip.choices.clone());
        self.edit_trip(id, s, choices, window, cx)
    }
    fn edit_trip(&mut self, id: i64, s: Sketch, choices: Choices, window: &mut Window, cx: &mut Context<Self>) {
        self.go_part(id, |all| all.iter().find(|e| e.0 == Part::Fly).map(|e| e.1), cx);
        self.fit_panel(window, cx);
        let f = self.form_for(&s, Some(id), None, None, window, cx);
        let Some(p) = &mut self.cal.panel else { return };
        p.flying = Some(Flying { what: What::Form(Box::new(Form { choices, touched: true, ..f })), why: false, more: false });
        self.lay_sketch(&s, window, cx);
        if let Some(f) = self.form() { f.number.clone().update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx) }) }
    }
    /// Only the user's click leads here, and what the pass says goes into the fields and nowhere else.
    fn read_pass(&mut self, message: i64, a: ugot_core::Attachment, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_in_spam(cx) { return }
        let Some(engine) = self.engine() else { return self.say(t!("The demo mailbox has no files to open"), None, true, cx) };
        let of = self.open.as_ref().map(|t| t.summary.id);
        cx.spawn_in(window, async move |this, cx| {
            let file = engine.attachment(message, a.part.clone()).await;
            let read = match file { Ok(f) => Ok(cx.background_executor().spawn(async move { pass::read(&f, now_ms()) }).await), Err(e) => Err(e.to_string()) };
            let _ = this.update_in(cx, |this, window, cx| {
                // Another conversation was opened meanwhile.
                if this.open.as_ref().map(|t| t.summary.id) != of { return }
                match read {
                    Err(e) => this.say(t!("{} could not be fetched: {e}", a.filename), None, true, cx),
                    Ok(None) => this.say(t!("This is not a boarding pass that Ugot can read"), None, true, cx),
                    Ok(Some(s)) => this.open_pass(s, message, window, cx),
                }
            });
        }).detach()
    }
    fn open_pass(&mut self, s: Sketch, message: i64, window: &mut Window, cx: &mut Context<Self>) {
        let around = s.day.map_or((now_ms() - 2 * MS, now_ms() + 30 * MS), |d| ((d - 1) * MS, (d + 2) * MS));
        let known = self.store.trips(around.0, around.1).unwrap_or_default().into_iter().find(|t| t.flight.number == s.number && (s.from.code.is_empty() || t.flight.from.code == s.from.code) && s.day.is_none_or(|d| t.flight.leaves_at().0 == d));
        let facts: Vec<String> = [(t!("Terminal"), &s.from.terminal), (t!("Gate"), &s.from.gate), (t!("Seat"), &s.seat)].into_iter().filter(|x| !x.1.is_empty()).map(|(n, v)| format!("{n} {v}")).collect();
        match known {
            Some(t) => {
                self.go_calendar(window, cx);
                self.edit_trip(t.id, pass::onto(&s, &t.flight), t.choices, window, cx)
            }
            None => self.open_flight(s, Some(message), None, window, cx),
        }
        if let Some(f) = self.form() { f.said = Some((if facts.is_empty() { t!("Read from your boarding pass").into() } else { t!("Read from your boarding pass: {}", facts.join(", ")) }, false)) }
        cx.notify()
    }
    /// The flight goes with all that belongs to it, after one question. Another part goes alone, as any event.
    /// Of a series that the user made of it, each time is deleted as of any other.
    pub(super) fn remove_trip(&mut self, o: &Occurrence, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !o.event.repeats.is_empty() { return false }
        let Some(t) = self.store.trip_of(o.event_id).ok().flatten().filter(|t| t.events.contains(&(Part::Fly, o.event_id))) else { return false };
        self.settle_event(Change::Flight(t.id, Wish::Remove), window, cx);
        true
    }
    fn take_flight_news(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.trip_card().map(|c| c.trip.id) else { return };
        self.settle_event(Change::Flight(id, Wish::News), window, cx)
    }

    // ------------------------------------------------------------ choices

    /// So many minutes, chosen from a few or typed.
    fn minutes_step(title: &'static str, placeholder: &'static str, note: &'static str, some: &[i32], none: &'static str, set: fn(&mut Choices, Option<i32>)) -> Step {
        let line = move |m: i32| Entry::new("", minutes(m), move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| this.choose_flight(|c| set(c, Some(m)), window, cx));
        let mut entries: Vec<Entry> = some.iter().map(|m| line(*m)).collect();
        entries.push(Entry::new("", none, move |this, window, cx| this.choose_flight(|c| set(c, None), window, cx)));
        Step { title: title.into(), placeholder: placeholder.into(), note: note.into(), entries, typed: Some(Rc::new(move |text| match read_minutes(text) { Some(m) => vec![line(m)], None => vec![Entry::text(t!("Not a length I understand yet"))] })), ..Default::default() }
    }
    fn travel_step() -> Step { Self::minutes_step(t!("Travel to the airport"), t!("45 min, 1 h 20…"), t!("From your door. Then the calendar says when to leave."), &[20, 30, 45, 60, 90], t!("Not set: no event for the travel there"), |c, m| c.travel = m) }
    fn closes_step() -> Step { Self::minutes_step(t!("When check-in and luggage close"), t!("60 min before the departure…"), t!("Your airline has it on its pages and often in the mail with your booking."), &[30, 40, 45, 60, 75], t!("Not set: count with 60 minutes"), |c, m| c.closes = m) }
    fn there_step(f: &Flight, p: &Plan) -> Step {
        let (from, departs) = (f.from.clone(), f.departs);
        let line = move |m: i32| { let from = from.clone(); Entry::new("", hour(departs - i64::from(m) * MIN, &from), move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| this.choose_flight(|c| c.there = Some(m), window, cx)).hint(t!("{} before departure", minutes(m))) };
        let mut entries = vec![Entry::new("", t!("Recommended: {}", hour(p.recommended, &f.from)), |this, window, cx| this.choose_flight(|c| c.there = None, window, cx))];
        entries.extend([60, 90, 120, 150, 180, 240].map(&line));
        let (z, at) = (zone_of(f.from.airport()).unwrap_or_else(Zone::here), f.departs);
        Step { title: t!("At the airport").into(), placeholder: t!("18:45, or 2 h before…").into(), entries, typed: Some(Rc::new(move |text| {
            let clock = edit::time(text).filter(|_| text.contains([':', '.', 'h', 'm']) || text.trim().len() > 2).map(|m| { let day = spot(&z, at).0; let t = moment(&z, day, m); ((at - if t > at { moment(&z, day - 1, m) } else { t }) / MIN) as i32 });
            match read_minutes(text).filter(|_| !text.contains(':')).or(clock).filter(|m| (0..=1440).contains(m)) { Some(m) => vec![line(m)], None => vec![Entry::text(t!("Not a time I understand yet"))] }
        })), ..Default::default() }
    }

    // ------------------------------------------------------------ drawing

    /// So much of a single day the panel of a flight takes for itself.
    pub(super) fn flight_aside(&self, window: &Window) -> Pixels {
        let Some(p) = self.cal.panel.as_ref().filter(|p| p.flying.is_some() && self.cal.days == 1 && !self.cal.is_month() && self.cal.drag.as_ref().is_none_or(|d| !d.moved) && self.cal.writing.is_none()) else { return px(0.) };
        let at = self.panel_spot(if edit::wrong(&p.draft) { &p.o.event } else { &p.draft }, window);
        if at.beside && !at.left && self.cal.area.get().size.width - at.wide > px(200.) { at.wide + px(12.) } else { px(0.) }
    }
    pub(super) fn flight_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.cal.panel.as_ref()?;
        let w = p.flying.as_ref()?;
        let c = cx.theme().colors;
        let may = self.cal.writable(&p.o);
        let mut at = self.panel_spot(if edit::wrong(&p.draft) { &p.o.event } else { &p.draft }, window);
        // In a small window its fields need the room more than the event in the calendar does.
        if !at.beside && at.high < px(420.) { (at.top, at.high) = (px(48.), window.viewport_size().height - px(48.) - px(12.)) }
        let (title, name) = match &w.what { What::Form(f) if f.trip.is_none() => (t!("Add a flight").to_string(), t!("Add a flight").to_string()), What::Form(_) => (t!("Change the flight").into(), t!("Change the flight").into()), What::Card(k) => (shown(&k.trip.flight.number), t!("Flight {}", shown(&k.trip.flight.number))) };
        let card = matches!(w.what, What::Card(_));
        let airline = match &w.what { What::Card(k) => k.trip.flight.airline(), What::Form(_) => None };
        let top = h_flex().flex_none().px_3().pt_3().pb_1().gap_2().child(Icon::new(IconName::Plane).small().text_color(self.cal.tone_of(&p.draft).bar))
            .child(h_flex().flex_1().min_w_0().gap_2().items_baseline().child(div().flex_none().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title)).children(airline.map(|a| div().min_w_0().truncate().text_size(px(12.)).text_color(c.muted_foreground).child(a))))
            .when(card && may, |x| x.child(Button::new("flight-edit").ghost().xsmall().icon(IconName::Pencil).accessibility_label(t!("Change the flight")).tooltip(t!("Change the flight")).on_click(cx.listener(|this, _, window, cx| this.edit_flight(window, cx))))
                .child(Button::new("event-delete").ghost().xsmall().icon(IconName::Trash).accessibility_label(t!("Delete")).tooltip(crate::keys::tip(t!("Delete"), &crate::keys::id(Cmd::CalDelete))).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::CalDelete, window, cx)))))
            .child(Button::new("event-close").ghost().xsmall().icon(IconName::X).accessibility_label(t!("Close")).on_click(cx.listener(|this, _, window, cx| { (this.cal.panel, this.cal.chosen) = (None, None); this.focus.focus(window, cx); cx.notify() })));
        let body = v_flex().id(("flight-body", usize::from(card))).test_support().flex_initial().min_h_0().overflow_y_scroll().px_3().pb_3().gap(px(9.));
        let (body, foot) = match &w.what {
            What::Card(k) => (body.children(self.card_rows(k, w, p, may, cx)), None),
            What::Form(f) => {
                let missing = f.missing(&p.draft, cx);
                let ready = matches!(&f.now, Some((_, Ok(_))));
                let foot = h_flex().flex_none().flex_wrap().px_3().py_2().gap_2().border_t_1().border_color(c.border)
                    .child(Button::new("flight-save").primary().small().label(if f.trip.is_some() { t!("Save") } else { t!("Add to calendar") }).disabled(!ready).on_click(cx.listener(|this, _, window, cx| { this.keep_flight(window, cx); })))
                    .child(Button::new("event-discard").ghost().small().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| { this.cal.panel = None; this.focus.focus(window, cx); cx.notify() })))
                    .when(!missing.is_empty() && !f.blank(cx), |x| x.child(small(t!("Still missing: {}", missing.join(", ")), cx).id("flight-missing").role(Role::Status).aria_label(t!("Still missing: {}", missing.join(", "))).test_support()));
                (body.children(self.form_rows(f, w, p, cx)), Some(foot))
            }
        };
        Some(deferred(v_flex().id("event-panel").test_support().role(Role::Group).aria_label(name).key_context("NamingEvent").on_action(cx.listener(|this, _: &Forget, window, cx| this.leave_panel(window, cx))).occlude()
            .absolute().top(at.top).map(|x| if at.left { x.left(self.beside_hours() + px(8.)) } else { x.right(px(12.)) }).w(at.wide).max_h(at.high).rounded_lg().shadow_lg().border_1().border_color(c.border).bg(c.background).text_size(px(13.))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| { cx.stop_propagation(); this.fold(false, window, cx); }))
            .child(top).child(body).children(foot)).with_priority(1).into_any_element())
    }

    fn form_rows(&self, f: &Form, w: &Flying, p: &Panel, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.theme().colors;
        let line = |label: &'static str, x: AnyElement| h_flex().items_start().gap(px(6.)).child(div().flex_none().w(px(54.)).h(px(26.)).flex().items_center().text_color(c.muted_foreground).child(div().truncate().child(label))).child(div().flex_1().min_w_0().child(x));
        let mut out: Vec<AnyElement> = vec![];
        if f.blank(cx) && !f.offers.is_empty() {
            out.push(v_flex().gap_1().child(small(t!("Found in your mail"), cx)).children(f.offers.iter().enumerate().map(|(i, o)| {
                let (o1, id, name) = (o.clone(), o.message_id, titled(&o.flight));
                let when = o.flight.flight().map(|f| both_times(&f)).unwrap_or_default();
                h_flex().gap_1().child(v_flex().id(("flight-offer", i)).role(Role::Button).aria_label(format!("{name}, {when}")).test_support().flex_1().min_w_0().px_2().py_1().rounded_md().border_1().border_color(c.border).cursor_pointer().tab_index(0).focus_visible(|s| s.border_color(c.ring)).hover(|s| s.bg(c.muted))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name.clone())).child(small(when, cx)).on_click(cx.listener(move |this, _, window, cx| this.fill_offer(&o1, window, cx))))
                    .child(Button::new(("flight-offer-off", i)).ghost().xsmall().icon(IconName::X).accessibility_label(t!("Do not offer {name} again")).on_click(cx.listener(move |this, _, _, cx| { let r = this.store.decline_flights(id); this.check(r, cx); if let Some(f) = this.form() { f.offers.retain(|o| o.message_id != id) } cx.notify() })))
            })).into_any_element())
        }
        let number = f.number(cx);
        let airline = number.as_deref().and_then(|n| n.get(..2)).and_then(airports::airline);
        let number_row = h_flex().gap_2().child(div().w(px(110.)).child(Input::new(&f.number).small().h(px(26.)).text_size(px(13.)).aria_label(t!("Flight number")))).children(airline.map(|a| small(a, cx).truncate()));
        // Who is asked, and what they are told, stands there before the click.
        let day = format::write_there(date(edit::from(&p.draft, &self.both_clocks(p).0).0).and_time(Default::default()), format::DAY);
        let ask = match f.service {
            Some(s) => v_flex().gap_1().child(h_flex().child(Button::new("flight-look").outline().xsmall().label(if f.work.is_some() { t!("Looking…") } else { t!("Look it up") }).disabled(f.work.is_some() || number.is_none()).on_click(cx.listener(|this, _, window, cx| this.look_up(window, cx)))))
                .child(small(match &number { Some(n) => t!("{s} is told {} and {day}, nothing else.", shown(n)), None => t!("With a flight number, {s} can fill in the rest.") }, cx)),
            None => v_flex().child(quiet("flight-auto", t!("Fill this in automatically…"), cx, |this, window, cx| this.open_settings(Tab::Flights, window, cx))),
        };
        let several = f.several.iter().enumerate().map(|(i, s)| { let x = s.flight.sketch(); Button::new(("flight-leg", i)).outline().xsmall().label(format!("{}, {}", way(&x), hour(s.flight.departs, &s.flight.from))).on_click(cx.listener(move |this, _, window, cx| this.fill_flight(x.clone(), window, cx))) }).collect::<Vec<_>>();
        out.push(line(t!("Flight"), v_flex().gap(px(5.)).child(number_row).child(ask).when(!several.is_empty(), |x| x.child(small(t!("It has several parts. Which one is yours?"), cx)).children(several)).children(f.said.clone().map(|(t, bad)| div().id("flight-said").role(Role::Status).aria_label(t.clone()).test_support().text_size(px(12.)).text_color(if bad { c.foreground } else { c.muted_foreground }).child(t))).into_any_element()).into_any_element());
        for (i, name, said) in [(0, t!("From||an airport"), t!("Leaves from")), (1, t!("To||an airport"), t!("Lands at"))] { out.push(line(name, self.place_field(f, i, said, cx).into_any_element()).into_any_element()) }
        let (a, b) = self.both_clocks(p);
        let clock = |z: &Zone, a: Option<&Airport>| small(match a { Some(a) => t!("by the clock in {}", a.city), None => t!("by the clock in {}", z.name) }, cx).px(px(4.));
        let ((from, _), (to, _)) = (edit::from(&p.draft, &a), edit::to(&p.draft, &b));
        let whens = [(false, t!("Departs"), Field::Start, "start-day", t!("Day it departs"), from, clock(&a, f.picked[0])), (true, t!("Lands"), Field::End, "end-day", t!("Day it lands"), to, clock(&b, f.picked[1]))];
        for (end, name, field, id, said, day, clock) in whens {
            let times = h_flex().flex_wrap().gap(px(5.)).child(self.day_button(p, field, id, said, day, cx)).child(self.time_field(p, end, cx));
            out.push(line(name, v_flex().gap(px(2.)).child(times).child(clock).when(end && p.draft.end > p.draft.start, |d| { let long = edit::length(p.draft.end - p.draft.start); d.child(small(t!("{} in all", long), cx).id("flight-length").role(Role::Label).aria_label(long).test_support().px(px(4.))) }).into_any_element()).into_any_element())
        }
        out.push(line(t!("Booking"), h_flex().gap(px(5.)).child(div().flex_1().min_w_0().child(Input::new(&f.code).small().h(px(26.)).text_size(px(13.)).aria_label(t!("Reservation code")))).child(div().w(px(66.)).child(Input::new(&f.seat).small().h(px(26.)).text_size(px(13.)).aria_label(t!("Seat")))).into_any_element()).into_any_element());
        match &f.now {
            Some((flight, Ok(plan))) => {
                if let Some(h) = f.hint.as_ref().filter(|h| f.choices.luggage != h.luggage) { out.push(self.hint_row(h, cx)) }
                out.extend(self.airport_rows(flight, &f.choices, plan, None, w, true, cx))
            }
            Some((_, Err(e))) => out.push(div().id("flight-wrong").role(Role::Alert).aria_label(e.clone()).test_support().text_size(px(12.)).text_color(c.danger).child(e.clone()).into_any_element()),
            None => {}
        }
        out
    }
    /// A city, a name or a code, with the airports that fit below it.
    fn place_field(&self, f: &Form, i: usize, name: &'static str, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let card = f.open.filter(|o| o.0 == i).map(|(_, at)| {
            let found = f.found(i, cx);
            let none = found.is_empty();
            let lines: Vec<_> = found.into_iter().enumerate().map(|(n, a)| h_flex().id(("airport", n)).role(Role::ListBoxOption).aria_label(label(a)).aria_selected(n == at).test_support().min_h(px(26.)).px_2().gap_2().rounded(px(4.)).cursor_pointer().map(|d| if n == at { d.bg(c.accent) } else { d.hover(|s| s.bg(c.muted)) })
                .child(div().flex_none().w(px(32.)).font_weight(FontWeight::SEMIBOLD).child(a.code)).child(div().flex_1().min_w_0().truncate().child(a.called()))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { cx.stop_propagation(); window.prevent_default(); this.pick_airport(i, a, window, cx) }))).collect();
            self.over(v_flex().id("airport-list").w(px(250.)).p_1().children(lines).when(none, |d| d.child(small(t!("No airport I know. Try its three letters, or the city in English."), cx).p_1())), cx)
        });
        div().relative().key_context("PickTime").on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step_airport(-1, cx))).on_action(cx.listener(|this, _: &Later, _, cx| this.step_airport(1, cx)))
            .child(Input::new(&f.places[i]).small().h(px(26.)).text_size(px(13.)).aria_label(name)).children(card)
    }
    fn hint_row(&self, h: &Hint, cx: &mut Context<Self>) -> AnyElement {
        let (c, l) = (cx.theme().colors, h.luggage);
        h_flex().id("flight-hint").flex_wrap().gap_2().px_2().py_1().rounded_md().bg(c.muted).child(div().flex_1().min_w(px(90.)).text_size(px(12.)).child(t!("Your booking says: “{}”", h.line)))
            .child(Button::new("flight-hint-use").outline().xsmall().label(t!("Use this")).accessibility_label(t!("Use what the booking says about luggage")).on_click(cx.listener(move |this, _, window, cx| if this.cal.flown.is_some() && this.place != Place::Calendar { if let Some(f) = &mut this.cal.flown { (f.hint, f.of.2) = (true, u64::MAX) } cx.notify() } else { this.choose_flight(|c| c.luggage = l, window, cx) }))).into_any_element()
    }

    /// The question when to be at the airport: one time, what it is made of, and what changes it.
    #[allow(clippy::too_many_arguments)]
    fn airport_rows(&self, f: &Flight, k: &Choices, p: &Plan, trip: Option<&Trip>, w: &Flying, may: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.theme().colors;
        let mut out: Vec<AnyElement> = vec![];
        let (at, own) = (hour(p.there, &f.from), k.there.is_some());
        let other = day_of(p.there, &f.from) != day_of(f.departs, &f.from);
        let before = ((f.departs - p.there) / MIN) as i32;
        let nudge = |id: &'static str, icon: IconName, name: &'static str, by: i32, cx: &mut Context<Self>| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(name).on_click(cx.listener(move |this, _, window, cx| this.choose_flight(|c| c.there = Some((before + by).clamp(0, 1440)), window, cx)));
        if !k.be { out.push(small(t!("No time at the airport: you are there already, or chose not to have it."), cx).into_any_element()) } else {
            let (flight, plan) = (f.clone(), p.clone());
            let said = t!("At the airport: {at}, {}", if own { t!("chosen by you") } else { t!("recommended") });
            out.push(v_flex().gap(px(1.)).child(div().text_size(px(12.)).text_color(c.muted_foreground).child(t!("Be at the airport at")))
                .child(h_flex().gap_1().child(div().id("flight-there").role(Role::Button).aria_label(said).test_support().px(px(4.)).ml(px(-4.)).rounded(px(5.)).text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).when(p.late, |d| d.text_color(c.danger)).child(at)
                        .when(may, |d| d.cursor_pointer().tab_index(0).focus_visible(|s| s.bg(c.muted)).hover(|s| s.bg(c.muted)).on_click(cx.listener(move |_, _, window, cx| { let s = Self::there_step(&flight, &plan); cx.defer_in(window, move |this, window, cx| palette::show(this, s, window, cx)) }))))
                    .when(may, |d| d.child(nudge("there-earlier", IconName::Minus, t!("Five minutes earlier at the airport"), 5, cx)).child(nudge("there-later", IconName::Plus, t!("Five minutes later at the airport"), -5, cx)))
                    .child(div().flex_1().min_w_0().pl_1().text_size(px(12.)).text_color(c.muted_foreground).child(if own { t!("chosen by you") } else { t!("recommended") })))
                .child(small(if let Some(t) = trip.filter(|t| t.times.0 != f.departs) { t!("{} before the planned departure at {}. Delays are often taken back.", minutes(before), hour(t.flight.departs, &f.from)) } else if other { t!("{}, {} before departure", day_of(p.there, &f.from), minutes(before)) } else { t!("{} before departure", minutes(before)) }, cx))
                .when(own && p.there != p.recommended, |d| d.child(h_flex().child(if may { quiet("there-back", t!("Recommended is {}. Take that", hour(p.recommended, &f.from)), cx, |this, window, cx| this.choose_flight(|c| c.there = None, window, cx)).into_any_element() } else { small(t!("Recommended is {}", hour(p.recommended, &f.from)), cx).into_any_element() })))
                .children(trip.filter(|t| !own && t.there.is_some_and(|x| x != p.recommended)).map(|t| small(t!("The calendar has {}. With what is known now it would be {}.", hour(t.there.unwrap_or_default(), &f.from), hour(p.recommended, &f.from)), cx).text_color(c.foreground)))
                .into_any_element());
            if let Some((ms, known)) = p.closes {
                let text = if known { t!("Check-in and luggage close at {}.", hour(ms, &f.from)) } else { t!("Check-in and luggage usually close around {}. Your airline says when exactly.", hour(ms, &f.from)) };
                out.push(small(if p.late { t!("Too late: {}", text) } else { text }, cx).id("flight-closes").role(Role::Label).test_support().when(p.late, |d| d.text_color(c.danger)).into_any_element())
            } else if p.late { out.push(small(t!("Too late: boarding has begun by then."), cx).text_color(c.danger).into_any_element()) }
        }
        // Luggage counts at both ends.
        let one = |id: &'static str, name: &'static str, v: Luggage, cx: &mut Context<Self>| { let on = k.luggage == v; Button::new(id).xsmall().map(|b| if on { b.primary() } else { b.outline() }).label(name).accessibility_label(if on { t!("{name}, chosen") } else { name.to_string() }).disabled(!may).on_click(cx.listener(move |this, _, window, cx| this.choose_flight(|c| c.luggage = v, window, cx))) };
        out.push(row(IconName::Luggage, cx).child(h_flex().flex_1().min_w_0().min_h(px(24.)).flex_wrap().gap_1().child(one("luggage-checked", t!("Checked bag"), Luggage::Checked, cx)).child(one("luggage-hand", t!("Hand luggage only"), Luggage::HandOnly, cx)).child(one("luggage-unsaid", t!("Not set||luggage"), Luggage::NotSaid, cx))).into_any_element());
        if k.be {
            let sum = p.reasons.iter().map(|r| r.minutes).sum::<i32>();
            out.push(v_flex().gap(px(1.)).child(h_flex().child(fold_line("flight-why", if w.why { t!("Why {}?", hour(p.recommended, &f.from)) } else { t!("Why {}? {} minutes in {} steps", hour(p.recommended, &f.from), sum, p.reasons.len()) }, w.why, cx, |w| w.why = !w.why)))
                .when(w.why, |d| d.children(p.reasons.iter().enumerate().map(|(i, r)| self.reason_row(i, r, may, cx))).child(small(t!("{sum} min in all. Recommended, not a promise."), cx).pt(px(2.)))).into_any_element())
        }
        // Said plainly, so that nobody takes a rule of thumb for a measurement.
        let measured = trip.and_then(|t| t.busy.as_ref()).filter(|b| b.airport == f.from.code);
        let queue = measured.and_then(|b| Some((b.minutes(&f.from.terminal, k.fast)?, b)));
        out.push(match queue { Some((m, b)) => small(t!("Security at {}: {} measured {m} min at {}.", f.from.city(), b.source, hour(b.at, &f.from)), cx), None => small(t!("There is no measured waiting time for {}. The minutes are rules of thumb.", f.from.city()), cx) }.id("flight-busy").role(Role::Label).test_support().into_any_element());
        if let Some(b) = measured { out.extend(b.notes.iter().take(4).map(|n| small(format!("{}: {n}", b.source), cx).text_color(c.foreground).into_any_element())) }
        if may {
            let usual = !w.more;
            let more = v_flex().gap(px(6.)).child(h_flex().child(fold_line("flight-more", t!("Travel time, online check-in, margin"), w.more, cx, |w| w.more = !w.more)));
            out.push(if usual { more } else {
                let value = |name: &'static str, x: AnyElement| h_flex().flex_wrap().min_h(px(24.)).gap_x_2().justify_between().child(div().flex_1().min_w(px(110.)).child(name)).child(x);
                let step = |id: &'static str, text: String, s: fn() -> Step, cx: &mut Context<Self>| Button::new(id).outline().xsmall().label(text).on_click(cx.listener(move |_, _, window, cx| cx.defer_in(window, move |this, window, cx| palette::show(this, s(), window, cx))));
                let margin = k.margin;
                let add = |id: &'static str, icon: IconName, name: &'static str, by: i32, cx: &mut Context<Self>| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(name).on_click(cx.listener(move |this, _, window, cx| this.choose_flight(|c| c.margin = (c.margin + by).clamp(0, 600), window, cx)));
                more.child(value(t!("Travel to the airport"), step("flight-travel", k.travel.map_or_else(|| t!("Not set").into(), minutes), Self::travel_step, cx).into_any_element()))
                    .child(value(t!("Your margin"), h_flex().gap_1().child(add("margin-less", IconName::Minus, t!("Five minutes less margin"), -5, cx)).child(div().id("flight-margin").role(Role::Label).aria_label(minutes(margin)).test_support().child(minutes(margin))).child(add("margin-more", IconName::Plus, t!("Five minutes more margin"), 5, cx)).into_any_element()))
                    .child(value(t!("Check-in closes"), step("flight-closing", k.closes.map_or_else(|| t!("Not set").into(), |m| t!("{} before", minutes(m))), Self::closes_step, cx).into_any_element()))
                    .child(Switch::new("flight-online").small().checked(k.online == Some(true)).label(t!("Checked in online")).on_click(cx.listener(|this, on: &bool, window, cx| { let on = *on; this.choose_flight(|c| c.online = Some(on), window, cx) })))
                    .child(Switch::new("flight-fast").small().checked(k.fast).label(t!("Fast lane at security")).on_click(cx.listener(|this, on: &bool, window, cx| { let on = *on; this.choose_flight(|c| c.fast = on, window, cx) })))
                    .child(small(t!("Events beside the flight"), cx).pt_1())
                    .children([("part-go", t!("Travel to the airport"), k.go, Part::Go), ("part-be", t!("At the airport"), k.be, Part::Be), ("part-out", t!("Luggage and way out"), k.out, Part::Out)].map(|(id, name, on, part)| {
                        let me = cx.weak_entity();
                        Tick::new(id, on, name, move |on, window, cx| { let _ = me.update(cx, |this, cx| this.choose_flight(|c| match part { Part::Go => c.go = on, Part::Be => c.be = on, _ => c.out = on }, window, cx)); }).text(if part == Part::Go && on && k.travel.is_none() { t!("{name}, once you say how long it takes") } else { name.into() })
                    }))
            }.into_any_element())
        }
        out
    }
    /// The minutes, and why. Where a click changes them, it does.
    fn reason_row(&self, i: usize, r: &Reason, may: bool, cx: &mut Context<Self>) -> AnyElement {
        let (c, ask) = (cx.theme().colors, r.ask.filter(|_| may));
        let act = ask.map(|a| match a { Ask::Luggage => t!("Only hand luggage"), Ask::Online => t!("I check in online"), Ask::Fast => t!("Fast lane"), Ask::Margin => t!("Change"), Ask::Closes => t!("Set") });
        h_flex().id(("reason", i)).role(Role::ListItem).aria_label(t!("{} min: {}||minutes, why", r.minutes, r.text)).test_support().items_start().gap_2().text_size(px(12.)).py(px(1.))
            .child(div().flex_none().w(px(30.)).text_right().font_weight(FontWeight::MEDIUM).child(r.minutes.to_string())).child(div().flex_1().min_w_0().text_color(c.muted_foreground).child(r.text.clone()))
            .children(act.zip(ask).map(|(name, a)| Button::new(("reason-act", i)).ghost().xsmall().flex_none().label(name).on_click(cx.listener(move |this, _, window, cx| match a {
                Ask::Luggage => this.choose_flight(|c| c.luggage = Luggage::HandOnly, window, cx),
                Ask::Online => this.choose_flight(|c| c.online = Some(true), window, cx),
                Ask::Fast => this.choose_flight(|c| c.fast = !c.fast, window, cx),
                Ask::Margin => { if let Some(w) = this.cal.panel.as_mut().and_then(|p| p.flying.as_mut()) { w.more = true } cx.notify() }
                Ask::Closes => cx.defer_in(window, |this, window, cx| palette::show(this, Self::closes_step(), window, cx)),
            })))).into_any_element()
    }

    fn card_rows(&self, k: &Card, w: &Flying, p: &Panel, may: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.theme().colors;
        let (t, f) = (&k.trip, &k.trip.flight);
        let mut out: Vec<AnyElement> = vec![];
        let end = |ms: i64, s: &Stop, name: String, right: bool| v_flex().id(if right { "flight-lands" } else { "flight-leaves" }).role(Role::Label).aria_label(name).test_support().flex_1().min_w_0().when(right, |d| d.items_end().text_right())
            .child(div().text_size(px(22.)).line_height(px(27.)).font_weight(FontWeight::SEMIBOLD).child(hour(ms, s))).child(div().font_weight(FontWeight::MEDIUM).child(s.code.clone())).child(div().max_w_full().child(s.city().to_string())).child(small(day_of(ms, s), cx));
        let long = edit::length(t.times.1 - t.times.0);
        out.push(h_flex().items_start().gap_2().child(end(t.times.0, &f.from, t!("Departs from {} at {}, {}", f.from.city(), hour(t.times.0, &f.from), day_of(t.times.0, &f.from)), false))
            .child(v_flex().flex_none().pt(px(6.)).items_center().child(Icon::new(IconName::Plane).xsmall().text_color(c.muted_foreground)).child(small(long.clone(), cx).id("flight-length").role(Role::Label).aria_label(long).test_support()))
            .child(end(t.times.1, &f.to, t!("Lands in {} at {}, {}", f.to.city(), hour(t.times.1, &f.to), day_of(t.times.1, &f.to)), true)).into_any_element());
        // What changed, and nothing of it is in the calendar before the click.
        if !t.news.is_empty() {
            let off = t.live.as_ref().is_some_and(|l| matches!(l.seen.status, ugot_core::calendar::flights::Status::Cancelled | ugot_core::calendar::flights::Status::Diverted));
            let text = t.news.join(" ");
            out.push(v_flex().id("flight-news").role(Role::Group).aria_label(text.clone()).test_support().gap_1().px_2().py_2().rounded_md().border_1().border_color(c.warning).bg(c.warning.opacity(0.08)).child(text)
                .when(may && !off, |d| d.child(h_flex().child(Button::new("flight-take").primary().xsmall().label(t!("Update the calendar")).on_click(cx.listener(|this, _, window, cx| this.take_flight_news(window, cx))))))
                .when(off, |d| d.child(small(t!("Ask the airline. The calendar stays as it is until you change it."), cx))).into_any_element())
        }
        // Only what is known.
        let known: Vec<(&'static str, String)> = [(t!("Terminal"), &f.from.terminal), (t!("Gate"), &f.from.gate), (t!("Check-in desk"), &f.desk), (t!("Seat"), &f.seat), (t!("Arrives at terminal"), &f.to.terminal), (t!("Luggage belt"), &f.belt)].into_iter().filter(|x| !x.1.is_empty()).map(|(a, b)| (a, b.clone())).collect();
        if !known.is_empty() || !f.code.is_empty() {
            let code = f.code.clone();
            out.push(h_flex().flex_wrap().gap_x_4().gap_y_1().children(known.into_iter().enumerate().map(|(i, (name, v))| v_flex().id(("flight-fact", i)).role(Role::Label).aria_label(format!("{name}: {v}")).test_support().child(small(name, cx)).child(div().font_weight(FontWeight::MEDIUM).child(v))))
                .when(!code.is_empty(), |d| d.child(v_flex().child(small(t!("Reservation code"), cx)).child(h_flex().gap_1().child(div().id("flight-code").role(Role::Label).aria_label(code.clone()).test_support().font_weight(FontWeight::MEDIUM).child(code.clone()))
                    .child(Button::new("flight-copy").ghost().xsmall().icon(IconName::Copy).accessibility_label(t!("Copy the reservation code")).tooltip(t!("Copy the reservation code")).on_click(cx.listener(move |this, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(code.clone())); this.say(t!("Reservation code copied"), None, false, cx) }))))))
                .into_any_element())
        }
        if let Some(l) = &t.live {
            let source = l.source.clone();
            out.push(h_flex().flex_wrap().gap_x_1().child(small(t!("{}, checked at {}: {}", l.source, format::hour(Zone::here().clock(l.at)), said_after(l.seen.status.text())), cx).id("flight-live").role(Role::Label).test_support())
                .child(quiet("flight-again", if k.asking { t!("Looking…") } else { t!("Look again") }, cx, |this, _, cx| this.look_again(cx)))
                .child(div().id("flight-site").role(Role::Link).aria_label(t!("Page of {source}")).test_support().text_size(px(12.)).text_color(c.link).cursor_pointer().child(t!("Page of {source}")).on_click(cx.listener(move |this, _, _, cx| if let Some(s) = this.engine().and_then(|e| e.flight_services().into_iter().find(|s| s.name == source)) { cx.open_url(s.site) }))).into_any_element())
        }
        if let Some(e) = &k.trouble { out.push(small(e.clone(), cx).text_color(c.foreground).into_any_element()) }
        for (i, (city, n)) in k.next.iter().enumerate() {
            let text = match n.other_airport { Some(km) => t!("It goes on from another airport, {km} km away: {} between the flights. Usually {} are needed.", minutes(n.minutes.max(0)), minutes(n.needs)), None if n.minutes < 0 => t!("Connection in {city}: the next flight leaves before this one lands."), None => t!("Connection in {city}: {}. Usually {} are needed.", minutes(n.minutes), minutes(n.needs)) };
            out.push(h_flex().items_start().gap_2().child(div().flex_none().h(px(24.)).flex().items_center().child(Icon::new(if n.short { IconName::TriangleAlert } else { IconName::Clock }).xsmall().text_color(if n.short { c.warning } else { c.muted_foreground }))).id(("flight-next", i)).role(Role::Label).aria_label(text.clone()).test_support().child(v_flex().flex_1().min_w_0().pt(px(2.)).child(div().when(n.short, |d| d.font_weight(FontWeight::MEDIUM)).child(text)).when(n.short || w.why, |d| d.children(n.reasons.iter().map(|r| small(t!("{} min: {}||minutes, why", r.minutes, r.text), cx)))).when(n.short && n.together, |d| d.child(small(t!("Both flights share a reservation code, so the airline may protect this connection. Ask it to be sure."), cx).id("flight-together").test_support()))).into_any_element())
        }
        // The parts of the trip, each an event of its own.
        let plan = &t.plan;
        let name = |x: Part| match x { Part::Go => (t!("Leave"), plan.leave.map(|m| hour(m, &f.from))), Part::Be => (t!("At the airport"), t.there.map(|m| hour(m, &f.from))), Part::Fly => (t!("Flight"), Some(hour(t.times.0, &f.from))), Part::Out => (t!("Outside"), Some(hour(plan.outside, &f.to))) };
        let mut parts = t.events.clone();
        parts.sort_by_key(|e| match e.0 { Part::Go => 0, Part::Be => 1, Part::Fly => 2, Part::Out => 3 });
        let id = t.id;
        if parts.len() > 1 { out.push(h_flex().id("flight-parts").role(Role::Group).aria_label(t!("The parts of this trip")).flex_wrap().gap_1().children(parts.into_iter().map(|(x, e)| {
            let (on, (label, at)) = (e == p.o.event_id, name(x));
            Button::new(SharedString::from(format!("trip-{}", match x { Part::Go => "go", Part::Be => "be", Part::Fly => "fly", Part::Out => "out" }))).xsmall().map(|b| if on { b.primary() } else { b.outline() }).label(match at { Some(t) => format!("{label} {t}"), None => label.into() }).on_click(cx.listener(move |this, _, _, cx| this.go_part(id, |_| Some(e), cx)))
        })).into_any_element()) }
        out.push(div().h(px(1.)).bg(c.border).into_any_element());
        out.extend(self.airport_rows(f, &t.choices, plan, Some(t), w, may, cx));
        out.push(small(t!("Outside in {} at about {}.", f.to.city(), hour(plan.outside, &f.to)), cx).id("flight-outside").role(Role::Label).test_support().into_any_element());
        if w.why { out.push(v_flex().children(plan.after.iter().map(|r| small(t!("{} min: {}||minutes, why", r.minutes, r.text), cx))).into_any_element()) }
        out.push(h_flex().child(quiet("flight-event", if may { t!("Calendar, alerts and notes of this event…") } else { t!("Show it as an event") }, cx, |this, _, cx| { if let Some(p) = &mut this.cal.panel { p.flying = None } cx.notify() })).into_any_element());
        out
    }
    /// In a new event: it could be a flight.
    pub(super) fn flight_hint(&self, p: &Panel, cx: &mut Context<Self>) -> Option<AnyElement> {
        (p.new && p.o.event == p.draft).then(|| row(IconName::Plane, cx).child(quiet("event-flight", t!("Add a flight instead…"), cx, |this, window, cx| { this.cal.panel = None; this.new_flight(window, cx) })).into_any_element())
    }

    // ------------------------------------------------------------ in mail

    fn read_flown(&mut self) {
        let Some(t) = &self.open else { self.cal.flown = None; return };
        let of = (t.summary.id, t.messages.last().map_or(0, |m| m.id), self.cal.changes);
        if self.cal.flown.as_ref().is_some_and(|f| f.of == of) { return }
        let hint = self.cal.flown.as_ref().is_some_and(|f| f.of.0 == of.0 && f.hint);
        let wide = self.cal.flown.as_ref().map(|f| f.wide.clone()).unwrap_or_default();
        let is_pass = |a: &&ugot_core::Attachment| (a.mime.eq_ignore_ascii_case("application/vnd.apple.pkpass") || a.filename.to_ascii_lowercase().ends_with(".pkpass")) && a.size <= pass::MOST as u64;
        let passes = t.messages.iter().rev().take(20).flat_map(|m| m.attachments.iter().filter(is_pass).map(|a| (m.id, a.clone()))).take(4).collect();
        // The newest that names any counts.
        let ids: Vec<i64> = t.messages.iter().rev().take(20).map(|m| m.id).collect();
        let offers = ids.into_iter().find_map(|id| self.store.flights_in(id).ok().filter(|o| !o.is_empty())).unwrap_or_default();
        let all: Vec<Flight> = offers.iter().filter_map(|o| o.flight.flight().ok()).collect();
        let offers = offers.into_iter().map(|o| {
            let known = o.flight.flight().ok().and_then(|f| {
                let mut c = self.store.flight_choices(&f, &all).ok()?;
                if let Some(h) = o.luggage.as_ref().filter(|_| hint) { c.luggage = h.luggage }
                let p = self.store.flight_plan(&f, &c).ok()?;
                Some((f, c, p))
            });
            (o, known)
        }).collect();
        self.cal.flown = Some(Flown { of, offers, passes, hint, wide })
    }
    /// All of them that the calendar does not have, or one that changed.
    fn take_flown(&mut self, n: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let calendar = self.home_calendar();
        let Some(w) = &self.cal.flown else { return };
        // What is in the calendar may have guests.
        let known = w.offers.iter().map(|x| &x.0).find(|o| Some(o.n) == n).and_then(|o| Some((o.trip?, match o.state { OfferState::Cancelled => Wish::Remove, OfferState::Changed => Wish::Mail(Box::new(o.flight.flight().ok()?), o.message_id), _ => return None })));
        if let Some((id, w)) = known { return self.settle_event(Change::Flight(id, w), window, cx) }
        let take: Vec<_> = w.offers.iter().filter(|(o, k)| if let Some(n) = n { o.n == n } else { o.state == OfferState::New && k.is_some() }).cloned().collect();
        let (mut undo, mut said) = (EventUndo::default(), String::new());
        for (o, known) in &take {
            let choices = known.as_ref().map(|k| k.1.clone()).unwrap_or_default();
            let r = self.store.take_flight(o.message_id, o.n, calendar, &choices);
            let Some(u) = self.check(r, cx) else { break };
            undo.join(u);
            if said.is_empty() { said = match (o.state, known) { (OfferState::New, Some((f, c, p))) => added(f, c, p, false), (OfferState::Cancelled, _) => t!("Flight {} deleted", shown(&o.flight.number)), _ => t!("Flight {} changed", shown(&o.flight.number)) } }
        }
        (self.cal.stale, self.cal.changes) = (true, self.cal.changes + 1);
        if take.len() > 1 && !said.is_empty() { said = n!(take.len(), "{n} flight is in your calendar", "{n} flights are in your calendar") }
        if !said.is_empty() { self.say(said, Some(Undoable::Event(undo.into())), false, cx) }
        cx.notify()
    }
    pub(in crate::views) fn flight_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.read_flown();
        let w = self.cal.flown.as_ref().filter(|w| !w.offers.is_empty() || !w.passes.is_empty())?;
        // In the smallest window there is only room for the words, and the button comes first.
        let wide = w.wide.clone();
        let slim = wide.get() > gpui_kit::px(0.) && wide.get() < px(270.);
        let c = cx.theme().colors;
        let new = w.offers.iter().filter(|(o, k)| o.state == OfferState::New && k.is_some()).count();
        let mut names = vec![];
        let lines: Vec<AnyElement> = w.offers.iter().enumerate().map(|(i, (o, k))| {
            let name = titled(&o.flight);
            let when = k.as_ref().map(|k| t!("{}, by the clocks there", both_times(&k.0))).unwrap_or_default();
            let state = match (o.state, k) {
                (OfferState::New, Some((f, c, p))) if c.be => t!("Be at the airport at {}, recommended", hour(p.there, &f.from)),
                (OfferState::New, Some(_)) => String::new(),
                (OfferState::New, None) => t!("The mail does not say everything about it.").into(),
                (OfferState::Known, _) => t!("In your calendar").into(), (OfferState::Changed, _) => t!("Your calendar has it with other times or airports.").into(),
                (OfferState::Cancelled, _) => t!("This mail says that it is called off. It is still in your calendar.").into(), (OfferState::Gone, _) => t!("Called off").into(), (OfferState::Old, _) => t!("Your calendar has it from a newer mail.").into(),
            };
            names.push([&name, &when, &state].into_iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(". "));
            let (n, s, mail, hint, trip) = (o.n, o.flight.clone(), o.message_id, o.luggage.clone(), o.trip);
            let button = match (o.state, k) {
                (OfferState::New, None) => Some(Button::new(("flight-fill", i)).outline().small().label(t!("Fill in the rest")).on_click(cx.listener(move |this, _, window, cx| this.open_flight(s.clone(), Some(mail), hint.clone(), window, cx)))),
                (OfferState::Changed, _) => Some(Button::new(("flight-change", i)).primary().small().label(t!("Change it in the calendar")).on_click(cx.listener(move |this, _, window, cx| this.take_flown(Some(n), window, cx)))),
                (OfferState::Cancelled, _) => Some(Button::new(("flight-out", i)).outline().small().label(t!("Take it out")).on_click(cx.listener(move |this, _, window, cx| this.take_flown(Some(n), window, cx)))),
                (OfferState::Known | OfferState::Old, _) => trip.map(|id| Button::new(("flight-show", i)).ghost().small().label(t!("Show in calendar")).on_click(cx.listener(move |this, _, window, cx| { this.go_calendar(window, cx); this.go_part(id, |all| all.iter().find(|e| e.0 == Part::Fly).map(|e| e.1), cx) }))),
                _ => None,
            };
            v_flex().gap(px(1.)).child(div().font_weight(FontWeight::SEMIBOLD).when(matches!(o.state, OfferState::Gone | OfferState::Cancelled), |d| d.line_through()).child(name))
                .when(!when.is_empty(), |d| d.child(when)).when(!state.is_empty(), |d| d.child(div().text_color(if matches!(o.state, OfferState::Changed | OfferState::Cancelled) { c.foreground } else { c.muted_foreground }).child(state)))
                .when(o.flight.unsure, |d| d.child(div().font_weight(FontWeight::MEDIUM).child(t!("The mail gives these times in another time zone. Compare them with your booking."))))
                .when(o.other_sender, |d| d.child(div().font_weight(FontWeight::MEDIUM).child(t!("This mail does not come from where the booking came from."))))
                .children(button.map(|b| h_flex().pt_1().child(b))).into_any_element()
        }).collect();
        let hint = w.offers.iter().find_map(|(o, k)| o.luggage.as_ref().filter(|h| o.state == OfferState::New && k.as_ref().is_some_and(|k| k.1.luggage != h.luggage))).cloned();
        let offer = |id: &'static str, label: String| Button::new(id).primary().map(|b| if slim { b.xsmall() } else { b.small() }).label(label);
        let add = (new > 0).then(|| h_flex().flex_wrap().pt_1().gap_1().child(offer("flight-add", if new == 1 && slim { t!("Add").into() } else if new == 1 { t!("Add to calendar").into() } else { n!(new, "Add {n} flight to calendar", "Add {n} flights to calendar") }).on_click(cx.listener(|this, _, window, cx| this.take_flown(None, window, cx))))
            .when(new == 1 && w.offers.len() == 1, |d| { let (o, _) = &w.offers[0]; let (s, mail, hint) = (o.flight.clone(), o.message_id, o.luggage.clone()); d.child(Button::new("flight-look-at").ghost().small().label(t!("Look at it first")).on_click(cx.listener(move |this, _, window, cx| this.open_flight(s.clone(), Some(mail), hint.clone(), window, cx)))) }));
        let hint = hint.map(|h| self.hint_row(&h, cx));
        let many = w.passes.len() > 1;
        if !w.passes.is_empty() { names.push(t!("Boarding pass").into()) }
        let passes = (!w.passes.is_empty()).then(|| h_flex().flex_wrap().gap_1().children(w.passes.iter().enumerate().map(|(i, (id, a))| {
            let (id, a) = (*id, a.clone());
            Button::new(("flight-pass", i)).outline().map(|b| if slim { b.xsmall() } else { b.small() }).label(if many { t!("Read boarding pass {}", i + 1) } else { t!("Read the boarding pass").into() }).on_click(cx.listener(move |this, _, window, cx| this.read_pass(id, a.clone(), window, cx)))
        })));
        Some(h_flex().id("flight-bar").role(Role::Group).aria_label(names.join(". ")).test_support().relative().flex_none().items_start().mb_3().map(|d| if slim { d.mx_2().px_2().py_2().max_h(relative(0.36)) } else { d.mx_6().px_4().py_3().gap_3().max_h(relative(0.5)) }).overflow_y_scroll().rounded_lg().border_1().border_color(c.border)
            .child(canvas(move |b, window, _| if wide.replace(b.size.width) != b.size.width { window.request_animation_frame() }, |_, _, _, _| {}).absolute().left_0().top_0().w_full().h(px(1.)))
            .when(!slim, |d| d.child(div().pt(px(if w.offers.is_empty() { 6. } else { 3. })).child(Icon::new(IconName::Plane).size(px(16.)).text_color(c.primary)))).child(v_flex().flex_1().min_w_0().gap_2().map(|d| if slim { d.children(add).children(passes).children(lines).children(hint) } else { d.children(lines).children(hint).children(add).children(passes) })).into_any_element())
    }
}

/// "LH 506 is in your calendar. Be at the airport at 19:15."
fn added(f: &Flight, c: &Choices, p: &Plan, changed: bool) -> String {
    let n = shown(&f.number);
    if changed { t!("Flight {n} changed") } else if c.be { t!("{n} is in your calendar. Be at the airport at {}.", hour(p.there, &f.from)) } else { t!("{n} is in your calendar.") }
}
/// "45", "45 min", "1 h 20", "2 h before".
fn read_minutes(text: &str) -> Option<i32> {
    let t = text.trim();
    t.parse().ok().filter(|m| (1..=600).contains(m)).or_else(|| edit::before(t, false)).filter(|m| (1..=1440).contains(m))
}
fn small(t: impl Into<SharedString>, cx: &App) -> Div { div().min_w_0().text_size(px(12.)).text_color(cx.theme().colors.muted_foreground).child(t.into()) }
fn row(icon: IconName, cx: &App) -> Div { h_flex().items_start().gap_2().child(div().flex_none().h(px(24.)).flex().items_center().child(Icon::new(icon).xsmall().text_color(cx.theme().colors.muted_foreground))) }
/// A line that can be clicked and does not ask to be.
fn quiet(id: &'static str, label: impl Into<SharedString>, cx: &mut Context<Ugot>, run: fn(&mut Ugot, &mut Window, &mut Context<Ugot>)) -> AnyElement {
    let (c, label) = (cx.theme().colors, label.into());
    div().id(id).role(Role::Button).aria_label(label.clone()).test_support().min_w_0().max_w_full().px(px(4.)).ml(px(-4.)).rounded(px(4.)).text_size(px(12.)).text_color(c.link).cursor_pointer().tab_index(0).focus_visible(|s| s.bg(c.muted)).hover(|s| s.bg(c.muted)).child(label)
        .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))).into_any_element()
}
fn fold_line(id: &'static str, label: impl Into<SharedString>, open: bool, cx: &mut Context<Ugot>, turn: fn(&mut Flying)) -> AnyElement {
    let (c, label) = (cx.theme().colors, label.into());
    h_flex().id(id).role(Role::Button).aria_label(label.clone()).aria_expanded(open).test_support().min_w_0().max_w_full().min_h(px(24.)).gap_1().pr(px(4.)).ml(px(-3.)).rounded(px(4.)).cursor_pointer().tab_index(0).focus_visible(|s| s.bg(c.muted)).hover(|s| s.bg(c.muted))
        .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall().text_color(c.muted_foreground)).child(div().min_w_0().child(label))
        .on_click(cx.listener(move |this, _, _, cx| { if let Some(w) = this.cal.panel.as_mut().and_then(|p| p.flying.as_mut()) { turn(w) } cx.notify() })).into_any_element()
}
