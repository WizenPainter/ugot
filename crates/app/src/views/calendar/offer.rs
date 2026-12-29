//! Free times for a message: chosen on the calendar, written into it on the clock of whoever gets it and on the user's own.

use super::*;
use crate::app::Scope;
use crate::calendar::pieces;
use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Sizable};
use gpui_kit::Role;
use ugot_core::calendar::Answer;

const HALF: i64 = 30 * 60_000;
/// How many are suggested, each on a day of its own, and how far ahead they are looked for.
const MANY: usize = 3;
const DAYS_AHEAD: i32 = 21;

pub(super) struct Offer { pub slots: Vec<(i64, i64)>, /// Who gets the message and lives by another clock.
    pub them: Vec<(String, Zone)>, back: (Place, Scope) }

/// Put among the others. What it touches becomes one with it.
fn add(slots: &mut Vec<(i64, i64)>, mut new: (i64, i64)) {
    slots.retain(|s| { let apart = s.1 < new.0 || s.0 > new.1; if !apart { new = (new.0.min(s.0), new.1.max(s.1)) } apart });
    slots.push(new);
    slots.sort_unstable()
}
/// Half hours an hour may begin at: from nine to four, and the ones around that, the nearest first.
const WORKING: [i32; 15] = [18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32];
const AROUND: [i32; 12] = [33, 17, 34, 16, 35, 15, 36, 14, 37, 38, 39, 40];
/// An hour on each of the next working days on which there is one: in working hours here and awake there, else early or late here, else in their night.
fn suggest(work: Option<(i32, i32)>, busy: &[(i64, i64)], here: &Zone, them: &[Zone], now: i64) -> Vec<(i64, i64)> {
    let today = spot(here, now).0;
    let working = work.map_or_else(|| WORKING.to_vec(), |(a, b)| ((a + 29) / 30..=(b - 60).div_euclid(30)).collect());
    let find = |of: &[i32], kind: bool| (today..today + DAYS_AHEAD).filter(|d| date(*d).weekday().number_from_monday() < 6).filter_map(|d| of.iter().map(|h| { let s = moment(here, d, h * 30); (s, s + 2 * HALF) })
        .find(|s| s.0 > now + 4 * HALF && !busy.iter().any(|b| b.0 < s.1 && b.1 > s.0) && (!kind || them.iter().all(|z| !zones::night(z.clock(s.0)) && !zones::night(z.clock(s.1 - 1)))))).take(MANY).collect::<Vec<_>>();
    let all = [(&working[..], true), (&AROUND[..], true), (&working[..], false)];
    let found = all.iter().map(|(of, kind)| find(of, *kind)).find(|f| !f.is_empty());
    found.unwrap_or_default()
}
fn hours(z: &Zone, s: (i64, i64)) -> String { format!("{}–{}", z.clock(s.0).format("%H:%M"), z.clock(s.1).format("%H:%M")) }
/// How it stands in the message. Their time comes first, because they are the ones who read it.
fn text(slots: &[(i64, i64)], here: &Zone, them: &[(String, Zone)]) -> String {
    let lines = slots.iter().map(|s| {
        // The day once, unless it is another one there.
        let (mut seen, mut days) = (vec![], vec![]);
        let on = them.iter().map(|t| &t.1).chain([here]).filter(|z| { let o = z.offset(s.0); let new = !seen.contains(&o); seen.push(o); new }).map(|z| {
            let day = (z.clock(s.0).date(), z.clock(s.1 - 1).date());
            let time = if day.0 == day.1 && days.last() == Some(&day) { hours(z, *s) } else { span(z, s.0, s.1) };
            days.push(day);
            t!("{} {}||time, place", time, z.place())
        }).collect::<Vec<_>>();
        format!("- {}", on.join(" · "))
    });
    std::iter::once(t!("These times would suit me:").to_string()).chain(lines).collect::<Vec<_>>().join("\n")
}

impl Ugot {
    /// To another place without putting the message away.
    fn go_writing(&mut self, place: Place, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.place == place { return }
        let kept = (self.composer.take(), self.composer_sub.take());
        self.go(place, scope, window, cx);
        (self.composer, self.composer_sub) = kept;
    }
    pub(super) fn start_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.composer.clone() else { return self.say(t!("Write a message first, then choose the times for it"), None, false, cx) };
        let (them, back) = (c.read(cx).far(), (self.place, self.scope.clone()));
        self.go_writing(Place::Calendar, self.scope.clone(), window, cx);
        if self.cal.is_month() { self.show_days(7, cx) }
        (self.cal.stale, self.cal.chosen, self.cal.panel, self.cal.writing) = (true, None, None, None);
        self.cal.offer = Some(Offer { slots: vec![], them, back });
        self.toast = None;
        self.focus.focus(window, cx);
        cx.notify()
    }
    /// Drawn or clicked on the days. A click on a chosen one takes it away.
    pub(super) fn offer_time(&mut self, start: i64, end: i64, moved: bool, cx: &mut Context<Self>) {
        let Some(o) = &mut self.cal.offer else { return };
        if !moved && o.slots.iter().any(|s| (s.0..s.1).contains(&start)) { o.slots.retain(|s| !(s.0..s.1).contains(&start)); return cx.notify() }
        if start <= now_ms() { return self.say(t!("That time has passed"), None, false, cx) }
        add(&mut o.slots, (start, end));
        cx.notify()
    }
    /// Return: what was chosen goes into the message; with nothing chosen yet, free times are looked for.
    pub(super) fn enter_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) { if self.cal.offer.as_ref().is_some_and(|o| o.slots.is_empty()) { self.suggest_times(cx) } else { self.end_offer(true, window, cx) } }
    pub(super) fn suggest_times(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let Some(all) = self.check(self.store.occurrences(now - MS, now + i64::from(DAYS_AHEAD + 1) * MS), cx) else { return };
        let Some(o) = &mut self.cal.offer else { return };
        let here = Zone::here();
        let busy: Vec<_> = all.iter().filter(|o| !o.cancelled && !o.event.free && o.answer != Some(Answer::No)).map(|o| if o.event.all_day { (moment(&here, whole_day(o.event.start), 0), moment(&here, whole_day(o.event.end), 0)) } else { (o.event.start, o.event.end) }).collect();
        o.slots = suggest(habits::now().work, &busy, &here, &o.them.iter().map(|t| t.1.clone()).collect::<Vec<_>>(), now);
        // The earliest hour, so that all of them are in sight.
        match o.slots.iter().copied().min_by_key(|s| spot(&here, s.0).1) { Some(s) => self.cal.show_time(s.0, cx), None => self.say(t!("No free hour in the next three weeks"), None, false, cx) }
        cx.notify()
    }
    pub(super) fn end_offer(&mut self, put: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.cal.offer.take() else { return };
        self.go_writing(o.back.0, o.back.1, window, cx);
        let Some(c) = self.composer.clone() else { return };
        c.update(cx, |c, cx| if put && !o.slots.is_empty() { c.put(&text(&o.slots, &Zone::here(), &o.them), window, cx) } else { c.back_to_text(window, cx) });
        cx.notify()
    }
    /// The chosen ones among the hours.
    pub(super) fn offered(&self, seen: &std::ops::Range<i32>, top: &dyn Fn(i32) -> Pixels, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(o) = &self.cal.offer else { return vec![] };
        let (c, z) = (cx.theme().colors, self.cal.zone().clone());
        o.slots.iter().enumerate().flat_map(|(i, s)| pieces(&z, s.0, s.1).into_iter().filter(|p| seen.contains(&p.day)).map(move |p| (i, *s, p))).map(|(i, s, p)| {
            let far: Vec<&(String, Zone)> = o.them.iter().filter(|t| t.1.offset(s.0) != z.offset(s.0)).collect();
            let there = far.iter().map(|(who, t)| t!("{} for {}||a time elsewhere, names", hours(t, s), who));
            let said = std::iter::once(span(&z, s.0, s.1)).chain(there).collect::<Vec<_>>().join(" · ");
            // As much as there is room for, and never half a time.
            let one = f32::from(self.cal.area.get().size.width) / self.cal.days as f32;
            let edge = if one < f32::from(px(80.)) { px(3.) } else { px(7.) };
            let room = one - f32::from(edge * 2. + px(6.));
            let best = |all: Vec<String>, weight| { let last = all.last().cloned().unwrap_or_default(); all.into_iter().find(|t| super::grid::wide(t, 11.5, weight, window, cx) <= room).unwrap_or(last) };
            let begins = |z: &Zone| z.clock(s.0).format("%H:%M").to_string();
            let mine = best(vec![hours(&z, s), begins(&z)], FontWeight::SEMIBOLD);
            let theirs: Vec<String> = far.iter().map(|(who, t)| best(vec![t!("{} for {}||a time elsewhere, names", hours(t, s), who), format!("{} {who}", begins(t)), hours(t, s), begins(t)], FontWeight::NORMAL)).collect();
            div().absolute().top(top(p.from)).h(top(p.to) - top(p.from) - gpui_kit::px(1.)).left(self.share(f64::from(p.day) - self.cal.left)).w(self.share(1.)).pl(px(1.)).pr(px(4.))
                .child(v_flex().id(("offered", i)).role(Role::Label).aria_label(said).test_support().size_full().overflow_hidden().rounded(px(5.)).px(edge).py(px(3.)).bg(c.primary).text_color(c.primary_foreground).text_size(px(11.5)).line_height(px(15.)).shadow_md()
                    .child(div().flex_none().truncate().font_weight(FontWeight::SEMIBOLD).child(mine)).children(theirs.into_iter().map(|t| div().flex_none().w_full().truncate().child(t)))).into_any_element()
        }).collect()
    }
    pub(super) fn offer_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.cal.offer.as_ref()?;
        let (c, n) = (cx.theme().colors, o.slots.len());
        let names = o.them.iter().map(|t| t.0.clone()).collect::<Vec<_>>().join(", ");
        let hint = if n == 0 { t!("Draw them on the days, or press Return for three suggestions.") } else { t!("Click one to take it away. Return puts them into the message.") };
        Some(deferred(div().absolute().bottom(px(14.)).left(self.clocks()).right_0().px_3().flex().justify_center().child(v_flex().id("offer-card").role(Role::Group).aria_label(t!("Times to offer")).test_support().occlude().w_full().max_w(px(520.)).p_3().gap_2().rounded_lg().shadow_lg().border_1().border_color(c.border).bg(c.background)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if n == 0 { if names.is_empty() { t!("Which times do you want to offer?").to_string() } else { t!("Which times do you want to offer {names}?") } } else { n!(n, "{n} time chosen", "{n} times chosen") }))
            .child(div().text_size(px(12.)).text_color(c.muted_foreground).child(hint))
            .child(h_flex().flex_wrap().gap_2()
                .child(super::super::wordy(Button::new("offer-put").primary().small(), t!("Put into the message")).disabled(n == 0).on_click(cx.listener(|this, _, window, cx| this.end_offer(true, window, cx))))
                .child(super::super::wordy(Button::new("offer-suggest").outline().small(), t!("Suggest times")).on_click(cx.listener(|this, _, _, cx| this.suggest_times(cx))))
                .child(Button::new("offer-cancel").ghost().small().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| this.end_offer(false, window, cx)))))
        )).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn free_hours() {
        let (london, singapore) = (Zone::by_id("Europe/London").unwrap(), Zone::by_id("Asia/Singapore").unwrap());
        // Monday, 14 December 2026, 8:00.
        let day = crate::calendar::number(chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let at = |d: i32, h: i32| moment(&london, day + d, h * 60);
        let got = |busy: &[(i64, i64)], them: &[Zone]| suggest(None, busy, &london, them, at(0, 8)).into_iter().map(|s| { let (d, m) = spot(&london, s.0); assert_eq!(s.1 - s.0, 3_600_000); (d - day, m) }).collect::<Vec<_>>();
        assert_eq!(got(&[], &[]), [(0, 630), (1, 540), (2, 540)], "not in the next two hours");
        assert_eq!(got(&[(at(0, 9), at(1, 10)), (at(2, 0), at(3, 0))], &[]), [(1, 600), (3, 540), (4, 540)], "whole days are taken as well");
        // From 22:00 it is night in Singapore, which is from 14:00 here.
        assert_eq!(got(&[(at(0, 9), at(0, 14))], &[singapore.clone()]), [(1, 540), (2, 540), (3, 540)]);
        // No one's day is the other's here: 17:00 is 7:00 the next morning there, and 10:00 would be midnight.
        let mexico = Zone::by_id("America/Mexico_City").unwrap();
        assert_eq!(suggest(None, &[], &mexico, std::slice::from_ref(&singapore), at(0, 12)).iter().map(|s| spot(&mexico, s.0).1).collect::<Vec<_>>(), [1020, 1020, 1020]);
        // Friday is followed by Monday.
        assert_eq!(suggest(None, &[], &london, &[], at(4, 18)).iter().map(|s| spot(&london, s.0).0 - day).collect::<Vec<_>>(), [7, 8, 9]);
        let mut s = vec![(0, 10), (20, 30)];
        add(&mut s, (40, 50)); add(&mut s, (10, 20));
        assert_eq!(s, [(0, 30), (40, 50)]);
        let said = text(&[(at(1, 9), at(1, 10))], &london, &[("Ken".into(), singapore)]);
        assert_eq!(said, "These times would suit me:\n- Tue 15 Dec 17:00–18:00 in Singapore · 09:00–10:00 in London");
        let late = text(&[(at(1, 18), at(1, 19))], &london, &[("Ken".into(), Zone::by_id("Asia/Singapore").unwrap())]);
        assert_eq!(late, "These times would suit me:\n- Wed 16 Dec 02:00–03:00 in Singapore · Tue 15 Dec 18:00–19:00 in London");
    }
}
