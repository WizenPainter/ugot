//! Six weeks at once. Days are moved by the week here; an event that is pulled to another day keeps its hour.

use super::*;
use crate::calendar::{number, rows};
use crate::theme::px;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;

/// So many days are a month.
pub(super) const MONTH: i32 = 42;
/// One line in a day, and what its number takes above them.
const LINE: f32 = 18.;
const HEAD: f32 = 25.;

enum Slot<'a> { Event(&'a Occurrence, i32), Mail(usize, &'a Planned, i32) }

impl Cal {
    pub(super) fn is_month(&self) -> bool { self.days == MONTH }
    /// The month that is looked at, by its first day.
    pub(super) fn month(&self) -> i32 { let d = date(self.heading() + 20); number(d.with_day(1).unwrap_or(d)) }
    pub(super) fn week_high(&self) -> f32 { f32::from(self.area.get().size.height).max(60.) / 6. }
    /// Where a day stands from left to right, of one.
    pub(super) fn column(&self, day: i32) -> f32 { if self.is_month() { (day - week_of(day, first_weekday())) as f32 / 7. } else { ((f64::from(day) - self.left) / f64::from(self.days)) as f32 } }
    pub(super) fn day_under(&self, p: Point<Pixels>) -> i32 {
        let a = self.area.get();
        let col = (f32::from(p.x - a.left()) / f32::from(a.size.width).max(1.)).clamp(0., 0.9999) * 7.;
        let down = f64::from(f32::from(p.y - a.top()).clamp(0., f32::from(a.size.height) - 1.) / self.week_high()) * 7.;
        week_of((self.left + down).floor() as i32, first_weekday()) + col as i32
    }
}

impl Ugot {
    /// By weeks, and to rest on a whole one.
    pub(super) fn wheel_month(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.cal.glide = None;
        self.cal.left -= f64::from(dy / self.cal.week_high()) * 7.;
        self.cal.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let _ = this.update(cx, |this, cx| if this.cal.is_month() { let to = week_of((this.cal.left + 3.5).floor() as i32, first_weekday()); this.cal.go_to(to, cx); cx.notify() });
        }));
        cx.notify()
    }
    pub(super) fn month_names(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let first = week_of(self.cal.heading(), first_weekday());
        h_flex().h(px(28.)).flex_none().border_b_1().border_color(c.border).children((0..7).map(|i| {
            let t = date(first + i).and_time(Default::default());
            div().id(("weekday", i as usize)).role(Role::ColumnHeader).aria_label(format::write_there(t, format::WEEKDAY)).test_support().flex_1().min_w_0().px(px(8.)).truncate().text_right().text_color(c.muted_foreground).child(format::write_there(t, format::WEEKDAY))
        }))
    }
    pub(super) fn weeks(&self, ghost: Option<&Ghost>, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, z, today, now) = (cx.theme().colors, self.cal.zone().clone(), self.cal.today(), now_ms());
        let (left, tall, month) = (self.cal.left, self.cal.week_high(), date(self.cal.month()).month());
        let (line, head) = (f32::from(px(LINE)), f32::from(px(HEAD)));
        let slots = (((tall - head) / line).floor().max(0.)) as usize;
        let first = week_of(left.floor() as i32, first_weekday());
        // Whole days and what takes a day or more are bars, the rest one line each on the day it begins.
        let days_of = |start: i64, end: i64, all: bool| if all { (whole_day(start), whole_day(end) - 1) } else { (spot(&z, start).0, spot(&z, (end - 1).max(start)).0) };
        let long = |o: &Occurrence| o.event.all_day || o.event.end - o.event.start >= MS;
        let bars: Vec<(&Occurrence, i32, i32)> = self.cal.events.iter().filter(|o| long(o)).map(|o| { let (a, b) = days_of(o.event.start, o.event.end, o.event.all_day); (o, a, b.max(a)) }).collect();
        let mut out: Vec<AnyElement> = vec![];
        for week in (first..).step_by(7).take_while(|w| f64::from(*w) < left + f64::from(MONTH)) {
            let top = ((f64::from(week) - left) / 7.) as f32 * tall;
            let here: Vec<_> = bars.iter().filter(|b| b.1 < week + 7 && b.2 >= week).collect();
            let at = rows(&here.iter().map(|b| (b.1.max(week), b.2.min(week + 6))).collect::<Vec<_>>());
            let mut full: Vec<Vec<usize>> = vec![vec![]; 7];
            for (b, row) in here.iter().zip(&at) { for d in b.1.max(week)..=b.2.min(week + 6) { full[(d - week) as usize].push(*row) } }
            let singles: Vec<Vec<Slot>> = (week..week + 7).map(|d| {
                let mut all: Vec<Slot> = self.cal.events.iter().filter(|o| !long(o)).filter_map(|o| { let (day, m) = spot(&z, o.event.start); (day == d).then_some(Slot::Event(o, m)) }).collect();
                all.extend(self.cal.planned.iter().enumerate().filter_map(|(i, p)| { let (day, m) = spot(&z, marks::at(p)); (day == d).then_some(Slot::Mail(i, p, m)) }));
                all.sort_by_key(|s| match s { Slot::Event(_, m) | Slot::Mail(_, _, m) => *m });
                all
            }).collect();
            // A day with more than fits keeps its last line for saying so.
            let room: Vec<usize> = (0..7).map(|i| if full[i].len() + singles[i].len() > slots || full[i].iter().any(|r| *r >= slots) { slots.saturating_sub(1) } else { slots }).collect();
            let place = |day: i32, days: i32, row: usize| div().absolute().top(gpui_kit::px(top + head + line * row as f32)).h(gpui_kit::px(line - 2.)).left(relative((day - week) as f32 / 7.)).w(relative(days as f32 / 7.)).pl(px(2.)).pr(px(4.));
            for i in 0..7 {
                let d = week + i;
                let t = date(d);
                let (on, mine) = (d == today, t.month() == month);
                let label = if t.day() == 1 { format::write_there(t.and_time(Default::default()), format::DAY) } else { t.day().to_string() };
                out.push(div().absolute().top(gpui_kit::px(top)).left(relative(i as f32 / 7.)).w(relative(1. / 7.)).h(gpui_kit::px(tall)).border_b_1().border_color(c.border).when(i > 0, |x| x.border_l_1()).when(t.weekday().number_from_monday() > 5, |x| x.bg(c.muted.opacity(0.45)))
                    .when(i == 0 && habits::now().week_numbers, |x| { let n = super::form::week_number(week); x.child(div().id(("week", week as usize)).role(Role::Label).aria_label(t!("Week {n}||its number")).test_support().absolute().left(px(6.)).top(px(5.)).text_size(px(10.)).text_color(c.muted_foreground.opacity(0.8)).child(n.to_string())) })
                    .child(h_flex().justify_end().px(px(5.)).pt(px(2.)).child(div().id(("month-day", d as usize)).role(Role::Button).aria_label(format::write_there(t.and_time(Default::default()), format::LONG_DAY)).test_support().h(px(20.)).min_w(px(20.)).px(px(5.)).flex().items_center().justify_center().rounded_full().text_size(px(12.)).cursor_pointer()
                        .map(|x| if on { x.bg(c.primary).text_color(c.primary_foreground).font_weight(FontWeight::SEMIBOLD) } else { x.text_color(if mine { c.foreground } else { c.muted_foreground }).hover(|s| s.bg(c.muted)) }).child(label)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| { this.cal.chosen = None; this.show_one(d, cx) })))).into_any_element());
                // What a line is free for, from above.
                let free: Vec<usize> = (0..room[i as usize]).filter(|r| !full[i as usize].contains(r)).collect();
                for (s, row) in singles[i as usize].iter().zip(&free) { out.push(place(d, 1, *row).child(match s { Slot::Event(o, _) => self.month_line(o, self.cal.gone(o), now, cx), Slot::Mail(n, p, _) => self.month_mail(*n, p, cx) }).into_any_element()) }
                let hidden = singles[i as usize].len().saturating_sub(free.len()) + full[i as usize].iter().filter(|r| **r >= room[i as usize]).count();
                if hidden > 0 && slots > 0 {
                    let all = hidden == singles[i as usize].len() + full[i as usize].len();
                    // Where the words have no room there is a dot for each.
                    let dots: Vec<Hsla> = here.iter().filter(|b| b.1 <= d && b.2 >= d).map(|b| self.cal.tone_of(&b.0.event).bar).chain(singles[i as usize].iter().map(|s| match s { Slot::Event(o, _) => self.cal.tone_of(&o.event).bar, Slot::Mail(..) => c.muted_foreground })).collect();
                    let text = if all { n!(hidden, "{n} event", "{n} events") } else { t!("{hidden} more").into() };
                    out.push(place(d, 1, slots - 1).child(div().id(("month-more", d as usize)).role(Role::Button).test_support().aria_label(text.clone()).size_full().px(px(6.)).truncate().rounded(px(4.)).text_size(px(11.)).text_color(c.muted_foreground).cursor_pointer().hover(|s| s.bg(c.muted)).map(|x| if !all || self.wide_days() { x.child(text) } else { x.child(h_flex().h_full().gap(px(3.)).children(dots.into_iter().take(5).map(|c| div().flex_none().size(px(6.)).rounded_full().bg(c)))) })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(move |this, _, _, cx| { this.cal.chosen = None; this.show_one(d, cx) }))).into_any_element());
                }
            }
            for ((o, a, b), row) in here.into_iter().zip(at) {
                let (begins, ends) = (*a >= week, *b <= week + 6);
                let (a, b) = ((*a).max(week), (*b).min(week + 6));
                if (a..=b).any(|d| row >= room[(d - week) as usize]) { if row >= slots.saturating_sub(1) { continue } }
                let (tone, on, over, one) = (self.cal.tone_of(&o.event), self.cal.chosen == Some((o.event_id, o.event.start)), o.event.end < now, (*o).clone());
                let (two, three) = (one.clone(), one.clone());
                let edge = |id: &'static str| div().id(id).absolute().top_0().h_full().w(px(5.)).cursor(CursorStyle::ResizeLeftRight);
                out.push(place(a, b - a + 1, row).child(h_flex().id(SharedString::from(format!("event-{}-{}-{a}", o.event_id, o.event.start))).role(Role::Button).aria_label(self.sentence(o)).aria_selected(on).test_support().relative().size_full().px(px(6.)).rounded(px(4.)).text_size(px(11.5)).cursor_pointer().when(self.cal.gone(o), |d| d.opacity(0.4))
                    .map(|d| if on { d.bg(tone.full).text_color(white()) } else { d.bg(if over { tone.old } else { tone.wash }).text_color(if over { tone.old_text } else { tone.text }) })
                    .gap(px(5.)).when(!o.event.all_day && begins, |d| d.child(div().flex_none().child(z.clock(o.event.start).format("%H:%M").to_string())))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(named(&o.event.title)))
                    .children(self.until(&z, o.event.start, o.event.end, o.event.all_day, b, 1. / 7., ends))
                    .capture_any_mouse_down(self.pointed(o, cx))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&one, None, e, window, cx)))
                    .when(begins, |d| d.child(edge("from").left_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&two, Some(true), e, window, cx)))))
                    .when(ends, |d| d.child(edge("to").right_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&three, Some(false), e, window, cx)))))).into_any_element());
            }
            if let Some(g) = ghost {
                let (a, b) = days_of(g.start, g.end, g.all_day);
                let (first, last) = (a >= week, b <= week + 6);
                let (a, b) = (a.max(week), b.min(week + 6));
                if a <= b { out.push(place(a, b - a + 1, 0).child(h_flex().id("held-event").relative().size_full().gap_1().px(px(6.)).rounded(px(4.)).bg(g.tone.full).text_color(white()).text_size(px(11.5)).shadow_lg()
                    .when(!g.all_day, |d| d.child(div().flex_none().child(z.clock(g.start).format("%H:%M").to_string()))).child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(g.title.clone()))
                    .map(|d| { let bar = g.up(); self.in_hand(d, g, false, first && bar, last && bar, cx) }).test_support()).into_any_element()) }
            }
        }
        v_flex().flex_1().min_h_0().w_full().child(div().id("weeks").test_support().relative().capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, _| if e.button == MouseButton::Right { let day = this.cal.day_under(e.position); this.point_at(Under::Time(day, 0, true)) })).flex_1().w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| { let day = this.cal.day_under(e.position); this.hold(Hold::New(day, 0, true), e, window, cx) }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| { let d = e.delta.pixel_delta(px(33.)); cx.stop_propagation(); this.wheel_month(f32::from(d.y), cx) }))
            .child(div().absolute().size_full().overflow_hidden().child(self.under_mouse(cx)).children(out)).context_menu(super::hand::menu(cx.weak_entity())))
    }
    /// Whether a title and a time have room beside each other. If not the title counts more.
    fn wide_days(&self) -> bool { self.cal.area.get().size.width / 7. > px(105.) }
    /// A dot, the title and the time: a day holds many.
    fn month_line(&self, o: &Occurrence, gone: bool, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let (c, e, one) = (cx.theme().colors, &o.event, o.clone());
        let (tone, on, over) = (self.cal.tone_of(e), self.cal.chosen == Some((o.event_id, e.start)), e.end < now);
        let quiet = if on { white() } else { c.muted_foreground };
        h_flex().id(SharedString::from(format!("event-{}-{}", o.event_id, e.start))).role(Role::Button).aria_label(self.sentence(o)).aria_selected(on).test_support().size_full().gap(px(5.)).px(px(5.)).rounded(px(4.)).text_size(px(11.5)).cursor_pointer().when(gone, |d| d.opacity(0.4))
            .map(|d| if on { d.bg(tone.full).text_color(white()) } else { d.text_color(if over { c.muted_foreground } else { c.foreground }).hover(|s| s.bg(tone.wash)) })
            .child(div().flex_none().size(px(6.)).rounded_full().bg(if on { white() } else { tone.bar }))
            .child(div().flex_1().min_w_0().truncate().child(named(&e.title)))
            .when(self.wide_days(), |d| d.child(div().flex_none().text_size(px(10.5)).text_color(quiet).child(self.cal.zone().clock(e.start).format("%H:%M").to_string())))
            .capture_any_mouse_down(self.pointed(o, cx)).on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_event(&one, None, e, window, cx))).into_any_element()
    }
    fn month_mail(&self, i: usize, p: &Planned, cx: &mut Context<Self>) -> AnyElement {
        let (c, one) = (cx.theme().colors, p.clone());
        h_flex().id(("planned", i)).role(Role::Button).aria_label(self.mark_sentence(p)).test_support().size_full().gap(px(5.)).px(px(4.)).rounded(px(4.)).text_size(px(11.5)).text_color(c.muted_foreground).cursor_pointer().hover(|s| s.bg(c.muted))
            .child(Icon::new(marks::icon(p)).size(px(9.))).child(div().flex_1().min_w_0().truncate().child(marks::subject(p)))
            .when(self.wide_days(), |d| d.child(div().flex_none().text_size(px(10.5)).child(self.cal.zone().clock(marks::at(p)).format("%H:%M").to_string())))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, window, cx| this.hold_mark(&one, e, window, cx))).into_any_element()
    }
}
