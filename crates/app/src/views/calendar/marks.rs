//! Mail that goes out or comes back, as slim marks between the events. Only scheduled mail can be moved, and moving never sends it.

use super::*;
use crate::calendar::Piece;
use crate::theme::px;
use crate::views::calendar::grid::HOUR;
use crate::zones::Zone;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, ActiveTheme, Icon};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::View;

/// How high one is.
const TALL: f32 = 17.;

pub(super) fn at(p: &Planned) -> i64 { match p { Planned::Mail { at, .. } | Planned::Snoozed { at, .. } | Planned::Reminder { at, .. } => *at } }
pub(super) fn icon(p: &Planned) -> IconName { match p { Planned::Mail { .. } => IconName::Send, Planned::Snoozed { .. } => IconName::Clock, Planned::Reminder { .. } => IconName::Bell } }
pub(super) fn subject(p: &Planned) -> String { let s = match p { Planned::Mail { subject, .. } | Planned::Snoozed { subject, .. } | Planned::Reminder { subject, .. } => subject }; if s.trim().is_empty() { t!("(no subject)").into() } else { s.clone() } }

impl Ugot {
    pub(super) fn mark_sentence(&self, p: &Planned) -> String {
        let (time, s) = (format::write_there(self.cal.zone().clock(at(p)), format::WEEKDAY_DAY_AND_TIME), subject(p));
        match p {
            Planned::Mail { to, at, .. } => { let them = self.for_them(to, *at).map_or(String::new(), |t| format!(" · {t}")); t!("Scheduled mail: {s}, goes out {time}{them}") }
            Planned::Snoozed { .. } => t!("Snoozed mail: {s}, comes back {time}"),
            Planned::Reminder { .. } => t!("Reminder: {s}, comes back {time} if nobody replies"),
        }
    }
    fn open_mark(&mut self, p: &Planned, window: &mut Window, cx: &mut Context<Self>) {
        let to = match p { Planned::Mail { .. } => (Place::Outbox, None), Planned::Snoozed { thread_id, .. } => (Place::Mail(View::Snoozed), Some(*thread_id)), Planned::Reminder { thread_id, .. } => (thread_id.map_or(Place::Reminders, |_| Place::Mail(View::Sent)), *thread_id) };
        self.go(to.0, crate::app::Scope::All, window, cx);
        if let Some(id) = to.1 { self.show_mail(id, window, cx) }
    }
    /// Let go somewhere else, or clicked.
    pub(super) fn let_mark_go(&mut self, p: Planned, moved: bool, to: i64, window: &mut Window, cx: &mut Context<Self>) {
        let (Planned::Mail { outbox_id, at: old, to: people, .. }, true) = (&p, moved) else { return self.open_mark(&p, window, cx) };
        if to == *old { return }
        // Back to a time that has passed would be sending it.
        if to <= now_ms() + 60_000 { return self.say(t!("That time has passed, so the mail stays where it was"), None, true, cx) }
        if self.check(self.store.reschedule(*outbox_id, to), cx).is_none() { return }
        self.cal.stale = true;
        let them = self.for_them(people, to).map_or(String::new(), |t| format!(" · {t}"));
        self.say(t!("Will be sent {}{}", format::future_date(to, now_ms()), them), (*old > now_ms() + 60_000).then_some(Undoable::Time(*outbox_id, *old)), false, cx);
        self.reload(cx)
    }
    /// `busy`: what else is on these days. Where nothing is, a mark has its subject beside it, else it keeps to the right edge.
    pub(super) fn marks(&self, seen: &std::ops::Range<i32>, z: &Zone, busy: &[(&Occurrence, Piece)], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.theme().colors;
        let mut last = (0, f32::MIN);
        self.cal.planned.iter().filter_map(|p| { let (day, minute) = spot(z, at(p)); seen.contains(&day).then_some((p, day, minute)) }).enumerate().map(|(i, (p, day, minute))| {
            // Two at nearly the same time stand below each other.
            let y = (minute as f32 / 60. - self.cal.top) * HOUR;
            let y = if last.0 == day { y.max(last.1 + TALL + 1.) } else { y };
            last = (day, y);
            let m = ((y / HOUR + self.cal.top) * 60.) as i32;
            let tight = busy.iter().any(|b| b.1.day == day && b.1.from < m + 21 && b.1.to.max(b.1.from + 22) > m);
            let gone = matches!((&self.cal.drag, p), (Some(Drag { what: Hold::Mail(Planned::Mail { outbox_id: a, .. }, _), moved: true, .. }), Planned::Mail { outbox_id: b, .. }) if a == b);
            let (said, held) = (self.mark_sentence(p), p.clone());
            let mark = h_flex().id(("planned", i)).role(Role::Button).aria_label(said.clone()).test_support().h(px(TALL)).gap(px(4.)).px(px(4.)).rounded(px(4.)).cursor_pointer().bg(c.background).border_1().border_color(c.border).text_size(px(10.5)).text_color(c.muted_foreground)
                .hover(|s| s.border_color(c.ring).text_color(c.foreground)).when(gone, |d| d.opacity(0.4)).child(Icon::new(icon(p)).flex_none().size(px(10.)))
                .when(!tight, |d| d.child(div().min_w_0().truncate().child(subject(p))))
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.hold_mark(&held, e, window, cx)));
            div().absolute().top(px(y)).h(px(TALL)).left(self.share(f64::from(day) - self.cal.left)).w(self.share(1.)).flex().justify_end().pr(px(3.)).pl(px(1.)).child(mark.when(!tight, |m| m.flex_1().min_w_0())).into_any_element()
        }).collect()
    }
}
