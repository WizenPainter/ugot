//! All about the chosen event, changed in place. What is changed is kept together: one question about repeats and guests, one step of undo.

use super::*;
use crate::theme::px;
use crate::who;
use chrono::Datelike;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{Answer, Guest, Invitation, InvitationState};

pub(super) struct Panel {
    o: Occurrence,
    pub draft: EventDraft,
    title: Entity<InputState>, place: Entity<InputState>, notes: Entity<TextareaState>,
    /// The time while it is typed, and what it came to.
    time: Option<(Entity<InputState>, Vec<typed::Typed>, Subscription)>,
    /// The mail that invited the user, or why it cannot be answered. None until it was looked up.
    mail: Option<Result<Invitation, String>>, answered: bool, _look: Option<Task<()>>,
    /// The clocks of the guests, looked up again when others are invited.
    pub far: Vec<(Zone, Vec<String>)>, asked: Option<Vec<String>>,
    _subs: Vec<Subscription>,
}
impl Panel {
    pub fn changed(&self) -> bool { self.draft != self.o.event }
    pub fn moved(&self) -> bool { (self.draft.start, self.draft.end, self.draft.all_day) != (self.o.event.start, self.o.event.end, self.o.event.all_day) }
}

const DAY_CODES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
/// How it repeats, in words. What Ugot cannot say in a few is called a rule of its own.
fn repeats(rule: &str, day: i32) -> String {
    let d = date(day);
    let part = |k: &str| rule.split(';').find_map(|p| p.strip_prefix(k)).unwrap_or_default();
    let (every, days) = (part("INTERVAL=").parse::<u32>().unwrap_or(1), part("BYDAY="));
    let name = |i: usize| format::write_there(date(week_of(day, Weekday::Mon) + i as i32).and_time(Default::default()), format::WEEKDAY);
    let own = ["BYSETPOS=", "BYYEARDAY=", "BYWEEKNO=", "BYHOUR="].iter().any(|k| !part(k).is_empty());
    let said = match (part("FREQ="), every) {
        _ if own => None,
        ("DAILY", 1) if days.is_empty() => Some(t!("Every day").to_string()),
        ("DAILY", n) if days.is_empty() => Some(n!(n, "Every {n} day", "Every {n} days")),
        ("WEEKLY", 1) if days == "MO,TU,WE,TH,FR" => Some(t!("Every weekday").into()),
        ("WEEKLY", n) => {
            let on = if days.is_empty() { name(d.weekday().num_days_from_monday() as usize) } else { days.split(',').filter_map(|c| DAY_CODES.iter().position(|d| *d == c)).map(name).collect::<Vec<_>>().join(", ") };
            Some(if n == 1 { t!("Every week on {on}") } else { n!(n, "Every {n} week on {on}", "Every {n} weeks on {on}") })
        }
        ("MONTHLY", n) if days.is_empty() => { let on = d.day(); Some(if n == 1 { t!("Every month on day {on}") } else { n!(n, "Every {n} month on day {on}", "Every {n} months on day {on}") }) }
        ("YEARLY", 1) if days.is_empty() => Some(t!("Every year").into()),
        _ => None,
    };
    let said = said.unwrap_or_else(|| t!("By a rule of its own").into());
    let until = part("UNTIL=");
    match (chrono::NaiveDate::parse_from_str(until.get(..8).unwrap_or_default(), "%Y%m%d"), part("COUNT=").parse::<usize>()) {
        (Ok(t), _) => t!("{said}, until {}||repeats, a date", format::write_there(t.and_time(Default::default()), format::LONG_DAY)),
        (_, Ok(n)) => format!("{said}, {}", n!(n, "{n} time", "{n} times")),
        _ => said,
    }
}
/// Minutes before the start; for a whole day, before its midnight.
fn alert(m: i32, all_day: bool) -> String {
    match (all_day, m) {
        (true, -540) => t!("On the day at 9:00").into(), (true, 900) => t!("The day before at 9:00").into(),
        (_, 0) => t!("When it begins").into(),
        (_, m) if m > 0 && m % 1440 == 0 => n!(i64::from(m) / 1440, "{n} day before", "{n} days before"),
        (_, m) if m > 0 && m % 60 == 0 => n!(i64::from(m) / 60, "{n} hour before", "{n} hours before"),
        (_, m) => n!(i64::from(m), "{n} minute before", "{n} minutes before"),
    }
}
fn answered(a: Answer) -> &'static str { match a { Answer::Yes => t!("comes||a guest"), Answer::Maybe => t!("maybe||a guest"), Answer::No => t!("does not come||a guest"), Answer::Waiting => t!("no answer yet||a guest") } }

struct PanelSpot { left: bool, top: Pixels, wide: Pixels, high: Pixels, /// Not over the same days.
    beside: bool }

impl Ugot {
    /// The panel follows the chosen event, and what is new about it unless the user is changing it.
    pub(super) fn fit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_panel(window, cx);
        let Some(p) = &mut self.cal.panel else { return };
        let emails: Vec<String> = p.draft.guests.iter().filter(|g| !who::is_me(&g.email, &self.accounts)).map(|g| g.email.clone()).collect();
        if p.asked.as_ref() == Some(&emails) { return }
        p.far.clear();
        for g in p.draft.guests.iter().filter(|g| emails.contains(&g.email)) {
            let Some((z, _)) = zones::of(&self.store, &g.email) else { continue };
            let name = who::clean(if g.name.is_empty() { &g.email } else { &g.name }).split(' ').next().unwrap_or_default().to_string();
            match p.far.iter_mut().find(|o| o.0.offset(p.draft.start) == z.offset(p.draft.start)) { Some(o) => o.1.push(name), None => p.far.push((z, vec![name])) }
        }
        p.asked = Some(emails);
    }
    fn fill_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.cal.chosen() else { self.cal.panel = None; return };
        if self.cal.panel.as_ref().is_some_and(|p| p.o == *o || p.changed() && (p.o.event_id, p.o.original_start) == (o.event_id, o.original_start)) { return }
        let o = o.clone();
        let field = |text: &str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text.to_string()));
        let (title, place) = (field(&o.event.title, t!("(no title)"), window, cx), field(&o.event.place, t!("Place or link of a call"), window, cx));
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
        // Where it has no room beside the event it stands below its beginning.
        if !self.cal.is_month() && !o.event.all_day && !self.panel_spot(&o, window).beside { self.cal.top = (spot(self.cal.zone(), o.event.start).1 as f32 / 60. - 0.2).max(0.) }
        let look = o.answer.is_some().then(|| { let (store, id, start) = (self.store.clone(), o.event_id, o.original_start); cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move { store.event_invitation(id, Some(start)).map_err(|e| e.to_string()) }).await;
            let _ = this.update(cx, |this, cx| if let Some(p) = this.cal.panel.as_mut().filter(|p| (p.o.event_id, p.o.original_start) == (id, start)) { p.mail = Some(r); cx.notify() });
        }) });
        self.cal.panel = Some(Panel { draft: o.event.clone(), o, title, place, notes, time: None, mail: None, answered: false, _look: look, far: vec![], asked: None, _subs: subs });
    }
    /// The first field of it, with all its words selected.
    pub(super) fn edit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fit_panel(window, cx);
        if let Some(p) = &self.cal.panel { p.title.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx) }) }
    }
    /// True when there was something to keep. The question may still be open then.
    pub(super) fn save_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.cal.panel.take_if(|p| p.changed()) else { if self.cal.panel.is_some() { self.focus.focus(window, cx) } return false };
        self.focus.focus(window, cx);
        self.change_event(p.o, EventDraft { title: p.draft.title.trim().into(), ..p.draft }, window, cx);
        cx.notify();
        true
    }
    pub(super) fn leave_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // First what was typed, then the event itself.
        let typing = self.cal.panel.as_ref().is_some_and(|p| p.time.is_some());
        if typing { if let Some(p) = &mut self.cal.panel { p.time = None } } else if self.cal.panel.take_if(|p| p.changed()).is_none() && self.focus.is_focused(window) { self.cal.chosen = None }
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn alter(&mut self, f: impl FnOnce(&mut EventDraft), cx: &mut Context<Self>) { if let Some(p) = &mut self.cal.panel { f(&mut p.draft) } cx.notify() }

    // ------------------------------------------------------------ choices

    fn panel_step(&mut self, s: impl FnOnce(&Self, &Panel) -> Step, window: &mut Window, cx: &mut Context<Self>) { if let Some(p) = &self.cal.panel { let s = s(self, p); palette::show(self, s, window, cx) } }
    fn repeats_step(&self, p: &Panel) -> Step {
        let day = if p.draft.all_day { whole_day(p.draft.start) } else { spot(&self.zone_of(&p.draft), p.draft.start).0 };
        let code = DAY_CODES[date(day).weekday().num_days_from_monday() as usize];
        let mut rules = vec![String::new(), "FREQ=DAILY".into(), "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR".into(), format!("FREQ=WEEKLY;BYDAY={code}"), format!("FREQ=WEEKLY;INTERVAL=2;BYDAY={code}"), format!("FREQ=MONTHLY;BYMONTHDAY={}", date(day).day()), "FREQ=YEARLY".into()];
        if !rules.contains(&p.draft.repeats) { rules.insert(1, p.draft.repeats.clone()) }
        let at = rules.iter().position(|r| *r == p.draft.repeats).unwrap_or(0);
        let entries = rules.into_iter().map(|r| Entry::new("", if r.is_empty() { t!("Does not repeat").into() } else { repeats(&r, day) }, move |this, _, cx| this.alter(|d| d.repeats = r.clone(), cx))).collect();
        Step { title: t!("Repeats").into(), placeholder: t!("How often?").into(), entries, at, ..Default::default() }
    }
    fn alerts_step(&self, p: &Panel) -> Step {
        let (all_day, has) = (p.draft.all_day, p.draft.alerts.clone());
        let mut all = if all_day { vec![-540, 900, 1440, 10080] } else { vec![0, 5, 10, 15, 30, 60, 120, 1440] };
        for m in &has { if !all.contains(m) { all.push(*m) } }
        let entries = all.into_iter().map(|m| Entry::new("", alert(m, all_day), move |this, _, cx| this.alter(|d| if d.alerts.contains(&m) { d.alerts.retain(|x| *x != m) } else { d.alerts.push(m); d.alerts.sort_unstable() }, cx)).hint(if has.contains(&m) { t!("take off||an alert") } else { "" })).collect();
        Step { title: t!("Alerts").into(), placeholder: t!("When should Ugot tell you?").into(), entries, ..Default::default() }
    }
    fn calendar_step(&self, p: &Panel) -> Step {
        let now = p.draft.calendar_id;
        let entries = self.cal.calendars.iter().filter(|c| c.writable).map(|c| { let id = c.id; Entry::new("", c.name.clone(), move |this, _, cx| this.alter(|d| d.calendar_id = id, cx)).hint(if id == now { t!("now||what is chosen") } else { "" }) }).collect();
        Step { title: t!("Calendar").into(), placeholder: t!("In which calendar?").into(), entries, ..Default::default() }
    }
    fn event_zone_step(&self, p: &Panel) -> Step {
        let (at, mut all) = (p.draft.start, vec![Zone::here()]);
        for z in &self.cal.zones { if !all.iter().any(|x| x.id == z.id) { all.push(z.clone()) } }
        let line = move |z: Zone| { let hint = z.clock(at).format("%H:%M").to_string(); Entry::new("", z.name.clone(), move |this, _, cx| this.alter(|d| d.zone = z.id.clone(), cx)).hint(hint) };
        Step { title: t!("Time zone").into(), placeholder: t!("City or country").into(), entries: all.into_iter().map(line).collect(), only_typed: true, note: t!("It keeps its hour there when the clocks change.").into(),
            typed: Some(Rc::new(move |text| { let f: Vec<Entry> = zones::find(&zones::plain(text)).zones.into_iter().filter(|z| !z.id.is_empty()).map(line).collect(); if f.is_empty() { vec![Entry::text(t!("No place I know. Try the largest city nearby."))] } else { f } })), ..Default::default() }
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
    fn zone_of(&self, d: &EventDraft) -> Zone { Zone::by_id(&d.zone).unwrap_or_else(Zone::here) }

    fn type_time(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("3pm, fri 9:30 for 45 min, 24 dec…")));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, f, e: &InputEvent, window, cx| {
            let text = f.read(cx).value().to_string();
            let z = this.cal.zone().clone();
            let Some(p) = &mut this.cal.panel else { return };
            match e {
                InputEvent::Change => {
                    let (start, end) = if p.o.event.all_day { let s = moment(&z, whole_day(p.o.event.start), 540); (s, s + 3_600_000) } else { (p.o.event.start, p.o.event.end) };
                    let read = if text.trim().is_empty() { vec![] } else { typed::change(&text, now_ms(), start, end, &z, first_weekday()) };
                    let new = read.iter().find(|t| t.title.is_empty());
                    (p.draft.start, p.draft.end, p.draft.all_day) = new.map_or((p.o.event.start, p.o.event.end, p.o.event.all_day), |t| (t.start, t.end, t.all_day));
                    if let Some(z) = new.and_then(|t| t.zone.as_ref()).filter(|z| !z.id.is_empty()) { p.draft.zone = z.id.clone() }
                    if let Some(t) = &mut p.time { t.1 = read }
                    let d = p.draft.clone();
                    this.cal.show_event(&d, cx);
                }
                InputEvent::PressEnter { .. } => { if p.time.as_ref().is_some_and(|t| t.1.iter().any(|t| t.title.is_empty())) { p.time = None; this.save_panel(window, cx); } }
                _ => {}
            }
            cx.notify()
        });
        if let Some(p) = &mut self.cal.panel { p.time = Some((input, vec![], sub)) }
        cx.notify();
    }

    // ------------------------------------------------------------ drawing

    fn beside_hours(&self) -> Pixels { if self.cal.is_month() { px(0.) } else { self.clocks() } }
    /// Where the panel leaves the event in sight: beside it, or else above or below its beginning.
    fn panel_spot(&self, o: &Occurrence, window: &Window) -> PanelSpot {
        let raw = gpui_kit::px;
        let (a, z, tall) = (self.cal.area.get(), self.cal.zone(), f32::from(window.viewport_size().height));
        let (zoom, w, e) = (f32::from(px(100.)) / 100., f32::from(a.size.width), &o.event);
        let wide = (308. * zoom).min(w + f32::from(self.beside_hours()) - 20. * zoom).max(100.);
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
        if e.all_day && !month { return docked(left, f32::from(a.top()).max(head) + 6.) }
        if x0.max(w - x1) >= wide + 16. * zoom { return docked(left, head) }
        // One day is so wide that its events are seen beside the panel.
        if self.cal.days == 1 && w - wide > 180. * zoom { return docked(false, head) }
        let (above, below) = (y0 - 6. - head, tall - y1 - 18.);
        if below >= above { PanelSpot { beside: false, ..docked(left, y1 + 6.) } } else { PanelSpot { high: raw(above.max(60.)), beside: false, ..docked(left, head) } }
    }

    pub(super) fn panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.cal.panel.as_ref().filter(|_| self.cal.drag.as_ref().is_none_or(|d| !d.moved) && self.cal.naming.is_none() && self.cal.writing.is_none())?;
        let (c, d, z, o) = (cx.theme().colors, &p.draft, self.cal.zone(), &p.o);
        let may = self.cal.writable(o);
        let day = if o.event.all_day { whole_day(o.event.start) } else { spot(z, o.event.start).0 };
        let at = self.panel_spot(&p.o, window);
        let row = |icon: IconName| h_flex().items_start().gap_2().child(div().flex_none().h(px(24.)).flex().items_center().child(Icon::new(icon).xsmall().text_color(c.muted_foreground)));
        let link = |id: &'static str, label: String, cx: &mut Context<Self>, run: fn(&mut Self, &mut Window, &mut Context<Self>)| div().id(id).role(Role::Button).aria_label(label.clone()).test_support().min_w_0().max_w_full().px(px(5.)).ml(px(-5.)).min_h(px(24.)).flex().items_center().rounded(px(4.)).child(div().min_w_0().child(label))
            .when(may, |d| d.cursor_pointer().focusable().tab_index(0).focus_visible(|s| s.bg(c.muted).border_1().border_color(c.ring)).hover(|s| s.bg(c.muted)).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))));
        let small = |t: String| div().min_w_0().text_size(px(12.)).text_color(c.muted_foreground).child(t);

        // The clocks beside the hours, and those of the guests, once each.
        let mut others: Vec<(Zone, Vec<String>)> = self.cal.zones.iter().skip(1).map(|z| (z.clone(), vec![])).collect();
        for (z, names) in &p.far { match others.iter_mut().find(|o| o.0.offset(d.start) == z.offset(d.start)) { Some(o) => o.1.extend(names.iter().cloned()), None => others.push((z.clone(), names.clone())) } }
        let there: Vec<Div> = others.iter().filter(|o| !d.all_day && o.0.offset(d.start) != z.offset(d.start)).map(|(o, names)| small(if names.is_empty() { span_there(o, d.start, d.end) } else { t!("{} for {}||a time elsewhere, names", span_there(o, d.start, d.end), names.join(", ")) })).collect();
        let time = v_flex().flex_1().min_w_0().child(match &p.time {
            Some((input, ..)) => Input::new(input).small().aria_label(t!("When?")).into_any_element(),
            None => link("event-time", if d.all_day { span_of_days(d.start, d.end) } else { span(z, d.start, d.end) }, cx, |this, window, cx| this.type_time(window, cx)).into_any_element(),
        }).when(p.time.is_some(), |x| x.child(small(match &p.time { Some((i, read, _)) if !i.read(cx).value().trim().is_empty() && !read.iter().any(|t| t.title.is_empty()) => t!("Not a time I understand yet").into(), _ => if d.all_day { span_of_days(d.start, d.end) } else { span(z, d.start, d.end) } }))).children(there);
        let zone = (!d.all_day).then(|| self.zone_of(d)).filter(|x| may || x.offset(d.start) != z.offset(d.start));
        let rule = (!d.repeats.is_empty()).then(|| repeats(&d.repeats, day)).or(may.then(|| t!("Does not repeat").into()));

        let guests: Vec<AnyElement> = d.guests.iter().enumerate().map(|(i, g)| {
            let me = who::is_me(&g.email, &self.accounts);
            let name = if me { t!("You").to_string() } else if g.name.trim().is_empty() { g.email.clone() } else { who::clean(&g.name) };
            let state = if g.organizer { t!("host||of an event") } else { answered(g.answer) };
            let theirs = zones::of(&self.store, &g.email).filter(|x| !me && !d.all_day && x.0.offset(d.start) != z.offset(d.start)).map(|x| { let t = x.0.clock(d.start); if zones::night(t) { t!("{} there, at night||a clock", t.format("%H:%M")) } else { t!("{} there||a clock", t.format("%H:%M")) } });
            let state = theirs.map_or(state.to_string(), |t| format!("{state} · {t}"));
            h_flex().id(("guest", i)).role(Role::ListItem).aria_label(format!("{name}, {state}")).test_support().items_start().gap_2().min_h(px(24.)).group("guest")
                // Beside the name, not beside both lines.
                .child(div().flex_none().h(px(18.)).flex().items_center().child(div().size(px(7.)).rounded_full().map(|x| match g.answer { _ if g.organizer => x.bg(c.link), Answer::Yes => x.bg(gpui_kit::green()), Answer::No => x.bg(c.danger), Answer::Maybe => x.bg(c.warning), Answer::Waiting => x.border_1().border_color(c.muted_foreground) })))
                .child(div().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(small(state).truncate()))
                .when(may && !me && !g.organizer, |x| { let email = g.email.clone(); x.child(Button::new(("guest-off", i)).ghost().xsmall().icon(IconName::X).accessibility_label(t!("Take {name} off")).on_click(cx.listener(move |this, _, _, cx| this.alter(|d| d.guests.retain(|g| g.email != email), cx)))) }).into_any_element()
        }).collect();
        let calendar = self.cal.calendars.iter().find(|k| k.id == d.calendar_id);
        let alerts = if d.alerts.is_empty() { t!("No alert").to_string() } else { d.alerts.iter().map(|m| alert(*m, d.all_day)).collect::<Vec<_>>().join(", ") };
        let join = o.join.clone();
        // The answer goes out as an answer to the mail that asked.
        let invited = o.answer.map(|now| {
            let so = || div().text_color(c.muted_foreground).child(match now { Answer::Yes => t!("You said that you come"), Answer::Maybe => t!("You said maybe"), Answer::No => t!("You said no"), Answer::Waiting => t!("Not answered yet") });
            let v = v_flex().id("event-answer").gap_1();
            match &p.mail {
                None => v.child(so()),
                Some(Err(why)) => v.child(so()).child(small(why.clone())),
                Some(Ok(i)) if matches!(i.state, InvitationState::Known | InvitationState::Old) => {
                    let host = i.organizer.as_ref().map_or_else(String::new, super::invite::name);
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

        Some(deferred(v_flex().id("event-panel").test_support().role(Role::Group).aria_label(t!("About this event")).key_context("NamingEvent").on_action(cx.listener(|this, _: &Forget, window, cx| this.leave_panel(window, cx))).occlude()
            .absolute().top(at.top).map(|x| if at.left { x.left(self.beside_hours() + px(8.)) } else { x.right(px(12.)) }).w(at.wide).max_h(at.high).overflow_y_scroll().p_3().gap(px(7.)).rounded_lg().shadow_lg().border_1().border_color(c.border).bg(c.background).text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(h_flex().gap_1().child(div().flex_none().w(px(4.)).h(px(20.)).rounded_full().bg(self.cal.tone(d.calendar_id).bar))
                .child(div().flex_1().min_w_0().map(|x| if may { x.child(Input::new(&p.title).appearance(false).text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).aria_label(t!("Title"))) } else { x.pl_2().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(named(&d.title)) }))
                .when(may, |x| x.child(Button::new("event-delete").ghost().xsmall().icon(IconName::Trash).accessibility_label(t!("Delete")).tooltip(crate::keys::tip(t!("Delete"), &crate::keys::id(Cmd::CalDelete))).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::CalDelete, window, cx)))))
                .child(Button::new("event-close").ghost().xsmall().icon(IconName::X).accessibility_label(t!("Close")).on_click(cx.listener(|this, _, window, cx| { this.cal.panel = None; this.cal.chosen = None; this.focus.focus(window, cx); cx.notify() }))))
            .children(join.map(|url| Button::new("event-join").primary().small().icon(IconName::Video).label(t!("Join the call")).on_click(move |_, _, cx| cx.open_url(&url))))
            .children(invited)
            .child(row(IconName::Clock).child(time))
            .children(zone.map(|x| row(IconName::Globe).child(link("event-zone", x.name.clone(), cx, |this, window, cx| this.panel_step(Self::event_zone_step, window, cx)))))
            .children(rule.map(|r| row(IconName::Repeat).child(link("event-repeats", r, cx, |this, window, cx| this.panel_step(Self::repeats_step, window, cx)))))
            .when(may || !d.place.is_empty(), |x| x.child(row(IconName::MapPin).child(div().flex_1().min_w_0().ml(px(-5.)).map(|x| if may { x.child(Input::new(&p.place).appearance(false).xsmall().px(px(5.)).text_size(px(13.)).aria_label(t!("Place"))) } else { x.pl(px(5.)).child(d.place.clone()) }))))
            .when(may || !guests.is_empty(), |x| x.child(row(IconName::Users).child(v_flex().flex_1().min_w_0().children(guests).when(may, |x| x.child(link("event-guest", t!("Add a guest").into(), cx, |this, window, cx| this.panel_step(Self::guest_step, window, cx)).text_color(c.muted_foreground))))))
            .when(may || !d.notes.is_empty(), |x| x.child(row(IconName::FileText).child(div().flex_1().min_w_0().ml(px(-5.)).map(|x| if may { x.child(Textarea::new(&p.notes).appearance(false).xsmall().px(px(1.)).text_size(px(13.)).aria_label(t!("Notes"))) } else { x.pl(px(5.)).child(d.notes.clone()) }))))
            .child(row(IconName::CalendarDays).child(link("event-calendar", calendar.map_or(String::new(), |k| k.name.clone()), cx, |this, window, cx| this.panel_step(Self::calendar_step, window, cx))).when(!may, |x| x.child(small(t!("only to read").into()).pt(px(4.)))))
            .when(may || !d.alerts.is_empty(), |x| x.child(row(IconName::Bell).child(link("event-alerts", alerts, cx, |this, window, cx| this.panel_step(Self::alerts_step, window, cx)))))
            .when(may, |x| x.child(row(if d.free { IconName::EyeOff } else { IconName::Eye }).child(link("event-free", if d.free { t!("Others see you as free").into() } else { t!("Others see you as busy").into() }, cx, |this, _, cx| this.alter(|d| d.free = !d.free, cx)))))
            .when(p.changed(), |x| x.child(h_flex().pt_1().gap_2().child(Button::new("event-save").primary().small().label(t!("Save")).on_click(cx.listener(|this, _, window, cx| { this.save_panel(window, cx); })))
                .child(Button::new("event-discard").ghost().small().label(t!("Discard")).on_click(cx.listener(|this, _, window, cx| { this.cal.panel = None; this.focus.focus(window, cx); cx.notify() }))))))
            .with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn repeats_in_words() {
        // Thursday, 17 December 2026.
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 17).unwrap().num_days_from_ce();
        for (rule, want) in [("FREQ=DAILY", "Every day"), ("FREQ=WEEKLY", "Every week on Thu"), ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", "Every weekday"), ("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE", "Every 2 weeks on Mon, Wed"), ("FREQ=MONTHLY;BYMONTHDAY=17", "Every month on day 17"), ("FREQ=MONTHLY;BYDAY=3TH", "By a rule of its own"), ("FREQ=DAILY;COUNT=3", "Every day, 3 times")] { assert_eq!(repeats(rule, day), want, "{rule}") }
        assert!(repeats("FREQ=DAILY;UNTIL=20261224T000000Z", day).starts_with("Every day, until Thu"));
        assert_eq!([alert(10, false), alert(60, false), alert(2880, false), alert(900, true)], ["10 minutes before", "1 hour before", "2 days before", "The day before at 9:00"]);
    }
}
