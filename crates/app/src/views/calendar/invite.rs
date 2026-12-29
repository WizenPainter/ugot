//! What a mail says about an event, above the mail itself: when it is here and there, what else is then, and the answer.
//! The answer is mail to the organizer. It leaves by a press on Yes, Maybe or No, which say so, and can be taken back like any other.

use super::*;
use crate::theme::px;
use crate::who;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{words::guest_name, Answer, EventUndo, Invitation};
use ugot_core::Draft;
use std::future::Future;

/// The invitation of the open conversation.
pub struct Invited { thread: i64, /// What it was read from: the newest message, and the state of the calendar.
    of: (i64, u64), found: Option<Invitation>, /// Other events at that time.
    beside: Vec<String>, from: String, busy: bool, _work: Option<Task<()>> }

impl Ugot {
    /// Reads it again when the conversation or the calendar has changed. The old one stays until then.
    fn look_for_invitation(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &self.open else { self.cal.invited = None; return };
        let (thread, of) = (t.summary.id, (t.messages.last().map_or(0, |m| m.id), self.cal.changes));
        if self.cal.invited.as_ref().is_some_and(|i| i.thread == thread && (i.of == of || i.busy)) { return }
        // The newest that says something counts: a change after an invitation, an answer after both.
        let ids: Vec<i64> = t.messages.iter().rev().take(20).map(|m| m.id).collect();
        let (store, engine) = (self.store.clone(), self.engine());
        let work = cx.spawn(async move |this, cx| {
            let mut found = None;
            for id in ids {
                let r = match &engine { Some(e) => e.invitation(id).await.ok().flatten(), None => store.invitation(id).ok().flatten() };
                if r.is_some() { found = r; break }
            }
            let beside = found.as_ref().and_then(|i| words::beside(&store, i).ok()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| { let from = found.as_ref().and_then(|i| this.open.as_ref()?.messages.iter().find(|m| m.id == i.message_id)).map(|m| if m.from.name.is_empty() { m.from.email.clone() } else { who::clean(&m.from.name) }).unwrap_or_default();
                if let Some(i) = this.cal.invited.as_mut().filter(|i| i.thread == thread) { (i.found, i.beside, i.from) = (found, beside, from); cx.notify() } });
        });
        match self.cal.invited.as_mut().filter(|i| i.thread == thread) {
            Some(i) => (i.of, i._work) = (of, Some(work)),
            None => self.cal.invited = Some(Invited { thread, of, found: None, beside: vec![], from: String::new(), busy: false, _work: Some(work) }),
        }
    }
    pub(crate) fn invitation(&self) -> Option<&Invitation> { let i = self.cal.invited.as_ref()?; i.found.as_ref().filter(|_| self.open.as_ref().is_some_and(|t| t.summary.id == i.thread)) }
    /// Whether an answer can be given to it.
    pub(crate) fn may_answer(&self) -> bool { self.invitation().is_some_and(words::may_answer) }

    pub(crate) fn answer_invitation(&mut self, a: Answer, cx: &mut Context<Self>) {
        let Some(i) = self.invitation().filter(|_| self.may_answer()).cloned() else { return };
        if self.cal.invited.as_ref().is_some_and(|i| i.busy) { return }
        let (store, engine, id) = (self.store.clone(), self.engine(), i.message_id);
        self.with_invitation(async move { match engine { Some(e) => e.answer_invitation(id, a, None).await.map_err(|e| e.to_string()), None => store.answer_invitation(id, a, None).map_err(|e| e.to_string()) } }, move |this, (d, u): (Draft, EventUndo), cx| {
            this.queue_answer(d, u, &i, a, cx)
        }, cx)
    }
    fn queue_answer(&mut self, d: Draft, u: EventUndo, i: &Invitation, a: Answer, cx: &mut Context<Self>) {
        let whom = i.organizer.as_ref().map_or_else(|| d.to.join(", "), guest_name);
        let at = now_ms() + crate::views::later::undo_seconds(&self.store) as i64 * 1000;
        // The press was the consent; the usual seconds to take it back are there as well.
        let Some(out) = self.check(self.store.enqueue(&d, at), cx) else { let r = self.store.undo_event(u); self.check(r, cx); return };
        self.say(t!("Your answer to {whom}: {}", words::answer(a)), Some(Undoable::Answer(out, u)), false, cx)
    }
    /// The same from the calendar, for the event in the panel.
    pub(super) fn answer_event(&mut self, o: &Occurrence, i: Invitation, a: Answer, cx: &mut Context<Self>) {
        let (store, engine, id, start) = (self.store.clone(), self.engine(), o.event_id, Some(o.original_start));
        self.with_invitation(async move { match engine { Some(e) => e.answer_event(id, start, a).await.map_err(|e| e.to_string()), None => store.answer_event(id, start, a).map_err(|e| e.to_string()) } }, move |this, (d, u): (Draft, EventUndo), cx| this.queue_answer(d, u, &i, a, cx), cx)
    }
    /// What the mail says, without a word to anybody.
    fn take_invitation(&mut self, done: SharedString, cx: &mut Context<Self>) {
        let Some(i) = self.invitation().cloned() else { return };
        let (store, engine, id) = (self.store.clone(), self.engine(), i.message_id);
        self.with_invitation(async move { match engine { Some(e) => e.take_invitation(id, None).await.map_err(|e| e.to_string()), None => store.take_invitation(id, None).map_err(|e| e.to_string()) } }, move |this, u, cx| this.say(done.clone(), Some(Undoable::Event(u.into())), false, cx), cx)
    }
    fn with_invitation<T: 'static>(&mut self, f: impl Future<Output = Result<T, String>> + 'static, then: impl Fn(&mut Ugot, T, &mut Context<Ugot>) + 'static, cx: &mut Context<Self>) {
        if let Some(i) = &mut self.cal.invited { i.busy = true }
        // Not kept in the card: leaving the mail must not stop an answer half-way.
        cx.spawn(async move |this, cx| {
            let r = f.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(i) = &mut this.cal.invited { i.busy = false }
                (this.cal.stale, this.cal.changes) = (true, this.cal.changes + 1);
                match r { Ok(v) => then(this, v, cx), Err(e) => this.say(e, None, true, cx) }
                cx.notify()
            });
        }).detach();
        cx.notify()
    }
    fn show_invited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.invitation().cloned() else { return };
        self.go_calendar(window, cx);
        self.cal.chosen = i.event_id.map(|id| (id, i.event.start));
        self.cal.show_event(&i.event, cx);
        cx.notify()
    }

    pub(in crate::views) fn invitation_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.look_for_invitation(cx);
        let i = self.invitation()?.clone();
        let w = self.cal.invited.as_ref()?;
        let (c, k) = (cx.theme().colors, words::card(&i, &w.from, &w.beside));
        let (doubtful, host, answers) = (k.doubtful, k.host.clone(), k.answers);
        let label = [Some(k.heading.clone()), Some(k.when.clone()), k.there.clone(), k.warning.clone(), k.known.map(Into::into), k.beside.clone()].into_iter().flatten().collect::<Vec<_>>().join(". ");
        // In the smallest window there is only room for the words, and the answers come first.
        let wide = self.cal.card.clone();
        let slim = wide.get() > gpui_kit::px(0.) && wide.get() < px(270.);
        let line = |icon: IconName, t: String| h_flex().gap_2().items_start().when(!slim, |d| d.child(div().pt(px(3.)).child(Icon::new(icon).size(px(12.)).text_color(c.muted_foreground)))).child(div().flex_1().min_w_0().child(t));
        let take = |id: &'static str, label: &'static str, done: String, cx: &mut Context<Self>| Button::new(id).small().primary().disabled(w.busy).label(label).on_click(cx.listener(move |this, _, _, cx| this.take_invitation(done.clone().into(), cx)));
        let buttons = h_flex().flex_wrap().gap_1()
            .when(answers, |d| d.children([(Answer::Yes, "invite-yes"), (Answer::Maybe, "invite-maybe"), (Answer::No, "invite-no")].map(|(a, id)| {
                let on = i.answer == Some(a);
                Button::new(id).map(|b| if slim { b.xsmall() } else { b.small() }).map(|b| if on { b.primary() } else { b.outline() }).disabled(w.busy).label(words::answer(a)).accessibility_label(if on { t!("{}, your answer", words::answer(a)) } else { t!("Answer {}, mails {host}", words::answer(a)) }).on_click(cx.listener(move |this, _, _, cx| this.answer_invitation(a, cx)))
            })))
            .children(k.take.map(|(label, done)| take("invite-take", label, done, cx)))
            .child(Button::new("invite-show").small().ghost().label(if i.event_id.is_some() { t!("Show in calendar") } else { t!("Show that day") }).on_click(cx.listener(|this, _, window, cx| this.show_invited(window, cx))));
        let mut buttons = Some(buttons.when(slim, |d| d.gap_0p5()));
        let first = if slim { buttons.take() } else { None };
        Some(h_flex().id("invitation").role(Role::Group).aria_label(label).test_support().relative().flex_none().items_start().mb_3().map(|d| if slim { d.mx_2().px_2().py_2().max_h(relative(0.36)).overflow_y_scroll() } else { d.mx_6().px_4().py_3().gap_3() }).rounded_lg().border_1().border_color(if doubtful { c.warning } else { c.border }).when(doubtful, |d| d.bg(c.warning.opacity(0.08)))
            .child(canvas(move |b, window, _| if wide.replace(b.size.width) != b.size.width { window.request_animation_frame() }, |_, _, _, _| {}).absolute().left_0().top_0().w_full().h(px(1.)))
            .when(!slim, |d| d.child(div().pt(px(3.)).child(Icon::new(if doubtful { IconName::CircleAlert } else { IconName::CalendarDays }).size(px(16.)).text_color(if doubtful { c.warning } else { c.primary }))))
            .child(v_flex().flex_1().min_w_0().gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).when(k.off, |d| d.line_through()).child(k.heading))
                .children(first).child(line(IconName::Clock, k.when)).children(k.there.map(|t| div().pl(px(20.)).text_color(c.muted_foreground).child(t)))
                .when(!k.place.is_empty(), |d| d.child(line(IconName::MapPin, k.place)))
                .children(k.from.map(|t| line(IconName::Users, t)))
                .children(k.warning.map(|t| div().text_color(if doubtful { c.foreground } else { c.warning }).child(t))).children(k.known.map(|t| div().text_color(c.muted_foreground).child(t)))
                .children(k.beside.map(|t| div().text_color(c.muted_foreground).child(t)))
                .children(buttons.map(|b| b.pt_1()))
                .when(answers, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("{host} gets a mail with your answer.")))))
            .into_any_element())
    }
}
