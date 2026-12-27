//! What comes next: a line in the sidebar, with "Join" shortly before a call, and the alerts of events.

use super::*;
use crate::theme::px;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::assets::IconName;
use gpui_kit::Role;
use ugot_core::calendar::{Alert, Answer};
use ugot_core::store::Lane;

const MINUTE: i64 = 60_000;
/// So long before it a call can be joined, and so long after its beginning an event is still the next one.
const NEAR: i64 = 10 * MINUTE;
/// Further ahead nobody needs to hear about it.
const AHEAD: i64 = 12 * 60 * MINUTE;

/// The one to speak of. A call that goes on counts until it is over, unless something else begins soon.
fn choose(all: &[Occurrence], now: i64) -> Option<&Occurrence> {
    let mine = || all.iter().filter(|o| !o.cancelled && !o.event.all_day && o.answer != Some(Answer::No) && o.event.end > now);
    let soon = mine().filter(|o| o.event.start > now && o.event.start < now + AHEAD).min_by_key(|o| o.event.start);
    let goes = mine().filter(|o| o.event.start <= now && (o.join.is_some() || now - o.event.start < NEAR)).max_by_key(|o| o.event.start);
    if soon.is_some_and(|o| o.event.start - now <= NEAR) { soon } else { goes.or(soon) }
}
/// The link comes from whoever wrote the event.
fn call(o: &Occurrence) -> Option<String> { o.join.clone().filter(|u| u.starts_with("https://")) }

impl Ugot {
    /// Every minute, and whenever the calendar has changed.
    pub(super) fn look_ahead(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let of = (now / MINUTE, self.cal.changes);
        if self.cal.next.0 == of { return }
        let minute = self.cal.next.0.0 != of.0;
        self.cal.next.0 = of;
        let store = self.store.lane(Lane::Back);
        self.cal.ahead = Some(cx.spawn(async move |this, cx| {
            let (next, due) = cx.background_spawn(async move {
                let all = store.occurrences(now - MS, now + AHEAD).unwrap_or_default();
                (choose(&all, now).cloned(), if minute { store.due_alerts(now).unwrap_or_default() } else { vec![] })
            }).await;
            let _ = this.update(cx, |this, cx| {
                for a in &due { if let Some(n) = notice(a, &this.daily.prefs) { crate::notify::show(n, cx) } }
                if this.cal.next.1 != next || next.is_some() { this.cal.next.1 = next; cx.notify() }
            });
        }));
    }
    /// A call that goes on or begins in a few minutes.
    pub(crate) fn next_call(&self) -> Option<String> { self.cal.next.1.as_ref().filter(|o| o.event.start - now_ms() <= NEAR && o.event.end > now_ms()).and_then(call) }
    pub(super) fn join_next(&mut self, cx: &mut Context<Self>) { match self.next_call() { Some(url) => cx.open_url(&url), None => self.say(t!("No call begins in the next few minutes"), None, false, cx) } }
    pub(super) fn show_occurrence(&mut self, o: &Occurrence, window: &mut Window, cx: &mut Context<Self>) {
        self.go_calendar(window, cx);
        self.cal.chosen = Some((o.event_id, o.event.start));
        self.cal.show_event(&o.event, cx);
        cx.notify()
    }
    /// A notification about an event was clicked, or its "Join".
    pub(in crate::views) fn event_alert_clicked(&mut self, tag: &str, join: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, start)) = tag.strip_prefix("event:").and_then(|t| t.split_once(':')).and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.parse::<i64>().ok()?))) else { return false };
        let found = self.store.occurrences(start, start + 1).unwrap_or_default().into_iter().find(|o| (o.event_id, o.event.start) == (id, start));
        match found { Some(o) => match call(&o).filter(|_| join) { Some(url) => cx.open_url(&url), None => self.show_occurrence(&o, window, cx) }, None => self.go_calendar(window, cx) }
        true
    }
    pub(in crate::views) fn next_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.cal.next.1.as_ref().filter(|o| o.event.end > now_ms())?;
        let (c, rail, one) = (cx.theme().colors, self.side.rail, o.clone());
        let (left, join) = ((o.event.start - now_ms() + MINUTE - 1).div_euclid(MINUTE), self.next_call());
        if rail && join.is_none() { return None }
        let when = if left <= 0 { t!("now").to_string() } else if left < 60 { n!(left, "in {n} minute", "in {n} minutes") } else { Zone::here().clock(o.event.start).format("%H:%M").to_string() };
        let title = named(&o.event.title).to_string();
        let color = self.cal.calendars.iter().find(|k| k.id == o.event.calendar_id).map_or(c.primary, |k| Hsla::from(rgb(k.color)));
        let said = t!("Next: {title}, {when}");
        let join = join.map(|url| { let b = Button::new("join-next").primary().xsmall().accessibility_label(t!("Join {title}")).on_click(move |_, _, cx| { cx.stop_propagation(); cx.open_url(&url) }); if rail { b.icon(Icon::new(IconName::Video)).tooltip(said.clone()) } else { b.label(t!("Join||a call")) } });
        Some(h_flex().id("next-event").role(Role::Button).aria_label(said.clone()).test_support().min_h(px(28.)).flex_none().px_2().py_1().gap_2().rounded_md().cursor_pointer().text_xs().hover(|s| s.bg(c.sidebar_accent))
            .map(|d| if rail { d.justify_center().px_0() } else {
                d.child(div().flex_none().w(px(16.)).flex().justify_center().child(div().w(px(3.)).h(px(22.)).rounded_full().bg(color)))
                    .child(div().flex_1().min_w_0().child(div().truncate().child(title.clone())).child(div().truncate().text_color(c.muted_foreground).child(when)))
                    .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            })
            .children(join).on_click(cx.listener(move |this, _, window, cx| this.show_occurrence(&one, window, cx))).into_any_element())
    }
}

/// The same rules as for mail: none when they are off or in the quiet hours, and no title when nobody else should read it.
pub(crate) fn notice(a: &Alert, prefs: &crate::notify::Prefs) -> Option<SystemNotification> {
    let now = Zone::here().clock(now_ms());
    if !prefs.wanted((now.format("%H").to_string().parse::<u32>().unwrap_or(0)) * 60 + now.format("%M").to_string().parse::<u32>().unwrap_or(0)) { return None }
    let one = |s: &str| crate::format::shorten(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), 120);
    let when = if a.all_day { t!("all day").to_string() } else { Zone::here().clock(a.start).format("%H:%M").to_string() };
    let body = if prefs.discreet || a.place.is_empty() { when } else { format!("{when} · {}", one(&a.place)) };
    let joins = a.join.as_ref().is_some_and(|u| u.starts_with("https://"));
    Some(SystemNotification { tag: format!("event:{}:{}", a.event_id, a.start).into(), title: if prefs.discreet { t!("An event begins soon").into() } else { one(&named(&a.title)).into() }, body: body.into(),
        actions: if joins { vec![SystemNotificationAction { id: "join".into(), label: t!("Join||a call").into() }] } else { vec![] } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn at(title: &str, start: i64, end: i64, call: bool) -> Occurrence {
        let mut o = Occurrence { event_id: start, original_start: start * MINUTE, event: blank(1, start * MINUTE, end * MINUTE, false, &Zone::here()), answer: None, cancelled: false, join: None, pending: false };
        (o.event.title, o.join) = (title.into(), call.then(|| "https://call.example".into()));
        o
    }
    #[test]
    fn the_one_to_speak_of() {
        let all = [at("Call", 0, 60, true), at("Desk", 20, 40, false), at("Late", 900, 960, false)];
        let name = |m: i64| choose(&all, m * MINUTE).map(|o| o.event.title.clone());
        assert_eq!(name(-5).as_deref(), Some("Call"));
        assert_eq!(name(5).as_deref(), Some("Call"));
        assert_eq!(name(12).as_deref(), Some("Desk"), "begins soon");
        assert_eq!(name(35).as_deref(), Some("Call"), "still goes on");
        assert_eq!(name(70), None, "more than twelve hours ahead");
        let mut no = all.to_vec();
        no[0].answer = Some(Answer::No);
        assert_eq!(choose(&no, 5 * MINUTE).unwrap().event.title, "Desk");
    }
}
