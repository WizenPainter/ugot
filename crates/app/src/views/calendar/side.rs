//! All about the chosen event, or a new one, changed in place. What is changed is kept together: one question about repeats and guests, one step of undo.

use super::*;
use crate::theme::px;
use crate::who;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{edit, usual, words::{alert, answered, guest_name}, Answer, Guest, Invitation, InvitationState};

pub(super) struct Panel {
    pub o: Occurrence,
    /// It is in no calendar yet.
    pub new: bool,
    pub draft: EventDraft,
    /// A wish for a meeting of the calendar's service, or to be rid of it.
    pub online: Option<bool>,
    title: Entity<InputState>, pub place: Entity<InputState>, pub notes: Entity<TextareaState>,
    /// The hours to start and to end, and the buttons of the days: first, last, and the last of a repeating one.
    pub times: [Entity<InputState>; 2], pub days: [FocusHandle; 3],
    /// What was typed there as a day and is not understood. Until that is settled nothing is saved and nobody is asked.
    pub odd: [Option<String>; 3],
    pub open: Option<form::Open>, pub hours: Option<edit::Hours>, /// Unfolded, how it repeats.
    pub numbers: Option<form::Numbers>, /// A clock for each end, and what is rarely changed.
    pub zones: bool, more: bool,
    /// The mail that invited the user, or why it cannot be answered. None until it was looked up.
    mail: Option<Result<Invitation, String>>, answered: bool, _look: Option<Task<()>>,
    /// The clocks of the guests, looked up again when others are invited.
    /// The user clicked on this day to make it.
    pub placed: bool,
    /// It is a flight, or belongs to one.
    pub flying: Option<flights::Flying>,
    pub far: Vec<(Zone, Vec<String>)>, asked: Option<Vec<String>>,
    _subs: Vec<Subscription>,
}
impl Panel {
    pub fn changed(&self) -> bool { self.online.is_some() || self.draft != self.o.event }
    /// It is drawn on the days as it would be.
    pub fn moved(&self) -> bool { !edit::wrong(&self.draft) && (self.new || (self.draft.start, self.draft.end, self.draft.all_day, self.draft.color, self.draft.calendar_id) != (self.o.event.start, self.o.event.end, self.o.event.all_day, self.o.event.color, self.o.event.calendar_id)) }
    /// The event as it would be, while it is being changed.
    pub fn held(&self) -> Option<Occurrence> { (self.new || self.changed()).then(|| Occurrence { event: self.draft.clone(), ..self.o.clone() }) }
}

pub(super) struct PanelSpot { pub left: bool, pub top: Pixels, pub wide: Pixels, pub high: Pixels, /// Not over the same days.
    pub beside: bool }

/// So low that the panel may cover the names of the days.
fn low(window: &Window) -> bool { window.viewport_size().height < px(620.) }

impl Ugot {
    /// The panel follows the chosen event, and what is new about it unless the user is changing it.
    pub(super) fn fit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_panel(window, cx);
        self.fit_flight(cx);
        let Some(p) = &mut self.cal.panel else { return };
        let emails: Vec<String> = p.draft.guests.iter().filter(|g| !who::is_me(&g.email, &self.accounts)).map(|g| g.email.clone()).collect();
        if p.asked.as_ref() == Some(&emails) { return }
        p.far = words::far(&self.store, &p.draft);
        p.asked = Some(emails);
    }
    fn fill_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cal.chosen.is_none() && self.cal.panel.as_ref().is_some_and(|p| p.new) { return }
        let Some(o) = self.cal.chosen() else { self.cal.panel = None; return };
        if self.cal.panel.as_ref().is_some_and(|p| p.o == *o || p.changed() && (p.o.event_id, p.o.original_start) == (o.event_id, o.original_start)) { return }
        let o = o.clone();
        self.make_room(&o.event, window);
        self.cal.panel = Some(self.panel_for(o, false, window, cx));
        self.write_times(window, cx)
    }
    /// Where the panel has no room beside the event it stands below its beginning, and in a low window above it, up to the top.
    fn make_room(&mut self, e: &EventDraft, window: &Window) {
        let at = self.panel_spot(e, window);
        if self.cal.is_month() || e.all_day || at.beside || at.high >= px(300.) { return }
        let hour = spot(self.cal.zone(), e.start).1 as f32 / 60.;
        self.cal.top = (hour - if low(window) { (super::grid::hours_high(self.cal.area.get()) - 1.2).max(0.2) } else { 0.2 }).max(0.)
    }
    fn panel_for(&mut self, o: Occurrence, new: bool, window: &mut Window, cx: &mut Context<Self>) -> Panel {
        let field = |text: &str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text.to_string()));
        let (title, place) = (field(&o.event.title, if new { t!("What is it?") } else { t!("(no title)") }, window, cx), field(&o.event.place, t!("Place or link of a call"), window, cx));
        let notes = cx.new(|cx| TextareaState::new(window, cx).placeholder(t!("Notes")).default_value(o.event.notes.clone()).auto_grow(1, 6));
        let mut subs = vec![];
        for (i, f) in [&title, &place].into_iter().enumerate() {
            subs.push(cx.subscribe_in(f, window, move |this, f, e: &InputEvent, window, cx| match e {
                InputEvent::Change => { let text = f.read(cx).value().to_string(); if let Some(p) = &mut this.cal.panel { if i == 0 { p.draft.title = text } else { p.draft.place = text } } cx.notify() }
                InputEvent::PressEnter { .. } => { this.save_panel(window, cx); }
                _ => {}
            }));
        }
        subs.push(cx.subscribe_in(&notes, window, |this, f, e: &InputEvent, _, cx| if let InputEvent::Change = e { let text = f.read(cx).value().to_string(); if let Some(p) = &mut this.cal.panel { p.draft.notes = text } cx.notify() }));
        let times = [(); 2].map(|_| cx.new(|cx| InputState::new(window, cx)));
        for (i, f) in times.iter().enumerate() { subs.push(cx.subscribe_in(f, window, move |this, _, e: &InputEvent, window, cx| this.time_event(i == 1, e, window, cx))) }
        let look = o.answer.is_some().then(|| { let (store, id, start) = (self.store.clone(), o.event_id, o.original_start); cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move { store.event_invitation(id, Some(start)).map_err(|e| e.to_string()) }).await;
            let _ = this.update(cx, |this, cx| if let Some(p) = this.cal.panel.as_mut().filter(|p| (p.o.event_id, p.o.original_start) == (id, start)) { p.mail = Some(r); cx.notify() });
        }) });
        Panel { placed: false, odd: Default::default(), flying: self.flying_of(&o), draft: o.event.clone(), online: None, o, new, title, place, notes, times, days: [(); 3].map(|_| cx.focus_handle()), open: None, hours: None, numbers: None, zones: false, more: false, mail: None, answered: false, _look: look, far: vec![], asked: None, _subs: subs }
    }
    /// A new event in the same panel, with its title first: a few words and Return are enough.
    pub(super) fn open_new(&mut self, draft: EventDraft, window: &mut Window, cx: &mut Context<Self>) {
        (self.cal.writing, self.cal.chosen) = (None, None);
        // It would lie on the lower part. ⌘Z still undoes.
        self.toast = None;
        self.cal.show_event(&draft, cx);
        self.make_room(&draft, window);
        let o = Occurrence { event_id: 0, original_start: draft.start, event: draft, answer: None, cancelled: false, join: None, pending: false };
        self.cal.panel = Some(self.panel_for(o, true, window, cx));
        self.write_times(window, cx);
        if let Some(p) = &self.cal.panel { p.title.update(cx, |s, cx| s.focus(window, cx)) }
        cx.notify()
    }
    /// The first field of it, with all its words selected.
    pub(super) fn edit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fit_panel(window, cx);
        if let Some(p) = &self.cal.panel { p.title.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx) }) }
    }
    /// True when there was something to keep, or something is in the way of that. The question may still be open then.
    pub(super) fn save_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.settle_day(window, cx);
        if self.has_flight_form() { return self.keep_flight(window, cx) }
        let Some(p) = &self.cal.panel else { return false };
        if let Some(t) = self.unread() { self.say(t, None, true, cx); return true }
        if edit::wrong(&p.draft) { self.say(t!("The end is before the start"), None, true, cx); return true }
        // A new one that nobody has said anything about is let go.
        let nothing = p.new && p.draft == p.o.event && p.online.is_none();
        if nothing || !p.new && !p.changed() { self.fold(false, window, cx); if nothing { self.cal.panel = None } self.focus.focus(window, cx); cx.notify(); return nothing }
        self.fold(false, window, cx);
        let Some(p) = self.cal.panel.take() else { return false };
        let d = EventDraft { title: p.draft.title.trim().into(), ..if p.new { self.first_time(&p) } else { p.draft.clone() } };
        let (o, new, online) = (p.o.clone(), p.new, p.online);
        self.focus.focus(window, cx);
        // Only spaces were typed.
        if !new && d == o.event && online.is_none() { return false }
        // It comes back if the question about it is closed without an answer.
        self.cal.asked = Some(p);
        if new { self.cal.pending = Some(d.clone()); self.settle_online(Change::Add(d), online, window, cx) } else { self.change_online(o, d, online, window, cx) }
        cx.notify();
        true
    }
    pub(super) fn leave_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // First what is unfolded, then what was changed, then the event itself.
        if self.fold(true, window, cx) || self.leave_flight(window, cx) { return }
        if self.cal.panel.take_if(|p| p.new || p.changed()).is_none() && self.focus.is_focused(window) { self.cal.chosen = None }
        self.focus.focus(window, cx);
        cx.notify();
    }
    pub(super) fn alter(&mut self, f: impl FnOnce(&mut EventDraft), cx: &mut Context<Self>) { if let Some(p) = &mut self.cal.panel { f(&mut p.draft) } cx.notify() }

    // ------------------------------------------------------------ choices

    pub(super) fn panel_step(&mut self, s: impl FnOnce(&Self, &Panel) -> Step, window: &mut Window, cx: &mut Context<Self>) { if let Some(p) = &self.cal.panel { let s = s(self, p); palette::show(self, s, window, cx) } }
    fn alerts_step(&self, p: &Panel) -> Step {
        let (all_day, has, calendar) = (p.draft.all_day, p.draft.alerts.clone(), p.draft.calendar_id);
        let k = edit::keeps(self.origin_of(calendar));
        let add = move |m: i32| Entry::new("", alert(m, all_day), move |this: &mut Ugot, _: &mut Window, cx: &mut Context<Ugot>| this.alter(|d| if !d.alerts.contains(&m) { if !k.alerts { d.alerts.clear() } d.alerts.push(m); d.alerts.sort_unstable() }, cx));
        let mut entries: Vec<Entry> = words::alerts(&p.draft).into_iter().filter(|m| !has.contains(m) && (k.late || *m >= 0)).map(add).collect();
        let name = self.cal.calendars.iter().find(|k| k.id == calendar).map_or(String::new(), |k| k.name.clone());
        if usual::alerts(&self.store, calendar, all_day) != has { entries.push(Entry::new(t!("Settings"), t!("Begin every new event in {name} with these alerts"), move |this, _, cx| { let r = usual::set_alerts(&this.store, calendar, all_day, &has); this.check(r, cx); cx.notify() }).words("usual default")) }
        Step { title: t!("Alerts").into(), placeholder: if all_day { t!("2 days 18:00, 1 week 9:00…") } else { t!("25 min, 3 hours, 2 days…") }.into(), entries, note: if k.alerts { "" } else { t!("This calendar keeps one alert for each event.") }.into(),
            typed: Some(Rc::new(move |text| match edit::before(text, all_day).filter(|m| k.late || *m >= 0) { Some(m) => vec![add(m)], None => vec![Entry::text(t!("Not a time before it that I understand"))] })), exact: true, ..Default::default() }
    }
    fn calendar_step(&self, p: &Panel) -> Step {
        let now = p.draft.calendar_id;
        let entries = self.cal.calendars.iter().filter(|c| c.writable).map(|c| { let (id, makes) = (c.id, ugot_core::calendar::meetings::of_calendar(c.origin).is_some()); Entry::new("", c.name.clone(), move |this, _, cx| { if let Some(p) = this.cal.panel.as_mut().filter(|p| !makes && p.online == Some(true)) { p.online = None } this.to_calendar(id, cx) }).hint(if id == now { t!("now||what is chosen") } else { "" }) }).collect();
        Step { title: t!("Calendar").into(), placeholder: t!("In which calendar?").into(), entries, ..Default::default() }
    }
    /// Into another calendar, with what that one can keep. A new event begins with its alerts.
    fn to_calendar(&mut self, id: i64, cx: &mut Context<Self>) {
        let (origin, store) = (self.origin_of(id), self.store.clone());
        let Some(p) = &mut self.cal.panel else { return };
        let usual = |k: i64| usual::alerts(&store, k, p.draft.all_day);
        if p.new && p.draft.alerts == usual(p.draft.calendar_id) { p.draft.alerts = usual(id) }
        p.draft.calendar_id = id;
        edit::fit(&mut p.draft, origin);
        cx.notify()
    }
    fn guest_step(&self, p: &Panel) -> Step {
        let (store, has) = (self.store.clone(), p.draft.guests.iter().map(|g| g.email.to_lowercase()).collect::<Vec<_>>());
        let lines = move |text: &str| {
            let mut all = format::people(text);
            for a in store.contacts(text.trim(), 8).unwrap_or_default() { if !all.iter().any(|x| x.email.eq_ignore_ascii_case(&a.email)) { all.push(a) } }
            let lines: Vec<Entry> = all.into_iter().filter(|a| !has.contains(&a.email.to_lowercase())).map(|a| {
                let hint = zones::of(&store, &a.email).map(|z| z.0.name).map_or(a.email.clone(), |z| format!("{} · {z}", a.email));
                Entry::new("", who::clean(a.display()), move |this, _, cx| this.alter(|d| d.guests.push(Guest { email: a.email.clone(), name: a.name.clone(), answer: Answer::Waiting, organizer: false }), cx)).hint(hint)
            }).collect();
            if lines.is_empty() { vec![Entry::text(t!("Type an email address"))] } else { lines }
        };
        Step { title: t!("Add a guest").into(), placeholder: t!("Name or email address").into(), entries: lines(""), only_typed: true, note: t!("Nobody gets mail before you say so.").into(), typed: Some(Rc::new(lines)), ..Default::default() }
    }
    // ------------------------------------------------------------ drawing

    pub(super) fn beside_hours(&self) -> Pixels { if self.cal.is_month() { px(0.) } else { self.clocks() } }
    /// Where the panel leaves the event in sight: beside it, or else above or below its beginning.
    pub(super) fn panel_spot(&self, e: &EventDraft, window: &Window) -> PanelSpot {
        let raw = gpui_kit::px;
        let (a, z, tall) = (self.cal.area.get(), self.cal.zone(), f32::from(window.viewport_size().height));
        let (zoom, w) = (f32::from(px(100.)) / 100., f32::from(a.size.width));
        let wide = (324. * zoom).min(w + f32::from(self.beside_hours()) - 20. * zoom).max(100.);
        let (head, days) = (92. * zoom, self.cal.days as f32);
        let (first, last) = if e.all_day { (whole_day(e.start), whole_day(e.end) - 1) } else { (spot(z, e.start).0, spot(z, (e.end - 1).max(e.start)).0) };
        let month = self.cal.is_month();
        // The part of it that is in sight, from the left edge of the days.
        let (x0, x1, y0, y1) = if month {
            let (week, high) = (week_of(first, first_weekday()), self.cal.week_high());
            let over = last >= week + 7;
            let y = f32::from(a.top()) + ((f64::from(week) - self.cal.left) / 7.) as f32 * high;
            (if over { 0. } else { self.cal.column(first) * w }, if over { w } else { self.cal.column(last) * w + w / 7. }, y, y + high * (1 + (last - week).max(0) / 7) as f32)
        } else {
            let x = |d: i32| ((f64::from(d) - self.cal.left) as f32 / days * w).clamp(0., w);
            let y = f32::from(a.top()) + (spot(z, e.start).1 as f32 / 60. - self.cal.top) * f32::from(px(super::grid::HOUR));
            (x(first), x(last + 1), y, y + 44. * zoom)
        };
        let docked = |left: bool, top: f32| PanelSpot { left, top: raw(top), wide: raw(wide), high: raw((tall - top - 12.).max(60.)), beside: true };
        let left = x0 > w - x1;
        // Whole days have a strip of their own above the hours.
        if (e.all_day || words::long(e)) && !month { return docked(left, f32::from(a.top()).max(head) + 6.) }
        if x0.max(w - x1) >= wide + 16. * zoom { return docked(left, head) }
        // One day is so wide that its events are seen beside the panel.
        if self.cal.days == 1 && w - wide > 180. * zoom { return docked(false, head) }
        let head = if low(window) && !month { 12. } else { head };
        let (above, below) = (y0 - 6. - head, tall - y1 - 18.);
        if below >= above { PanelSpot { beside: false, ..docked(left, y1 + 6.) } } else { PanelSpot { high: raw(above.max(60.)), beside: false, ..docked(left, head) } }
    }

    pub(super) fn panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.cal.panel.as_ref().filter(|_| self.cal.drag.as_ref().is_none_or(|d| !d.moved) && self.cal.writing.is_none())?;
        if p.flying.is_some() { return self.flight_panel(window, cx) }
        let (c, d, z, o) = (cx.theme().colors, &p.draft, self.cal.zone(), &p.o);
        let (a, b) = self.both_clocks(p);
        let may = self.cal.writable(o);
        let at = self.panel_spot(if edit::wrong(d) { &o.event } else { d }, window);
        let k = edit::keeps(self.origin_of(d.calendar_id));
        let row = |icon: IconName| h_flex().items_start().gap_2().child(div().flex_none().h(px(24.)).flex().items_center().child(Icon::new(icon).xsmall().text_color(c.muted_foreground)));
        let link = |id: &'static str, label: String, cx: &mut Context<Self>, run: fn(&mut Self, &mut Window, &mut Context<Self>)| div().id(id).role(Role::Button).aria_label(label.clone()).test_support().min_w_0().max_w_full().px(px(5.)).ml(px(-5.)).min_h(px(24.)).flex().items_center().rounded(px(4.)).child(div().min_w_0().child(label))
            .when(may, |d| d.cursor_pointer().focusable().tab_index(0).focus_visible(|s| s.bg(c.muted).border_1().border_color(c.ring)).hover(|s| s.bg(c.muted)).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))));
        let small = |t: String| div().min_w_0().text_size(px(12.)).text_color(c.muted_foreground).child(t);

        // The clocks beside the hours, and those of the guests, once each.
        // The fields go by the clocks of the event, so the one that the days go by is said as well where it is another.
        let same = |x: &Zone| x.offset(d.start) == a.offset(d.start) && x.offset(d.end) == b.offset(d.end);
        let mut others: Vec<(Zone, Vec<String>)> = self.cal.zones.iter().map(|z| (z.clone(), vec![])).collect();
        for (z, names) in &p.far { match others.iter_mut().find(|o| o.0.offset(d.start) == z.offset(d.start)) { Some(o) => o.1.extend(names.iter().cloned()), None => others.push((z.clone(), names.clone())) } }
        let there: Vec<Div> = others.iter().filter(|o| !d.all_day && !edit::wrong(d) && !same(&o.0)).map(|(o, names)| small(if names.is_empty() && o.offset(d.start) == zones::here(d.start) { t!("{} {}||time, place", span(o, d.start, d.end), o.place()) } else if names.is_empty() { span_there(o, d.start, d.end) } else { t!("{} for {}||a time elsewhere, names", span_there(o, d.start, d.end), names.join(", ")) })).collect();
        let when = if may { self.when_rows(p, cx).children(there) } else { v_flex().flex_1().min_w_0().child(div().min_h(px(24.)).flex().items_center().child(if d.all_day { span_of_days(d.start, d.end) } else { span(z, d.start, d.end) })).children(there) };
        let rule = self.rule_now(p);
        let repeats = (may || !rule.is_empty()).then(|| words::rule_name(&rule, d));
        let guests: Vec<AnyElement> = d.guests.iter().enumerate().map(|(i, g)| {
            let me = who::is_me(&g.email, &self.accounts);
            let name = if me { t!("You").to_string() } else { guest_name(g) };
            let state = if g.organizer { t!("host||of an event") } else { answered(g.answer) };
            let theirs = zones::of(&self.store, &g.email).filter(|x| !me && !d.all_day && x.0.offset(d.start) != z.offset(d.start)).map(|x| { let t = x.0.clock(d.start); (zones::night(t), if zones::night(t) { t!("{} there, at night||a clock", format::hour(t)) } else { t!("{} there||a clock", format::hour(t)) }) });
            let asleep = theirs.as_ref().is_some_and(|t| t.0);
            let state = theirs.map_or(state.to_string(), |t| format!("{state} · {}", t.1));
            h_flex().id(("guest", i)).role(Role::ListItem).aria_label(format!("{name}, {state}")).test_support().items_start().gap_2().min_h(px(24.)).group("guest")
                // Beside the name, not beside both lines.
                .child(div().flex_none().h(px(18.)).flex().items_center().child(div().size(px(7.)).rounded_full().map(|x| match g.answer { _ if g.organizer => x.bg(c.link), Answer::Yes => x.bg(gpui_kit::green()), Answer::No => x.bg(c.danger), Answer::Maybe => x.bg(c.warning), Answer::Waiting => x.border_1().border_color(c.muted_foreground) })))
                .child(div().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(small(state).truncate().when(asleep, |x| x.text_color(c.warning))))
                .when(may && !me && !g.organizer, |x| { let email = g.email.clone(); x.child(Button::new(("guest-off", i)).ghost().xsmall().icon(IconName::X).accessibility_label(t!("Take {name} off")).on_click(cx.listener(move |this, _, _, cx| this.alter(|d| d.guests.retain(|g| g.email != email), cx)))) }).into_any_element()
        }).collect();
        let calendar = self.cal.calendars.iter().find(|k| k.id == d.calendar_id);
        let alerts: Vec<Div> = d.alerts.iter().map(|m| {
            let (m, said) = (*m, alert(*m, d.all_day));
            h_flex().min_h(px(24.)).child(div().flex_1().min_w_0().truncate().child(said.clone())).when(may, |x| x.child(Button::new(SharedString::from(format!("alert-off-{m}"))).ghost().xsmall().icon(IconName::X).accessibility_label(t!("Take {said} off")).on_click(cx.listener(move |this, _, _, cx| this.alter(|d| d.alerts.retain(|x| *x != m), cx)))))
        }).collect();
        let own = d.color;
        let dot = |id: SharedString, name: &'static str, color: u32, on: bool, set: Option<u32>, cx: &mut Context<Self>| div().id(id).role(Role::RadioButton).aria_label(name).aria_toggled(if on { Toggled::True } else { Toggled::False }).test_support().size(px(18.)).rounded_full().flex().items_center().justify_center().border_2().border_color(if on { Hsla::from(rgb(color)) } else { transparent_black() }).cursor_pointer().focusable().tab_index(0).focus_visible(|s| s.border_color(c.ring))
            .child(div().size(px(11.)).rounded_full().bg(rgb(color))).tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx)).on_click(cx.listener(move |this, _, _, cx| this.alter(|d| d.color = set, cx)));
        let colors = (may && k.color).then(|| {
            let plain = calendar.map_or(0x4A90E2, |k| k.color);
            h_flex().flex_1().min_w_0().min_h(px(24.)).flex_wrap().gap(px(3.)).child(dot("color-none".into(), t!("The color of the calendar"), plain, own.is_none(), None, cx)).child(div().w(px(1.)).h(px(12.)).bg(c.border))
                .children(edit::palette(self.origin_of(d.calendar_id)).iter().enumerate().map(|(i, (name, color))| dot(format!("color-{i}").into(), ugot_core::lang::tr(name), *color, own == Some(*color), Some(*color), cx)))
        });
        let join = o.join.clone().or_else(|| self.store.way_in(&o.event));
        let meeting = self.meeting_row(p, cx);
        // The answer goes out as an answer to the mail that asked.
        let invited = o.answer.map(|now| {
            let so = || div().text_color(c.muted_foreground).child(words::own_answer(now));
            let v = v_flex().id("event-answer").gap_1();
            match &p.mail {
                None => v.child(so()),
                Some(Err(why)) => v.child(so()).child(small(why.clone())),
                Some(Ok(i)) if matches!(i.state, InvitationState::Known | InvitationState::Old) => {
                    let host = i.organizer.as_ref().map_or_else(String::new, guest_name);
                    let all = i.original_start.is_none() && !d.repeats.is_empty();
                    v.child(h_flex().flex_wrap().gap_1().children([(Answer::Yes, "answer-yes", t!("Yes")), (Answer::Maybe, "answer-maybe", t!("Maybe")), (Answer::No, "answer-no", t!("No||an answer"))].map(|(a, id, label)| {
                        let i = i.clone();
                        Button::new(id).small().map(|b| if now == a { b.primary() } else { b.outline() }).disabled(p.answered).label(label).accessibility_label(if now == a { t!("{}, your answer", label) } else { t!("Answer {}, mails {host}", label) })
                            .on_click(cx.listener(move |this, _, _, cx| { let Some(p) = this.cal.panel.as_mut().filter(|p| !p.answered) else { return }; p.answered = true; let o = p.o.clone(); this.answer_event(&o, i.clone(), a, cx) }))
                    }))).child(small(if all { t!("{host} gets a mail with your answer. It counts for every time this takes place.") } else { t!("{host} gets a mail with your answer.") }))
                }
                Some(Ok(i)) => { let id = i.message_id; v.child(so()).child(small(t!("The organizer has changed this event or called it off. Look at the mail before you answer.").into()))
                    .child(Button::new("answer-mail").small().outline().label(t!("Open the mail")).on_click(cx.listener(move |this, _, window, cx| { let m = this.store.message(id); if let Some(Some(m)) = this.check(m, cx) { this.show_mail(m.thread_id, window, cx) } }))) }
            }
        });

        let top = h_flex().flex_none().px_3().pt_3().pb_1().gap_1().child(div().flex_none().w(px(4.)).h(px(20.)).rounded_full().bg(self.cal.tone_of(d).bar))
                .child(div().flex_1().min_w_0().map(|x| if may { x.child(Input::new(&p.title).appearance(false).text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).aria_label(t!("Title"))) } else { x.pl_2().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(named(&d.title)) }))
                .when(may && !p.new, |x| x.child(Button::new("event-delete").ghost().xsmall().icon(IconName::Trash).accessibility_label(t!("Delete")).tooltip(crate::keys::tip(t!("Delete"), &crate::keys::id(Cmd::CalDelete))).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::CalDelete, window, cx)))))
                .child(Button::new("event-close").ghost().xsmall().icon(IconName::X).accessibility_label(t!("Close")).on_click(cx.listener(|this, _, window, cx| { this.cal.panel = None; this.cal.chosen = None; this.focus.focus(window, cx); cx.notify() })));
        // What is rarely changed stands behind one line, unless it is not as usual.
        let more = may && (p.more || d.free || d.private || d.color.is_some());
        let body = v_flex().id("event-body").test_support().flex_initial().min_h_0().overflow_y_scroll().px_3().pb_2().gap(px(7.))
            .children(join.map(|url| Button::new("event-join").primary().small().icon(IconName::Video).label(t!("Join the call")).on_click(move |_, _, cx| cx.open_url(&url))))
            .children(invited).children(self.flight_hint(p, cx))
            .child(row(IconName::Clock).child(when))
            .children(repeats.map(|r| row(IconName::Repeat).child(v_flex().flex_1().min_w_0().gap_1().child(link("event-repeats", r, cx, |this, window, cx| this.unfold_repeats(window, cx))).children(p.numbers.as_ref().filter(|_| may).map(|n| self.repeat_rows(p, n, cx))))))
            .when(may || !d.place.is_empty(), |x| x.child(row(IconName::MapPin).child(div().flex_1().min_w_0().ml(px(-5.)).map(|x| if may { x.child(Input::new(&p.place).appearance(false).xsmall().px(px(5.)).text_size(px(13.)).aria_label(t!("Place"))) } else { x.pl(px(5.)).child(d.place.clone()) }))))
            .children(meeting)
            .when(may || !guests.is_empty(), |x| x.child(row(IconName::Users).child(v_flex().flex_1().min_w_0().children(guests).when(may, |x| x.child(link("event-guest", t!("Add a guest").into(), cx, |this, window, cx| this.panel_step(Self::guest_step, window, cx)).text_color(c.muted_foreground))))))
            .when(may || !alerts.is_empty(), |x| x.child(row(IconName::Bell).child(v_flex().flex_1().min_w_0().children(alerts).when(may, |x| x.child(link("event-alerts", t!("Add an alert").into(), cx, |this, window, cx| this.panel_step(Self::alerts_step, window, cx)).text_color(c.muted_foreground))))))
            .when(may || !d.notes.is_empty(), |x| x.child(row(IconName::FileText).child(div().flex_1().min_w_0().ml(px(-5.)).map(|x| if may { x.child(Textarea::new(&p.notes).appearance(false).xsmall().px(px(1.)).text_size(px(13.)).aria_label(t!("Notes"))) } else { x.pl(px(5.)).child(d.notes.clone()) }))))
            .child(row(IconName::CalendarDays).child(link("event-calendar", calendar.map_or(String::new(), |k| k.name.clone()), cx, |this, window, cx| this.panel_step(Self::calendar_step, window, cx))).when(!may, |x| x.child(small(t!("only to read").into()).pt(px(4.)))))
            .when(!more && may, |x| x.child(row(IconName::Ellipsis).child(link("event-more", if k.color && k.private { t!("Color, busy, private") } else { t!("Busy or free") }.into(), cx, |this, _, cx| { if let Some(p) = &mut this.cal.panel { p.more = true } cx.notify() }).text_color(c.muted_foreground))))
            .when(more, |x| x.children(colors.map(|x| row(IconName::Palette).child(x)))
            .when(may, |x| x.child(row(if d.free { IconName::EyeOff } else { IconName::Eye }).child(link("event-free", if d.free { t!("Others see you as free").into() } else { t!("Others see you as busy").into() }, cx, |this, _, cx| this.alter(|d| d.free = !d.free, cx)))))
            .when(may && k.private, |x| x.child(row(IconName::Lock).child(h_flex().min_h(px(24.)).child(Switch::new("event-private").small().checked(d.private).label(t!("Private||an event")).on_click(cx.listener(|this, on: &bool, _, cx| { let on = *on; this.alter(|d| d.private = on, cx) })))))));
        // Always in sight, however long the rest is.
        let foot = (may && (p.new || p.changed())).then(|| h_flex().flex_none().px_3().py_2().gap_2().border_t_1().border_color(c.border).child(Button::new("event-save").primary().small().label(t!("Save")).disabled(edit::wrong(d)).on_click(cx.listener(|this, _, window, cx| { this.save_panel(window, cx); })))
            .child(Button::new("event-discard").ghost().small().label(if p.new { t!("Cancel") } else { t!("Discard") }).on_click(cx.listener(|this, _, window, cx| { this.cal.panel = None; this.focus.focus(window, cx); cx.notify() }))));
        Some(deferred(v_flex().id("event-panel").test_support().role(Role::Group).aria_label(if p.new { t!("New event") } else { t!("About this event") }).key_context("NamingEvent").on_action(cx.listener(|this, _: &Forget, window, cx| this.leave_panel(window, cx))).occlude()
            .absolute().top(at.top).map(|x| if at.left { x.left(self.beside_hours() + px(8.)) } else { x.right(px(12.)) }).w(at.wide).max_h(at.high).rounded_lg().shadow_lg().border_1().border_color(c.border).bg(c.background).text_size(px(13.))
            // Beside a list it is closed, and nothing else happens.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| { cx.stop_propagation(); this.fold(false, window, cx); }))
            .child(top).child(body).children(foot))
            .with_priority(1).into_any_element())
    }
}
