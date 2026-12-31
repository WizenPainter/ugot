//! What the window shows of the database, and how it stays true without holding up a key.
//!
//! What the user does is looked up at once, but only for the conversations it was about. Everything
//! else is read again in the background, and dropped if the user has done something in the meantime.

use crate::app::{Ugot, Place, Scope};
use crate::views::search::Spot;
use ugot_core::search::{Counts, Look};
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
    /// The list a search was started from, so that leaving it does not have to wait for a long one to be put together again.
    before: Option<Before>,
}
struct Before { place: Place, scope: Scope, category: Option<Category>, ids: Vec<i64>, next: Option<ugot_core::Cursor>, /// Of more lines than these.
    cut: bool }

/// Everything beside the list.
struct Around { accounts: Vec<Account>, groups: Vec<Group>, unread: Vec<UnreadCount>, drafts: Vec<Draft>, outbox: Vec<OutboxItem>, waiting: Vec<Reminder>, folders: Vec<UserFolder>, folder_unread: HashMap<i64, usize> }
impl Around {
    fn read(s: &Store) -> Result<Self> { Ok(Self { accounts: s.accounts()?, groups: s.groups()?, unread: s.unread_counts()?, drafts: s.drafts()?, outbox: s.outbox()?, waiting: s.reminders()?, folders: s.user_folders()?, folder_unread: s.folder_unread()? }) }
}

/// What the list is to show.
#[derive(Clone, PartialEq)]
struct Asked { look: Option<Look>, list: Option<ThreadQuery>, pinned: Option<i64>, marked: Vec<i64> }
struct Found { rows: Vec<ThreadSummary>, next: Option<Cursor>, /// What was selected and is still there.
    marked: HashSet<i64>, unpin: bool, rest: Option<Category>, /// Of a search: where each was found.
    spots: HashMap<i64, Spot>, counts: Counts }
impl Asked {
    fn read(&self, s: &Store) -> Result<Found> {
        let (mut spots, mut counts) = (HashMap::new(), Counts::default());
        let (mut rows, next) = match (&self.look, &self.list) {
            (Some(look), _) => {
                let f = s.find(look)?;
                counts = f.counts;
                (f.mail.into_iter().chain(f.trash).chain(f.spam).map(|h| { let (t, spot) = Spot::of(h); spots.insert(t.id, spot); t }).collect(), None)
            }
            (_, Some(q)) => { let p = s.threads(q)?; (p.threads, p.next) }
            _ => (vec![], None),
        };
        let mut unpin = false;
        if let Some(id) = self.pinned.filter(|id| !rows.iter().any(|t| t.id == *id)) {
            // It may be in Trash, which decides what can be done with it.
            let mut there = None;
            for v in [View::Archive, View::Trash, View::Spam] { if there.is_none() { there = s.summaries(&[id], v)?.pop().map(|t| (v, t)) } }
            match there {
                Some((v, t)) => { if self.look.is_some() { spots.insert(id, Spot::guest(v)); } rows.insert(0, t) }
                None => match s.thread(id)? { Some(t) => rows.insert(0, t.summary), None => unpin = true },
            }
        }
        let mut marked: HashSet<i64> = self.marked.iter().copied().filter(|id| rows.iter().any(|t| t.id == *id)).collect();
        // Selected beyond what is loaded: ask the whole list.
        if let (true, true, Some(q)) = (marked.len() < self.marked.len(), next.is_some(), &self.list) { let all: HashSet<i64> = s.thread_ids(q)?.into_iter().collect(); marked.extend(self.marked.iter().filter(|id| all.contains(id))) }
        let rest = match &self.list { Some(q) if rows.is_empty() && self.look.is_none() && q.view == View::Inbox => s.threads(&ThreadQuery { category: None, limit: 1, ..q.clone() })?.threads.pop().map(|t| t.category), _ => None };
        Ok(Found { rows, next, marked, unpin, rest, spots, counts })
    }
}

impl Ugot {
    /// Something the last key asked for is not on the screen yet.
    #[cfg(feature = "bench")]
    pub fn busy(&self) -> bool { self.fresh.late }

    fn asked(&mut self, limit: usize) -> Asked {
        // What is read now was not when it was listed. It must not disappear under the user.
        if let (false, Some(k)) = (self.fresh.late, &mut self.only_unread) { k.extend(self.rows.iter().map(|t| t.id)) }
        let look = (!self.query.is_empty()).then(|| {
            if !self.fresh.late && self.hunt.wants_unread() { self.hunt.kept.extend(self.rows.iter().map(|t| t.id)) }
            self.question()
        });
        let list = if look.is_some() { None } else { self.thread_query(limit) };
        let mut marked: Vec<i64> = self.marked.iter().collect();
        marked.sort_unstable();
        Asked { look, list, pinned: self.pinned, marked }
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
        self.load_unfiled();
        self.settle_ways();
        self.load_status();
        let there = match self.scope { Scope::All => true, Scope::Group(id) => self.groups.iter().any(|g| g.id == id), Scope::Account(id) => self.accounts.iter().any(|a| a.id == id) };
        if !there { self.scope = Scope::All }
        let r = self.folders.set(a.folders, a.folder_unread, &self.store);
        self.check(r, cx);
        if matches!(self.place, Place::Folder(_)) && self.folder().is_none() { self.place = Place::Mail(View::Inbox) }
        // Its tab was switched off, or belongs to another account.
        if self.category.is_some_and(|c| !self.tabs().contains(&c)) { self.category = Some(Category::Primary) }
        if self.place == Place::Outbox && self.waiting_out() == 0 || self.place == Place::Reminders && self.waiting.is_empty() { self.place = Place::Mail(View::Inbox) }
        cx.notify();
    }
    fn set_list(&mut self, f: Found) {
        self.fresh.epoch += 1;
        let here = self.rows.get(self.at).map(|t| t.id);
        (self.rows, self.next, self.fresh.rest, self.hunt.spots, self.hunt.counts) = (f.rows, f.next, f.rest, f.spots, f.counts);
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
        if !self.query.is_empty() { return self.patch_found(ids, cx) }
        let asked = self.asked(self.rows.len().max(100));
        let r = match asked.list { Some(q) => self.store.lane(Lane::Warm).threads(&ThreadQuery { among: Some(ids.to_vec()), after: None, limit: i64::MAX as usize, ..q }).map(|p| p.threads), None => return self.reload_list(cx) };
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

    /// The same in a search, where what is done may bring a conversation from one part of the list to another.
    fn patch_found(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        let store = self.store.lane(Lane::Warm);
        let r = [View::Archive, View::Trash, View::Spam].into_iter().map(|v| Ok((v, store.summaries(ids, v)?.into_iter().map(|t| (t.id, t)).collect()))).collect::<Result<Vec<(View, HashMap<i64, ThreadSummary>)>>>();
        let Some(mut now) = self.check(r, cx) else { return };
        self.fresh.epoch += 1;
        let here = self.rows.get(self.at).map(|t| t.id);
        let fits = self.question();
        for id in ids {
            let Some(i) = self.rows.iter().position(|t| t.id == *id) else { continue };
            let was = self.lies(*id);
            // Where it was, if there is still something of it.
            now.sort_by_key(|x| x.0 != was);
            match now.iter_mut().find_map(|(v, all)| all.remove(id).map(|t| (*v, t))) {
                Some((v, t)) if v == was => self.rows[i] = t,
                to => {
                    self.rows.remove(i);
                    self.hunt.count(was, -1);
                    let Some((v, t)) = to else { self.hunt.spots.remove(id); if self.pinned == Some(*id) { self.pinned = None } continue };
                    if !crate::views::search::reaches(&fits.query, v) { self.hunt.spots.remove(id); continue }
                    self.hunt.count(v, 1);
                    if v == View::Spam && !self.rows.iter().any(|t| self.lies(t.id) == v) { self.hunt.spots.remove(id); continue }
                    self.hunt.spots.insert(*id, Spot::now_in(v));
                    let rank = |v| [View::Archive, View::Trash, View::Spam].iter().position(|x| *x == v);
                    let to = self.rows.iter().position(|x| (rank(self.lies(x.id)), -x.date) > (rank(v), -t.date)).unwrap_or(self.rows.len());
                    self.rows.insert(to, t);
                }
            }
        }
        self.stay(here);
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
        if self.query.is_empty() { self.keep_list() }
        self.query = query;
        self.hunt.asked = ugot_core::search::Query::read(&self.query);
        self.hunt.again();
        self.store.stop_search();
        self.marked.clear();
        self.pinned = None;
        if let Some(k) = &mut self.only_unread { k.clear() }
        (self.fresh.late, self.fresh.epoch) = (true, self.fresh.epoch + 1);
        if self.query.is_empty() { if !self.back_to_list(window, cx) { self.settle(window, cx) } return }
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
                this.to_top();
                this.show(false, window, cx);
                crate::timings::later("What the search found", since, window);
                if this.fresh.again { this.refresh(window, cx) }
            });
        }).detach();
        cx.notify();
    }
    /// Before the first letter of a search.
    pub(crate) fn keep_list(&mut self) {
        let whole = !self.fresh.late && self.pinned.is_none() && self.only_unread.is_none() && !self.rows.is_empty();
        self.fresh.before = whole.then(|| Before { place: self.place, scope: self.scope.clone(), category: self.category, ids: self.rows.iter().take(100).map(|t| t.id).collect(), next: self.next, cut: self.rows.len() > 100 });
    }
    /// The list from before the search, as those lines are now. What came meanwhile follows from the background. False if it has to be asked for as usual.
    pub(crate) fn back_to_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(b) = self.fresh.before.take() else { return false };
        if (b.place, &b.scope, b.category) != (self.place, &self.scope, self.category) || self.only_unread.is_some() { return false }
        let Some(q) = self.thread_query(b.ids.len()) else { return false };
        let n = b.ids.len();
        let Ok(p) = self.store.lane(Lane::Warm).threads(&ThreadQuery { among: Some(b.ids), ..q }) else { return false };
        let all = p.threads.len() == n;
        if !all && (b.cut || b.next.is_some() && p.threads.len() < SCREENFUL) || p.threads.is_empty() { return false }
        self.start_over();
        self.marked.clear();
        (self.fresh.late, self.fresh.epoch, self.fresh.rest) = (false, self.fresh.epoch + 1, None);
        (self.rows, self.next) = (p.threads, if b.cut { p.next } else { b.next });
        self.to_top();
        self.wait_for(cx);
        self.show(false, window, cx);
        self.refresh(window, cx);
        true
    }
    /// Before anything is done to the list: it has to be the one that was asked for.
    pub(crate) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fresh.late { return }
        self.reload_list(cx);
        self.to_top();
        self.show(false, window, cx);
        if self.fresh.again { self.refresh(window, cx) }
    }

    pub(crate) fn thread_query(&self, limit: usize) -> Option<ThreadQuery> {
        let view = match self.place { Place::Mail(v) => v, Place::Folder(_) => View::Archive, _ => return None };
        Some(ThreadQuery { category: self.category.filter(|_| view == View::Inbox), accounts: self.ids(&self.scope), unread: self.kept(), limit, folder: self.folder().map(|f| f.id), ..ThreadQuery::new(view) })
    }
    pub(crate) fn kept(&self) -> Option<Vec<i64>> { self.only_unread.as_ref().or(self.hunt.wants_unread().then_some(&self.hunt.kept).filter(|_| !self.query.is_empty())).map(|k| { let mut v: Vec<i64> = k.iter().copied().collect(); v.sort_unstable(); v }) }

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
