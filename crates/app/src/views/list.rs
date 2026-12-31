use super::{empty, menu, search::Line, tick::check_box, tint, tool};
use crate::app::{Ugot, Place, Scope};
use crate::commands::Cmd;
use crate::format;
use crate::views::connect::Purpose;
use ugot_core::*;
use ugot_core::View;
use gpui_kit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, v_virtual_list, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

const ROW: f32 = 74.;
/// Without the line of text.
const COMPACT: f32 = 52.;
/// Left of every row: the unread dot and the checkbox.
const GUTTER: f32 = 34.;

impl Ugot {
    pub(super) fn list_column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let marked = self.marked.len();
        v_flex().id("list-column").test_support().w(crate::theme::column(392.)).flex_none().h_full().border_l_1().border_color(cx.theme().border)
            .child(self.search_head(window, cx))
            .child(v_flex().flex_1().min_h_0().key_context("Mail").track_focus(&self.focus)
                .when(marked > 0, |d| d.child(self.marked_bar(marked, cx)))
                .children(self.empty_bar(cx))
                .when(marked == 0 && self.place == Place::Mail(View::Inbox) && self.query.is_empty() && self.tabs().len() > 1, |d| d.child(self.tab_bar(cx)))
                .children(self.banner(cx))
                .child(match self.place {
                    _ if !self.query.is_empty() => self.threads(cx),
                    Place::Drafts => self.draft_list(cx),
                    Place::Outbox => self.outbox_list(cx),
                    Place::Reminders => self.reminder_list(cx),
                    Place::Mail(_) | Place::Folder(_) | Place::Calendar => self.threads(cx),
                }))
    }

    pub(super) fn unread_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (c, on) = (cx.theme().colors, self.only_unread.is_some());
        let tip = crate::keys::tip(if on { t!("Show all mail") } else { t!("Show only unread") }, &crate::keys::id(Cmd::Unread));
        h_flex().id("only-unread").role(Role::Button).aria_label(t!("Show only unread")).aria_toggled(if on { Toggled::True } else { Toggled::False }).flex_none().h(px(24.)).px_2().gap(px(5.)).rounded_md().cursor_pointer().text_xs()
            .map(|d| if on { d.bg(c.primary).text_color(c.primary_foreground) } else { d.text_color(c.muted_foreground).hover(|s| s.bg(c.muted).text_color(c.foreground)) })
            .child(div().size(px(7.)).rounded_full().map(|d| if on { d.bg(c.primary_foreground) } else { d.bg(c.primary) })).child(t!("Unread"))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Unread, window, cx)))
            .test_support()
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = cx.theme().colors;
        let ids = self.ids(&self.scope);
        // Outlook's own word for it, unless other accounts are listed too.
        let focused = !self.accounts.is_empty() && self.accounts.iter().filter(|a| ids.as_ref().is_none_or(|i| i.contains(&a.id))).all(|a| a.provider == Provider::Microsoft);
        h_flex().id("tabs").role(Role::TabList).aria_label(t!("Inbox tabs")).h(px(36.)).w_full().flex_none().px_3().gap_4().border_b_1().border_color(c.border).overflow_x_scroll().track_scroll(&self.tab_scroll)
            .children(self.tabs().into_iter().map(|t| {
                let (on, n, title) = (self.category == Some(t), self.unread_in(&self.scope, Some(t)), if focused && t == Category::Primary { t!("Focused") } else { t.title() });
                h_flex().id(title).role(Role::Tab).aria_label(title).aria_selected(on).flex_none().whitespace_nowrap().h_full().gap_1().cursor_pointer().border_b_2().border_color(if on { c.primary } else { transparent_black() })
                    .text_color(if on { c.foreground } else { c.muted_foreground }).when(on, |d| d.font_weight(FontWeight::MEDIUM)).hover(|s| s.text_color(c.foreground))
                    .child(title).when(n > 0, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(n.to_string())))
                    .on_click(cx.listener(move |this, _, window, cx| this.set_category(t, window, cx)))
            }))
    }

    fn marked_bar(&self, n: usize, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let first = self.rows.first().map(|t| self.lies(t.id));
        let all = self.rows.iter().filter(|t| Some(self.lies(t.id)) == first).all(|t| self.marked.contains(t.id));
        let more = all && self.next.is_some();
        // Out of Trash or Spam first: then it can be archived or put off.
        let away = matches!(self.seen_as(), View::Trash | View::Spam);
        v_flex().flex_none().border_b_1().border_color(c.border)
            .child(h_flex().h(px(35.)).pr_3().gap_1()
                .child(h_flex().id("mark-all").role(Role::CheckBox).aria_label(t!("Select all")).aria_toggled(if all { Toggled::True } else { Toggled::Mixed }).flex_none().w(px(GUTTER)).h_full().justify_center().cursor_pointer()
                    .child(check_box(Some(all), cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.run(if all { Cmd::Back } else { Cmd::MarkAll }, window, cx))))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(t!("{n} selected")))
                .child(if away { tool("m-archive", IconName::Inbox, t!("Move to inbox"), Cmd::MoveToInbox, cx) } else { tool("m-archive", IconName::Archive, t!("Archive"), Cmd::Archive, cx) })
                .child(tool("m-trash", IconName::Trash, t!("Delete"), Cmd::Trash, cx))
                .when(!away, |d| d.child(tool("m-snooze", IconName::Clock, t!("Snooze"), Cmd::Snooze, cx)))
                .child(tool("m-read", IconName::Mail, t!("Mark read or unread"), Cmd::ToggleRead, cx))
                .child(tool("m-clear", IconName::X, t!("Clear selection"), Cmd::Back, cx)))
            .when(more || all && n > self.rows.len(), |d| d.child(h_flex().h(px(30.)).justify_center().bg(c.muted).text_xs().map(|d| if n > self.rows.len() {
                d.child(t!("All {n} conversations here are selected"))
            } else {
                d.child(Button::new("mark-everything").link().xsmall().label(if self.place == Place::Mail(View::Inbox) { t!("Select everything in this tab") } else { t!("Select everything in this list") })
                    .on_click(cx.listener(|this, _, _, cx| this.mark_everything(cx))))
            })))
    }

    fn threads(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() && !self.asked_servers() && self.only_unread.is_some() && !self.accounts.is_empty() {
            let hint = if self.query.is_empty() { t!("You have read everything here") } else { t!("No unread conversation matches your search") };
            return v_flex().flex_1().items_center().justify_center().gap_1().p_8().child(div().font_weight(FontWeight::MEDIUM).child(t!("No unread mail")))
                .child(div().text_color(cx.theme().muted_foreground).text_center().child(hint))
                .child(div().pt_2().child(Button::new("show-all").small().label(t!("Show all mail")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Unread, window, cx))))).into_any_element();
        }
        let lines = if self.query.is_empty() { None } else { Some(std::rc::Rc::new(self.found_lines())) };
        // Of a search there may be more to say than what is here.
        let asked = self.asked_servers();
        if self.rows.is_empty() && !asked {
            if !self.query.is_empty() { return self.nothing_found(cx) }
            if let Some(d) = self.elsewhere(cx) { return d.into_any_element() }
            let (t, h) = match self.place {
                _ if self.accounts.is_empty() => (t!("No accounts yet"), t!("Add one to see your mail here")),
                Place::Mail(View::Inbox) => (t!("All done"), if self.at_zero() { "" } else { t!("Nothing left in this tab") }),
                Place::Mail(View::Snoozed) => (t!("Nothing snoozed"), t!("Snooze a conversation to bring it back later")),
                Place::Mail(View::Spam) => (t!("No spam"), t!("What your mail server sorts out shows here for 30 days")),
                Place::Mail(View::Trash) if self.more_in_trash(View::Trash) => (t!("Nothing here"), t!("What other apps deleted may still be in Trash on the mail server.")),
                Place::Folder(_) => (t!("Nothing here yet"), t!("Drag mail onto it, or move it there with the command palette. Only mail of the last months is shown")),
                _ => (t!("Nothing here"), ""),
            };
            let servers = self.services.engine.is_some() && self.place == Place::Mail(View::Trash) && self.more_in_trash(View::Trash);
            return empty(t, h, cx).when(servers, |d| d.child(div().pt_2().child(Button::new("trash-on-servers").small().outline().label(t!("Search on the mail servers")).on_click(cx.listener(|this, _, window, cx| this.trash_on_servers(window, cx)))))).into_any_element();
        }
        let height = px(if self.daily.ways.compact { COMPACT } else { ROW });
        if let Some(lines) = lines {
            let sizes = std::rc::Rc::new(lines.iter().map(|l| size(px(0.), self.tall(*l, height))).collect::<Vec<_>>());
            return v_virtual_list(cx.entity(), "threads", sizes.clone(), move |this, range, _, cx| {
                let (now, me) = (now_ms(), cx.weak_entity());
                range.filter_map(|n| Some(match *lines.get(n)? {
                    Line::Row(i) => { let t = this.rows.get(i)?; this.thread_row(i, t, now, cx).context_menu(menu::conversation(t.id, &me)).into_any_element() }
                    l => this.note(l, sizes[n].height, cx),
                })).collect::<Vec<_>>()
            }).track_scroll(&self.found_scroll).flex_1().min_h_0().into_any_element();
        }
        uniform_list("threads", self.rows.len(), cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            if range.end + 30 > this.rows.len() && this.next.is_some() {
                this.load_more(cx);
            }
            let (now, me) = (now_ms(), cx.weak_entity());
            range.filter_map(|i| {
                let t = this.rows.get(i)?;
                Some(this.thread_row(i, t, now, cx).context_menu(menu::conversation(t.id, &me)).into_any_element())
            }).collect::<Vec<_>>()
        })).track_scroll(&self.scroll).flex_1().min_h_0().into_any_element()
    }

    fn thread_row(&self, i: usize, t: &ThreadSummary, now: i64, cx: &Context<Self>) -> Stateful<Div> {
        let c = cx.theme().colors;
        let compact = self.daily.ways.compact;
        let (on, marked, id) = (i == self.at && !self.daily.resting, self.marked.contains(t.id), t.id);
        let row = SharedString::from(format!("row-{id}"));
        let senders = if t.senders.is_empty() { t.from_email.clone() } else { t.senders.join(", ") };
        let account = (self.accounts.len() > 1 && !matches!(self.scope, Scope::Account(_))).then(|| self.accounts.iter().find(|a| a.id == t.account_id)).flatten()
            .map(|a| (if a.label.is_empty() { a.email.split('@').nth(1).unwrap_or(&a.email).to_string() } else { a.label.clone() }, tint(a.id)));
        let date = match t.snoozed_until { Some(u) => format::future_date(u, now), None => format::short_date(t.date, now) };
        h_flex().id(("thread", id as usize)).role(Role::ListItem).aria_selected(on)
            .aria_label(if t.unread { format!("{}, {senders}, {}, {date}", t!("Unread"), t.subject) } else { format!("{senders}, {}, {date}", t.subject) }).group(row.clone()).h(px(if compact { COMPACT } else { ROW })).w_full().pr_3().items_start().border_b_1().border_color(c.border)
            .bg(if marked { c.primary.opacity(0.12) } else if on { c.accent } else { transparent_black() })
            .when(!on && !marked, |d| d.hover(|s| s.bg(c.muted.opacity(0.6))))
            // The whole left edge selects, so it is easy to hit.
            .child(div().id(("mark", id as usize)).role(Role::CheckBox).aria_label(t!("Select conversation")).aria_toggled(if marked { Toggled::True } else { Toggled::False }).flex_none().relative().w(px(GUTTER)).h_full().cursor_pointer()
                .flex().items_center().justify_center()
                .when(t.unread, |d| d.child(div().absolute().top(px(12.)).left(px((GUTTER - 8.) / 2.)).size(px(8.)).rounded_full().bg(c.primary)))
                .child(div().mt(px(if compact { 18. } else { 10. })).when(!marked && !on && self.marked.is_empty(), |d| d.opacity(0.).group_hover(row, |s| s.opacity(1.))).child(check_box(marked.then_some(true), cx)))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if e.modifiers().shift { this.mark_to(i, cx) } else { this.marked.toggle(id); cx.notify() }
                })))
            .child(v_flex().flex_1().min_w_0().pt(px(6.))
                .child(h_flex().gap_2()
                    .child(div().id(("senders", id as usize)).min_w_0().truncate().when(t.unread, |d| d.font_weight(FontWeight::SEMIBOLD)).tooltip({ let who = crate::who::clean(&t.from_email); move |window, cx| gpui_kit::component::tooltip::Tooltip::new(who.clone()).build(window, cx) }).child(senders))
                    .when(t.count > 1, |d| d.child(div().flex_none().text_xs().text_color(c.muted_foreground).child(t.count.to_string())))
                    .child(div().flex_1())
                    .when(t.muted, |d| d.child(Icon::new(IconName::BellOff).xsmall().text_color(c.muted_foreground)))
                    .when(t.starred, |d| d.child(Icon::new(gpui_kit::component::IconName::StarFill).xsmall().text_color(c.primary)))
                    .when(t.has_attachments, |d| d.child(Icon::new(IconName::Paperclip).xsmall().text_color(c.muted_foreground)))
                    .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(date)))
                .child(h_flex().gap_2().child(div().flex_1().min_w_0().truncate().when(t.unread, |d| d.font_weight(FontWeight::MEDIUM)).child(self.subject_line(&t.subject, cx)))
                    .when(compact, |d| d.text_size(px(13.)).children(self.place_chip(t.id, cx)).children(self.due_mark(t.id, cx)).children(self.folder_chips(t, 1, cx)).children(account.clone().map(|(_, tint)| div().flex_none().size(px(7.)).rounded_full().bg(tint)))))
                .when(!compact, |d| d.child(h_flex().gap_2().text_xs().text_color(c.muted_foreground)
                    .child(div().flex_1().min_w_0().truncate().child(self.excerpt_line(t, cx)))
                    .children(self.place_chip(t.id, cx)).children(self.due_mark(t.id, cx)).children(self.folder_chips(t, 2, cx))
                    .children(account.map(|(name, tint)| h_flex().flex_none().max_w(px(130.)).gap_1().px(px(5.)).rounded_sm().bg(tint.opacity(0.16)).child(div().flex_none().size(px(6.)).rounded_full().bg(tint)).child(div().min_w_0().truncate().child(name)))))))
            .on_drag(super::folders::Carried { id, text: if marked && self.marked.len() > 1 { crate::words::conversations(self.marked.len()) } else { t.subject.clone() }.into() }, |d, _, _, cx| { cx.stop_propagation(); cx.new(|_| super::folders::Carried { id: d.id, text: d.text.clone() }) })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.modifiers().shift { this.mark_to(i, cx) }
                else if e.modifiers().platform { this.marked.toggle(id); cx.notify() }
                else { this.select(i, window, cx) }
            }))
    }

    fn draft_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.drafts.is_empty() { return empty(t!("No drafts"), t!("Messages you start and leave are kept here"), cx).into_any_element() }
        let (c, now) = (cx.theme().colors, now_ms());
        v_flex().id("drafts").flex_1().min_h_0().overflow_y_scroll().children(self.drafts.iter().map(|d| {
            let (draft, id) = (d.clone(), d.id);
            h_flex().id(("draft", id as usize)).px_3().py_2().gap_2().border_b_1().border_color(c.border).cursor_pointer().hover(|s| s.bg(c.muted.opacity(0.6)))
                .child(v_flex().flex_1().min_w_0()
                    .child(h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(if d.to.is_empty() { t!("No recipient").into() } else { d.to.join(", ") }))
                        .when(d.author != Author::You, |x| x.child(div().text_xs().px_1().rounded_sm().bg(c.primary.opacity(0.15)).child(t!("Written by AI"))))
                        .child(div().text_xs().text_color(c.muted_foreground).child(format::short_date(d.updated_at, now))))
                    .child(div().truncate().text_color(c.muted_foreground).child(if d.subject.is_empty() { t!("(no subject)").into() } else { d.subject.clone() })))
                .child(Button::new(("drop", id as usize)).ghost().xsmall().icon(IconName::Trash).tooltip(t!("Delete draft"))
                    .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let _ = this.store.delete_draft(id); this.reload(cx); })))
                .on_click(cx.listener(move |this, _, window, cx| this.compose(draft.clone(), window, cx)))
                .context_menu(menu::draft(d.clone(), &cx.weak_entity()))
        })).into_any_element()
    }

    fn outbox_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let (c, now) = (cx.theme().colors, now_ms());
        v_flex().id("outbox").flex_1().min_h_0().overflow_y_scroll().children(self.outbox.iter().map(|o| {
            let id = o.id;
            let (level, state, why) = self.sending_state(o, now);
            let (stuck, idle) = (level >= crate::status::Level::Trouble, o.status != SendStatus::Sending);
            let again = if o.is_late() { t!("Send now") } else if o.status == SendStatus::Failed { t!("Send again") } else { t!("Retry now") };
            let planned = o.planned.is_some();
            v_flex().id(("out", id as usize)).px_3().py_2().gap_1().border_b_1().border_color(c.border)
                .child(div().truncate().child(o.draft.to.join(", ")))
                .child(div().truncate().text_color(c.muted_foreground).child(o.draft.subject.clone()))
                .child(h_flex().gap_2().text_xs().when(stuck, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(Self::level_color(level, cx)))).child(div().flex_1().text_color(if stuck { c.foreground } else { c.muted_foreground }).child(state)))
                .children(o.planned.and_then(|at| self.for_them(&o.draft.to, at)).map(|t| div().text_xs().text_color(c.muted_foreground).child(t)))
                .children(why.map(|w| div().text_xs().text_color(c.muted_foreground).child(w)))
                .when(idle, |d| d.child(h_flex().flex_wrap().pt_1().gap_2()
                    .children(self.can_sign_in(o).map(|a| Button::new(("sign", id as usize)).xsmall().primary().label(t!("Sign in")).on_click(cx.listener(move |this, _, window, cx| this.connect_account(Purpose::SignIn(a.clone()), window, cx)))))
                    .when(stuck, |d| d.child(Button::new(("again", id as usize)).xsmall().outline().label(again).on_click(cx.listener(move |this, _, _, cx| this.send_again(id, cx)))))
                    .when(planned, |d| d.child(Button::new(("time", id as usize)).xsmall().outline().label(t!("Change time")).on_click(cx.listener(move |this, _, window, cx| this.change_time(id, window, cx)))))
                    .child(Button::new(("edit", id as usize)).xsmall().outline().label(t!("Edit")).on_click(cx.listener(move |this, _, window, cx| this.take_back(id, window, cx))))
                    .child(Button::new(("cancel", id as usize)).xsmall().ghost().label(t!("Cancel")).tooltip(t!("Keeps it in Drafts")).on_click(cx.listener(move |this, _, _, cx| this.cancel_waiting(id, cx))))))
                .context_menu(menu::waiting(o, &cx.weak_entity()))
        })).children(self.unfiled.iter().map(|o| {
            let id = o.id;
            v_flex().id(("unfiled", id as usize)).px_3().py_2().gap_1().border_b_1().border_color(c.border)
                .child(h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(o.to.join(", "))).child(div().flex_none().text_xs().text_color(c.muted_foreground).child(format::short_date(o.date, now))))
                .child(div().truncate().text_color(c.muted_foreground).child(if o.subject.is_empty() { t!("(no subject)").to_string() } else { o.subject.clone() }))
                .child(h_flex().gap_2().text_xs().child(div().flex_none().size(px(7.)).rounded_full().bg(Self::level_color(crate::status::Level::Trouble, cx))).child(div().flex_1().child(t!("Sent, but not yet in Sent"))))
                .child(div().text_xs().text_color(c.muted_foreground).child(if o.trying { t!("Putting the copy in Sent…") } else { t!("The message has left. Only the copy in Sent is still missing, and Ugot keeps trying.") }))
                .child(h_flex().flex_wrap().pt_1().gap_2()
                    .child(Button::new(("file-again", id as usize)).xsmall().outline().label(t!("Try again")).disabled(o.trying).on_click(cx.listener(move |this, _, _, cx| this.file_again(id, cx))))
                    .child(Button::new(("save-unfiled", id as usize)).xsmall().outline().label(t!("Save as file…")).on_click(cx.listener(move |this, _, window, cx| this.save_unfiled(id, window, cx)))))
        })).into_any_element()
    }
}
