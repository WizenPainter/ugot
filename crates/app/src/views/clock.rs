//! What time it is for someone else: on their card, and beside the recipients of a message.

use super::composer::{Composer, ComposerEvent};
use crate::commands::Cmd;
use crate::theme::px;
use crate::{when, who, zones::{self, Zone}};
use ugot_core::{now_ms, Address, Store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

actions!(clock, [Shut]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Shut, Some("Clock > Input"))]) }

/// "23:40, 14 h ahead · it is night there".
fn shows(z: &Zone, now: i64) -> String {
    let t = z.clock(now);
    let d = zones::difference(z.offset(now), zones::here(now));
    let (clock, d) = (t.format("%H:%M"), if z.offset(now) == zones::here(now) { t!("the same as yours").into() } else { d });
    if zones::night(t) { t!("{clock}, {d} · it is night there") } else { t!("{clock}, {d}") }
}

/// The same in few words.
fn shows_briefly(z: &Zone, now: i64) -> String {
    let (t, d) = (z.clock(now), zones::difference(z.offset(now), zones::here(now)));
    let clock = t.format("%H:%M");
    if zones::night(t) { t!("{clock}, {d} (night)") } else { t!("{clock}, {d}") }
}

/// Recipients whose clocks show the same.
pub struct Theirs { pub names: Vec<String>, pub zone: Zone, pub source: Option<String> }
/// Leaves out those who share the user's time, now.
pub fn theirs(store: &Store, people: &[Address], now: i64) -> Vec<Theirs> {
    let mut out: Vec<Theirs> = vec![];
    for p in people {
        let Some((zone, source)) = zones::of(store, &p.email) else { continue };
        if zone.offset(now) == zones::here(now) { continue }
        let name = who::clean(p.display()).split([' ', '@']).next().unwrap_or_default().to_string();
        match out.iter_mut().find(|t| t.zone.offset(now) == zone.offset(now)) { Some(t) => t.names.push(name), None => out.push(Theirs { names: vec![name], zone, source }) }
    }
    out
}
/// Below the recipients; nothing when there is no difference.
pub fn line(all: &[Theirs], now: i64, cx: &mut Context<Composer>) -> Option<Div> {
    let c = cx.theme().colors;
    let row = h_flex().flex_none().flex_wrap().py(px(5.)).gap_x_3().text_xs().text_color(c.muted_foreground);
    Some(match all {
        [] => return None,
        [one] => row.child(div().min_w_0().max_w_full().child(t!("Their time: {}", shows(&one.zone, now)))).children(one.source.clone().map(|s| div().min_w_0().max_w_full().child(s)))
            .child(super::wordy(Button::new("at-nine").ghost().xsmall(), t!("Send at 9:00 their time")).on_click(cx.listener(|this, _, _, cx| {
                let zone = this.their_zone().map(|z| z.1);
                if let Some(w) = when::find("9:00 their time", now_ms(), zone.as_ref(), when::AT_WORK).first() { this.send_at(w.at, cx) }
            }))),
        // One piece each, so that they wrap.
        many => row.children(many.iter().map(|t| { let (n, more) = (t.names[..t.names.len().min(2)].join(", "), t.names.len().saturating_sub(2)); div().min_w_0().max_w_full().child(format!("{n}{}: {}", if more > 0 { format!(" +{more}") } else { String::new() }, shows_briefly(&t.zone, now))) }))
            .child(Button::new("at-time").ghost().xsmall().label(t!("Send later…")).on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Ask(Cmd::SendLater))))),
    })
}

/// The line on a person's card, where the user can say where they are.
pub struct Clock { store: Store, email: String, back: FocusHandle, input: Option<(Entity<InputState>, Subscription)>, _tick: Task<()> }
impl Clock {
    pub fn new(store: Store, email: &str, back: FocusHandle, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(20)).await;
            if this.update(cx, |_: &mut Self, cx| cx.notify()).is_err() { break }
        });
        Self { store, email: email.into(), back, input: None, _tick: tick }
    }
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("City or country")));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { .. } => if let [one] = &this.found(cx)[..] { this.set(&one.id.clone(), window, cx) },
            _ => cx.notify(),
        });
        self.input = Some((input, sub));
        cx.notify();
    }
    /// Places only: what is stored has to keep up with summer time.
    fn found(&self, cx: &App) -> Vec<Zone> { self.input.as_ref().map(|i| zones::find(&zones::plain(&i.0.read(cx).value())).zones).unwrap_or_default().into_iter().filter(|z| !z.id.is_empty()).collect() }
    fn set(&mut self, zone: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.store.set_zone_of(&self.email, zone) { log::warn!("time zone not saved: {e}") }
        self.shut(window, cx)
    }
    fn shut(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.input = None; self.back.focus(window, cx); cx.notify() }
}
impl Render for Clock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, now) = (cx.theme().colors, now_ms());
        let known = zones::of(&self.store, &self.email);
        let by_hand = known.as_ref().is_some_and(|k| k.1.is_none());
        let found = self.found(cx);
        let typed = self.input.as_ref().is_some_and(|i| !i.0.read(cx).value().trim().is_empty());
        v_flex().key_context("Clock").flex_none().gap_1().on_action(cx.listener(|this, _: &Shut, window, cx| this.shut(window, cx)))
            .child(h_flex().gap_2().child(v_flex().flex_1().min_w_0()
                    .child(match &known { Some((z, _)) => t!("Their time: {}", shows(z, now)), None => t!("Their time zone is not known").into() })
                    .children(known.as_ref().map(|(z, source)| div().text_xs().text_color(c.muted_foreground).child(match source { Some(s) => format!("{}, {s}", z.name), None => t!("{}, as you set it", z.name) }))))
                .when(self.input.is_none(), |d| d.child(Button::new("set-city").ghost().xsmall().label(if by_hand { t!("Change") } else { t!("Set city") }).on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)))))
                .when(by_hand && self.input.is_none(), |d| d.child(Button::new("clear-city").ghost().xsmall().label(t!("Clear")).tooltip(t!("Go by their mail again")).on_click(cx.listener(|this, _, window, cx| this.set("", window, cx))))))
            .children(self.input.as_ref().map(|(i, _)| Input::new(i).small().aria_label(t!("City or country"))))
            .when(typed && found.is_empty(), |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("No place I know. Try the largest city nearby."))))
            .children(found.into_iter().enumerate().map(|(n, z)| { let id = z.id.clone(); Button::new(("place", n)).outline().xsmall().label(format!("{} · {}", z.name, z.clock(now).format("%H:%M"))).on_click(cx.listener(move |this, _, window, cx| this.set(&id, window, cx))) }))
    }
}
