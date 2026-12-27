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
use ugot_core::calendar::{Answer, EventUndo, Guest, Invitation, InvitationState as Is};
use ugot_core::Draft;
use std::future::Future;

/// The invitation of the open conversation.
pub struct Invited { thread: i64, /// What it was read from: the newest message, and the state of the calendar.
    of: (i64, u64), found: Option<Invitation>, /// Other events at that time.
    beside: Vec<SharedString>, from: String, busy: bool, _work: Option<Task<()>> }

pub(super) fn name(g: &Guest) -> String { if g.name.trim().is_empty() { g.email.clone() } else { who::clean(&g.name) } }
fn said(a: Answer) -> &'static str { match a { Answer::Yes => t!("Yes"), Answer::Maybe => t!("Maybe"), Answer::No => t!("No||an answer"), Answer::Waiting => t!("no answer yet") } }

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
            let beside = found.as_ref().filter(|i| !i.event.all_day && i.event.end > now_ms()).map(|i| store.occurrences(i.event.start, i.event.end).unwrap_or_default().into_iter()
                .filter(|o| !o.cancelled && !o.event.all_day && !o.event.free && Some(o.event_id) != i.event_id && o.answer != Some(Answer::No) && o.event.end > i.event.start && o.event.start < i.event.end).map(|o| named(&o.event.title)).collect()).unwrap_or_default();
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
    pub(crate) fn may_answer(&self) -> bool { self.invitation().is_some_and(|i| i.answer.is_some() && matches!(i.state, Is::New | Is::Known | Is::Changed)) }

    pub(crate) fn answer_invitation(&mut self, a: Answer, cx: &mut Context<Self>) {
        let Some(i) = self.invitation().filter(|_| self.may_answer()).cloned() else { return };
        if self.cal.invited.as_ref().is_some_and(|i| i.busy) { return }
        let (store, engine, id) = (self.store.clone(), self.engine(), i.message_id);
        self.with_invitation(async move { match engine { Some(e) => e.answer_invitation(id, a, None).await.map_err(|e| e.to_string()), None => store.answer_invitation(id, a, None).map_err(|e| e.to_string()) } }, move |this, (d, u): (Draft, EventUndo), cx| {
            this.queue_answer(d, u, &i, a, cx)
        }, cx)
    }
    fn queue_answer(&mut self, d: Draft, u: EventUndo, i: &Invitation, a: Answer, cx: &mut Context<Self>) {
        let whom = i.organizer.as_ref().map_or_else(|| d.to.join(", "), name);
        let at = now_ms() + crate::views::later::undo_seconds(&self.store) as i64 * 1000;
        // The press was the consent; the usual seconds to take it back are there as well.
        let Some(out) = self.check(self.store.enqueue(&d, at), cx) else { let r = self.store.undo_event(u); self.check(r, cx); return };
        self.say(t!("Your answer to {whom}: {}", said(a)), Some(Undoable::Answer(out, u)), false, cx)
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
        self.with_invitation(async move { match engine { Some(e) => e.take_invitation(id, None).await.map_err(|e| e.to_string()), None => store.take_invitation(id, None).map_err(|e| e.to_string()) } }, move |this, u, cx| this.say(done.clone(), Some(Undoable::Event(u, Heard::default())), false, cx), cx)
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
        let (c, e, z) = (cx.theme().colors, &i.event, Zone::here());
        let host = i.organizer.as_ref().map(name).unwrap_or_default();
        let doubtful = i.state == Is::Doubtful;
        let when = if e.all_day { span_of_days(e.start, e.end) } else { span(&z, e.start, e.end) };
        let there = Zone::by_id(&e.zone).filter(|t| !e.all_day && t.offset(e.start) != z.offset(e.start)).map(|t| format!("{} {}", span(&t, e.start, e.end), t.place()));
        let title = named(&e.title);
        let heading: SharedString = match i.state {
            Is::New | Is::Known | Is::Old | Is::Doubtful => title.clone(),
            Is::Changed => t!("Changed: {title}").into(), Is::Cancelled => t!("Cancelled: {title}").into(), Is::Gone => t!("Cancelled: {title}").into(),
            Is::Answered => { let g = i.guest.as_ref(); let who = g.map(name).unwrap_or_default(); match g.map(|g| g.answer) { Some(Answer::Yes) => t!("{who} comes to {title}"), Some(Answer::No) => t!("{who} does not come to {title}"), _ => t!("{who} may come to {title}") }.into() }
        };
        // One line at most about what to know, the most important first.
        let warning: Option<String> = if doubtful { Some(t!("Be careful: this did not come from the host of the event, so it may be forged. Your calendar stays as it is.").into()) }
            else if !i.by_organizer && i.state != Is::Answered && !host.is_empty() { Some(t!("{} sent this, not the host {host}.", w.from)) } else { None };
        let known = match i.state { Is::Old => Some(t!("Your calendar has a newer version.")), Is::Gone => Some(t!("It is not in your calendar.")), _ if i.cut => Some(t!("It repeats in a way that Ugot cannot work out to the end, so later times are missing.")), _ => None };
        let beside = (matches!(i.state, Is::New | Is::Changed) || i.answer == Some(Answer::Waiting)) && !e.all_day && e.end > now_ms();
        let beside = beside.then(|| match w.beside.as_slice() { [] => t!("You are free then").to_string(), [a] => t!("At the same time: {a}"), [a, rest @ ..] => n!(rest.len(), "At the same time: {a} and {n} more", "At the same time: {a} and {n} more") });
        let label = [Some(heading.to_string()), Some(when.clone()), there.clone(), warning.clone(), known.map(Into::into), beside.clone()].into_iter().flatten().collect::<Vec<_>>().join(". ");
        // In the smallest window there is only room for the words, and the answers come first.
        let wide = self.cal.card.clone();
        let slim = wide.get() > gpui_kit::px(0.) && wide.get() < px(270.);
        let line = |icon: IconName, t: String| h_flex().gap_2().items_start().when(!slim, |d| d.child(div().pt(px(3.)).child(Icon::new(icon).size(px(12.)).text_color(c.muted_foreground)))).child(div().flex_1().min_w_0().child(t));
        let answers = self.may_answer();
        let take = |id: &'static str, label: &'static str, done: String, cx: &mut Context<Self>| Button::new(id).small().primary().disabled(w.busy).label(label).on_click(cx.listener(move |this, _, _, cx| this.take_invitation(done.clone().into(), cx)));
        let buttons = h_flex().flex_wrap().gap_1()
            .when(answers, |d| d.children([(Answer::Yes, "invite-yes"), (Answer::Maybe, "invite-maybe"), (Answer::No, "invite-no")].map(|(a, id)| {
                let on = i.answer == Some(a);
                Button::new(id).map(|b| if slim { b.xsmall() } else { b.small() }).map(|b| if on { b.primary() } else { b.outline() }).disabled(w.busy).label(said(a)).accessibility_label(if on { t!("{}, your answer", said(a)) } else { t!("Answer {}, mails {host}", said(a)) }).on_click(cx.listener(move |this, _, _, cx| this.answer_invitation(a, cx)))
            })))
            .when(!answers && !doubtful, |d| match i.state {
                Is::New => d.child(take("invite-take", t!("Add to calendar"), t!("{title} added||an event"), cx)),
                Is::Changed => d.child(take("invite-take", t!("Change it in the calendar"), t!("Event changed").into(), cx)),
                Is::Cancelled => d.child(take("invite-take", t!("Take it out of the calendar"), t!("{} deleted||an event", title), cx)),
                Is::Answered => d.child(take("invite-take", t!("Note it in the calendar"), t!("Answer noted").into(), cx)),
                _ => d,
            })
            .child(Button::new("invite-show").small().ghost().label(if i.event_id.is_some() { t!("Show in calendar") } else { t!("Show that day") }).on_click(cx.listener(|this, _, window, cx| this.show_invited(window, cx))));
        let mut buttons = Some(buttons.when(slim, |d| d.gap_0p5()));
        let first = if slim { buttons.take() } else { None };
        Some(h_flex().id("invitation").role(Role::Group).aria_label(label).test_support().relative().flex_none().items_start().mb_3().map(|d| if slim { d.mx_2().px_2().py_2().max_h(relative(0.36)).overflow_y_scroll() } else { d.mx_6().px_4().py_3().gap_3() }).rounded_lg().border_1().border_color(if doubtful { c.warning } else { c.border }).when(doubtful, |d| d.bg(c.warning.opacity(0.08)))
            .child(canvas(move |b, window, _| if wide.replace(b.size.width) != b.size.width { window.request_animation_frame() }, |_, _, _, _| {}).absolute().left_0().top_0().w_full().h(px(1.)))
            .when(!slim, |d| d.child(div().pt(px(3.)).child(Icon::new(if doubtful { IconName::CircleAlert } else { IconName::CalendarDays }).size(px(16.)).text_color(if doubtful { c.warning } else { c.primary }))))
            .child(v_flex().flex_1().min_w_0().gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).when(matches!(i.state, Is::Cancelled | Is::Gone), |d| d.line_through()).child(heading))
                .children(first).child(line(IconName::Clock, when)).children(there.map(|t| div().pl(px(20.)).text_color(c.muted_foreground).child(t)))
                .when(!e.place.is_empty(), |d| d.child(line(IconName::MapPin, e.place.clone())))
                .when(!host.is_empty() && i.state != Is::Answered, |d| d.child(line(IconName::Users, t!("{host} invites"))))
                .children(warning.map(|t| div().text_color(if doubtful { c.foreground } else { c.warning }).child(t))).children(known.map(|t| div().text_color(c.muted_foreground).child(t)))
                .children(beside.map(|t| div().text_color(c.muted_foreground).child(t)))
                .children(buttons.map(|b| b.pt_1()))
                .when(answers, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("{host} gets a mail with your answer.")))))
            .into_any_element())
    }
}
