//! What is at hand under the right button of the mouse, and copying, pasting and duplicating events.

use super::*;
use super::super::menu::{item, Me};
use gpui_kit::component::menu::PopupMenu;
use ugot_core::calendar::edit;

/// What the right button went down on.
#[derive(Clone)]
pub(super) enum Under { Event(Box<Occurrence>), /// Empty time: the day, the minute of it, and whether it is the line of whole days.
    Time(i32, i32, bool) }
/// An event on the clipboard, and the words that stand for it there. Other words mean that something else was copied since.
pub(super) struct Copied { event: EventDraft, text: String }

/// As long as before, on another day and for an event with hours at another minute. In the line of whole days it keeps its hour.
fn put(d: &EventDraft, z: &Zone, day: i32, minute: Option<i32>) -> EventDraft {
    let start = if d.all_day { whole(day) } else { moment(z, day, minute.unwrap_or_else(|| spot(z, d.start).1)) };
    EventDraft { start, end: start + d.end - d.start, ..d.clone() }
}
fn whole(day: i32) -> i64 { crate::calendar::whole(day) }

impl Ugot {
    pub(super) fn point_at(&mut self, u: Under) { self.cal.under = Some(u) }
    pub(super) fn copy_event(&mut self, o: &Occurrence, cx: &mut Context<Self>) {
        let e = &o.event;
        let time = if e.all_day { span_of_days(e.start, e.end) } else { span(self.cal.zone(), e.start, e.end) };
        let text = [named(&e.title).to_string(), time, e.place.clone()].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let Some(event) = self.check(self.store.copy_of(o), cx) else { return };
        self.cal.copied = Some(Copied { event, text });
        self.say(t!("Copied {}||an event", named(&e.title)), None, false, cx)
    }
    pub(super) fn cut_event(&mut self, o: Occurrence, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_change(&o, cx) { return }
        self.copy_event(&o, cx);
        self.remove_event(o, window, cx)
    }
    fn on_clipboard(&self, cx: &App) -> Option<&EventDraft> { let c = self.cal.copied.as_ref()?; (cx.read_from_clipboard()?.text()? == c.text).then_some(&c.event) }
    /// Under the mouse, or at its old hour on the first day looked at.
    pub(super) fn paste_event(&mut self, at: Option<Under>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.on_clipboard(cx).cloned() else { return self.say(t!("Copy an event first, then paste it on another day"), None, false, cx) };
        if self.save_panel(window, cx) { return }
        let mouse = window.mouse_position();
        let at = at.or_else(|| self.cal.area.get().contains(&mouse).then(|| if self.cal.is_month() { Under::Time(self.cal.day_under(mouse), 0, true) } else { let (day, minute, _) = self.cal.under(mouse); Under::Time(day, minute, false) }));
        let z = self.cal.zone().clone();
        let (day, minute) = match at { Some(Under::Time(day, minute, up)) => (day, (!up).then_some(minute.div_euclid(30) * 30)), _ => { let (first, today) = (self.cal.heading(), self.cal.today()); (if (first..first + self.cal.days).contains(&today) { today } else { first }, None) } };
        let d = EventDraft { calendar_id: self.place_for(&d), ..put(&d, &z, day, minute) };
        self.settle_event(Change::Add(d), window, cx)
    }
    /// The calendar itself if it can be written, or that of new events. A private one goes where it can stay private.
    fn place_for(&self, d: &EventDraft) -> i64 {
        let all = || self.cal.calendars.iter().filter(|c| c.writable);
        if all().any(|c| c.id == d.calendar_id) { return d.calendar_id }
        let home = self.cal.home();
        if d.private && !edit::keeps(self.origin_of(home)).private { all().find(|c| edit::keeps(c.origin).private).map_or(home, |c| c.id) } else { home }
    }
    pub(super) fn another(&mut self, o: &Occurrence, cx: &mut Context<Self>) -> Option<EventDraft> { let mut d = self.check(self.store.copy_of(o), cx)?; d.calendar_id = self.place_for(&d); let origin = self.origin_of(d.calendar_id); edit::fit(&mut d, origin); Some(d) }
    /// Once more in the panel, where something is changed about it before it is kept.
    pub(super) fn duplicate_event(&mut self, o: &Occurrence, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.another(o, cx) else { return };
        if self.save_panel(window, cx) { return }
        self.open_new(d, window, cx)
    }
    fn set_event(&mut self, o: &Occurrence, f: impl FnOnce(&mut EventDraft), window: &mut Window, cx: &mut Context<Self>) {
        if self.save_panel(window, cx) { return }
        let mut d = o.event.clone();
        f(&mut d);
        let origin = self.origin_of(d.calendar_id); edit::fit(&mut d, origin);
        self.change_event(o.clone(), d, window, cx)
    }
}

/// The menu of an event, or of empty time.
pub(super) fn menu(me: Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let Some(this) = me.upgrade() else { return menu };
        let this = this.read(cx);
        // Then a click means a time for the message.
        if this.cal.offer.is_some() { return menu }
        let Some(under) = this.cal.under.clone() else { return menu };
        let o = match under {
            Under::Event(o) => o,
            Under::Time(day, minute, up) => {
                let paste = this.on_clipboard(cx).map(|d| t!("Paste {}||an event", format::shorten(&named(&d.title), 30)));
                let menu = menu.item(item(&me, t!("New event"), Some(Cmd::CalNew), move |this, window, cx| {
                    if this.save_panel(window, cx) { return }
                    let calendar = this.home_calendar();
                    let z = this.cal.zone().clone();
                    let (start, end) = if up { (whole(day), whole(day + 1)) } else { let s = moment(&z, day, minute.div_euclid(30) * 30); (s, s + i64::from(typed::usual()) * 60_000) };
                    let d = this.fresh(calendar, start, end, up, &z);
                    this.open_new(d, window, cx);
                    if let Some(p) = &mut this.cal.panel { p.placed = true }
                }));
                let menu = match paste { Some(label) => menu.item(item(&me, label, Some(Cmd::CalPaste), move |this, window, cx| this.paste_event(Some(Under::Time(day, minute, up)), window, cx))), None => menu };
                return menu.separator().item(item(&me, t!("Go to today"), Some(Cmd::CalToday), |this, window, cx| this.run(Cmd::CalToday, window, cx)))
                    .item(item(&me, t!("Calendar settings…"), None, |this, window, cx| this.open_settings(super::super::settings::Tab::Calendar, window, cx)))
            }
        };
        let (may, origin, now) = (this.cal.writable(&o), this.origin_of(o.event.calendar_id), o.event.clone());
        let join = o.join.clone().or_else(|| this.store.way_in(&o.event));
        let homes: Vec<(i64, String)> = this.cal.calendars.iter().filter(|c| c.writable && c.id != now.calendar_id).map(|c| (c.id, c.name.clone())).collect();
        let with = |run: fn(&mut Ugot, &Occurrence, &mut Window, &mut Context<Ugot>)| { let o = o.clone(); move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| run(this, &o, window, cx) };
        let mut menu = menu.item(item(&me, t!("Open"), None, with(|this, o, window, cx| if !this.save_panel(window, cx) { this.show_occurrence(o, window, cx) })));
        if let Some(url) = join { menu = menu.item(item(&me, t!("Join||a call"), None, move |_, _, cx| cx.open_url(&url))) }
        menu = menu.separator().item(item(&me, t!("Duplicate||an event"), Some(Cmd::CalDuplicate), with(|this, o, window, cx| this.duplicate_event(o, window, cx))))
            .item(item(&me, t!("Copy"), Some(Cmd::CalCopy), with(|this, o, _, cx| this.copy_event(o, cx))));
        if !may { return menu }
        menu = menu.item(item(&me, t!("Cut"), Some(Cmd::CalCut), with(|this, o, window, cx| this.cut_event(o.clone(), window, cx)))).separator();
        if edit::keeps(origin).color {
            menu = menu.submenu(t!("Color"), window, cx, { let (me, o) = (me.clone(), o.clone()); move |menu, _, _| {
                let line = |name: &'static str, color: Option<u32>| { let (o, on) = (o.clone(), o.event.color == color); item(&me, name, None, move |this, window, cx| this.set_event(&o, |d| d.color = color, window, cx)).checked(on) };
                edit::palette(origin).iter().fold(menu.item(line(t!("The color of the calendar"), None)).separator(), |m, (name, color)| m.item(line(ugot_core::lang::tr(name), Some(*color))))
            } })
        }
        if !homes.is_empty() {
            menu = menu.submenu(t!("Move to||another calendar"), window, cx, { let (me, o) = (me.clone(), o.clone()); move |menu, _, _| homes.iter().fold(menu, |m, (id, name)| { let (id, o) = (*id, o.clone()); m.item(item(&me, name.clone(), None, move |this, window, cx| this.set_event(&o, |d| d.calendar_id = id, window, cx))) }) })
        }
        menu.separator().item(item(&me, t!("Delete"), Some(Cmd::CalDelete), with(|this, o, window, cx| if this.may_change(o, cx) { this.remove_event(o.clone(), window, cx) })).danger())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn a_copy_keeps_its_length() {
        let z = Zone::by_id("Europe/London").unwrap();
        // Two hours over midnight, onto the day the clocks change.
        let day = crate::calendar::number(chrono::NaiveDate::from_ymd_opt(2027, 3, 26).unwrap());
        let mine = EventDraft { title: "Night".into(), ..blank(1, moment(&z, day, 1380), moment(&z, day, 1380) + 7_200_000, false, &z) };
        let d = put(&mine, &z, day + 3, None);
        assert_eq!((spot(&z, d.start), d.end - d.start), ((day + 3, 1380), 7_200_000), "the same hour by the new clock");
        assert_eq!(spot(&z, put(&mine, &z, day + 1, Some(600)).start), (day + 1, 600));
        let fair = EventDraft { all_day: true, start: whole(day), end: whole(day + 3), ..mine };
        let d = put(&fair, &z, day + 7, Some(600));
        assert_eq!((d.start, d.end), (whole(day + 7), whole(day + 10)), "whole days have no minute");
    }
}
