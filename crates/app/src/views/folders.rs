//! The user's folders, or labels with Gmail: the tree under an account, filing
//! mail by dragging or by typing a name, and making, renaming and deleting them.

use super::menu::item;
use super::palette::{self, Entry, Step};
use crate::app::{Ugot, Place, Scope, Undoable};
use crate::commands::Cmd;
use crate::theme::px;
use ugot_core::actions::Action as Act;
use ugot_core::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::Role;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

type Me = WeakEntity<Ugot>;
/// What is open in the sidebar: accounts, and folders that are closed although their account is open.
const SHOWN: &str = "folders_shown";

#[derive(Default)]
pub struct Folders { list: Vec<UserFolder>, unread: HashMap<i64, usize>, shown: (BTreeSet<i64>, BTreeSet<i64>), read: bool }
impl Folders {
    pub fn get(&self, id: i64) -> Option<&UserFolder> { self.list.iter().find(|f| f.id == id) }
    pub fn load(&mut self, store: &Store) -> ugot_core::Result<()> { self.set(store.user_folders()?, store.folder_unread()?, store) }
    pub fn set(&mut self, list: Vec<UserFolder>, unread: HashMap<i64, usize>, store: &Store) -> ugot_core::Result<()> {
        (self.list, self.unread) = (list, unread);
        if !std::mem::replace(&mut self.read, true) { self.shown = store.setting(SHOWN)?.unwrap_or_default(); }
        Ok(())
    }
    fn of(&self, account: i64) -> impl Iterator<Item = &UserFolder> { self.list.iter().filter(move |f| f.account_id == account) }
}

/// Conversations on their way to a folder. Which ones is asked on arrival: the whole selection, or just this one.
pub(super) struct Carried { pub id: i64, pub text: SharedString }
impl Render for Carried {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        div().px_3().py_1().max_w(px(260.)).truncate().rounded_md().shadow_lg().bg(c.primary).text_color(c.primary_foreground).text_size(px(13.)).child(self.text.clone())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum For { Move, Label, Go }

fn new_one(labels: bool) -> &'static str { if labels { t!("New label") } else { t!("New folder") } }
/// `inside` is an account or a folder.
fn new_in(labels: bool, inside: &str) -> String { if labels { t!("New label in {inside}") } else { t!("New folder in {inside}") } }

impl Ugot {
    /// The folder that is shown.
    pub fn folder(&self) -> Option<&UserFolder> { if let Place::Folder(id) = self.place { self.folders.get(id) } else { None } }
    fn has_labels(&self, account: i64) -> bool { self.accounts.iter().any(|a| a.id == account && a.labels) }
    fn has_folders(&self, account: i64) -> bool { self.accounts.iter().any(|a| a.id == account && a.settings.protocol != Protocol::Pop) }
    fn keep_shown(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.store.set_setting(SHOWN, &self.folders.shown) { self.say(e.to_string(), None, true, cx) }
        cx.notify();
    }

    // ---------------------------------------------------------- the sidebar

    /// Opens and closes an account's folders. Goes into the account's row.
    pub(super) fn folder_toggle(&self, account: i64, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.has_folders(account) { return None }
        let open = self.folders.shown.0.contains(&account);
        Some(self.chevron(("folders", account as usize).into(), open, match (open, self.has_labels(account)) { (true, true) => t!("Hide labels"), (true, false) => t!("Hide folders"), (false, true) => t!("Show labels"), (false, false) => t!("Show folders") }.into(), cx, move |this| &mut this.folders.shown.0, account))
    }
    fn chevron(&self, id: ElementId, open: bool, label: String, cx: &mut Context<Self>, set: fn(&mut Self) -> &mut BTreeSet<i64>, key: i64) -> Stateful<Div> {
        let c = cx.theme().colors;
        div().id(id).role(Role::Button).aria_label(label).flex_none().flex().items_center().justify_center().size(px(18.)).rounded(px(4.)).cursor_pointer().text_color(c.muted_foreground).hover(|s| s.bg(c.sidebar_border))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
            .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let s = set(this); if !s.remove(&key) { s.insert(key); } this.keep_shown(cx) }))
    }

    /// An account's folders, once they were opened. Goes below the account's row.
    /// `indent` is the padding of the account's own row.
    pub(super) fn folder_tree(&self, account: i64, indent: f32, cx: &mut Context<Self>) -> Option<Div> {
        if !self.has_folders(account) || !self.folders.shown.0.contains(&account) { return None }
        let (c, labels, me) = (cx.theme().colors, self.has_labels(account), cx.weak_entity());
        let mut rows = vec![];
        let mut hidden: Option<String> = None;
        let all: Vec<&UserFolder> = self.folders.of(account).collect();
        for (i, f) in all.iter().enumerate() {
            if hidden.as_ref().is_some_and(|h| f.name.starts_with(h.as_str())) { continue }
            hidden = None;
            // Its parents are all in the list, or it is shown further left with their names.
            let above = |name: &str| name.match_indices('/').filter(|(i, _)| all.iter().any(|x| x.name == name[..*i])).count();
            let depth = above(&f.name);
            let title = if f.depth() == depth { f.leaf().to_string() } else { let known = (0..f.name.len()).rev().filter(|i| f.name.as_bytes()[*i] == b'/').find(|i| all.iter().any(|x| x.name == f.name[..*i])); known.map_or(f.name.clone(), |i| f.name[i + 1..].into()) };
            let parent = all.get(i + 1).is_some_and(|n| n.name.starts_with(&format!("{}/", f.name)));
            let closed = self.folders.shown.1.contains(&f.id);
            if parent && closed { hidden = Some(format!("{}/", f.name)) }
            // A closed one also speaks for what is in it.
            let within = format!("{}/", f.name);
            let n: usize = if closed { all.iter().filter(|x| x.id == f.id || x.name.starts_with(&within)).filter_map(|x| self.folders.unread.get(&x.id)).sum() } else { self.folders.unread.get(&f.id).copied().unwrap_or(0) };
            let (id, on) = (f.id, self.place == Place::Folder(f.id));
            rows.push(h_flex().id(("folder", id as usize)).role(Role::Button).aria_label(f.name.clone()).aria_selected(on).h(px(26.)).pl(px(indent + 12. + 12. * depth.min(6) as f32)).pr_2().gap(px(5.)).rounded_md().cursor_pointer()
                .when(on, |d| d.bg(c.sidebar_accent).text_color(c.sidebar_accent_foreground).font_weight(FontWeight::MEDIUM)).hover(|s| s.bg(c.sidebar_accent))
                .child(Icon::new(if labels { IconName::Tag } else { IconName::Folder }).xsmall().text_color(c.muted_foreground))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .when(parent, |d| d.child(self.chevron(("inside", id as usize).into(), !closed, if closed { t!("Show what is in {}", f.leaf()) } else { t!("Hide what is in {}", f.leaf()) }, cx, |this| &mut this.folders.shown.1, id)))
                .when(n > 0, |d| d.child(div().flex_none().text_xs().text_color(c.muted_foreground).child(n.to_string())))
                .drag_over::<Carried>(move |s, _, _, _| s.bg(c.primary).text_color(c.primary_foreground))
                .on_drop(cx.listener(move |this, d: &Carried, window, cx| { let ids = this.clicked(d.id); this.file_into(id, &ids, window, cx) }))
                .on_click(cx.listener(move |this, _, window, cx| this.go(Place::Folder(id), Scope::Account(account), window, cx)))
                .context_menu(folder_menu(f, labels, &me)));
        }
        let new = h_flex().id(("new-folder", account as usize)).role(Role::Button).aria_label(new_one(labels)).h(px(26.)).pl(px(indent + 12.)).pr_2().gap(px(5.)).rounded_md().cursor_pointer().text_color(c.muted_foreground).hover(|s| s.bg(c.sidebar_accent))
            .child(Icon::new(IconName::Plus).xsmall()).child(new_one(labels))
            .on_click(cx.listener(move |this, _, window, cx| this.ask_name(account, Naming::New(String::new()), window, cx)));
        Some(v_flex().gap(px(1.)).pb_1().children(rows).child(new))
    }

    // --------------------------------------------------------------- filing

    /// Moves conversations into a folder, or labels and archives them. From another label they move, so that one goes.
    pub(super) fn file_into(&mut self, folder: i64, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.folders.get(folder).cloned() else { return };
        if self.place == Place::Folder(folder) || ids.is_empty() { return }
        if self.seen_as() == ugot_core::View::Spam { return self.say(t!("Move it to the inbox first"), None, false, cx) }
        let from = self.folder().filter(|x| self.query.is_empty() && x.account_id == f.account_id && self.has_labels(f.account_id)).map(|x| x.id);
        self.file(ids, &std::iter::once(Act::Move(folder)).chain(from.map(Act::Unlabel)).collect::<Vec<_>>(), &t!("Moved to {}", f.leaf()), window, cx)
    }
    /// Several steps that are one to the user, also when they are undone.
    pub(super) fn file(&mut self, ids: &[i64], steps: &[Act], done: &str, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.order();
        let mut undo: Option<actions::Undo> = None;
        for s in steps {
            match self.store.act(*s, ids) {
                Ok(u) => undo = Some(match undo { Some(first) => first.then(u), None => u }),
                Err(e) => { self.say(e.to_string(), None, true, cx); break }
            }
        }
        if let Some(u) = undo {
            self.marked.clear();
            let text = if ids.len() == 1 { done.to_string() } else { format!("{done} · {}", crate::words::conversations(ids.len())) };
            self.say(text, Some(Undoable::Mail(u, ids.to_vec())), false, cx);
        }
        self.patch(ids, cx);
        self.move_on(was);
        self.show(false, window, cx);
    }
    pub(super) fn label(&mut self, folder: i64, on: bool, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.folders.get(folder).map(|f| f.leaf().to_string()) else { return };
        if on { self.file(ids, &[Act::Label(folder)], &t!("Labelled {name}"), window, cx) } else { self.file(ids, &[Act::Unlabel(folder)], &t!("Label {name} removed"), window, cx) }
    }
    /// The one account these conversations are in.
    fn account_of(&self, ids: &[i64]) -> Option<i64> {
        let of = |id: &i64| self.rows.iter().find(|t| t.id == *id).map(|t| t.account_id).or_else(|| self.store.thread(*id).ok().flatten().map(|t| t.summary.account_id));
        let first = of(ids.first()?)?;
        ids.iter().all(|i| of(i) == Some(first)).then_some(first)
    }

    /// What all of them are in.
    fn common_folders(&self, ids: &[i64]) -> BTreeSet<i64> { self.rows.iter().filter(|t| ids.contains(&t.id)).map(|t| t.folders.iter().copied().collect::<BTreeSet<i64>>()).reduce(|a, b| &a & &b).unwrap_or_default() }

    /// Pick a folder by typing. A name that does not exist can be made on the spot.
    pub fn choose_folder(&mut self, what: For, window: &mut Window, cx: &mut Context<Self>) {
        let ids = if what == For::Go { vec![] } else { self.targets() };
        self.choose_for(what, ids, window, cx)
    }
    fn choose_for(&mut self, what: For, ids: Vec<i64>, window: &mut Window, cx: &mut Context<Self>) {
        if what != For::Go && ids.is_empty() { return }
        match self.folder_step(what, &ids) { Ok(s) => palette::show(self, s, window, cx), Err(e) => self.say(e, None, true, cx) }
    }
    /// The same as a list in the palette, or why there is none.
    pub(super) fn folder_step(&self, what: For, ids: &[i64]) -> std::result::Result<Step, &'static str> {
        let account = if what == For::Go { None } else {
            let a = self.account_of(ids).ok_or(t!("These conversations are in different accounts. Choose from one account at a time"))?;
            if !self.has_folders(a) { return Err(t!("This account is read over POP, which has no folders")) }
            if what == For::Label && !self.has_labels(a) { return Err(t!("This account has folders instead of labels. Press V to move mail into one")) }
            Some(a)
        };
        let labels = account.is_some_and(|a| self.has_labels(a));
        let (many, on) = (self.accounts.len() > 1, self.common_folders(ids));
        let entries = self.folders.list.iter().filter(|f| account.is_none_or(|a| a == f.account_id)).map(|f| {
            let (id, of, has) = (f.id, ids.to_vec(), what == For::Label && on.contains(&f.id));
            let hint = if has { t!("On it, remove").into() } else if account.is_none() && many { self.accounts.iter().find(|a| a.id == f.account_id).map(|a| a.title().to_string()).unwrap_or_default() } else { String::new() };
            Entry::new("", f.name.clone(), move |this, window, cx| this.chosen(what, id, !has, &of, window, cx)).words(hint.clone()).hint(hint).id(if what == For::Go { format!("folder {id}") } else { String::new() })
        }).collect();
        let (taken, of) = (self.folders.list.iter().filter(|f| Some(f.account_id) == account).map(|f| f.name.to_lowercase()).collect::<Vec<_>>(), ids.to_vec());
        Ok(Step {
            title: match (what, labels) { (For::Go, _) => t!("Go to"), (For::Label, _) => t!("Label"), _ => t!("Move to") }.into(),
            placeholder: match (what, labels) { (For::Go, _) => t!("A folder or label…"), (For::Label, _) => t!("Add or remove a label, or type a new one…"), (_, true) => t!("Label and archive, or type a new label…"), _ => t!("A folder, or type a new one…") }.into(),
            entries,
            typed: account.map(|a| -> Rc<dyn Fn(&str) -> Vec<Entry>> { Rc::new(move |typed| {
                let (name, of) = (typed.trim().to_string(), of.clone());
                if name.is_empty() || taken.contains(&name.to_lowercase()) { return vec![] }
                vec![Entry::new("", t!("Create “{name}”"), move |this, window, cx| match this.store.create_folder(a, &name) {
                    Ok(id) => { let _ = this.folders.load(&this.store); this.chosen(what, id, true, &of, window, cx) }
                    Err(e) => this.say(e.to_string(), None, true, cx),
                }).hint(new_one(labels))]
            }) }),
            ..Default::default()
        })
    }
    fn chosen(&mut self, what: For, id: i64, on: bool, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        match what {
            For::Move => self.file_into(id, ids, window, cx),
            For::Label => self.label(id, on, ids, window, cx),
            For::Go => if let Some(a) = self.folders.get(id).map(|f| f.account_id) { self.go(Place::Folder(id), Scope::Account(a), window, cx) },
        }
    }

    // ------------------------------------------------------------- managing

    /// From the palette: for the account that is shown, or that of the open conversation.
    pub fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = if let Scope::Account(id) = self.scope { Some(id) } else { self.rows.get(self.at).map(|t| t.account_id) };
        match here.filter(|a| self.has_folders(*a)).or_else(|| self.accounts.iter().map(|a| a.id).find(|a| self.has_folders(*a))) {
            Some(a) => self.ask_name(a, Naming::New(String::new()), window, cx),
            None => self.say(t!("None of your accounts has folders"), None, true, cx),
        }
    }
    fn ask_name(&mut self, account: i64, what: Naming, window: &mut Window, cx: &mut Context<Self>) {
        let labels = self.has_labels(account);
        let whose = self.accounts.iter().find(|a| a.id == account).map(|a| a.title().to_string()).unwrap_or_default();
        let (title, now, ok): (String, String, &str) = match &what {
            Naming::New(inside) if inside.is_empty() => (new_in(labels, &whose), String::new(), t!("Create")),
            Naming::New(inside) => (new_in(labels, inside), String::new(), t!("Create")),
            Naming::Rename(f) => (t!("Rename {}", f.leaf()), f.leaf().to_string(), t!("Rename")),
        };
        let input = cx.new(|cx| { let mut s = InputState::new(window, cx).placeholder(t!("Name")); s.set_value(now, window, cx); s });
        let me = cx.weak_entity();
        let run = std::rc::Rc::new(move |name: String, window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            let _ = me.update(cx, |this, cx| {
                this.focus.focus(window, cx);
                let r = match &what {
                    Naming::New(inside) => this.store.create_folder(account, &if inside.is_empty() { name } else { format!("{inside}/{name}") }).map(|_| { if this.folders.shown.0.insert(account) { this.keep_shown(cx) } }),
                    Naming::Rename(f) => this.store.rename_folder(f.id, &name),
                };
                if let Err(e) = r { this.say(e.to_string(), None, true, cx) }
                this.reload(cx);
            });
        });
        let (enter, first) = (run.clone(), std::cell::Cell::new(true));
        // Lives as long as the dialog, which holds it.
        let sub = std::rc::Rc::new(window.subscribe(&input, cx, move |input, e: &InputEvent, window, cx| if matches!(e, InputEvent::PressEnter { .. }) { enter(input.read(cx).value().to_string(), window, cx) }));
        window.open_dialog(cx, move |dialog, window, cx| {
            let _keep = &sub;
            if first.replace(false) { input.update(cx, |s, cx| s.focus(window, cx)) }
            let (run, field) = (run.clone(), input.clone());
            dialog.w(px(400.)).title(title.clone()).child(v_flex().gap_3().child(Input::new(&input).aria_label(t!("Name")))
                .child(h_flex().justify_end().gap_2()
                    .child(Button::new("cancel-name").label(t!("Cancel")).on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("ok-name").primary().label(ok).on_click(move |_, window, cx| { let name = field.read(cx).value().to_string(); run(name, window, cx) }))))
        });
    }
    fn ask_delete(&mut self, f: UserFolder, window: &mut Window, cx: &mut Context<Self>) {
        let (me, labels) = (cx.weak_entity(), self.has_labels(f.account_id));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (me, id) = (me.clone(), f.id);
            dialog.title(t!("Delete {}?", f.leaf())).description(if labels { t!("Its mail stays, only the label goes.") } else { t!("Only an empty folder can be deleted. No mail is lost.") })
                .button_props(DialogButtonProps::default().ok_text(t!("Delete")).ok_variant(ButtonVariant::Danger).show_cancel(true))
                .on_ok(move |_, window, cx| { let _ = me.update(cx, |this, cx| {
                    if let Err(e) = this.store.delete_folder(id) { this.say(e.to_string(), None, true, cx) }
                    this.reload(cx);
                    this.show(false, window, cx);
                }); true })
        });
    }

    /// Where else a conversation is filed: for a row of the list and the reader. `most` keeps rows from filling up.
    pub(super) fn folder_chips(&self, t: &ThreadSummary, most: usize, cx: &App) -> Vec<Div> {
        let c = cx.theme().colors;
        let names: Vec<&UserFolder> = t.folders.iter().filter(|f| self.place != Place::Folder(**f)).filter_map(|f| self.folders.get(*f)).collect();
        let chip = |text: String| div().flex_none().max_w(px(96.)).truncate().px(px(5.)).rounded_sm().text_xs().bg(c.muted).text_color(c.muted_foreground).child(text);
        let rest = names.len().saturating_sub(most);
        names.iter().take(most).map(|f| chip(f.leaf().into())).chain((rest > 0).then(|| chip(format!("+{rest}")))).collect()
    }
}

enum Naming { New(String), Rename(UserFolder) }

fn folder_menu(f: &UserFolder, labels: bool, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let (f, me) = (f.clone(), me.clone());
    move |menu, _, _| {
        let (id, account) = (f.id, f.account_id);
        let named = |label: &'static str, f: UserFolder, run: fn(&mut Ugot, UserFolder, &mut Window, &mut Context<Ugot>)| item(&me, label, None, move |this, window, cx| run(this, f.clone(), window, cx));
        menu.item(item(&me, t!("Open"), None, move |this, window, cx| this.go(Place::Folder(id), Scope::Account(account), window, cx)))
            .item(item(&me, t!("Mark all as read"), None, move |this, window, cx| {
                let q = ThreadQuery { folder: Some(id), limit: 100_000, ..ThreadQuery::new(ugot_core::View::Archive) };
                match this.store.threads(&q) {
                    Ok(p) => { let ids: Vec<i64> = p.threads.iter().filter(|t| t.unread).map(|t| t.id).collect(); if ids.is_empty() { this.say(t!("Everything here is read already"), None, false, cx) } else { this.act_on(&ids, Act::MarkRead, t!("Marked as read"), window, cx) } }
                    Err(e) => this.say(e.to_string(), None, true, cx),
                }
            })).separator()
            .item(named(if labels { t!("New label inside…") } else { t!("New folder inside…") }, f.clone(), |this, f, window, cx| this.ask_name(f.account_id, Naming::New(f.name), window, cx)))
            .item(named(t!("Rename…"), f.clone(), |this, f, window, cx| this.ask_name(f.account_id, Naming::Rename(f), window, cx)))
            .item(named(t!("Delete…"), f.clone(), |this, f, window, cx| this.ask_delete(f, window, cx)).danger())
    }
}

/// "Move to" and "Label" in the menu of these conversations.
pub(super) struct Filing { ids: Vec<i64>, labels: bool, /// Whether each of these is on them.
    all: Vec<(i64, String, bool)>, here: Option<i64> }
impl Filing {
    /// `None` when they are of several accounts, or of one without folders.
    pub(super) fn of(this: &Ugot, ids: &[i64]) -> Option<Self> {
        // More are found faster by typing.
        const MOST: usize = 15;
        let account = this.account_of(ids).filter(|a| this.has_folders(*a))?;
        let on = this.common_folders(ids);
        Some(Self { ids: ids.to_vec(), labels: this.has_labels(account), all: this.folders.of(account).take(MOST).map(|f| (f.id, f.name.clone(), on.contains(&f.id))).collect(), here: this.folder().map(|f| f.id) })
    }
    pub(super) fn submenus(self, menu: PopupMenu, me: &Me, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let picker = |what: For, key: Cmd| { let (me, ids) = (me.clone(), self.ids.clone()); move |menu: PopupMenu| { let ids = ids.clone(); menu.separator().item(item(&me, t!("Other or new…"), Some(key), move |this, window, cx| this.choose_for(what, ids.clone(), window, cx))) } };
        let (to_move, to_label) = (picker(For::Move, Cmd::MoveTo), picker(For::Label, Cmd::Label));
        let Self { ids, labels, all, here } = self;
        let menu = menu.submenu(t!("Move to"), window, cx, { let (me, ids, all) = (me.clone(), ids.clone(), all.clone()); move |menu, _, _| {
            to_move(all.iter().filter(|f| Some(f.0) != here).fold(menu, |menu, (id, name, _)| { let (id, ids) = (*id, ids.clone()); menu.item(item(&me, name.clone(), None, move |this, window, cx| this.file_into(id, &ids, window, cx))) }))
        }});
        if !labels { return menu }
        menu.submenu(t!("Label"), window, cx, { let me = me.clone(); move |menu, _, _| {
            to_label(all.iter().fold(menu, |menu, (id, name, on)| { let (id, on, ids) = (*id, *on, ids.clone()); menu.item(item(&me, name.clone(), None, move |this, window, cx| this.label(id, !on, &ids, window, cx)).checked(on)) }))
        }})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use crate::services::Services;
    use ugot_core::{MemorySecrets, View};
    use gpui::{TestAppContext, VisualTestContext};
    use std::sync::Arc;

    fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); crate::theme::start(store.clone(), cx); crate::commands::bind(cx) });
        let (services, _) = Services::start(store, Arc::new(MemorySecrets::default()), true);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view({ let slot = slot.clone(); move |window, cx| {
            let v = cx.new(|cx| Ugot::new(services, window, cx));
            *slot.borrow_mut() = Some(v.clone());
            gpui_kit::component::Root::new(v, window, cx)
        }});
        let v = slot.borrow_mut().take().unwrap();
        (v, cx)
    }
    fn named(this: &Ugot, name: &str) -> UserFolder { this.folders.list.iter().find(|f| f.name == name).unwrap().clone() }

    #[gpui_kit::test]
    fn filing_moves_labels_and_goes_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let lind = named(this, "Clients/Lind");
            this.go(Place::Mail(View::Inbox), Scope::Account(lind.account_id), window, cx);
            let two: Vec<i64> = this.rows.iter().take(2).map(|t| t.id).collect();
            this.file_into(lind.id, &two, window, cx);
            assert!(!this.rows.iter().any(|t| two.contains(&t.id)));
            this.go(Place::Folder(lind.id), Scope::Account(lind.account_id), window, cx);
            assert!(two.iter().all(|id| this.rows.iter().any(|t| t.id == *id)));
            this.undo_last(window, cx);
            assert!(!this.rows.iter().any(|t| two.contains(&t.id)));

            // With labels, moving from one to another takes the first one off, and one undo brings all of it back.
            let (family, travel) = (named(this, "Family"), named(this, "Travel"));
            this.go(Place::Folder(family.id), Scope::Account(family.account_id), window, cx);
            let t = this.rows[0].clone();
            this.file_into(travel.id, &[t.id], window, cx);
            let now = this.store.thread(t.id).unwrap().unwrap().summary.folders;
            assert!(now.contains(&travel.id) && !now.contains(&family.id));
            this.undo_last(window, cx);
            let (mut was, mut now) = (t.folders, this.store.thread(t.id).unwrap().unwrap().summary.folders);
            was.sort(); now.sort();
            assert_eq!(was, now);
            // Another account's folder is not a place for it.
            this.file_into(lind.id, &[t.id], window, cx);
            assert!(!this.store.thread(t.id).unwrap().unwrap().summary.folders.contains(&lind.id));
        });
    }

    #[gpui_kit::test]
    fn a_folder_that_is_gone_shows_the_inbox(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let a = named(this, "Suppliers").account_id;
            let id = this.store.create_folder(a, "Empty one").unwrap();
            this.reload(cx);
            this.go(Place::Folder(id), Scope::Account(a), window, cx);
            assert!(this.place == Place::Folder(id) && this.rows.is_empty());
            this.store.delete_folder(id).unwrap();
            this.reload(cx);
            assert!(this.place == Place::Mail(View::Inbox) && !this.rows.is_empty());
            assert!(this.store.delete_folder(named(this, "Suppliers").id).is_err(), "there is mail in it");
        });
    }
}
