//! The box for choosing several from a list, the same wherever there is one. A single yes or no is a `Switch`.

use crate::theme::px;
use gpui_kit::{assets::IconName, base::{Checkbox, CheckboxState}, component::{h_flex, switch::Switch, ActiveTheme, Icon, Sizable}, prelude::FluentBuilder, *};
use std::rc::Rc;

/// Checked, partly checked (`Some(false)`) or empty.
pub(super) fn check_box(state: Option<bool>, cx: &App) -> Div {
    let c = cx.theme().colors;
    div().flex().flex_none().items_center().justify_center().size(px(16.)).rounded(px(4.)).border_1()
        .map(|d| if state.is_some() { d.bg(c.primary).border_color(c.primary).text_color(c.primary_foreground) } else { d.border_color(c.muted_foreground) })
        .map(|d| match state { Some(true) => d.child(Icon::new(IconName::Check).xsmall()), Some(false) => d.child(div().w(px(8.)).h(px(2.)).bg(c.primary_foreground)), None => d })
}

/// That box as a control of its own: Tab reaches it and Space ticks it.
#[derive(IntoElement)]
pub(super) struct Tick { id: ElementId, on: bool, /// What a screen reader says.
    name: SharedString, text: Option<String>, change: Rc<dyn Fn(bool, &mut Window, &mut App)> }

impl Tick {
    pub fn new(id: impl Into<ElementId>, on: bool, name: impl Into<SharedString>, change: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self { Self { id: id.into(), on, name: name.into(), text: None, change: Rc::new(change) } }
    /// Beside the box, and part of what can be clicked.
    pub fn text(mut self, t: String) -> Self { self.text = Some(t); self }
}
impl RenderOnce for Tick {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone();
        let ring = if focus.is_focused(window) && window.last_input_was_keyboard() { cx.theme().colors.ring } else { transparent_black() };
        let change = self.change;
        Checkbox::new(self.id).checked(self.on).accessibility_label(self.name).track_focus(&focus).on_change(move |now, _, window, cx| change(now == CheckboxState::Checked, window, cx))
            .flex().items_start().gap(px(6.)).cursor_pointer()
            .child(div().flex_none().rounded(px(6.)).border_2().border_color(ring).child(check_box(self.on.then_some(true), cx)))
            .children(self.text.map(|t| div().flex_1().min_w_0().child(t)))
    }
}

/// One yes or no with words beside it that may take several lines. The toolkit sets those so close at a large text size that they touch.
pub(super) fn yes_no(id: impl Into<ElementId>, on: bool, text: &str, change: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Div {
    let (id, change) = (id.into(), Rc::new(change));
    let words = ElementId::from((id.clone(), "words"));
    // As wide as the words, so that several fit on a line.
    h_flex().items_start().min_w_0().max_w_full().gap_2()
        .child(div().flex_none().flex().items_center().h(px(21.)).child(Switch::new(id).small().checked(on).accessibility_label(text.to_string()).on_click({ let change = change.clone(); move |on: &bool, window, cx| change(on, window, cx) })))
        .child(div().id(words).min_w_0().cursor_pointer().child(text.to_string()).on_click(move |_, window, cx| change(&!on, window, cx)))
}
