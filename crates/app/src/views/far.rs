//! What a search finds on the mail servers and nowhere here. It is asked for with Enter, not with every letter.
//!
//! Such a message is no conversation of the store and has no number. It never gets into `Ugot::rows`, so nothing that acts on the list,
//! on a selection or on all that was found can mean it. It can be read, its files can be saved, and it can go to the inbox; then it is mail like any other.

use super::connect::Purpose;
use super::search::{marked, note_box, place_mark, Line};
use crate::app::Ugot;
use crate::commands::{key_label, Cmd, ABOUT_ONE, SHEET};
use ugot_core::health::State;
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use ugot_core::{format, now_ms, Message, Role};
use ugot_mail::seek::{Asked, Asking, Row, ServerSearch};

/// Dropped with the search it belongs to, which ends the asking.
#[derive(Default)]
pub struct Far { search: Option<ServerSearch>, asked: Vec<Asked>, open: Option<Open>, /// In the inbox since.
    taken: HashSet<String>, _task: Option<Task<()>> }
struct Open { row: Row, state: Reading, images: bool, /// On its way to the inbox.
    moving: bool }
enum Reading { Asking, Read(Box<Message>), /// In words for the person, and what the program said.
    Failed(String, Option<String>) }

impl Far { fn at(&self, i: usize, j: usize) -> Option<&Row> { self.asked.get(i)?.rows.get(j) } }

/// It did not answer, or the user had to sign in first.
fn may_ask_again(s: &Asking) -> bool { match s { Asking::Offline(_) => true, Asking::NotPossible(why) => why == t!("Sign in again to use this account"), _ => false } }

impl Ugot {
    /// The account, if only signing in helps.
    fn refused(&self, a: &Asked) -> Option<ugot_core::Account> {
        if !matches!(a.state, Asking::NotPossible(_)) || self.status.known.of(a.account_id).receiving.state != State::SignIn { return None }
        self.accounts.iter().find(|x| x.id == a.account_id).cloned()
    }
    pub(super) fn can_ask(&self) -> bool { self.services.engine.is_some() && self.hunt.far.search.is_none() && !self.hunt.asked.is_empty() }
    pub(super) fn asked_servers(&self) -> bool { !self.query.is_empty() && self.hunt.far.search.is_some() }
    /// Asks the servers, or those once more that did not answer.
    pub(crate) fn ask_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.services.engine.clone().filter(|_| !self.hunt.asked.is_empty()) else { return };
        if let Some(s) = &self.hunt.far.search { for a in &self.hunt.far.asked { if may_ask_again(&a.state) && self.refused(a).is_none() { s.again(a.account_id) } } return }
        let (q, accounts) = self.far_look();
        let r = engine.search_server(q, accounts);
        let s = match r { Ok(s) => s, Err(e) => return self.say(e.to_string(), None, true, cx) };
        let mut updates = s.updates();
        let task = cx.spawn_in(window, async move |this, cx| while let Some(all) = updates.next().await { if this.update(cx, |this, cx| { this.hunt.far.asked = all; cx.notify() }).is_err() { break } });
        self.hunt.far = Far { asked: s.asked(), search: Some(s), _task: Some(task), ..Far::default() };
        cx.notify();
    }

    /// What is in Trash there, also what other apps deleted.
    pub(super) fn trash_on_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toast = None;
        self.search_for("in:trash", window, cx);
        self.ask_servers(window, cx)
    }

    // ------------------------------------------------------------ the list

    /// What is listed here already is not listed again.
    fn is_new(&self, r: &Row) -> bool {
        // What is in Spam here was only counted.
        r.here.is_none_or(|h| !(h.role == Role::Spam && self.hunt.counts.spam > 0) && !self.rows.iter().any(|t| t.id == h.thread)) && !self.hunt.far.taken.contains(&r.id())
    }
    pub(super) fn far_lines(&self, out: &mut Vec<Line>) {
        if self.hunt.far.search.is_none() { if self.can_ask() { out.push(Line::Ask) } return }
        for (i, a) in self.hunt.far.asked.iter().enumerate() {
            if self.quiet(a) { continue }
            out.push(Line::Server(i));
            // Spam is never on top here either.
            for spam in [false, true] { out.extend(a.rows.iter().enumerate().filter(|(_, r)| self.is_new(r) && (r.place == Role::Spam) == spam).map(|(j, _)| Line::Far(i, j))) }
            if a.more && a.state != Asking::Searching { out.push(Line::FarMore(i)) }
        }
        if self.hunt.far.asked.iter().any(|a| self.quiet(a)) { out.push(Line::Quiet) }
    }
    /// Done, with nothing to say about it. One line tells of all of those.
    fn quiet(&self, a: &Asked) -> bool { a.state == Asking::Found && !a.more && a.missed.is_empty() && !a.rows.iter().any(|r| self.is_new(r)) }
    /// What went wrong needs a second line for the reason.
    pub(super) fn is_trouble(&self, i: usize) -> bool { self.hunt.far.asked.get(i).is_some_and(|a| matches!(a.state, Asking::Offline(_) | Asking::NotPossible(_))) }
    pub(super) fn far_note(&self, l: Line, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let back = cx.theme().colors.muted.opacity(0.5);
        let name = |id: i64| self.accounts.iter().find(|a| a.id == id).map_or("", |a| a.title()).to_string();
        let button = |id: ElementId, label: &'static str| Button::new(id).outline().xsmall().label(label);
        match l {
            Line::Quiet => {
                let all = &self.hunt.far.asked;
                let names: Vec<String> = all.iter().filter(|a| self.quiet(a)).map(|a| name(a.account_id)).collect();
                let title = match names.len() { 1 => t!("Nothing more on the server of {name}", name = names[0]), n if n == all.len() => t!("Nothing more on the mail servers").into(), _ => t!("Nothing more on the servers of {}", names.join(", ")) };
                note_box(l, height, IconName::Cloud, title, String::new(), None, back, cx).test_support().into_any_element()
            }
            Line::Ask => note_box(l, height, IconName::Cloud, t!("Search on the mail servers").into(), t!("For older mail, and what was deleted elsewhere").into(), None, back, cx)
                .child(button("ask-servers".into(), t!("Search")).tooltip(t!("Enter in the search field")).on_click(cx.listener(|this, _, window, cx| this.ask_servers(window, cx)))).test_support().into_any_element(),
            Line::Server(i) => {
                let Some(a) = self.hunt.far.asked.get(i) else { return Empty.into_any_element() };
                let (id, name, n) = (a.account_id, name(a.account_id), a.rows.iter().filter(|r| self.is_new(r)).count());
                let missed = if a.missed.is_empty() { String::new() } else { t!("Not searched: {}", a.missed.join(", ")) };
                let (icon, title, text) = match &a.state {
                    Asking::Searching => (IconName::Cloud, t!("Searching {name}…"), String::new()),
                    Asking::Found if n == 0 => (IconName::Cloud, t!("Nothing more on the server of {name}"), missed),
                    Asking::Found => (IconName::Cloud, n!(n, "{n} more on the server of {name}", "{n} more on the server of {name}"), missed),
                    Asking::Offline(why) => (IconName::CloudOff, t!("No connection to {name}"), why.clone()),
                    Asking::NotPossible(why) => (IconName::CloudOff, t!("The server of {name} could not be searched"), if a.detail.as_ref() == Some(why) { String::new() } else { why.clone() }),
                };
                let refused = self.refused(a);
                note_box(l, height, icon, title, text, a.detail.clone(), back, cx).children(refused.map(|a| button(("far-sign", i).into(), t!("Sign in")).on_click(cx.listener(move |this, _, window, cx| this.connect_account(Purpose::SignIn(a.clone()), window, cx)))))
                    .when(may_ask_again(&a.state) && self.refused(a).is_none(), |d| d.child(button(("again", i).into(), t!("Try again")).on_click(cx.listener(move |this, _, _, _| if let Some(s) = &this.hunt.far.search { s.again(id) })))).test_support().into_any_element()
            }
            Line::FarMore(i) => {
                let Some(id) = self.hunt.far.asked.get(i).map(|a| a.account_id) else { return Empty.into_any_element() };
                note_box(l, height, IconName::Cloud, t!("More on the server of {}", name(id)), String::new(), None, back, cx).child(button(("far-more", i).into(), t!("Show more")).on_click(cx.listener(move |this, _, _, _| if let Some(s) = &this.hunt.far.search { s.more(id) }))).test_support().into_any_element()
            }
            Line::Far(i, j) => self.far_row(i, j, height, cx),
            _ => Empty.into_any_element(),
        }
    }
    fn far_row(&self, i: usize, j: usize, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = self.hunt.far.at(i, j) else { return Empty.into_any_element() };
        let c = cx.theme().colors;
        let (id, compact) = (r.id(), self.daily.ways.compact);
        let on = self.hunt.far.open.as_ref().is_some_and(|o| o.row.id() == id);
        let (who, date) = (crate::who::clean(r.from.display()), format::short_date(r.date, now_ms()));
        h_flex().id(SharedString::from(format!("far {id}"))).test_support().role(gpui_kit::Role::ListItem).aria_selected(on).aria_label(format!("{who}, {}, {date}, {}", r.subject, r.place_name)).h(height).w_full().pr_3().items_start().border_b_1().border_color(c.border).cursor_pointer()
            .bg(if on { c.accent } else { transparent_black() }).when(!on, |d| d.hover(|s| s.bg(c.muted.opacity(0.6))))
            .child(div().flex_none().w(px(34.)).pt(px(10.)).flex().justify_center().child(Icon::new(IconName::Cloud).xsmall().text_color(c.muted_foreground)))
            .child(v_flex().flex_1().min_w_0().pt(px(6.))
                .child(h_flex().gap_2().child(div().flex_1().min_w_0().truncate().when(!r.seen, |d| d.font_weight(FontWeight::SEMIBOLD)).child(who))
                    .when(!r.files.is_empty(), |d| d.child(Icon::new(IconName::Paperclip).xsmall().text_color(c.muted_foreground)))
                    .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(date)))
                .child(h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(if r.subject.is_empty() { t!("(no subject)").into_any_element() } else { marked(r.subject.clone().into(), self.hunt.asked.marks(&r.subject), cx) })).when(compact, |d| d.child(place_mark(r.place, &r.place_name, cx))))
                .when(!compact, |d| d.child(h_flex().gap_2().text_xs().text_color(c.muted_foreground).child(div().flex_1().min_w_0().truncate().child(r.snippet.clone())).child(place_mark(r.place, &r.place_name, cx)))))
            .on_click(cx.listener(move |this, _, window, cx| this.open_far(i, j, window, cx))).into_any_element()
    }

    // ------------------------------------------------------------- reading

    pub(crate) fn far_open(&self) -> bool { self.hunt.far.open.is_some() }
    pub(crate) fn far_in_spam(&self) -> bool { self.hunt.far.open.as_ref().is_some_and(|o| o.row.place == Role::Spam) }
    pub(crate) fn far_mail(&self) -> Option<&Row> { self.hunt.far.open.as_ref().map(|o| &o.row) }
    pub(crate) fn far_message(&self) -> Option<&Message> { match &self.hunt.far.open.as_ref()?.state { Reading::Read(m) => Some(m), _ => None } }
    pub(crate) fn close_far(&mut self) { if self.hunt.far.open.take().is_some() { self.daily.resting = false; self.clear_page() } }
    fn open_far(&mut self, i: usize, j: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(row), Some(engine)) = (self.hunt.far.at(i, j).cloned(), self.services.engine.clone()) else { return };
        self.remember_search();
        self.scroll_to_line(Line::Far(i, j), 0);
        // It is here too: then the one that everything can be done with.
        if let Some(h) = row.here { return self.show_mail(h.thread, window, cx) }
        self.hunt.far.open = Some(Open { row: row.clone(), state: Reading::Asking, images: false, moving: false });
        self.marked.clear();
        self.focus.focus(window, cx);
        (self.settings, self.asking, self.status.open) = (None, false, false);
        self.put_away_composer(cx);
        self.clear_page();
        self.show(false, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let r = engine.server_message(&row).await;
            let _ = this.update(cx, |this, cx| {
                // Not over another one that was opened meanwhile.
                let Some(o) = this.hunt.far.open.as_mut().filter(|o| o.row.id() == row.id()) else { return };
                o.state = match r { Ok(m) => Reading::Read(Box::new(m)), Err(e) => { let (words, said) = e.plainly(); Reading::Failed(words, said) } };
                this.render_page(cx);
                cx.notify();
            });
        }).detach();
    }
    /// The page of such a message, if one is open. True then.
    pub(crate) fn render_far(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(o) = &self.hunt.far.open else { return false };
        if let Reading::Read(m) = &o.state { self.load_page(std::slice::from_ref(m), self.far_images(), cx) }
        true
    }
    fn far_images(&self) -> bool { self.hunt.far.open.as_ref().is_some_and(|o| o.row.place != Role::Spam && (o.images || self.store.setting::<bool>("always_images").ok().flatten().unwrap_or(false))) }

    pub(super) fn far_reader(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.hunt.far.open.as_ref()?;
        let c = cx.theme().colors;
        let (r, spam) = (&o.row, o.row.place == Role::Spam);
        let account = self.accounts.iter().find(|a| a.id == r.account_id).map_or("", |a| a.title());
        let hidden = if let Reading::Read(m) = &o.state { !spam && !self.far_images() && crate::html::has_remote_images(&m.html) } else { false };
        let middle = |text: String| v_flex().flex_1().min_h_0().items_center().justify_center().p_8().text_center().text_color(c.muted_foreground).child(text).into_any_element();
        Some(v_flex().id("far-reader").test_support().size_full().key_context("Mail")
            .child(h_flex().min_h(px(52.)).py_1().flex_none().px_4().gap_1().map(crate::window::strip)
                .child(Button::new("far-inbox").small().primary().icon(IconName::Inbox).label(t!("Move to inbox")).disabled(o.moving).tooltip(key_label(Cmd::MoveToInbox)).on_click(cx.listener(|this, _, window, cx| this.far_to_inbox(window, cx)))))
            .child(div().px_6().pt_1().pb_3().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.3)).child(if r.subject.is_empty() { t!("(no subject)").to_string() } else { r.subject.clone() }))
            .child(h_flex().id("far-banner").mx_6().mb_2().px_3().py_1().gap_2().rounded_md().bg(if spam { c.danger.opacity(0.12) } else { c.muted })
                .child(Icon::new(if spam { IconName::ShieldAlert } else { IconName::Cloud }).small().text_color(if spam { c.danger } else { c.muted_foreground }))
                .child(div().flex_1().min_w_0().child(if spam { t!("This is only on the mail server of {account}, in Spam. Images, links and files are off.") } else { t!("This is only on the mail server of {account}, in {}. Move it to the inbox to answer or file it.", r.place_name) })))
            .when(hidden, |d| d.child(h_flex().flex_wrap().mx_6().mb_2().px_3().py_1().gap_2().rounded_md().bg(c.muted).text_color(c.muted_foreground)
                .child(div().flex_1().min_w(px(180.)).child(t!("Images are hidden, so the sender can’t tell that you opened this.")))
                .child(Button::new("images").ghost().small().label(t!("Show images")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::ShowImages, window, cx))))))
            .child(match (&o.state, &self.page) {
                (Reading::Asking, _) => middle(t!("Fetching it from the mail server…").into()),
                (Reading::Failed(why, said), _) => { let said = said.clone(); div().id("far-failed").flex_1().min_h_0().flex().child(middle(why.clone())).when_some(said, |d, s| d.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(s.clone()).build(window, cx))).into_any_element() }
                (Reading::Read(_), Some(p)) => div().flex_1().min_h_0().child(p.view.clone()).into_any_element(),
                (Reading::Read(m), None) => div().id("plain").flex_1().min_h_0().overflow_y_scroll().px_6().child(m.text.clone()).into_any_element(),
            })
            .children(self.files_row(window, cx))
            .into_any_element())
    }

    // -------------------------------------------------------------- acting

    /// What the keys and commands mean while such a message is open, or beside the list of them. True when that was dealt with.
    pub(crate) fn run_far(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.hunt.far.search.is_none() || self.query.is_empty() { return false }
        let all: Vec<(usize, usize)> = self.found_lines().into_iter().filter_map(|l| if let Line::Far(i, j) = l { Some((i, j)) } else { None }).collect();
        let Some(id) = self.hunt.far.open.as_ref().map(|o| o.row.id()) else {
            // On from the last one that is here.
            let end = self.rows.is_empty() || self.at + 1 >= self.rows.len() && !self.daily.resting;
            if cmd != Cmd::Next || !end || all.is_empty() { return false }
            self.open_far(all[0].0, all[0].1, window, cx);
            return true;
        };
        let at = all.iter().position(|(i, j)| self.hunt.far.at(*i, *j).is_some_and(|r| r.id() == id));
        let group = SHEET.iter().find(|s| s.1.contains(&cmd)).map_or("", |s| s.0);
        let about_it = matches!(group, "Write" | "People") && !matches!(cmd, Cmd::Compose | Cmd::FreeTimes) || ABOUT_ONE.contains(&cmd) && cmd != Cmd::Find || matches!(cmd, Cmd::Summarize | Cmd::CopyPeople | Cmd::CopySubject | Cmd::Mark | Cmd::MarkRange | Cmd::MarkDown | Cmd::MarkUp);
        let handles = matches!(group, "Handle") && cmd != Cmd::Undo && cmd != Cmd::Zero || matches!(cmd, Cmd::MarkRead | Cmd::MarkUnread);
        match cmd {
            Cmd::Next => if let Some((i, j)) = at.map_or(all.first(), |k| all.get(k + 1)) { self.open_far(*i, *j, window, cx) },
            Cmd::Previous => match at { Some(k) if k > 0 => self.open_far(all[k - 1].0, all[k - 1].1, window, cx), _ => self.leave_far(window, cx) },
            Cmd::Open => {}
            Cmd::Back if self.daily.find.is_none() && self.marked.is_empty() => self.leave_far(window, cx),
            Cmd::ShowImages => { if let Some(o) = &mut self.hunt.far.open { o.images = true } self.render_page(cx); cx.notify() }
            Cmd::MoveToInbox if self.marked.is_empty() => self.far_to_inbox(window, cx),
            // Its files are read, shown and saved like any other's.
            Cmd::Look | Cmd::Download | Cmd::SaveFiles | Cmd::SaveFilesAs => return false,
            Cmd::First | Cmd::Last | Cmd::NextUnread => { self.close_far(); return false }
            // With others selected, those are meant.
            _ if about_it || handles && self.marked.is_empty() => self.say(t!("This is only on the mail server. Move it to the inbox first"), None, false, cx),
            _ => return false,
        }
        true
    }
    /// Back to where the list was.
    fn leave_far(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.close_far(); self.scroll_to(self.at); self.show(false, window, cx) }

    fn far_to_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.services.engine.clone() else { return };
        let Some(o) = self.hunt.far.open.as_mut().filter(|o| !o.moving) else { return };
        o.moving = true;
        let row = o.row.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = engine.server_to_inbox(&row).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let open = this.hunt.far.open.as_mut().filter(|o| o.row.id() == row.id()).map(|o| o.moving = false).is_some();
                match r {
                    Err(e) => this.say(e.plainly().0, None, true, cx),
                    Ok(thread) => {
                        this.hunt.far.taken.insert(row.id());
                        if open { this.close_far(); match thread { Some(id) => this.show_mail(id, window, cx), None => this.show(false, window, cx) } }
                        this.say(if thread.is_some() { t!("Moved to inbox") } else { t!("Moved to the inbox on the mail server. It shows here in a moment") }, None, false, cx)
                    }
                }
            });
        }).detach();
    }
}
