//! Spam, blocking, muting, deleting for good, finding on the page, paper, the original of a message, and what comes from outside the window.

use super::palette::{Entry, Step};
use crate::app::{Ugot, Place, Scope, Undoable};
use crate::commands::{key_label, Cmd};
use crate::files::Shelf;
use crate::notify::Prefs;
use crate::theme::px;
use crate::{format, system};
use chrono::Timelike;
use ugot_core::actions::Action as Act;
use ugot_core::*;
use ugot_core::View;
use futures::StreamExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, future::Future, path::PathBuf, rc::Rc};

actions!(find, [CloseFind]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", CloseFind, Some("Find")), KeyBinding::new("shift-enter", crate::commands::Do(Cmd::FindPrevious), Some("Find"))]) }

/// What is shown once the open conversation has left the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum After { #[default] Next, Previous, List }

/// How the list and the reader behave, from Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ways { pub after: After, pub compact: bool, /// Start where the app was left.
    pub resume: bool }

#[derive(Serialize, Deserialize)]
enum Left { Mail(View), Folder(i64), Drafts, Calendar }
#[derive(Serialize, Deserialize)]
enum Whose { All, Group(i64), Account(i64) }

/// From the system, not from this window.
pub enum Outside { Url(String), /// A notification was clicked, or one of its buttons.
    Notice(String, Option<String>) }

pub struct Find { input: Entity<InputState>, at: usize, of: usize, _sub: Subscription }

pub struct Daily {
    pub ways: Ways,
    pub prefs: Prefs,
    badge: Option<usize>,
    #[cfg(not(target_os = "macos"))]
    titled: Option<usize>,
    /// Nothing is open on purpose, although the list has mail.
    pub resting: bool,
    pub find: Option<Find>,
    pub(super) shelf: Rc<Shelf>,
    pub(super) kept: HashMap<super::files::Key, super::files::Kept>,
    pub(super) saves: super::files::Saves,
    /// The attachment that Space and ⌘Y look at.
    pub(crate) chosen: Option<super::files::Key>,
    pub(crate) look: system::Look,
    #[cfg(target_os = "macos")]
    paper: Option<system::Paper>,
    /// Which conversation the attachments and the search belong to.
    about: (Option<i64>, Option<String>),
}
impl Daily {
    pub fn new(store: &Store) -> Self {
        Self { ways: store.setting("ways").ok().flatten().unwrap_or_default(), prefs: Prefs::load(store), badge: None, #[cfg(not(target_os = "macos"))] titled: None, resting: false, find: None, shelf: Rc::new(Shelf::new()), kept: HashMap::new(), saves: Default::default(), chosen: None, look: Default::default(), #[cfg(target_os = "macos")] paper: None, about: (None, None) }
    }
    pub fn close(&mut self) { self.look.close(); self.shelf.clear() }
}

/// Set by a restart for an update: once, everything is to be as it was.
pub const COME_BACK: &str = "come_back";
/// Where the app was left, if it should start there.
pub fn left(store: &Store) -> Option<(Place, Scope)> {
    let back = store.setting::<bool>(COME_BACK).ok().flatten().unwrap_or(false);
    if back { let _ = store.set_setting(COME_BACK, &false); }
    if !back && !store.setting::<Ways>("ways").ok().flatten().unwrap_or_default().resume { return None }
    let (p, s) = store.setting::<(Left, Whose)>("left").ok()??;
    Some((match p { Left::Mail(v) => Place::Mail(v), Left::Folder(f) => Place::Folder(f), Left::Drafts => Place::Drafts, Left::Calendar => Place::Calendar }, match s { Whose::All => Scope::All, Whose::Group(g) => Scope::Group(g), Whose::Account(a) => Scope::Account(a) }))
}

impl Ugot {
    // ------------------------------------------------------------- the list

    /// Trash and Spam show only what is in them, also when it was found there by searching.
    pub(crate) fn lies(&self, id: i64) -> View {
        if self.query.is_empty() { if let Place::Mail(v) = self.place { v } else { View::Archive } } else { self.hunt.spots.get(&id).map_or(View::Archive, |s| s.view) }
    }
    /// How a command sees what it is about: the open conversation, or what is selected. In a selection mail comes before what is in Trash, and that before Spam.
    pub fn seen_as(&self) -> View {
        if self.query.is_empty() || self.marked.is_empty() { return self.seen_here() }
        let has = |v| self.marked.iter().any(|id| self.lies(id) == v);
        if has(View::Archive) { View::Archive } else if has(View::Trash) { View::Trash } else { View::Spam }
    }
    /// How the open conversation is seen.
    pub(crate) fn seen_here(&self) -> View { self.lies(self.rows.get(self.at).map_or(0, |t| t.id)) }
    pub fn in_spam(&self) -> bool { self.far_in_spam() || self.open.as_ref().is_some_and(|t| t.messages.first().is_some_and(|m| m.role == ugot_core::Role::Spam)) }

    /// After `reload`: settings may have changed, and the number on the Dock icon.
    pub(crate) fn settle_ways(&mut self) {
        self.daily.ways = self.store.setting("ways").ok().flatten().unwrap_or_default();
        self.daily.prefs = Prefs::load(&self.store);
        let n = self.daily.prefs.count(&self.unread);
        if self.daily.badge != Some(n) { self.daily.badge = Some(n); #[cfg(target_os = "macos")] system::badge(n) }
    }
    /// Other systems have no number on an icon.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn title(&mut self, window: &mut Window) {
        let n = self.daily.badge.unwrap_or(0);
        if self.daily.titled != Some(n) { self.daily.titled = Some(n); window.set_window_title(&if n == 0 { "Ugot".into() } else { t!("Ugot ({n})") }) }
    }
    /// Called before something leaves the list, for [`Ugot::move_on`].
    pub(crate) fn order(&self) -> (Vec<(i64, View)>, usize) { (self.rows.iter().map(|t| (t.id, self.lies(t.id))).collect(), self.at) }
    /// Goes where the user wants to be once the open conversation has left the list.
    pub(crate) fn move_on(&mut self, (was, at): (Vec<(i64, View)>, usize)) {
        let Some(&(open, view)) = was.get(at) else { return };
        // A search still lists what went to Trash, further down. There the same key would erase it, so that is not where to go next.
        let here = |x: &(i64, View)| self.rows.iter().position(|t| t.id == x.0).filter(|_| x.1 == view && self.lies(x.0) == view);
        if let Some(i) = here(&(open, view)).or_else(|| self.rows.iter().position(|t| t.id == open).filter(|_| self.lies(open) == View::Archive)) { self.at = i; return }
        let (next, previous) = (was[at..].iter().find_map(here), was[..at].iter().rev().find_map(here));
        let to = if self.daily.ways.after == After::Previous { previous.or(next) } else { next.or(previous) };
        if let Some(i) = to { self.at = i }
        self.daily.resting = self.daily.ways.after == After::List || to.is_none() && !self.query.is_empty();
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn come_back_here(&self) { self.keep_place(); let _ = self.store.set_setting(COME_BACK, &true); }
    pub(crate) fn remember_place(&self) { if self.daily.ways.resume { self.keep_place() } }
    fn keep_place(&self) {
        let p = match self.place { Place::Mail(v) => Left::Mail(v), Place::Folder(f) => Left::Folder(f), Place::Drafts => Left::Drafts, Place::Calendar => Left::Calendar, Place::Outbox | Place::Reminders => return };
        let s = match self.scope { Scope::All => Whose::All, Scope::Group(g) => Whose::Group(g), Scope::Account(a) => Whose::Account(a) };
        let _ = self.store.set_setting("left", &(p, s));
    }
    /// Another conversation is open: what belonged to the last one goes.
    pub(crate) fn turned(&mut self) {
        let about = (self.open.as_ref().map(|t| t.summary.id), self.far_mail().map(|r| r.id()));
        if self.daily.about == about { return }
        self.daily.about = about;
        self.forget_failed();
        (self.daily.find, self.daily.chosen) = (None, None);
        self.daily.look.close();
    }

    // -------------------------------------------------------------- acting

    /// Some commands mean something else, or nothing, in Trash and Spam. True when that was dealt with.
    pub(crate) fn run_elsewhere(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ids = self.targets();
        let list = matches!(self.place, Place::Mail(_) | Place::Folder(_)) || !self.query.is_empty();
        // These are about the open conversation, whatever is selected.
        let seen = if matches!(cmd, Cmd::Reply | Cmd::ReplyAll | Cmd::Forward | Cmd::ShowImages) { self.seen_here() } else { self.seen_as() };
        match (seen, cmd) {
            _ if !list => return false,
            (_, Cmd::MoveToInbox) if ids.len() < self.picked().len() => self.bring_back(window, cx),
            (View::Trash, Cmd::Trash) => self.erase(View::Trash, Some(ids), window, cx),
            (View::Trash, Cmd::MoveToInbox) => self.act(Act::Restore, t!("Restored"), window, cx),
            (View::Spam, Cmd::Trash) => self.trash_spam(&ids, window, cx),
            (View::Spam, Cmd::MoveToInbox) => self.act(Act::NotSpam, t!("Not spam, moved to inbox"), window, cx),
            (View::Trash, Cmd::Archive | Cmd::Snooze) | (View::Spam, Cmd::Archive | Cmd::Snooze | Cmd::MoveTo | Cmd::Label | Cmd::Mute) => self.say(t!("Move it to the inbox first"), None, false, cx),
            (View::Spam, Cmd::Reply | Cmd::ReplyAll | Cmd::Forward) => self.say(t!("An answer tells the sender that you are there. If you trust this message, choose Not spam first"), None, false, cx),
            (View::Spam, Cmd::ShowImages) => self.say(t!("Images stay hidden in Spam"), None, false, cx),
            (View::Spam, Cmd::Unsubscribe) => self.say(t!("Links are off in Spam"), None, false, cx),
            (View::Trash, Cmd::Unsubscribe) => self.say(t!("Move it to the inbox first"), None, false, cx),
            _ => return false,
        }
        true
    }
    /// The rest of the commands.
    pub(crate) fn run_daily(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Cmd::Spam => if self.seen_as() == View::Spam { self.act(Act::NotSpam, t!("Not spam, moved to inbox"), window, cx) } else { self.act(Act::Spam, t!("Reported as spam"), window, cx) },
            Cmd::Mute => { let ids = self.targets(); self.mute(&ids, window, cx) }
            Cmd::Block => if let Some(t) = self.rows.get(self.at) { let s = block(self, t.from_email.clone()); super::palette::show(self, s, window, cx) },
            Cmd::DeleteMessage => if let Some(s) = self.messages_step() { super::palette::show(self, s, window, cx) },
            Cmd::ReadAll if !self.query.is_empty() => self.read_found(window, cx),
            Cmd::ReadAll => if let Place::Mail(v) = self.place { self.read_all(v, &self.scope.clone(), window, cx) } else if let Some(q) = self.thread_query(0) {
                match self.store.thread_ids(&ThreadQuery { unread: Some(vec![]), ..q }) {
                    Ok(ids) if ids.is_empty() => self.say(t!("Everything here is read already"), None, false, cx),
                    Ok(ids) => self.act_on(&ids, Act::MarkRead, t!("Marked as read"), window, cx),
                    Err(e) => self.say(e.to_string(), None, true, cx),
                }
            },
            Cmd::SendLater | Cmd::Remind | Cmd::Snippets | Cmd::IntroReply | Cmd::GoReminders => self.run_later(cmd, window, cx),
            Cmd::Unsubscribe => self.leave_lists(window, cx),
            Cmd::Newsletters | Cmd::Zero => { let s = if cmd == Cmd::Zero { super::zero::ages(self) } else { super::zero::newsletters(self) }; super::palette::show(self, s, window, cx) }
            Cmd::Timings => crate::timings::show(window, cx),
            Cmd::EmptyTrash => self.erase(View::Trash, None, window, cx),
            Cmd::EmptySpam => self.erase(View::Spam, None, window, cx),
            Cmd::GoSpam => self.go(Place::Mail(View::Spam), self.scope.clone(), window, cx),
            Cmd::WithFiles => self.search_for("has:attachment", window, cx),
            Cmd::Look => self.look(None, window, cx),
            Cmd::Download => self.download_chosen(window, cx),
            Cmd::SaveFiles => self.save_all(false, window, cx),
            Cmd::SaveFilesAs => self.save_all(true, window, cx),
            Cmd::Find => self.start_find(window, cx),
            Cmd::FindNext | Cmd::FindPrevious => self.find_step(if cmd == Cmd::FindNext { 1 } else { -1 }, window, cx),
            Cmd::CopyText | Cmd::Source | Cmd::SaveMail => if let Some(id) = self.newest() { self.on_message(cmd, id, window, cx) },
            Cmd::Print => self.print(false, window, cx),
            Cmd::SavePdf => self.print(true, window, cx),
            _ => {}
        }
    }
    /// The message a command without a click is about.
    fn newest(&self) -> Option<i64> { self.open.as_ref()?.messages.last().map(|m| m.id) }

    /// Something done to one message of the open conversation.
    pub(crate) fn on_message(&mut self, cmd: Cmd, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.open.as_ref().and_then(|t| t.messages.iter().find(|m| m.id == id).cloned()) else { return };
        match cmd {
            Cmd::DeleteMessage if self.seen_here() == View::Trash => self.erase_messages(vec![id], t!("Delete this message forever?").into(), window, cx),
            Cmd::DeleteMessage => {
                let was = self.order();
                match self.store.trash_messages(&[id]) {
                    Ok(u) => { self.say(t!("Message deleted"), Some(Undoable::Mail(u, vec![m.thread_id])), false, cx); self.reload(cx); self.move_on(was); self.show(false, window, cx) }
                    Err(e) => self.say(e.to_string(), None, true, cx),
                }
            }
            Cmd::CopyText => if m.text.trim().is_empty() { self.say(t!("This message has no text"), None, true, cx) } else { cx.write_to_clipboard(ClipboardItem::new_string(m.text.trim().to_string())); self.say(t!("Text copied"), None, false, cx) }
            Cmd::Source => self.show_source(m, window, cx),
            Cmd::SaveMail => self.save_source(m, window, cx),
            _ => self.run(cmd, window, cx),
        }
    }
    fn messages_step(&self) -> Option<Step> {
        let t = self.open.as_ref()?;
        let now = now_ms();
        let entries = t.messages.iter().rev().map(|m| { let id = m.id; Entry::new("", format!("{} · {}", m.from.display(), format::shorten(&m.snippet, 70)), move |this, window, cx| this.on_message(Cmd::DeleteMessage, id, window, cx)).hint(format::short_date(m.date, now)).id(format!("message {id}")) }).collect();
        Some(Step { title: t!("Delete").into(), placeholder: t!("Which message…").into(), entries, ..Default::default() })
    }

    pub(super) fn mute(&mut self, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        let all = ids.iter().all(|id| self.rows.iter().any(|t| t.id == *id && t.muted));
        if all { return self.act_on(ids, Act::Unmute, t!("No longer muted"), window, cx) }
        // What is muted is done with, so it leaves the inbox too.
        let steps: &[Act] = if self.place == Place::Mail(View::Inbox) && self.query.is_empty() { &[Act::Mute, Act::Archive] } else { &[Act::Mute] };
        self.file(ids, steps, t!("Muted. New replies skip the inbox"), window, cx)
    }
    pub(super) fn trash_spam(&mut self, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        let was = self.order();
        // Only what is spam: the rest of the conversation may be real mail.
        match self.store.discarded(View::Spam, None, Some(ids)).and_then(|(m, _)| self.store.trash_messages(&m)) {
            Ok(u) => { let text = self.done(t!("Deleted"), ids.len()); self.marked.clear(); self.say(text, Some(Undoable::Mail(u, ids.to_vec())), false, cx) }
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
        self.reload(cx);
        self.move_on(was);
        self.show(false, window, cx);
    }

    /// Asks, then deletes for good: all of Trash or Spam that is shown here, or only these conversations.
    pub(super) fn erase(&mut self, view: View, threads: Option<Vec<i64>>, window: &mut Window, cx: &mut Context<Self>) {
        let name = if view == View::Spam { t!("Spam") } else { t!("Trash") };
        let accounts = self.ids(&self.scope);
        let (ids, _) = match self.store.discarded(view, accounts.as_deref().filter(|_| threads.is_none()), threads.as_deref()) { Ok(x) => x, Err(e) => return self.say(e.to_string(), None, true, cx) };
        let more = threads.is_none() && self.more_in_trash(view);
        if ids.is_empty() && more {
            let text = t!("There is no deleted mail here. What other apps deleted may still be in Trash on the mail server.");
            if self.services.engine.is_none() { return self.say(text, None, false, cx) }
            return self.offer(text.into(), vec![(t!("Search on the mail servers").into(), Rc::new(|this, window, cx| this.trash_on_servers(window, cx)))], cx)
        }
        if ids.is_empty() { return self.say(t!("{name} is empty"), None, false, cx) }
        let title = if threads.is_some() { n!(ids.len(), "Delete this message forever?", "Delete {n} messages forever?") } else { n!(ids.len(), "Delete the message in {name} forever?", "Delete the {n} messages in {name} forever?") };
        self.erase_these(ids, title, if more { t!(" What other apps deleted stays in Trash on the server.") } else { "" }, window, cx)
    }
    /// Whether the server's Trash may hold what Ugot does not know: only mail that was here is followed there. A POP server has no Trash.
    pub(super) fn more_in_trash(&self, view: View) -> bool {
        let ids = self.ids(&self.scope);
        view == View::Trash && self.accounts.iter().any(|a| a.settings.protocol != ugot_core::Protocol::Pop && ids.as_ref().is_none_or(|i| i.contains(&a.id)))
    }
    fn erase_messages(&mut self, ids: Vec<i64>, title: String, window: &mut Window, cx: &mut Context<Self>) { self.erase_these(ids, title, "", window, cx) }
    /// Exactly what was counted, even if more arrives while the question is open.
    fn erase_these(&mut self, ids: Vec<i64>, title: String, also: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(title, n!(ids.len(), "It is deleted on the mail server too. This cannot be undone.", "They are deleted on the mail server too. This cannot be undone.") + also, t!("Delete forever"), move |this, window, cx| {
            let was = this.order();
            match this.store.purge(&ids) {
                Ok(n) => {
                    // Older steps may be about mail that is gone now.
                    this.undo.retain(|u| !matches!(u.1, Undoable::Mail(..)));
                    this.marked.clear();
                    this.say(n!(n, "{n} message deleted forever", "{n} messages deleted forever"), None, false, cx)
                }
                Err(e) => this.say(e.to_string(), None, true, cx),
            }
            this.reload(cx);
            this.move_on(was);
            this.show(false, window, cx);
        }, window, cx)
    }
    pub(super) fn confirm(&mut self, title: impl Into<SharedString>, text: impl Into<SharedString>, ok: &'static str, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) { self.confirm_as(ButtonVariant::Danger, title, text, ok, run, window, cx) }
    /// The same for what takes nothing away.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn confirm_as(&mut self, how: ButtonVariant, title: impl Into<SharedString>, text: impl Into<SharedString>, ok: &'static str, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let (me, title, text, run) = (cx.weak_entity(), title.into(), text.into(), Rc::new(run));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (me, run) = (me.clone(), run.clone());
            dialog.title(title.clone()).description(text.clone()).button_props(DialogButtonProps::default().ok_text(ok).ok_variant(how).show_cancel(true))
                .on_ok(move |_, window, cx| { let _ = me.update(cx, |this, cx| run(this, window, cx)); true })
        });
    }

    /// Over Trash and Spam, how to be rid of it all.
    pub(super) fn empty_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (view, text, cmd) = match self.place { Place::Mail(View::Trash) => (View::Trash, t!("Deleted mail is kept for a while"), Cmd::EmptyTrash), Place::Mail(View::Spam) => (View::Spam, t!("Spam of the last 30 days"), Cmd::EmptySpam), _ => return None };
        if self.rows.is_empty() || !self.query.is_empty() || !self.marked.is_empty() { return None }
        let c = cx.theme().colors;
        Some(h_flex().h(px(36.)).flex_none().px_3().gap_2().border_b_1().border_color(c.border).text_xs().text_color(c.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(Button::new("empty").ghost().xsmall().label(if view == View::Spam { t!("Empty Spam") } else { t!("Empty Trash") }).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)))))
    }
    /// Over a conversation in Trash, or one of which more was found there.
    pub(super) fn trash_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.open.as_ref()?.summary.id;
        let more = self.also_in_trash(id);
        let (text, button) = if self.lies(id) == View::Trash && !self.in_spam() {
            (t!("This is in Trash.").to_string(), Button::new("restore").ghost().small().label(t!("Move to inbox")).tooltip(key_label(Cmd::MoveToInbox)).on_click(cx.listener(|this, _, window, cx| { this.marked.clear(); this.run(Cmd::MoveToInbox, window, cx) })))
        } else if more > 0 {
            (n!(more, "{n} message of this conversation was found in Trash.", "{n} messages of this conversation were found in Trash."), Button::new("show-trash").ghost().small().label(t!("Show")).on_click(cx.listener(|this, _, window, cx| this.only_in(ugot_core::search::Place::Trash, window, cx))))
        } else { return None };
        let c = cx.theme().colors;
        Some(h_flex().id("trash-banner").flex_none().mx_6().mb_2().px_3().py_1().gap_2().rounded_md().bg(c.muted)
            .child(Icon::new(IconName::Trash).small().text_color(c.muted_foreground)).child(div().flex_1().min_w_0().child(text)).child(button)).map(|d| div().child(d))
    }
    pub(super) fn spam_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.in_spam() { return None }
        let c = cx.theme().colors;
        Some(h_flex().mx_6().mb_2().px_3().py_1().gap_2().rounded_md().bg(c.danger.opacity(0.12))
            .child(Icon::new(IconName::ShieldAlert).small().text_color(c.danger))
            .child(div().flex_1().min_w_0().child(t!("This is in Spam. Images, links and files are off.")))
            .child(Button::new("not-spam").ghost().small().label(t!("Not spam")).tooltip(key_label(Cmd::Spam)).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Spam, window, cx)))))
    }

    // ------------------------------------------------------ finding on the page

    /// Nothing to find in: then it is the mailbox the user wants to search.
    fn readable(&self) -> bool { (self.open.is_some() || self.far_message().is_some()) && self.page.is_some() && self.composer.is_none() && self.settings.is_none() && !self.asking }
    fn start_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.readable() { return self.run(Cmd::Search, window, cx) }
        if self.daily.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Find in this conversation")));
            let sub = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, _, cx| match e {
                InputEvent::Change => { let words = input.read(cx).value(); if let Some(p) = &this.page { p.find(&words, 0) } }
                InputEvent::PressEnter { shift, .. } => { let (words, step) = (input.read(cx).value(), if *shift { -1 } else { 1 }); if let Some(p) = &this.page { p.find(&words, step) } }
                _ => {}
            });
            self.daily.find = Some(Find { input, at: 0, of: 0, _sub: sub });
        }
        if let Some(f) = &self.daily.find { f.input.update(cx, |s, cx| s.focus(window, cx)) }
        cx.notify();
    }
    fn find_step(&mut self, step: i32, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(f), Some(p)) = (&self.daily.find, &self.page) else { return self.start_find(window, cx) };
        p.find(&f.input.read(cx).value(), step)
    }
    pub(crate) fn found(&mut self, at: usize, of: usize, cx: &mut Context<Self>) { if let Some(f) = &mut self.daily.find { (f.at, f.of) = (at, of); cx.notify() } }
    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.daily.find.take().is_none() { return }
        if let Some(p) = &self.page { p.find("", 0) }
        self.focus.focus(window, cx);
        cx.notify();
    }
    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let f = self.daily.find.as_ref().filter(|_| self.readable())?;
        let c = cx.theme().colors;
        let empty = f.input.read(cx).value().trim().is_empty();
        let go = |id: &'static str, icon: IconName, tip: &'static str, cmd: Cmd, cx: &mut Context<Self>| Button::new(id).ghost().small().icon(icon).tooltip(crate::keys::tip(tip, &crate::keys::id(cmd))).accessibility_label(tip).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)));
        Some(h_flex().key_context("Find").on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx))).h(px(44.)).flex_none().px_4().gap_1().border_b_1().border_color(c.border).bg(c.muted.opacity(0.5))
            .child(div().flex_1().min_w_0().child(Input::new(&f.input).small().aria_label(t!("Find in this conversation"))))
            .child(div().flex_none().px_2().text_xs().text_color(if f.of == 0 && !empty { c.danger } else { c.muted_foreground }).child(if empty { String::new() } else if f.of == 0 { t!("Not found").into() } else { t!("{} of {}", f.at, f.of) }))
            .child(go("find-previous", IconName::ChevronUp, t!("Find previous"), Cmd::FindPrevious, cx)).child(go("find-next", IconName::ChevronDown, t!("Find next"), Cmd::FindNext, cx))
            .child(Button::new("find-close").ghost().small().icon(IconName::X).tooltip(crate::keys::tip(t!("Close"), "find::CloseFind")).accessibility_label(t!("Close find")).on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx)))))
    }

    // ---------------------------------------------------- paper and originals

    #[cfg(target_os = "macos")]
    fn on_paper(&mut self, page: &str, to: Option<std::path::PathBuf>, _: &mut Context<Self>) { self.daily.paper = system::Paper::new(page, to) }
    #[cfg(not(target_os = "macos"))]
    fn on_paper(&mut self, page: &str, to: Option<std::path::PathBuf>, cx: &mut Context<Self>) { match &self.page { Some(p) => p.paper(page, to), None => self.say(t!("This needs the program that shows formatted mail, which is missing"), None, true, cx) } }
    fn print(&mut self, pdf: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.open else { return };
        let page = crate::print::page(&t.summary.subject, &t.messages, self.images_shown(t.summary.id));
        if !pdf { return self.on_paper(&page, None, cx) }
        let name = format!("{}.pdf", if t.summary.subject.trim().is_empty() { t!("Message") } else { &t.summary.subject });
        let chosen = self.ask_path(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            // Whatever has this name goes only now that the user agreed to replace it, so that its return means success.
            let _ = std::fs::remove_file(&path);
            let _ = this.update(cx, |this, cx| this.on_paper(&page, Some(path.clone()), cx));
            for _ in 0..80 {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) { let _ = this.update(cx, |this, cx| this.saved(t!("Saved the PDF").into(), path, cx)); return }
            }
            let _ = this.update(cx, |this, cx| this.say(t!("The PDF could not be written"), None, true, cx));
        }).detach();
    }

    fn source(&mut self, m: &Message, cx: &mut Context<Self>) -> Option<impl Future<Output = ugot_mail::Result<Vec<u8>>> + 'static> {
        let Some(engine) = self.services.engine.clone() else { self.say(t!("The demo mailbox has no originals"), None, true, cx); return None };
        let id = m.id;
        Some(async move { engine.source(id).await })
    }
    fn show_source(&mut self, m: Message, window: &mut Window, cx: &mut Context<Self>) {
        let Some(work) = self.source(&m, cx) else { return };
        self.say(t!("Fetching the original"), None, false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let r = work.await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(raw) => { this.toast = None; this.source_dialog(m, raw, window, cx) }
                Err(e) => this.say(e.to_string(), None, true, cx),
            });
        }).detach();
    }
    fn source_dialog(&mut self, m: Message, raw: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        const MOST: usize = 2 << 20;
        let whole: SharedString = String::from_utf8_lossy(&raw[..raw.len().min(MOST)]).into_owned().into();
        let lines = Rc::new(source_lines(&whole, raw.len() > MOST));
        let me = cx.weak_entity();
        let scroll = UniformListScrollHandle::new();
        window.open_dialog(cx, move |dialog, window, cx| {
            let c = cx.theme().colors;
            let (lines, me, m, text) = (lines.clone(), me.clone(), m.clone(), whole.clone());
            dialog.w(px(820.)).title(t!("Original message")).child(v_flex().gap_3()
                .child(div().h((window.viewport_size().height - px(240.)).max(px(160.))).rounded_md().bg(c.muted).p_2().font_family(crate::words::MONO).text_size(px(11.5)).line_height(px(17.))
                    .child(uniform_list("source", lines.len(), move |range, _, _| range.map(|i| div().h(px(17.)).whitespace_nowrap().child(lines[i].clone())).collect::<Vec<_>>()).track_scroll(&scroll).size_full()))
                .child(h_flex().justify_end().gap_2()
                    .child(Button::new("copy-source").label(t!("Copy")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))))
                    .child(Button::new("save-source").label(t!("Save as .eml…")).on_click(move |_, window, cx| { let m = m.clone(); let _ = me.update(cx, |this, cx| this.save_source(m, window, cx)); }))))
        });
    }
    fn save_source(&mut self, m: Message, window: &mut Window, cx: &mut Context<Self>) {
        let Some(work) = self.source(&m, cx) else { return };
        let chosen = self.ask_path(&format!("{}.eml", if m.subject.trim().is_empty() { t!("Message") } else { &m.subject }), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let r = match work.await { Ok(raw) => { let p = path.clone(); cx.background_executor().spawn(async move { crate::files::write(&p, &raw, true) }).await } Err(e) => Err(e.to_string()) };
            let _ = this.update(cx, |this, cx| match r { Ok(()) => this.saved(t!("Saved the original").into(), path, cx), Err(e) => this.say(e, None, true, cx) });
        }).detach();
    }
    pub(super) fn saved(&mut self, text: String, path: PathBuf, cx: &mut Context<Self>) {
        self.say(text, None, false, cx);
        if let Some(t) = &mut self.toast { t.show = Some(path) }
    }

    // ------------------------------------------------------- from outside

    pub fn listen(&mut self, mut from: futures::channel::mpsc::UnboundedReceiver<Outside>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| while let Some(o) = from.next().await {
            if this.update_in(cx, |this, window, cx| this.from_outside(o, window, cx)).is_err() { break }
        }).detach();
    }
    fn from_outside(&mut self, o: Outside, window: &mut Window, cx: &mut Context<Self>) {
        match o {
            Outside::Url(u) => if u.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:")) {
                cx.activate(true);
                window.activate_window();
                // Only shown: what a web page put in there is sent by nobody but the user.
                self.settings = None;
                self.mailto(&u, window, cx)
            } else if u.is_empty() {
                // Started again while it is open.
                cx.activate(true);
                window.activate_window()
            },
            Outside::Notice(tag, action) => {
                if self.event_alert_clicked(&tag, action.as_deref() == Some("join"), window, cx) || self.alert_clicked(&tag, window, cx) { cx.activate(true); return window.activate_window() }
                let Some(id) = tag.strip_prefix("thread:").and_then(|t| t.parse::<i64>().ok()) else { return };
                match action.as_deref() {
                    Some("archive") => self.act_on(&[id], Act::Archive, t!("Archived"), window, cx),
                    Some("follow-up") => { cx.activate(true); window.activate_window(); (self.settings, self.asking, self.status.open) = (None, false, false); self.show_mail(id, window, cx); self.follow_up(window, cx) }
                    Some("done") => self.reminder_done(id, window, cx),
                    Some("read") => self.act_on(&[id], Act::MarkRead, t!("Marked as read"), window, cx),
                    _ => { cx.activate(true); window.activate_window(); (self.settings, self.asking, self.status.open) = (None, false, false); self.show_mail(id, window, cx) }
                }
            }
        }
    }
    pub(crate) fn notify(&self, e: &Event, cx: &mut Context<Self>) {
        let now = chrono::Local::now();
        if let Some(n) = self.daily.prefs.notice(e, now.hour() * 60 + now.minute()) { crate::notify::show(n, cx) }
    }
}

/// Control characters would draw as boxes, and a line of a megabyte not at all.
fn source_lines(whole: &str, cut: bool) -> Vec<SharedString> {
    let mut v: Vec<SharedString> = whole.lines().flat_map(|l| {
        let l: Vec<char> = l.chars().map(|c| if c == '\t' { ' ' } else if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '\u{fffd}' } else { c }).collect();
        if l.is_empty() { vec![SharedString::from(" ")] } else { l.chunks(110).map(|c| c.iter().collect::<String>().into()).collect() }
    }).collect();
    if cut { v.push(t!("… The rest is not shown. Save it as .eml to have all of it.").into()) }
    v
}

pub(super) fn block(this: &Ugot, email: String) -> Step {
    let now = this.store.blocked().unwrap_or_default().into_iter().find(|b| b.email == email.to_lowercase());
    let line = |label: &'static str, hint: &'static str, to: Option<ugot_core::Role>| {
        let email = email.clone();
        Entry::new("", label, move |this, _, cx| {
            let r = match to { Some(r) => this.store.block(&email, r), None => this.store.unblock(&email) };
            match r {
                Ok(()) => this.say(match to { Some(ugot_core::Role::Spam) => t!("{email} is blocked. New mail goes to Spam"), Some(_) => t!("{email} is blocked. New mail goes to Trash"), None => t!("{email} is no longer blocked") }, None, false, cx),
                Err(e) => this.say(e.to_string(), None, true, cx),
            }
        }).hint(hint).id(label)
    };
    let goes = now.map(|b| b.goes_to);
    let mut entries = vec![line(t!("Send new mail to Trash"), if goes == Some(ugot_core::Role::Trash) { t!("now||what is chosen") } else { "" }, Some(ugot_core::Role::Trash)), line(t!("Send new mail to Spam"), if goes == Some(ugot_core::Role::Spam) { t!("now||what is chosen") } else { "" }, Some(ugot_core::Role::Spam))];
    if goes.is_some() { entries.insert(0, line(t!("Unblock"), "", None)) }
    Step { title: t!("Block sender").into(), placeholder: email.into(), entries, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Services;
    use core::prelude::v1::test;
    use ugot_core::Role;

    fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); crate::theme::start(store.clone(), cx); crate::commands::bind(cx) });
        let (services, _) = Services::start(store, std::sync::Arc::new(MemorySecrets::default()), true);
        let slot = Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view({ let slot = slot.clone(); move |window, cx| {
            let v = cx.new(|cx| Ugot::new(services, window, cx));
            *slot.borrow_mut() = Some(v.clone());
            gpui_kit::component::Root::new(v, window, cx)
        }});
        let v = slot.borrow_mut().take().unwrap();
        (v, cx)
    }
    fn ways(this: &mut Ugot, w: Ways) { this.store.set_setting("ways", &w).unwrap() }

    #[gpui_kit::test]
    fn goes_where_the_user_wants_after_archiving(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let ids: Vec<i64> = this.rows.iter().map(|t| t.id).collect();
            let shown = |this: &Ugot| this.open.as_ref().map(|t| t.summary.id);
            this.select(3, window, cx);
            this.run(Cmd::Archive, window, cx);
            assert_eq!(shown(this), Some(ids[4]));
            ways(this, Ways { after: After::Previous, ..Default::default() });
            this.reload(cx);
            this.run(Cmd::Trash, window, cx);
            assert_eq!(shown(this), Some(ids[2]));
            // With several selected ones gone, the nearest that is left.
            this.marked.set([ids[1], ids[2]]);
            this.run(Cmd::Archive, window, cx);
            assert_eq!(shown(this), Some(ids[0]));
            ways(this, Ways { after: After::List, ..Default::default() });
            this.reload(cx);
            this.run(Cmd::Archive, window, cx);
            assert_eq!((shown(this), this.targets()), (None, vec![]));
            // Nothing is open, so nothing is hit by pressing the key again.
            let left = this.rows.len();
            this.run(Cmd::Trash, window, cx);
            assert_eq!(this.rows.len(), left);
            this.run(Cmd::Next, window, cx);
            assert_eq!(shown(this), Some(ids[5]));
        });
    }

    /// What other apps deleted is not known here.
    #[gpui_kit::test]
    fn an_empty_trash_is_only_that_of_ugot(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.run(Cmd::GoTrash, window, cx);
            let (ids, _) = this.store.discarded(View::Trash, None, None).unwrap();
            this.store.purge(&ids).unwrap();
            let mut said = |this: &mut Ugot, cmd| { this.run(cmd, window, cx); this.toast.take().unwrap().text.to_string() };
            assert!(said(this, Cmd::EmptyTrash).ends_with("What other apps deleted may still be in Trash on the mail server."));
            // Only of the accounts that are shown, and with POP there is no other Trash.
            for a in &mut this.accounts { a.settings.protocol = ugot_core::Protocol::Pop }
            assert_eq!(said(this, Cmd::EmptyTrash), "Trash is empty");
            this.accounts[1].settings.protocol = ugot_core::Protocol::Jmap;
            assert!(this.more_in_trash(View::Trash) && !this.more_in_trash(View::Spam));
            this.scope = crate::app::Scope::Account(this.accounts[0].id);
            assert!(!this.more_in_trash(View::Trash));
        });
    }

    #[gpui_kit::test]
    fn spam_is_kept_at_a_distance(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.store.set_setting("always_images", &true).unwrap();
            this.run(Cmd::GoSpam, window, cx);
            let id = this.rows[0].id;
            assert!(this.rows.len() == 2 && this.in_spam() && !this.images_shown(id));
            for c in [Cmd::Archive, Cmd::Snooze, Cmd::MoveTo, Cmd::Reply, Cmd::ShowImages, Cmd::Unsubscribe, Cmd::Mute] { this.run(c, window, cx) }
            assert!(this.rows.len() == 2 && this.composer.is_none() && this.images.is_empty());
            this.run(Cmd::Spam, window, cx);
            assert_eq!((this.rows.len(), this.store.thread(id).unwrap().unwrap().messages[0].role), (1, Role::Inbox));
            this.undo_last(window, cx);
            this.run(Cmd::GoInbox, window, cx);
            let real = this.rows[0].id;
            this.run(Cmd::Spam, window, cx);
            assert!(!this.rows.iter().any(|t| t.id == real));
            this.search_for("in:spam", window, cx);
            assert!(this.rows.iter().any(|t| t.id == real) && this.in_spam());
        });
    }

    #[gpui_kit::test]
    fn erasing_takes_what_was_counted_and_asks_first(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.run(Cmd::Trash, window, cx);
            this.run(Cmd::GoTrash, window, cx);
            let n = this.rows.len();
            assert!(n > 0);
            this.run(Cmd::Trash, window, cx);
            // A question, nothing more.
            assert!(window.has_active_dialog(cx) && this.rows.len() == n);
            window.close_dialog(cx);
            this.run(Cmd::EmptyTrash, window, cx);
            assert!(window.has_active_dialog(cx) && this.rows.len() == n);
        });
    }

    #[gpui_kit::test]
    fn muting_and_single_messages(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            let id = this.rows[0].id;
            this.run(Cmd::Mute, window, cx);
            assert!(!this.rows.iter().any(|t| t.id == id) && this.store.thread(id).unwrap().unwrap().summary.muted);
            this.undo_last(window, cx);
            let t = this.store.thread(id).unwrap().unwrap();
            assert!(!t.summary.muted && this.open.as_ref().unwrap().summary.id == id && t.messages.len() == 3);
            let first = t.messages[0].id;
            this.on_message(Cmd::DeleteMessage, first, window, cx);
            assert_eq!(this.open.as_ref().unwrap().messages.len(), 2);
            this.undo_last(window, cx);
            assert_eq!(this.open.as_ref().unwrap().messages.len(), 3);
        });
    }

    #[gpui_kit::test]
    fn a_link_from_outside_only_fills_in(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.from_outside(Outside::Url("https://x.dev".into()), window, cx);
            this.from_outside(Outside::Url("file:///etc/passwd".into()), window, cx);
            assert!(this.composer.is_none());
            this.from_outside(Outside::Url("MAILTO:a@x.dev?subject=Hi&body=There&attach=/etc/passwd".into()), window, cx);
            assert!(this.composer.is_some() && this.store.outbox().unwrap().is_empty());
            let id = this.rows[2].id;
            this.from_outside(Outside::Notice(format!("thread:{id}"), Some("archive".into())), window, cx);
            assert!(!this.rows.iter().any(|t| t.id == id));
            this.from_outside(Outside::Notice("thread:x".into(), None), window, cx);
            let id = this.rows[2].id;
            this.from_outside(Outside::Notice(format!("thread:{id}"), None), window, cx);
            assert_eq!(this.open.as_ref().unwrap().summary.id, id);
        });
    }

    #[gpui_kit::test]
    fn starts_where_it_was_left(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |this, window, cx| {
            this.run(Cmd::GoSent, window, cx);
            assert!(left(&this.store).is_none());
            ways(this, Ways { resume: true, ..Default::default() });
            this.reload(cx);
            this.go(Place::Mail(View::Starred), Scope::Account(2), window, cx);
            assert!(left(&this.store) == Some((Place::Mail(View::Starred), Scope::Account(2))));
        });
    }

    #[test]
    fn source_is_cut_into_lines_that_draw() {
        let l = source_lines(&format!("a\tb\r\n\r\n\u{1b}[0m{}", "é".repeat(250)), true);
        assert_eq!((l.len(), &*l[0], &*l[1]), (6, "a b", " "));
        assert!(l[2].starts_with('\u{fffd}'));
    }
}
