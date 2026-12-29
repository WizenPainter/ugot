//! Settings for flights: what the user usually does, and the services that know times, gates and queues. All of them are off at first,
//! and each says before it is turned on what it is told.

use super::settings::Settings;
use super::tick::yes_no;
use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ugot_core::calendar::{edit, flights::{Choices, Luggage}};
use ugot_core::now_ms;
use ugot_mail::flights::FlightService;

/// What is kept while the tab is open. Whether there is a key is asked of the keychain, so not on every frame.
#[derive(Default)]
pub(super) struct Flights { services: Vec<FlightService>, read: bool, /// The service whose key is being typed.
    key: Option<(&'static str, Entity<InputState>)>, /// Where the key is from, if the user looks at another than the one in use.
    seller: Option<&'static str>, looking: Option<Task<()>>, found: Option<String> }

/// What its terms mean for the user, in a sentence. Looked up in December 2026.
fn terms(id: &str) -> &'static str {
    match id {
        "aerodatabox-rapidapi" | "aerodatabox-market" | "aerodatabox" => t!("A paid service of another company. It may have a small free plan, for private use only."),
        "swedavia" => t!("Only for Stockholm Arlanda, Stockholm Bromma and Gothenburg. It needs a key of your own, which is free."),
        "faa" => t!("An office of the US government. It needs no key."),
        _ => "",
    }
}

impl Settings {
    fn set_usual(&mut self, f: impl FnOnce(&mut Choices), cx: &mut Context<Self>) {
        let mut c = self.services.store.usual_choices();
        f(&mut c);
        if let Err(e) = self.services.store.set_usual_choices(&c) { self.fail(e, cx) }
        cx.notify()
    }
    fn read_flights(&mut self) {
        if self.flights.read { return }
        self.flights.services = self.services.engine.as_ref().map(|e| e.flight_services()).unwrap_or_default();
        self.flights.read = true;
    }
    fn set_flights(&mut self, id: &str, on: bool, key: Option<&str>, cx: &mut Context<Self>) {
        let Some(e) = &self.services.engine else { return self.fail(t!("Not available in the demo mailbox"), cx) };
        match e.set_flight_service(id, on, key) { Ok(()) => { self.note = None; self.flights.key = None } Err(e) => self.fail(e, cx) }
        self.flights.read = false;
        cx.notify()
    }
    fn ask_key(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Paste your key")).masked(true));
        f.update(cx, |s, cx| s.focus(window, cx));
        self.flights.key = Some((id, f));
        cx.notify()
    }
    /// The field is gone, and the keys go on working.
    fn off_key(&mut self, window: &mut Window, cx: &mut Context<Self>) { if self.flights.key.is_none() { self.focus.focus(window, cx) } cx.notify() }
    fn look_for_flights(&mut self, cx: &mut Context<Self>) {
        let store = self.services.store.clone();
        self.flights.looking = Some(cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move { store.look_for_flights(now_ms() - 365 * 86_400_000) }).await;
            let _ = this.update(cx, |this, cx| {
                this.flights.looking = None;
                match r { Ok(0) => this.flights.found = Some(t!("No flights in mail that was not known yet.").into()), Ok(n) => this.flights.found = Some(n!(n, "{n} mail with flights found. They are offered when you add a flight.", "{n} mails with flights found. They are offered when you add a flight.")), Err(e) => this.fail(e, cx) }
                cx.notify()
            });
        }));
        cx.notify()
    }

    pub(super) fn flights_tab(&mut self, cx: &mut Context<Self>) -> Div {
        self.read_flights();
        let c = cx.theme().colors;
        let u = self.services.store.usual_choices();
        let title = |t: &'static str| div().font_weight(FontWeight::MEDIUM).child(t);
        let hint = |t: String| div().text_color(c.muted_foreground).child(t);
        let line = |t: &'static str, b: Vec<Button>| v_flex().gap_2().child(t).child(h_flex().flex_wrap().gap_2().children(b));
        let luggage = [(Luggage::NotSaid, "usual-unsaid", t!("Not set||luggage")), (Luggage::Checked, "usual-checked", t!("Checked bag")), (Luggage::HandOnly, "usual-hand", t!("Hand luggage only"))].map(|(v, id, l)| Button::new(id).small().label(l).selected(u.luggage == v).on_click(cx.listener(move |this, _, _, cx| this.set_usual(|c| c.luggage = v, cx))));
        let long = |m: i32| edit::length(i64::from(m) * 60_000);
        let travel = [None, Some(20), Some(30), Some(45), Some(60), Some(90)].map(|v| Button::new(SharedString::from(format!("usual-travel-{}", v.unwrap_or(0)))).small().label(v.map_or_else(|| t!("Not set").into(), long)).selected(u.travel == v).on_click(cx.listener(move |this, _, _, cx| this.set_usual(|c| c.travel = v, cx))));
        let margin = [0, 15, 30, 45, 60].map(|v| Button::new(SharedString::from(format!("usual-margin-{v}"))).small().label(long(v)).selected(u.margin == v).on_click(cx.listener(move |this, _, _, cx| this.set_usual(|c| c.margin = v, cx))));
        let part = || v_flex().gap_3().pt_4().border_t_1().border_color(c.border);
        let demo = self.services.engine.is_none();
        let services = self.flights.services.clone();
        let rows = |flights: bool, cx: &mut Context<Self>| services.iter().filter(|s| s.flights == flights).map(|s| self.service_row(s, &[], cx)).collect::<Vec<_>>();
        let queues = rows(false, cx);
        // All that know flights are one service so far, sold by several.
        let sold: Vec<_> = services.iter().filter(|s| s.flights).cloned().collect();
        let times = self.flights.seller.and_then(|id| sold.iter().find(|s| s.id == id)).or_else(|| sold.iter().find(|s| s.on)).or_else(|| sold.iter().find(|s| s.has_key)).or(sold.first()).map(|s| self.service_row(s, &sold, cx));
        v_flex().gap_4()
            .child(title(t!("Usually||what somebody does")))
            .child(hint(t!("Every new flight begins with this, and each can be different. Nothing here has to be said.").into()))
            .child(line(t!("Luggage"), luggage.into()))
            .child(line(t!("Travel to the airport"), travel.into()))
            .child(line(t!("Your margin"), margin.into()))
            .child(yes_no("usual-online", u.online == Some(true), t!("I check in online"), cx.listener(|this, v: &bool, _, cx| { let v = v.then_some(true); this.set_usual(|c| c.online = v, cx) })))
            .child(yes_no("usual-fast", u.fast, t!("I use a fast lane at security"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_usual(|c| c.fast = v, cx) })))
            .child(part().child(title(t!("Times, delays and gates")))
                .child(hint(t!("You do not need any of this. Without a service Ugot takes flights from your mail and your calendar, and asks nobody. A service also knows flights that are not in your mail, and delays, gates and luggage belts.").into()))
                .children(times))
            .child(part().child(title(t!("How busy airports are")))
                .child(hint(t!("You do not need this either. Few airports publish their waiting times, and each service knows only some of them. For all others Ugot counts with rules of thumb.").into()))
                .children(queues))
            .when(demo, |d| d.child(hint(t!("Not available in the demo mailbox").into())))
            .child(part().child(title(t!("Flights in older mail")))
                .child(hint(t!("Ugot looks for flights in new mail, on this computer. Older mail it reads only when you ask.").into()))
                .child(h_flex().child(Button::new("flights-look").small().outline().label(if self.flights.looking.is_some() { t!("Looking…") } else { t!("Search the last year") }).disabled(self.flights.looking.is_some()).on_click(cx.listener(|this, _, _, cx| this.look_for_flights(cx)))))
                .children(self.flights.found.clone().map(|t| div().id("flights-found").role(Role::Status).aria_label(t.clone()).test_support().child(t))))
    }
    /// Another seller with a key of the user takes over at once. Without one the old goes on until there is a key.
    fn choose_seller(&mut self, s: &FlightService, used: bool, window: &mut Window, cx: &mut Context<Self>) {
        (self.flights.seller, self.flights.key) = (Some(s.id), None);
        if used && !s.on { if s.has_key { self.set_flights(s.id, true, None, cx) } else { self.ask_key(s.id, window, cx) } }
        cx.notify()
    }
    /// `sold`: the same service by everybody who sells it, this one too.
    fn service_row(&self, s: &FlightService, sold: &[FlightService], cx: &mut Context<Self>) -> AnyElement {
        let c = cx.theme().colors;
        let (id, on, key_page, source) = (s.id, s.on, s.key_page, s.name);
        // What is on can be the one of another seller.
        let used = sold.iter().find(|o| o.on && o.id != id).map(|o| (o.id, o.seller));
        let key = self.flights.key.as_ref().filter(|k| k.0 == id).map(|k| k.1.clone());
        let needs = key_page.is_some() && !s.has_key;
        let small = |t: String| div().text_sm().text_color(c.muted_foreground).child(t);
        let typed = key.clone();
        v_flex().id(SharedString::from(format!("service-{id}"))).role(Role::Group).aria_label(s.name).test_support().gap_1().px_3().py_3().rounded_lg().border_1().border_color(c.border)
            .child(yes_no(SharedString::from(format!("service-on-{}", if sold.is_empty() { id } else { "flights" })), on || used.is_some(), s.name, cx.listener(move |this, v: &bool, window, cx| if let (false, Some((other, _))) = (*v, used) { this.set_flights(other, false, None, cx) } else if *v && needs { this.ask_key(id, window, cx) } else { this.set_flights(id, *v, None, cx) })))
            .child(small(s.about.clone())).child(small(terms(id).into()))
            .when(!sold.is_empty(), |d| d.child(v_flex().gap_2().py_1().child(t!("Where is your key from?")).child(h_flex().id("service-sellers").role(Role::Group).aria_label(t!("Where is your key from?")).flex_wrap().gap_2().children(sold.iter().map(|o| {
                let (o, any) = (o.clone(), sold.iter().any(|o| o.on));
                Button::new(SharedString::from(format!("seller-{}", o.id))).small().label(o.seller).selected(o.id == id).on_click(cx.listener(move |this, _, window, cx| this.choose_seller(&o, any, window, cx)))
            })))))
            .child(small(t!("Ugot asks {}.", s.host)))
            .children(used.map(|(_, seller)| div().id("seller-used").role(Role::Status).test_support().child(small(t!("Until there is a key here, Ugot uses the one from {seller}.")))))
            .children(s.trouble.clone().map(|t| div().text_sm().text_color(c.danger).child(t!("Last time it did not work: {t}"))))
            .children(key.map(|f| h_flex().flex_wrap().gap_2().pt_1().child(div().flex_1().min_w(px(180.)).child(Input::new(&f).small().aria_label(t!("Key for {}", s.name))))
                .child(Button::new("service-key-save").small().primary().label(t!("Save and turn on")).on_click(cx.listener(move |this, _, window, cx| { let k = typed.as_ref().map(|f| f.read(cx).value().trim().to_string()).unwrap_or_default(); if k.is_empty() { return this.fail(t!("Paste the key first"), cx) } this.set_flights(id, true, Some(&k), cx); this.off_key(window, cx) })))
                .child(Button::new("service-key-off").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| { this.flights.key = None; this.note = None; this.off_key(window, cx) })))))
            .child(h_flex().flex_wrap().gap_2().pt_1()
                .children(key_page.map(|u| Button::new(SharedString::from(format!("service-get-{id}"))).xsmall().outline().label(t!("Get a key")).on_click(move |_, _, cx| cx.open_url(u))))
                .when(s.has_key, |d| d.child(Button::new(SharedString::from(format!("service-new-{id}"))).xsmall().ghost().label(t!("Another key")).on_click(cx.listener(move |this, _, window, cx| this.ask_key(id, window, cx))))
                    .child(Button::new(SharedString::from(format!("service-forget-{id}"))).xsmall().ghost().label(t!("Delete the key")).on_click(cx.listener(move |this, _, _, cx| this.set_flights(id, false, Some(""), cx)))))
                .child(Button::new(SharedString::from(format!("service-site-{id}"))).xsmall().ghost().label(t!("Page of {source}")).on_click({ let u = s.site; move |_, _, cx| cx.open_url(u) })))
            .when(key_page.is_some(), |d| d.child(small(t!("Ugot asks it from this computer. The key stays in the keychain here.").into())))
            .into_any_element()
    }
}
