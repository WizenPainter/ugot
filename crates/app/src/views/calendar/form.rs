//! When the event in the panel is: a day and a time for each end, whole days, places, and how it repeats. All of it can be
//! clicked and typed, and stands on the days at once. What it means is worked out in `ugot_core::calendar::edit` and `pattern`.

use super::*;
use super::side::Panel;
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{days::number, edit, pattern::{self, End, Pattern, Unit}, usual, words::own_day};

actions!(picking, [Earlier, Later, DayBefore, DayAfter, WeekBefore, WeekAfter, MonthBefore, MonthAfter]);
pub(super) fn bind(cx: &mut App) {
    let (time, day) = (Some("PickTime > Input"), Some("PickDay > Input"));
    cx.bind_keys([KeyBinding::new("up", Earlier, time), KeyBinding::new("down", Later, time),
        KeyBinding::new("left", DayBefore, day), KeyBinding::new("right", DayAfter, day), KeyBinding::new("up", WeekBefore, day), KeyBinding::new("down", WeekAfter, day), KeyBinding::new("pageup", MonthBefore, day), KeyBinding::new("pagedown", MonthAfter, day)])
}

/// Which day is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field { Start, End, Until }
/// What is unfolded over the panel.
pub(super) enum Open { Day(Month), Time(Times) }
pub(super) struct Month { field: Field, /// The first of the month shown, and the day the keys are on.
    first: i32, at: i32, input: Entity<InputState>, _sub: Subscription }
pub(super) struct Times { end: bool, /// The event before anything was typed here.
    before: EventDraft, /// Something is typed, and whether it is understood.
    typed: Option<bool>, at: usize, scroll: ScrollHandle }
/// The numbers of a pattern: every how many, and how many times.
pub(super) struct Numbers { every: Entity<InputState>, times: Entity<InputState>, _subs: Vec<Subscription> }

/// Why what stands there is no day for this.
fn odd(text: &str) -> String { if typed::day(text).is_some() { t!("The end is before the start").into() } else { not_a_day() } }
/// With a way to write it that is always understood.
fn not_a_day() -> String { t!("Which day is that? Try “{}”, or choose it.", ugot_core::format::write(&ugot_core::format::local(now_ms()), ugot_core::format::DAY_AND_YEAR)) }

/// How one day of a small month looks.
#[derive(Clone, Copy, Default)]
pub(super) struct Look { pub on: bool, pub at: bool, pub between: bool, pub off: bool, pub dot: bool }

pub(super) fn month_of(day: i32) -> i32 { let d = date(day); number(d.with_day(1).unwrap_or(d)) }
/// The same day of another month, or its last one.
pub(super) fn months_on(day: i32, by: i32) -> i32 { let (d, n) = (date(day), chrono::Months::new(by.unsigned_abs())); number(if by > 0 { d.checked_add_months(n) } else { d.checked_sub_months(n) }.unwrap_or(d)) }
fn week_begin() -> u8 { first_weekday().num_days_from_monday() as u8 }
/// "Mon 5 Jan 2027".
/// A weekday in as few letters as its language allows: beside a number, 月 says as much as 月曜日.
pub(super) fn weekday(day: i32) -> String {
    let w = format::write_there(date(day).and_time(Default::default()), format::WEEKDAY);
    w.trim_start_matches(['周', '週']).trim_end_matches("曜日").trim_end_matches("요일").trim_end_matches('.').to_string()
}
pub(super) fn day_name(day: i32) -> String { let t = date(day); format!("{} {}", format::write_there(t.and_time(Default::default()), format::WEEKDAY_AND_DAY), t.year()) }

impl Ugot {
    pub(super) fn both_clocks(&self, p: &Panel) -> (Zone, Zone) { edit::clocks(&p.draft, &p.o.event, self.cal.zone()) }
    /// Another time for the event in the panel, seen on the days at once.
    pub(super) fn retime(&mut self, f: impl FnOnce(&mut EventDraft, &Zone, &Zone), window: &mut Window, cx: &mut Context<Self>) {
        let view = self.cal.zone().clone();
        let Some(p) = &mut self.cal.panel else { return };
        let (a, b) = edit::clocks(&p.draft, &p.o.event, &view);
        let before = own_day(&p.draft);
        f(&mut p.draft, &a, &b);
        if p.new || p.draft.repeats != p.o.event.repeats { edit::follow(&mut p.draft, before) }
        let d = p.draft.clone();
        self.write_times(window, cx);
        if !edit::wrong(&d) { self.cal.show_event(&d, cx) }
        cx.notify()
    }
    /// The fields say what the draft says, except the one that is being typed in.
    pub(super) fn write_times(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let (a, b) = self.both_clocks(p);
        let typing = match &p.open { Some(Open::Time(t)) if t.typed.is_some() => Some(t.end), _ => None };
        let new: Vec<_> = [edit::from(&p.draft, &a).1, edit::to(&p.draft, &b).1].into_iter().enumerate().filter(|(i, _)| typing != Some(*i == 1)).map(|(i, m)| (p.times[i].clone(), edit::written(m))).collect();
        for (f, text) in new { if f.read(cx).value() != text.as_str() { f.update(cx, |s, cx| s.set_value(text, window, cx)) } }
    }

    // ------------------------------------------------------------ times

    pub(super) fn time_event(&mut self, end: bool, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let (mine, typing) = match &p.open { Some(Open::Time(t)) if t.end == end => (true, t.typed), _ => (false, None) };
        let field = p.times[usize::from(end)].clone();
        match e {
            InputEvent::Focus => { if !mine { self.open_times(end, cx) } field.update(cx, |s, cx| s.select_all(window, cx)) }
            InputEvent::Blur => if mine { self.fold(false, window, cx); },
            InputEvent::Change => {
                let (a, b) = self.both_clocks(p);
                let text = field.read(cx).value().to_string();
                // Written by Ugot itself.
                if typing.is_none() && text == edit::written(if end { edit::to(&p.draft, &b).1 } else { edit::from(&p.draft, &a).1 }) { return }
                if !mine { self.open_times(end, cx) }
                self.type_time(&text, window, cx)
            }
            InputEvent::PressEnter { .. } => {
                if !mine { self.save_panel(window, cx); return }
                if typing == Some(false) { return }
                self.fold(false, window, cx);
                field.update(cx, |s, cx| s.select_all(window, cx))
            }
        }
    }
    fn open_times(&mut self, end: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.cal.panel else { return };
        p.open = Some(Open::Time(Times { end, before: p.draft.clone(), typed: None, at: 0, scroll: ScrollHandle::new() }));
        self.near_time(cx)
    }
    /// The times to choose from, each with what stands beside it.
    fn times(&self, p: &Panel, t: &Times) -> Vec<(i64, String, String)> {
        let (a, b) = edit::clocks(&t.before, &p.o.event, self.cal.zone());
        let day = edit::from(&t.before, &a).0;
        if t.end { edit::ends(&t.before, &b).into_iter().map(|at| (at, edit::written(spot(&b, at).1), edit::length(at - t.before.start))).collect() }
        else { edit::starts().map(|m| (moment(&a, day, m), edit::written(m), String::new())).collect() }
    }
    /// The line of the list that is nearest to the time the event has now.
    fn near_time(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let Some(Open::Time(t)) = &p.open else { return };
        let now = if t.end { p.draft.end } else { p.draft.start };
        let i = self.times(p, t).iter().rposition(|x| x.0 <= now).unwrap_or(0);
        t.scroll.scroll_to_item(i);
        if let Some(Open::Time(t)) = self.cal.panel.as_mut().and_then(|p| p.open.as_mut()) { t.at = i }
        cx.notify()
    }
    fn type_time(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.cal.zone().clone();
        let Some(p) = &mut self.cal.panel else { return };
        let Some(Open::Time(t)) = &mut p.open else { return };
        let (mut d, text) = (t.before.clone(), text.trim());
        let (a, b) = edit::clocks(&d, &p.o.event, &view);
        let ok = match edit::time(text) {
            Some(m) if t.end => { edit::end_time(&mut d, &b, m); true }
            Some(m) => { let day = edit::from(&d, &a).0; edit::start(&mut d, &a, day, m); true }
            // More than a time: "fri 9:30 for 45 min".
            None => match typed::change(text, now_ms(), d.start, d.end, &a, first_weekday()).into_iter().find(|t| t.title.is_empty()).filter(|_| !text.is_empty()) {
                Some(new) if t.end => { d.end = new.start; new.start >= d.start && !new.all_day }
                Some(new) => { (d.start, d.end, d.all_day) = (new.start, new.end, new.all_day); if let Some(z) = new.zone.filter(|z| !z.id.is_empty() && !new.all_day) { d.zone = z.id } true }
                None => false,
            },
        };
        t.typed = Some(ok);
        let end = t.end;
        let to = if ok { d } else { t.before.clone() };
        self.retime(move |d, _, _| (d.start, d.end, d.all_day, d.zone) = (to.start, to.end, to.all_day, to.zone), window, cx);
        if ok { self.flight_timed(end) }
        self.near_time(cx)
    }
    fn step_time(&mut self, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let Some(Open::Time(t)) = &p.open else { let end = p.times[1].read(cx).focus_handle(cx).is_focused(window); return self.open_times(end, cx) };
        let (end, all, now) = (t.end, self.times(p, t), if t.end { p.draft.end } else { p.draft.start });
        // From five past the next one is a quarter past.
        let i = if by > 0 { all.iter().position(|x| x.0 > now) } else { all.iter().rposition(|x| x.0 < now) };
        if let Some(i) = i { self.choose_time(end, all[i].0, window, cx) }
    }
    fn choose_time(&mut self, end: bool, at: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Open::Time(t)) = self.cal.panel.as_mut().and_then(|p| p.open.as_mut()) { t.typed = None }
        self.retime(move |d, _, _| if end { d.end = at } else { (d.end, d.start) = (d.end + at - d.start, at) }, window, cx);
        self.flight_timed(end);
        self.near_time(cx)
    }
    /// What is typed for a time or a day is none, in a sentence for the user.
    pub(super) fn unread(&self) -> Option<String> {
        let p = self.cal.panel.as_ref()?;
        if matches!(&p.open, Some(Open::Time(t)) if t.typed == Some(false)) { return Some(t!("Not a time I understand yet").into()) }
        // The last day of a repeating one counts only while it is there.
        p.odd.iter().enumerate().find_map(|(i, x)| x.as_ref().filter(|_| i < 2 || self.pattern_now(p).is_some_and(|q| matches!(q.end, End::On(_))))).map(|x| odd(x))
    }
    /// What is typed as a day counts when the user goes on. What is not understood stays there and is marked.
    pub(super) fn settle_day(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.month_open() else { return };
        let (field, at, text) = (m.field, m.at, m.input.read(cx).value().trim().to_string());
        if text.is_empty() { return }
        if typed::day(&text).is_some() { return self.choose_day(at, window, cx) }
        self.close_days(window, cx);
        if let Some(p) = &mut self.cal.panel { p.odd[field as usize] = Some(text.chars().take(60).collect()) }
        cx.notify()
    }
    fn close_days(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cal.panel.as_mut() else { return };
        if let Some(Open::Day(m)) = p.open.take_if(|o| matches!(o, Open::Day(_))) { if m.input.read(cx).focus_handle(cx).is_focused(window) { p.days[m.field as usize].focus(window, cx) } }
    }
    /// Closes what is unfolded. `back`: as it was before.
    pub(super) fn fold(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !back && self.month_open().is_some_and(|m| !m.input.read(cx).value().trim().is_empty()) { self.settle_day(window, cx); return true }
        let Some(open) = self.cal.panel.as_mut().and_then(|p| p.open.take()) else { return false };
        match open {
            Open::Time(t) => { let b = t.before; if back { self.retime(move |d, _, _| (d.start, d.end, d.all_day, d.zone) = (b.start, b.end, b.all_day, b.zone), window, cx) } else { self.write_times(window, cx) } }
            Open::Day(m) => if m.input.read(cx).focus_handle(cx).is_focused(window) { if let Some(p) = &self.cal.panel { p.days[m.field as usize].focus(window, cx) } }
        }
        cx.notify();
        true
    }

    // ------------------------------------------------------------- days

    fn open_day(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.month_open().map(|m| m.field);
        self.fold(false, window, cx);
        let Some(p) = self.cal.panel.as_ref().filter(|_| was != Some(field)) else { return };
        let (a, b) = self.both_clocks(p);
        let at = match field { Field::Start => edit::from(&p.draft, &a).0, Field::End => edit::to(&p.draft, &b).0, Field::Until => match self.pattern_now(p).map(|q| q.end) { Some(End::On(d)) => d, _ => own_day(&p.draft) } };
        let odd = p.odd[field as usize].clone().unwrap_or_default();
        let at = typed::day(&odd).unwrap_or(at);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("24 dec, next friday…")).default_value(odd));
        let sub = cx.subscribe_in(&input, window, move |this, f, e: &InputEvent, window, cx| {
            let text = f.read(cx).value().to_string();
            let read = typed::day(&text);
            match e {
                InputEvent::Change => { if let (Some(m), Some(day)) = (this.month_open(), read) { (m.at, m.first) = (day, month_of(day)) } cx.notify() }
                InputEvent::PressEnter { .. } if text.trim().is_empty() || read.is_some() => if let Some(day) = this.month_open().map(|m| m.at) { this.choose_day(day, window, cx) },
                _ => {}
            }
        });
        input.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx) });
        if let Some(p) = &mut self.cal.panel { p.open = Some(Open::Day(Month { field, first: month_of(at), at, input, _sub: sub })) }
        cx.notify()
    }
    fn month_open(&mut self) -> Option<&mut Month> { match self.cal.panel.as_mut()?.open.as_mut()? { Open::Day(m) => Some(m), _ => None } }
    /// The arrows go through the days, or through the text where there is some.
    fn step_day(&mut self, days: i32, months: i32, cx: &mut Context<Self>) {
        let Some(m) = self.month_open() else { return };
        if days.abs() == 1 && !m.input.read(cx).value().is_empty() { return cx.propagate() }
        m.at = if months == 0 { m.at + days } else { months_on(m.at, months) };
        m.first = month_of(m.at);
        cx.notify()
    }
    fn choose_day(&mut self, day: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.month_open().map(|m| m.field) else { return };
        // A rule cannot end before it begins. The text stays, and what is wrong stands below it.
        let before = field == Field::Until && self.cal.panel.as_ref().is_some_and(|p| day < own_day(&p.draft));
        self.close_days(window, cx);
        if let Some(p) = &mut self.cal.panel { p.odd[field as usize] = before.then(|| day_name(day)) }
        if before { return cx.notify() }
        match field {
            Field::Start => { self.retime(move |d, a, _| { let m = edit::from(d, a).1; edit::start(d, a, day, m) }, window, cx); self.flight_dated() }
            Field::End => self.retime(move |d, _, b| edit::end_day(d, b, day), window, cx),
            Field::Until => self.repeat(|q, first| q.end = End::On(day.max(first)), cx),
        }
        cx.notify()
    }
    /// A small month to choose a day from, here and in the sidebar.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn small_month(&self, id: &'static str, first: i32, weeks: bool, look: &dyn Fn(i32) -> Look, turn: fn(&mut Self, i32, &mut Context<Self>), pick: Rc<dyn Fn(&mut Self, i32, &mut Window, &mut Context<Self>)>, cx: &mut Context<Self>) -> Div {
        let (c, today) = (cx.theme().colors, self.cal.today());
        let (month, begin) = (date(first), week_of(first, first_weekday()));
        let name = format::write_there(month.and_time(Default::default()), format::MONTH_AND_YEAR);
        let arrow = |n: &'static str, icon: IconName, label: &'static str, by: i32, cx: &mut Context<Self>| Button::new(SharedString::from(format!("{id}-{n}"))).ghost().xsmall().icon(icon).accessibility_label(label).on_click(cx.listener(move |this, _, _, cx| turn(this, by, cx)));
        let cell = || div().flex_1().min_w_0().h(px(24.)).flex().items_center().justify_center().text_size(px(11.5));
        // One or two letters are enough above a column.
        let head = |day: i32| weekday(day).chars().take(2).collect::<String>();
        v_flex().w_full().gap(px(1.))
            .child(h_flex().pb_1().child(div().id(SharedString::from(format!("{id}-name"))).role(Role::Label).aria_label(name.clone()).test_support().flex_1().min_w_0().truncate().pl(px(6.)).font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).child(name))
                .child(arrow("before", IconName::ChevronLeft, t!("Previous month"), -1, cx)).child(arrow("after", IconName::ChevronRight, t!("Next month"), 1, cx)))
            .child(h_flex().when(weeks, |d| d.child(div().flex_none().w(px(16.)))).children((0..7).map(|i| cell().h(px(18.)).text_size(px(10.)).text_color(c.muted_foreground).child(head(begin + i)))))
            .children((0..6).filter(|w| id != "jump" || (0..7).any(|i| date(begin + w * 7 + i).month() == month.month())).map(|w| h_flex().when(weeks, |d| d.child(div().flex_none().w(px(16.)).text_size(px(9.5)).text_color(c.muted_foreground.opacity(0.7)).child(week_number(begin + w * 7).to_string()))).children((0..7).map(|i| {
                let day = begin + w * 7 + i;
                let (k, t, pick) = (look(day), date(day), pick.clone());
                cell().when(k.between, |d| d.bg(c.muted)).child(div().id((id, day as usize)).role(Role::Button).aria_label(format::write_there(t.and_time(Default::default()), format::LONG_DAY)).aria_selected(k.on).test_support().relative().w_full().max_w(px(24.)).h(px(24.)).rounded_full().flex().items_center().justify_center()
                    .map(|d| if k.on { d.bg(c.primary).text_color(c.primary_foreground).font_weight(FontWeight::SEMIBOLD) } else if day == today { d.text_color(c.danger).font_weight(FontWeight::SEMIBOLD) } else { d.text_color(if t.month() == month.month() { c.foreground } else { c.muted_foreground.opacity(0.7) }) })
                    .when(k.at, |d| d.border_1().border_color(c.ring)).when(k.off, |d| d.opacity(0.35))
                    .when(!k.off, |d| d.cursor_pointer().when(!k.on, |d| d.hover(|s| s.bg(c.accent))).on_click(cx.listener(move |this, _, window, cx| pick(this, day, window, cx))))
                    .child(t.day().to_string()).when(k.dot && !k.on, |d| d.child(div().absolute().bottom(px(2.)).size(px(3.)).rounded_full().bg(c.muted_foreground))))
            }))))
    }

    // ---------------------------------------------------------- drawing

    /// Something over the panel, below what it belongs to.
    pub(super) fn over(&self, body: Stateful<Div>, cx: &App) -> Div {
        let c = cx.theme().colors;
        div().absolute().left_0().bottom_0().size_0().child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(body.occlude().mt(px(4.)).rounded_md().shadow_lg().border_1().border_color(c.border).bg(c.popover).text_color(c.popover_foreground).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).test_support())).with_priority(3))
    }
    /// Below the day and the time, what is wrong with the day.
    pub(super) fn day_odd(&self, p: &Panel, field: Field, cx: &App) -> Option<AnyElement> {
        let w = p.odd[field as usize].as_deref().map(odd).filter(|_| !matches!(&p.open, Some(Open::Day(m)) if m.field == field))?;
        Some(div().id("day-odd").role(Role::Alert).aria_label(w.clone()).test_support().w_full().text_size(px(12.)).text_color(cx.theme().colors.danger).child(w).into_any_element())
    }
    pub(super) fn day_button(&self, p: &Panel, field: Field, id: &'static str, label: &'static str, day: i32, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let wrong = p.odd[field as usize].as_deref().map(odd);
        let (name, open) = (p.odd[field as usize].clone().unwrap_or_else(|| day_name(day)), match &p.open { Some(Open::Day(m)) if m.field == field => Some(m), _ => None });
        let (a, b) = self.both_clocks(p);
        let (from, to) = (edit::from(&p.draft, &a).0, edit::to(&p.draft, &b).0);
        let card = open.map(|m| {
            let (at, first) = (m.at, if field == Field::Start { i32::MIN } else { from });
            let look = move |d: i32| Look { on: d == day, at: d == at, between: field != Field::Until && to > from && (from..=to).contains(&d), off: d < first, dot: false };
            let body = v_flex().id("day-picker").role(Role::Group).aria_label(label).key_context("PickDay").w(px(236.)).p_2().gap_1()
                .on_action(cx.listener(|this, _: &DayBefore, _, cx| this.step_day(-1, 0, cx))).on_action(cx.listener(|this, _: &DayAfter, _, cx| this.step_day(1, 0, cx)))
                .on_action(cx.listener(|this, _: &WeekBefore, _, cx| this.step_day(-7, 0, cx))).on_action(cx.listener(|this, _: &WeekAfter, _, cx| this.step_day(7, 0, cx)))
                .on_action(cx.listener(|this, _: &MonthBefore, _, cx| this.step_day(0, -1, cx))).on_action(cx.listener(|this, _: &MonthAfter, _, cx| this.step_day(0, 1, cx)))
                .child(Input::new(&m.input).xsmall().aria_label(format!("{label}: {}", day_name(m.at))))
                .children(Some(m.input.read(cx).value().trim().to_string()).filter(|t| !t.is_empty() && typed::day(t).is_none()).map(|_| div().id("day-unread").role(Role::Status).aria_label(not_a_day()).test_support().text_size(px(12.)).text_color(c.muted_foreground).child(not_a_day())))
                .child(self.small_month("pick", m.first, false, &look, |this, by, cx| this.step_day(0, by, cx), Rc::new(|this, day, window, cx| this.choose_day(day, window, cx)), cx));
            self.over(body, cx)
        });
        div().relative().flex_1().min_w(px(112.)).child(div().id(id).role(Role::Button).aria_label(match &wrong { Some(w) => format!("{label}: {name}. {w}"), None => format!("{label}: {name}") }).test_support().track_focus(&p.days[field as usize]).tab_index(0).h(px(26.)).px(px(7.)).flex().items_center().rounded(px(5.)).border_1().border_color(if wrong.is_some() { c.danger } else if open.is_some() { c.ring } else { c.input }).cursor_pointer().hover(|s| s.bg(c.muted)).focus_visible(|s| s.border_color(c.ring))
            .child(div().min_w_0().truncate().when(wrong.is_some(), |d| d.text_color(c.danger)).child(name)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(move |this, _, window, cx| this.open_day(field, window, cx)))).children(card)
    }
    pub(super) fn time_field(&self, p: &Panel, end: bool, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let label = if end { t!("Time it ends") } else { t!("Time it starts") };
        let open = match &p.open { Some(Open::Time(t)) if t.end == end => Some(t), _ => None };
        let card = open.map(|t| {
            let lines = self.times(p, t).into_iter().enumerate().map(|(i, (at, clock, more))| {
                let (on, said) = (i == t.at, if more.is_empty() { clock.clone() } else { format!("{clock}, {more}") });
                h_flex().id(("time", i)).role(Role::ListBoxOption).aria_label(said).aria_selected(on).test_support().flex_none().h(px(24.)).px_2().gap_2().rounded(px(4.)).cursor_pointer().map(|d| if on { d.bg(c.accent) } else { d.hover(|s| s.bg(c.muted)) })
                    .child(div().flex_none().child(clock)).child(div().flex_none().text_size(px(11.)).text_color(c.muted_foreground).child(more))
                    // Pressing is choosing: the field would lose the focus before a click is one.
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { cx.stop_propagation(); window.prevent_default(); this.choose_time(end, at, window, cx); this.fold(false, window, cx); }))
            }).collect::<Vec<_>>();
            let body = v_flex().id("time-list").w(px(if end { 176. } else { 96. })).p_1();
            self.over(if t.typed == Some(false) { body.child(div().px_1().text_size(px(12.)).text_color(c.muted_foreground).child(t!("Not a time I understand yet"))) } else { body.child(v_flex().id("times").max_h(px(196.)).overflow_y_scroll().track_scroll(&t.scroll).children(lines)) }, cx)
        });
        div().relative().flex_none().w(px(66.)).key_context("PickTime")
            // The field has the focus already when it is clicked again.
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| if !matches!(this.cal.panel.as_ref().and_then(|p| p.open.as_ref()), Some(Open::Time(t)) if t.end == end) { this.fold(false, window, cx); this.open_times(end, cx) }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_action(cx.listener(|this, _: &Earlier, window, cx| this.step_time(-1, window, cx))).on_action(cx.listener(|this, _: &Later, window, cx| this.step_time(1, window, cx)))
            .child(div().h(px(26.)).flex().items_center().rounded(px(5.)).border_1().border_color(if open.is_some() { c.ring } else { c.input }).in_focus(|s| s.border_color(c.ring)).hover(|s| s.bg(c.muted)).child(Input::new(&p.times[usize::from(end)]).appearance(false).small().text_size(px(13.)).aria_label(label))).children(card)
    }
    /// Start, end, whole days and places.
    pub(super) fn when_rows(&self, p: &Panel, cx: &mut Context<Self>) -> Div {
        let (c, d) = (cx.theme().colors, &p.draft);
        let (a, b) = self.both_clocks(p);
        let (from, to, wrong) = (edit::from(d, &a).0, edit::to(d, &b).0, edit::wrong(d));
        let k = edit::keeps(self.origin_of(d.calendar_id));
        let two = !d.end_zone.is_empty();
        let zone = |id: &'static str, text: String, end: bool, cx: &mut Context<Self>| {
            let said = if end && !two { text.clone() } else if end { t!("Ends by the clock in {text}") } else { t!("Starts by the clock in {text}") };
            h_flex().child(div().id(id).role(Role::Button).aria_label(said).test_support().min_w_0().max_w_full().h(px(20.)).px(px(4.)).ml(px(-1.)).flex().items_center().rounded(px(4.)).text_size(px(12.)).text_color(c.muted_foreground).cursor_pointer().focusable().tab_index(0).focus_visible(|s| s.bg(c.muted)).hover(|s| s.bg(c.muted)).child(div().min_w_0().truncate().child(text))
                // Who travels has another clock at the end as well, so from now on that can be chosen too.
                .on_click(cx.listener(move |this, _, window, cx| { if let Some(p) = &mut this.cal.panel { p.zones = true } this.panel_step(move |this, p| this.event_zone_step(p, end), window, cx) })))
        };
        let [odd_start, odd_end] = [Field::Start, Field::End].map(|f| self.day_odd(p, f, cx));
        let line = |label: &'static str, odd: Option<AnyElement>, day: Div, time: Option<Div>, zone: Option<Div>| h_flex().items_start().gap(px(6.)).child(div().flex_none().w(px(54.)).h(px(26.)).flex().items_center().text_color(c.muted_foreground).child(div().truncate().child(label)))
            .child(v_flex().flex_1().min_w_0().child(h_flex().flex_wrap().gap(px(5.)).child(day).children(time).children(odd)).children(zone));
        let hours = !d.all_day;
        v_flex().flex_1().min_w_0().gap(px(4.))
            .child(line(t!("Starts||an event"), odd_start, self.day_button(p, Field::Start, "start-day", t!("Day it starts"), from, cx), hours.then(|| self.time_field(p, false, cx)), hours.then(|| zone("event-zone", a.name.clone(), false, cx))))
            .child(line(t!("Ends||an event"), odd_end, self.day_button(p, Field::End, "end-day", t!("Day it ends"), to, cx), hours.then(|| self.time_field(p, true, cx)), (hours && k.end_zone && (two || p.zones)).then(|| zone("event-end-zone", if two { b.name.clone() } else { t!("Another time zone for the end…").into() }, true, cx))))
            .when(wrong, |x| x.child(div().id("event-wrong").role(Role::Alert).aria_label(t!("The end is before the start")).test_support().text_size(px(12.)).text_color(c.danger).child(t!("The end is before the start"))))
            .child(h_flex().flex_wrap().gap_2().justify_between().child(Switch::new("event-all-day").small().checked(d.all_day).label(t!("All day")).on_click(cx.listener(|this, on: &bool, window, cx| this.switch_days(*on, window, cx))))
                .when(!wrong, |x| { let long = edit::length(d.end - d.start); x.child(div().id("event-length").role(Role::Label).aria_label(long.clone()).test_support().text_size(px(12.)).text_color(c.muted_foreground).child(long)) }))
    }
    /// Where the mouse has put it.
    pub(super) fn place_panel(&mut self, start: i64, end: i64, all_day: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.cal.panel { (p.odd[0], p.odd[1]) = (None, None) }
        if self.cal.panel.as_ref().is_some_and(|p| p.draft.all_day != all_day) { self.switch_days(all_day, window, cx); return self.retime(move |d, _, _| (d.end, d.start) = (start + d.end - d.start, start), window, cx) }
        self.retime(move |d, _, _| (d.start, d.end) = (start, end), window, cx)
    }
    pub(super) fn switch_days(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.fold(false, window, cx);
        let Some((calendar, mut hours)) = self.cal.panel.as_mut().map(|p| (p.draft.calendar_id, p.hours.take())) else { return };
        let alerts = usual::alerts(&self.store, calendar, on);
        self.retime(|d, a, b| edit::all_day(d, on, (a, b), &mut hours, alerts), window, cx);
        if let Some(p) = &mut self.cal.panel { p.hours = hours }
    }
    /// Where the clock of one end hangs. What it shows stays.
    pub(super) fn event_zone_step(&self, p: &Panel, end: bool) -> Step {
        let d = p.draft.clone();
        let (a, b) = self.both_clocks(p);
        let view = self.cal.zone().clone();
        let mut all = vec![Zone::here()];
        for z in self.cal.zones.iter().chain([&a, &b]) { if !z.id.is_empty() && !all.iter().any(|x| x.id == z.id) { all.push(z.clone()) } }
        // What it would be on the clock that the days go by.
        let line = move |z: Zone| {
            let mut then = d.clone();
            edit::zone(&mut then, (&a, &b), &z, end);
            let at = if end { then.end } else { then.start };
            let hint = if z.offset(at) == view.offset(at) { String::new() } else { t!("{} {}||time, place", format::hour(view.clock(at)), view.place()) };
            Entry::new("", z.name.clone(), move |this, window, cx| this.retime(|d, a, b| edit::zone(d, (a, b), &z, end), window, cx)).hint(hint)
        };
        let entries = all.into_iter().map(line.clone()).collect();
        Step { title: if end { t!("Time zone of the end") } else { t!("Time zone") }.into(), placeholder: t!("City or country").into(), entries, only_typed: true, note: t!("It keeps its hour there when the clocks change.").into(),
            typed: Some(Rc::new(move |text| { let f: Vec<Entry> = zones::find(&zones::plain(text)).zones.into_iter().filter(|z| !z.id.is_empty()).map(line.clone()).collect(); if f.is_empty() { vec![Entry::text(t!("No place I know. Try the largest city nearby."))] } else { f } })), ..Default::default() }
    }

    // ---------------------------------------------------------- repeats

    /// The rule as it is after the event went to another day.
    pub(super) fn rule_now(&self, p: &Panel) -> String { if p.new || p.draft.repeats != p.o.event.repeats { p.draft.repeats.clone() } else { pattern::moved(&p.draft.repeats, own_day(&p.o.event), own_day(&p.draft)) } }
    fn pattern_now(&self, p: &Panel) -> Option<Pattern> { let r = self.rule_now(p); if r.is_empty() { None } else { Pattern::read(&r, &p.draft) } }
    fn repeat(&mut self, f: impl FnOnce(&mut Pattern, i32), cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let day = own_day(&p.draft);
        let mut q = self.pattern_now(p).unwrap_or_else(|| Pattern::usual(Unit::Week, day));
        f(&mut q, day);
        let rule = q.write(&p.draft, week_begin());
        self.alter(|d| d.repeats = rule, cx)
    }
    pub(super) fn unfold_repeats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        if p.numbers.is_some() { if let Some(p) = &mut self.cal.panel { p.numbers = None } return cx.notify() }
        let now = self.pattern_now(p);
        let (every, times) = (now.as_ref().map_or(1, |q| q.every), match now.as_ref().map(|q| q.end) { Some(End::Times(n)) => n, _ => 10 });
        let field = |n: u32, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(n.to_string()));
        let (every, times) = (field(every, window, cx), field(times, window, cx));
        let subs = [&every, &times].into_iter().enumerate().map(|(i, f)| cx.subscribe_in(f, window, move |this, f, e: &InputEvent, window, cx| match e {
            InputEvent::Change => if let Some(n) = f.read(cx).value().trim().parse::<u32>().ok().filter(|n| *n > 0) { this.number(i, n, cx) },
            InputEvent::PressEnter { .. } => { this.save_panel(window, cx); }
            _ => {}
        })).collect();
        if let Some(p) = &mut self.cal.panel { p.numbers = Some(Numbers { every, times, _subs: subs }) }
        cx.notify()
    }
    /// Every how many, 0, or how many times, 1.
    fn number(&mut self, which: usize, n: u32, cx: &mut Context<Self>) { self.repeat(|q, _| if which == 0 { q.every = n.min(pattern::MOST_EVERY) } else if let End::Times(_) = q.end { q.end = End::Times(n.min(pattern::MOST_TIMES)) }, cx) }
    fn count(&mut self, which: usize, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(n) = self.cal.panel.as_ref().and_then(|p| p.numbers.as_ref()) else { return };
        let f = if which == 0 { n.every.clone() } else { n.times.clone() };
        let n = (f.read(cx).value().trim().parse::<i32>().unwrap_or(1) + by).clamp(1, pattern::MOST_TIMES as i32);
        f.update(cx, |s, cx| s.set_value(n.to_string(), window, cx));
        self.number(which, n as u32, cx)
    }
    /// The parts of a pattern as buttons, and what comes of it.
    pub(super) fn repeat_rows(&self, p: &Panel, n: &Numbers, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, d) = (cx.theme().colors, &p.draft);
        let (rule, day, q) = (self.rule_now(p), own_day(d), self.pattern_now(p));
        let unit = q.as_ref().map(|q| q.unit);
        let chip = |id: String, label: String, on: bool| Button::new(SharedString::from(id)).xsmall().map(|b| if on { b.primary() } else { b.outline() }).label(label.clone()).accessibility_label(if on { t!("{label}, chosen||an option") } else { label });
        let units = [(None, t!("Never||repeats")), (Some(Unit::Day), t!("Day")), (Some(Unit::Week), t!("Week")), (Some(Unit::Month), t!("Month")), (Some(Unit::Year), t!("Year"))].into_iter().enumerate().map(|(i, (u, label))| chip(format!("repeat-{i}"), label.into(), if rule.is_empty() { u.is_none() } else { u.is_some() && u == unit }).on_click(cx.listener(move |this, _, _, cx| match u {
            None => this.alter(|d| d.repeats.clear(), cx),
            Some(u) => { let new = this.cal.panel.as_ref().is_some_and(|p| this.pattern_now(p).is_none()); this.repeat(|q, day| if new || q.unit != u { *q = Pattern { end: q.end, every: q.every, ..Pattern::usual(u, day) } }, cx) }
        }))).collect::<Vec<_>>();
        let small = |t: String| div().min_w_0().text_size(px(12.)).text_color(c.muted_foreground).child(t);
        let number = |id: &'static str, which: usize, f: &Entity<InputState>, label: &'static str, cx: &mut Context<Self>| h_flex().flex_none().gap(px(2.))
            .child(Button::new(SharedString::from(format!("{id}-less"))).ghost().xsmall().icon(IconName::Minus).accessibility_label(t!("Less")).on_click(cx.listener(move |this, _, window, cx| this.count(which, -1, window, cx))))
            .child(div().w(px(40.)).child(Input::new(f).xsmall().aria_label(label)))
            .child(Button::new(SharedString::from(format!("{id}-more"))).ghost().xsmall().icon(IconName::Plus).accessibility_label(t!("More")).on_click(cx.listener(move |this, _, window, cx| this.count(which, 1, window, cx))));
        let mut v = v_flex().id("repeat-rows").w_full().gap(px(7.)).pb_1().child(h_flex().flex_wrap().gap_1().children(units));
        if let Some(q) = &q {
            let many = i64::from(q.every);
            v = v.child(h_flex().flex_wrap().gap(px(5.)).child(small(t!("Every||so many weeks").into())).child(number("repeat-every", 0, &n.every, t!("Every how many?"), cx))
                .child(small(match q.unit { Unit::Day => n!(many, "day||every so many", "days||every so many"), Unit::Week => n!(many, "week||every so many", "weeks||every so many"), Unit::Month => n!(many, "month||every so many", "months||every so many"), Unit::Year => n!(many, "year||every so many", "years||every so many") })));
            if q.unit == Unit::Week {
                let first = week_of(day, first_weekday());
                v = v.child(h_flex().flex_wrap().gap(px(3.)).children((0..7).map(|i| {
                    let t = date(first + i);
                    let w = t.weekday().num_days_from_monday() as u8;
                    chip(format!("weekday-{w}"), format::write_there(t.and_time(Default::default()), format::WEEKDAY), q.weekdays.contains(&w)).on_click(cx.listener(move |this, _, _, cx| this.repeat(|q, _| if !q.weekdays.contains(&w) { q.weekdays.push(w) } else if q.weekdays.len() > 1 { q.weekdays.retain(|x| *x != w) }, cx)))
                })));
            }
            if matches!(q.unit, Unit::Month | Unit::Year) {
                let mut all = pattern::places(day);
                if !all.contains(&q.place) { all.push(q.place) }
                v = v.child(h_flex().flex_wrap().gap_1().children(all.into_iter().enumerate().map(|(i, at)| chip(format!("place-{i}"), at.say(), at == q.place).on_click(cx.listener(move |this, _, _, cx| this.repeat(|q, _| q.place = at, cx))))));
            }
            let times = matches!(q.end, End::Times(_));
            v = v.child(h_flex().flex_wrap().gap_1().child(small(t!("Ends||repeating").into())).child(chip("end-never".into(), t!("Never||ends").into(), q.end == End::Never).on_click(cx.listener(|this, _, _, cx| this.repeat(|q, _| q.end = End::Never, cx))))
                .child(chip("end-on".into(), t!("On a date").into(), matches!(q.end, End::On(_))).on_click(cx.listener(|this, _, _, cx| this.repeat(|q, day| if !matches!(q.end, End::On(_)) { q.end = End::On(pattern::later(q.unit, day)) }, cx))))
                .child(chip("end-times".into(), t!("After a number of times").into(), times).on_click(cx.listener(|this, _, _, cx| { let n = this.cal.panel.as_ref().and_then(|p| p.numbers.as_ref()).and_then(|n| n.times.read(cx).value().trim().parse().ok()).unwrap_or(10); this.repeat(|q, _| q.end = End::Times(n), cx) }))));
            if let End::On(last) = q.end { v = v.child(h_flex().child(self.day_button(p, Field::Until, "until-day", t!("Last day it may be on"), last, cx))).children(self.day_odd(p, Field::Until, cx)) }
            if times { v = v.child(h_flex().gap(px(5.)).child(small(t!("After||so many times").into())).child(number("repeat-times", 1, &n.times, t!("How many times?"), cx)).child(small(t!("times||repeats").into()))) }
            v = v.children(q.note(day).map(small));
        }
        if !rule.is_empty() {
            let z = self.both_clocks(p).0;
            let next = pattern::next(&rule, &self.first_time(p), 5);
            let said = next.iter().take(4).map(|t| format::write_there(if d.all_day { date(whole_day(*t)).and_time(Default::default()) } else { z.clock(*t) }, format::WEEKDAY_AND_DAY)).collect::<Vec<_>>().join(", ");
            let said = if next.len() > 4 { format!("{said}…") } else { said };
            v = v.child(small(said.clone()).id("repeat-next").role(Role::Label).aria_label(t!("Next: {said}||dates")).test_support());
        }
        v.test_support()
    }
    /// With its first time on a day that the rule names, where it is new.
    pub(super) fn first_time(&self, p: &Panel) -> EventDraft {
        let mut d = EventDraft { repeats: self.rule_now(p), ..p.draft.clone() };
        if p.new && !d.repeats.is_empty() { let (a, by) = (self.both_clocks(p).0, pattern::begins(&d.repeats, &d) - own_day(&d)); if by > 0 { let (day, m) = edit::from(&d, &a); edit::start(&mut d, &a, day + by, m) } }
        d
    }
}

/// By ISO 8601: of the Thursday in it.
pub(super) fn week_number(first: i32) -> u32 { let day = (0..7).map(|i| date(first + i)).find(|d| d.weekday() == Weekday::Thu).unwrap_or_else(|| date(first)); day.iso_week().week() }
