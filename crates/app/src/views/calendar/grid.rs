//! Days beside each other with their hours, drawn and handled with the mouse. Widths are shares of the room there is,
//! so nothing has to be measured before it is drawn; only the mouse asks where the days were.

use super::*;
use crate::calendar::{beside, clear, pieces, rows, whole, Beside, Piece, DAY};
use crate::theme::{px, zoom};
use crate::views::tool;
use chrono::{Datelike, Timelike};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Selectable, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;

pub(super) const HOUR: f32 = 48.;
/// One clock beside the hours, and with a long name.
const CLOCK: (f32, f32) = (56., 84.);
const BAR: f32 = 20.;
/// The least an event is drawn high, in minutes, so that its title can be read, and where the next begins right below.
const LEAST: i32 = 22;
const TIGHT: i32 = 15;
/// Rows of whole-day events before the rest is only counted.
const ROWS: usize = 4;

pub(super) fn hours_high(area: Bounds<Pixels>) -> f32 { let h = f32::from(area.size.height) / (HOUR * zoom()); if h > 0. { h } else { 12. } }

/// How wide a line will be.
pub(super) fn wide(text: &str, size: f32, weight: FontWeight, window: &Window, cx: &App) -> f32 {
    let font = Font { weight, ..font(cx.theme().font_family.clone()) };
    f32::from(window.text_system().shape_line(text.to_string().into(), px(size), &[TextRun { len: text.len(), font, color: black(), background_color: None, underline: None, strikethrough: None }], None).width)
}
/// On how many lines a text is written, broken between words.
fn lines_of(text: &str, size: f32, weight: FontWeight, room: f32, window: &Window, cx: &App) -> usize {
    let (mut lines, mut line) = (1, String::new());
    for w in text.split_whitespace() {
        let more = if line.is_empty() { w.to_string() } else { format!("{line} {w}") };
        if line.is_empty() || wide(&more, size, weight, window, cx) <= room { line = more } else { (lines, line) = (lines + 1, w.into()) }
    }
    lines
}
/// A city above its clock: the whole name on one or two lines, else what its clock shows compared to UTC.
fn short_name(z: &Zone, fits: impl Fn(&str) -> bool) -> String {
    let name = z.name.split(['(', ',']).next().unwrap_or("").trim().to_string();
    if name.split(' ').all(&fits) && (fits(&name) || name.split(' ').count() < 4) { name } else { Zone::fixed(z.offset(now_ms())).map_or(name, |z| z.name) }
}

/// An event as it is drawn: moved by the mouse, it is somewhere else than it is kept.
struct Card<'a> { o: &'a Occurrence, piece: Piece, place: Beside, /// Until another one lies on it or begins below it, in minutes.
    clear: i32 }

impl Cal {
    /// Which day and minute is under the pointer, and whether that is up where whole days are.
    pub(super) fn under(&self, p: Point<Pixels>) -> (i32, i32, bool) {
        // A day of the month has no hours: what has one keeps it.
        if self.is_month() { return (self.day_under(p), 0, self.drag.as_ref().is_some_and(|d| d.all_day)) }
        let a = self.area.get();
        let w = f32::from(a.size.width).max(1.);
        let x = (f32::from(p.x - a.origin.x) / w).clamp(0., 0.9999);
        let day = (self.left + f64::from(x) * f64::from(self.days)).floor() as i32;
        let minute = (f32::from(p.y - a.origin.y) / (HOUR * zoom()) + self.top) * 60.;
        // Above them there are no hours.
        if p.y < a.origin.y { return (day, 0, true) }
        (day, (minute as i32).clamp(0, DAY - 1), false)
    }
    /// What the drag has come to.
    fn dragged(&mut self) {
        let Some(at) = self.drag.as_ref().map(|d| d.at) else { return };
        let (day, minute, up) = self.under(at);
        let z = self.zone().clone();
        let near = |m: i32| (m + SNAP / 2).div_euclid(SNAP) * SNAP;
        let Some(d) = &mut self.drag else { return };
        match &d.what {
            Hold::New(from, _, true) => (d.start, d.end) = (whole(day.min(*from)), whole(day.max(*from) + 1)),
            Hold::New(from, began, _) => {
                // Up and down on one day, or on into the next.
                let (a, b) = (from * DAY + began, day * DAY + minute);
                let (a, b) = if b >= a { (a.div_euclid(SNAP) * SNAP, (b.div_euclid(SNAP) + 1) * SNAP) } else { (b.div_euclid(SNAP) * SNAP, (a.div_euclid(SNAP) + 1) * SNAP) };
                (d.start, d.end) = (moment(&z, 0, a), moment(&z, 0, b));
            }
            // What takes days keeps its hours and stays among the whole days.
            Hold::Move(o, into) if long(&o.event) => (d.start, d.end, d.all_day) = words::carried(&z, &o.event, day, 0, *into, false),
            Hold::Top(o) | Hold::Bottom(o) if long(&o.event) => (d.start, d.end) = words::pulled(&z, &o.event, matches!(d.what, Hold::Top(_)), day),
            Hold::Move(o, into) => {
                (d.start, d.end, d.all_day) = words::carried(&z, &o.event, day, minute, *into, up);
            }
            Hold::Mail(_, into) => { let at = moment(&z, day, near(minute - into)); (d.start, d.end) = (at, at) }
            Hold::Top(o) => (d.start, d.end) = words::stretched(&z, &o.event, true, day, minute),
            Hold::Bottom(o) => (d.start, d.end) = words::stretched(&z, &o.event, false, day, minute),
        }
    }
    /// At the upper and lower edge the hours move along under the pointer. True while they do.
    fn creep(&mut self) -> bool {
        let Some(d) = self.drag.as_ref().filter(|d| d.moved && !d.all_day && !self.is_month()) else { return false };
        let (a, y, from) = (self.area.get(), d.at.y, d.from.y);
        let edge = px(26.);
        let by = if y >= a.top() && y < a.top() + edge && y < from { -0.12 } else if y > a.bottom() - edge && y > from { 0.12 } else { return false };
        let was = self.top;
        self.top = (self.top + by).clamp(0., (24. - hours_high(a)).max(0.));
        if self.top != was { self.dragged() }
        self.top != was
    }
}

/// While something is held the whole window says where it is.
fn catch_mouse(me: &Entity<Ugot>, window: &mut Window, cx: &mut App) {
    let me = me.clone();
    if me.read(cx).cal.drag.is_none() { return }
    window.on_mouse_event({ let me = me.clone(); move |e: &MouseMoveEvent, phase, window, cx| if phase == DispatchPhase::Capture { let held = e.pressed_button == Some(MouseButton::Left); me.update(cx, |this, cx| this.hold_moved(e.position, held, window, cx)); cx.stop_propagation() } });
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| if phase == DispatchPhase::Capture && e.button == MouseButton::Left { me.update(cx, |this, cx| this.let_go(window, cx)) });
}

/// A day, from and to in minutes, and for whom it is night if that is to be said.
type Night = (i32, i32, i32, String);
/// When it is night on another clock, by the days of this one.
fn nights_of(here: &Zone, there: &Zone, days: std::ops::Range<i32>) -> Vec<(i32, i32, i32)> {
    let mut out: Vec<(i32, i32, i32)> = vec![];
    for d in days { for m in (0..DAY).step_by(30) {
        if !zones::night(there.clock(moment(here, d, m))) { continue }
        match out.last_mut().filter(|l| l.0 == d && l.2 == m) { Some(l) => l.2 += 30, None => out.push((d, m, m + 30)) }
    } }
    out
}

impl Ugot {
    /// Of the guests of the chosen event, or of those that times are chosen for.
    fn nights(&self, seen: &std::ops::Range<i32>) -> Vec<Night> {
        let z = self.cal.zone();
        let them: Vec<(String, &Zone)> = match (&self.cal.offer, &self.cal.panel) {
            (Some(o), _) => o.them.iter().map(|(n, z)| (n.clone(), z)).collect(),
            (_, Some(p)) => p.far.iter().map(|(z, n)| (n.join(", "), z)).collect(),
            _ => vec![],
        };
        // Whose night it is stands where it begins, or at the top if that is out of sight; for each on another day.
        let top = (self.cal.top * 60.) as i32;
        let bottom = top + (f32::from(self.cal.area.get().size.height) / (HOUR * zoom()) * 60.) as i32;
        them.into_iter().filter(|(_, t)| t.offset(now_ms()) != z.offset(now_ms())).enumerate().flat_map(|(i, (who, t))| {
            let day = seen.start + i as i32 % seen.len().max(1) as i32;
            let mut all: Vec<Night> = nights_of(z, t, seen.clone()).into_iter().map(|n| (n.0, n.1, n.2, String::new())).collect();
            if let Some(n) = all.iter_mut().find(|n| n.0 == day && n.2 > top + 30 && n.1 < bottom - 30) { n.3 = who }
            all
        }).collect()
    }
    /// Only the place and the mouse, for the month, which draws its lines itself.
    pub(super) fn under_mouse(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (me, area) = (cx.entity(), self.cal.area.clone());
        canvas(move |bounds, window, _| if area.replace(bounds) != bounds { window.request_animation_frame() }, move |_, _, window, cx| catch_mouse(&me, window, cx)).absolute().size_full()
    }
    pub(super) fn hold(&mut self, what: Hold, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.focus.focus(window, cx);
        if self.cal.offer.is_some() && !matches!(what, Hold::New(_, _, false)) { return }
        // Time for a mail can be drawn as well as written.
        if self.cal.writing.as_ref().is_some_and(|w| w.title.is_none() || !matches!(what, Hold::New(..))) { return self.forget_naming(window, cx) }
        // The second click of two is meant for the new event as well.
        if e.click_count > 1 && matches!(what, Hold::New(..)) && self.cal.panel.as_ref().is_some_and(|p| p.new) { return }
        // The event in the panel is only moved there. What was changed about another one is kept first.
        let held = match &what { Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) => self.cal.panel.as_ref().filter(|p| (p.o.event_id, p.o.original_start) == (o.event_id, o.original_start)).and_then(|p| p.held()).filter(|h| h.event.end >= h.event.start), _ => None };
        let edit = held.is_some();
        let what = match (held.map(Box::new), what) { (Some(h), Hold::Move(_, into)) => Hold::Move(h, into), (Some(h), Hold::Top(_)) => Hold::Top(h), (Some(h), Hold::Bottom(_)) => Hold::Bottom(h), (_, w) => w };
        if edit { self.fold(false, window, cx); } else if self.save_panel(window, cx) { return }
        let (start, end, all_day) = match &what { Hold::New(d, _, true) => (whole(*d), whole(d + 1), true), Hold::New(..) => (0, 0, false), Hold::Mail(p, _) => (marks::at(p), marks::at(p), false), Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) => (o.event.start, o.event.end, o.event.all_day) };
        self.cal.drag = Some(Drag { what, from: e.position, at: e.position, moved: false, start, end, all_day, edit });
        cx.notify();
    }
    pub(super) fn hold_event(&mut self, o: &Occurrence, edge: Option<bool>, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let o = Box::new(o.clone());
        let (day, minute, _) = self.cal.under(e.position);
        let what = match edge {
            Some(true) => Hold::Top(o), Some(false) => Hold::Bottom(o),
            None if o.event.all_day => { let into = (day - whole_day(o.event.start)) * DAY; Hold::Move(o, into) }
            None => { let (d, m) = spot(self.cal.zone(), o.event.start); let minute = if long(&o.event) { 0 } else { minute }; let into = day * DAY + minute - d * DAY - m; Hold::Move(o, into) }
        };
        self.hold(what, e, window, cx)
    }
    pub(super) fn hold_mark(&mut self, p: &Planned, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (day, minute, _) = self.cal.under(e.position);
        let (d, m) = spot(self.cal.zone(), marks::at(p));
        self.hold(Hold::Mail(p.clone(), (day - d) * DAY + minute - m), e, window, cx)
    }
    fn hold_moved(&mut self, at: Point<Pixels>, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The button was let go outside of the window.
        if !held { return self.let_go(window, cx) }
        let Some(d) = &mut self.cal.drag else { return };
        // What comes back by itself stays where it is.
        if matches!(&d.what, Hold::Mail(p, _) if !matches!(p, Planned::Mail { .. })) { return }
        d.at = at;
        if !d.moved && (at - d.from).magnitude() < 4. { return }
        if !d.moved { d.moved = true; if let Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) = &d.what { if !self.cal.calendars.iter().any(|c| c.id == o.event.calendar_id && c.writable) { self.cal.drag = None; return self.say(t!("This calendar can only be read"), None, false, cx) } } }
        self.cal.dragged();
        cx.notify();
    }
    /// Alt, as everywhere on a Mac: the event stays, and another one like it goes there.
    fn let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.cal.drag.take() else { return };
        cx.notify();
        if d.edit { if d.moved { self.place_panel(d.start, d.end, d.all_day, window, cx) } return }
        match d.what {
            Hold::Mail(p, _) => self.let_mark_go(p, d.moved, d.start, window, cx),
            Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) if !d.moved => { let key = (o.event_id, o.event.start); self.cal.chosen = Some(key) }
            Hold::Move(o, _) if window.modifiers().alt => if let Some(new) = self.another(&o, cx) { self.settle_event(Change::Add(EventDraft { start: d.start, end: d.end, all_day: d.all_day, ..new }), window, cx) },
            Hold::Move(o, _) | Hold::Top(o) | Hold::Bottom(o) => { let to = EventDraft { start: d.start, end: d.end, all_day: d.all_day, ..o.event.clone() }; self.change_event(*o, to, window, cx) }
            Hold::New(day, minute, _) if self.cal.offer.is_some() => { let s = moment(self.cal.zone(), day, minute.div_euclid(30) * 30); let (a, b) = if d.moved { (d.start, d.end) } else { (s, s + 3_600_000) }; self.offer_time(a, b, d.moved, cx) }
            // The first click only lets go of what was chosen.
            Hold::New(..) if !d.moved && self.cal.chosen.is_some() => self.cal.chosen = None,
            Hold::New(day, minute, up) => {
                let (start, end) = if d.moved || up { (d.start, d.end) } else { let s = moment(self.cal.zone(), day, minute.div_euclid(30) * 30); (s, s + i64::from(typed::usual()) * 60_000) };
                let calendar = self.home_calendar();
                let title = self.cal.writing.take().and_then(|w| w.title).unwrap_or_default();
                let draft = EventDraft { title, ..self.fresh(calendar, start, end, up, self.cal.zone()) };
                self.open_new(draft, window, cx);
                if let Some(p) = &mut self.cal.panel { p.placed = true }
            }
        }
    }
    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(33.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if dx.abs() > dy.abs() {
            self.cal.glide = None;
            self.cal.left -= f64::from(dx) / f64::from(f32::from(self.cal.area.get().size.width).max(1.)) * f64::from(self.cal.days);
            // It comes to rest on a whole day.
            self.cal.settling = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let _ = this.update(cx, |this, cx| { let to = this.cal.left.round() as i32; this.cal.go_to(to, cx); cx.notify() });
            }));
        } else { self.cal.top -= dy / (HOUR * zoom()) }
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::views) fn calendar_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.cal.step() | self.cal.creep() { window.request_animation_frame() }
        if self.composer.is_none() { self.cal.offer = None }
        let r = { let store = self.store.clone(); self.cal.load(&store) };
        self.check(r, cx);
        // The question was closed without an answer, so all is as it was.
        if !window.has_active_dialog(cx) { self.cal.pending = None; if let Some(p) = self.cal.asked.take() { self.cal.panel = Some(p) } }
        self.cal.tint(cx);
        self.fit_panel(window, cx);
        self.cal.clock = self.cal.zones.iter().flat_map(|z| { let fits = |t: &str| wide(t, 10., FontWeight::NORMAL, window, cx) <= f32::from(px(CLOCK.1 - 10.)); short_name(z, fits).split(' ').map(|w| wide(w, 10., FontWeight::NORMAL, window, cx) / zoom() + 12.).collect::<Vec<_>>() }).fold(CLOCK.0, f32::max).min(CLOCK.1);
        self.cal.top = self.cal.top.clamp(0., (24. - hours_high(self.cal.area.get())).max(0.));
        let bar = self.calendar_bar(cx);
        let ghost = self.cal.ghost();
        let body = if self.cal.is_month() { v_flex().flex_1().min_h_0().w_full().child(self.month_names(cx)).child(self.weeks(ghost.as_ref(), cx)) }
            else { v_flex().flex_1().min_h_0().w_full().child(self.day_names(window, cx)).child(self.whole_days(ghost.as_ref(), cx)).child(self.hours(ghost.as_ref(), window, cx)) };
        v_flex().id("calendar-pane").test_support().relative().flex_1().min_w_0().h_full().border_l_1().border_color(cx.theme().border)
            .child(v_flex().size_full().key_context("Calendar").track_focus(&self.focus).child(bar).child(body))
            // Outside of that, where letters are keys.
            .children(self.cal.writing.is_some().then(|| self.writing_card(cx))).children(self.panel(window, cx)).children(self.offer_card(cx)).into_any_element()
    }

    fn calendar_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        // The month that most of the days are in.
        let middle = date((self.cal.left + f64::from(self.cal.days - 1) / 2.).round() as i32);
        let n = self.cal.days;
        let view = |id: &'static str, label: String, on: bool, cmd: Cmd, cx: &mut Context<Self>| Button::new(id).ghost().small().label(label.clone()).selected(on).tooltip(crate::keys::tip(&label, &crate::keys::id(cmd))).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)));
        h_flex().h(px(52.)).flex_none().px_3().gap_1().map(crate::window::strip)
            .child(div().id("calendar-month").role(Role::Label).aria_label(format::write_there(middle.and_time(Default::default()), format::MONTH_AND_YEAR)).test_support().flex_1().min_w_0().truncate().pl_1().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(format::write_there(middle.and_time(Default::default()), if self.cal.area.get().size.width < px(440.) { format::SHORT_MONTH } else if self.cal.area.get().size.width < px(560.) { format::SHORT_MONTH_AND_YEAR } else { format::MONTH_AND_YEAR })))
            .when(habits::now().week_numbers && n != month::MONTH && self.cal.area.get().size.width >= px(560.), |d| { let week = t!("Week {n}||its number", n = super::form::week_number(week_of(self.cal.left.round() as i32, first_weekday()))); d.child(div().id("week-number").role(Role::Label).aria_label(week.clone()).test_support().flex_none().px_2().text_color(c.muted_foreground).child(week)) })
            .child(view("view-day", t!("Day").into(), n == 1, Cmd::CalDay, cx))
            .when(!matches!(n, 1 | 7 | month::MONTH), |d| d.child(view("view-days", n!(n, "{n} day", "{n} days"), true, Cmd::Days(n as u8), cx)))
            .child(view("view-week", t!("Week").into(), n == 7, Cmd::CalWeek, cx))
            .child(view("view-month", t!("Month").into(), n == month::MONTH, Cmd::CalMonth, cx))
            .child(div().w_2())
            .child(Button::new("today").outline().small().label(t!("Today")).tooltip(crate::keys::tip(t!("Go to today"), &crate::keys::id(Cmd::CalToday))).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::CalToday, window, cx))))
            .child(tool("previous-days", IconName::ChevronLeft, t!("Previous days"), Cmd::CalPrevious, cx))
            .child(tool("next-days", IconName::ChevronRight, t!("Next days"), Cmd::CalNext, cx))
            .child(Button::new("new-event").primary().small().icon(IconName::Plus).tooltip(crate::keys::tip(t!("New event"), &crate::keys::id(Cmd::CalNew))).accessibility_label(t!("New event")).text_color(c.primary_foreground).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::CalNew, window, cx))))
    }

    /// The days that can be seen, also the one that is only just coming in.
    fn seen(&self) -> std::ops::Range<i32> { let l = self.cal.left; l.floor() as i32..(l + f64::from(self.cal.days)).ceil() as i32 }
    pub(super) fn share(&self, days: f64) -> DefiniteLength { relative((days / f64::from(self.cal.days)) as f32) }
    pub(super) fn clocks(&self) -> Pixels { px(self.cal.clock * self.cal.zones.len() as f32 + 6.) }

    fn day_names(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, today) = (cx.theme().colors, self.cal.today());
        let several = self.cal.zones.len() > 1;
        // The nearest to the days is the one they go by, so it comes last.
        let names = self.cal.zones.iter().enumerate().rev().map(|(i, z)| {
            let (name, offset) = (z.name.clone(), zones::difference(z.offset(now_ms()), zones::here(now_ms())));
            let tip = if i > 0 { t!("{name}, {offset}. Click to go by this clock") } else { t!("{name}, {offset}. The days go by this clock") };
            div().id(("clock", i)).role(Role::Button).aria_label(tip.clone()).test_support().w(px(self.cal.clock)).flex_none().pr(px(6.)).pb(px(4.)).text_right().text_size(px(10.)).line_height(px(11.)).line_clamp(2).cursor_pointer()
                .text_color(if i == 0 && several { c.foreground } else { c.muted_foreground }).hover(|s| s.text_color(c.foreground)).child(short_name(z, |t| wide(t, 10., FontWeight::NORMAL, window, cx) <= f32::from(px(CLOCK.1 - 10.))))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| if i > 0 { this.swap_zone(i, cx) } else { this.run(Cmd::CalZones, window, cx) }))
        });
        // Beside a number of two digits there is not always room for three letters.
        let width = f32::from(self.cal.area.get().size.width) / self.cal.days as f32;
        let short = width > 0. && width < f32::from(px(58.));
        let days = self.seen().map(|d| {
            let (day, on) = (date(d), d == today);
            let t = day.and_time(Default::default());
            h_flex().id(("day", d as usize)).role(Role::ColumnHeader).aria_label(format::write_there(t, format::LONG_DAY)).test_support().absolute().h_full().left(self.share(f64::from(d) - self.cal.left)).w(self.share(1.)).justify_center().gap(px(5.)).cursor_pointer()
                .text_color(if on { c.foreground } else { c.muted_foreground }).child(div().child({ let w = super::form::weekday(d); if short { w.chars().take(2).collect() } else { w } }))
                .child(div().flex().items_center().justify_center().min_w(px(22.)).h(px(22.)).px(px(4.)).rounded_full().font_weight(FontWeight::SEMIBOLD).map(|x| if on { x.bg(c.primary).text_color(c.primary_foreground) } else { x.text_color(c.foreground) }).child(day.day().to_string()))
                .on_click(cx.listener(move |this, _, _, cx| { this.cal.chosen = None; (this.cal.left, this.cal.glide) = (f64::from(d), None); this.show_one(d, cx) }))
        });
        h_flex().h(px(32.)).flex_none().items_end().border_b_1().border_color(c.border)
            .child(h_flex().w(self.clocks()).pr(px(6.)).flex_none().items_end().children(names))
            .child(div().relative().flex_1().min_w_0().h_full().overflow_hidden().children(days))
    }
    /// One day alone, or the week around it again.
    pub(super) fn show_one(&mut self, day: i32, cx: &mut Context<Self>) {
        let n = if self.cal.days == 1 { 7 } else { 1 };
        self.show_days(n, cx);
        self.cal.left = f64::from(self.cal.first_for(day));
    }

    fn whole_days(&self, ghost: Option<&Ghost>, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let seen = self.seen();
        let z = self.cal.zone();
        // What takes a day or more has no room among the hours, so it stands here with its hour.
        let days_of = |start: i64, end: i64, all: bool| if all { (whole_day(start), whole_day(end) - 1) } else { (spot(z, start).0, spot(z, (end - 1).max(start)).0) };
        let bars: Vec<(&Occurrence, i32, i32)> = self.cal.events.iter().filter(|o| o.event.all_day || long(&o.event)).map(|o| { let (a, b) = days_of(o.event.start, o.event.end, o.event.all_day); (o, a, b) }).filter(|b| b.1 < seen.end && b.2 >= seen.start).collect();
        // Rows from all that is loaded near, so that a bar does not jump while the days glide by.
        let at = rows(&bars.iter().map(|b| (b.1, b.2)).collect::<Vec<_>>());
        let most = at.iter().max().map_or(0, |m| m + 1).min(ROWS);
        let ghost = ghost.filter(|g| g.up());
        let high = most + usize::from(ghost.is_some());
        let place = |a: i32, b: i32, row: usize| div().absolute().top(px(3. + BAR * row as f32)).h(px(BAR - 2.)).left(self.share(f64::from(a).max(self.cal.left) - self.cal.left)).w(self.share(f64::from(b + 1) - f64::from(a).max(self.cal.left))).pl(px(1.)).pr(px(4.));
        let cards = bars.iter().zip(&at).filter(|x| *x.1 < ROWS).map(|((o, a, b), row)| {
            let (tone, on, over) = (self.cal.tone_of(&o.event), self.cal.chosen == Some((o.event_id, o.event.start)), *b < self.cal.today());
            let gone = self.cal.gone(o);
            let (one, two, three) = ((*o).clone(), (*o).clone(), (*o).clone());
            place(*a, *b, *row).child(h_flex().id(SharedString::from(format!("event-{}-{a}", o.event_id))).role(Role::Button).aria_label(self.sentence(o)).aria_selected(on).test_support()
                .size_full().relative().px(px(6.)).rounded(px(4.)).text_size(px(11.5)).cursor_pointer().when(gone, |d| d.opacity(0.4))
                .map(|d| if on { d.bg(tone.full).text_color(white()) } else { d.bg(if over { tone.old } else { tone.wash }).text_color(if over { tone.old_text } else { tone.text }).hover(|s| s.bg(if over { tone.wash } else { tone.hover })) })
                .gap(px(5.)).when(!o.event.all_day, |d| d.child(div().flex_none().child(z.clock(o.event.start).format("%H:%M").to_string())))
                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(named(&o.event.title)))
                .children(self.until(&z, o.event.start, o.event.end, o.event.all_day, *b, 1. / self.cal.days as f32, *b < seen.end))
                .capture_any_mouse_down(self.pointed(o, cx))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&one, None, e, window, cx)))
                .child(div().id("from").absolute().left_0().top_0().h_full().w(px(5.)).cursor(CursorStyle::ResizeLeftRight).on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&two, Some(true), e, window, cx))))
                .child(div().id("to").absolute().right_0().top_0().h_full().w(px(5.)).cursor(CursorStyle::ResizeLeftRight).on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&three, Some(false), e, window, cx)))))
        }).collect::<Vec<_>>();
        let more = seen.clone().filter_map(|d| {
            let n = bars.iter().zip(&at).filter(|((_, a, b), row)| **row >= ROWS && *a <= d && *b >= d).count();
            (n > 0).then(|| div().absolute().bottom(px(1.)).left(self.share(f64::from(d) - self.cal.left)).w(self.share(1.)).px(px(7.)).text_size(px(10.5)).text_color(c.muted_foreground).child(t!("{n} more")))
        }).collect::<Vec<_>>();
        let extra = if more.is_empty() { 0. } else { 14. };
        let ghost = ghost.map(|g| { let (a, b) = days_of(g.start, g.end, g.all_day); place(a, b, most).child(h_flex().id("held-day").relative().size_full().px(px(6.)).gap(px(5.)).rounded(px(4.)).bg(g.tone.full).text_color(white()).text_size(px(11.5)).font_weight(FontWeight::MEDIUM)
            .when(!g.all_day, |d| d.child(div().flex_none().child(z.clock(g.start).format("%H:%M").to_string()))).child(div().min_w_0().truncate().child(g.title.clone())).children(self.until(&z, g.start, g.end, g.all_day, b, 1. / self.cal.days as f32, b < seen.end)).map(|d| self.in_hand(d, g, false, true, true, cx)).test_support()) });
        h_flex().flex_none().items_start().border_b_1().border_color(c.border)
            .child(div().w(self.clocks()).flex_none().pr(px(12.)).pt(px(5.)).text_right().text_size(px(10.)).text_color(c.muted_foreground).child(t!("all day")))
            .child(div().id("whole-days").test_support().relative().capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, _| if e.button == MouseButton::Right { let (day, ..) = this.cal.under(e.position); this.point_at(Under::Time(day, 0, true)) })).flex_1().min_w_0().h(px((BAR * high as f32 + 8. + extra).max(26.)))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| { let (day, ..) = this.cal.under(e.position); this.hold(Hold::New(day, 0, true), e, window, cx) }))
                .on_scroll(cx.listener(|this, e, _, cx| this.wheel(e, cx)))
                .child(div().absolute().size_full().overflow_hidden().children(cards).children(ghost).children(more)).context_menu(super::hand::menu(cx.weak_entity())))
    }

    /// Remembers the event for the menu of the right button.
    pub(super) fn pointed(&self, o: &Occurrence, cx: &Context<Self>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static + use<> {
        let (me, o) = (cx.weak_entity(), o.clone());
        move |e, _, cx| if e.button == MouseButton::Right { let _ = me.update(cx, |this, _| this.point_at(Under::Event(Box::new(o.clone())))); }
    }
    /// An event as a sentence, for those who hear it.
    pub(super) fn sentence(&self, o: &Occurrence) -> String {
        let e = &o.event;
        let time = if e.all_day { t!("{}, all day", span_of_days(e.start, e.end)) } else { span(self.cal.zone(), e.start, e.end) };
        let there = self.cal.zones.get(1).filter(|z| !e.all_day && z.offset(e.start) != self.cal.zone().offset(e.start)).map(|z| t!("{} {}||time, place", span(z, e.start, e.end), z.place()));
        let calendar = self.cal.calendars.iter().find(|c| c.id == e.calendar_id).map(|c| c.name.clone());
        [Some(named(&e.title).to_string()), Some(time), there, Some(e.place.clone()), calendar, self.cal.flying.iter().find(|f| f.0 == o.event_id).and_then(|f| ugot_core::calendar::flights::airports::airline(f.1.get(..2)?)).map(str::to_string), (!e.repeats.is_empty()).then(|| t!("repeats").into()), (o.answer == Some(ugot_core::calendar::Answer::Waiting)).then(|| t!("not answered yet").into())].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
    }
    fn hours(&self, ghost: Option<&Ghost>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let (seen, z, now) = (self.seen(), self.cal.zone().clone(), now_ms());
        let (today, minute) = spot(&z, now);
        let tall = px(HOUR);
        let top = |minute: i32| tall * (minute as f32 / 60. - self.cal.top);

        // The clocks. What another one shows is taken on the day looked at, as summer time begins on different days.
        let first = if seen.contains(&today) { today } else { self.cal.heading() };
        let clocks = self.cal.zones.iter().enumerate().rev().map(|(i, other)| {
            div().relative().w(px(self.cal.clock)).h_full().flex_none().children((0..24).filter(|h| (i > 0 || *h > 0) && !(i == 0 && seen.contains(&today) && (h * 60 - minute).abs() < 17)).map(|h| {
                let t = if i == 0 { date(first).and_hms_opt(h as u32, 0, 0).unwrap_or_default() } else { other.clock(moment(&z, first, h * 60)) };
                // Where midnight falls among the hours, the day it begins.
                let begins = i > 0 && t.hour() == 0;
                div().absolute().top(top(h * 60) - px(if h == 0 { -1. } else { 6. })).right_0().pr(px(6.)).text_size(px(10.)).line_height(px(12.)).whitespace_nowrap()
                    .text_color(if begins { c.foreground } else if i > 0 && zones::night(t) { c.muted_foreground.opacity(0.55) } else { c.muted_foreground })
                    .child(if begins { format::write_there(t, format::WEEKDAY) } else { t.format("%H:%M").to_string() })
            }))
            // The time now, in its place on the scale.
            .when(i == 0 && seen.contains(&today), |d| d.child(div().absolute().right_0().top(top(minute) - px(7.)).mr(px(3.)).px(px(3.)).rounded(px(3.)).bg(c.danger).text_color(c.danger_foreground).text_size(px(10.)).line_height(px(14.)).child(z.clock(now).format("%H:%M").to_string())))
        });

        // Side by side, day by day.
        let all: Vec<(&Occurrence, Piece)> = self.cal.events.iter().filter(|o| !o.event.all_day && !long(&o.event)).flat_map(|o| pieces(&z, o.event.start, o.event.end).into_iter().filter(|p| seen.contains(&p.day)).map(move |p| (o, p))).collect();
        let cards: Vec<Card> = seen.clone().flat_map(|d| {
            let here: Vec<&(&Occurrence, Piece)> = all.iter().filter(|x| x.1.day == d).collect();
            let spans: Vec<(i32, i32)> = here.iter().map(|x| (x.1.from, x.1.to.max(x.1.from + TIGHT))).collect();
            let at = beside(&spans);
            let clear = clear(&spans, &at);
            let mut cards = here.into_iter().zip(at.into_iter().zip(clear)).map(|((o, p), (place, clear))| Card { o, piece: *p, place, clear }).collect::<Vec<_>>();
            // One that lies on another is drawn after it.
            cards.sort_by_key(|k| k.piece.from);
            cards
        }).collect();
        // A single day has room for the events of a trip beside its panel.
        let aside = self.flight_aside(window);
        let one = f32::from(self.cal.area.get().size.width - aside) / self.cal.days as f32;
        let digits = ["00:00–00:00", "00:00"].map(|t| wide(t, 11.5, FontWeight::NORMAL, window, cx));
        let marks = self.marks(&seen, &z, &all, cx);
        let cards: Vec<AnyElement> = cards.into_iter().map(|k| {
            let gone = self.cal.gone(k.o);
            self.card(&k, gone, now, top(k.piece.from), one, digits, window, cx)
        }).collect();

        // What is being drawn, moved, typed or named, over the rest and as wide as its day. The times are never cut: what has no room
        // in it, stands below.
        let ghost: Vec<AnyElement> = ghost.filter(|g| !g.up()).into_iter().flat_map(|g| pieces(&z, g.start, g.end).into_iter().filter(|p| seen.contains(&p.day)).map(move |p| (g, p))).map(|(g, p)| {
            let mail = self.cal.drag.as_ref().and_then(|d| if let Hold::Mail(Planned::Mail { to, .. }, _) = &d.what { Some(self.for_them(to, g.start)) } else { None });
            let clocks = |z: &Zone| format!("{}–{}", z.clock(g.start).format("%H:%M"), z.clock(g.end).format("%H:%M"));
            let there: Vec<String> = match &mail {
                Some(them) => them.iter().flat_map(|t| t.split("  ·  ").map(String::from)).collect(),
                None => self.cal.zones.iter().skip(1).filter(|o| o.offset(g.start) != z.offset(g.start)).flat_map(|o| {
                    let (t, place) = (clocks(o), short_name(o, |_| true));
                    let both = format!("{t} {place}");
                    if wide(&both, 11.5, FontWeight::NORMAL, window, cx) < one - f32::from(px(20.)) { vec![both] } else { vec![t, place] }
                }).collect(),
            };
            let time = if mail.is_some() { z.clock(g.start).format("%H:%M").to_string() } else { clocks(&z) };
            let tone = if mail.is_some() { rgb(0x5B6470).into() } else { g.tone.full };
            let room = (((p.to - p.from).max(LEAST) as f32 / 60. * HOUR - 5.) / 15.).floor() as usize;
            let short = room < 2;
            // On two lines it would be cut in a short one: then the beginning is enough, and in the hand it stands below as a whole.
            let tight = !short && room < 3 && wide(&time, 11.5, FontWeight::NORMAL, window, cx) > one - f32::from(px(20.));
            let (short, began) = (short || tight && self.cal.drag.is_some(), time.split('–').next().unwrap_or_default().to_string());
            let below = !there.is_empty() && room < 2 + there.len();
            let words = |t: String| div().flex_none().w_full().child(t);
            div().absolute().top(top(p.from)).left(self.share(f64::from(p.day) - self.cal.left)).w(self.share(1.)).pl(px(1.)).pr(px(4.)).flex().flex_col().gap(px(2.)).text_color(white()).text_size(px(11.5)).line_height(px(15.))
                .child(v_flex().id(if p.first { "held-event" } else { "held-rest" }).flex_none().w_full().h(tall * ((p.to - p.from).max(LEAST) as f32 / 60.) - gpui_kit::px(1.)).overflow_hidden().rounded(px(5.)).px(px(7.)).py(px(if short { 1. } else { 3. })).bg(tone).shadow_lg()
                    .when(p.first, |d| d.child(div().flex_none().w_full().truncate().font_weight(FontWeight::SEMIBOLD).child(g.title.clone()))
                        .when(!short, |d| d.child(words(if tight { began.clone() } else { time.clone() }))).when(!below, |d| d.children(there.iter().cloned().map(words))))
                    .map(|d| self.in_hand(d.relative(), g, true, p.first, p.last, cx)).test_support())
                .when(p.first && (short || below), |d| d.child(v_flex().id("held-times").test_support().role(Role::Label).aria_label(there.join(", ")).flex_none().w_full().rounded(px(5.)).px(px(7.)).py(px(2.)).bg(c.foreground).text_color(c.background).shadow_lg()
                    .when(short, |d| d.child(words(time))).when(below, |d| d.children(there.into_iter().map(words))))).into_any_element()
        }).collect();

        let offered = self.offered(&seen, &top, window, cx);
        let nights = self.nights(&seen);
        // Whose night it is.
        let asleep: Vec<AnyElement> = nights.iter().filter(|n| !n.3.is_empty()).enumerate().map(|(i, n)| div().id(("night", i)).role(Role::Label).aria_label(t!("Night for {}", n.3)).test_support().absolute().top(top(n.1).max(px(0.))).left(self.share(f64::from(n.0) - self.cal.left)).w(self.share(if self.cal.days > 2 { 2. } else { 1. })).px(px(6.)).py(px(2.)).text_size(px(10.)).text_color(c.muted_foreground).truncate().child(t!("Night for {}", n.3)).into_any_element()).collect();

        // Red across all days, strong on today.
        let line = seen.contains(&today).then(|| div().absolute().top(top(minute)).left_0().w_full().h(gpui_kit::px(1.)).bg(c.danger.opacity(0.3)));
        let strong = seen.contains(&today).then(|| div().absolute().top(top(minute) - px(0.5)).left(self.share(f64::from(today) - self.cal.left)).w(self.share(1.)).h(px(2.)).bg(c.danger)
            .child(div().absolute().left(px(-3.)).top(px(-3.)).size(px(8.)).rounded_full().bg(c.danger)));

        h_flex().flex_1().min_h_0().w_full().items_start()
            .child(h_flex().w(self.clocks()).pr(px(6.)).h_full().flex_none().overflow_hidden().children(clocks))
            .child(div().id("hours").test_support().relative().capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, _| if e.button == MouseButton::Right { let (day, minute, _) = this.cal.under(e.position); this.point_at(Under::Time(day, minute, false)) })).flex_1().min_w_0().h_full()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| { let (day, minute, _) = this.cal.under(e.position); this.hold(Hold::New(day, minute, false), e, window, cx) }))
                .on_scroll(cx.listener(|this, e, _, cx| this.wheel(e, cx)))
                .child(div().absolute().size_full().overflow_hidden().child(self.hour_lines(nights, cx)).children(asleep).child(div().absolute().left_0().top_0().h_full().right(aside).children(cards)).children(offered).children(marks).children(line).children(strong).children(ghost)).context_menu(super::hand::menu(cx.weak_entity())))
    }

    /// At the end of a bar over several days, when the event ends, where there is room for it.
    pub(super) fn until(&self, z: &Zone, start: i64, end: i64, all_day: bool, last: i32, day: f32, seen: bool) -> Option<Div> {
        let days = last - spot(z, start).0 + 1;
        (seen && !all_day && days > 1 && self.cal.area.get().size.width * day * days as f32 > px(210.)).then(|| div().ml_auto().flex_none().pl(px(5.)).font_weight(FontWeight::NORMAL).child(t!("until {}||a time", z.clock(end).format("%H:%M"))))
    }
    /// The event of the panel, as it would be, is moved and pulled at both ends like any other.
    pub(super) fn in_hand(&self, d: Stateful<Div>, g: &Ghost, hours: bool, first: bool, last: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(o) = &g.o else { return d };
        let (one, two, three) = (o.clone(), o.clone(), o.clone());
        let edge = |id: &'static str| div().id(id).absolute().map(|d| if hours { d.left_0().w_full().h(px(6.)).cursor(CursorStyle::ResizeUpDown) } else { d.top_0().h_full().w(px(6.)).cursor(CursorStyle::ResizeLeftRight) });
        d.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&one, None, e, window, cx)))
            .when(first, |d| d.child(edge("held-from").map(|x| if hours { x.top_0() } else { x.left_0() }).on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&two, Some(true), e, window, cx)))))
            .when(last, |d| d.child(edge("held-to").map(|x| if hours { x.bottom_0() } else { x.right_0() }).on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&three, Some(false), e, window, cx)))))
    }

    /// The lines between hours and days, weekends a little darker, and the mouse while something is held.
    fn hour_lines(&self, nights: Vec<Night>, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, me, area) = (cx.theme().colors, cx.entity(), self.cal.area.clone());
        let (left, days, top, work) = (self.cal.left, self.cal.days, self.cal.top, habits::now().work);
        canvas(move |bounds, window, _| if area.replace(bounds) != bounds { window.request_animation_frame() }, move |b, _, window, cx| {
            let one = gpui_kit::px(1.);
            let hour = f32::from(px(HOUR));
            let w = f32::from(b.size.width) / days as f32;
            for d in left.floor() as i32..=(left + f64::from(days)).ceil() as i32 {
                let x = b.left() + gpui_kit::px((f64::from(d) - left) as f32 * w).round();
                if days > 1 && date(d).weekday().number_from_monday() > 5 { window.paint_quad(fill(Bounds::new(point(x, b.top()), size(gpui_kit::px(w), b.size.height)), c.muted.opacity(0.45))) }
                else if let Some((from, to)) = work { for (a, z) in [(0, from), (to, 1440)] { let y = |m: i32| (m as f32 / 60. - top) * hour; window.paint_quad(fill(Bounds::new(point(x, b.top() + gpui_kit::px(y(a))), size(gpui_kit::px(w), gpui_kit::px(y(z) - y(a)))).intersect(&b), c.muted.opacity(0.45))) } }
                if x > b.left() { window.paint_quad(fill(Bounds::new(point(x - one, b.top()), size(one, b.size.height)), c.border)) }
            }
            for (d, from, to, _) in &nights {
                let (x, y) = ((f64::from(*d) - left) as f32 * w, |m: i32| (m as f32 / 60. - top) * hour);
                window.paint_quad(fill(Bounds::new(b.origin + point(gpui_kit::px(x), gpui_kit::px(y(*from))), size(gpui_kit::px(w), gpui_kit::px(y(*to) - y(*from)))).intersect(&b), c.foreground.opacity(0.07)))
            }
            for h in 0..=24 {
                let y = b.top() + gpui_kit::px((h as f32 - top) * hour).round();
                if y >= b.top() && y < b.bottom() { window.paint_quad(fill(Bounds::new(point(b.left(), y), size(b.size.width, one)), c.border.opacity(0.7))) }
            }
            catch_mouse(&me, window, cx)
        }).absolute().size_full()
    }

    fn card(&self, k: &Card, gone: bool, now: i64, top: Pixels, one: f32, digits: [f32; 2], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (c, e, p) = (cx.theme().colors, &k.o.event, k.piece);
        let (tone, on, over) = (self.cal.tone_of(e), self.cal.chosen == Some((k.o.event_id, e.start)), e.end < now);
        let minutes = (p.to - p.from).max(LEAST.min(k.clear).max(TIGHT));
        let tiny = minutes < 20;
        let clear = minutes.min(k.clear);
        let day = f64::from(p.day) - self.cal.left;
        let z = self.cal.zone();
        let open = k.o.answer == Some(ugot_core::calendar::Answer::Waiting);
        let (title, start) = (named(&e.title), z.clock(e.start).format("%H:%M").to_string());
        let (one_, two, three) = (k.o.clone(), k.o.clone(), k.o.clone());
        let edge = |id: &'static str| div().id(id).absolute().left_0().w_full().h(px(5.)).cursor(CursorStyle::ResizeUpDown);
        // A time that has no room is left out rather than cut.
        let last = k.place.left + k.place.wide > 0.999;
        let room = if one > 0. { one * k.place.wide - f32::from(px(if last { 16. } else { 13. })) } else { f32::MAX };
        let small = if on { white() } else if over { tone.old_text } else { tone.small };
        // Not a single letter fits: the bar alone, with the words in the tooltip.
        let title: SharedString = if room < f32::from(px(24.)) { "".into() } else { title };
        let rows = ((clear as f32 / 60. * HOUR - 5.) / 15.).floor().max(1.) as usize;
        let place = rows > 3 && !e.place.is_empty() && !e.place.starts_with("https://");
        let lines = (rows.max(2) - 1 - usize::from(place)).min(3);
        // Text and bar on a light wash of the calendar's color; what is over steps back.
        div().absolute().top(top).h(px(HOUR) * (minutes as f32 / 60.) - gpui_kit::px(1.)).left(self.share(day + f64::from(k.place.left))).w(self.share(f64::from(k.place.wide))).pl(px(1.)).pr(px(if last { 4. } else { 1. }))
            .child(div().id(SharedString::from(format!("event-{}-{}-{}", k.o.event_id, e.start, p.day))).role(Role::Button).aria_label(self.sentence(k.o)).aria_selected(on).test_support()
                .relative().size_full().when(room < 60., |d| { let t = format!("{} · {}", named(&e.title), span(z, e.start, e.end)); d.tooltip(move |window, cx| Tooltip::new(t.clone()).build(window, cx)) }).overflow_hidden().rounded(px(5.)).bg(c.background).cursor_pointer().when(gone, |d| d.opacity(0.4))
                .when(k.place.over, |d| d.shadow(vec![BoxShadow { color: c.background, offset: point(gpui_kit::px(0.), gpui_kit::px(0.)), blur_radius: gpui_kit::px(0.), spread_radius: gpui_kit::px(1.5), inset: false }]))
                .child(v_flex().size_full().rounded(px(5.)).pl(px(8.)).pr(px(3.)).py(px(if tiny { 0. } else if minutes < 40 { 1. } else { 3. })).map(|d| if tiny { d.text_size(px(10.)).line_height(px(11.5)) } else { d.text_size(px(11.5)).line_height(px(15.)) })
                    .map(|d| if on { d.bg(tone.full).text_color(white()) } else { d.bg(if over { tone.old } else if open { tone.open } else { tone.wash }).text_color(if over { tone.old_text } else { tone.text }).hover(|s| s.bg(if over { tone.wash } else { tone.hover })) })
                    .map(|d| if minutes < 40 {
                        let fits = wide(&title, 11.5, FontWeight::MEDIUM, window, cx) + f32::from(px(7.)) + digits[1] <= room;
                        d.child(h_flex().w_full().gap(px(5.)).child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title)).when(fits, |d| d.child(div().flex_none().text_color(small).child(start))))
                    } else {
                        // A word is never broken over two lines. What has no room ends in dots, as everywhere.
                        let whole_words = lines > 1 && title.split_whitespace().all(|w| wide(w, 11.5, FontWeight::MEDIUM, window, cx) <= room);
                        let time = if digits[0] <= room { Some(format!("{start}–{}", z.clock(e.end).format("%H:%M"))) } else if digits[1] <= room { Some(start) } else { None };
                        // The airline is shown only where that takes nothing from the words.
                        let (mut before, mut below) = (None, None);
                        if let Some(f) = self.cal.flying.iter().find(|f| f.0 == k.o.event_id).filter(|_| !title.is_empty()) {
                            let used = if whole_words { lines_of(&title, 11.5, FontWeight::MEDIUM, room, window, cx).min(lines) } else { 1 } + usize::from(time.is_some() && rows > 1) + usize::from(place);
                            let tile = || flights::badge::badge(&f.1, &f.2, 14., cx);
                            if wide(&title, 11.5, FontWeight::MEDIUM, window, cx) + f32::from(px(25.)) <= room { before = tile() } else if used < rows { below = tile() }
                        }
                        d.child(h_flex().flex_none().w_full().gap(px(5.)).children(before).child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).map(|d| if whole_words { d.line_clamp(lines).text_ellipsis() } else { d.truncate() }).child(title))).children(time.filter(|_| rows > 1).map(|t| div().flex_none().text_color(small).child(t)))
                            .when(place, |d| d.child(div().flex_none().w_full().truncate().text_color(small).child(e.place.clone())))
                            .children(below.map(|b| h_flex().flex_none().pt(px(1.)).child(b)))
                    }))
                .child(div().absolute().left_0().top_0().h_full().w(px(3.)).rounded_l(px(5.)).bg(tone.bar))
                .when(open && !on, |d| d.border_1().border_dashed().border_color(tone.bar.opacity(0.7)))
                .capture_any_mouse_down(self.pointed(k.o, cx))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&one_, None, e, window, cx)))
                .when(p.first, |d| d.child(edge("from").top_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&two, Some(true), e, window, cx)))))
                .when(p.last, |d| d.child(edge("to").bottom_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&three, Some(false), e, window, cx))))))
            .into_any_element()
    }

    /// The line that is typed, low enough to leave free what it means, and that in words on both clocks.
    fn writing_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(w) = &self.cal.writing else { return Empty.into_any_element() };
        let c = cx.theme().colors;
        let here = Zone::here();
        let empty = w.input.read(cx).value().trim().is_empty();
        let lines: Vec<AnyElement> = w.lines.iter().enumerate().map(|(i, t)| {
            let odd = !t.unread.is_empty();
            let time = if odd { String::new() } else if t.all_day { span_of_days(t.start, t.end) } else { span(&here, t.start, t.end) };
            // The place named first, then the other clocks beside the hours.
            let mut there: Vec<&Zone> = t.zone.iter().chain(&self.cal.zones).filter(|z| !odd && !t.all_day && z.offset(t.start) != here.offset(t.start)).collect();
            let mut seen = vec![];
            there.retain(|z| { let o = z.offset(t.start); let new = !seen.contains(&o); seen.push(o); new });
            let more = there.into_iter().map(|z| span_there(z, t.start, t.end)).chain((t.offered && !odd).then(|| t!("The next free half hour. Add a time to choose another").to_string())).collect::<Vec<_>>();
            let said = format!("{}{}{time}{}", if t.title.is_empty() { t!("New event").into() } else { named(&t.title) }, if odd { "" } else { " · " }, more.iter().map(|m| format!(" · {m}")).collect::<String>());
            v_flex().id(("written", i)).role(Role::ListBoxOption).aria_label(said).aria_selected(i == w.at).test_support().px_2().py_1().rounded_md().cursor_pointer().when(i == w.at && w.lines.len() > 1, |d| d.bg(c.accent))
                .child(h_flex().gap_2().child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(if t.title.is_empty() { t!("New event").into() } else { named(&t.title) })).child(div().flex_none().child(time)))
                .children(more.into_iter().map(|m| div().text_size(px(12.)).text_color(c.muted_foreground).child(m)))
                .on_click(cx.listener(move |this, _, window, cx| { if let Some(w) = &mut this.cal.writing { w.at = i } this.keep_written(window, cx) })).into_any_element()
        }).collect();
        let ask = w.lines.first().and_then(|t| if t.unread.is_empty() || t.ask.is_some() { t.ask.clone() } else { Some(which_day(&t.unread)) });
        deferred(div().absolute().bottom(px(14.)).left(self.clocks()).right_0().px_3().flex().justify_center().child(v_flex().id("writing-card").test_support().key_context("NamingEvent TypedEvent").occlude().w_full().max_w(px(520.)).p_2().gap_1().rounded_lg().shadow_lg().border_1().border_color(c.border).bg(c.background)
            .on_action(cx.listener(|this, _: &Forget, window, cx| this.forget_naming(window, cx))).on_action(cx.listener(|this, _: &After, _, cx| this.choose_written(1, cx))).on_action(cx.listener(|this, _: &Before, _, cx| this.choose_written(-1, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Input::new(&w.input).appearance(false).text_size(px(15.)).aria_label(t!("New event")))
            .on_action(cx.listener(|this, _: &More, window, cx| this.new_in_full(window, cx)))
            .children(ask.map(|a| div().px_2().text_size(px(12.)).text_color(c.muted_foreground).child(a)))
            .children(lines)
            .when(empty, |d| d.child(div().px_2().pb_1().text_size(px(12.)).text_color(c.muted_foreground).child(t!("A time, a length, a place on earth and “every Monday” are understood, in any order."))))
            .child(h_flex().px_1().child(Button::new("write-more").ghost().xsmall().label(t!("All details…")).tooltip(crate::keys::pretty("cmd-enter")).on_click(cx.listener(|this, _, window, cx| this.new_in_full(window, cx)))))
        )).with_priority(1).into_any_element()
    }
}
