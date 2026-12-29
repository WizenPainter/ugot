//! Settings: how the calendar is shown, and what a new event begins with.

use super::settings::{Settings, SettingsEvent};
use super::tick::yes_no;
use crate::notify::clock;
use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ugot_core::calendar::{edit::length, habits::Habits};

/// Minutes to choose from for a new event.
const LENGTHS: [i32; 7] = [15, 25, 30, 45, 60, 90, 120];

impl Settings {
    fn set_habits(&mut self, f: impl FnOnce(&mut Habits), cx: &mut Context<Self>) {
        let mut h = Habits::read(&self.services.store);
        f(&mut h);
        if let Err(e) = h.save(&self.services.store) { return cx.emit(SettingsEvent::Say(e.to_string())) }
        h.hold();
        cx.emit(SettingsEvent::Calendar);
        cx.notify();
    }
    pub(super) fn calendar_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let h = Habits::read(&self.services.store);
        let title = |t: &'static str| div().font_weight(FontWeight::MEDIUM).child(t);
        let hint = |t: &'static str| div().text_color(c.muted_foreground).child(t);
        let part = || v_flex().gap_3().pt_4().border_t_1().border_color(c.border);
        let row = |t: &'static str, choices: Vec<Button>| v_flex().gap_2().child(t).child(h_flex().flex_wrap().gap_2().children(choices));
        // Sunday, Monday and Saturday are what weeks begin with anywhere.
        let firsts = [None, Some(0), Some(6), Some(5)].map(|v: Option<u8>| {
            let label = v.map_or_else(|| t!("As in your region").to_string(), |d| super::calendar::day_of_week(i32::from(d)));
            Button::new(SharedString::from(format!("week-{}", v.map_or("region".into(), |d| d.to_string())))).small().label(label).selected(h.first == v).on_click(cx.listener(move |this, _, _, cx| this.set_habits(|h| h.first = v, cx)))
        });
        let time = |id: &'static str, now: i32, set: fn(&mut (i32, i32), i32), cx: &mut Context<Self>| {
            let step = |n: &str, sign: &'static str, label: &'static str, by: i32, cx: &mut Context<Self>| Button::new(SharedString::from(format!("{id}-{n}"))).ghost().xsmall().label(sign).accessibility_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_habits(|h| if let Some(w) = &mut h.work { let mut to = *w; set(&mut to, now + by); if to.0 >= 0 && to.0 < to.1 && to.1 <= 1440 { *w = to } }, cx)));
            h_flex().gap_1().child(step("less", "−", t!("Half an hour earlier"), -30, cx)).child(div().w(px(40.)).text_center().child(if now == 1440 { "24:00".into() } else { clock(now as u32) })).child(step("more", "+", t!("Half an hour later"), 30, cx))
        };
        let work = h.work.map(|(a, b)| h_flex().flex_wrap().gap_2().child(t!("From||a time")).child(time("work-from", a, |w, v| w.0 = v, cx)).child(t!("until||a time")).child(time("work-until", b, |w, v| w.1 = v, cx)));
        let lengths = LENGTHS.map(|m| Button::new(("length", m as usize)).small().label(length(i64::from(m) * 60_000)).selected(h.length == m).on_click(cx.listener(move |this, _, _, cx| this.set_habits(|h| h.length = m, cx))));
        let writable: Vec<_> = self.services.store.calendars().unwrap_or_default().into_iter().filter(|k| k.writable).collect();
        let chosen = h.calendar.filter(|id| writable.iter().any(|k| k.id == *id));
        let homes = std::iter::once((None, t!("The first one shown||a calendar").to_string())).chain(writable.iter().map(|k| (Some(k.id), k.name.clone())))
            .map(|(id, name)| Button::new(("home", id.unwrap_or(0) as usize)).small().label(crate::format::shorten(&name, 30)).selected(chosen == id).on_click(cx.listener(move |this, _, _, cx| this.set_habits(|h| h.calendar = id, cx)))).collect();
        v_flex().gap_4()
            .child(title(t!("Weeks")))
            .child(row(t!("A week begins on"), firsts.into()))
            .child(yes_no("week-numbers", h.week_numbers, t!("Show the numbers of the weeks"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_habits(|h| h.week_numbers = v, cx) })))
            .child(part().child(title(t!("Working hours")))
                .child(yes_no("work", h.work.is_some(), t!("Set my working hours"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_habits(|h| h.work = v.then_some((540, 1020)), cx) })))
                .children(work.map(|w| w.pl_4()))
                .child(hint(t!("The rest of the day is a little darker, and free times for a message are looked for in these hours."))))
            .child(part().child(title(t!("New events")))
                .child(row(t!("They take, if you say nothing else"), lengths.into()))
                .when(writable.len() > 1, |d| d.child(row(t!("They go to"), homes)))
                .child(hint(t!("The usual alerts of a calendar are chosen in an event, below its alerts."))))
            .child(part().child(yes_no("declined", h.declined, t!("Show events that I declined"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_habits(|h| h.declined = v, cx) }))))
    }
}
