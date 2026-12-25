//! Snippets while writing, and the place in Settings where they are made.

use super::composer::Composer;
use super::palette::{Entry, Step};
use crate::format;
use crate::snippets::{self, Snippet};
use crate::theme::px;
use ugot_core::Store;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::ops::Range;

actions!(snippets, [Take, Up, Down]);
pub(super) fn keys<E: InteractiveElement>(d: E, cx: &mut Context<Composer>) -> E {
    d.on_action(cx.listener(|this, _: &Take, window, cx| if !this.take_offer(true, window, cx) { cx.propagate() }))
        .on_action(cx.listener(|this, _: &Up, _, cx| if this.offer.step(false) { cx.notify() } else { cx.propagate() }))
        .on_action(cx.listener(|this, _: &Down, _, cx| if this.offer.step(true) { cx.notify() } else { cx.propagate() }))
}

/// What ";" and a name in the text have found.
#[derive(Default)]
pub struct Offer { all: Vec<Snippet>, range: Range<usize>, at: usize, moved: bool }
impl Offer {
    pub fn close(&mut self) -> bool { !std::mem::take(&mut self.all).is_empty() }
    fn step(&mut self, down: bool) -> bool {
        if self.all.is_empty() { return false }
        self.at = (self.at + if down { 1 } else { self.all.len() - 1 }) % self.all.len();
        self.moved = true;
        true
    }
}

impl Composer {
    pub(super) fn offer_snippets(&mut self, cx: &mut Context<Self>) {
        let (text, sel) = self.body_and_cursor(cx);
        let range = snippets::called(&text, sel.end).filter(|_| sel.is_empty());
        self.offer = range.map(|r| Offer { all: snippets::matching(&snippets::all(self.store()), &text[r.start + 1..r.end]).into_iter().take(6).cloned().collect(), range: r, at: 0, moved: false }).unwrap_or_default();
    }
    /// Enter after a bare ";" is only the end of a line.
    pub(super) fn take_offer(&mut self, tab: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.offer.all.is_empty() || !tab && !self.offer.moved && self.offer.range.len() < 2 { return false }
        // The cursor may have gone elsewhere by mouse.
        if self.body_and_cursor(cx).1 != (self.offer.range.end..self.offer.range.end) { self.offer.close(); return false }
        self.choose_offer(self.offer.at, window, cx);
        true
    }
    fn choose_offer(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let o = std::mem::take(&mut self.offer);
        if let Some(s) = o.all.get(i) { self.insert_snippet(s, Some(o.range), window, cx) }
        self.offer.close();
    }
    pub(super) fn offered(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (o, c) = (&self.offer, cx.theme().colors);
        if o.all.is_empty() { return None }
        Some(v_flex().mx_6().mb_2().p_1().flex_none().rounded_md().border_1().border_color(c.border).bg(c.popover)
            .children(o.all.iter().enumerate().map(|(i, s)| h_flex().id(("snippet", i)).role(Role::ListBoxOption).aria_label(s.name.clone()).aria_selected(i == o.at).h(px(26.)).px_2().gap_3().rounded_md().cursor_pointer().when(i == o.at, |d| d.bg(c.accent))
                .child(div().flex_none().max_w(px(180.)).truncate().child(s.name.clone())).child(div().flex_1().min_w_0().truncate().text_xs().text_color(c.muted_foreground).child(first_line(&s.body)))
                .when(i == o.at, |d| d.child(div().flex_none().text_xs().text_color(c.muted_foreground).child("⇥")))
                .on_click(cx.listener(move |this, _, window, cx| this.choose_offer(i, window, cx))))))
    }
}
fn first_line(s: &str) -> String { format::shorten(&s.split_whitespace().collect::<Vec<_>>().join(" "), 120) }

/// To choose one from the palette; without a message being written it begins one.
pub(super) fn step(store: &Store) -> Step {
    let mut entries: Vec<Entry> = snippets::all(store).into_iter().map(|s| Entry::new("", s.name.clone(), {
        let s = s.clone();
        move |this, window, cx| {
            if this.composer.is_none() { let d = ugot_core::Draft { account_id: this.account_here(), ..Default::default() }; this.compose(d, window, cx) }
            if let Some(c) = this.composer.clone() { c.update(cx, |c, cx| c.insert_snippet(&s, None, window, cx)) }
        }
    }).hint(format::shorten(&first_line(&s.body), 50)).words(s.body.chars().take(200).collect::<String>())).collect();
    let none = entries.is_empty();
    entries.push(Entry::new("", if none { t!("Make your first snippet") } else { t!("Edit snippets") }, |this, window, cx| this.open_settings(super::settings::Tab::Snippets, window, cx)).hint(t!("Settings")));
    Step { title: t!("Snippet").into(), placeholder: t!("Its name, or words from it…").into(), entries, note: t!("While writing, type ; and the name, then Tab.").into(), ..Default::default() }
}

/// The list in Settings, or the form for one of them.
pub struct Editor { store: Store, back: FocusHandle, all: Vec<Snippet>, editing: Option<Option<usize>>, name: Entity<InputState>, subject: Entity<InputState>, cc: Entity<InputState>, body: Entity<TextareaState>, error: Option<SharedString> }
impl Editor {
    pub fn new(store: Store, back: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (name, subject, cc) = (field(t!("Short, as you will type it after ;"), cx), field(t!("Only if the message has none"), cx), field(t!("Nobody"), cx));
        Self { all: snippets::all(&store), store, back, editing: None, name, subject, cc, body: cx.new(|cx| TextareaState::new(window, cx).placeholder(t!("Hi {{first_name}},")).auto_grow(5, 12)), error: None }
    }
    fn edit(&mut self, i: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let s = i.and_then(|i| self.all.get(i)).cloned().unwrap_or_default();
        for (f, v) in [(&self.name, s.name), (&self.subject, s.subject), (&self.cc, s.cc.join(", "))] { f.update(cx, |f, cx| f.set_value(v, window, cx)) }
        self.body.update(cx, |f, cx| f.set_value(s.body, window, cx));
        self.name.update(cx, |f, cx| f.focus(window, cx));
        (self.editing, self.error) = (Some(i), None);
        cx.notify();
    }
    /// Closes the form. False when none was open.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.editing.take().is_some();
        if open { self.error = None; self.back.focus(window, cx); cx.notify() }
        open
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.editing else { return };
        let text = |f: &Entity<InputState>, cx: &App| f.read(cx).value().trim().to_string();
        let s = Snippet { name: text(&self.name, cx), subject: text(&self.subject, cx), cc: format::addresses(&text(&self.cc, cx)), body: self.body.read(cx).value().trim_end().to_string() };
        let wrong = if s.name.is_empty() { Some(t!("Give it a name").to_string()) } else if s.body.trim().is_empty() { Some(t!("There is no text yet").into()) }
            else if self.all.iter().enumerate().any(|(i, o)| Some(i) != at && o.name.eq_ignore_ascii_case(&s.name)) { Some(t!("There is already one with that name").into()) }
            else { s.cc.iter().find(|e| !ugot_core::actions::valid_email(e)).map(|e| t!("“{e}” is not an email address")) };
        if let Some(w) = wrong { self.error = Some(w.into()); return cx.notify() }
        let mut all = self.all.clone();
        match at { Some(i) if i < all.len() => all[i] = s, _ => all.push(s) }
        all.sort_by_key(|s| s.name.to_lowercase());
        self.keep(all, window, cx)
    }
    fn keep(&mut self, all: Vec<Snippet>, window: &mut Window, cx: &mut Context<Self>) {
        match snippets::save(&self.store, &all) { Ok(()) => { self.all = all; self.leave(window, cx); } Err(e) => self.error = Some(e.to_string().into()) }
        cx.notify()
    }
}
impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let hint = |t: String| div().text_color(c.muted_foreground).child(t);
        let field = |label: &'static str, el: AnyElement| v_flex().gap_1().child(label).child(el);
        if let Some(at) = self.editing {
            return v_flex().gap_4()
                .child(field(t!("Name"), Input::new(&self.name).aria_label(t!("Name")).into_any_element()))
                .child(field(t!("Text"), Textarea::new(&self.body).aria_label(t!("Text")).into_any_element()))
                .child(hint(t!("{{first_name}} and {{name}} are the recipient’s, {{my_name}} and {{my_first_name}} yours. {{cursor}} is where you go on writing. Anything else in braces, like {{date}}, is for you to fill in; Ugot asks before it sends a message with one left.")))
                .child(field(t!("Subject"), Input::new(&self.subject).aria_label(t!("Subject")).into_any_element()))
                .child(field(t!("Cc"), Input::new(&self.cc).aria_label(t!("Cc")).into_any_element()))
                .children(self.error.clone().map(|e| div().text_color(c.danger).child(e)))
                .child(h_flex().gap_2().child(Button::new("save-snippet").small().primary().label(t!("Save")).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                    .child(Button::new("leave-snippet").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| { this.leave(window, cx); })))
                    .child(div().flex_1())
                    .children(at.map(|i| Button::new("delete-snippet").small().ghost().label(t!("Delete")).on_click(cx.listener(move |this, _, window, cx| { let mut all = this.all.clone(); if i < all.len() { all.remove(i); } this.keep(all, window, cx) })))));
        }
        v_flex().gap_4()
            .child(hint(t!("Text you write often. In a message, type ; and its name, then Tab, or use the command palette. They stay on {here}.", here = crate::words::here())))
            .child(v_flex().children(self.all.iter().enumerate().map(|(i, s)| h_flex().id(("edit-snippet", i)).role(Role::Button).aria_label(t!("Edit {}", s.name)).py_2().gap_3().border_b_1().border_color(c.border).cursor_pointer().hover(|s| s.bg(c.muted.opacity(0.5)))
                .child(div().flex_none().w(px(150.)).truncate().child(s.name.clone())).child(div().flex_1().min_w_0().truncate().text_color(c.muted_foreground).child(first_line(&s.body)))
                .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(i), window, cx))))))
            .child(div().child(Button::new("new-snippet").small().icon(IconName::Plus).label(t!("New snippet")).on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)))))
    }
}
