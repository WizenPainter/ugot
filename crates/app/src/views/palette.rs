//! The window behind cmd-k: one field, a list that narrows while you type, and
//! steps that lead to another list. What it offers is in `entries`.

use super::entries;
use crate::app::Ugot;
use crate::commands::{Cmd, COMMANDS, SHEET};
use crate::keys;
use crate::fuzzy;
use crate::theme::{self, px, Looks};
use ugot_core::{Address, Store, ThreadSummary};
use ugot_core::lang::{any, mark, tr};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::Role;
use std::rc::Rc;
use std::time::Duration;

pub type Run = Rc<dyn Fn(&mut Ugot, &mut Window, &mut Context<Ugot>)>;

#[derive(Clone)]
pub enum Then { Run(Run), Step(Rc<dyn Fn(&Ugot, &App) -> Step>), /// Only something to read.
    Nothing }

/// One line. To offer something new, add one of these in `entries::root`, or
/// just a command to `COMMANDS`: those are all listed.
#[derive(Clone)]
pub struct Entry {
    pub section: SharedString,
    pub label: SharedString,
    /// Small, at the right: its key, or more about it.
    pub hint: SharedString,
    /// Other words that find it.
    pub words: SharedString,
    /// Remembered under this name to be offered first next time. Empty: never.
    pub id: SharedString,
    /// Shown while the line is only selected, and taken back if it is not chosen.
    pub preview: Option<Looks>,
    pub then: Then,
}
impl Entry {
    pub fn new(section: impl Into<SharedString>, label: impl Into<SharedString>, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static) -> Self {
        Self { section: section.into(), label: label.into(), hint: "".into(), words: "".into(), id: "".into(), preview: None, then: Then::Run(Rc::new(run)) }
    }
    pub fn step(section: impl Into<SharedString>, label: impl Into<SharedString>, step: impl Fn(&Ugot, &App) -> Step + 'static) -> Self {
        Self { then: Then::Step(Rc::new(step)), ..Self::new(section, label, |_, _, _| {}) }
    }
    pub fn text(label: impl Into<SharedString>) -> Self { Self { then: Then::Nothing, ..Self::new("", label, |_, _, _| {}) } }
    pub fn hint(mut self, s: impl Into<SharedString>) -> Self { self.hint = s.into(); self }
    pub fn words(mut self, s: impl Into<SharedString>) -> Self { self.words = s.into(); self }
    pub fn id(mut self, s: impl Into<SharedString>) -> Self { self.id = s.into(); self }
}

type Typed = Rc<dyn Fn(&str) -> Vec<Entry>>;
type Found = Rc<dyn Fn(&str, Vec<ThreadSummary>, Vec<Address>) -> Vec<Entry>>;

/// One list to choose from.
#[derive(Clone, Default)]
pub struct Step {
    /// What was chosen to get here.
    pub title: SharedString,
    pub placeholder: SharedString,
    pub entries: Vec<Entry>,
    /// The line selected at first.
    pub at: usize,
    /// More lines made from the words typed, at once. They come after what matches.
    pub typed: Option<Typed>,
    /// What is typed is read by `typed` alone, not looked for in `entries`.
    pub only_typed: bool,
    /// What `typed` understands comes before what matches, or "1 min" and Enter would choose "10 minutes before".
    pub exact: bool,
    /// Below the list, for as long as the step is there.
    pub note: SharedString,
    /// Lines from the mailbox, last, a moment later: the store, whose mail, and how to show it.
    pub find: Option<(Store, Option<Vec<i64>>, Found)>,
}

actions!(palette, [Up, Down, Choose, Back, Erase, Leave]);
pub fn bind(cx: &mut App) {
    let c = Some("Palette > Input");
    cx.bind_keys([KeyBinding::new("up", Up, c), KeyBinding::new("down", Down, c), KeyBinding::new("ctrl-p", Up, c), KeyBinding::new("ctrl-n", Down, c), KeyBinding::new("shift-tab", Up, c), KeyBinding::new("tab", Down, c),
        KeyBinding::new("enter", Choose, c), KeyBinding::new("escape", Back, c), KeyBinding::new("backspace", Erase, c), KeyBinding::new("cmd-k", Leave, c)]);
}

const RECENT: &str = "palette_recent";
/// Remembered and shown.
const KEPT: (usize, usize) = (12, 4);

pub struct Palette {
    ugot: WeakEntity<Ugot>,
    store: Store,
    input: Entity<InputState>,
    /// The way here, with what was typed at each step.
    levels: Vec<(Step, String)>,
    lines: Vec<Entry>,
    /// How many of `lines` do not come from the mailbox.
    sure: usize,
    at: usize,
    recent: Vec<String>,
    /// How things looked before a preview.
    before: Option<Looks>,
    scroll: ScrollHandle,
    search: Option<Task<()>>,
    _sub: Subscription,
}

impl Palette {
    fn new(step: Step, ugot: WeakEntity<Ugot>, store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| if matches!(e, InputEvent::Change) { this.typed(cx) });
        // However it closes, a look that was only tried on goes.
        cx.on_release(|this, cx| if let Some(l) = this.before.take() { theme::preview(cx, l) }).detach();
        let recent = store.setting(RECENT).ok().flatten().unwrap_or_default();
        let mut this = Self { ugot, store, input, levels: vec![], lines: vec![], sure: 0, at: 0, recent, before: None, scroll: ScrollHandle::new(), search: None, _sub: sub };
        this.enter(step, window, cx);
        this
    }
    fn focus(&self, window: &mut Window, cx: &mut App) { self.input.update(cx, |s, cx| s.focus(window, cx)) }
    fn text(&self, cx: &App) -> String { self.input.read(cx).value().trim().to_string() }

    fn enter(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(l) = self.levels.last_mut() { l.1 = self.input.read(cx).value().to_string() }
        let at = step.at;
        self.levels.push((step, String::new()));
        self.refill(window, cx);
        self.at = at.min(self.lines.len().saturating_sub(1));
        self.into_view();
    }
    fn refill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((step, text)) = self.levels.last().cloned() else { return };
        self.input.update(cx, |s, cx| { s.set_placeholder(step.placeholder, window, cx); s.set_value(text, window, cx) });
        self.typed(cx);
    }
    /// One step back; from the first, out.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_back(cx);
        if self.levels.len() < 2 { return window.close_dialog(cx) }
        self.levels.pop();
        self.refill(window, cx);
    }
    fn take_back(&mut self, cx: &mut Context<Self>) { if let Some(l) = self.before.take() { theme::preview(cx, l) } }

    /// What matches, the best first, but never apart from the rest of its section.
    fn matching(&self, step: &Step, typed: &str) -> Vec<Entry> {
        if typed.is_empty() {
            let first: Vec<Entry> = self.recent.iter().filter_map(|id| step.entries.iter().find(|e| e.id == *id)).take(KEPT.1).map(|e| Entry { section: t!("Recent").into(), ..e.clone() }).collect();
            return first.iter().cloned().chain(step.entries.iter().filter(|e| e.id.is_empty() || !first.iter().any(|f| f.id == e.id)).cloned()).collect();
        }
        let mut hits: Vec<(i32, usize, &Entry)> = step.entries.iter().enumerate().filter_map(|(i, e)| {
            let used = self.recent.iter().position(|r| e.id == *r).map_or(0, |n| 6 - (n as i32).min(5));
            Some((fuzzy::score(typed, &e.label, &if ugot_core::lang::is_english() { e.words.clone() } else { format!("{} {}", e.words, e.id).into() })? + used, i, e))
        }).collect();
        // Next to a good match, one that needed a correction is only noise.
        let top = hits.iter().map(|h| h.0).max().unwrap_or(0);
        hits.retain(|h| top < 70 || h.0 > 40);
        let best = |s: &SharedString| hits.iter().filter(|h| h.2.section == *s).map(|h| h.0).max();
        let mut keyed: Vec<_> = hits.iter().map(|h| (std::cmp::Reverse(best(&h.2.section)), h.2.section.clone(), std::cmp::Reverse(h.0), h.1, h.2)).collect();
        keyed.sort_by(|a, b| (a.0, &a.1, a.2, a.3).cmp(&(b.0, &b.1, b.2, b.3)));
        keyed.into_iter().map(|k| k.4.clone()).collect()
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let Some((step, _)) = self.levels.last() else { return };
        let mut lines = if step.only_typed && !text.is_empty() { vec![] } else { self.matching(step, &text) };
        if let (Some(f), false) = (&step.typed, text.is_empty()) {
            let new = f(&text);
            if step.exact && new.iter().any(|e| !matches!(e.then, Then::Nothing)) {
                lines.retain(|l| !new.iter().any(|e| e.label == l.label));
                lines.splice(0..0, new);
            } else { lines.extend(new) }
        }
        // What the mailbox said about the last words stays until it answers about these.
        let old = if step.find.is_some() && text.chars().count() > 1 { self.lines.split_off(self.sure.min(self.lines.len())) } else { vec![] };
        self.sure = lines.len();
        lines.extend(old);
        (self.lines, self.at, self.search) = (lines, 0, None);
        self.into_view();
        if let (Some((store, accounts, show)), true) = (step.find.clone(), text.chars().count() > 1) {
            self.search = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                let q = text.clone();
                let (mail, people) = cx.background_executor().spawn(async move {
                    (store.search(&q, accounts.as_deref(), 6).unwrap_or_default(), store.contacts(entries::person(&q), 3).unwrap_or_default())
                }).await;
                let _ = this.update(cx, |this, cx| {
                    let chosen = this.at < this.sure;
                    this.lines.truncate(this.sure);
                    this.lines.extend(show(&text, mail, people));
                    if !chosen { this.at = this.at.min(this.lines.len().saturating_sub(1)) }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.lines.is_empty() { return }
        self.at = to % self.lines.len();
        if let Some(l) = self.lines[self.at].preview.clone() {
            if self.before.is_none() { self.before = Some(theme::looks(cx)) }
            theme::preview(cx, l);
        }
        cx.notify();
    }
    /// Headings are lines of the list as well.
    fn into_view(&self) {
        let heads = (0..=self.at.min(self.lines.len().saturating_sub(1))).filter(|i| self.heading(*i).is_some()).count();
        self.scroll.scroll_to_item(if self.at == 0 { 0 } else { self.at + heads });
    }
    fn heading(&self, i: usize) -> Option<SharedString> {
        let e = self.lines.get(i)?;
        (!e.section.is_empty() && (i == 0 || self.lines[i - 1].section != e.section)).then(|| e.section.clone())
    }

    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.lines.get(i).cloned() else { return };
        if matches!(e.then, Then::Nothing) { return }
        self.take_back(cx);
        if !e.id.is_empty() {
            self.recent.retain(|r| *r != *e.id);
            self.recent.insert(0, e.id.to_string());
            self.recent.truncate(KEPT.0);
            if let Err(e) = self.store.set_setting(RECENT, &self.recent) { log::warn!("recent commands not saved: {e}") }
        }
        match e.then {
            Then::Nothing => {}
            Then::Step(f) => if let Some(c) = self.ugot.upgrade() { let s = f(c.read(cx), cx); self.enter(s, window, cx) },
            Then::Run(run) => {
                window.close_dialog(cx);
                let _ = self.ugot.update(cx, |this, cx| { this.focus.focus(window, cx); run(this, window, cx) });
            }
        }
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let title = self.levels.last().map(|l| l.0.title.clone()).unwrap_or_default();
        let mut list = v_flex().id("palette-list").role(Role::ListBox).aria_label(t!("Results")).w_full().max_h((window.viewport_size().height - px(230.)).min(px(420.))).overflow_y_scroll().track_scroll(&self.scroll).px_2().pb_2();
        for (i, e) in self.lines.iter().enumerate() {
            if let Some(h) = self.heading(i) { list = list.child(div().flex_none().px_2().pt(px(10.)).pb(px(3.)).truncate().text_xs().text_color(c.muted_foreground).child(h)) }
            let on = i == self.at;
            list = list.child(h_flex().id(("line", i)).role(Role::ListBoxOption).aria_label(e.label.clone()).aria_selected(on).flex_none().h(px(32.)).px_2().gap_3().rounded_md().cursor_pointer().when(on, |d| d.bg(c.accent))
                .child(div().flex_1().min_w_0().truncate().child(e.label.clone()))
                .child(div().flex_none().max_w(px(360.)).truncate().text_xs().text_color(c.muted_foreground).child(e.hint.clone()))
                .when(matches!(e.then, Then::Step(_)), |d| d.child(Icon::new(IconName::ChevronRight).xsmall().text_color(c.muted_foreground)))
                // Only a mouse that moves chooses, not one the list scrolled under.
                .on_mouse_move(cx.listener(move |this, _, _, cx| if this.at != i { this.go(i, cx) }))
                .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx))).test_support());
        }
        if self.lines.is_empty() { list = list.child(div().px_2().py_4().text_color(c.muted_foreground).child(t!("Nothing matches"))) }
        v_flex().w_full().key_context("Palette").text_size(px(13.5))
            .on_action(cx.listener(|this, _: &Up, _, cx| { let n = this.lines.len().max(1); this.go(this.at + n - 1, cx); this.into_view() }))
            .on_action(cx.listener(|this, _: &Down, _, cx| { this.go(this.at + 1, cx); this.into_view() }))
            .on_action(cx.listener(|this, _: &Choose, window, cx| this.choose(this.at, window, cx)))
            .on_action(cx.listener(|this, _: &Back, window, cx| this.back(window, cx)))
            .on_action(cx.listener(|_, _: &Leave, window, cx| window.close_dialog(cx)))
            .on_action(cx.listener(|this, _: &Erase, window, cx| if this.levels.len() > 1 && this.input.read(cx).value().is_empty() { this.back(window, cx) } else { cx.propagate() }))
            .child(h_flex().flex_none().h(px(48.)).px_3().gap_2().border_b_1().border_color(c.border)
                .child(Icon::new(IconName::Search).small().text_color(c.muted_foreground))
                .when(!title.is_empty(), |d| d.child(div().flex_none().px_2().py(px(2.)).rounded_md().bg(c.muted).text_xs().child(title)))
                .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).aria_label(t!("Command")))))
            .child(list)
            .children(self.levels.last().map(|l| l.0.note.clone()).filter(|n| !n.is_empty()).map(|n| div().flex_none().px_4().py_2().border_t_1().border_color(c.border).text_xs().text_color(c.muted_foreground).child(n)))
            .child(h_flex().flex_none().h(px(30.)).px_4().gap_4().border_t_1().border_color(c.border).text_xs().text_color(c.muted_foreground)
                .child(t!("↑↓  choose")).child(t!("↩  do it")).child(if self.levels.len() > 1 { t!("esc  back") } else { t!("esc  close") }))
    }
}

pub fn show(this: &Ugot, step: Step, window: &mut Window, cx: &mut Context<Ugot>) {
    let (me, store) = (cx.weak_entity(), this.store.clone());
    let palette = cx.new(|cx| Palette::new(step, me, store, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) { palette.update(cx, |p, cx| p.focus(window, cx)) }
        dialog.close_button(false).entrance(DialogEntrance::None).w(px(600.)).p_0().child(palette.clone())
    });
}

pub fn open(this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>) { let s = entries::root(this, cx); show(this, s, window, cx) }
pub fn switch(this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>) { let s = entries::scopes(this); show(this, s, window, cx) }
pub fn snooze(this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>) { let s = entries::snooze(this.targets()); show(this, s, window, cx) }
pub fn categorize(this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>) {
    let Some(t) = this.rows.get(this.at) else { return };
    let email = t.from_email.clone();
    sender(this, &email, window, cx)
}
pub fn sender(this: &mut Ugot, email: &str, window: &mut Window, cx: &mut Context<Ugot>) { show(this, entries::sender(email.into()), window, cx) }

/// Every key at a glance, as it is now.
pub fn shortcuts(window: &mut Window, cx: &mut Context<Ugot>) {
    let me = cx.weak_entity();
    window.open_dialog(cx, move |dialog, window, cx| {
        let c = cx.theme().colors;
        let line = |label: &str, keys: String| h_flex().gap_3().child(div().flex_1().min_w_0().truncate().child(label.to_string())).child(div().flex_none().text_xs().text_color(c.muted_foreground).child(keys));
        let shown = |id: &str| keys::of(id).iter().take(2).map(|k| keys::pretty(k)).collect::<Vec<_>>().join(t!("  or  "));
        let title = |t: &str| v_flex().gap(px(3.)).pb_4().child(div().pb_1().font_weight(FontWeight::SEMIBOLD).child(t.to_string()));
        let section = |(name, cmds): &(&str, &[Cmd])| {
            let mut d = title(&any(name));
            for cmd in cmds.iter().filter(|c| **c != Cmd::Palette) {
                let (Some(x), k) = (COMMANDS.iter().find(|x| x.cmd == *cmd), shown(&keys::id(*cmd))) else { continue };
                if !k.is_empty() { d = d.child(line(tr(x.label), k)) }
            }
            let more: &[(&str, &str)] = match *name { "Write" => &[(mark("Send"), "composer::SendNow"), (mark("Send and archive"), "composer::SendArchive")], _ => &[] };
            let (one, nine) = (keys::label("line-1"), keys::label("line-9"));
            d.children(more.iter().map(|(l, id)| line(&any(l), shown(id)))).when(*name == "Go to" && !one.is_empty() && !nine.is_empty(), |d| d.child(line(t!("The accounts and groups in the sidebar"), t!("{one} to {nine}"))))
        };
        // Those that have no line above and were given a key.
        let own: Vec<_> = keys::rows().into_iter().filter(|r| r.only_in_list() && !r.id.starts_with("line-") && !SHEET.iter().any(|s| s.1.iter().any(|c| keys::id(*c) == r.id))).map(|r| (any(&r.label).into(), r.id))
            .chain(keys::saved().own.keys().filter(|id| !keys::rows().iter().any(|r| r.id == **id)).map(|id| (super::keystab::name(id, cx), id.clone()))).filter(|(_, id)| !keys::of(id).is_empty()).collect();
        let palette = shown("palette");
        let me = me.clone();
        dialog.w(px(860.)).title(t!("Keyboard shortcuts")).child(v_flex().id("sheet").max_h(window.viewport_size().height - px(110.)).overflow_y_scroll().text_size(px(13.))
            .child(h_flex().mb_4().px_3().py_2().gap_3().rounded_md().bg(c.muted)
                .child(div().flex_1().min_w_0().child(t!("Command palette: do anything by typing its name"))).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(palette))
                .child(Button::new("change-keys").small().label(t!("Change shortcuts…")).on_click(move |_, window, cx| { window.close_dialog(cx); let _ = me.update(cx, |this, cx| this.open_settings(super::settings::Tab::Keys, window, cx)); })))
            .child(h_flex().items_start().gap_8()
                .child(v_flex().flex_1().min_w_0().children(SHEET[..2].iter().chain(&SHEET[4..5]).chain(&SHEET[8..]).map(section)))
                .child(v_flex().flex_1().min_w_0().children(SHEET[2..4].iter().chain(&SHEET[5..8]).map(section))
                    .when(!own.is_empty(), |d| d.child(title(t!("Others with a key")).children(own.iter().map(|(l, id)| line(l, shown(id)))))))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Place;
    use crate::services::Services;
    use core::prelude::v1::test;
    use ugot_core::{MemorySecrets, View};
    use std::sync::Arc;

    fn start(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); theme::start(store.clone(), cx); crate::commands::bind(cx); bind(cx) });
        let (services, _) = Services::start(store, Arc::new(MemorySecrets::default()), true);
        let slot = Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view({ let slot = slot.clone(); move |window, cx| {
            let v = cx.new(|cx| Ugot::new(services, window, cx));
            *slot.borrow_mut() = Some(v.clone());
            gpui_kit::component::Root::new(v, window, cx)
        }});
        let v = slot.borrow_mut().take().unwrap();
        (v, cx)
    }
    fn palette(v: &Entity<Ugot>, cx: &mut VisualTestContext) -> Entity<Palette> {
        v.update_in(cx, |this, window, cx| { let (s, me, store) = (entries::root(this, cx), cx.weak_entity(), this.store.clone()); cx.new(|cx| Palette::new(s, me, store, window, cx)) })
    }
    fn write(p: &Entity<Palette>, text: &str, cx: &mut VisualTestContext) -> Vec<String> {
        p.update_in(cx, |p, window, cx| { p.input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx)); p.typed(cx) });
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        p.read_with(cx, |p, _| p.lines.iter().map(|l| l.label.to_string()).collect())
    }
    fn choose(p: &Entity<Palette>, label: &str, cx: &mut VisualTestContext) {
        p.update_in(cx, |p, window, cx| { let i = p.lines.iter().position(|l| l.label.contains(label)).unwrap_or_else(|| panic!("no {label}")); p.choose(i, window, cx) })
    }

    #[gpui_kit::test]
    fn finds_commands_mail_and_people(cx: &mut TestAppContext) {
        let (v, cx) = start(cx);
        let p = palette(&v, cx);
        let l = write(&p, "archvie", cx);
        assert_eq!(l[0], "Archive");
        // Commands first, then the search, and what the mailbox adds below those.
        let l = write(&p, "jonas", cx);
        assert_eq!(l, ["Search mail for “jonas”", "Write to Jonas Weber", "Mail from Jonas Weber", "About Jonas Weber", "Copy address of Jonas Weber", "Jonas Weber · Dinner on Friday?"]);
        assert!(write(&p, "write to jonas", cx).contains(&"Write to Jonas Weber".to_string()));
        write(&p, "jonas", cx);
        choose(&p, "Dinner on Friday", cx);
        // Opened in the list as well, so that Archive means this one.
        v.read_with(cx, |v, _| { assert_eq!(v.rows[v.at].subject, "Dinner on Friday?"); assert_eq!(v.open.as_ref().unwrap().summary.id, v.rows[v.at].id) });
        let p = palette(&v, cx);
        write(&p, "jonas", cx);
        choose(&p, "Mail from", cx);
        v.read_with(cx, |v, _| assert!(v.rows.len() == 1 && v.query == "from:\"jonas@weber.example\""));
        let p = palette(&v, cx);
        write(&p, "jonas", cx);
        choose(&p, "Write to", cx);
        v.read_with(cx, |v, _| assert!(v.composer.is_some()));
    }
    #[gpui_kit::test]
    fn what_is_understood_comes_before_what_looks_like_it(cx: &mut TestAppContext) {
        let (v, cx) = start(cx);
        let line = |l: &str| Entry::new("", l.to_string(), |_, _, _| {});
        for (exact, first) in [(true, "1 minute before"), (false, "10 minutes before")] {
            let p = v.update_in(cx, |this, window, cx| {
                let s = Step { entries: vec![line("10 minutes before"), line("15 minutes before")], exact, typed: Some(Rc::new(move |t| match t { "1 min" => vec![line("1 minute before")], "10 min" => vec![line("10 minutes before")], _ => vec![Entry::text("not that")] })), ..Default::default() };
                let (me, store) = (cx.weak_entity(), this.store.clone());
                cx.new(|cx| Palette::new(s, me, store, window, cx))
            });
            assert_eq!(write(&p, "1 min", cx)[0], first);
            assert_eq!(write(&p, "10 min", cx).iter().filter(|l| *l == "10 minutes before").count(), if exact { 1 } else { 2 });
            assert_eq!(write(&p, "minutes", cx), ["10 minutes before", "15 minutes before", "not that"]);
        }
    }
    #[gpui_kit::test]
    fn acts_on_what_it_showed_or_not_at_all(cx: &mut TestAppContext) {
        let (v, cx) = start(cx);
        let p = palette(&v, cx);
        let first = v.read_with(cx, |v, _| v.rows[0].id);
        // The first conversation leaves while the palette is open.
        v.update_in(cx, |v, window, cx| { v.store.act(ugot_core::actions::Action::Trash, &[first]).unwrap(); v.reload(cx); v.show(false, window, cx) });
        let next = v.read_with(cx, |v, _| v.rows[0].id);
        choose(&p, "Archive", cx);
        v.read_with(cx, |v, _| { assert!(v.rows[0].id == next && v.toast.as_ref().unwrap().bad) });
        // Steps and undo, for a selection.
        let ids: Vec<i64> = v.update(cx, |v, _| { let ids: Vec<i64> = v.rows[1..4].iter().map(|t| t.id).collect(); v.marked.set(ids.iter().copied()); ids });
        let p = palette(&v, cx);
        p.read_with(cx, |p, _| { assert_eq!(p.lines[0].section, "Recent"); assert!(p.lines.iter().any(|l| l.section == "3 conversations")); assert!(!p.lines.iter().any(|l| l.label == "Reply")) });
        choose(&p, "Snooze", cx);
        let l = write(&p, "tomorrow 9", cx);
        assert_eq!(l, ["Until tomorrow 09:00"]);
        choose(&p, "Until", cx);
        v.update_in(cx, |v, window, cx| { assert!(!v.rows.iter().any(|t| ids.contains(&t.id))); v.undo_last(window, cx); assert_eq!(v.rows.iter().filter(|t| ids.contains(&t.id)).count(), 3) });
    }
    #[gpui_kit::test]
    fn a_theme_tried_on_comes_off_again(cx: &mut TestAppContext) {
        let (v, cx) = start(cx);
        let was = cx.update(|_, cx| theme::looks(cx));
        let p = palette(&v, cx);
        choose(&p, "Change theme", cx);
        p.update(cx, |p, cx| { let i = p.lines.iter().position(|l| l.label == "Mint").unwrap(); p.go(i, cx) });
        cx.update(|_, cx| assert!(theme::looks(cx) != was && theme::looks(cx).light == "Mint"));
        p.update_in(cx, |p, window, cx| p.back(window, cx));
        cx.update(|_, cx| assert!(theme::looks(cx) == was));
        choose(&p, "Change theme", cx);
        p.update(cx, |p, cx| p.go(3, cx));
        // Closed by a click beside it.
        drop(p);
        cx.update(|_, _| {});
        cx.run_until_parked();
        cx.update(|_, cx| assert!(theme::looks(cx) == was));
    }
    #[gpui_kit::test]
    fn unread_only(cx: &mut TestAppContext) {
        let (v, cx) = start(cx);
        v.update_in(cx, |v, window, cx| {
            v.run(Cmd::Unread, window, cx);
            let n = v.rows.len();
            assert!(n > 3 && v.rows.iter().all(|t| t.unread));
            // Reading some keeps them here, and J goes on to the next.
            let ids: Vec<i64> = v.rows.iter().map(|t| t.id).collect();
            for i in 0..3 { v.select(i, window, cx); assert_eq!((v.rows[v.at].id, v.rows.len()), (ids[i], n)); assert!(!v.rows[i].unread) }
            v.run(Cmd::Trash, window, cx);
            assert_eq!(v.rows.len(), n - 1);
            v.undo_last(window, cx);
            assert_eq!(v.rows.iter().map(|t| t.id).collect::<Vec<_>>(), ids);
            v.run(Cmd::Refresh, window, cx);
            assert_eq!(v.rows.len(), n - 3);
            v.go(Place::Mail(View::Sent), v.scope.clone(), window, cx);
            assert!(v.only_unread.is_some());
            v.run(Cmd::Unread, window, cx);
            v.run(Cmd::GoInbox, window, cx);
            assert_eq!(v.rows.len(), 100);
            v.search_for("invoice", window, cx);
            let all = v.rows.len();
            v.run(Cmd::Unread, window, cx);
            assert!(!v.rows.is_empty() && v.rows.len() < all && v.query == "invoice");
        });
    }
}
