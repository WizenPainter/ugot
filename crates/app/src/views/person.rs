//! One person: the card that opens on a click on their name, the menu behind a
//! right click, and copying addresses. Everything comes from the local store.

use super::menu::item;
use crate::app::Ugot;
use crate::commands::Cmd;
use crate::format;
use crate::theme::px;
use crate::who::{self, Known};
use ugot_core::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::Role;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

actions!(person, [Close]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Close, Some("Person")), KeyBinding::new("escape", Close, Some("Person > Input"))]) }

/// What floats over the window for a person, and where.
pub struct Shown { what: What, at: Point<Pixels>, _sub: Subscription }
enum What { Card(Entity<Card>), Menu(Entity<PopupMenu>) }

/// Sent mail whose blind copies were asked for, and that where the server did not know either.
#[derive(Default)]
pub struct Blind { pub unsure: HashSet<i64>, asked: HashSet<i64> }

pub fn avatar(name: &str, email: &str, size: f32) -> Div {
    div().flex_none().size(px(size)).rounded_full().flex().items_center().justify_center().bg(hsla(who::hue(email), 0.45, 0.42, 1.)).text_color(white()).text_size(px(size * 0.38)).font_weight(FontWeight::SEMIBOLD).child(who::initials(name, email))
}

/// A right click on anyone, wherever they are shown.
pub fn menu(a: &Address, me: &WeakEntity<Ugot>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let (me, a) = (me.clone(), a.clone());
    move |menu, _, _| {
        let (email, full) = (a.email.clone(), who::full(&a.name, &a.email));
        let (show, write, find) = (email.clone(), email.clone(), email.clone());
        menu.label(who::clean(a.display()))
            .item(item(&me, t!("Copy address"), None, move |this, _, cx| this.copy_text(email.clone(), t!("Address copied"), cx)))
            .item(item(&me, t!("Copy name and address"), None, move |this, _, cx| this.copy_text(full.clone(), t!("Name and address copied"), cx))).separator()
            .item(item(&me, t!("Write to them"), None, move |this, window, cx| this.write_to(&write, window, cx)))
            .item(item(&me, t!("Find mail with them"), None, move |this, window, cx| this.mail_with(&find, window, cx)))
            .item(item(&me, t!("Show card"), None, move |this, window, cx| this.show_person(&show, None, window, cx)))
    }
}

pub struct Card {
    ugot: WeakEntity<Ugot>,
    store: Store,
    person: Person,
    /// One of the user's own addresses.
    me: bool,
    focus: FocusHandle,
    /// Open while the user gives them a name.
    name: Option<(Entity<InputState>, Subscription)>,
    clock: Entity<super::clock::Clock>,
}
impl EventEmitter<DismissEvent> for Card {}

impl Card {
    fn load(&mut self, cx: &mut Context<Self>) {
        let theirs = self.person.name.clone();
        if let Ok(p) = self.store.person(&self.person.email) { self.person = p }
        if self.person.name.is_empty() { self.person.name = theirs }
        cx.notify();
    }
    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.person.shown().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Their own name")).default_value(if now == self.person.email { String::new() } else { now }));
        input.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx) });
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| if matches!(e, InputEvent::PressEnter { .. }) { this.renamed(window, cx) });
        self.name = Some((input, sub));
        cx.notify();
    }
    fn renamed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = self.name.take() else { return };
        let typed = who::clean(input.read(cx).value().trim());
        // Their own name again is no name of the user's.
        let alias = if typed == self.person.name { "" } else { &typed };
        let done = self.store.rename_person(&self.person.email, alias);
        let text = if alias.is_empty() { t!("Shown with their own name").to_string() } else { t!("Shown as {alias}, only here") };
        let _ = self.ugot.update(cx, |c, cx| match done { Ok(()) => c.say(text, None, false, cx), Err(e) => c.say(e.to_string(), None, true, cx) });
        self.focus.focus(window, cx);
        self.load(cx);
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.name.take().is_some() { self.focus.focus(window, cx); return cx.notify() }
        cx.emit(DismissEvent)
    }
    /// Leaves the card for something in the app behind it.
    fn go(&self, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let _ = cx;
        let me = self.ugot.clone();
        move |_, window, cx| { let _ = me.update(cx, |this, cx| { this.card = None; run(this, window, cx); cx.notify() }); }
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, now, p) = (cx.theme().colors, now_ms(), self.person.clone());
        let (name, email) = (who::clean(p.shown()), who::clean(&p.email));
        let full = who::full(&p.name, &p.email);
        let times = |n: usize| match n { 0 => "never".to_string(), 1 => "once".into(), n => format!("{n} times") };
        let heading = |s: &'static str| div().flex_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(c.muted_foreground).child(s);
        let copy = |label: &'static str, id: &'static str, text: String, done: &'static str, cx: &mut Context<Self>| Button::new(id).small().label(label)
            .on_click(cx.listener(move |this, _, _, cx| { let text = text.clone(); let _ = this.ugot.update(cx, |c, cx| c.copy_text(text, done, cx)); }));
        let row = |id: ElementId| h_flex().id(id).h(px(28.)).px_2().mx(px(-8.)).gap_2().rounded_md().cursor_pointer().hover(|s| s.bg(c.accent));
        let (write, all, tab) = (p.email.clone(), p.email.clone(), p.email.clone());
        v_flex().id("person").key_context("Person").track_focus(&self.focus).role(Role::Dialog).aria_label(t!("About {name}")).occlude()
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close(window, cx)))
            .w(px(368.)).max_h(window.viewport_size().height - px(24.)).overflow_y_scroll().p_4().gap_3().rounded_xl().shadow_xl().border_1().border_color(c.border).bg(c.popover).text_color(c.popover_foreground)
            .child(h_flex().flex_none().gap_3().child(avatar(&name, &p.email, 44.))
                .child(v_flex().flex_1().min_w_0().child(match &self.name {
                    Some((input, _)) => h_flex().gap_1().child(div().flex_1().min_w_0().child(Input::new(input).small().aria_label(t!("Name"))))
                        .child(Button::new("save-name").small().primary().label(t!("Save")).on_click(cx.listener(|this, _, window, cx| this.renamed(window, cx)))).into_any_element(),
                    None => div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).truncate().child(name.clone()).into_any_element(),
                })
                    // Whole, over as many lines as it takes: the end of an address is what tells a forged one.
                    .when(name != email, |d| d.child(div().text_color(c.muted_foreground).child(email)))
                    .when(!p.alias.is_empty() && !p.name.is_empty() && p.alias != p.name, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("Calls themselves {}", who::clean(&p.name))))))
                .when(!self.me, |d| d.child(Button::new("vip").ghost().small().icon(if p.vip { Icon::new(gpui_kit::component::IconName::StarFill).text_color(c.primary) } else { Icon::new(IconName::Star) }).tooltip(if p.vip { t!("VIP. Click to take away") } else { t!("Make a VIP: a star beside the name, and is:vip finds their mail") })
                    .accessibility_label("VIP").on_click(cx.listener(|this, _, _, cx| { let _ = this.store.set_vip(&this.person.email, !this.person.vip); this.load(cx) })))))
            .child(h_flex().flex_none().flex_wrap().gap_2()
                .child(Button::new("write").small().primary().icon(IconName::Pencil).label(t!("Write")).on_click(self.go(move |this, window, cx| this.write_to(&write, window, cx), cx)))
                .child(copy(t!("Copy address"), "copy-address", p.email.clone(), t!("Address copied"), cx))
                .child(copy(t!("With name"), "copy-full", full, t!("Name and address copied"), cx)))
            .child(v_flex().flex_none().text_color(c.muted_foreground)
                .child(if self.me { t!("This is one of your own addresses.").into() } else if p.wrote + p.received == 0 { t!("No mail to or from them on {}.", crate::words::here()) } else { t!("You wrote {}, they wrote {}.", times(p.wrote), times(p.received)) })
                .children(p.first.zip(p.last).filter(|_| !self.me).map(|(a, b)| if a == b { t!("On {}", format::long_date(a)) } else { t!("First {}, last {}", format::short_date(a, now), format::short_date(b, now)) })))
            .when(!self.me, |d| d.child(self.clock.clone()))
            .when(!p.recent.is_empty(), |d| d.child(v_flex().flex_none()
                .child(h_flex().child(heading(t!("Recent conversations"))).child(Button::new("all-mail").ghost().xsmall().label(t!("All mail")).on_click(self.go(move |this, window, cx| this.mail_with(&all, window, cx), cx))))
                .children(p.recent.iter().map(|t| { let id = t.id; row(("recent", id as usize).into())
                    .child(div().flex_1().min_w_0().truncate().when(t.unread, |d| d.font_weight(FontWeight::SEMIBOLD)).child(if t.subject.is_empty() { t!("(no subject)").into() } else { t.subject.clone() }))
                    .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(format::short_date(t.date, now))).on_click(self.go(move |this, window, cx| this.open_from_card(id, window, cx), cx)) }))))
            .when(!p.files.is_empty(), |d| d.child(v_flex().flex_none().child(heading(t!("Files they sent")))
                .children(p.files.iter().enumerate().map(|(i, f)| { let id = f.thread_id; row(("sent-file", i).into())
                    .child(Icon::new(IconName::Paperclip).xsmall().text_color(c.muted_foreground)).child(div().flex_1().min_w_0().truncate().child(who::clean(&f.filename)))
                    .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(format!("{} · {}", format::size(f.size), format::short_date(f.date, now)))).on_click(self.go(move |this, window, cx| this.open_from_card(id, window, cx), cx)) }))))
            .when(!self.me, |d| d.child(h_flex().flex_none().flex_wrap().gap_1().pt_2().border_t_1().border_color(c.border)
                .child(Button::new("rename").ghost().small().label(if p.alias.is_empty() && p.name.is_empty() { t!("Give a name") } else { t!("Rename") }).tooltip(t!("Only for you. They never see it.")).on_click(cx.listener(|this, _, window, cx| this.rename(window, cx))))
                .child(Button::new("person-tab").ghost().small().icon(IconName::Tag).label(p.category.map_or(t!("Always put in…").to_string(), |c| t!("Always in {}", c.title()))).on_click(self.go(move |this, window, cx| super::palette::sender(this, &tab, window, cx), cx)))
                .child(Button::new("person-block").ghost().small().icon(IconName::ShieldAlert).label(t!("Block…")).on_click({
                    let email = p.email.clone();
                    self.go(move |this, window, cx| { let step = super::daily::block(this, email.clone()); super::palette::show(this, step, window, cx) }, cx)
                }))))
    }
}

impl Ugot {
    /// What the user calls the people of the open conversation.
    pub fn known(&self) -> Known {
        let Some(t) = &self.open else { return Known::new() };
        self.store.known_as(t.messages.iter().flat_map(|m| std::iter::once(&m.from).chain(&m.to).chain(&m.cc).chain(&m.reply_to).chain(m.bcc.iter().flatten())).map(|a| a.email.as_str())).unwrap_or_default()
    }
    /// Differs when the header of a message would look different.
    pub fn headers_stamp(&self, known: &Known) -> u64 {
        let mut h = DefaultHasher::new();
        let mut k: Vec<_> = known.iter().collect();
        k.sort();
        k.hash(&mut h);
        for m in self.open.iter().flat_map(|t| &t.messages) { (m.id, &m.bcc, self.blind.unsure.contains(&m.id)).hash(&mut h) }
        for a in &self.accounts { (a.id, a.title()).hash(&mut h) }
        h.finish()
    }

    /// Mail sent before blind copies were kept: the server's copy may still say. Asked once per message, and
    /// only when the user stays with it, because each question is a connection.
    pub fn ask_blind(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &self.open else { return };
        let ids: Vec<i64> = t.messages.iter().rev().filter(|m| m.role == ugot_core::Role::Sent && m.bcc.is_none() && !self.blind.asked.contains(&m.id)).take(5).map(|m| m.id).collect();
        if ids.is_empty() { return }
        let (thread, engine) = (t.summary.id, self.services.engine.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let stays = this.update(cx, |this, _| this.open.as_ref().is_some_and(|t| t.summary.id == thread)).unwrap_or(false);
            if !stays { return }
            for id in ids {
                if !this.update(cx, |this, _| this.blind.asked.insert(id)).unwrap_or(false) { continue }
                let known = match &engine { Some(e) => e.blind_copies(id).await.ok(), None => Some(None) };
                // Found ones are stored, and the store tells. Without an answer nothing is claimed.
                if known == Some(None) { let _ = this.update(cx, |this, cx| { this.blind.unsure.insert(id); this.render_page(cx) }); }
            }
        }).detach();
    }

    /// From a link of our own page: `message/line/place`, and `/menu` after a right click. It can only mean someone in the open conversation.
    pub fn person_clicked(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.linked(link) else { return };
        let at = window.mouse_position();
        if !link.ends_with("/menu") { return self.show_person_named(&a, Some(at), window, cx) }
        let build = menu(&a, &cx.weak_entity());
        let view = PopupMenu::build(window, cx, build);
        view.focus_handle(cx).focus(window, cx);
        let sub = cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, _, cx| { this.card = None; cx.notify() });
        self.card = Some(Shown { what: What::Menu(view), at, _sub: sub });
        cx.notify();
    }
    fn linked(&self, link: &str) -> Option<Address> {
        let mut p = link.split('/');
        let (id, line, n) = (p.next()?.parse::<i64>().ok()?, p.next()?, p.next()?.parse::<usize>().ok()?);
        let m = self.open.as_ref()?.messages.iter().find(|m| m.id == id)?;
        let all = match line { "f" => std::slice::from_ref(&m.from), "t" => &m.to, "c" => &m.cc, "r" => &m.reply_to, "b" => m.bcc.as_deref()?, _ => return None };
        all.get(n).cloned()
    }

    pub fn show_person(&mut self, email: &str, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) { self.show_person_named(&Address::new("", email), at, window, cx) }
    fn show_person_named(&mut self, a: &Address, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let (ugot, store, me) = (cx.weak_entity(), self.store.clone(), who::is_me(&a.email, &self.accounts));
        let person = Person { email: a.email.clone(), name: a.name.clone(), ..Default::default() };
        let view = cx.new(|cx| { let focus = cx.focus_handle(); let clock = cx.new(|cx| super::clock::Clock::new(store.clone(), &person.email, focus.clone(), cx)); let mut c = Card { ugot, store, person, me, focus, name: None, clock }; c.load(cx); c });
        view.read(cx).focus.clone().focus(window, cx);
        let sub = cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| this.close_card(window, cx));
        let at = at.unwrap_or_else(|| point(window.viewport_size().width - px(392.), px(108.)));
        self.card = Some(Shown { what: What::Card(view), at, _sub: sub });
        cx.notify();
    }
    fn close_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.card = None;
        if self.composer.is_none() { self.focus.focus(window, cx) }
        cx.notify();
    }

    /// Over everything, the web view included: that lies below what is drawn here.
    pub(super) fn person_card(&self, _window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let s = self.card.as_ref()?;
        let what = match &s.what { What::Card(c) => c.clone().into_any_element(), What::Menu(m) => m.clone().into_any_element() };
        Some(deferred(div().id("person-back").absolute().inset_0().occlude()
            .on_any_mouse_down(cx.listener(|this, _, window, cx| this.close_card(window, cx)))
            .child(anchored().position(s.at).snap_to_window_with_margin(gpui_kit::px(12.)).child(div().occlude().on_any_mouse_down(|_, _, cx| cx.stop_propagation()).child(what)))).with_priority(1))
    }

    pub fn copy_text(&mut self, text: String, done: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.say(done, None, false, cx)
    }
    pub fn write_to(&mut self, email: &str, window: &mut Window, cx: &mut Context<Self>) {
        let d = Draft { account_id: self.account_here(), to: vec![email.into()], ..Default::default() };
        self.compose(d, window, cx)
    }
    pub fn mail_with(&mut self, email: &str, window: &mut Window, cx: &mut Context<Self>) { self.search_for(&format!("with:{email}"), window, cx) }
    fn open_from_card(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) { self.put_away_composer(cx); self.show_mail(id, window, cx) }

    pub fn run_person(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.open else { return };
        // The newest that somebody else wrote, as the list shows it.
        let Some(m) = t.messages.iter().rev().find(|m| !who::is_mine(m, &self.accounts)).or(t.messages.last()) else { return };
        match cmd {
            Cmd::Person => { let a = m.from.clone(); self.show_person_named(&a, None, window, cx) }
            Cmd::Details => if let Some(p) = &self.page { p.details() },
            Cmd::CopySender => { let e = m.from.email.clone(); self.copy_text(e.clone(), format!("{e} copied"), cx) }
            Cmd::CopyPeople => {
                let all = who::everyone(&t.messages, &self.accounts);
                let text = all.iter().map(|a| who::full(&a.name, &a.email)).collect::<Vec<_>>().join(", ");
                self.copy_text(text, if all.len() == 1 { t!("1 address copied").to_string() } else { t!("{} addresses copied", all.len()) }, cx)
            }
            Cmd::CopySubject => { let s = t.summary.subject.clone(); self.copy_text(s, t!("Subject copied"), cx) }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::Clicked;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn only_our_own_page_opens_a_card(cx: &mut TestAppContext) {
        let (v, cx) = super::super::menu::tests::open(cx);
        v.update_in(cx, |this, window, cx| {
            let i = this.rows.iter().position(|t| t.subject.contains("floor plan")).unwrap();
            this.select(i, window, cx);
            let m = this.open.as_ref().unwrap().messages.iter().find(|m| !m.cc.is_empty()).unwrap().clone();
            let go = |ours: bool, url: String, this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| { this.card = None; this.link_clicked(Clicked { url, ours }, window, cx); this.card.is_some() };
            assert!(!go(false, format!("ugot-person:{}/f/0", m.id), this, window, cx));
            assert!(go(true, format!("ugot-person:{}/f/0", m.id), this, window, cx));
            assert!(matches!(this.card.as_ref().unwrap().what, What::Card(_)));
            assert!(go(true, format!("ugot-person:{}/c/0/menu", m.id), this, window, cx) && matches!(this.card.as_ref().unwrap().what, What::Menu(_)));
            for bad in ["", "x/f/0", "999999/f/0", "1", "1/z/0", "1/c/-1"] { assert!(!go(true, format!("ugot-person:{bad}"), this, window, cx), "{bad}") }
            assert!(!go(true, format!("ugot-person:{}/c/99", m.id), this, window, cx));
        });
    }
    #[gpui_kit::test]
    fn copies_what_it_says(cx: &mut TestAppContext) {
        let (v, cx) = super::super::menu::tests::open(cx);
        v.update_in(cx, |this, window, cx| {
            let i = this.rows.iter().position(|t| t.subject.contains("floor plan")).unwrap();
            this.select(i, window, cx);
            let mut copied = |cmd: Cmd, cx: &mut Context<Ugot>| { this.run(cmd, window, cx); cx.read_from_clipboard().and_then(|c| c.text()).unwrap() };
            assert_eq!(copied(Cmd::CopySender, cx), "marta@studio.example");
            let all = copied(Cmd::CopyPeople, cx);
            assert!(all.starts_with("Marta Lind <marta@studio.example>, ") && all.contains("ines@moreau.example") && !all.contains("alex@example.com"), "{all}");
            assert!(copied(Cmd::CopySubject, cx).contains("floor plan"));
            assert!(copied(Cmd::CopyText, cx).starts_with("You're right"));
        });
    }
}
