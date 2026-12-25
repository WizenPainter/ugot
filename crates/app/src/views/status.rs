//! What the window shows of getting and sending mail: the line at the bottom of
//! the sidebar, the banner over the list and the panel with everything.

use super::tint;
use crate::app::{Ugot, Place};
use crate::status::{self, Facts, Known, Level};
use crate::theme::px;
use crate::views::connect::Purpose;
use ugot_core::{health::{Incident, Outgoing, State}, *};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ugot_core::View;
use gpui_kit::Role;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Default)]
pub struct Status {
    pub known: Known,
    pub open: bool,
    facts: HashMap<i64, Facts>,
    history: Vec<Incident>,
    /// The words as last drawn, which change with time alone.
    said: String,
    /// Closed by the user, until something else is wrong.
    hidden: Option<String>,
    scroll: ScrollHandle,
}

fn color(l: Level, cx: &App) -> Hsla { let c = cx.theme().colors; match l { Level::Fine => c.success, Level::Working => c.muted_foreground, Level::Trouble => c.warning, Level::Act => c.danger } }

impl Ugot {
    /// With the mail, whenever something changed.
    pub fn load_status(&mut self) {
        let s = &self.store;
        self.status.known = Known { health: self.accounts.iter().map(|a| (a.id, s.health(a.id))).collect(), network: s.network(), out: s.outgoing().unwrap_or_default() };
        if !self.status.open { return }
        self.status.facts = self.accounts.iter().map(|a| (a.id, Facts { received: s.last_received(a.id).ok().flatten(), changes: if a.settings.protocol == Protocol::Pop { 0 } else { s.waiting_changes(a.id).unwrap_or(0) } })).collect();
        self.status.history = s.incidents();
    }

    /// "1 min ago" and "in 40 s" go on by themselves; so does an answer that changed nothing.
    pub fn follow_status(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let ok = this.update(cx, |this, cx| {
                if this.services.demo { crate::demo::breathe(&this.store, &this.accounts) }
                this.load_status();
                let now = now_ms();
                let said = format!("{:?} {:?} {:?}", this.status.known.lines(&this.accounts, now), this.accounts.iter().map(|a| this.status.known.problem(a, now)).collect::<Vec<_>>(), this.banner_now(now));
                if said != this.status.said || this.status.open { this.status.said = said; cx.notify() }
            });
            if ok.is_err() { break }
        })
    }

    pub fn open_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.put_away_composer(cx);
        (self.settings, self.asking, self.status.open) = (None, false, true);
        self.load_status();
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn close_status(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.status.open = false; self.focus.focus(window, cx); self.show(false, window, cx) }

    /// A system notification about sending or receiving. False when it is about something else.
    pub fn alert_clicked(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if tag.starts_with("status:") { self.open_status(window, cx) }
        else if tag == "reminders" { self.go(Place::Reminders, crate::app::Scope::All, window, cx) }
        else if tag.starts_with("unsent:") { self.open_outbox(window, cx) }
        else { return false }
        true
    }
    pub(super) fn open_outbox(&mut self, window: &mut Window, cx: &mut Context<Self>) { let to = if self.outbox.is_empty() { Place::Mail(View::Sent) } else { Place::Outbox }; self.go(to, self.scope.clone(), window, cx) }

    /// One account, or all of them.
    pub fn check_now(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.accounts.iter().map(|a| a.id).filter(|a| id.is_none_or(|i| i == *a)).collect();
        for id in ids { match &self.services.engine { Some(e) => e.check(id), None => crate::demo::heal(&self.store, id) } }
        self.load_status();
        cx.notify();
    }

    /// Why a message that was just queued does not leave yet.
    pub fn held_up(&self, account: i64) -> Option<&'static str> {
        let h = self.status.known.of(account);
        if self.status.known.is_offline(&self.accounts).is_some() { Some(t!("You are offline. It is sent when you are back")) } else if h.sending.trouble.is_some() { Some(t!("It waits in the outbox: sending does not work right now")) } else { None }
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn status_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let all = self.status.known.lines(&self.accounts, now_ms());
        let (level, text) = all.first()?.clone();
        let (c, rail) = (cx.theme().colors, self.side.rail);
        let hint = all.iter().map(|l| l.1.clone()).collect::<Vec<_>>().join("\n");
        let dot = div().flex_none().size(px(if rail { 9. } else { 7. })).rounded_full().bg(color(level, cx));
        Some(h_flex().id("sync-status").role(Role::Button).aria_label(t!("Sync status: {text}")).aria_selected(self.status.open).min_h(px(28.)).flex_none().px_2().py_1().gap_2().rounded_md().cursor_pointer().text_xs()
            .when(self.status.open, |d| d.bg(c.sidebar_accent)).hover(|s| s.bg(c.sidebar_accent))
            .map(|d| if rail { d.justify_center().px_0().child(dot).tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx)) } else {
                // The dot is as wide as the icons below it, so that the words line up.
                d.child(div().flex_none().w(px(16.)).flex().justify_center().child(dot)).child(div().flex_1().min_w_0().line_clamp(2).text_ellipsis().text_color(if level >= Level::Trouble { c.sidebar_foreground } else { c.muted_foreground }).child(text))
                    .when(all.len() > 1, |d| d.tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx)))
            })
            .on_click(cx.listener(|this, _, window, cx| if this.status.open { this.close_status(window, cx) } else { this.open_status(window, cx) }))
            .test_support())
    }

    /// For the account's own line in the sidebar.
    pub(super) fn account_problem(&self, a: &Account) -> Option<(Level, String)> { self.status.known.problem(a, now_ms()) }
    pub(super) fn level_color(l: Level, cx: &App) -> Hsla { color(l, cx) }
    /// What a click on that problem does.
    pub(super) fn mend(&mut self, a: Account, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.known.of(a.id).receiving.state == State::SignIn { self.connect_account(Purpose::SignIn(a), window, cx) } else { self.open_status(window, cx) }
    }

    fn banner_now(&self, now: i64) -> Option<(Level, String, Option<i64>)> {
        let ids = self.ids(&self.scope);
        let shown: Vec<&Account> = self.accounts.iter().filter(|a| ids.as_ref().is_none_or(|i| i.contains(&a.id))).collect();
        let b = if matches!(self.place, Place::Mail(_) | Place::Folder(_)) || !self.query.is_empty() { self.status.known.banner(&shown, &self.accounts, self.services.lasts, now) } else { None };
        b.filter(|b| self.status.hidden.as_ref() != Some(&b.1))
    }
    pub(super) fn banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (level, text, sign_in) = self.banner_now(now_ms())?;
        let (c, tone, hide) = (cx.theme().colors, color(level, cx), text.clone());
        let sign_in = sign_in.and_then(|id| self.accounts.iter().find(|a| a.id == id).cloned());
        Some(v_flex().id("sync-banner").role(Role::Alert).aria_label(text.clone()).flex_none().px_3().py_2().gap_1().border_b_1().border_color(c.border).bg(tone.opacity(0.1)).text_size(px(12.5))
            .child(h_flex().items_start().gap_2().child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::CircleAlert).small().text_color(tone))).child(div().flex_1().min_w_0().child(text))
                .child(Button::new("banner-hide").ghost().xsmall().icon(IconName::X).tooltip(t!("Hide")).accessibility_label(t!("Hide this notice")).on_click(cx.listener(move |this, _, _, cx| { this.status.hidden = Some(hide.clone()); cx.notify() }))))
            .child(h_flex().pl(px(24.)).gap_2()
                .child(match sign_in {
                    Some(a) => Button::new("banner-sign-in").xsmall().primary().label(t!("Sign in")).on_click(cx.listener(move |this, _, window, cx| this.connect_account(Purpose::SignIn(a.clone()), window, cx))),
                    None => Button::new("banner-try").xsmall().outline().label(t!("Try now")).on_click(cx.listener(|this, _, _, cx| this.check_now(None, cx))),
                })
                .child(Button::new("banner-details").xsmall().ghost().label(t!("Details")).on_click(cx.listener(|this, _, window, cx| this.open_status(window, cx)))))
            .test_support())
    }

    pub(super) fn status_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, now) = (cx.theme().colors, now_ms());
        let known = &self.status.known;
        let network = known.network.map(|n| t!("{} is {} since {}", crate::words::here_big(), if n.online { t!("online") } else { t!("offline") }, status::at(n.since, now)));
        v_flex().size_full().key_context("Mail")
            .child(h_flex().h(px(52.)).flex_none().px_6().gap_2().map(crate::window::strip)
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t!("Sync status")))
                .child(Button::new("status-report").ghost().small().label(t!("Copy report")).tooltip(t!("Servers, states and times. No addresses, passwords or mail")).on_click(cx.listener(|this, _, _, cx| {
                    let text = status::report(&this.status.known, &this.accounts, &this.status.facts, &this.status.history, now_ms());
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    this.say(t!("Report copied"), None, false, cx)
                })))
                .child(Button::new("status-all").small().icon(IconName::RefreshCw).label(t!("Check all")).on_click(cx.listener(|this, _, _, cx| this.check_now(None, cx))))
                .child(Button::new("close-status").ghost().small().icon(IconName::X).tooltip(t!("Close")).accessibility_label(t!("Close")).on_click(cx.listener(|this, _, window, cx| this.close_status(window, cx)))))
            .child(div().id("status-body").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.status.scroll).child(v_flex().px_6().pb_6().max_w(px(640.)).gap_4()
                .children(network.map(|n| div().text_color(c.muted_foreground).child(n)))
                .children(self.accounts.iter().map(|a| self.status_of(a, now, cx)))
                .child(v_flex().gap_2().child(div().font_weight(FontWeight::MEDIUM).child(t!("Recent")))
                    .when(self.status.history.is_empty(), |d| d.child(div().text_color(c.muted_foreground).child(t!("No problems so far"))))
                    .children(self.status.history.iter().take(40).enumerate().map(|(i, x)| {
                        let tone = color(match x.state { State::Ok | State::Fetching => Level::Fine, State::SignIn => Level::Act, _ => Level::Trouble }, cx);
                        h_flex().id(("incident", i)).items_start().gap_2().text_size(px(12.5))
                            .child(div().flex_none().w(px(84.)).text_color(c.muted_foreground).child(status::at(x.at, now))).child(div().flex_none().mt(px(6.)).size(px(7.)).rounded_full().bg(tone))
                            .child(v_flex().flex_1().min_w_0().child(status::incident(x, &self.accounts)).children(x.detail.clone().map(|d| div().text_xs().text_color(c.muted_foreground).child(d))))
                    })))))
    }

    fn status_of(&self, a: &Account, now: i64, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, id, h) = (cx.theme().colors, a.id, self.status.known.of(a.id));
        let facts = self.status.facts.get(&id).copied().unwrap_or_default();
        let (failed, waiting): (Vec<&Outgoing>, Vec<&Outgoing>) = self.status.known.out.iter().filter(|o| o.account_id == id).partition(|o| o.status == SendStatus::Failed);
        let out = match (waiting.len(), failed.len()) { (0, 0) => t!("None").to_string(), (n, 0) => n.to_string(), (n, f) => t!("{n}, and {f} not sent") };
        let offline = self.status.known.is_offline(&self.accounts);
        let when = |t: Option<i64>| t.map_or(t!("Not yet").to_string(), |t| status::at(t, now));
        let row = |label: &'static str| h_flex().items_start().gap_2().child(div().flex_none().w(px(150.)).text_color(c.muted_foreground).child(label));
        let lane = |label: &'static str, l: &health::Lane, sending: bool| {
            // What worked an hour ago says nothing while there is no network.
            let (level, text) = match offline { Some(t) if sending => (Level::Trouble, t!("{} is offline since {}", crate::words::here_big(), status::at(t, now))), _ => status::lane(l, &h, sending, now) };
            row(label).child(div().flex_none().mt(px(6.)).size(px(7.)).rounded_full().bg(color(level, cx)))
                .child(v_flex().flex_1().min_w_0().child(text).children(l.detail.clone().map(|d| div().text_xs().text_color(c.muted_foreground).child(d))))
        };
        let refused = [&h.receiving, &h.sending].iter().any(|l| l.state == State::SignIn);
        let (sign, servers) = (a.clone(), a.clone());
        v_flex().id(("status-of", id as usize)).gap_2().pb_4().border_b_1().border_color(c.border).text_size(px(13.))
            .child(h_flex().flex_wrap().gap_2().child(div().flex_none().size(px(9.)).rounded_full().bg(tint(id))).child(div().flex_1().min_w(px(120.)).truncate().font_weight(FontWeight::MEDIUM).child(a.title().to_string()))
                .when(!failed.is_empty() || !waiting.is_empty(), |d| d.child(Button::new(("status-outbox", id as usize)).small().ghost().label(t!("Open outbox")).on_click(cx.listener(|this, _, window, cx| this.open_outbox(window, cx)))))
                .when(a.auth == AuthKind::Password, |d| d.child(Button::new(("status-servers", id as usize)).small().ghost().label(t!("Servers")).on_click(cx.listener(move |this, _, window, cx| this.connect_account(Purpose::Servers(servers.clone()), window, cx)))))
                .child(Button::new(("status-check", id as usize)).small().outline().label(t!("Check now")).accessibility_label(t!("Check {} now", a.title())).on_click(cx.listener(move |this, _, _, cx| this.check_now(Some(id), cx))))
                .when(refused, |d| d.child(Button::new(("status-sign", id as usize)).small().primary().label(t!("Sign in")).on_click(cx.listener(move |this, _, window, cx| this.connect_account(Purpose::SignIn(sign.clone()), window, cx))))))
            .child(lane(t!("Receiving"), &h.receiving, false))
            .child(lane(t!("Sending"), &h.sending, true))
            .child(row(t!("Last mail received")).child(when(facts.received)))
            .child(row(t!("Last mail sent")).child(when(h.sent_at)))
            .when(a.settings.protocol != Protocol::Pop, |d| d.child(row(t!("Changes not yet there")).child(if facts.changes == 0 { t!("None").to_string() } else { facts.changes.to_string() })))
            .child(row(t!("Messages waiting")).child(div().when(!failed.is_empty(), |d| d.text_color(c.danger)).child(out)))
    }

    // ------------------------------------------------------------- outbox

    pub(super) fn send_again(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Err(e) = self.store.send_again(id) { self.say(e.to_string(), None, true, cx) }
        self.reload(cx)
    }
    /// Not sent, but not lost either.
    pub(super) fn cancel_waiting(&mut self, id: i64, cx: &mut Context<Self>) {
        match self.store.cancel_send(id).and_then(|d| d.map(|d| self.store.save_draft(&d)).transpose()) {
            Ok(Some(_)) => self.say(t!("Not sent. It is in Drafts"), None, false, cx),
            Ok(None) => self.say(t!("Too late: it has already been sent"), None, true, cx),
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
        self.reload(cx)
    }
    /// What the outbox says about a message, whether that is a problem, and the server's own words.
    pub(super) fn sending_state(&self, o: &OutboxItem, now: i64) -> (Level, String, Option<String>) {
        // The store writes some of these itself, in English.
        let error = o.error.as_deref().map(ugot_core::lang::any);
        match o.status {
            SendStatus::Sending => (Level::Working, if error.is_some() { t!("Trying again…") } else { t!("Sending…") }.into(), None),
            SendStatus::Failed if o.is_late() => (Level::Act, o.planned.map_or(t!("Not sent").into(), |t| t!("Was to be sent {}", crate::format::long_date(t))), error),
            SendStatus::Failed => (Level::Act, t!("Not sent").into(), error),
            SendStatus::Queued if error.is_some() => {
                let l = health::Lane { next_try: Some(o.send_at), ..Default::default() };
                let offline = self.status.known.is_offline(&self.accounts).is_some();
                (Level::Trouble, if offline { t!("Waiting until you are online").into() } else { t!("Not sent yet, {}", status::next(&l, now)) }, error.filter(|_| !offline))
            }
            SendStatus::Queued => (Level::Fine, t!("Will be sent {}", crate::format::future_date(o.send_at, now)), o.planned.map(|_| t!("By {here}, if it is awake and Ugot is open", here = crate::words::here()).into())),
        }
    }
    pub(super) fn can_sign_in(&self, o: &OutboxItem) -> Option<Account> {
        let id = o.draft.account_id;
        (o.status == SendStatus::Failed && self.status.known.of(id).sending.state == State::SignIn).then(|| self.accounts.iter().find(|a| a.id == id).cloned()).flatten()
    }

    /// What is chosen under Accounts, and nothing else.
    pub fn sync_scope(&mut self, s: &crate::app::Scope, cx: &mut Context<Self>) {
        let Some(ids) = self.ids(s) else { return self.try_everything(cx) };
        let name = match (s, ids.as_slice()) {
            (_, []) => return self.say(t!("No accounts in this group"), None, false, cx),
            (crate::app::Scope::Account(id), _) => self.accounts.iter().find(|a| a.id == *id).map(|a| a.title().to_string()),
            (crate::app::Scope::Group(id), _) => self.group(*id).map(|g| g.name.clone()),
            _ => None,
        };
        for id in ids { self.check_now(Some(id), cx) }
        self.say(t!("Syncing {}", name.unwrap_or_default()), None, false, cx)
    }

    pub fn try_everything(&mut self, cx: &mut Context<Self>) {
        let trouble = self.status.known.lines(&self.accounts, now_ms()).first().is_some_and(|l| l.0 >= Level::Trouble);
        if let Some(e) = &self.services.engine { e.sync_now() }
        self.say(if trouble { t!("Trying all servers now") } else { t!("Syncing all accounts") }, None, false, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Services;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn the_window_says_what_the_engine_knows(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        let (services, _) = Services::start(store.clone(), std::sync::Arc::new(MemorySecrets::default()), true);
        let (v, cx) = cx.add_window_view(|window, cx| Ugot::new(services, window, cx));
        v.update_in(cx, |this, window, cx| {
            let line = |this: &Ugot| this.status.known.lines(&this.accounts, now_ms())[0].1.clone();
            assert_eq!(line(this), "Up to date, just now");
            crate::demo::trouble(&store, "outage").unwrap();
            this.reload(cx);
            assert!(line(this).starts_with("Hotmail is not answering"), "{}", line(this));
            assert!(this.banner_now(now_ms()).unwrap().1.starts_with("Hotmail"));
            // Another account's list is complete.
            let studio = this.accounts[0].id;
            this.go(Place::Mail(View::Inbox), crate::app::Scope::Account(studio), window, cx);
            assert!(this.banner_now(now_ms()).is_none());
            assert!(this.alert_clicked("status:Hotmail", window, cx) && this.status.open);
            assert!(!this.alert_clicked("thread:1", window, cx));
            this.check_now(None, cx);
            assert_eq!(line(this), "Up to date, just now");
            // One account syncs alone: another one's trouble stays.
            crate::demo::trouble(&store, "outage").unwrap();
            this.reload(cx);
            this.sync_scope(&crate::app::Scope::Account(studio), cx);
            assert!(line(this).starts_with("Hotmail is not answering"), "{}", line(this));
            let hotmail = this.accounts.iter().find(|a| a.title() == "Hotmail").unwrap().id;
            this.sync_scope(&crate::app::Scope::Account(hotmail), cx);
            assert_eq!(line(this), "Up to date, just now");
            crate::demo::trouble(&store, "sending").unwrap();
            this.reload(cx);
            assert!(this.alert_clicked("unsent:1", window, cx) && this.place == Place::Outbox && !this.status.open);
            let (failed, waiting) = (this.outbox.iter().find(|o| o.status == SendStatus::Failed).unwrap().id, this.outbox.iter().find(|o| o.status == SendStatus::Queued).unwrap().id);
            this.send_again(failed, cx);
            let drafts = this.drafts.len();
            this.cancel_waiting(waiting, cx);
            assert_eq!((this.outbox.len(), this.drafts.len(), this.outbox[0].status), (1, drafts + 1, SendStatus::Queued));
        });
    }
}
