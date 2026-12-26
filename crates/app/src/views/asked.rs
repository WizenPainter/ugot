//! Carries out what the assistant prepared. **Only from the button on its card**: a mail may have talked the
//! model into it, so the user has seen each step, with all the mail it touches, before anything here runs.

use super::ask::Step;
use crate::app::{Ugot, Undoable};
use crate::commands::Cmd;
use gpui_kit::*;
use std::collections::BTreeMap;
use ugot_ai::{folder_called, Change, Kind, Letter, Prepared};
use ugot_core::{actions::{self, Action as Act}, *};
use ugot_core::{Role, View};

/// Why it was not done, for the user.
type Done = std::result::Result<Option<Undoable>, String>;
fn why(e: ugot_core::Error) -> String { e.to_string() }

impl Ugot {
    /// What "this" means to the assistant: the selected conversations, or the open one.
    pub(super) fn tell_ask(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.ask.clone().filter(|_| self.asking) else { return };
        let here = self.targets();
        let subject = if let [id] = here[..] { self.rows.iter().find(|t| t.id == id).map(|t| t.subject.clone()) } else { None };
        a.update(cx, |a, _| a.look_at(here, subject));
    }

    pub(super) fn carry_out_step(&mut self, what: &Prepared, window: &mut Window, cx: &mut Context<Self>) -> Done {
        Ok(match what {
            Prepared::Mail { change, threads } => return self.change_mail(change, threads, window, cx),
            Prepared::Folder { account, name } => {
                if folder_called(&self.store.user_folders().map_err(why)?, *account, name, false).is_some() { return Err(t!("That folder is there already").into()) }
                Some(Undoable::Folder(self.store.create_folder(*account, name).map_err(why)?))
            }
            Prepared::Write(l) => {
                let mut d = self.letter(l)?;
                // Kept even if the window for writing is closed at once.
                d.id = self.store.save_draft(&d).map_err(why)?;
                self.compose(d, window, cx);
                None
            }
            Prepared::Remind { thread, at } => Some(Undoable::Mail(self.store.remind(*thread, *at).map_err(why)?, vec![*thread])),
            Prepared::Sort { email, category } => {
                let was = self.store.person(email).map_err(why)?.category;
                self.store.set_sender_category(email, *category).map_err(why)?;
                Some(Undoable::Sorted(email.clone(), was))
            }
            Prepared::Block { email, to } => {
                let was = self.store.blocked().map_err(why)?.into_iter().find(|b| b.email == *email).map(|b| b.goes_to);
                match to { Some(r) => self.store.block(email, *r), None => self.store.unblock(email) }.map_err(why)?;
                Some(Undoable::Blocked(vec![(email.clone(), was)]))
            }
            Prepared::Unsubscribe { threads } => {
                let all = self.store.newsletters(None, Some(threads), 1000).map_err(why)?;
                if all.is_empty() { return Err(t!("None of these senders gives a way to unsubscribe").into()) }
                self.leave(all, window, cx);
                None
            }
            Prepared::Account { id, name, group } => {
                let a = self.store.account(*id).map_err(why)?.ok_or(t!("That account is gone"))?;
                let before = self.store.arrangement().map_err(why)?;
                self.store.set_account_place(*id, name, group).map_err(why)?;
                Some(Undoable::Account(before, *id, a.label, a.group))
            }
            Prepared::Show { query } => { self.search_for(query, window, cx); None }
        })
    }

    /// From the button on a card, or on the one for all of them.
    pub(crate) fn carry_out(&mut self, steps: &[(u64, Step)], window: &mut Window, cx: &mut Context<Self>) {
        for (id, step) in steps {
            let r = self.carry_out_step(&step.what, window, cx);
            let r = r.map(|u| {
                let can = u.is_some();
                if let Some(u) = u { self.undo.push((step.title.clone().into(), Undoable::Asked(*id, Box::new(u)))); if self.undo.len() > 50 { self.undo.remove(0); } }
                can
            });
            if let Some(a) = &self.ask { a.update(cx, |a, cx| a.finished(*id, r, cx)) }
        }
        self.reload_folders(cx);
        cx.notify();
    }
    /// From the card. It may be older than what undo remembers.
    pub(crate) fn undo_step(&mut self, step: u64, window: &mut Window, cx: &mut Context<Self>) {
        match self.undo.iter().rposition(|(_, u)| matches!(u, Undoable::Asked(s, _) if *s == step)) {
            Some(i) => { let (text, u) = self.undo.remove(i); 
                // The card says so itself, and a message would cover the next one.
                if self.undo_it(text, u, window, cx) { self.toast = None }
            }
            None => self.say(t!("That is too long ago to undo"), None, true, cx),
        }
    }
    fn reload_folders(&mut self, cx: &mut Context<Self>) { let r = self.folders.load(&self.store); self.check(r, cx); }

    fn change_mail(&mut self, change: &Change, threads: &[i64], window: &mut Window, cx: &mut Context<Self>) -> Done {
        let steps: Vec<(Act, Vec<i64>)> = match change {
            Change::File(name) | Change::Label(name) | Change::Unlabel(name) => {
                let mut by: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
                for id in threads { if let Some(t) = self.store.summaries(&[*id], View::Archive).map_err(why)?.pop() { by.entry(t.account_id).or_default().push(*id) } }
                let mut steps = vec![];
                for (account, ids) in by {
                    let known = folder_called(&self.store.user_folders().map_err(why)?, account, name, !matches!(change, Change::File(_))).map(|f| f.id);
                    let folder = match (known, change) { (Some(f), _) => f, (None, Change::Unlabel(_)) => continue, (None, Change::Label(_)) => self.store.create_label(account, name).map_err(why)?, _ => self.store.create_folder(account, name).map_err(why)? };
                    steps.push((match change { Change::File(_) => Act::Move(folder), Change::Label(_) => Act::Label(folder), _ => Act::Unlabel(folder) }, ids));
                }
                steps
            }
            c => vec![(match c {
                Change::Archive => Act::Archive, Change::Inbox => Act::MoveToInbox, Change::Trash => Act::Trash, Change::Read => Act::MarkRead, Change::Unread => Act::MarkUnread, Change::Star => Act::Star, Change::Unstar => Act::Unstar,
                Change::Snooze(at) => Act::Snooze(*at), Change::Spam => Act::Spam, Change::NotSpam => Act::NotSpam, Change::Mute => Act::Mute, _ => Act::Unmute,
            }, threads.to_vec())],
        };
        if steps.is_empty() || threads.is_empty() { return Err(t!("These conversations are gone").into()) }
        let was = self.order();
        let (mut undo, mut failed): (Option<actions::Undo>, _) = (None, None);
        for (act, ids) in steps {
            match self.store.act(act, &ids) {
                Ok(u) => undo = Some(match undo { Some(first) => first.then(u), None => u }),
                Err(e) => { failed = Some(why(e)); break }
            }
        }
        // All or nothing, so that the card tells the truth.
        if let Some(e) = failed { if let Some(u) = undo { self.store.undo(&u).map_err(why)? } return Err(e) }
        self.marked.clear();
        self.pinned = self.pinned.filter(|p| !threads.contains(p));
        self.patch(threads, cx);
        self.move_on(was);
        self.show(false, window, cx);
        Ok(undo.map(|u| Undoable::Mail(u, threads.to_vec())))
    }

    fn letter(&self, l: &Letter) -> std::result::Result<Draft, String> {
        let mut d = match l.thread {
            None => Draft { account_id: l.account.unwrap_or_else(|| self.account_here()), subject: l.subject.clone(), ..Default::default() },
            Some(id) => {
                let t = self.store.thread(id).map_err(why)?.ok_or(t!("That conversation is gone"))?;
                let m = t.messages.iter().rev().find(|m| m.role != Role::Trash).or(t.messages.last()).ok_or(t!("That conversation is empty"))?;
                self.answer_to(match l.kind { Kind::ReplyAll => Cmd::ReplyAll, Kind::Forward => Cmd::Forward, _ => Cmd::Reply }, m).ok_or(t!("That message cannot be answered"))?
            }
        };
        if !l.to.is_empty() { d.to = l.to.clone() }
        for e in &l.cc { if !d.to.iter().chain(&d.cc).any(|x| x.eq_ignore_ascii_case(e)) { d.cc.push(e.clone()) } }
        (d.body, d.author) = (l.body.clone(), Author::Ai);
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Services;
    use core::prelude::v1::test;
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
    fn inbox(this: &Ugot) -> Vec<i64> { this.store.thread_ids(&ThreadQuery::new(View::Inbox)).unwrap() }
    fn press(this: &mut Ugot, what: Prepared, window: &mut Window, cx: &mut Context<Ugot>) { this.carry_out(&[(7, Step { what, title: "It".into() })], window, cx) }

    #[gpui_kit::test]
    fn a_step_is_done_and_undone(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let was = inbox(this);
            let two = was[..2].to_vec();
            for change in [Change::Archive, Change::Trash, Change::Spam, Change::Snooze(now_ms() + 3_600_000)] {
                press(this, Prepared::Mail { change: change.clone(), threads: two.clone() }, window, cx);
                assert!(!inbox(this).iter().any(|t| two.contains(t)), "{change:?}");
                this.undo_step(7, window, cx);
                assert_eq!(inbox(this), was, "{change:?}");
            }
            // Of several accounts at once: the folder is made in each, and one step takes all of it back.
            let far = this.accounts.iter().filter(|a| a.settings.protocol != Protocol::Pop).filter_map(|a| this.store.thread_ids(&ThreadQuery { accounts: Some(vec![a.id]), ..ThreadQuery::new(View::Inbox) }).unwrap().first().copied()).collect::<Vec<_>>();
            assert!(far.len() > 1);
            press(this, Prepared::Mail { change: Change::File("Set aside".into()), threads: far.clone() }, window, cx);
            assert_eq!(this.store.user_folders().unwrap().iter().filter(|f| f.name == "Set aside").count(), far.len());
            assert!(!inbox(this).iter().any(|t| far.contains(t)));
            this.undo_last(window, cx);
            assert_eq!(inbox(this), was);

            let email = this.store.thread(was[0]).unwrap().unwrap().summary.from_email;
            press(this, Prepared::Sort { email: email.clone(), category: Some(Category::Forums) }, window, cx);
            assert_eq!(this.store.person(&email).unwrap().category, Some(Category::Forums));
            this.undo_last(window, cx);
            assert_eq!(this.store.person(&email).unwrap().category, None);
            press(this, Prepared::Block { email: email.clone(), to: Some(Role::Spam) }, window, cx);
            assert_eq!(this.store.blocked().unwrap().len(), 1);
            this.undo_last(window, cx);
            assert!(this.store.blocked().unwrap().is_empty());
            let a = this.accounts[0].clone();
            press(this, Prepared::Account { id: a.id, name: "Mine".into(), group: "New/Deep".into() }, window, cx);
            assert_eq!(this.store.account(a.id).unwrap().unwrap().group, "New/Deep");
            this.undo_last(window, cx);
            let now = this.store.account(a.id).unwrap().unwrap();
            assert_eq!((now.label, now.group), (a.label, a.group));
        });
    }

    /// Whatever the model wrote, it ends as a draft before the user, marked as written by AI.
    #[gpui_kit::test]
    fn a_letter_is_only_a_draft(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let (id, before, sent) = (inbox(this)[0], this.store.drafts().unwrap().len(), this.store.outbox().unwrap().len());
            press(this, Prepared::Write(Letter { kind: Kind::Reply, thread: Some(id), account: None, to: vec![], cc: vec!["bo@people.dev".into()], subject: String::new(), body: "Thursday works.".into() }), window, cx);
            assert!(this.composer.is_some());
            let all = this.store.drafts().unwrap();
            let d = &all[0];
            assert_eq!((all.len(), d.author, &*d.body, d.source_id.is_some(), d.to.is_empty(), &d.cc[..]), (before + 1, Author::Ai, "Thursday works.", true, false, &["bo@people.dev".to_string()][..]));
            assert_eq!(this.store.outbox().unwrap().len(), sent);
        });
    }
}
