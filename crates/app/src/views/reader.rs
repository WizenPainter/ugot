use super::{empty, tool};
use crate::app::Ugot;
use crate::commands::{key_label, Cmd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

impl Ugot {
    pub(super) fn reader(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let invited = self.invitation_card(cx);
        let flown = self.flight_bar(cx);
        if let Some(far) = self.far_reader(window, cx) { return far }
        let Some(t) = &self.open else {
            if self.at_zero() { return self.zero(cx).into_any_element() }
            return empty(t!("No conversation selected"), &help(), cx).into_any_element();
        };
        let s = &t.summary;
        let seen = self.lies(s.id);
        // Out of here first: then it can be archived or put off.
        let away = matches!(seen, ugot_core::View::Trash | ugot_core::View::Spam);
        let hidden = !self.in_spam() && !self.images_shown(s.id) && t.messages.iter().any(|m| crate::html::has_remote_images(&m.html));
        let unsubscribe = t.messages.iter().any(|m| m.unsubscribe.is_some());
        let subject = if s.subject.is_empty() { t!("(no subject)").to_string() } else { s.subject.clone() };
        let answer = |id: &'static str, label: &'static str, icon: IconName, cmd: Cmd, cx: &mut Context<Self>| Button::new(id).small().max_w_full().icon(icon).label(label)
            .tooltip(key_label(cmd)).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)));
        v_flex().size_full().key_context("Mail")
            .child(h_flex().flex_wrap().min_h(px(52.)).py_1().flex_none().px_4().gap_1().map(crate::window::strip)
                .child(if away { tool("archive", IconName::Inbox, t!("Move to inbox"), Cmd::MoveToInbox, cx) } else { tool("archive", IconName::Archive, t!("Archive"), Cmd::Archive, cx) })
                .child(tool("trash", IconName::Trash, if seen == ugot_core::View::Trash { t!("Delete forever…") } else { t!("Delete") }, Cmd::Trash, cx))
                .child(tool("spam", IconName::ShieldAlert, if self.in_spam() { t!("Not spam") } else { t!("Report spam") }, Cmd::Spam, cx))
                .when(!away, |d| d.child(tool("snooze", IconName::Clock, t!("Snooze"), Cmd::Snooze, cx)))
                .child(tool("star", if s.starred { IconName::StarOff } else { IconName::Star }, if s.starred { t!("Remove star") } else { t!("Star") }, Cmd::ToggleStar, cx))
                .child(tool("move", IconName::Folder, t!("Move to folder"), Cmd::MoveTo, cx))
                .child(tool("read", IconName::Mail, if s.unread { t!("Mark as read") } else { t!("Mark as unread") }, Cmd::ToggleRead, cx))
                .child(tool("tag", IconName::Tag, t!("Always put this sender in…"), Cmd::Categorize, cx))
                .child(tool("summarize", IconName::Sparkles, t!("Summarize"), Cmd::Summarize, cx))
                // At the right, or on a line of its own where the window is narrow and the text large.
                .when(unsubscribe, |d| d.child(Button::new("unsubscribe").ml_auto().ghost().small().label(t!("Unsubscribe"))
                    .on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Unsubscribe, window, cx))))))
            .child(div().px_6().pt_1().pb_3().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.3)).child(subject)
                .children(Some(self.folder_chips(s, 8, cx)).filter(|v| !v.is_empty()).map(|v| h_flex().flex_wrap().gap_1().pt_1().font_weight(FontWeight::NORMAL).children(v))))
            .children(self.trash_banner(cx))
            .children(self.spam_banner(cx))
            .children(self.waiting_banner(cx))
            .children(invited)
            .children(flown)
            .when(hidden, |d| d.child(h_flex().flex_wrap().mx_6().mb_2().px_3().py_1().gap_2().rounded_md().bg(c.muted).text_color(c.muted_foreground)
                .child(div().flex_1().min_w(px(180.)).child(t!("Images are hidden, so the sender can’t tell that you opened this.")))
                .child(Button::new("images").ghost().small().label(t!("Show images")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::ShowImages, window, cx))))))
            .when_some(self.summary.as_ref().filter(|x| x.thread == s.id), |d, x| d.child(h_flex().items_start().mx_6().mb_3().px_3().py_2().gap_2().rounded_md().border_1().border_color(c.border)
                .child(div().id("summary").flex_1().min_w_0().max_h(px(230.)).overflow_y_scroll().line_height(relative(1.5)).text_color(if x.error { c.danger } else { c.foreground })
                    .child(if x.text.trim().is_empty() { if x.done { t!("The model gave no answer.").into() } else { t!("Reading the conversation…").into() } } else { x.text.trim().to_string() }))
                .child(Button::new("hide-summary").ghost().xsmall().icon(IconName::X).tooltip(t!("Hide")).on_click(cx.listener(|this, _, _, cx| { this.summary = None; cx.notify() })))))
            .child(match &self.page {
                Some(p) => div().flex_1().min_h_0().child(p.view.clone()).into_any_element(),
                None => div().id("plain").flex_1().min_h_0().overflow_y_scroll().px_6().children(t.messages.iter().map(|m| div().pb_4().child(m.text.clone()))).into_any_element(),
            })
            .children(self.files_row(window, cx))
            .child(h_flex().relative().flex_none().flex_wrap().map(|d| if self.short_of_room() { d.px_3() } else { d.px_6() }).py_3().gap_2().border_t_1().border_color(c.border)
                .child(self.measure())
                .child(answer("reply", t!("Reply"), IconName::Reply, Cmd::Reply, cx))
                .child(answer("reply-all", t!("Reply all"), IconName::ReplyAll, Cmd::ReplyAll, cx))
                .child(answer("forward", t!("Forward"), IconName::Forward, Cmd::Forward, cx))
                .when(self.intro().is_some(), |d| d.child(Button::new("intro").small().label(t!("Reply to introduction")).tooltip(t!("To the others, with the introducer moved to Bcc")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::IntroReply, window, cx))))))
            .into_any_element()
    }
}

fn help() -> String {
    let (next, back, all) = (key_label(Cmd::Next), key_label(Cmd::Previous), key_label(Cmd::Palette));
    let mut out = vec![];
    if !next.is_empty() && !back.is_empty() { out.push(t!("{next} and {back} move through the list")) }
    if !all.is_empty() { out.push(t!("{all} shows everything you can do")) }
    out.join(t!(", "))
}
