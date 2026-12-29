//! "Fill this in" in the form of a flight. First what is on this computer, then the service, if one is on. It fills only what the
//! user has not said, one undo takes all of it back, and whatever comes of it is said in the form, which it never leaves by itself.

use super::*;
use ugot_core::calendar::flights::{Finding, Known, Status, Whence};

/// What the user can do next, below what was said.
#[derive(Clone)]
pub(super) enum Next { /// Fill this in, as the proposal it is.
    Take(Box<Pick>), /// The service that is on.
    Ask, SetUp }
/// Something to fill in, and what to say then.
#[derive(Clone)]
pub(super) struct Pick { pub flight: Sketch, pub said: String, /// The mail it is from, with what that says about luggage.
    mail: Option<(i64, Option<Hint>)>, next: Vec<Next>, /// Worth a second look.
    bad: bool }
/// What Ugot wrote into the fields itself. While it stands there unchanged, it is as good as empty.
#[derive(Default, Clone)]
pub(super) struct Laid { pub leaves: Option<i32>, pub lands: Option<i32>, pub from: String, pub to: String, pub code: String, pub seat: String, /// Who travels, and when boarding begins. Neither has a field.
    pub rest: bool }
/// Before something was filled in: the form, its times, and what the user had said.
pub(super) struct Was { form: Form, draft: EventDraft, said: Sketch, /// The day that was filled in.
    day: Option<i64> }

fn day_text(d: i64) -> String { format::write_there(date(day_here(d)).and_time(Default::default()), format::DAY) }
fn on_day(ms: i64) -> String { format::write_there(Zone::here().clock(ms), format::DAY) }
fn hours(s: &Sketch) -> String { s.flight().map(|f| format!("{} – {}", hour(f.departs, &f.from), hour(f.arrives, &f.to))).unwrap_or_default() }
/// "14 Jan: Frankfurt am Main → São Paulo, 22:05 – 05:50"
pub(super) fn leg(s: &Sketch) -> String { let t = [way(s), hours(s)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "); match s.day { Some(d) => format!("{}: {t}", day_text(d)), None => t } }

impl Pick {
    pub fn offered(o: &Offer) -> Self { Self { mail: Some((o.message_id, o.luggage.clone())), ..Self::of(o.flight.clone(), String::new()) } }
    fn of(flight: Sketch, said: String) -> Self { Self { flight, said, mail: None, next: vec![], bad: false } }
    fn known(k: Known, service: bool) -> Self {
        let unsure = k.flight.unsure;
        let (said, mail) = match k.whence {
            Whence::Mail { message, from, date, hint } => (t!("From the mail of {from} of {}.", on_day(date)), Some((message, hint))),
            Whence::Pass { message } => (t!("Read from your boarding pass").to_string(), Some((message, None))),
            Whence::Calendar => (String::new(), None),
        };
        let said = if unsure { format!("{said}\n{}", t!("The mail gives these times in another time zone. Compare them with your booking.")) } else { said };
        Self { mail, next: service.then_some(Next::Ask).into_iter().collect(), bad: unsure, ..Self::of(k.flight, said) }
    }
    fn seen(s: &Seen, service: &str) -> Self {
        let off = s.status == Status::Cancelled;
        Self { bad: off, ..Self::of(s.flight.sketch(), if off { t!("{service} says that this flight is cancelled.") } else { t!("These are the times of {service}.") }) }
    }
}
/// What there is to say where nothing could be filled in, and what to do then. `service`: one is on and was asked.
fn told(found: Finding, number: &str, day: Option<i64>, service: bool) -> (Vec<String>, Vec<Next>) {
    let n = shown(number);
    let mut next = vec![];
    let known = match found {
        Finding::Like(k) => {
            let on = k.flight.day.map(day_text).unwrap_or_default();
            let there = [way(&k.flight), hours(&k.flight)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
            if let Some(d) = day { next.push(Next::Take(Box::new(Pick { bad: true, ..Pick::of(k.flight.on(d), t!("Only a proposal: route and times are those of {on}. Compare them with your booking.")) }))) }
            if k.whence == Whence::Calendar { t!("{n} is in your calendar on {on}: {there}. On another day that can be different.") } else { t!("Your mail has {n} on {on}: {there}. On another day that can be different.") }
        }
        Finding::Elsewhere(k) => t!("The {n} in your mail or calendar goes another way: {}.", way(&k.flight)),
        Finding::Named { from, date } => t!("{from} names {n} in a mail of {}, but Ugot cannot read the times in it.", on_day(date)),
        _ => t!("Nothing about {n} in your mail."),
    };
    let mut all = vec![known];
    if !service { if next.is_empty() { all.push(t!("To look up times, Ugot needs a flight data service.").into()) } next.push(Next::SetUp) }
    (all, next)
}

impl Ugot {
    fn say_there(&mut self, lines: Vec<String>, bad: bool, next: Vec<Next>, cx: &mut Context<Self>) {
        if let Some(f) = self.form() { (f.said, f.next, f.work) = (Some((lines.join("\n"), bad)), next, None) }
        cx.notify()
    }
    /// What the user said about the flight, without what Ugot put there.
    pub(super) fn said_here(&mut self, cx: &App) -> Option<Sketch> {
        let p = self.cal.panel.as_ref()?;
        let (a, b) = self.both_clocks(p);
        let ((day, m), (last, n), unsaid) = (edit::from(&p.draft, &a), edit::to(&p.draft, &b), p.draft.end == p.draft.start);
        let f = self.form()?;
        let stop = |i: usize, was: &Stop, laid: &str| f.picked[i].filter(|a| a.code != laid).map_or_else(Stop::default, |a| if was.code == a.code { was.clone() } else { Stop::new(a.code) });
        let text = |e: &Entity<InputState>, laid: &str| Some(e.read(cx).value().trim().to_string()).filter(|t| t != laid).unwrap_or_default();
        let lands = Some(n).filter(|n| !unsaid && (f.laid.lands != Some(*n) || f.typed[1] == Some(*n)));
        Some(Sketch { number: f.number(cx).unwrap_or_default(), from: stop(0, &f.base.from, &f.laid.from), to: stop(1, &f.base.to, &f.laid.to), day: (f.dated || day != f.first).then(|| i64::from(day - EPOCH)),
            leaves: Some(m).filter(|m| f.laid.leaves != Some(*m) || f.typed[0] == Some(*m)), lands, lands_on: lands.map(|_| i64::from(last - EPOCH)), code: text(&f.code, &f.laid.code), seat: text(&f.seat, &f.laid.seat),
            travellers: if f.laid.rest { vec![] } else { f.base.travellers.clone() }, boards: f.base.boards.filter(|_| !f.laid.rest), ..Sketch::default() })
    }
    /// The user chose this day, or typed this time, even if it is the one that stood there.
    pub(in crate::views::calendar) fn flight_dated(&mut self) { if let Some(f) = self.form() { f.dated = true } }
    pub(in crate::views::calendar) fn flight_timed(&mut self, end: bool) {
        let Some(p) = &self.cal.panel else { return };
        let (a, b) = self.both_clocks(p);
        let m = if end { edit::to(&p.draft, &b).1 } else { edit::from(&p.draft, &a).1 };
        if let Some(f) = self.form() { f.typed[usize::from(end)] = Some(m) }
    }

    // ------------------------------------------------------------ looking

    /// Only the user's click leads here, and the line below the button says who is asked.
    pub(super) fn fill_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fold(false, window, cx);
        if let Some(t) = self.unread() { return self.say_there(vec![t], true, vec![], cx) }
        let Some(said) = self.said_here(cx) else { return };
        let (engine, store) = (self.engine(), self.store.clone());
        let Some(f) = self.form() else { return };
        if said.number.is_empty() {
            let (field, none) = (f.number.clone(), f.number.read(cx).value().trim().is_empty());
            field.update(cx, |s, cx| s.focus(window, cx));
            return self.say_there(vec![if none { t!("Type the flight number first, such as LH 506.") } else { t!("A flight number is two letters or digits of the airline and up to four digits, such as LH 506") }.into()], true, vec![], cx)
        }
        (f.said, f.several, f.next) = (None, vec![], vec![]);
        let but = f.trip;
        f.asking = None;
        f.work = Some(cx.spawn_in(window, async move |this, cx| {
            let what = said.clone();
            let r = match engine { Some(e) => e.find_flight(what, but).await.map_err(|e| e.to_string()), None => cx.background_executor().spawn(async move { store.find_flight(&what, but, now_ms()).map_err(|e| e.to_string()) }).await };
            let _ = this.update_in(cx, |this, window, cx| if this.still(&said, cx) { match r { Ok(found) => this.found_here(found, said, window, cx), Err(e) => this.say_there(vec![e], true, vec![], cx) } });
        }));
        cx.notify()
    }
    /// Whether the answer is still about what stands in the form.
    fn still(&mut self, said: &Sketch, cx: &mut Context<Self>) -> bool {
        let now = self.said_here(cx);
        let same = now.is_some_and(|n| (&n.number, n.day) == (&said.number, said.day));
        if !same { if let Some(f) = self.form() { f.work = None } cx.notify() }
        same
    }
    fn found_here(&mut self, found: Finding, said: Sketch, window: &mut Window, cx: &mut Context<Self>) {
        let service = self.form().and_then(|f| f.service);
        let n = shown(&said.number);
        match found {
            Finding::Sure(all) => {
                let mut all: Vec<Pick> = all.into_iter().map(|k| Pick::known(k, service.is_some())).collect();
                if all.len() == 1 { return self.fill_from(all.remove(0), window, cx) }
                if let Some(f) = self.form() { (f.several, f.work) = (all, None) }
                cx.notify()
            }
            Finding::Here => self.say_there(vec![t!("{n} is in your calendar on this day already.")], false, vec![], cx),
            Finding::Off(k) => { let (from, date) = match k.whence { Whence::Mail { from, date, .. } => (from, on_day(date)), _ => Default::default() }; self.say_there(vec![t!("{n} is called off on this day, says the mail of {from} of {date}.")], true, vec![], cx) }
            Finding::NoDay => self.no_day(cx),
            _ if service.is_some() && said.day.is_none() => self.no_day(cx),
            other => match service { Some(_) => self.ask_service(Some(other), said, window, cx), None => { let (lines, next) = told(other, &said.number, said.day, false); self.say_there(lines, false, next, cx) } }
        }
    }
    fn no_day(&mut self, cx: &mut Context<Self>) { self.say_there(vec![t!("On which day do you fly? Choose it beside “Departs”.").into()], true, vec![], cx) }
    /// `here`: what this computer knows, for when the service does not help.
    fn ask_service(&mut self, here: Option<Finding>, said: Sketch, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(e), Some(day)) = (self.engine(), said.day) else { return self.no_day(cx) };
        let Some(f) = self.form() else { return };
        let Some(service) = f.service else { return };
        (f.said, f.several, f.next, f.asking) = (None, vec![], vec![], Some(service));
        f.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = e.look_up_flight(&said.number, day).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.still(&said, cx) { return }
                let n = shown(&said.number);
                let mut rest = |mut lines: Vec<String>, bad: bool, set_up: bool, this: &mut Self| {
                    let mut next = vec![];
                    if let Some(h) = here.clone() { let (more, then) = told(h, &said.number, said.day, true); lines.extend(more); next = then }
                    if set_up { next.push(Next::SetUp) }
                    this.say_there(lines, bad, next, cx)
                };
                match r {
                    Err(e) => { let set_up = matches!(e, ugot_mail::Error::SignIn(_) | ugot_mail::Error::Busy(_)); rest(vec![e.to_string()], true, set_up, this) }
                    Ok(all) if all.is_empty() => rest(vec![t!("{service} knows no {n} on {}. Far ahead that is normal. Otherwise look at the number and the day again.", day_text(day))], false, false, this),
                    Ok(all) => {
                        let mut fit: Vec<Pick> = all.iter().filter(|s| s.flight.sketch().fits(&Sketch { day: None, ..said.clone() })).map(|s| Pick::seen(s, service)).collect();
                        match fit.len() {
                            0 => rest(vec![t!("{service} has {n} on this day, but another way: {}.", all.iter().map(|s| way(&s.flight.sketch())).collect::<Vec<_>>().join(", "))], true, false, this),
                            1 => this.fill_from(fit.remove(0), window, cx),
                            _ => { if let Some(f) = this.form() { (f.several, f.work) = (fit, None) } cx.notify() }
                        }
                    }
                }
            });
        }));
        cx.notify()
    }
    pub(super) fn go_next(&mut self, n: Next, window: &mut Window, cx: &mut Context<Self>) {
        match n {
            Next::Take(p) => self.fill_from(*p, window, cx),
            Next::Ask => if let Some(s) = self.said_here(cx) { self.ask_service(None, s, window, cx) },
            Next::SetUp => self.open_settings(Tab::Flights, window, cx),
        }
    }

    // ------------------------------------------------------------ filling

    /// Only what the user has not said.
    pub(super) fn fill_from(&mut self, k: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self.fold(false, window, cx);
        let (Some(said), Some(draft)) = (self.said_here(cx), self.cal.panel.as_ref().map(|p| p.draft.clone())) else { return };
        let s = k.flight.under(&said);
        let new = |mine: &str, all: &str| if mine.is_empty() { all.to_string() } else { String::new() };
        let laid = Laid { leaves: if said.leaves.is_none() { s.leaves.or(Some(NOON)) } else { None }, lands: s.lands.filter(|_| said.lands.is_none()), from: new(&said.from.code, &s.from.code), to: new(&said.to.code, &s.to.code), code: new(&said.code, &s.code), seat: new(&said.seat, &s.seat), rest: said.travellers.is_empty() && said.boards.is_none() };
        let day = s.day.filter(|_| said.day.is_none());
        let Some(old) = self.put_flight(s, laid, window, cx) else { return };
        let Some(f) = self.form() else { return };
        if let Some((mail, hint)) = k.mail { (f.mail, f.hint) = (Some(mail), hint.or(f.hint.take())) }
        f.said = Some((k.said, k.bad)).filter(|s| !s.0.is_empty());
        f.next = k.next;
        f.was = Some(Box::new(Was { form: old, draft, said, day }));
        self.undo.push((t!("Filled in").into(), Undoable::Filled));
        cx.notify()
    }
    /// The form anew with these values. What the user chose stays. Gives the form as it was.
    pub(super) fn put_flight(&mut self, s: Sketch, laid: Laid, window: &mut Window, cx: &mut Context<Self>) -> Option<Form> {
        let day = self.cal.panel.as_ref().map(|p| i64::from(edit::from(&p.draft, &self.both_clocks(p).0).0 - EPOCH));
        let old = self.form()?;
        let (trip, mail, hint) = (old.trip, old.mail, old.hint.clone());
        let mut f = self.form_for(&s, trip, mail, hint, window, cx);
        let old = self.form()?;
        (f.choices, f.touched, f.first, f.typed, f.laid, f.said) = (old.choices.clone(), old.touched, old.first, old.typed, laid, None);
        f.dated |= old.dated;
        let old = std::mem::replace(old, f);
        if let Some(p) = self.cal.panel.as_mut().filter(|_| s.day.is_some()) { p.odd[Field::Start as usize] = None }
        // The day that was chosen counts where none is named.
        let s = Sketch { day: s.day.or(day), ..s };
        if s.flight().is_err() { if let (Some(d), Some(m)) = (s.day, s.leaves) { self.retime(move |x, a, _| edit::start(x, a, day_here(d), m), window, cx) } }
        self.lay_sketch(&s, window, cx);
        self.focus.focus(window, cx);
        Some(old)
    }
    /// All that was filled in goes, and what was typed since then stays. False where there is nothing to take back.
    pub(crate) fn unfill_flight(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.fold(false, window, cx);
        let Some(mut now) = self.said_here(cx) else { return false };
        let Some(f) = self.form() else { return false };
        let (Some(was), choices, touched) = (f.was.take(), f.choices.clone(), f.touched) else { return false };
        let Was { mut form, draft, said, day } = *was;
        if now.day == day { now.day = said.day }
        (form.said, form.next, form.several, form.work, form.open, form.now) = (None, vec![], vec![], None, None, None);
        (form.choices, form.touched) = (choices, touched);
        *f = form;
        if let Some(p) = &mut self.cal.panel { p.draft = draft }
        if now.under(&said) != said {
            let s = now.under(&said);
            let laid = Laid { leaves: s.leaves.is_none().then_some(NOON), ..Laid::default() };
            if let Some(old) = self.put_flight(s, laid, window, cx) { if let Some(f) = self.form() { f.was = old.was } }
        }
        self.retime(|_, _, _| {}, window, cx);
        self.focus.focus(window, cx);
        true
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn fill_rows(&self, f: &Form, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.theme().colors;
        let busy = f.work.is_some();
        let label = match f.asking.filter(|_| busy) { Some(s) => t!("Asking {s}…").into(), None if busy => t!("Looking…").to_string(), None => t!("Fill this in automatically").into() };
        let mut out = vec![h_flex().child(Button::new("flight-auto").outline().xsmall().label(label).disabled(busy).on_click(cx.listener(|this, _, window, cx| this.fill_in(window, cx)))).into_any_element()];
        // Who is asked, and what they are told, stands there before the click.
        if f.said.is_none() && f.several.is_empty() { out.push(small(match f.service { Some(s) => t!("Looks in your mail and calendar first. If that is not enough, {s} is told the number and the day, nothing else."), None => t!("Looks in your mail and calendar, and asks nobody else.").into() }, cx).into_any_element()) }
        if !f.several.is_empty() {
            out.push(small(t!("There are several. Which one is yours?"), cx).into_any_element());
            out.extend(f.several.iter().enumerate().map(|(i, k)| { let k = k.clone(); h_flex().child(Button::new(("flight-leg", i)).outline().xsmall().label(leg(&k.flight)).on_click(cx.listener(move |this, _, window, cx| this.fill_from(k.clone(), window, cx)))).into_any_element() }))
        }
        if let Some((t, bad)) = &f.said { out.push(v_flex().id("flight-said").role(Role::Status).aria_label(t.clone()).test_support().gap(px(3.)).text_size(px(12.)).text_color(if *bad { c.foreground } else { c.muted_foreground }).children(t.lines().map(|l| div().child(l.to_string()))).into_any_element()) }
        let service = f.service;
        let mut then: Vec<AnyElement> = f.next.iter().map(|n| {
            let (id, label) = match n { Next::Take(_) => ("flight-take-other", t!("Fill in as a proposal").to_string()), Next::Ask => ("flight-ask", t!("Ask {} too", service.unwrap_or_default())), Next::SetUp if service.is_some() => ("flight-set-up", t!("Settings for flights…").into()), Next::SetUp => ("flight-set-up", t!("Set up a service…").into()) };
            let (n, main) = (n.clone(), matches!(n, Next::Take(_)));
            Button::new(id).xsmall().map(|b| if main { b.outline() } else { b.ghost() }).label(label).disabled(busy).on_click(cx.listener(move |this, _, window, cx| this.go_next(n.clone(), window, cx))).into_any_element()
        }).collect();
        if f.was.is_some() { then.push(Button::new("flight-unfill").xsmall().ghost().label(t!("Undo")).accessibility_label(t!("Take back what was filled in")).on_click(cx.listener(|this, _, window, cx| { this.undo_last(window, cx) })).into_any_element()) }
        if !then.is_empty() { out.push(h_flex().flex_wrap().gap_1().children(then).into_any_element()) }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::TestAppContext;

    /// The demo has ZZ 214 in the calendar and a booking of ZZ 305 in the mail.
    fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut gpui_kit::VisualTestContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        crate::calendar::demo::fill(&store, true).unwrap();
        let (services, _) = crate::services::Services::start(store, std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let mut view = None;
        let (_root, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); view = Some(v.clone()); gpui_kit::component::Root::new(v, window, cx) });
        (view.unwrap(), cx)
    }
    fn click(v: &Entity<Ugot>, cx: &mut gpui_kit::VisualTestContext, f: impl FnOnce(&mut Ugot, &mut Window, &mut Context<Ugot>)) {
        cx.update(|window, cx| v.update(cx, |this, cx| f(this, window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| v.update(cx, |this, cx| this.fit_flight(cx)));
    }
    fn typed(v: &Entity<Ugot>, cx: &mut gpui_kit::VisualTestContext, number: &str, day: Option<i64>) {
        click(v, cx, |this, window, cx| { this.cal.panel = None; this.new_flight(window, cx); this.form().unwrap().number.clone().update(cx, |s, cx| s.set_value(number.to_string(), window, cx)) });
        if let Some(d) = day { click(v, cx, |this, window, cx| { this.retime(move |x, a, _| edit::start(x, a, day_here(d), NOON), window, cx); this.flight_dated() }) }
    }
    fn said(v: &Entity<Ugot>, cx: &mut gpui_kit::VisualTestContext) -> (Sketch, String, Vec<&'static str>) {
        cx.update(|_, cx| v.update(cx, |this, cx| {
            let s = this.said_here(cx).unwrap();
            let f = this.form().unwrap();
            (s, f.said.clone().map(|s| s.0).unwrap_or_default(), f.next.iter().map(|n| match n { Next::Take(_) => "take", Next::Ask => "ask", Next::SetUp => "set up" }).collect())
        }))
    }
    fn whole(v: &Entity<Ugot>, cx: &mut gpui_kit::VisualTestContext) -> Option<Flight> { cx.update(|_, cx| v.update(cx, |this, cx| { let d = this.cal.panel.as_ref().unwrap().draft.clone(); this.form().unwrap().flight(&d, cx) })) }

    #[gpui_kit::test]
    fn what_is_missing_is_said(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        for (number, says) in [("", "Type the flight number first"), ("nonsense", "A flight number is two letters"), ("ZZ 214", "On which day do you fly?")] {
            typed(&v, cx, number, None);
            click(&v, cx, |this, window, cx| this.fill_in(window, cx));
            let (_, text, next) = said(&v, cx);
            assert!(text.starts_with(says) && next.is_empty() && whole(&v, cx).is_none(), "{text}");
        }
    }
    #[gpui_kit::test]
    fn a_booking_in_the_mail_fills_what_is_empty(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        typed(&v, cx, "ZZ 305", None);
        click(&v, cx, |this, window, cx| this.form().unwrap().seat.clone().update(cx, |s, cx| s.set_value("9C", window, cx)));
        let before = said(&v, cx).0;
        click(&v, cx, |this, window, cx| this.fill_in(window, cx));
        let f = whole(&v, cx).unwrap();
        assert!(f.number == "ZZ305" && f.seat == "9C" && !f.code.is_empty(), "{f:?}");
        assert!(said(&v, cx).1.starts_with("From the mail of"));
        assert_eq!(Sketch { day: None, ..said(&v, cx).0 }, before, "what Ugot wrote is not what the user said");
        // Typed after that, it stays when the rest is taken back at once.
        click(&v, cx, |this, window, cx| this.form().unwrap().code.clone().update(cx, |s, cx| s.set_value("MINE77", window, cx)));
        click(&v, cx, |this, window, cx| this.undo_last(window, cx));
        assert!(whole(&v, cx).is_none());
        assert_eq!(said(&v, cx).0, Sketch { code: "MINE77".into(), ..before });
    }
    #[gpui_kit::test]
    fn another_day_is_only_a_proposal(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let trip = v.read_with(cx, |this, _| this.store.trips(0, i64::MAX).unwrap().into_iter().find(|t| t.flight.number == "ZZ214").unwrap());
        let day = trip.flight.leaves_at().0;
        typed(&v, cx, "ZZ 214", Some(day));
        click(&v, cx, |this, window, cx| this.fill_in(window, cx));
        assert!(said(&v, cx).1.contains("on this day already") && whole(&v, cx).is_none());
        typed(&v, cx, "ZZ 214", Some(day + 7));
        click(&v, cx, |this, window, cx| this.fill_in(window, cx));
        let (_, text, next) = said(&v, cx);
        assert!(text.contains("can be different") && next == ["take", "set up"] && whole(&v, cx).is_none(), "{text}: nothing is filled in by itself");
        click(&v, cx, |this, window, cx| { let n = this.form().unwrap().next[0].clone(); this.go_next(n, window, cx) });
        let f = whole(&v, cx).unwrap();
        assert_eq!((f.leaves_at(), f.minutes(), f.code.as_str(), f.from.gate.as_str()), ((day + 7, trip.flight.leaves_at().1), trip.flight.minutes(), "", ""));
        assert!(said(&v, cx).1.starts_with("Only a proposal"));
        click(&v, cx, |this, window, cx| this.undo_last(window, cx));
        assert_eq!((whole(&v, cx), said(&v, cx).0.day), (None, Some(day + 7)));
    }
    #[gpui_kit::test]
    fn nothing_known_is_said_and_nothing_is_lost(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        typed(&v, cx, "LH 506", Some(21_000));
        click(&v, cx, |this, window, cx| { this.pick_airport(0, airports::airport("FRA").unwrap(), window, cx); this.retime(|d, a, _| { let day = edit::from(d, a).0; edit::start(d, a, day, 1325) }, window, cx) });
        let before = said(&v, cx).0;
        click(&v, cx, |this, window, cx| this.fill_in(window, cx));
        let (now, text, next) = said(&v, cx);
        assert_eq!((now, text.as_str(), &next[..]), (before.clone(), "Nothing about LH 506 in your mail.\nTo look up times, Ugot needs a flight data service.", &["set up"][..]));
        assert!(v.read_with(cx, |this, _| this.settings.is_none()), "it stays in the form");
        click(&v, cx, |this, window, cx| this.go_next(Next::SetUp, window, cx));
        assert!(v.read_with(cx, |this, _| this.settings.is_some()));
        click(&v, cx, |this, window, cx| { this.settings = None; this.reload(cx); this.show(false, window, cx) });
        assert_eq!(said(&v, cx).0, before, "and back from the settings all is there");
        assert_eq!((before.leaves, before.from.code.as_str()), (Some(1325), "FRA"));
    }
}
