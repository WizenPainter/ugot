//! What the window shows of the database, and how it stays true without holding up a key.
//!
//! What the user does is looked up at once, but only for the conversations it was about. Everything
//! else is read again in the background, and dropped if the user has done something in the meantime.

use crate::app::{Ugot, Place, Scope};
use ugot_core::*;
use ugot_core::{store::Lane, Result, View};
use gpui_kit::*;
use std::collections::{HashMap, HashSet};

/// Looking up more conversations than this one by one takes longer than listing them again.
const FEW: usize = 40;
/// With fewer lines the list would end in sight although there are more.
const SCREENFUL: usize = 30;

#[derive(Default)]
pub struct Fresh {
    /// Goes up with everything that makes an answer under way an old one.
    pub epoch: u64,
    /// The list is still the one from before the last letter in the search field.
    pub late: bool,
    busy: bool, again: bool,
    /// With nothing left in this tab of the inbox: another one that has something.
    pub rest: Option<Category>,
}

/// Everything beside the list.
struct Around { accounts: Vec<Account>, groups: Vec<Group>, unread: Vec<UnreadCount>, drafts: Vec<Draft>, outbox: Vec<OutboxItem>, waiting: Vec<Reminder>, folders: Vec<UserFolder>, folder_unread: HashMap<i64, usize> }
impl Around {
    fn read(s: &Store) -> Result<Self> { Ok(Self { accounts: s.accounts()?, groups: s.groups()?, unread: s.unread_counts()?, drafts: s.drafts()?, outbox: s.outbox()?, waiting: s.reminders()?, folders: s.user_folders()?, folder_unread: s.folder_unread()? }) }
}

/// What the list is to show.
#[derive(Clone, PartialEq)]
struct Asked { query: String, list: Option<ThreadQuery>, pinned: Option<i64>, marked: Vec<i64> }
struct Found { rows: Vec<ThreadSummary>, next: Option<Cursor>, /// What was selected and is still there.
    marked: HashSet<i64>, unpin: bool, rest: Option<Category> }
impl Asked {
    fn read(&self, s: &Store) -> Result<Found> {
        let (mut rows, next) = match &self.list {
            _ if !self.query.is_empty() => {
                let q = self.list.as_ref();
                (s.search_in(&self.query, q.and_then(|q| q.accounts.as_deref()), q.and_then(|q| q.folder), q.and_then(|q| q.unread.as_deref()), 200)?, None)
            }
            Some(q) => { let p = s.threads(q)?; (p.threads, p.next) }
            None => (vec![], None),
        };
        let mut unpin = false;
        if let Some(id) = self.pinned.filter(|id| !rows.iter().any(|t| t.id == *id)) { match s.thread(id)? { Some(t) => rows.insert(0, t.summary), None => unpin = true } }
        let mut marked: HashSet<i64> = self.marked.iter().copied().filter(|id| rows.iter().any(|t| t.id == *id)).collect();
        // Selected beyond what is loaded: ask the whole list.
        if let (true, true, Some(q)) = (marked.len() < self.marked.len(), next.is_some(), &self.list) { let all: HashSet<i64> = s.thread_ids(q)?.into_iter().collect(); marked.extend(self.marked.iter().filter(|id| all.contains(id))) }
        let rest = match &self.list { Some(q) if rows.is_empty() && self.query.is_empty() && q.view == View::Inbox => s.threads(&ThreadQuery { category: None, limit: 1, ..q.clone() })?.threads.pop().map(|t| t.category), _ => None };
        Ok(Found { rows, next, marked, unpin, rest })
    }
}

impl Ugot {
    /// Something the last key asked for is not on the screen yet.
    #[cfg(feature = "bench")]
    pub fn busy(&self) -> bool { self.fresh.late }

    fn asked(&mut self, limit: usize) -> Asked {
        // What is read now was not when it was listed. It must not disappear under the user.
        if let (false, Some(k)) = (self.fresh.late, &mut self.only_unread) { k.extend(self.rows.iter().map(|t| t.id)) }
        let mut list = self.thread_query(limit);
        // A search goes everywhere, also from Drafts.
        if list.is_none() && !self.query.is_empty() { list = Some(ThreadQuery { accounts: self.ids(&self.scope), unread: self.kept(), ..ThreadQuery::new(View::Archive) }) }
        let mut marked: Vec<i64> = self.marked.iter().collect();
        marked.sort_unstable();
        Asked { query: self.query.clone(), list, pinned: self.pinned, marked }
    }

    /// Run the current query again, keeping the place in the list, and everything around it.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let r = Around::read(&self.store);
        if let Some(a) = self.check(r, cx) { self.set_around(a, cx) }
        self.reload_list(cx);
    }
    /// The list alone, for what changes nothing around it, or where that may come a moment later.
    pub fn reload_list(&mut self, cx: &mut Context<Self>) {
        if self.fresh.late { (self.rows, self.next, self.at, self.daily.resting) = (vec![], None, 0, false) }
        let asked = self.asked(self.rows.len().max(100));
        self.fresh.late = false;
        let r = asked.read(&self.store.lane(Lane::Warm));
        match self.check(r, cx) { Some(f) => self.set_list(f), None => self.fresh.epoch += 1 }
        self.wait_for(cx);
        cx.notify();
    }
    /// The marks in the list and over the mail come from here, so they change with it. There are never many.
    fn wait_for(&mut self, cx: &mut Context<Self>) { let r = self.store.lane(Lane::Warm).reminders(); if let Some(w) = self.check(r, cx) { self.waiting = w } }

    fn set_around(&mut self, a: Around, cx: &mut Context<Self>) {
        (self.accounts, self.groups, self.unread, self.drafts, self.outbox, self.waiting) = (a.accounts, a.groups, a.unread, a.drafts, a.outbox, a.waiting);
        self.settle_ways();
        self.load_status();
        let there = match self.scope { Scope::All => true, Scope::Group(id) => self.groups.iter().any(|g| g.id == id), Scope::Account(id) => self.accounts.iter().any(|a| a.id == id) };
        if !there { self.scope = Scope::All }
        let r = self.folders.set(a.folders, a.folder_unread, &self.store);
        self.check(r, cx);
        if matches!(self.place, Place::Folder(_)) && self.folder().is_none() { self.place = Place::Mail(View::Inbox) }
        // Its tab was switched off, or belongs to another account.
        if self.category.is_some_and(|c| !self.tabs().contains(&c)) { self.category = Some(Category::Primary) }
        if self.place == Place::Outbox && self.outbox.is_empty() || self.place == Place::Reminders && self.waiting.is_empty() { self.place = Place::Mail(View::Inbox) }
        cx.notify();
    }
    fn set_list(&mut self, f: Found) {
        self.fresh.epoch += 1;
        let here = self.rows.get(self.at).map(|t| t.id);
        (self.rows, self.next, self.fresh.rest) = (f.rows, f.next, f.rest);
        if f.unpin { self.pinned = None }
        self.stay(here);
        if self.marked.is_empty() { return }
        let mut there = f.marked;
        there.extend(self.rows.iter().map(|t| t.id));
        self.marked.retain(&there)
    }
    fn stay(&mut self, here: Option<i64>) {
        if let Some(i) = here.and_then(|id| self.rows.iter().position(|t| t.id == id)) { self.at = i }
        self.at = self.at.min(self.rows.len().saturating_sub(1));
    }

    /// The user did something to these: only their lines change now. The rest follows with the event.
    pub(crate) fn patch(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        if self.fresh.late || ids.len() > FEW { return self.reload_list(cx) }
        let asked = self.asked(self.rows.len().max(100));
        let r = match asked.list { _ if !self.query.is_empty() => self.store.lane(Lane::Warm).summaries(ids, self.seen_as()), Some(q) => self.store.lane(Lane::Warm).threads(&ThreadQuery { among: Some(ids.to_vec()), after: None, limit: i64::MAX as usize, ..q }).map(|p| p.threads), None => return self.reload_list(cx) };
        let Some(now) = self.check(r, cx) else { return };
        let mut now: HashMap<i64, ThreadSummary> = now.into_iter().map(|t| (t.id, t)).collect();
        if let Some(id) = self.pinned.filter(|id| ids.contains(id) && !now.contains_key(id)) {
            let r = self.store.thread(id);
            match self.check(r, cx).flatten() { Some(t) => { now.insert(id, t.summary); } None => self.pinned = None }
        }
        self.fresh.epoch += 1;
        let here = self.rows.get(self.at).map(|t| t.id);
        self.rows.retain_mut(|t| !ids.contains(&t.id) || now.remove(&t.id).map(|n| *t = n).is_some());
        self.stay(here);
        if self.rows.len() < SCREENFUL && self.next.is_some() { return self.reload_list(cx) }
        self.wait_for(cx);
        cx.notify();
    }

    /// Everything again, in the background. One at a time, and once more if something happened since.
    pub(crate) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fresh.busy { self.fresh.again = true; return }
        (self.fresh.busy, self.fresh.again) = (true, false);
        let (store, epoch, asked) = (self.store.lane(Lane::Back), self.fresh.epoch, (!self.fresh.late).then(|| self.asked(self.rows.len().max(100))));
        let work = cx.background_spawn(async move { let all = (Around::read(&store), asked.map(|a| (a.read(&store), a))); store.tidy(); all });
        cx.spawn_in(window, async move |this, cx| {
            let (around, list) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.fresh.busy = false;
                if let Some(a) = this.check(around, cx) { this.set_around(a, cx) }
                match list {
                    Some((found, asked)) if !this.fresh.late && this.fresh.epoch == epoch => {
                        // With other accounts or folders the question itself may be another one.
                        if this.asked(this.rows.len().max(100)) == asked { if let Some(f) = this.check(found, cx) { this.set_list(f) } } else { this.reload_list(cx) }
                        this.show(false, window, cx);
                    }
                    _ => this.fresh.again = true,
                }
                // While a search is under way it is asked again when that is there.
                if this.fresh.again && !this.fresh.late { this.refresh(window, cx) }
            });
        }).detach();
    }

    /// Another letter in the search field. The list stays as it is until the answer is there.
    pub(crate) fn typed(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let since = std::time::Instant::now();
        self.query = query;
        self.store.stop_search();
        self.marked.clear();
        self.pinned = None;
        if let Some(k) = &mut self.only_unread { k.clear() }
        (self.fresh.late, self.fresh.epoch) = (true, self.fresh.epoch + 1);
        if self.query.is_empty() { return self.settle(window, cx) }
        let (store, epoch, asked) = (self.store.lane(Lane::Search), self.fresh.epoch, self.asked(100));
        let work = cx.background_spawn(async move { asked.read(&store) });
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.fresh.late || this.fresh.epoch != epoch { return }
                let Ok(f) = found else { return this.settle(window, cx) };
                this.fresh.late = false;
                this.marked.clear();
                (this.rows, this.at, this.daily.resting) = (vec![], 0, false);
                this.set_list(f);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                this.show(false, window, cx);
                crate::timings::later("What the search found", since, window);
                if this.fresh.again { this.refresh(window, cx) }
            });
        }).detach();
        cx.notify();
    }
    /// Before anything is done to the list: it has to be the one that was asked for.
    pub(crate) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fresh.late { return }
        self.reload_list(cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.show(false, window, cx);
        if self.fresh.again { self.refresh(window, cx) }
    }

    pub(crate) fn thread_query(&self, limit: usize) -> Option<ThreadQuery> {
        let view = match self.place { Place::Mail(v) => v, Place::Folder(_) => View::Archive, _ => return None };
        Some(ThreadQuery { category: self.category.filter(|_| view == View::Inbox), accounts: self.ids(&self.scope), unread: self.kept(), limit, folder: self.folder().map(|f| f.id), ..ThreadQuery::new(view) })
    }
    fn kept(&self) -> Option<Vec<i64>> { self.only_unread.as_ref().map(|k| { let mut v: Vec<i64> = k.iter().copied().collect(); v.sort_unstable(); v }) }

    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.fresh.late { return }
        let (Some(after), Some(q)) = (self.next.take(), self.thread_query(200)) else { return };
        let r = self.store.threads(&ThreadQuery { after: Some(after), ..q });
        if let Some(p) = self.check(r, cx) {
            self.fresh.epoch += 1;
            let pinned = self.pinned;
            self.rows.extend(p.threads.into_iter().filter(|t| Some(t.id) != pinned));
            self.next = p.next;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Cmd;
    use crate::views::menu::tests::open;
    use core::prelude::v1::test;

    fn ids(v: &Ugot) -> Vec<i64> { v.rows.iter().map(|t| t.id).collect() }
    fn wait(cx: &mut VisualTestContext) { cx.executor().advance_clock(std::time::Duration::from_millis(100)); cx.run_until_parked() }
    /// What is shown is what a full reload shows.
    fn true_to_the_store(v: &mut Ugot, cx: &mut Context<Ugot>) {
        let (rows, unread, at) = (v.rows.clone(), v.unread.clone(), v.at);
        v.reload(cx);
        assert_eq!((rows, unread, at), (v.rows.clone(), v.unread.clone(), v.at));
    }

    #[gpui_kit::test]
    fn an_action_changes_its_own_lines_at_once(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        for cmd in [Cmd::Next, Cmd::ToggleStar, Cmd::ToggleRead, Cmd::Archive, Cmd::Next, Cmd::Trash, Cmd::Undo, Cmd::Mute, Cmd::Undo, Cmd::Spam, Cmd::Undo, Cmd::Archive, Cmd::Archive, Cmd::Undo] {
            v.update_in(cx, |v, window, cx| {
                v.run(cmd, window, cx);
                let (shown, at) = (v.rows.clone(), v.at);
                v.reload_list(cx);
                // It may have grown at the end, where what left has made room.
                assert!(shown == v.rows[..shown.len()] && at == v.at && shown.len() + 3 > v.rows.len(), "{cmd:?}");
            });
        }
        wait(cx);
        v.update_in(cx, |v, _, cx| true_to_the_store(v, cx));
    }

    #[gpui_kit::test]
    fn an_answer_from_before_an_action_is_dropped(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let gone = v.update_in(cx, |v, window, cx| {
            // Asked before, answered after.
            v.refresh(window, cx);
            let first = v.rows[0].id;
            v.run(Cmd::Archive, window, cx);
            assert!(!ids(v).contains(&first) && v.fresh.busy);
            first
        });
        cx.run_until_parked();
        v.update_in(cx, |v, _, cx| { assert!(!ids(v).contains(&gone)); true_to_the_store(v, cx) });
    }

    #[gpui_kit::test]
    fn no_command_means_the_list_of_an_earlier_search(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let words = v.update_in(cx, |v, _, _| v.rows.iter().map(|t| t.from_email.clone()).find(|e| v.store.search(e, None, 1).unwrap()[0].id != v.rows[0].id).unwrap());
        v.update_in(cx, |v, window, cx| {
            let before = ids(v);
            let found: Vec<i64> = v.store.search(&words, None, 200).unwrap().iter().map(|t| t.id).collect();
            assert!(before[0] != found[0]);
            v.typed("x".into(), window, cx);
            v.typed(words.clone(), window, cx);
            // Still the old lines, but nothing is done to them.
            assert_eq!((ids(v), v.fresh.late), (before.clone(), true));
            v.run(Cmd::ToggleStar, window, cx);
            assert_eq!((ids(v), v.at, v.open.as_ref().unwrap().summary.id), (found.clone(), 0, found[0]));
            assert!(v.rows[0].starred);
            // Clicked while the next search is under way: that conversation or none.
            v.typed("zzzz".into(), window, cx);
            v.select(0, window, cx);
            assert!(v.rows.is_empty() && v.open.is_none());
        });
        wait(cx);
        v.update_in(cx, |v, window, cx| {
            assert!(v.rows.is_empty());
            v.typed(String::new(), window, cx);
            assert!(!v.fresh.late && !v.rows.is_empty());
            true_to_the_store(v, cx);
        });
    }

    #[gpui_kit::test]
    fn only_the_last_letter_counts(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let words = v.update_in(cx, |v, _, _| v.rows[2].from_email.clone());
        v.update_in(cx, |v, window, cx| { for q in ["zzz", "a", &words] { v.typed(q.into(), window, cx) } v.refresh(window, cx) });
        wait(cx);
        v.update_in(cx, |v, _, cx| {
            assert_eq!(ids(v), v.store.search(&words, None, 200).unwrap().iter().map(|t| t.id).collect::<Vec<_>>());
            assert_eq!((v.at, v.open.as_ref().map(|t| t.summary.id)), (0, Some(ids(v)[0])));
            assert!(!v.fresh.late && !v.fresh.busy && !v.fresh.again);
            true_to_the_store(v, cx);
        });
    }

    #[gpui_kit::test]
    fn a_selection_survives_what_happens_around_it(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let all = v.update_in(cx, |v, window, cx| { v.refresh(window, cx); v.mark_everything(cx); v.marked.iter().count() });
        wait(cx);
        v.update_in(cx, |v, window, cx| {
            assert_eq!(v.marked.len(), all);
            // Archived by another app: it is not selected any more.
            let one = v.rows[1].id;
            v.store.act(actions::Action::Archive, &[one]).unwrap();
            v.refresh(window, cx);
        });
        wait(cx);
        v.update_in(cx, |v, _, _| assert_eq!(v.marked.len(), all - 1));
    }
}
