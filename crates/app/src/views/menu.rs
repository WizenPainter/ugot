//! The menus behind a right click. Each line does what its key or button does,
//! but to what was clicked: the whole selection when the row is part of it,
//! otherwise only that row, which is not opened or marked as read by it.

use crate::app::{Ugot, Place, Scope, Undoable};
use crate::commands::{Cmd, Do};
use crate::format;
use crate::scripts::{self, Script};
use crate::views::connect::Purpose;
use crate::views::settings::Tab;
use ugot_core::actions::Action as Act;
use ugot_core::*;
use ugot_core::View;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;

pub(super) type Me = WeakEntity<Ugot>;

/// `key` is the command whose shortcut is shown beside it.
pub(super) fn item(me: &Me, label: impl Into<SharedString>, key: Option<Cmd>, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static) -> PopupMenuItem {
    let me = me.clone();
    let i = PopupMenuItem::new(label).on_click(move |_, window, cx| { let _ = me.update(cx, |this, cx| run(this, window, cx)); });
    match key { Some(k) => i.action(Box::new(Do(k))), None => i }
}

fn copy(me: &Me, label: &'static str, text: String, done: &'static str) -> PopupMenuItem {
    item(me, label, None, move |this, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(text.clone())); this.say(done, None, false, cx) })
}

/// A conversation in the list.
pub(super) fn conversation(id: i64, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, window, cx| {
        let Some(this) = me.upgrade() else { return menu };
        let this = this.read(cx);
        let ids = this.clicked(id);
        let Some(t) = this.rows.iter().find(|t| t.id == id).cloned() else { return menu };
        let picked: Vec<_> = this.rows.iter().filter(|t| ids.contains(&t.id)).collect();
        let (unread, starred, marked) = (picked.iter().any(|t| t.unread), picked.iter().all(|t| t.starred), this.marked.contains(id));
        let (place, found, scripts) = (this.place, !this.query.is_empty(), scripts::offered(&this.store, cx));
        let filing = super::folders::Filing::of(this, &ids);
        let act = |label: &'static str, key: Cmd, action: Act, done: &'static str| { let ids = ids.clone(); item(&me, label, Some(key), move |this, window, cx| this.act_on(&ids, action, done, window, cx)) };

        let (seen, muted) = (this.lies(id), picked.iter().all(|t| t.muted));
        let (trash, spam) = (seen == View::Trash, seen == View::Spam);
        let mut menu = if ids.len() > 1 { menu.label(crate::words::conversations(ids.len())) } else {
            let answer = |label: &'static str, cmd: Cmd| item(&me, label, Some(cmd), move |this, window, cx| if this.go_to(id, window, cx) { this.run(cmd, window, cx) });
            let menu = menu.item(answer(t!("Open"), Cmd::Open)).separator();
            if spam { menu } else { menu.item(answer(t!("Reply"), Cmd::Reply)).item(answer(t!("Reply all"), Cmd::ReplyAll)).item(answer(t!("Forward"), Cmd::Forward)).separator() }
        };
        if !trash && !spam && (found || place != Place::Mail(View::Archive)) { menu = menu.item(act(t!("Archive"), Cmd::Archive, Act::Archive, t!("Archived"))) }
        if trash || spam {
            let (again, ids) = (ids.clone(), ids.clone());
            menu = menu.item(if spam { act(t!("Not spam"), Cmd::Spam, Act::NotSpam, t!("Not spam, moved to inbox")) } else { act(t!("Move to inbox"), Cmd::MoveToInbox, Act::Restore, t!("Restored")) })
                .item(if spam { item(&me, t!("Delete"), Some(Cmd::Trash), move |this, window, cx| this.trash_spam(&again, window, cx)) } else { item(&me, t!("Delete forever…"), Some(Cmd::Trash), move |this, window, cx| this.erase(View::Trash, Some(ids.clone()), window, cx)) });
        } else { menu = menu.item(act(t!("Delete"), Cmd::Trash, Act::Trash, t!("Deleted"))) }
        if trash || spam {}
        else if place == Place::Mail(View::Snoozed) && !found { menu = menu.item(act(t!("Move to inbox"), Cmd::MoveToInbox, Act::Unsnooze, t!("Moved to inbox"))) }
        else if found || place != Place::Mail(View::Inbox) { menu = menu.item(act(t!("Move to inbox"), Cmd::MoveToInbox, Act::MoveToInbox, t!("Moved to inbox"))) }
        if !trash && !spam {
        menu = menu.submenu(t!("Snooze"), window, cx, { let (me, ids) = (me.clone(), ids.clone()); move |menu, _, _| {
            let now = now_ms();
            format::later_choices(now).into_iter().fold(menu, |menu, (label, until)| { let ids = ids.clone(); menu.item(item(&me, format!("{label}, {}", format::future_date(until, now)), None, move |this, window, cx|
                this.act_on(&ids, Act::Snooze(until), &t!("Snoozed until {}", format::future_date(until, now_ms())), window, cx))) })
        }});
        if let Some(f) = filing { menu = f.submenus(menu, &me, window, cx) }
        menu = menu.separator().item(act(t!("Report spam"), Cmd::Spam, Act::Spam, t!("Reported as spam")))
            .item(item(&me, if muted { t!("Unmute") } else { t!("Mute") }, Some(Cmd::Mute), { let ids = ids.clone(); move |this, window, cx| this.mute(&ids, window, cx) }));
        }
        menu = menu.separator();
        menu = menu.item(if unread { act(t!("Mark as read"), Cmd::ToggleRead, Act::MarkRead, t!("Marked as read")) } else { act(t!("Mark as unread"), Cmd::ToggleRead, Act::MarkUnread, t!("Marked as unread")) })
            .item(if starred { act(t!("Remove star"), Cmd::ToggleStar, Act::Unstar, t!("Star removed")) } else { act(t!("Star"), Cmd::ToggleStar, Act::Star, t!("Starred")) })
            .item(item(&me, if marked { t!("Deselect") } else { t!("Select") }, Some(Cmd::Mark), move |this, _, cx| { this.marked.toggle(id); cx.notify() }));
        if ids.len() == 1 {
            let email = t.from_email.clone();
            menu = menu.separator().submenu(t!("Always put this sender in"), window, cx, { let (me, email) = (me.clone(), email.clone()); move |menu, _, _| {
                Category::ALL.iter().map(|c| (c.title(), Some(*c))).chain([(t!("Automatic"), None)]).fold(menu, |menu, (label, c)| { let email = email.clone(); menu.item(item(&me, label, None, move |this, _, cx| {
                    match this.store.set_sender_category(&email, c) {
                        Ok(()) => this.say(match c { Some(c) => t!("{email} now goes to {}", c.title()), None => t!("{email} is sorted automatically") }, None, false, cx),
                        Err(e) => this.say(e.to_string(), None, true, cx),
                    }
                    this.reload(cx);
                })) })
            }}).item(item(&me, t!("Block sender…"), None, { let email = email.clone(); move |this, window, cx| { let s = super::daily::block(this, email.clone()); super::palette::show(this, s, window, cx) } })).item(copy(&me, t!("Copy sender address"), email, t!("Address copied"))).item(copy(&me, t!("Copy subject"), t.subject, t!("Subject copied")));
        }
        if !scripts.is_empty() {
            menu = menu.separator().submenu(t!("Scripts"), window, cx, { let (me, ids) = (me.clone(), ids.clone()); move |menu, _, _| {
                scripts.iter().fold(menu, |menu, s| { let (s, ids) = (s.clone(), ids.clone()); menu.item(item(&me, s.name.clone(), None, move |this, _, cx| this.run_script(s.clone(), &ids, cx))) })
            }});
        }
        menu
    }
}

/// Inbox, Sent and so on.
pub(super) fn place(p: Place, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, _, _| {
        // Its keys are "G then I"; the menu could only show the G.
        let menu = menu.item(item(&me, t!("Open"), None, move |this, window, cx| this.go(p, this.scope.clone(), window, cx)))
            .item(item(&me, t!("Sync now"), Some(Cmd::Refresh), |this, window, cx| this.run(Cmd::Refresh, window, cx)));
        let menu = match p { Place::Mail(v) => menu.separator().item(item(&me, t!("Mark all as read"), None, move |this, window, cx| this.read_all(v, &this.scope.clone(), window, cx))), _ => menu };
        match p { Place::Mail(v @ (View::Trash | View::Spam)) => menu.item(item(&me, if v == View::Spam { t!("Empty Spam…") } else { t!("Empty Trash…") }, None, move |this, window, cx| this.erase(v, None, window, cx)).danger()), _ => menu }
    }
}

/// Behind the "+" beside Accounts.
pub(super) fn add(me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, _, _| menu.item(item(&me, t!("New group"), None, |this, window, cx| this.new_group(None, None, window, cx)))
        .item(item(&me, t!("Add account…"), None, |this, window, cx| this.connect_account(Purpose::Add, window, cx)))
}

/// The groups `i` can go to, and the way out of the one it is in.
fn into_group(menu: PopupMenu, i: Item, me: &Me, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let Some(this) = me.upgrade() else { return menu };
    let this = this.read(cx);
    let (now, all) = (this.lines().iter().find(|l| l.0.item == i).and_then(|l| l.0.parent), &this.groups);
    let to: Vec<(i64, String)> = groups::tree(all, &[]).into_iter().filter_map(|l| if let Item::Group(id) = l.item { Some(id) } else { None })
        .filter(|id| Some(*id) != now && !matches!(i, Item::Group(g) if groups::is_inside(all, Some(*id), g))).map(|id| (id, groups::path(all, Some(id)))).collect();
    let outer = now.and_then(|id| this.group(id)).and_then(|g| g.parent);
    let menu = menu.submenu(t!("Move to group"), window, cx, { let me = me.clone(); move |menu, _, _| {
        let menu = to.iter().fold(menu, |menu, (id, name)| { let id = *id; menu.item(item(&me, name.clone(), None, move |this, _, cx| this.move_to(i, Spot::Into(Some(id)), cx))) });
        if to.is_empty() { menu } else { menu.separator() }.item(item(&me, t!("New group…"), None, move |this, window, cx| this.new_group(now, Some(i), window, cx)))
    }});
    match now { Some(g) => menu.item(item(me, t!("Take out of group"), None, move |this, _, cx| this.move_to(i, if outer.is_some() { Spot::After(Item::Group(g)) } else { Spot::Into(None) }, cx))), None => menu }
}

/// A line under Accounts: everything, a group or one account.
pub(super) fn scope(s: Scope, nth: u8, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, window, cx| {
        let account = me.upgrade().and_then(|t| if let Scope::Account(id) = s { t.read(cx).accounts.iter().find(|a| a.id == id).cloned() } else { None });
        let (go, read, sync) = (s.clone(), s.clone(), s.clone());
        let menu = menu.item(item(&me, t!("Open"), Some(Cmd::Scope(nth)), move |this, window, cx| this.go(this.place, go.clone(), window, cx)))
            // The key syncs everything, so only that line shows it.
            .item(item(&me, t!("Sync now"), (s == Scope::All).then_some(Cmd::Refresh), move |this, _, cx| this.sync_scope(&sync, cx)))
            .item(item(&me, t!("Mark inbox as read"), None, move |this, window, cx| this.read_all(View::Inbox, &read, window, cx)))
            .separator();
        let menu = match s {
            Scope::All => return menu.item(item(&me, t!("New group"), None, |this, window, cx| this.new_group(None, None, window, cx))),
            Scope::Group(id) => {
                let shut = me.upgrade().and_then(|t| t.read(cx).group(id).map(|g| g.collapsed)).unwrap_or(false);
                return into_group(menu.item(item(&me, t!("Rename"), None, move |this, window, cx| this.rename(Item::Group(id), None, window, cx)))
                    .item(item(&me, t!("New group inside"), None, move |this, window, cx| this.new_group(Some(id), None, window, cx)))
                    .item(item(&me, if shut { t!("Expand") } else { t!("Collapse") }, None, move |this, _, cx| this.collapse(id, !shut, cx))), Item::Group(id), &me, window, cx)
                    .separator().item(item(&me, t!("Dissolve group"), None, move |this, _, cx| this.dissolve(id, cx)))
            }
            Scope::Account(id) => into_group(menu.item(item(&me, t!("Rename"), None, move |this, window, cx| this.rename(Item::Account(id), None, window, cx))), Item::Account(id), &me, window, cx)
                .item(item(&me, t!("Name, group and signature…"), None, |this, window, cx| this.open_settings(Tab::Accounts, window, cx))),
        };
        let Some(a) = account else { return menu };
        let connect = |label: &'static str, p: Purpose| item(&me, label, None, move |this, window, cx| this.connect_account(p.clone(), window, cx));
        let menu = if a.auth == AuthKind::Password { menu.item(connect(t!("Servers…"), Purpose::Servers(a.clone()))) } else { menu };
        menu.item(connect(t!("Sign in again…"), Purpose::SignIn(a.clone()))).separator().item(copy(&me, t!("Copy address"), a.email, t!("Address copied")))
    }
}

pub(super) fn draft(d: Draft, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, _, _| {
        let (open, id) = (d.clone(), d.id);
        menu.item(item(&me, t!("Open"), None, move |this, window, cx| this.compose(open.clone(), window, cx))).separator()
            .item(item(&me, t!("Delete draft"), None, move |this, _, cx| { if let Err(e) = this.store.delete_draft(id) { this.say(e.to_string(), None, true, cx) } this.reload(cx) }).danger())
    }
}

pub(super) fn waiting(o: &OutboxItem, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let (me, id, sending, stuck, to) = (me.clone(), o.id, o.status == SendStatus::Sending, o.error.is_some(), o.draft.to.join(", "));
    move |menu, _, _| menu.when(stuck, |m| m.item(item(&me, t!("Retry now"), None, move |this, _, cx| this.send_again(id, cx)).disabled(sending)))
        .item(item(&me, t!("Edit"), None, move |this, window, cx| this.take_back(id, window, cx)).disabled(sending)).item(item(&me, t!("Cancel and keep as draft"), None, move |this, _, cx| this.cancel_waiting(id, cx)).disabled(sending))
        .separator().item(copy(&me, t!("Copy recipients"), to.clone(), t!("Recipients copied")))
}

impl Ugot {
    /// What a right click on this row is about.
    pub(super) fn clicked(&self, id: i64) -> Vec<i64> { if self.marked.contains(id) { let view = self.lies(id); self.picked().into_iter().filter(|x| self.lies(*x) == view).collect() } else { vec![id] } }

    /// Shows a conversation of the list, not yet as read.
    fn go_to(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.rows.iter().position(|t| t.id == id) else { return false };
        self.at = i;
        self.show(false, window, cx);
        true
    }

    pub(super) fn act_on(&mut self, ids: &[i64], action: Act, done: &str, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.order();
        match self.store.act(action, ids) {
            Ok(undo) => {
                let text = if ids.len() == self.targets().len() { self.done(done, ids.len()) } else if ids.len() == 1 { done.to_string() } else { format!("{done} · {}", crate::words::conversations(ids.len())) };
                let rest: HashSet<i64> = self.marked.iter().filter(|m| !ids.contains(m)).collect();
                self.marked.retain(&rest);
                self.say(text, Some(Undoable::Mail(undo, ids.to_vec())), false, cx);
            }
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
        self.patch(ids, cx);
        self.move_on(was);
        self.show(false, window, cx);
    }

    /// Everything unread there, also what the list has not loaded.
    pub(super) fn read_all(&mut self, view: View, scope: &Scope, window: &mut Window, cx: &mut Context<Self>) {
        let (mut ids, mut after) = (vec![], None);
        loop {
            match self.store.threads(&ThreadQuery { accounts: self.ids(scope), after, limit: 1000, ..ThreadQuery::new(view) }) {
                Ok(p) => { ids.extend(p.threads.iter().filter(|t| t.unread).map(|t| t.id)); after = p.next; if after.is_none() { break } }
                Err(e) => return self.say(e.to_string(), None, true, cx),
            }
        }
        if ids.is_empty() { return self.say(t!("Everything here is read already"), None, false, cx) }
        self.act_on(&ids, Act::MarkRead, t!("Marked as read"), window, cx)
    }

    pub(super) fn take_back(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.cancel_send(id) {
            Ok(Some(d)) => { self.compose_kept(d, window, cx); self.reload(cx) }
            Ok(None) => self.say(t!("Too late: it has already been sent"), None, true, cx),
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
    }

    pub(super) fn run_script(&mut self, script: Script, ids: &[i64], cx: &mut Context<Self>) {
        // The switch may have been turned off since the menu opened.
        if !scripts::enabled(&self.store) { return }
        let threads: Vec<_> = ids.iter().filter_map(|id| self.store.thread(*id).ok().flatten()).collect();
        if threads.is_empty() { return self.say(t!("Choose a conversation first"), None, true, cx) }
        let input = scripts::input(&threads, &self.accounts);
        self.say(t!("Running {}", script.name), None, false, cx);
        let work = cx.background_executor().spawn(async move { scripts::run(&script, &input) });
        cx.spawn(async move |this, cx| {
            let r = work.await;
            let _ = this.update(cx, |this, cx| match r { Ok(line) => this.say(line, None, false, cx), Err(e) => this.say(e, None, true, cx) });
        }).detach();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use core::prelude::v1::test;
    use crate::services::Services;
    use std::sync::Arc;

    pub fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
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

    #[gpui_kit::test]
    fn acts_on_what_was_clicked(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.set_category(Category::Primary, window, cx);
            let (open, other) = (this.rows[0].id, this.rows[1].id);
            assert!(this.rows[1].unread);
            // An unselected row: only that one, and the open conversation stays.
            assert_eq!(this.clicked(other), [other]);
            this.act_on(&[other], Act::Star, "Starred", window, cx);
            assert_eq!(this.open.as_ref().unwrap().summary.id, open);
            assert!(this.rows.iter().any(|t| t.id == other && t.starred && t.unread));
            // A selection elsewhere is neither used nor lost.
            let mut far: Vec<_> = this.rows[3..6].iter().map(|t| t.id).collect();
            far.sort();
            this.marked.set(far.iter().copied());
            assert_eq!(this.clicked(other), [other]);
            let mut all = this.clicked(far[1]);
            all.sort();
            assert_eq!(all, far);
            this.act_on(&[other], Act::Archive, "Archived", window, cx);
            assert_eq!(this.marked.len(), 3);
            assert!(!this.rows.iter().any(|t| t.id == other));
            this.undo_last(window, cx);
            assert!(this.rows.iter().any(|t| t.id == other));
            // Going there does not read it, so a menu that is closed again changes nothing.
            assert!(this.go_to(other, window, cx) && this.open.as_ref().unwrap().summary.unread);
        });
    }
    #[gpui_kit::test]
    fn groups_hold_what_is_below_them_and_moves_come_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let names = |this: &Ugot| this.scopes().into_iter().map(|s| s.1).collect::<Vec<_>>();
            let start = ["All accounts", "Work", "Work/Clients", "Hotmail", "Studio", "Personal", "Gmail"];
            assert_eq!(names(this), start);
            let id = |this: &Ugot, n: &str| this.groups.iter().find(|g| g.name == n).unwrap().id;
            let (work, home) = (id(this, "Work"), id(this, "Personal"));
            let gmail = this.accounts.iter().find(|a| a.label == "Gmail").unwrap().id;
            this.go(Place::Mail(View::Inbox), Scope::Group(home), window, cx);
            this.move_to(Item::Account(gmail), Spot::Before(Item::Group(id(this, "Clients"))), cx);
            assert_eq!(this.unread_in(&Scope::Group(work), None), this.unread_in(&Scope::All, None));
            // The group being looked at is empty now, and stays open.
            assert!(this.scope == Scope::Group(home) && this.rows.is_empty());
            // What is hidden keeps a place at the end, where the palette finds it.
            this.collapse(work, true, cx);
            assert_eq!(names(this), ["All accounts", "Work", "Personal", "Gmail", "Work/Clients", "Hotmail", "Studio"]);
            this.collapse(work, false, cx);
            this.dissolve(work, cx);
            assert_eq!(names(this), ["All accounts", "Gmail", "Clients", "Hotmail", "Studio", "Personal"]);
            this.undo_last(window, cx);
            this.undo_last(window, cx);
            assert_eq!(names(this), start);
            this.move_to(Item::Group(work), Spot::Into(Some(id(this, "Clients"))), cx);
            assert!(this.toast.as_ref().unwrap().bad && names(this) == start);
            // Changing one's mind while naming a new group leaves none.
            this.new_group(Some(work), None, window, cx);
            assert_eq!(this.groups.len(), 4);
            this.finish_naming(false, cx);
            assert_eq!(names(this), start);
        });
    }
    #[gpui_kit::test]
    fn all_read_and_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let (work, all, inside) = v.update_in(cx, |this, window, cx| {
            let work = Scope::Group(this.groups.iter().find(|g| g.name == "Work").unwrap().id);
            let (all, inside) = (this.unread_in(&Scope::All, None), this.unread_in(&work, None));
            assert!(inside > 0 && inside < all);
            this.read_all(View::Inbox, &work, window, cx);
            (work, all, inside)
        });
        // The numbers follow a moment after the mail.
        let wait = |cx: &mut VisualTestContext| { cx.executor().advance_clock(std::time::Duration::from_millis(100)); cx.run_until_parked() };
        wait(cx);
        v.update_in(cx, |this, window, cx| {
            assert_eq!((this.unread_in(&work, None), this.unread_in(&Scope::All, None)), (0, all - inside));
            this.undo_last(window, cx);
        });
        wait(cx);
        v.update_in(cx, |this, _, _| assert_eq!(this.unread_in(&Scope::All, None), all));
    }
}
