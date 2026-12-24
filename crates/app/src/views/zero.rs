//! An empty inbox without effort: leaving mailing lists with one key, whom the bulk mail comes from,
//! and archiving everything that has been there for too long.

use super::palette::{self, Entry, Run, Step};
use crate::app::{Ugot, Place, Scope, Undoable};
use crate::format;
use crate::theme::px;
use ugot_core::actions::Action as Act;
use ugot_core::*;
use ugot_core::{Role, View};
use ugot_mail::Unsubscribed;
use gpui_kit::component::button::{ButtonVariant, Button};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable, WindowExt};
use gpui_kit::*;
use std::{collections::{BTreeSet, HashMap}, rc::Rc};

const DAY: i64 = 86_400_000;
/// More than this is archived in the background, because it takes longer than a key may.
const MANY: usize = 1000;
/// Senders the user wants to keep, and those asked to stop, with the time.
const KEPT: &str = "newsletters_kept";
const LEFT: &str = "newsletters_left";

fn mail(n: usize) -> String { format!("{n} {}", if n == 1 { "message" } else { "messages" }) }
fn conversations(n: usize) -> String { format!("{n} {}", if n == 1 { "conversation" } else { "conversations" }) }
fn name(n: &Newsletter) -> String { format::shorten(if n.name.trim().is_empty() { &n.email } else { n.name.trim() }, 40) }
/// `A, B and 3 more`
fn names(all: &[Newsletter], most: usize) -> String {
    let shown: Vec<String> = all.iter().take(most).map(name).collect();
    match (all.len() - shown.len(), shown.split_last()) { (0, Some((last, rest))) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")), (0, _) => shown.concat(), (n, _) => format!("{} and {n} more", shown.join(", ")) }
}
/// Nothing else a message names is opened.
fn usable(link: &str) -> bool { is_mail(link) || link.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) }
fn is_mail(link: &str) -> bool { link.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("mailto:")) }

impl Ugot {
    /// A question before something large that can be undone.
    fn ask_first(&mut self, title: String, text: String, ok: &'static str, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let (me, run) = (cx.weak_entity(), Rc::new(run));
        window.open_alert_dialog(cx, move |dialog, window, _| {
            let (me, run) = (me.clone(), run.clone());
            dialog.title(title.clone()).description(div().id("what").max_h((window.viewport_size().height - px(260.)).max(px(80.))).overflow_y_scroll().child(text.clone()))
                .button_props(DialogButtonProps::default().ok_text(ok).ok_variant(ButtonVariant::Primary).show_cancel(true))
                .on_ok(move |_, window, cx| { let _ = me.update(cx, |this, cx| run(this, window, cx)); true })
        });
    }

    // ------------------------------------------------------- leaving lists

    /// The key: at once for one conversation, after one question for several senders.
    pub(super) fn leave_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ids, several) = (self.targets(), !self.marked.is_empty());
        let r = self.store.newsletters(None, Some(&ids), 1000);
        let Some(mut all) = self.check(r, cx) else { return };
        // A conversation is left where its newest message says.
        if !several { all = all.into_iter().max_by_key(|n| n.last).into_iter().collect() }
        match all.len() {
            0 if ids.is_empty() => {}
            0 => self.say(if several { "None of these senders gives a way to unsubscribe" } else { "This sender gives no way to unsubscribe" }, None, true, cx),
            1 => self.leave(all, window, cx),
            n => self.ask_first(format!("Unsubscribe from {n} senders?"), format!("{}.", names(&all, 40)), "Unsubscribe", move |this, window, cx| this.leave(all.clone(), window, cx), window, cx),
        }
    }

    /// Only from a key or a click of the user. One request each where that is safe; see `ugot_mail::unsubscribe`.
    pub(super) fn leave(&mut self, all: Vec<Newsletter>, window: &mut Window, cx: &mut Context<Self>) {
        let mut work = vec![];
        for n in all {
            let r = self.store.message(n.message);
            if let Some(link) = self.check(r, cx).flatten().filter(|m| m.role != Role::Spam).and_then(|m| m.unsubscribe).filter(|l| usable(l)) { work.push((n, link)) }
        }
        // Nothing to ask anybody: the message to write is all there is.
        if let [(_, link)] = &work[..] { if is_mail(link) { return self.mailto(&link.clone(), window, cx) } }
        if work.is_empty() { return self.say("This sender gives no way to unsubscribe", None, true, cx) }
        self.say(if let [(n, _)] = &work[..] { format!("Unsubscribing from {}…", name(n)) } else { format!("Unsubscribing from {} senders…", work.len()) }, None, false, cx);
        let engine = self.services.engine.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut out = vec![];
            for (n, link) in work {
                let other = if is_mail(&link) { Unsubscribed::Mail(link) } else { Unsubscribed::Page(link) };
                // Whatever went wrong, the page is still there.
                let r = match (&engine, &other) { (Some(e), Unsubscribed::Page(_)) => e.unsubscribe(n.message).await.ok().filter(|r| !matches!(r, Unsubscribed::Page(u) | Unsubscribed::Mail(u) if !usable(u)) && *r != Unsubscribed::NoWay).unwrap_or(other), _ => other };
                out.push((n, r));
            }
            let _ = this.update(cx, |this, cx| this.left(out, cx));
        }).detach();
    }

    fn left(&mut self, all: Vec<(Newsletter, Unsubscribed)>, cx: &mut Context<Self>) {
        let (done, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|x| x.1 == Unsubscribed::Done);
        let one = done.len() + rest.len() == 1;
        let mut everyone: Vec<Newsletter> = done.iter().map(|x| x.0.clone()).collect();
        let mut offers: Vec<(SharedString, Run)> = vec![];
        let text = match &rest[..] {
            [(n, Unsubscribed::Page(u))] if one => { cx.open_url(u); everyone.push(n.clone()); format!("The page of {} to unsubscribe is open in your browser", name(n)) }
            [] => format!("Unsubscribed from {}", names(&everyone, 3)),
            _ => {
                let more = rest.clone();
                offers.push(("Show them".into(), Rc::new(move |this, window, cx| { let s = by_hand(more.clone()); palette::show(this, s, window, cx) })));
                format!("{}{} left to do by hand", if done.is_empty() { String::new() } else { format!("Unsubscribed from {} · ", names(&everyone, 2)) }, rest.len())
            }
        };
        self.remember_left(&everyone, cx);
        let emails: Vec<String> = everyone.into_iter().map(|n| n.email).collect();
        let here = self.store.inbox_from(&emails, None).map_or(0, |v| v.len());
        if here > 0 { let e = emails.clone(); offers.push((format!("Archive {here}").into(), Rc::new(move |this, window, cx| this.archive_from(&e, window, cx)))) }
        if !emails.is_empty() { offers.push(("Block".into(), Rc::new(move |this, _, cx| this.block_all(&emails, cx)))) }
        self.offer(text, offers, cx)
    }
    fn remember_left(&mut self, who: &[Newsletter], cx: &mut Context<Self>) {
        let mut left: HashMap<String, i64> = self.store.setting(LEFT).ok().flatten().unwrap_or_default();
        for n in who { left.insert(n.email.clone(), now_ms()); }
        let r = self.store.set_setting(LEFT, &left);
        self.check(r, cx);
    }

    /// What the inbox has only from them, also what is not loaded.
    fn archive_from(&mut self, emails: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let r = self.store.inbox_from(emails, None);
        match self.check(r, cx) {
            Some(ids) if ids.is_empty() => self.say("Nothing from them is in the inbox", None, false, cx),
            Some(ids) => self.archive_many(ids, window, cx),
            None => {}
        }
    }
    fn block_all(&mut self, emails: &[String], cx: &mut Context<Self>) {
        let now: HashMap<String, Role> = self.store.blocked().unwrap_or_default().into_iter().map(|b| (b.email, b.goes_to)).collect();
        let mut were = vec![];
        for e in emails {
            let r = self.store.block(e, Role::Trash);
            if self.check(r, cx).is_none() { break }
            were.push((e.clone(), now.get(e).copied()));
        }
        if were.is_empty() { return }
        let text = if let [(e, _)] = &were[..] { format!("{e} is blocked. New mail goes to Trash") } else { format!("{} senders are blocked. New mail goes to Trash", were.len()) };
        self.say(text, Some(Undoable::Blocked(were)), false, cx)
    }

    fn archive_many(&mut self, ids: Vec<i64>, window: &mut Window, cx: &mut Context<Self>) {
        if ids.len() <= MANY { return self.act_on(&ids, Act::Archive, "Archived", window, cx) }
        self.say(format!("Archiving {}…", conversations(ids.len())), None, false, cx);
        let store = self.store.clone();
        let work = cx.background_spawn(async move { (store.act(Act::Archive, &ids), ids) });
        cx.spawn_in(window, async move |this, cx| {
            let (r, ids) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(undo) = this.check(r, cx) else { return };
                let was = this.order();
                this.say(format!("Archived · {}", conversations(ids.len())), Some(Undoable::Mail(undo, ids)), false, cx);
                this.reload_list(cx);
                this.move_on(was);
                this.show(false, window, cx);
            });
        }).detach();
    }

    // ---------------------------------------------------------- the sweep

    fn whose(&self) -> String {
        match &self.scope { Scope::Account(id) => self.accounts.iter().find(|a| a.id == *id).map(|a| a.title().to_string()), Scope::Group(id) => Some(groups::path(&self.groups, Some(*id))), Scope::All => None }.unwrap_or_else(|| if self.accounts.len() == 1 { self.accounts[0].title().to_string() } else { "all accounts".into() })
    }
    /// Says how many before anything happens. What arrives or changes while the question is open stays.
    fn sweep(&mut self, what: &'static str, before: i64, keep: Keep, window: &mut Window, cx: &mut Context<Self>) {
        let accounts = self.ids(&self.scope);
        let old = move |this: &Self, keep: Keep| this.store.to_sweep(accounts.as_deref(), keep).map(|v| v.into_iter().filter(|x| x.1 < before).map(|x| x.0).collect::<Vec<_>>());
        let r = old(self, keep).and_then(|v| Ok((v, old(self, Keep { starred: false, people: false })?.len())));
        let Some((ids, all)) = self.check(r, cx) else { return };
        if ids.is_empty() { return self.say(if all == 0 { "Nothing in the inbox is that old".to_string() } else { format!("Nothing to archive: what is that old is starred or unread from people ({all})") }, None, false, cx) }
        let kept = match (all - ids.len(), keep.starred, keep.people) { (0, ..) => String::new(), (n, true, false) => format!(" {n} with a star stay."), (n, false, true) => format!(" {n} unread from people stay."), (n, ..) => format!(" {n} stay because they are starred or unread from people.") };
        let text = format!("{what} in the inbox of {}, in every tab.{kept} Nothing is deleted, and you can undo it.", self.whose());
        self.ask_first(format!("Archive {}?", conversations(ids.len())), text, "Archive", move |this, window, cx| {
            let r = old(this, keep);
            let Some(now) = this.check(r, cx) else { return };
            let now: BTreeSet<i64> = now.into_iter().collect();
            let ids: Vec<i64> = ids.iter().copied().filter(|id| now.contains(id)).collect();
            if ids.is_empty() { return this.say("Nothing is left to archive", None, false, cx) }
            this.archive_many(ids, window, cx)
        }, window, cx)
    }

    // ------------------------------------------------------ nothing is left

    /// The whole inbox is empty, not only this tab, and that is known and not only not loaded yet.
    pub(super) fn at_zero(&self) -> bool {
        self.place == Place::Mail(View::Inbox) && self.query.is_empty() && self.only_unread.is_none() && self.rows.is_empty() && self.fresh.rest.is_none() && !self.accounts.is_empty()
            && self.accounts.iter().all(|a| a.status != AccountStatus::Connecting || a.synced_at.is_some()) && self.status.known.health.values().all(|h| h.progress.is_none())
    }
    /// Something calm where the mail would be, drawn here and fetched from nowhere.
    pub(super) fn zero(&self, cx: &App) -> Div {
        let c = cx.theme().colors;
        let sun = [(150., 0.05), (112., 0.08), (76., 0.14), (44., 0.9)].into_iter().map(|(size, strength)| div().absolute().left(px(110. - size / 2.)).top(px(88. - size / 2.)).size(px(size)).rounded_full().bg(c.primary.opacity(strength)));
        let sea = [(200., 0.35), (150., 0.22), (96., 0.13), (44., 0.08)].into_iter().map(|(w, strength)| div().w(px(w)).h(px(2.)).rounded_full().bg(c.primary.opacity(strength)));
        v_flex().size_full().items_center().justify_center().p_8().child(div().relative().w(px(220.)).h(px(88.)).overflow_hidden().children(sun)).child(v_flex().items_center().gap(px(7.)).pb(px(26.)).children(sea))
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("That was everything"))
            .child(div().pt_1().text_center().text_color(c.muted_foreground).child("Your inbox is empty. New mail shows up here by itself."))
    }
    /// In the list, when only this tab is empty.
    pub(super) fn elsewhere(&self, cx: &mut Context<Self>) -> Option<Div> {
        let next = self.fresh.rest.filter(|_| self.place == Place::Mail(View::Inbox) && self.query.is_empty())?;
        Some(v_flex().size_full().items_center().justify_center().gap_1().p_8().child(div().font_weight(FontWeight::MEDIUM).child("All done here")).child(div().text_color(cx.theme().muted_foreground).child("Nothing left in this tab"))
            .child(h_flex().pt_2().child(Button::new("next-tab").small().outline().label(format!("Go to {}", next.title())).on_click(cx.listener(move |this, _, window, cx| this.set_category(next, window, cx))))))
    }
}

/// Lists that take no single request: a page to open, or a message to send.
fn by_hand(all: Vec<(Newsletter, Unsubscribed)>) -> Step {
    let entries = all.iter().enumerate().map(|(i, (n, way))| {
        let (all, n, way) = (all.clone(), n.clone(), way.clone());
        let address = n.email.clone();
        let hint = if matches!(way, Unsubscribed::Mail(_)) { "Write a message" } else { "Open the page" };
        Entry::new("", name(&n), move |this, window, cx| {
            this.remember_left(std::slice::from_ref(&n), cx);
            match &way {
                Unsubscribed::Mail(u) => return this.mailto(u, window, cx),
                Unsubscribed::Page(u) => cx.open_url(u),
                _ => {}
            }
            let mut rest = all.clone();
            rest.remove(i);
            if !rest.is_empty() { palette::show(this, by_hand(rest), window, cx) }
        }).hint(hint).words(address)
    }).collect();
    Step { title: "Unsubscribe".into(), placeholder: "Which one…".into(), entries, ..Default::default() }
}

pub(super) fn ages(this: &Ugot) -> Step {
    let keep: Keep = this.store.setting("zero").ok().flatten().unwrap_or_default();
    let now = now_ms();
    let all = this.store.to_sweep(this.ids(&this.scope).as_deref(), keep).unwrap_or_default();
    let choices = [("Older than a day", 1), ("Older than 3 days", 3), ("Older than a week", 7), ("Older than 2 weeks", 14), ("Older than a month", 30), ("Older than 3 months", 90), ("Everything", 0)];
    let mut entries: Vec<Entry> = choices.into_iter().map(|(label, days)| {
        let before = if days == 0 { i64::MAX } else { now - days * DAY };
        Entry::new("Archive", label, move |this, window, cx| this.sweep(label, before, keep, window, cx)).hint(conversations(all.iter().filter(|x| x.1 < before).count()))
    }).collect();
    let toggle = |label: &'static str, on: bool, other: Keep| Entry::new("Leave in the inbox", label, move |this, window, cx| {
        let r = this.store.set_setting("zero", &other);
        this.check(r, cx);
        let s = ages(this);
        palette::show(this, s, window, cx)
    }).hint(if on { "✓ stays" } else { "is archived too" });
    entries.push(toggle("Starred mail", keep.starred, Keep { starred: !keep.starred, ..keep }));
    entries.push(toggle("Unread mail from people", keep.people, Keep { people: !keep.people, ..keep }));
    Step { title: "Get to zero".into(), placeholder: format!("Archive what is in the inbox of {}…", this.whose()).into(), entries, at: 2, ..Default::default() }
}

pub(super) fn newsletters(this: &Ugot) -> Step {
    let kept: BTreeSet<String> = this.store.setting(KEPT).ok().flatten().unwrap_or_default();
    let left: HashMap<String, i64> = this.store.setting(LEFT).ok().flatten().unwrap_or_default();
    let all = this.store.newsletters(this.ids(&this.scope).as_deref(), None, 200 + kept.len()).unwrap_or_default();
    let now = now_ms();
    let mut entries: Vec<Entry> = all.into_iter().filter(|n| !kept.contains(&n.email)).take(200).map(|n| {
        let asked = left.get(&n.email).map(|t| format!(" · asked {}", format::short_date(*t, now))).unwrap_or_default();
        let hint = format!("{} · {}% read{asked}", mail(n.count), n.read * 100 / n.count.max(1));
        Entry::step("Most mail first", name(&n), { let n = n.clone(); move |_, _| newsletter(n.clone()) }).hint(hint).words(n.email.clone())
    }).collect();
    if !kept.is_empty() {
        entries.push(Entry::new("Kept", format!("List the {} you keep again", kept.len()), |this, window, cx| {
            let r = this.store.set_setting(KEPT, &BTreeSet::<String>::new());
            this.check(r, cx);
            let s = newsletters(this);
            palette::show(this, s, window, cx)
        }));
    }
    Step { title: "Newsletters".into(), placeholder: "A sender…".into(), entries, ..Default::default() }
}

fn newsletter(n: Newsletter) -> Step {
    let who = [n.email.clone()];
    let mut entries = vec![Entry::new("", "Unsubscribe", { let n = n.clone(); move |this, window, cx| this.leave(vec![n.clone()], window, cx) })];
    if n.inbox > 0 { entries.push(Entry::new("", "Archive all in the inbox", { let who = who.clone(); move |this, window, cx| { this.archive_from(&who, window, cx); let s = newsletters(this); palette::show(this, s, window, cx) } }).hint(mail(n.inbox))) }
    entries.push(Entry::new("", "Keep", { let who = who.clone(); move |this, window, cx| {
        let mut kept: BTreeSet<String> = this.store.setting(KEPT).ok().flatten().unwrap_or_default();
        kept.extend(who.clone());
        let r = this.store.set_setting(KEPT, &kept);
        this.check(r, cx);
        let s = newsletters(this);
        palette::show(this, s, window, cx)
    } }).hint("Not listed here any more"));
    entries.push(Entry::new("", "Block", { let who = who.clone(); move |this, _, cx| this.block_all(&who, cx) }).hint("New mail goes to Trash"));
    if !n.email.contains('"') { entries.push(Entry::new("", "Show the mail", { let e = n.email.clone(); move |this, window, cx| this.search_for(&format!("from:\"{e}\""), window, cx) }).hint(mail(n.count))) }
    Step { title: name(&n).into(), placeholder: n.email.into(), entries, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Cmd;
    use crate::views::menu::tests::open;
    use core::prelude::v1::test;

    fn wait(cx: &mut VisualTestContext) { cx.executor().advance_clock(std::time::Duration::from_millis(1000)); cx.run_until_parked() }
    /// From "Cancel", which has the focus, to the other button. A button is pressed when the key is let go.
    fn yes(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("tab");
        let keystroke = Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(KeyUpEvent { keystroke });
    }
    fn inbox(s: &Store) -> Vec<(i64, usize)> { s.threads(&ThreadQuery { limit: 100_000, ..ThreadQuery::new(View::Inbox) }).unwrap().threads.iter().map(|t| (t.id, t.count)).collect() }
    /// Three senders whose lists name an https address; the demo's own want a message.
    fn lists(v: &mut Ugot, cx: &mut Context<Ugot>) -> Vec<Newsletter> {
        let a = v.accounts[0].id;
        let folder_id = v.store.folders(a).unwrap().into_iter().find(|f| f.role == Role::Inbox).unwrap().id;
        for i in 0..5u32 {
            v.store.ingest(&IncomingMessage { account_id: a, folder_id, uid: 9000 + i, role: Role::Inbox, seen: true, flagged: false, message_id: format!("<list-{i}@x>"), references: vec![], subject: format!("Offer {i}"), from: Address::new(format!("Shop {}", i % 3), format!("shop{}@lists.example", i % 3)), reply_to: vec![], to: vec![], cc: vec![], bcc: vec![],
                date: now_ms() - 1000, text: "Buy".into(), html: String::new(), attachments: vec![], category: Some(Category::Primary), unsubscribe: Some(format!("https://lists.example/{i}")), list_id: true, bulk: true, extra: Default::default() }).unwrap();
        }
        v.reload(cx);
        v.store.newsletters(None, None, 100).unwrap().into_iter().filter(|n| n.email.ends_with("@lists.example")).collect()
    }
    fn on_a_list(v: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>) -> Newsletter {
        let n = lists(v, cx).remove(0);
        let thread = v.store.message(n.message).unwrap().unwrap().thread_id;
        v.show_mail(thread, window, cx);
        n
    }

    #[gpui_kit::test]
    fn one_key_then_archive_and_block_and_back(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let (n, before) = v.update_in(cx, |v, window, cx| { let n = on_a_list(v, window, cx); v.run(Cmd::Unsubscribe, window, cx); (n, inbox(&v.store)) });
        wait(cx);
        // No mail engine in the demo: the page it is.
        assert!(cx.opened_url().unwrap().starts_with("https://"));
        let (archive, block) = v.update_in(cx, |v, _, _| {
            let t = v.toast.as_ref().unwrap();
            assert!(t.text.contains(&name(&n)) && !t.bad, "{}", t.text);
            assert_eq!(inbox(&v.store), before, "nothing else happens by itself");
            assert!(v.store.blocked().unwrap().is_empty());
            (t.offers[0].clone(), t.offers[1].clone())
        });
        v.update_in(cx, |v, window, cx| {
            let theirs = v.store.inbox_from(std::slice::from_ref(&n.email), None).unwrap();
            assert_eq!((archive.0.to_string(), block.0.as_ref()), (format!("Archive {}", theirs.len()), "Block"));
            (block.1)(v, window, cx);
            assert_eq!(v.store.blocked().unwrap().iter().map(|b| b.email.as_str()).collect::<Vec<_>>(), [n.email.as_str()]);
            (archive.1)(v, window, cx);
            assert_eq!(inbox(&v.store).len(), before.len() - theirs.len());
            v.undo_last(window, cx);
            assert_eq!(inbox(&v.store), before);
            v.undo_last(window, cx);
            assert!(v.store.blocked().unwrap().is_empty());
        });
    }

    #[gpui_kit::test]
    fn several_senders_after_one_question(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let all = v.update_in(cx, |v, window, cx| {
            let all = lists(v, cx);
            v.marked.set(all.iter().map(|n| v.store.message(n.message).unwrap().unwrap().thread_id));
            v.run(Cmd::Unsubscribe, window, cx);
            all
        });
        wait(cx);
        assert_eq!(cx.opened_url(), None);
        assert!(v.update_in(cx, |v, window, cx| window.has_active_dialog(cx) && v.toast.is_none()));
        yes(cx);
        wait(cx);
        // Pages are not thrown at the user all at once.
        assert_eq!(cx.opened_url(), None);
        v.update_in(cx, |v, _, _| { let t = v.toast.as_ref().unwrap(); assert_eq!((t.text.to_string(), t.offers[0].0.as_ref()), (format!("{} left to do by hand", all.len()), "Show them")) });
    }

    #[gpui_kit::test]
    fn never_in_spam(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |v, window, cx| {
            let n = on_a_list(v, window, cx);
            v.run(Cmd::Spam, window, cx);
            v.go(Place::Mail(View::Spam), Scope::All, window, cx);
            v.run(Cmd::MarkAll, window, cx);
            v.run(Cmd::Unsubscribe, window, cx);
            // Nor from a list drawn before it was spam.
            v.leave(vec![n], window, cx);
        });
        wait(cx);
        assert_eq!(cx.opened_url(), None);
        v.update_in(cx, |v, _, _| assert!(v.composer.is_none()));
    }

    #[gpui_kit::test]
    fn a_sweep_asks_first_and_can_be_undone(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        let (before, late) = v.update_in(cx, |v, window, cx| {
            let before = inbox(&v.store);
            v.sweep("Everything", i64::MAX, Keep::default(), window, cx);
            assert_eq!(inbox(&v.store), before);
            // Starred while the question is open: it stays.
            let late = v.store.to_sweep(None, Keep::default()).unwrap()[0].0;
            v.store.act(Act::Star, &[late]).unwrap();
            (before, late)
        });
        wait(cx);
        yes(cx);
        wait(cx);
        v.update_in(cx, |v, window, cx| {
            let left = inbox(&v.store);
            assert!(!left.is_empty() && left.len() < before.len() && left.iter().any(|t| t.0 == late));
            for t in v.store.threads(&ThreadQuery { limit: 100_000, ..ThreadQuery::new(View::Inbox) }).unwrap().threads { assert!(t.starred || t.unread, "{}", t.subject) }
            assert!(v.store.to_sweep(None, Keep::default()).unwrap().is_empty() && !v.at_zero());
            v.undo_last(window, cx);
            assert_eq!(inbox(&v.store), before);
            v.sweep("Everything", i64::MAX, Keep { starred: false, people: false }, window, cx);
        });
        wait(cx);
        yes(cx);
        wait(cx);
        v.update_in(cx, |v, window, cx| {
            assert!(inbox(&v.store).is_empty() && v.at_zero() && v.open.is_none());
            v.undo_last(window, cx);
            assert!(inbox(&v.store) == before && !v.at_zero());
        });
    }

    #[gpui_kit::test]
    fn an_empty_tab_is_not_an_empty_inbox(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |v, window, cx| {
            let ids = v.store.thread_ids(&v.thread_query(0).unwrap()).unwrap();
            v.act_on(&ids, Act::Archive, "Archived", window, cx);
            assert!(v.rows.is_empty() && v.fresh.rest.is_some() && !v.at_zero());
        });
    }

    #[test]
    fn opens_only_what_is_safe() {
        for l in ["https://x.dev/u", "HTTPS://x.dev", "mailto:a@x.dev"] { assert!(usable(l), "{l}") }
        for l in ["http://x.dev", "file:///etc/passwd", "javascript:1", "x-apple.systempreferences:", "https:x", "", "mailto", "äöü"] { assert!(!usable(l), "{l}") }
    }

    #[test]
    fn names_everyone_who_fits() {
        let n = |s: &str| Newsletter { email: format!("{s}@x.dev"), name: s.into(), count: 1, read: 0, inbox: 0, last: 0, message: 0 };
        let all = [n("A"), n("B"), n("C"), n("")];
        assert_eq!([names(&all[..1], 3), names(&all[..2], 3), names(&all[..3], 3), names(&all, 2), names(&all[3..], 3)], ["A", "A and B", "A, B and C", "A, B and 2 more", "@x.dev"]);
    }
}
