//! One line of recipients: each a chip with a name, the address on hover, and a
//! field for the next one. The draft itself only holds addresses.

use super::person::avatar;
use crate::format;
use crate::theme::px;
use crate::who;
use ugot_core::{actions::valid_email, Address, Store};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

actions!(recipients, [Up, Down, Take, Next, Erase, Shut]);
pub fn bind(cx: &mut App) {
    let c = Some("Recipients > Input");
    cx.bind_keys([KeyBinding::new("up", Up, c), KeyBinding::new("down", Down, c), KeyBinding::new("enter", Take, c), KeyBinding::new("tab", Next, c), KeyBinding::new("backspace", Erase, c), KeyBinding::new("escape", Shut, c)]);
}

pub struct Changed;
pub struct Recipients {
    label: &'static str,
    store: Store,
    people: Vec<Address>,
    input: Entity<InputState>,
    found: Vec<Address>,
    at: usize,
    /// What is found moves the rest down, for a dialog: above one, what floats is drawn below it.
    in_line: bool,
    _sub: Subscription,
}
impl EventEmitter<Changed> for Recipients {}

/// A chip on its way to another line.
#[derive(Clone)]
struct Carried { who: Address, from: WeakEntity<Recipients> }
impl Render for Carried {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        div().px_2().py_1().rounded_full().bg(c.popover).border_1().border_color(c.border).shadow_md().child(who::clean(self.who.display()))
    }
}

impl Recipients {
    pub fn new(label: &'static str, emails: &[String], store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Change => this.typed(window, cx),
            InputEvent::Blur => { this.found.clear(); this.finish(window, cx) }
            _ => {}
        });
        let people = store.names_of(emails).unwrap_or_else(|_| emails.iter().map(|e| Address::new("", e.clone())).collect());
        Self { label, store, people, input, found: vec![], at: 0, in_line: false, _sub: sub }
    }
    pub fn in_line(mut self) -> Self { self.in_line = true; self }
    /// Also what is typed but not a chip yet.
    pub fn emails(&self, cx: &App) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for e in self.people.iter().map(|a| a.email.clone()).chain(format::addresses(&self.input.read(cx).value())) { if !out.iter().any(|o| o.eq_ignore_ascii_case(&e)) { out.push(e) } }
        out
    }
    pub fn add_all(&mut self, emails: &[String], cx: &mut Context<Self>) { for e in emails { self.add(Address::new("", e.clone())) } cx.emit(Changed); cx.notify() }
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) { (self.people, self.found) = (vec![], vec![]); self.set_text(String::new(), window, cx); cx.notify() }
    pub fn focus(&self, window: &mut Window, cx: &mut App) { self.input.update(cx, |s, cx| s.focus(window, cx)) }

    fn set_text(&self, text: String, window: &mut Window, cx: &mut Context<Self>) { self.input.update(cx, |s, cx| s.set_value(text, window, cx)) }
    fn add(&mut self, a: Address) {
        if a.email.is_empty() || self.people.iter().any(|p| p.email.eq_ignore_ascii_case(&a.email)) { return }
        let named = if a.name.is_empty() { self.store.names_of(std::slice::from_ref(&a.email)).ok().and_then(|mut v| v.pop()) } else { None };
        self.people.push(named.unwrap_or(a));
    }
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.input.read(cx).value();
        let (done, rest) = format::complete(&v);
        if !done.is_empty() || rest.len() < v.len() && rest.is_empty() {
            for a in done { self.add(a) }
            self.set_text(rest.to_string(), window, cx);
        }
        self.found = if rest.trim().chars().count() < 2 { vec![] } else { self.store.contacts(rest.trim(), 12).unwrap_or_default() };
        self.found.retain(|a| !self.people.iter().any(|p| p.email.eq_ignore_ascii_case(&a.email)));
        self.found.truncate(6);
        self.at = 0;
        cx.emit(Changed);
        cx.notify();
    }
    /// What is typed becomes a chip, right or wrong: a wrong one shows as such.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.input.read(cx).value();
        if v.trim().is_empty() { return cx.notify() }
        for a in format::people(&v) { self.add(a) }
        self.set_text(String::new(), window, cx);
        cx.emit(Changed);
        cx.notify();
    }
    fn accept(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.found.get(i).cloned() else { return };
        self.found.clear();
        self.add(a);
        self.set_text(String::new(), window, cx);
        self.focus(window, cx);
        cx.emit(Changed);
        cx.notify();
    }
    fn remove(&mut self, email: &str, cx: &mut Context<Self>) { self.people.retain(|p| p.email != email); cx.emit(Changed); cx.notify() }
    fn edit(&mut self, a: &Address, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(window, cx);
        self.remove(&a.email, cx);
        self.set_text(who::full(&a.name, &a.email), window, cx);
        self.focus(window, cx);
    }

    fn chip(&self, i: usize, a: &Address, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, good) = (cx.theme().colors, valid_email(&a.email));
        let (name, tip) = (who::clean(a.display()), if good { who::clean(&a.email) } else { t!("“{}” is not an email address. Double click to change it.", who::clean(&a.email)) });
        let (drag, edit, this) = (Carried { who: a.clone(), from: cx.weak_entity() }, a.clone(), cx.weak_entity());
        let who_ = a.clone();
        h_flex().id((self.label, i)).h(px(24.)).max_w(px(240.)).pl(px(3.)).pr_2().gap_1().rounded_full().cursor_pointer().bg(if good { c.muted } else { c.danger.opacity(0.13) }).border_1().border_color(if good { c.border } else { c.danger })
            .hover(|s| s.border_color(if good { c.primary } else { c.danger }))
            .child(avatar(&a.name, &a.email, 17.)).child(div().min_w_0().truncate().when(!good, |d| d.text_color(c.danger)).child(name))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| if e.click_count() == 2 { this.edit(&edit, window, cx) }))
            .on_drag(drag, |d, _, _, cx| { cx.stop_propagation(); cx.new(|_| d.clone()) })
            .context_menu(move |menu, _, _| {
                let copy = |label: &'static str, text: String| PopupMenuItem::new(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
                let (one, two, a, b) = (this.clone(), this.clone(), who_.clone(), who_.clone());
                menu.item(copy(t!("Copy address"), who_.email.clone())).item(copy(t!("Copy name and address"), who::full(&who_.name, &who_.email))).separator()
                    .item(PopupMenuItem::new(t!("Edit")).on_click(move |_, window, cx| { let _ = one.update(cx, |this, cx| this.edit(&a, window, cx)); }))
                    .item(PopupMenuItem::new(t!("Remove")).on_click(move |_, _, cx| { let _ = two.update(cx, |this, cx| this.remove(&b.email, cx)); }))
            })
    }
}

impl Render for Recipients {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let chips: Vec<_> = self.people.clone().iter().enumerate().map(|(i, a)| self.chip(i, a, cx).into_any_element()).collect();
        let paste = cx.weak_entity();
        div().id(self.label).relative().w_full().key_context("Recipients")
            .on_action(cx.listener(|this, _: &Up, _, cx| { this.at = this.at.saturating_sub(1); cx.notify() }))
            .on_action(cx.listener(|this, _: &Down, _, cx| { if this.at + 1 < this.found.len() { this.at += 1 } cx.notify() }))
            .on_action(cx.listener(|this, _: &Take, window, cx| if this.found.is_empty() { this.finish(window, cx) } else { this.accept(this.at, window, cx) }))
            .on_action(cx.listener(|this, _: &Next, window, cx| if this.found.is_empty() { this.finish(window, cx); cx.propagate() } else {
                // With the address typed out there is nothing left to choose, so Tab also goes on to the next field.
                let whole = this.found.get(this.at).is_some_and(|a| a.email.eq_ignore_ascii_case(this.input.read(cx).value().trim()));
                this.accept(this.at, window, cx);
                if whole { cx.propagate() }
            }))
            .on_action(cx.listener(|this, _: &Erase, _, cx| if this.input.read(cx).value().is_empty() { if this.people.pop().is_some() { cx.emit(Changed); cx.notify() } } else { cx.propagate() }))
            .on_action(cx.listener(|this, _: &Shut, _, cx| if this.found.is_empty() { cx.propagate() } else { this.found.clear(); cx.notify() }))
            .drag_over::<Carried>(|s, _, _, cx| s.bg(cx.theme().accent).rounded_md())
            .on_drop(cx.listener(|this, d: &Carried, _, cx| {
                if d.from == cx.weak_entity() { return }
                let _ = d.from.update(cx, |from, cx| from.remove(&d.who.email, cx));
                this.add(d.who.clone());
                cx.emit(Changed);
                cx.notify();
            }))
            .child(h_flex().id((self.label, usize::MAX)).max_h(px(122.)).overflow_y_scroll().flex_wrap().content_start().gap_1().py(px(5.)).children(chips)
                .child(div().flex_1().min_w(px(70.)).child(Input::new(&self.input).small().appearance(false).aria_label(self.label).on_paste(move |item, window, cx| {
                    // One bare address may be part of what is typed; more, or one with a name, become chips at once.
                    let text = item.text().unwrap_or_default();
                    let all = format::people(&text);
                    if all.len() < 2 && all.first().is_none_or(|a| a.name.is_empty() && !valid_email(&a.email)) || !all.iter().any(|a| valid_email(&a.email)) { return false }
                    paste.update(cx, |this, cx| { this.finish(window, cx); for a in all { this.add(a) } cx.emit(Changed); cx.notify() }).is_ok()
                }))))
            .when(!self.found.is_empty(), |d| { let list = v_flex().id("contacts").test_support().p_1()
                .children(self.found.iter().enumerate().map(|(i, a)| h_flex().id(("contact", i)).role(gpui_kit::Role::ListItem).aria_label(who::full(&a.name, &a.email)).test_support().px_2().py_1().gap_2().rounded_sm().cursor_pointer().when(i == self.at, |d| d.bg(c.accent)).hover(|s| s.bg(c.accent))
                    .child(avatar(&a.name, &a.email, 20.)).child(div().flex_none().max_w(px(180.)).truncate().child(who::clean(a.display())))
                    .when(!a.name.is_empty(), |d| d.child(div().min_w_0().truncate().text_color(c.muted_foreground).child(who::clean(&a.email))))
                    // Before the field loses focus and the list with it.
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { window.prevent_default(); this.accept(i, window, cx) }))));
                if self.in_line { d.child(list.pb_2()) } else { d.child(deferred(list.absolute().top_full().left_0().w(px(380.)).max_w_full().rounded_md().bg(c.popover).border_1().border_color(c.border).shadow_md().occlude()).with_priority(1)) } })
    }
}
