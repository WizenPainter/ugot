//! The calendars themselves, in the sidebar where the accounts are otherwise: shown or hidden, their names and colors.

use super::*;
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{sync::Source, Origin};
use ugot_core::lang::mark;

const COLORS: [(&str, u32); 8] = [(mark("Blue"), 0x4A90E2), (mark("Green"), 0x34A877), (mark("Red"), 0xE2694A), (mark("Purple"), 0x9B6BDF), (mark("Yellow"), 0xD99A2B), (mark("Pink"), 0xD8568F), (mark("Turquoise"), 0x3AA6B9), (mark("Grey"), 0x7A8794)];

impl Ugot {
    /// The same without the mouse, for the palette.
    pub(in crate::views) fn calendar_entries(&self) -> Vec<Entry> {
        self.cal.calendars.iter().flat_map(|k| {
            let (id, shown, name) = (k.id, k.shown, k.name.clone());
            [Entry::new(t!("Calendar"), if shown { t!("Hide {name}||a calendar") } else { t!("Show {name}||a calendar") }, move |this: &mut Ugot, _: &mut Window, cx: &mut Context<Ugot>| this.show_calendar(id, !shown, cx)).words("calendar toggle visible"),
                Entry::new(t!("Calendar"), t!("Name and color of {name}"), move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| this.change_calendar(id, window, cx)).words("calendar rename remove delete")]
        }).collect()
    }
    fn show_calendar(&mut self, id: i64, shown: bool, cx: &mut Context<Self>) { let r = self.store.show_calendar(id, shown); self.check(r, cx); self.cal.stale = true; cx.notify() }
    pub(in crate::views) fn calendar_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (c, rail) = (cx.theme().colors, self.side.rail);
        if self.cal.calendars.is_empty() { self.home_calendar(); }
        let rows: Vec<AnyElement> = self.cal.calendars.iter().map(|k| {
            let (id, shown, color) = (k.id, k.shown, Hsla::from(rgb(k.color)));
            let said = if shown { t!("{}, shown||a calendar", k.name) } else { t!("{}, hidden||a calendar", k.name) };
            let name = k.name.clone();
            h_flex().id(("calendar-row", id as usize)).role(Role::CheckBox).aria_label(said).aria_toggled(if shown { Toggled::True } else { Toggled::False }).test_support().group("calendar-row").h(px(28.)).flex_none().gap_2().px_2().rounded_md().cursor_pointer().when(rail, |d| d.justify_center().px_0()).hover(|s| s.bg(c.sidebar_accent))
                .child(div().flex_none().size(px(13.)).rounded(px(4.)).border_1().border_color(color).flex().items_center().justify_center().when(shown, |d| d.bg(color).child(Icon::new(IconName::Check).size(px(9.)).text_color(white()))))
                .when(!rail, |d| d.child(div().flex_1().min_w_0().truncate().when(!shown, |d| d.text_color(c.muted_foreground)).child(k.name.clone()))
                    .child(div().invisible().group_hover("calendar-row", |s| s.visible()).child(Button::new(("calendar-more", id as usize)).ghost().xsmall().icon(IconName::Pencil).accessibility_label(t!("Name and color of {name}")).on_click(cx.listener(move |this, _, window, cx| { cx.stop_propagation(); this.change_calendar(id, window, cx) })))))
                .when(rail, |d| { let name = name.clone(); d.tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)) })
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| this.change_calendar(id, window, cx)))
                .on_click(cx.listener(move |this, _, _, cx| this.show_calendar(id, !shown, cx))).into_any_element()
        }).collect();
        // What cannot be reached says so where its calendars are, and what to do is one click away.
        let bad: Vec<AnyElement> = self.store.calendar_sources().unwrap_or_default().into_iter().filter_map(|s| s.error.clone().map(|e| (s, e))).map(|(s, e)| {
            let said = format!("{}: {e}", s.title);
            h_flex().id(("calendar-trouble", s.id as usize)).role(Role::Button).aria_label(said.clone()).test_support().px_2().py_1().gap_2().items_start().rounded_md().cursor_pointer().text_xs().text_color(c.danger).hover(|d| d.bg(c.sidebar_accent))
                .child(Icon::new(IconName::CircleAlert).size(px(13.))).when(!rail, |d| d.child(div().flex_1().min_w_0().line_clamp(3).child(said)))
                .on_click(cx.listener(move |this, _, window, cx| this.source_step(&s, window, cx))).into_any_element()
        }).collect();
        v_flex().id("calendars").px_3().child(h_flex().pt_4().pb_1().text_xs().text_color(c.muted_foreground).map(|d| if rail { d.justify_center() } else { d.px_2().justify_between().child(t!("Calendars")) })
                .child(Button::new("calendar-add").ghost().xsmall().icon(IconName::Plus).tooltip(t!("Add calendar")).accessibility_label(t!("Add calendar")).on_click(cx.listener(|this, _, window, cx| this.add_calendar(window, cx)))))
            .children(rows).children(bad).into_any_element()
    }
    pub(super) fn new_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.check(self.store.add_calendar(t!("New calendar")), cx) else { return };
        self.cal.calendars = self.store.calendars().unwrap_or_default();
        self.go_calendar(window, cx);
        self.change_calendar(id, window, cx)
    }
    /// A place that calendars come from: look again, or take them away.
    fn source_step(&mut self, s: &Source, window: &mut Window, cx: &mut Context<Self>) {
        let (id, gone) = (s.id, s.clone());
        let entries = vec![
            Entry::new(t!("Calendar"), t!("Try again now"), move |this, _, cx| {
                let Some(e) = this.engine() else { return };
                cx.spawn(async move |this, cx| { let r = e.refresh_calendars(id).await; let _ = this.update(cx, |this, cx| { this.cal.stale = true; match r { Ok(s) => this.say(t!("{} is up to date||calendars", s.title), None, false, cx), Err(e) => this.say(e.to_string(), None, true, cx) } }); }).detach();
            }),
            Entry::new(t!("Calendar"), t!("Connect again…"), |this, window, cx| this.add_calendar(window, cx)),
            Entry::new(t!("Calendar"), t!("Remove from Ugot…"), move |this, window, cx| this.forget_calendars(&gone, window, cx)),
        ];
        palette::show(self, Step { title: s.title.clone().into(), entries, ..Default::default() }, window, cx)
    }
    fn change_calendar(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(k) = self.cal.calendars.iter().find(|k| k.id == id).cloned() else { return };
        let set = move |name: String, color: u32| move |this: &mut Ugot, _: &mut Window, cx: &mut Context<Ugot>| { let r = this.store.change_calendar(id, &name, color); this.check(r, cx); this.cal.stale = true; cx.notify() };
        let mut entries: Vec<Entry> = COLORS.iter().map(|(n, color)| Entry::new(t!("Color"), ugot_core::lang::tr(n), set(k.name.clone(), *color)).hint(if *color == k.color { t!("now||what is chosen") } else { "" })).collect();
        let first = self.cal.calendars.iter().filter(|k| k.origin == Origin::Ugot).map(|k| k.id).min();
        if k.origin == Origin::Ugot && first != Some(id) {
            let name = k.name.clone();
            entries.push(Entry::new(t!("Calendar"), t!("Delete this calendar…"), move |this, window, cx| this.confirm(t!("Delete {name} and everything in it?"), t!("This cannot be undone."), t!("Delete"), move |this, _, cx| { let r = this.store.delete_calendar(id); this.check(r, cx); (this.cal.stale, this.cal.chosen) = (true, None); cx.notify() }, window, cx)));
        }
        for s in self.store.calendar_sources().unwrap_or_default().into_iter().filter(|s| k.source_id == Some(s.id)) {
            entries.push(Entry::new(t!("Calendar"), t!("Remove the calendars of {}…", s.title), move |this, window, cx| this.forget_calendars(&s, window, cx)));
        }
        let s = Step { title: k.name.clone().into(), placeholder: t!("A color, or another name").into(), entries, typed: Some(Rc::new(move |text| vec![Entry::new(t!("Name"), t!("Call it “{}”", format::shorten(text.trim(), 60)), set(text.trim().to_string(), k.color))])), ..Default::default() };
        palette::show(self, s, window, cx)
    }
}
