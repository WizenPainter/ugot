use super::arrange::{Cancel, Carried};
use super::{menu, tint};
use crate::app::{Ugot, Place, Scope};
use crate::commands::{key_label, Cmd};
use ugot_core::groups::Line;
use ugot_core::{Item, Spot, View};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

/// Wide enough for the three window buttons, whose size does not follow ours.
const RAIL: Pixels = gpui_kit::px(if cfg!(target_os = "macos") { 78. } else { 56. });

/// Not on top of the menu that a right click just opened here.
fn tip(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| if window.context_stack().iter().any(|c| c.contains("PopupMenu")) { cx.new(|_| Empty).into() } else { Tooltip::new(text.clone()).build(window, cx) }
}

impl Ugot {
    pub(super) fn sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let rail = self.side.rail;
        let mut places = vec![
            (Place::Mail(View::Inbox), t!("Inbox"), IconName::Inbox, self.unread_in(&self.scope, None)),
            (Place::Mail(View::Starred), t!("Starred||the folder"), IconName::Star, 0),
            (Place::Mail(View::Snoozed), t!("Snoozed"), IconName::Clock, 0),
            (Place::Drafts, t!("Drafts"), IconName::Pencil, self.drafts.len()),
        ];
        if self.waiting_out() > 0 { places.push((Place::Outbox, t!("Outbox"), IconName::Send, self.waiting_out())) }
        if !self.waiting.is_empty() { places.push((Place::Reminders, t!("Waiting for a reply"), IconName::Bell, self.waiting.iter().filter(|r| r.due).count())) }
        places.extend([
            (Place::Mail(View::Sent), t!("Sent"), IconName::Forward, 0),
            (Place::Mail(View::Archive), t!("Archive||the folder"), IconName::Archive, 0),
            (Place::Mail(View::Spam), t!("Spam"), IconName::ShieldAlert, 0),
            (Place::Mail(View::Trash), t!("Trash"), IconName::Trash, 0),
        ]);
        // Beside the days the calendars need the room more than the mail that is put away. Any other place brings it back.
        if self.place == Place::Calendar && window.viewport_size().height < px(930.) { places.retain(|p| !matches!(p.0, Place::Mail(View::Sent | View::Archive | View::Spam | View::Trash))) }
        let row = |id: ElementId, name: &str, on: bool| h_flex().id(id).role(Role::Button).aria_label(name.to_string()).aria_selected(on).h(px(30.)).flex_none().relative().px_2().gap_2().rounded_md().cursor_pointer()
            .when(rail, |d| d.justify_center().px_0())
            .when(on, |d| d.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground).font_weight(FontWeight::MEDIUM))
            .hover(|s| s.bg(theme.sidebar_accent)).test_support();
        let count = |n: usize| div().flex_none().text_xs().text_color(theme.muted_foreground).when(n > 0, |d| d.child(n.to_string()));
        // On the rail a dot stands for the number, which is in the tooltip.
        let dot = |n: usize| (n > 0).then(|| div().absolute().top(px(5.)).left_1_2().ml(px(7.)).size(px(6.)).rounded_full().bg(theme.primary));
        let with = |name: &str, n: usize, key: String| [name.to_string(), if n > 0 { n.to_string() } else { String::new() }, key].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
        let (place, me, unsent) = (self.place, cx.weak_entity(), self.status.known.failed());
        let toggle = Button::new("toggle-sidebar").ghost().small().icon(IconName::PanelLeft).tooltip(format!("{}  {}", if rail { t!("Show sidebar") } else { t!("Shrink sidebar") }, key_label(Cmd::Sidebar)))
            .accessibility_label(if rail { t!("Show sidebar") } else { t!("Shrink sidebar") }).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Sidebar, window, cx)));
        // Written out, because nobody finds a key that is not shown.
        let key = key_label(Cmd::Palette);
        let palette = Button::new("palette").small().accessibility_label(t!("Command palette")).tooltip(with(t!("Do anything by typing its name"), 0, key.clone())).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Palette, window, cx)));
        let palette = if rail || key.is_empty() || key.chars().count() > if cfg!(target_os = "macos") { 5 } else { 8 } { palette.ghost().icon(IconName::Search) } else { palette.outline().label(key) };
        let (right, below) = if rail { (None, Some(v_flex().items_center().gap_2().child(toggle).child(palette))) } else { (Some(h_flex().gap_1().child(palette).child(toggle)), None) };
        let compose = Button::new("compose").primary().icon(IconName::Pencil).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::Compose, window, cx)));
        let foot = |id: &'static str, name: &'static str, icon: IconName, on: bool, cmd: Cmd, cx: &mut Context<Self>| row(id.into(), name, on).child(Icon::new(icon).small().flex_none())
            .when(!rail, |d| d.child(div().flex_1().min_w_0().truncate().child(name))).tooltip(tip(with(name, 0, key_label(cmd)))).on_click(cx.listener(move |this, _, window, cx| this.run(cmd, window, cx)));
        let calendar = foot("calendar", t!("Calendar"), IconName::CalendarDays, self.place == Place::Calendar, Cmd::GoCalendar, cx);
        let (ask, settings) = (foot("ask", t!("Ask your mail"), IconName::Sparkles, self.asking, Cmd::Ask, cx), foot("settings", t!("Settings"), IconName::Settings, self.settings.is_some(), Cmd::Settings, cx));

        // So that nobody takes it for the real one.
        let trial = crate::TRIAL.then(|| h_flex().id("trial").role(Role::Label).aria_label(t!("Trial")).flex_none().h(px(24.)).px_2().mb_1().rounded_md().bg(theme.primary.opacity(0.14)).text_color(theme.primary).text_xs().font_weight(FontWeight::SEMIBOLD).when(rail, |d| d.justify_center().px_0())
            .child(div().min_w_0().truncate().child(t!("Trial"))).tooltip(tip(t!("This is a trial of Ugot. Its mail, calendars and passwords are apart from those of the Ugot you installed.").into())).test_support());

        v_flex().id("sidebar").test_support().w(if rail { RAIL } else { crate::theme::column(212.) }).flex_none().h_full().bg(theme.sidebar).text_color(theme.sidebar_foreground)
            // Room for the window buttons; also where the window is dragged from.
            .child(h_flex().h(if rail && cfg!(not(target_os = "macos")) { px(12.) } else { px(44.).max(gpui_kit::px(36.)) }).flex_none().px_3().justify_end().map(crate::window::strip).children(right))
            .child(v_flex().flex_none().items_center().gap_2().px_3().pb_3().children(below)
                .child(if rail { compose.tooltip(with(t!("New message"), 0, key_label(Cmd::Compose))).accessibility_label(t!("New message")) } else { compose.w_full().label(t!("New message")).tooltip(with(t!("New message"), 0, key_label(Cmd::Compose))) }))
            // Folders and accounts scroll together: in a small window the accounts would have no room of their own.
            .child(v_flex().id("sidebar-body").test_support().flex_1().min_h_0().overflow_y_scroll()
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Carried>, _, _| this.drag_area(e.bounds)))
                .child(v_flex().flex_none().px_3().gap(px(1.)).children(places.into_iter().map(|(p, label, icon, n)| {
                    row(ElementId::Name(label.into()), label, p == place).child(Icon::new(icon).small().flex_none())
                        .map(|d| if rail { d.children(dot(if p == Place::Drafts { 0 } else { n }).map(|d| if p == Place::Outbox && unsent > 0 { d.bg(theme.danger) } else { d }))} else { d.child(div().flex_1().min_w_0().truncate().child(label)).map(|d| if p == Place::Outbox && unsent > 0 { d.child(Icon::new(IconName::CircleAlert).small().text_color(theme.danger)) } else { d }).child(count(n)) })
                        .tooltip(tip(with(label, n, String::new())))
                        .on_click(cx.listener(move |this, _, window, cx| this.go(p, this.scope.clone(), window, cx)))
                        .context_menu(menu::place(p, &me))
                })))
                .when(self.place == Place::Calendar, |d| d.child(self.calendar_list(window, cx)))
                .when(self.place != Place::Calendar, |d| d.child(h_flex().flex_none().pt_4().pb_1().text_xs().text_color(theme.muted_foreground).map(|d| if rail { d.justify_center() } else { d.pl_5().pr_3().child(div().flex_1().min_w_0().truncate().child(t!("Accounts"))) })
                    .child(Button::new("add").ghost().xsmall().icon(IconName::Plus).tooltip(t!("Add an account or group")).accessibility_label(t!("Add account or group")).dropdown_menu(menu::add(&me))))
                .child(self.account_list(cx))))
            .child(v_flex().flex_none().px_3().py_3().gap(px(1.)).children(trial).children(self.update_line(rail, cx)).children(self.next_line(cx)).children(self.status_line(cx)).child(calendar).child(ask).child(settings))
    }

    fn account_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rail = self.side.rail;
        let mut lines: Vec<Option<Line>> = self.lines().into_iter().filter(|l| l.1).map(|l| Some(l.0)).collect();
        if self.accounts.len() > 1 { lines.insert(0, None) }
        let rows: Vec<AnyElement> = lines.into_iter().enumerate().map(|(i, l)| self.account_line(i as u8, l, cx)).collect();
        v_flex().id("accounts").px_3().flex_1()
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Carried>, _, cx| if !e.bounds.contains(&e.event.position) { this.drop_at(None, None, cx) }))
            .on_drop(cx.listener(|this, c: &Carried, _, cx| this.dropped(c.item, cx)))
            .children(rows)
            .child(div().id("accounts-rest").flex_1().min_h(px(if rail { 8. } else { 14. }))
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Carried>, _, cx| this.drag_over_rest(e.bounds, e.event.position, cx)))
                .when(self.drop_mark(cx) == Some(Spot::Into(None)), |d| d.border_t_2().border_color(cx.theme().primary)))
    }

    /// One line under Accounts; `None` is all of them.
    fn account_line(&self, i: u8, line: Option<Line>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().colors;
        let (rail, me) = (self.side.rail, cx.weak_entity());
        let scope = match line.map(|l| l.item) { None => Scope::All, Some(Item::Group(id)) => Scope::Group(id), Some(Item::Account(id)) => Scope::Account(id) };
        let account = if let Scope::Account(id) = scope { self.accounts.iter().find(|a| a.id == id) } else { None };
        let group = if let Scope::Group(id) = scope { self.group(id) } else { None };
        let name: SharedString = line.map_or(t!("All accounts").into(), |l| self.item_name(l.item).into());
        let (n, on, key) = (self.unread_in(&scope, None), self.scope == scope, key_label(Cmd::Scope(i)));
        let bad = account.and_then(|a| Some((a.clone(), self.account_problem(a)?)));
        let tone = bad.as_ref().map_or(theme.danger, |b| Self::level_color(b.1.0, cx));
        let hint = match account { Some(a) if !a.label.is_empty() => format!("{name}  {}", a.email), _ => name.to_string() };
        let hint = if rail && n > 0 { format!("{hint}  {n}  {key}") } else { format!("{hint}  {key}") };
        let naming = self.side.naming.as_ref().filter(|x| line.is_some_and(|l| l.item == x.item)).map(|x| x.input.clone());
        let mark = self.drop_mark(cx).filter(|_| line.is_some());
        let into = matches!((mark, group), (Some(Spot::Into(Some(id))), Some(g)) if g.id == id);
        let edge = match (mark, line) { (Some(Spot::Before(x)), Some(l)) if x == l.item => Some(true), (Some(Spot::After(x)), Some(l)) if x == l.item => Some(false), _ => None };
        let depth = line.map_or(0, |l| l.depth);

        let row = h_flex().id(ElementId::Name(match &scope { Scope::All => "scope-all".into(), Scope::Group(id) => format!("scope-group-{id}").into(), Scope::Account(id) => format!("scope-account-{id}").into() }))
            .role(Role::Button).aria_label(name.clone()).aria_selected(on).test_support().h(px(30.)).w_full().relative().gap_2().rounded_md().cursor_pointer()
            .map(|d| if rail { d.justify_center() } else { d.pr_2().pl(px(if group.is_some() { 4. } else { 8. } + 14. * depth as f32)) })
            .when(on, |d| d.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground).font_weight(FontWeight::MEDIUM))
            .hover(|s| s.bg(theme.sidebar_accent))
            .when(into, |d| d.bg(theme.primary.opacity(0.25)).border_1().border_color(theme.primary))
            .when_some(edge, |d, top| d.child(div().absolute().right_0().h(px(2.)).left(px(if rail { 0. } else { 8. + 14. * depth as f32 })).map(|d| if top { d.top(px(-1.)) } else { d.bottom(px(-1.)) }).rounded_full().bg(theme.primary)))
            .map(|d| match (account, group) {
                (Some(a), _) if rail => d.child(div().flex().items_center().justify_center().size(px(20.)).rounded_full().bg(tint(a.id)).text_color(white()).text_size(px(11.)).child(name.chars().next().unwrap_or('?').to_uppercase().to_string())),
                (Some(a), _) => d.child(div().flex_none().size(px(8.)).rounded_full().bg(tint(a.id))),
                (_, Some(g)) => {
                    let (id, shut) = (g.id, g.collapsed);
                    let turn = div().id("turn").flex_none().role(Role::Button).aria_label(if shut { t!("Expand {name}") } else { t!("Collapse {name}") }).flex().items_center().justify_center().h_full().w(px(16.)).text_color(theme.muted_foreground)
                        .hover(|s| s.text_color(theme.sidebar_foreground)).child(Icon::new(if shut { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)))
                        .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.collapse(id, !shut, cx) }));
                    if rail { d.child(div().absolute().left(px(-9.)).h_full().child(turn)).child(Icon::new(IconName::Folder).small()) } else { d.gap_1().child(turn).child(Icon::new(IconName::Folder).small().flex_none()) }
                }
                _ if rail => d.child(Icon::new(IconName::Mail).small()),
                _ => d,
            });
        if let Some(input) = naming {
            return div().key_context("Naming").on_action(cx.listener(|this, _: &Cancel, window, cx| { this.finish_naming(false, cx); this.focus.focus(window, cx) }))
                .child(row.child(Input::new(&input).xsmall().flex_1().aria_label(t!("Name")))).into_any_element();
        }
        let (go, item) = (scope.clone(), line.map(|l| l.item));
        let row = row.map(|d| if rail {
                d.when(n > 0, |d| d.child(div().absolute().top(px(4.)).left_1_2().ml(px(8.)).size(px(7.)).rounded_full().bg(theme.primary).border_1().border_color(theme.sidebar)))
                    .when(bad.is_some(), |d| d.child(div().absolute().bottom(px(2.)).left_1_2().ml(px(6.)).child(Icon::new(IconName::CircleAlert).xsmall().text_color(tone))))
            } else {
                d.child(div().flex_1().min_w_0().truncate().child(name.clone())).children(account.and_then(|a| self.folder_toggle(a.id, cx)))
                    .map(|d| if bad.is_some() { d.child(Icon::new(IconName::CircleAlert).small().flex_none().text_color(tone)) } else { d.child(div().flex_none().text_xs().text_color(theme.muted_foreground).when(n > 0, |d| d.child(n.to_string()))) })
            })
            .tooltip(tip(hint))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| match item {
                Some(i) if e.click_count() == 2 => this.rename(i, None, window, cx),
                _ => this.go(this.place, go.clone(), window, cx),
            }))
            .when_some(line, |d, l| d.on_drag(Carried { item: l.item, name: name.clone() }, |c, _, _, cx| c.ghost(cx))
                .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Carried>, _, cx| { let c = e.drag(cx).item; this.drag_over_line(l, c, e.bounds, e.event.position, cx) })))
            .context_menu(menu::scope(scope, i, &me));
        v_flex().flex_none().child(row)
            .children(account.filter(|_| !rail).and_then(|a| self.folder_tree(a.id, 8. + 14. * depth as f32, cx)))
            .when_some(bad.filter(|_| !rail), |d, (a, (_, text))| d.child(div().id(("problem", i as usize)).cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.mend(a.clone(), window, cx)))
                .pl(px(24. + 14. * depth as f32)).pr_2().pb_1().text_xs().text_color(theme.muted_foreground).child(text)))
            .into_any_element()
    }
}
