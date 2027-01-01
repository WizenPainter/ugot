pub mod arrange;
pub mod calendar;
pub mod clock;
pub mod ask;
mod asked;
pub mod composer;
pub mod connect;
pub mod phone;
pub mod daily;
pub mod devices;
pub mod entries;
mod far;
mod files;
mod flighttab;
pub mod folders;
mod keystab;
pub mod later;
mod list;
mod looks;
mod caltab;
mod mailtab;
pub(crate) mod menu;
pub mod person;
pub mod palette;
mod reader;
pub mod search;
pub mod recipients;
pub mod settings;
mod sidebar;
pub mod snippets;
pub mod status;
pub(crate) mod told;
mod tick;
mod zero;

use crate::app::{Place, Ugot};
use crate::commands::{key_label, Cmd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

/// A toolbar button for a command, with its key in the tooltip.
fn tool(id: &'static str, icon: IconName, tip: &str, cmd: Cmd, cx: &mut Context<Ugot>) -> Button {
    let key = key_label(cmd);
    Button::new(id).ghost().small().icon(icon)
        .tooltip(if key.is_empty() { tip.to_string() } else { format!("{tip}  {key}") })
        .accessibility_label(tip.to_string())
        .on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)))
}

/// A button whose words may take several lines; the toolkit's own label takes one.
/// A place on the disk, with ~ for the home folder.
fn home(p: &std::path::Path) -> String { p.strip_prefix(crate::system::home()).map_or_else(|_| p.display().to_string(), |r| std::path::Path::new("~").join(r).display().to_string()) }
fn wordy(b: gpui_kit::component::button::Button, text: &'static str) -> gpui_kit::component::button::Button {
    b.h_auto().min_h(px(24.)).py_1().flex_shrink(1.).min_w_0().max_w_full().accessibility_label(text).child(div().min_w_0().whitespace_normal().child(text))
}

impl Render for Ugot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::fit(window);
        #[cfg(not(target_os = "macos"))]
        self.title(window);
        // Adding an account takes the whole window: nothing else matters then. So does setting up a phone.
        if let Some(c) = &self.connect { return div().size_full().text_color(cx.theme().foreground).text_size(px(13.5)).child(c.clone()).map(|d| crate::window::framed(d, window)) }
        if let Some(p) = &self.phone { return div().size_full().text_color(cx.theme().foreground).text_size(px(13.5)).child(p.clone()).map(|d| crate::window::framed(d, window)) }
        self.tell_ask(cx);
        let calendar = self.place == Place::Calendar && self.query.is_empty();
        // Something beside the calendar, or over it where there is no room for both.
        let over = self.composer.is_some() || self.settings.is_some() || self.status.open || self.asking && self.ask.is_some();
        let beside = window.viewport_size().width >= px(1100.);
        let choosing = calendar && self.offering();
        let side = match (&self.composer, &self.settings, &self.ask) {
            (Some(c), ..) => c.clone().into_any_element(),
            (_, Some(s), _) => s.clone().into_any_element(),
            _ if self.status.open => self.status_panel(cx).into_any_element(),
            (_, _, Some(a)) if self.asking => a.clone().into_any_element(),
            // The field is outside the reader, whose single keys would otherwise answer to what is typed.
            _ if calendar => Empty.into_any_element(),
            _ => v_flex().size_full().children(self.find_bar(cx)).child(div().flex_1().min_h_0().child(self.reader(window, cx))).into_any_element(),
        };
        h_flex().size_full().items_start().bg(cx.theme().background).text_color(cx.theme().foreground).text_size(px(13.5))
            .key_context("Ugot")
            // A calendar file dropped anywhere is offered to the calendar; the message being written takes its own.
            .can_drop(|d, _, _| d.downcast_ref::<ExternalPaths>().is_none_or(|p| p.paths().iter().any(|p| Ugot::is_calendar_file(p))))
            .on_drop(cx.listener(|this, p: &ExternalPaths, window, cx| this.calendar_dropped(p.paths(), window, cx)))
            .on_action(cx.listener(Self::on_do))
            .on_action(cx.listener(|this, a: &crate::keys::DoAfterPage, window, cx| if a.0 != Cmd::MarkAll || !this.page.as_ref().is_some_and(|p| p.select_all()) { this.on_do(&crate::commands::Do(a.0), window, cx) }))
            .on_action(cx.listener(Self::on_entry))
            .child(self.sidebar(window, cx))
            .map(|d| if !calendar { d.child(self.list_column(window, cx)) } else if over && !beside && !choosing { d } else { d.child(self.calendar_pane(window, cx)) })
            .when(!calendar || over && (beside || !choosing), |d| d.child(div().id("side-column").test_support().map(|d| if calendar && beside { d.w(crate::theme::column(500.)).flex_none() } else { d.flex_1().min_w_0() }).h_full().border_l_1().border_color(cx.theme().border).child(side)))
            .children(self.person_card(window, cx))
            // Heard and not seen: what a check came to, wherever the user is.
            .child(LiveRegion::new("check-told", self.check_told()).absolute().size_0().overflow_hidden())
            .children(self.toast_bar(cx)).map(|d| crate::window::framed(d, window))
    }
}

impl Ugot {
    fn toast_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.toast.as_ref()?;
        let c = &cx.theme().colors;
        Some(deferred(div().absolute().bottom(self.above_files().max(px(72.))).left_0().right_0().flex().justify_center().child(
            h_flex().id("toast").occlude().gap_3().px_4().py_2().max_w(px(560.)).rounded_lg().shadow_lg()
                .map(|d| if t.bad { d.bg(c.danger).text_color(c.danger_foreground) } else { d.bg(c.foreground).text_color(c.background) })
                .child(div().id("toast-text").role(Role::Label).aria_label(t.text.clone()).min_w_0().child(t.text.clone()).test_support())
                .when_some(t.show.clone(), |d, p| d.child(div().id("toast-show").px_2().rounded_md().font_weight(FontWeight::SEMIBOLD).cursor_pointer().whitespace_nowrap()
                    .hover(|s| s.opacity(0.7)).child(crate::words::reveal()).on_click(move |_, _, cx| cx.reveal_path(&p))))
                .children(t.offers.iter().enumerate().map(|(i, (label, run))| { let run = run.clone(); div().id(("offer", i)).role(Role::Button).aria_label(label.clone()).flex_none().px_2().rounded_md().font_weight(FontWeight::SEMIBOLD).cursor_pointer().whitespace_nowrap()
                    .hover(|s| s.opacity(0.7)).child(label.clone()).on_click(cx.listener(move |this, _, window, cx| { this.toast = None; run(this, window, cx); cx.notify() })) }))
                .when(t.undo, |d| d.child(div().id("toast-undo").px_2().rounded_md().font_weight(FontWeight::SEMIBOLD).cursor_pointer()
                    .hover(|s| s.opacity(0.7)).child(t!("Undo")).on_click(cx.listener(|this, _, window, cx| this.undo_last(window, cx)))))
        )).with_priority(1))
    }
}

/// Every account keeps one color, far from its neighbors'.
fn tint(account: i64) -> Hsla { hsla((account as f32 * 0.382 + 0.2).fract(), 0.6, 0.55, 1.) }

fn empty(title: &str, hint: &str, cx: &App) -> Div {
    v_flex().size_full().items_center().justify_center().gap_1().p_8()
        .child(div().font_weight(FontWeight::MEDIUM).child(title.to_string()))
        .child(div().text_color(cx.theme().muted_foreground).text_center().child(hint.to_string()))
}
