//! The window's state and everything that changes it. Drawing is in `views`.

use crate::commands::{Cmd, Do};
use crate::format;
use crate::selection::Selection;
use crate::services::Services;
use crate::views::arrange::Side;
use crate::views::ask::{Ask, AskEvent};
use crate::views::composer::{Composer, ComposerEvent};
use crate::views::connect::{Connect, ConnectEvent, Purpose};
use crate::views::phone::{Phone, PhoneEvent};
use crate::views::folders::For;
use crate::views::status::Status;
use crate::views::settings::{Settings, SettingsEvent, Tab};
use crate::web::{Clicked, FromPage, MailPage};
use ugot_core::actions::{Action as Act, Undo};
use ugot_core::*;
use ugot_core::{Result, Role, View};
use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Theme, VirtualListScrollHandle, WindowExt};
use gpui_kit::*;
use std::collections::HashSet;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place { Mail(View), /// One of the user's folders or labels.
    Folder(i64), Drafts, Outbox, /// Mail the user waits for an answer to.
    Reminders, Calendar }

/// Whose mail is shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Scope { All, Group(i64), Account(i64) }

#[derive(Clone)]
pub enum Undoable { Mail(Undo, Vec<i64>), Send(i64), /// Back to the time it had.
    Time(i64, i64), Groups(groups::Arrangement), /// Senders, and where their new mail went before.
    Blocked(Vec<(String, Option<Role>)>), /// The tab a sender had.
    Sorted(String, Option<Category>), /// An empty folder made.
    Folder(i64), /// An account, its name and its group.
    Account(groups::Arrangement, i64, String, String), /// A step the assistant prepared, by its number.
    Asked(u64, Box<Undoable>), /// An event as it was, and one just made.
    Event(ugot_core::calendar::changes::Back), /// What was filled into the form of a flight.
    Filled, /// The mail that answers an invitation, and what the answer did here.
    /// What was queued, and what it changed.
    Answer(i64, ugot_core::calendar::EventUndo) }

pub struct Toast { pub text: SharedString, pub undo: bool, pub bad: bool, /// A file just saved.
    pub show: Option<std::path::PathBuf>, /// What to do next, if the user likes.
    pub offers: Vec<(SharedString, crate::views::palette::Run)>, pub(crate) id: usize }

/// What a model says about the open conversation.
pub struct Summary { pub thread: i64, pub text: String, pub error: bool, pub done: bool, _task: Task<()> }

pub struct Ugot {
    pub services: Services,
    pub store: Store,
    pub focus: FocusHandle,
    pub accounts: Vec<Account>,
    pub groups: Vec<Group>,
    pub side: Side,
    pub unread: Vec<UnreadCount>,
    pub drafts: Vec<Draft>,
    pub outbox: Vec<OutboxItem>,
    /// Sent, but the copy is not in Sent yet.
    pub unfiled: Vec<ugot_mail::SentCopy>,
    pub waiting: Vec<Reminder>,
    pub folders: crate::views::folders::Folders,
    pub place: Place,
    pub scope: Scope,
    pub category: Option<Category>,
    /// Only unread mail is listed, and what was listed when it still was unread.
    pub only_unread: Option<HashSet<i64>>,
    /// Opened from elsewhere, and listed even if it does not belong here.
    pub(crate) pinned: Option<i64>,
    pub rows: Vec<ThreadSummary>,
    pub next: Option<Cursor>,
    pub at: usize,
    pub marked: Selection,
    pub open: Option<Thread>,
    /// Conversations whose remote images the user asked for, until the app quits.
    pub images: HashSet<i64>,
    pub scroll: UniformListScrollHandle,
    /// The same in a search, whose lines are not all of one height.
    pub found_scroll: VirtualListScrollHandle,
    pub tab_scroll: ScrollHandle,
    pub search: Entity<InputState>,
    pub query: String,
    pub page: Option<MailPage>,
    pub composer: Option<Entity<Composer>>,
    pub settings: Option<Entity<Settings>>,
    pub connect: Option<Entity<Connect>>,
    pub phone: Option<Entity<Phone>>,
    pub ask: Option<Entity<Ask>>,
    /// The Ask panel keeps its chat while it is hidden.
    pub asking: bool,
    pub summary: Option<Summary>,
    pub status: Status,
    pub update: Option<crate::updates::Update>,
    /// A newer build stands where this one was started from.
    #[cfg(target_os = "macos")]
    pub placed: Option<crate::placed::Placed>,
    pub toast: Option<Toast>,
    pub card: Option<crate::views::person::Shown>,
    pub blind: crate::views::person::Blind,
    pub daily: crate::views::daily::Daily,
    pub cal: crate::views::calendar::Cal,
    pub(crate) fresh: crate::fresh::Fresh,
    pub(crate) hunt: crate::views::search::Hunt,
    pub(crate) undo: Vec<(SharedString, Undoable)>,
    pub(crate) toasts: usize,
    /// Tells this window from others that show the same mail.
    pub(crate) me: u64,
    shown: Option<(i64, usize, bool, u64, u64)>,
    pub composer_sub: Option<Subscription>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Ugot {
    pub fn new(services: Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = services.store.clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Search all mail")));
        let (clicks, mut clicked) = futures::channel::mpsc::unbounded();
        let page = MailPage::new(clicks, window, cx);
        let subs = vec![
            cx.subscribe_in(&search, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => this.field_changed(window, cx),
                InputEvent::Focus => this.suggest(cx),
                InputEvent::Blur => this.no_ideas(cx),
                _ => {}
            }),
            cx.observe_global_in::<Theme>(window, |this, _, cx| { this.shown = None; this.render_page(cx); cx.notify(); }),
        ];
        let mut events = store.subscribe();
        let tasks = vec![
            cx.spawn_in(window, async move |this, cx| loop {
                use tokio::sync::broadcast::error::RecvError;
                let mut fresh = vec![];
                match events.recv().await { Ok(e) => fresh.push(e), Err(RecvError::Lagged(_)) => {}, Err(RecvError::Closed) => break }
                // A sync writes many messages in a row; draw once for all of them.
                cx.background_executor().timer(Duration::from_millis(40)).await;
                while let Ok(e) = events.try_recv() { fresh.push(e) }
                if this.update_in(cx, |this, window, cx| this.on_events(fresh, window, cx)).is_err() { break }
            }),
            cx.spawn_in(window, async move |this, cx| {
                let (mut seen, mut told) = (None, None);
                loop {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let Ok(store) = this.update(cx, |this, _| this.store.lane(ugot_core::store::Lane::Back)) else { break };
                    let (v, changed) = cx.background_spawn(async move {
                        let _ = store.wake_snoozed(now_ms());
                        (store.data_version().ok(), store.setting::<i64>(ugot_mcp::CHANGED).ok().flatten())
                    }).await;
                    let ok = this.update_in(cx, |this, window, cx| {
                        this.wake_reminders(cx);
                        // What waits for its turn, came while this window did not listen, or is from another time or process.
                        this.tell_refused(window, cx);
                        this.tick_calendar(cx);
                        // Another process, such as an AI client over MCP, wrote to the store.
                        if seen.is_some() && seen != v { this.on_events(vec![Event::Changed], window, cx) }
                        seen = v;
                        // An AI app changed mail: tell the servers now, not at the next check.
                        if told.is_some_and(|t| t != changed) { for a in &this.accounts { this.store.emit(Event::LocalChange { account_id: a.id }) } }
                        told = Some(changed);
                    });
                    if ok.is_err() { break }
                }
            }),
            cx.spawn_in(window, async move |this, cx| {
                while let Some(c) = clicked.next().await {
                    if this.update_in(cx, |this, window, cx| match c { FromPage::Link(c) => this.link_clicked(c, window, cx), FromPage::Menu(cmd, Some(id)) => this.on_message(cmd, id, window, cx), FromPage::Menu(cmd, None) => this.run(cmd, window, cx), FromPage::Found(at, of) => this.found(at, of, cx), #[cfg(not(target_os = "macos"))] FromPage::Gone(why) => { this.page = None; this.say(why, None, true, cx); cx.notify() } #[cfg(not(target_os = "macos"))] FromPage::Paper(e) => this.say(t!("It could not be printed: {e}"), None, true, cx) }).is_err() { break }
                }
            }),
            Self::follow_status(cx),
        ];
        let mut this = Self {
            side: Side::new(&store), cal: crate::views::calendar::Cal::new(&store), daily: crate::views::daily::Daily::new(&store), services, store, focus: cx.focus_handle(), accounts: vec![], groups: vec![], unread: vec![], drafts: vec![], outbox: vec![], unfiled: vec![], waiting: vec![], folders: Default::default(),
            place: Place::Mail(View::Inbox), scope: Scope::All, category: Some(Category::Primary), only_unread: None, pinned: None,
            rows: vec![], next: None, at: 0, marked: Selection::default(), open: None, images: HashSet::new(),
            scroll: UniformListScrollHandle::new(), found_scroll: VirtualListScrollHandle::new(), tab_scroll: ScrollHandle::new(), search, query: String::new(), page, composer: None,
            settings: None, connect: None, phone: None, ask: None, asking: false, summary: None, status: Status::default(), update: None, #[cfg(target_os = "macos")] placed: None, toast: None, card: None, blind: Default::default(), fresh: Default::default(), hunt: Default::default(), undo: vec![], toasts: 0, me: crate::views::told::window_id(), shown: None, composer_sub: None, _subs: subs, _tasks: tasks,
        };
        cx.on_app_quit(|this, _| { this.daily.close(); async {} }).detach();
        cx.on_release(|this, _| this.store.let_go_untold(this.me)).detach();
        cx.on_app_quit(|this, _| { this.store.let_go_untold(this.me); async {} }).detach();
        // Closing the window ends it here, so what is being written is kept first.
        #[cfg(not(target_os = "macos"))]
        {
            cx.on_app_quit(|this, cx| { if let Some(c) = this.composer.take() { c.update(cx, |c, cx| c.save(cx)); } async {} }).detach();
            cx.on_release(|this, cx| if let Some(c) = this.composer.take() { c.update(cx, |c, cx| c.save(cx)); }).detach();
        }
        if let Some((p, s)) = crate::views::daily::left(&this.store) { (this.place, this.scope) = (p, s) }
        this.reload(cx);
        this.show(false, window, cx);
        { let store = this.store.clone(); cx.background_spawn(async move { store.warm_up() }).detach(); }
        if this.accounts.is_empty() { this.connect_account(Purpose::Add, window, cx) }
        this
    }

    // ------------------------------------------------------------- loading

    fn on_events(&mut self, events: Vec<Event>, window: &mut Window, cx: &mut Context<Self>) {
        for e in &events {
            if let Event::Refused { .. } = e { self.tell_refused(window, cx) }
            if let Event::Alert { tag, title, text } = e {
                crate::notify::show(SystemNotification { tag: tag.clone().into(), title: title.clone().into(), body: text.clone().into(), actions: vec![] }, cx);
                if tag.starts_with("unsent:") { self.say(title.clone(), None, true, cx) }
            }
            self.notify(e, cx);
        }
        self.cal.stale = true;
        self.cal.changes += 1;
        self.refresh(window, cx);
        let services = self.services.clone();
        if let Some(s) = &self.settings { s.update(cx, |s, cx| s.refresh(services, cx)) }
    }

    pub(crate) fn check<T>(&mut self, r: Result<T>, cx: &mut Context<Self>) -> Option<T> {
        r.map_err(|e| self.say(e.to_string(), None, true, cx)).ok()
    }

    /// Another list, or the same one afresh.
    pub(crate) fn start_over(&mut self) {
        (self.at, self.rows, self.pinned) = (0, vec![], None);
        self.hunt.again();
        self.daily.resting = false;
        if let Some(k) = &mut self.only_unread { k.clear() }
    }

    /// Bring the reader in line with the list. `read` marks it as read, which
    /// only happens when the user went there, not when the list moved.
    pub fn show(&mut self, read: bool, _window: &mut Window, cx: &mut Context<Self>) {
        // Of those only on a server, none is a line of the list.
        if self.far_open() { self.daily.resting = true }
        let id = self.rows.get(self.at).map(|t| t.id).filter(|_| !self.daily.resting);
        self.open = id.and_then(|id| self.check(self.store.thread_in(id, self.lies(id)).and_then(|t| if t.is_some() { Ok(t) } else { self.store.thread(id) }), cx).flatten());
        self.turned();
        self.watch_files(cx);
        self.render_page(cx);
        self.ask_blind(cx);
        if let (true, Some(t)) = (read, &self.open) {
            if t.summary.unread {
                let id = t.summary.id;
                self.check(self.store.act(Act::MarkRead, &[id]), cx);
                self.patch(&[id], cx);
            }
        }
        cx.notify();
    }

    /// Opens a conversation from elsewhere. It becomes a line of the list, so that every command means this one.
    pub fn show_mail(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        self.close_far();
        self.pinned = Some(id);
        self.reload(cx);
        let Some(i) = self.rows.iter().position(|t| t.id == id) else { return self.say(t!("That conversation is gone"), None, true, cx) };
        self.at = i;
        self.daily.resting = false;
        self.scroll_to(i);
        self.focus.focus(window, cx);
        self.show(true, window, cx);
    }

    /// What the page shows is not what is open any more.
    pub(crate) fn clear_page(&mut self) { self.shown = None; self.daily.find = None; }
    pub fn render_page(&mut self, cx: &mut Context<Self>) {
        if self.render_far(cx) { return }
        let Some(t) = &self.open else { return };
        let images = self.images_shown(t.summary.id);
        let known = self.known();
        // Which messages, not only how many: one may have been deleted as another came.
        let key = Some((t.summary.id, t.messages.iter().fold(t.messages.len(), |h, m| h.wrapping_mul(31).wrapping_add(m.id as usize)), images, crate::theme::stamp(), self.headers_stamp(&known)));
        if self.shown == key { return }
        self.shown = key;
        self.daily.find = None;
        self.load_page(&t.messages, images, cx);
    }
    pub(crate) fn load_page(&self, messages: &[Message], images: bool, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let known = self.known();
        let c = cx.theme().colors;
        page.view.set_background(c.background, cx);
        use crate::theme::css;
        page.load(&crate::html::conversation(messages, images, &crate::html::Colors {
            text: css(c.foreground), muted: css(c.muted_foreground), border: css(c.border), accent: css(c.link), chip: css(c.muted),
        }, &crate::html::Around { accounts: &self.accounts, known: &known, unsure: &self.blind.unsure }));
        page.zoom(crate::theme::zoom());
    }

    pub fn images_shown(&self, thread: i64) -> bool {
        !self.in_spam() && (self.images.contains(&thread) || self.store.setting::<bool>("always_images").ok().flatten().unwrap_or(false))
    }

    // ------------------------------------------------------------ moving

    pub fn go(&mut self, place: Place, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        (self.place, self.scope) = (place, scope);
        // A folder belongs to one account; elsewhere there is only the inbox to show.
        if self.folder().is_some_and(|f| self.scope != Scope::Account(f.account_id)) { self.place = Place::Mail(View::Inbox) }
        if self.place == Place::Mail(View::Inbox) && self.category.is_none() { self.category = Some(Category::Primary) }
        self.leave_search(window, cx);
        self.placeholder(window, cx);
        self.remember_place();
        self.reset(window, cx);
    }
    pub fn set_category(&mut self, c: Category, window: &mut Window, cx: &mut Context<Self>) {
        self.category = Some(c);
        self.reset(window, cx);
    }
    pub(crate) fn to_top(&self) { self.scroll.scroll_to_item(0, ScrollStrategy::Top); self.found_scroll.scroll_to_item(0, ScrollStrategy::Top) }
    /// The same search or place, listed afresh.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_over();
        (self.settings, self.asking, self.status.open) = (None, false, false);
        self.put_away_composer(cx);
        self.marked.clear();
        self.to_top();
        self.focus.focus(window, cx);
        self.reload_list(cx);
        if let Some(i) = self.category.and_then(|c| self.tabs().iter().position(|t| *t == c)) { self.tab_scroll.scroll_to_item(i) }
        self.show(false, window, cx);
    }
    pub(crate) fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hunt.leave();
        self.query.clear();
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.placeholder(window, cx);
    }
    /// Back to the list the search was started from.
    pub(crate) fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_search(window, cx);
        (self.settings, self.asking, self.status.open) = (None, false, false);
        self.put_away_composer(cx);
        self.focus.focus(window, cx);
        if !self.back_to_list(window, cx) { self.reset(window, cx) }
    }
    /// As if typed in the search field.
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_empty() { self.keep_list() }
        self.hunt.leave();
        // From Trash, a command that looks for somebody's mail means all of it.
        self.hunt.anywhere = true;
        self.put_query(query, window, cx);
        self.reset(window, cx);
    }
    pub fn select(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.rows.get(i).map(|t| t.id) else { return };
        // Clicked in a list that is just being replaced: this conversation, wherever it is now.
        self.settle(window, cx);
        let i = if self.rows.get(i).is_some_and(|t| t.id == id) { i } else { match self.rows.iter().position(|t| t.id == id) { Some(i) => i, None => return } };
        self.close_far();
        self.at = i;
        self.daily.resting = false;
        self.marked.moved();
        self.scroll_to(i);
        self.remember_search();
        self.focus.focus(window, cx);
        (self.settings, self.asking, self.status.open) = (None, false, false);
        self.put_away_composer(cx);
        self.show(true, window, cx);
    }
    /// The tabs of the accounts shown.
    pub fn tabs(&self) -> Vec<Category> {
        let ids = self.ids(&self.scope);
        let here: Vec<&Account> = self.accounts.iter().filter(|a| ids.as_ref().is_none_or(|i| i.contains(&a.id))).collect();
        Category::ALL.iter().copied().filter(|c| *c == Category::Primary || here.iter().any(|a| a.tabs.contains(c))).collect()
    }
    /// The accounts in a scope; `None` for all.
    pub fn ids(&self, s: &Scope) -> Option<Vec<i64>> {
        match s {
            Scope::All => None,
            Scope::Group(g) => Some(self.accounts.iter().filter(|a| groups::is_inside(&self.groups, a.group_id, *g)).map(|a| a.id).collect()),
            Scope::Account(id) => Some(self.accounts.iter().filter(|a| a.id == *id).map(|a| a.id).collect()),
        }
    }
    /// What the sidebar lists under Accounts, in order, which is also what ⌘1 to ⌘9 mean. What is hidden in collapsed groups comes last.
    pub fn scopes(&self) -> Vec<(Scope, String)> {
        let mut out = vec![];
        if self.accounts.len() > 1 { out.push((Scope::All, t!("All accounts").to_string())) }
        let (seen, hidden): (Vec<_>, Vec<_>) = self.lines().into_iter().partition(|l| l.1);
        out.extend(seen.into_iter().chain(hidden).map(|(l, _)| match l.item {
            Item::Group(id) => (Scope::Group(id), groups::path(&self.groups, Some(id))),
            Item::Account(id) => (Scope::Account(id), self.accounts.iter().find(|a| a.id == id).map(|a| a.title().to_string()).unwrap_or_default()),
        }));
        out
    }
    pub fn unread_in(&self, scope: &Scope, category: Option<Category>) -> usize {
        let ids = self.ids(scope);
        self.unread.iter().filter(|u| ids.as_ref().is_none_or(|i| i.contains(&u.account_id)) && category.is_none_or(|c| c == u.category)).map(|u| u.count).sum()
    }

    // ------------------------------------------------------------ acting

    /// What a command acts on. Of a selection in a search that reaches from mail into Trash or Spam it is only the mail.
    pub fn targets(&self) -> Vec<i64> {
        let mut ids = self.picked();
        if !self.query.is_empty() { let view = self.seen_as(); ids.retain(|id| self.lies(*id) == view) }
        ids
    }
    pub(crate) fn picked(&self) -> Vec<i64> {
        if self.marked.is_empty() { self.rows.get(self.at).filter(|_| !self.daily.resting).map(|t| t.id).into_iter().collect() }
        else { self.marked.iter().collect() }
    }

    pub fn act(&mut self, action: Act, done: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.targets();
        if ids.is_empty() { return }
        let was = self.order();
        let Some(undo) = self.check(self.store.act(action, &ids), cx) else { return };
        let text = self.done(done, ids.len());
        self.marked.clear();
        self.pinned = self.pinned.filter(|p| !ids.contains(p));
        self.say(text, Some(Undoable::Mail(undo, ids.clone())), false, cx);
        self.patch(&ids, cx);
        self.move_on(was);
        self.show(false, window, cx);
    }

    /// What was done, to how many, and what of the selection was not touched.
    pub(crate) fn done(&self, done: &str, n: usize) -> String {
        let left = self.picked().len().saturating_sub(self.targets().len());
        let text = if n == 1 { done.to_string() } else { format!("{done} · {}", crate::words::conversations(n)) };
        if left == 0 { text } else { format!("{text}. {}", n!(left, "{n} in Trash or Spam was left alone", "{n} in Trash or Spam were left alone")) }
    }
    pub fn say(&mut self, text: impl Into<SharedString>, undo: Option<Undoable>, bad: bool, cx: &mut Context<Self>) {
        let text = text.into();
        // As long as it can be taken back.
        let stays = if bad { 12 } else if matches!(undo, Some(Undoable::Send(_))) { crate::views::later::undo_seconds(&self.store).max(8) } else { 8 };
        self.toasts += 1;
        let id = self.toasts;
        self.toast = Some(Toast { text: text.clone(), undo: undo.is_some(), bad, show: None, offers: vec![], id });
        if let Some(u) = undo {
            self.undo.push((text, u));
            if self.undo.len() > 50 { self.undo.remove(0); }
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(stays)).await;
            let _ = this.update(cx, |this, cx| if this.toast.as_ref().is_some_and(|t| t.id == id) { this.toast = None; cx.notify() });
        }).detach();
        cx.notify();
    }

    /// A line that stays longer, with what the user may want to do next.
    pub fn offer(&mut self, text: String, offers: Vec<(SharedString, crate::views::palette::Run)>, cx: &mut Context<Self>) {
        self.toasts += 1;
        let id = self.toasts;
        self.toast = Some(Toast { text: text.into(), undo: false, bad: false, show: None, offers, id });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(25)).await;
            let _ = this.update(cx, |this, cx| if this.toast.as_ref().is_some_and(|t| t.id == id) { this.toast = None; cx.notify() });
        }).detach();
        cx.notify();
    }

    pub fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, u)) = self.undo.pop() else { return self.say(t!("Nothing to undo"), None, false, cx) };
        self.undo_it(text, u, window, cx);
    }
    /// Whether it worked. If not, the user has been told why.
    pub(crate) fn undo_it(&mut self, text: SharedString, u: Undoable, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match u {
            Undoable::Asked(step, u) => {
                let done = self.undo_it(text, *u, window, cx);
                if let (true, Some(a)) = (done, &self.ask) { a.update(cx, |a, cx| a.undone(step, cx)) }
                return done
            }
            Undoable::Sorted(email, was) => {
                if self.check(self.store.set_sender_category(&email, was), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx)
            }
            Undoable::Folder(id) => {
                if self.check(self.store.delete_folder(id), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx)
            }
            Undoable::Account(a, id, label, group) => {
                if self.check(self.store.arrange(&a).and_then(|_| self.store.set_account_place(id, &label, &group)), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx)
            }
            Undoable::Mail(u, ids) => {
                if self.check(self.store.undo(&u), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx);
                self.reload_list(cx);
                if let Some(i) = self.rows.iter().position(|t| ids.contains(&t.id)) { (self.at, self.daily.resting) = (i, false) }
                self.show(false, window, cx);
                return true
            }
            // The form is closed since then: what was done before that.
            Undoable::Filled => { if !self.unfill_flight(window, cx) { self.undo_last(window, cx) } return true }
            Undoable::Event(back) => return self.undo_event(text, back, window, cx),
            Undoable::Groups(a) => {
                if self.check(self.store.arrange(&a), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx)
            }
            Undoable::Time(id, at) => {
                if self.check(self.store.reschedule(id, at), cx).is_none() { return false }
                self.say(t!("Undone: {text}"), None, false, cx)
            }
            Undoable::Blocked(were) => {
                for (email, to) in &were { if self.check(match to { Some(r) => self.store.block(email, *r), None => self.store.unblock(email) }, cx).is_none() { return false } }
                self.say(t!("Undone: {text}"), None, false, cx);
                return true
            }
            Undoable::Answer(id, u) => match self.check(ugot_core::calendar::changes::take_answer_back(&self.store, id, u), cx) {
                Some(true) => { self.cal.changes += 1; self.say(t!("Undone: {text}"), None, false, cx) }
                Some(false) => self.say(t!("Too late: it has already been sent"), None, true, cx),
                None => return false,
            },
            Undoable::Send(id) => match self.check(self.store.cancel_send(id), cx) {
                Some(Some(d)) => { self.toast = None; self.compose_kept(d, window, cx) }
                Some(None) => self.say(t!("Too late: it has already been sent"), None, true, cx),
                None => return false,
            },
        }
        self.reload(cx);
        self.show(false, window, cx);
        true
    }

    /// Selects from where the last selection began up to here. Nothing is opened or marked as read.
    pub fn mark_to(&mut self, i: usize, cx: &mut Context<Self>) {
        let order: Vec<i64> = self.rows.iter().map(|t| t.id).collect();
        self.marked.range(&order, self.at, i);
        cx.notify();
    }
    fn mark_step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order: Vec<i64> = self.rows.iter().map(|t| t.id).collect();
        let Some(i) = self.marked.step(&order, self.at, down) else { return };
        self.at = i;
        self.scroll_to(i);
        self.show(false, window, cx);
    }
    /// In a search that is the mail. What was found in Trash and Spam is not taken along, unless there is nothing else.
    fn mark_all(&mut self, cx: &mut Context<Self>) {
        let first = self.rows.first().map(|t| self.lies(t.id));
        let ids: Vec<i64> = self.rows.iter().map(|t| t.id).filter(|id| Some(self.lies(*id)) == first).collect();
        self.marked.set(ids);
        cx.notify();
    }
    /// Also what is not loaded yet.
    pub fn mark_everything(&mut self, cx: &mut Context<Self>) {
        if !self.query.is_empty() { return self.mark_all(cx) }
        let Some(q) = self.thread_query(0) else { return };
        if let Some(ids) = self.check(self.store.thread_ids(&q), cx) { self.marked.set(ids); self.fresh.epoch += 1; cx.notify() }
    }

    pub fn run(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        crate::timings::name(cmd);
        if !matches!(cmd, Cmd::Back | Cmd::Search | Cmd::Palette | Cmd::Filters | Cmd::Everywhere) { self.settle(window, cx) }
        if self.run_calendar(cmd, window, cx) || self.run_far(cmd, window, cx) || self.run_elsewhere(cmd, window, cx) { return }
        let one = self.rows.get(self.at).filter(|_| !self.daily.resting || !self.marked.is_empty()).cloned();
        match cmd {
            // Nothing is open: the next one is the one the list has come to.
            Cmd::Next | Cmd::Previous if self.daily.resting => self.select(self.at, window, cx),
            Cmd::PageDown if self.daily.chosen.is_some() => self.look(None, window, cx),
            Cmd::Next => self.select(self.at + 1, window, cx),
            Cmd::Previous => if self.at > 0 { self.select(self.at - 1, window, cx) },
            Cmd::NextUnread => match (self.at + 1..self.rows.len()).chain(0..self.at).find(|i| self.rows[*i].unread) {
                Some(i) => self.select(i, window, cx),
                None => self.say(t!("Nothing else is unread here"), None, false, cx),
            },
            Cmd::First => self.select(0, window, cx),
            Cmd::Last => self.select(self.rows.len().saturating_sub(1), window, cx),
            Cmd::Open => self.select(self.at, window, cx),
            Cmd::PageDown | Cmd::PageUp => if let Some(p) = &self.page { p.scroll(cmd == Cmd::PageDown) },
            Cmd::MarkDown => self.mark_step(true, window, cx),
            Cmd::MarkUp => self.mark_step(false, window, cx),
            Cmd::MarkAll => self.mark_all(cx),
            Cmd::Scope(n) => if let Some((s, _)) = self.scopes().into_iter().nth(n as usize) { self.go(self.place, s, window, cx) },
            Cmd::Sidebar => self.toggle_sidebar(cx),
            Cmd::NewGroup => self.new_group(None, None, window, cx),
            Cmd::Switch => crate::views::palette::switch(self, window, cx),
            Cmd::Shortcuts => crate::views::palette::shortcuts(window, cx),
            Cmd::NextTab | Cmd::PreviousTab => {
                if self.place != Place::Mail(View::Inbox) || !self.query.is_empty() { return }
                let tabs = self.tabs();
                let i = tabs.iter().position(|c| Some(*c) == self.category).unwrap_or(0);
                let i = if cmd == Cmd::NextTab { i + 1 } else { i + tabs.len() - 1 } % tabs.len();
                self.set_category(tabs[i], window, cx);
            }
            Cmd::Mark => if let Some(t) = one { self.marked.toggle(t.id); cx.notify() },
            Cmd::MarkRange => self.mark_to(self.at, cx),
            Cmd::Back => {
                if self.cancel_drag(window, cx) { return }
                if self.daily.find.is_some() { return self.close_find(window, cx) }
                if self.daily.chosen.take().is_some() { self.daily.look.close() }
                else if !self.marked.is_empty() { self.marked.clear() }
                else if !self.query.is_empty() { self.end_search(window, cx) }
                self.focus.focus(window, cx);
                cx.notify();
            }
            Cmd::Archive => self.act(Act::Archive, t!("Archived"), window, cx),
            Cmd::Trash => self.act(Act::Trash, t!("Deleted"), window, cx),
            Cmd::MoveToInbox => {
                // Out of the snoozed list as well as out of the other folders.
                let snoozed = self.place == Place::Mail(View::Snoozed);
                self.act(if snoozed { Act::Unsnooze } else { Act::MoveToInbox }, t!("Moved to inbox"), window, cx)
            }
            Cmd::ToggleRead => if let Some(t) = one {
                let unread = if self.marked.is_empty() { t.unread } else { self.rows.iter().any(|t| t.unread && self.marked.contains(t.id)) };
                if unread { self.act(Act::MarkRead, t!("Marked as read"), window, cx) } else { self.act(Act::MarkUnread, t!("Marked as unread"), window, cx) }
            },
            Cmd::MarkRead => self.act(Act::MarkRead, t!("Marked as read"), window, cx),
            Cmd::MarkUnread => self.act(Act::MarkUnread, t!("Marked as unread"), window, cx),
            Cmd::ToggleStar => if let Some(t) = one {
                let starred = if self.marked.is_empty() { t.starred } else { !self.rows.iter().any(|t| !t.starred && self.marked.contains(t.id)) };
                if starred { self.act(Act::Unstar, t!("Star removed"), window, cx) } else { self.act(Act::Star, t!("Starred"), window, cx) }
            },
            Cmd::Snooze => if one.is_some() { crate::views::palette::snooze(self, window, cx) },
            Cmd::Categorize => if one.is_some() { crate::views::palette::categorize(self, window, cx) },
            Cmd::MoveTo => self.choose_folder(For::Move, window, cx),
            Cmd::Label => self.choose_folder(For::Label, window, cx),
            Cmd::GoFolder => self.choose_folder(For::Go, window, cx),
            Cmd::NewFolder => self.new_folder(window, cx),
            Cmd::Undo => self.undo_last(window, cx),
            Cmd::Compose => {
                self.compose(Draft { account_id: self.account_here(), ..Default::default() }, window, cx)
            }
            Cmd::Reply | Cmd::ReplyAll | Cmd::Forward => if let Some(d) = self.answer(cmd) {
                // Someone answering has read it, also when it opened by itself.
                self.show(true, window, cx);
                self.compose(d, window, cx)
            },
            Cmd::Person | Cmd::Details | Cmd::CopySender | Cmd::CopyPeople | Cmd::CopySubject => self.run_person(cmd, window, cx),
            Cmd::Search => self.search.update(cx, |s, cx| s.focus(window, cx)),
            Cmd::Filters => self.toggle_filters(window, cx),
            Cmd::Everywhere => self.search_everywhere(window, cx),
            Cmd::AskServers => self.ask_servers(window, cx),
            Cmd::Unread => {
                self.only_unread = if self.only_unread.is_some() { None } else { Some(HashSet::new()) };
                self.reset(window, cx)
            }
            Cmd::Palette => crate::views::palette::open(self, window, cx),
            Cmd::ShowImages => if let Some(t) = &self.open {
                self.images.insert(t.summary.id);
                self.render_page(cx);
                cx.notify();
            },
            Cmd::Refresh => {
                if let Some(k) = &mut self.only_unread { k.clear(); self.rows.clear(); self.reload(cx); self.show(false, window, cx) }
                self.try_everything(cx)
            }
            Cmd::Summarize => self.summarize(cx),
            Cmd::Ask => self.toggle_ask(window, cx),
            Cmd::Settings => self.open_settings(Tab::Accounts, window, cx),
            Cmd::Status => self.open_status(window, cx),
            Cmd::Update => self.ask_for_update(cx),
            Cmd::GoInbox => self.go(Place::Mail(View::Inbox), self.scope.clone(), window, cx),
            Cmd::GoStarred => self.go(Place::Mail(View::Starred), self.scope.clone(), window, cx),
            Cmd::GoSnoozed => self.go(Place::Mail(View::Snoozed), self.scope.clone(), window, cx),
            Cmd::GoSent => self.go(Place::Mail(View::Sent), self.scope.clone(), window, cx),
            Cmd::GoArchive => self.go(Place::Mail(View::Archive), self.scope.clone(), window, cx),
            Cmd::GoTrash => self.go(Place::Mail(View::Trash), self.scope.clone(), window, cx),
            Cmd::GoDrafts => self.go(Place::Drafts, self.scope.clone(), window, cx),
            Cmd::ToggleTheme => { let dark = crate::theme::dark_now(cx); crate::theme::change(cx, |l| l.mode = Some(!dark)) }
            Cmd::Larger => crate::theme::change(cx, |l| l.size += 10),
            Cmd::Smaller => crate::theme::change(cx, |l| l.size -= 10),
            Cmd::NormalSize => crate::theme::change(cx, |l| l.size = 100),
            _ => self.run_daily(cmd, window, cx),
        }
    }

    // ------------------------------------------------------------ writing

    pub fn account_here(&self) -> i64 { self.ids(&self.scope).and_then(|i| i.first().copied()).or(self.accounts.first().map(|a| a.id)).unwrap_or(0) }

    /// A reply goes to where the sender asked for replies, never back to yourself.
    fn answer(&self, cmd: Cmd) -> Option<Draft> {
        let t = self.open.as_ref()?;
        self.answer_to(cmd, t.messages.iter().rev().find(|m| m.role != Role::Trash).or(t.messages.last())?)
    }
    pub(crate) fn answer_to(&self, cmd: Cmd, m: &Message) -> Option<Draft> {
        let me = |e: &str| self.accounts.iter().any(|a| a.email.eq_ignore_ascii_case(e));
        let mut d = Draft { account_id: m.account_id, source_id: Some(m.id), mode: ReplyMode::Reply, subject: format::prefixed(t!("Re:"), &m.subject), ..Default::default() };
        if cmd == Cmd::Forward {
            return Some(Draft { mode: ReplyMode::Forward, subject: format::prefixed(t!("Fwd:"), &m.subject), ..d });
        }
        let mine = me(&m.from.email);
        d.to = if mine { m.to.iter().map(|a| a.email.clone()).collect() }
            else if m.reply_to.is_empty() { vec![m.from.email.clone()] }
            else { m.reply_to.iter().map(|a| a.email.clone()).collect() };
        if cmd == Cmd::ReplyAll {
            let others = m.to.iter().filter(|_| !mine).chain(&m.cc).map(|a| a.email.clone());
            for e in others { if !me(&e) && !d.to.iter().chain(&d.cc).any(|x| x.eq_ignore_ascii_case(&e)) { d.cc.push(e) } }
        }
        Some(d)
    }

    /// Something else needs the space: keep what was typed as a draft.
    pub fn put_away_composer(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.composer.take() else { return };
        self.composer_sub = None;
        if c.update(cx, |c, cx| c.save(cx)) { self.say(t!("Draft saved"), None, false, cx) }
    }

    pub fn compose(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.accounts.is_empty() { return self.say(t!("Add an account first"), None, true, cx) }
        self.put_away_composer(cx);
        let (store, accounts, assistant) = (self.store.clone(), self.accounts.clone(), self.services.assistant.clone());
        let c = cx.new(|cx| Composer::new(draft, store, accounts, assistant, window, cx));
        let sub = cx.subscribe_in(&c, window, |this, c, e: &ComposerEvent, window, cx| {
            this.composer = None;
            match e {
                ComposerEvent::Queued { id, send_at, later, archive } => {
                    // Its own step in the history, below the sending.
                    if let Some(t) = archive { if let Some(u) = this.check(this.store.act(Act::Archive, &[*t]), cx) { this.undo.push((t!("Archived").into(), Undoable::Mail(u, vec![*t]))) } }
                    let text = if *later { { let them = this.store.outbox().ok().and_then(|o| o.into_iter().find(|o| o.id == *id)).and_then(|o| this.for_them(&o.draft.to, *send_at)); t!("Will be sent {}{}", format::future_date(*send_at, now_ms()), them.map_or(String::new(), |t| format!(" · {t}"))) } } else if archive.is_some() { t!("Message sent, conversation archived").into() } else { t!("Message sent").into() };
                    let held = this.store.outgoing().ok().and_then(|o| o.into_iter().find(|o| o.id == *id)).and_then(|o| this.held_up(o.account_id)).filter(|_| !*later);
                    let text = held.map_or(text, Into::into);
                    // Off means that it has gone, so there is nothing to offer.
                    this.say(text, (*later || crate::views::later::undo_seconds(&this.store) > 0).then_some(Undoable::Send(*id)), false, cx)
                }
                ComposerEvent::Ask(cmd) => { this.composer = Some(c.clone()); return this.run(*cmd, window, cx) }
                ComposerEvent::Closed { saved: true } => this.say(t!("Draft saved"), None, false, cx),
                ComposerEvent::Closed { saved: false } => {}
            }
            this.focus.focus(window, cx);
            this.reload(cx);
        });
        self.composer_sub = Some(sub);
        self.composer = Some(c);
        cx.notify();
    }

    /// For a text that is nowhere else, such as one taken back from the outbox. Closed at once, it is still in Drafts, and the user is told.
    pub(crate) fn compose_kept(&mut self, mut d: Draft, window: &mut Window, cx: &mut Context<Self>) {
        if d.id == 0 { if let Some(id) = self.check(self.store.save_draft(&d), cx) { d.id = id } }
        self.compose(d, window, cx);
        if let Some(c) = &self.composer { c.update(cx, |c, _| c.keep()) }
    }

    pub fn link_clicked(&mut self, c: Clicked, window: &mut Window, cx: &mut Context<Self>) {
        let lower = c.url.to_ascii_lowercase();
        if let (true, Some(rest)) = (c.ours, c.url.strip_prefix("ugot-person:")) { return self.person_clicked(rest, window, cx) }
        if self.in_spam() { return self.say(t!("Links and files are off in Spam. If you trust this message, choose Not spam"), None, false, cx) }
        if let (true, Some(rest)) = (c.ours, c.url.strip_prefix("ugot-file:")) {
            self.file_clicked(rest, window, cx)
        } else if lower.starts_with("https://") || lower.starts_with("http://") {
            cx.open_url(&c.url);
        } else if lower.starts_with("mailto:") {
            self.mailto(&c.url, window, cx);
        }
    }
    /// Only fills in a new message. The user sees all of it, and sends it or not.
    pub(crate) fn mailto(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let account_id = self.open.as_ref().map(|t| t.summary.account_id).or(self.accounts.first().map(|a| a.id)).unwrap_or(0);
        let m = crate::format::mailto(url);
        self.compose(Draft { account_id, to: m.to, cc: m.cc, subject: m.subject, body: m.body, ..Default::default() }, window, cx);
    }

    // ------------------------------------------------------ side panels

    pub fn open_settings(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away_composer(cx);
        let services = self.services.clone();
        let s = cx.new(|cx| Settings::new(services, tab, window, cx));
        cx.subscribe_in(&s, window, |this, _, e: &SettingsEvent, window, cx| match e {
            SettingsEvent::Calendar => this.new_habits(cx),
            SettingsEvent::Close => { this.settings = None; this.shown = None; this.focus.focus(window, cx); this.reload(cx); this.show(false, window, cx) }
            SettingsEvent::Update => this.ask_for_update(cx),
            SettingsEvent::Say(t) => this.say(t.clone(), None, false, cx),
            SettingsEvent::Status => this.open_status(window, cx),
            SettingsEvent::Connect(p) => this.connect_account(p.clone(), window, cx),
            SettingsEvent::Phone => this.set_up_phone(window, cx),
        }).detach();
        self.settings = Some(s);
        cx.notify();
    }

    pub fn connect_account(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away_composer(cx);
        let services = self.services.clone();
        let c = cx.new(|cx| Connect::new(services, purpose, window, cx));
        cx.subscribe_in(&c, window, |this, _, e: &ConnectEvent, window, cx| match e {
            ConnectEvent::Close => { this.connect = None; this.shown = None; this.focus.focus(window, cx); this.reload(cx); this.show(false, window, cx) }
            ConnectEvent::RestartEngine => {
                if let Err(e) = this.services.restart_engine() { this.say(e, None, true, cx) }
                let services = this.services.clone();
                if let Some(c) = &this.connect { c.update(cx, |c, cx| c.refresh(services, cx)) }
            }
        }).detach();
        self.connect = Some(c);
        cx.notify();
    }

    pub fn set_up_phone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away_composer(cx);
        let services = self.services.clone();
        let p = cx.new(|cx| Phone::new(services, window, cx));
        cx.subscribe_in(&p, window, |this, _, e: &PhoneEvent, window, cx| {
            this.phone = None;
            match e { PhoneEvent::Close => { this.focus.focus(window, cx); cx.notify() } PhoneEvent::Connect(p) => this.connect_account(p.clone(), window, cx) }
        }).detach();
        self.phone = Some(p);
        cx.notify();
    }

    fn toggle_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(assistant) = self.services.assistant.clone() else { return };
        if self.asking && self.settings.is_none() && self.composer.is_none() { self.asking = false; self.focus.focus(window, cx); return cx.notify() }
        if self.ask.is_none() {
            let store = self.store.clone();
            let a = cx.new(|cx| Ask::new(store, assistant, window, cx));
            cx.subscribe_in(&a, window, |this, _, e: &AskEvent, window, cx| match e {
                AskEvent::Close => { this.asking = false; this.focus.focus(window, cx); cx.notify() }
                AskEvent::Settings => this.open_settings(Tab::Ai, window, cx),
                AskEvent::Open(id) => {
                    this.asking = false;
                    this.show_mail(*id, window, cx);
                }
                AskEvent::Do(steps) => this.carry_out(steps, window, cx),
                AskEvent::Undo(step) => this.undo_step(*step, window, cx),
            }).detach();
            self.ask = Some(a);
        }
        (self.asking, self.settings, self.status.open) = (true, None, false);
        self.put_away_composer(cx);
        if let Some(a) = &self.ask { a.update(cx, |a, cx| a.focus(window, cx)) }
        cx.notify();
    }

    fn summarize(&mut self, cx: &mut Context<Self>) {
        let (Some(ai), Some(thread)) = (self.services.assistant.clone(), self.open.as_ref().map(|t| t.summary.id)) else { return };
        let mut reply = ai.summarize(thread);
        let task = cx.spawn(async move |this, cx| {
            while let Some(chunk) = reply.next().await {
                let ok = this.update(cx, |this, cx| {
                    let Some(s) = this.summary.as_mut().filter(|s| s.thread == thread) else { return false };
                    match chunk {
                        Ok(ugot_ai::Chunk::Text(t)) => s.text.push_str(&t),
                        Ok(_) => {}
                        Err(e) => (s.text, s.error) = (e.to_string(), true),
                    }
                    cx.notify();
                    true
                });
                if !ok.unwrap_or(false) { return }
            }
            let _ = this.update(cx, |this, cx| { if let Some(s) = this.summary.as_mut().filter(|s| s.thread == thread) { s.done = true } cx.notify() });
        });
        self.summary = Some(Summary { thread, text: String::new(), error: false, done: false, _task: task });
        cx.notify();
    }
}

impl Focusable for Ugot { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

impl Ugot {
    pub fn on_do(&mut self, a: &Do, window: &mut Window, cx: &mut Context<Self>) {
        // Keys that reach us from under an open dialog are not meant for the list.
        if window.has_active_dialog(cx) { return }
        self.run(a.0, window, cx)
    }
    pub fn on_entry(&mut self, a: &crate::keys::DoEntry, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) { return }
        crate::views::entries::run(self, &a.0, window, cx)
    }
    /// Once, for those who do not know it yet.
    pub fn tell_palette(&mut self, cx: &mut Context<Self>) {
        const TOLD: &str = "told_palette";
        if self.accounts.is_empty() || self.toast.is_some() || self.store.setting(TOLD).ok().flatten() == Some(true) { return }
        let key = crate::commands::key_label(Cmd::Palette);
        if key.is_empty() { return }
        let _ = self.store.set_setting(TOLD, &true);
        self.say(t!("Press {key} to do anything in Ugot by typing its name"), None, false, cx)
    }
}

#[cfg(test)]
mod pinned {
    use super::*;
    use core::prelude::v1::test;
    #[gpui_kit::test]
    fn commands_mean_the_mail_opened_from_elsewhere(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        let other = store.threads(&ThreadQuery { category: Some(Category::Promotions), ..ThreadQuery::new(View::Inbox) }).unwrap().threads[0].id;
        let (services, _) = Services::start(store.clone(), std::sync::Arc::new(MemorySecrets::default()), true);
        let (v, cx) = cx.add_window_view(|window, cx| Ugot::new(services, window, cx));
        v.update_in(cx, |this, window, cx| {
            assert!(!this.rows.iter().any(|t| t.id == other));
            this.show_mail(other, window, cx);
            assert_eq!((this.targets(), this.open.as_ref().unwrap().summary.id), (vec![other], other));
            // New mail coming in does not swap it for another.
            this.on_events(vec![], window, cx);
            assert_eq!((this.targets(), this.open.as_ref().unwrap().summary.id), (vec![other], other));
            this.act(Act::Trash, "Deleted", window, cx);
            // The list may have grown by a line, but this one is gone from it.
            assert!(!this.rows.iter().any(|t| t.id == other));
            assert!(!this.targets().contains(&other));
        });
    }
}
