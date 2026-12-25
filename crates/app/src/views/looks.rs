//! The Appearance and Scripts tabs in Settings.

use super::settings::Settings;
use crate::theme::{self, px, Edits, Part, PRESETS, SIZES};
use crate::commands::{key_label, Cmd};
use crate::{scripts, window};
use gpui_kit::Role;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// One picker for each color, and which look they show.
pub struct Pickers { all: Vec<(Part, Entity<ColorPickerState>)>, stamp: u64, _subs: Vec<Subscription> }

fn words(p: Part) -> (&'static str, &'static str) {
    match p {
        Part::Background => (t!("Background"), t!("The sidebar and borders follow it")),
        Part::Text => (t!("Text"), t!("Everywhere in the app")),
        Part::Accent => (t!("Accent"), t!("Unread mail, links and the main button")),
        Part::Hover => (t!("Mouseover"), t!("Behind rows and buttons under the pointer")),
        Part::Menu => (t!("Menu"), t!("Behind right-click menus and lists")),
        Part::MenuText => (t!("Menu text"), t!("The words in those")),
    }
}
fn color(c: u32) -> Hsla { rgb(c).into() }
fn number(c: Hsla) -> u32 { let c = Rgba::from(c); [c.r, c.g, c.b].iter().fold(0, |n, v| n << 8 | (v * 255.).round() as u32) }

impl Settings {
    fn pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (stamp, paint) = (theme::stamp(), theme::looks(cx).paint(theme::dark_now(cx)));
        if self.pickers.is_none() {
            let all: Vec<_> = Part::ALL.map(|p| (p, cx.new(|cx| ColorPickerState::new(window, cx).default_value(color(paint.part(p)))))).into();
            let subs = all.iter().map(|(p, s)| { let p = *p; cx.subscribe(s, move |_, _, e: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(c)) = e else { return };
                let (c, dark) = (number(*c), theme::dark_now(cx));
                theme::change(cx, |l| { let name = l.name(dark).to_string(); *l.edits.entry(name).or_default().at(p) = Some(c) });
                cx.notify();
            }) }).collect();
            self.pickers = Some(Pickers { all, stamp, _subs: subs });
        }
        let Some(k) = self.pickers.as_mut().filter(|k| k.stamp != stamp) else { return };
        k.stamp = stamp;
        for (p, s) in &k.all {
            let c = paint.part(*p);
            // One that is being dragged already has it.
            if s.read(cx).value().map(number) != Some(c) { s.update(cx, |s, cx| s.set_value(color(c), window, cx)) }
        }
    }

    pub(super) fn looks_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.pickers(window, cx);
        let c = cx.theme().colors;
        let (l, dark) = (theme::looks(cx), theme::dark_now(cx));
        let (now, follow) = (l.name(dark), l.mode.is_none());
        let edits = l.edits.get(now).copied().unwrap_or_default();
        let title = |s: &'static str| div().font_weight(FontWeight::MEDIUM).child(s);
        let hint = |s: String| div().text_color(c.muted_foreground).child(s);
        let mode = |id: &'static str, label: SharedString, m: Option<bool>| Button::new(id).small().label(label).selected(l.mode == m).on_click(move |_, _, cx| theme::change(cx, |l| l.mode = m));
        let remember = window::remembers(&self.services.store);
        v_flex().gap_6()
            .child(v_flex().gap_2().child(title(t!("Light or dark")))
                .child(h_flex().gap_2().child(mode("mode-system", t!("Same as {system}", system = crate::words::system()).into(), None)).child(mode("mode-light", t!("Light").into(), Some(false))).child(mode("mode-dark", t!("Dark").into(), Some(true))))
                .child(hint(if follow { t!("Light: {}. Dark: {}. Click a palette to use it for its mode.", l.name(false), l.name(true)) } else { t!("Click a palette to use it.").into() })))
            .child(v_flex().gap_2().child(title(t!("Palette"))).child(h_flex().flex_wrap().gap_2().children(PRESETS.iter().map(|(name, _)| {
                let name = *name;
                // Drawn with the user's own changes, as it will look.
                let p = { let mut one = l.clone(); one.mode = Some(false); one.choose(name); let d = one.mode == Some(true); one.paint(d) };
                let used = if name == l.name(false) && (follow || !dark) { Some(t!("Light")) } else if name == l.name(true) && (follow || dark) { Some(t!("Dark")) } else { None };
                v_flex().id(name).role(Role::Button).aria_label(name).aria_selected(name == now).w(px(136.)).p_2().gap_1().rounded_md().cursor_pointer()
                    .bg(color(p.bg)).text_color(color(p.text)).border_2().border_color(if name == now { c.primary } else { color(p.border) })
                    .child(div().truncate().text_xs().child(name))
                    .child(h_flex().gap_1().h(px(14.)).children([p.accent, p.selected, p.muted].map(|x| div().size(px(10.)).rounded_full().bg(color(x))))
                        .when_some(used.filter(|_| follow), |d, u| d.child(div().flex_1()).child(div().text_xs().text_color(color(p.muted)).child(u))))
                    .on_click(move |_, _, cx| theme::change(cx, |l| l.choose(name)))
            }))))
            .child(v_flex().gap_2().child(h_flex().gap_2().child(title(t!("Colors"))).child(div().flex_1())
                    .when(edits != Edits::default(), |d| d.child(Button::new("reset-colors").xsmall().ghost().label(t!("Reset all")).on_click(move |_, _, cx| theme::change(cx, |l| { l.edits.remove(now); })))))
                .child(hint(t!("Changes to {now}. A color that could not be read is made lighter or darker.")))
                .children(self.pickers.iter().flat_map(|k| &k.all).map(|(p, s)| {
                    let (p, (name, about), mut e) = (*p, words(*p), edits);
                    h_flex().gap_3().py_1()
                        // Framed, or a color like the background could not be seen.
                        .child(div().flex_none().p(px(1.)).border_1().border_color(c.muted_foreground).rounded_md().child(ColorPicker::new(s).small().accessibility_label(name)))
                        .child(v_flex().flex_1().min_w_0().child(name).child(div().text_xs().text_color(c.muted_foreground).child(about)))
                        .when(e.at(p).is_some(), |d| d.child(Button::new(SharedString::from(format!("reset-{name}"))).xsmall().ghost().label(t!("Reset")).accessibility_label(t!("Reset {name}"))
                            .on_click(move |_, _, cx| theme::change(cx, |l| if let Some(e) = l.edits.get_mut(now) { *e.at(p) = None }))))
                })))
            .child(v_flex().gap_2().child(title(t!("Size")))
                .child(h_flex().gap_2()
                    .child(Button::new("smaller").small().label(t!("Smaller")).disabled(l.size <= *SIZES.start()).on_click(|_, _, cx| theme::change(cx, |l| l.size -= 10)))
                    .child(div().w(px(48.)).text_center().child(format!("{}%", l.size)))
                    .child(Button::new("larger").small().label(t!("Larger")).disabled(l.size >= *SIZES.end()).on_click(|_, _, cx| theme::change(cx, |l| l.size += 10)))
                    .when(l.size != 100, |d| d.child(Button::new("size-reset").small().ghost().label(t!("Reset")).on_click(|_, _, cx| theme::change(cx, |l| l.size = 100)))))
                .child(hint([t!("Text, rows, buttons and the message itself.").to_string()].into_iter().chain(Some([Cmd::Larger, Cmd::Smaller, Cmd::NormalSize].map(key_label).into_iter().filter(|k| !k.is_empty()).collect::<Vec<_>>().join(", ")).filter(|k| !k.is_empty()).map(|k| t!("Also {k}."))).collect::<Vec<_>>().join(" "))))
            .child(v_flex().gap_2().child(title(t!("Window")))
                .child(Switch::new("remember-window").checked(remember).label(t!("Open where and as large as it was last time")).on_click(cx.listener(|this, v: &bool, _, cx| {
                    if let Err(e) = this.services.store.set_setting(window::REMEMBER, v) { this.fail(e, cx) }
                    cx.notify()
                }))))
    }

    pub(super) fn scripts_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (on, dir) = (scripts::enabled(&self.services.store), scripts::folder(cx));
        let found = if on { scripts::find(&dir) } else { vec![] };
        v_flex().gap_4()
            .child(Switch::new("scripts").checked(on).label(t!("Offer my scripts for conversations")).on_click(cx.listener(|this, v: &bool, _, cx| {
                if *v { if let Err(e) = scripts::ensure(&scripts::folder(cx)) { return this.fail(e, cx) } }
                if let Err(e) = this.services.store.set_setting(scripts::ENABLED, v) { this.fail(e, cx) }
                cx.notify()
            })))
            .child(div().text_color(c.muted_foreground).child(t!("Programs you put in the scripts folder appear when you right-click a conversation, and in the command palette. One runs only when you pick it, and gets the text of the conversations you picked it for. It can do anything you can do on {here}, so only add scripts you trust.", here = crate::words::here())))
            .child(h_flex().child(Button::new("open-scripts").small().label(t!("Open scripts folder")).on_click(cx.listener(|this, _, _, cx| {
                let dir = scripts::folder(cx);
                match scripts::ensure(&dir) { Ok(()) => cx.open_with_system(&dir), Err(e) => this.fail(e, cx) }
            }))))
            .when(on, |d| d.child(v_flex().gap_1().child(div().font_weight(FontWeight::MEDIUM).child(if found.is_empty() { t!("No scripts yet. The README in the folder explains how to add one.") } else { t!("Your scripts") }))
                .children(found.into_iter().map(|s| div().text_color(c.muted_foreground).child(s.name)))))
    }
}
