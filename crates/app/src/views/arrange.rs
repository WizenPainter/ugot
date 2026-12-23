//! Changing what the sidebar lists under Accounts: dragging, naming, making
//! and dissolving groups. Everything here can be undone.

use crate::app::{Ugot, Undoable};
use crate::theme::px;
use ugot_core::groups::{is_inside, path, tree, Arrangement, Line};
use ugot_core::{Group, Item, Spot, Store};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::time::Duration;

/// Setting, `bool`: only the icons are shown.
const RAIL: &str = "sidebar_rail";
/// How long something has to be held over a collapsed group to open it.
const OPENS_AFTER: Duration = Duration::from_millis(600);

actions!(sidebar, [Cancel]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Cancel, Some("Naming"))]) }

#[derive(Default)]
pub struct Side {
    pub rail: bool,
    pub(super) naming: Option<Naming>,
    /// Where what is being dragged would go now.
    drop: Option<Spot>,
    /// The visible part of the list. Lines that are scrolled away have a place too, outside of it.
    area: Bounds<Pixels>,
    opening: Option<Task<()>>,
}
impl Side { pub fn new(store: &Store) -> Self { Self { rail: store.setting(RAIL).ok().flatten().unwrap_or(false), ..Self::default() } } }

pub(super) struct Naming { pub item: Item, pub input: Entity<InputState>, /// How it was before the group was made.
    fresh: Option<Arrangement>, _sub: Subscription }

pub(super) struct Carried { pub item: Item, pub name: SharedString }
impl Carried { pub(super) fn ghost(&self, cx: &mut App) -> Entity<Ghost> { let name = self.name.clone(); cx.new(|_| Ghost(name)) } }
pub(super) struct Ghost(SharedString);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        div().px_3().py_1().rounded_md().shadow_md().border_1().border_color(c.border).bg(c.background).text_color(c.foreground).text_size(px(13.5)).child(self.0.clone())
    }
}

/// Where a drop on a line goes. `at` is how far down the line the pointer is, from 0 to 1.
fn spot(line: &Line, collapsed: bool, at: f32) -> Spot {
    match line.item {
        Item::Group(_) if at < 0.3 => Spot::Before(line.item),
        Item::Group(_) if at > 0.7 && collapsed => Spot::After(line.item),
        Item::Group(id) => Spot::Into(Some(id)),
        Item::Account(_) if at < 0.5 => Spot::Before(line.item),
        Item::Account(_) => Spot::After(line.item),
    }
}

impl Ugot {
    /// The lines under Accounts, and whether each can be seen or is in a collapsed group.
    pub(crate) fn lines(&self) -> Vec<(Line, bool)> {
        let shut = |mut p: Option<i64>| { while let Some(g) = p.and_then(|id| self.groups.iter().find(|g| g.id == id)) { if g.collapsed { return true } p = g.parent } false };
        tree(&self.groups, &self.accounts).into_iter().map(|l| (l, !shut(l.parent))).collect()
    }
    pub(super) fn group(&self, id: i64) -> Option<&Group> { self.groups.iter().find(|g| g.id == id) }
    pub(super) fn item_name(&self, item: Item) -> String {
        match item { Item::Group(id) => self.group(id).map(|g| g.name.clone()), Item::Account(id) => self.accounts.iter().find(|a| a.id == id).map(|a| a.title().to_string()) }.unwrap_or_default()
    }

    pub(super) fn arrange(&mut self, done: impl Into<SharedString>, change: impl FnOnce(&Store) -> ugot_core::Result<()>, cx: &mut Context<Self>) {
        let look = |s: &Store| -> ugot_core::Result<_> { let g = s.groups()?; Ok((tree(&g, &s.accounts()?), g.into_iter().map(|g| (g.id, g.name)).collect::<std::collections::BTreeMap<_, _>>())) };
        let s = &self.store;
        let r = s.arrangement().and_then(|before| { let old = look(s)?; change(s)?; Ok((before, old != look(s)?)) });
        match r {
            Ok((before, true)) => self.say(done, Some(Undoable::Groups(before)), false, cx),
            Ok(_) => {}
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
        self.reload(cx);
    }
    pub(super) fn move_to(&mut self, item: Item, to: Spot, cx: &mut Context<Self>) {
        let parent = match to { Spot::Into(p) => p, Spot::Before(i) | Spot::After(i) => self.lines().iter().find(|l| l.0.item == i).and_then(|l| l.0.parent) };
        let (name, into) = (self.item_name(item), path(&self.groups, parent));
        self.arrange(if into.is_empty() { format!("Moved {name}") } else { format!("Moved {name} to {into}") }, |s| s.move_item(item, to), cx)
    }
    pub(super) fn dissolve(&mut self, id: i64, cx: &mut Context<Self>) {
        let name = self.item_name(Item::Group(id));
        self.arrange(format!("{name} is dissolved. Its accounts and mail stay"), |s| s.dissolve_group(id), cx)
    }
    pub(super) fn collapse(&mut self, id: i64, collapsed: bool, cx: &mut Context<Self>) {
        if let Err(e) = self.store.collapse_group(id, collapsed) { self.say(e.to_string(), None, true, cx) }
        self.reload(cx)
    }
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.side.rail = !self.side.rail;
        if let Err(e) = self.store.set_setting(RAIL, &self.side.rail) { self.say(e.to_string(), None, true, cx) }
        cx.notify()
    }

    // ------------------------------------------------------------- naming

    /// Makes a group and lets the user type its name where it stands. `with` goes into it right away.
    pub fn new_group(&mut self, parent: Option<i64>, with: Option<Item>, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_naming(true, cx);
        let s = &self.store;
        let made = s.arrangement().and_then(|before| {
            let id = s.add_group("New group", parent)?;
            if let Some(i) = with { s.move_item(Item::Group(id), Spot::Before(i))?; s.move_item(i, Spot::Into(Some(id)))? }
            Ok((id, before))
        });
        match made {
            Ok((id, before)) => {
                // Or it could not be seen.
                if let Some(p) = parent { let _ = self.store.collapse_group(p, false); }
                self.reload(cx);
                self.rename(Item::Group(id), Some(before), window, cx)
            }
            Err(e) => self.say(e.to_string(), None, true, cx),
        }
    }
    pub(super) fn rename(&mut self, item: Item, fresh: Option<Arrangement>, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_naming(true, cx);
        if self.side.rail { self.toggle_sidebar(cx) }
        let name = self.item_name(item);
        let input = cx.new(|cx| { let mut s = InputState::new(window, cx).placeholder("Name"); s.set_value(name, window, cx); s.select_all(window, cx); s.focus(window, cx); s });
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { .. } => { this.finish_naming(true, cx); this.focus.focus(window, cx) }
            InputEvent::Blur => this.finish_naming(true, cx),
            _ => {}
        });
        self.side.naming = Some(Naming { item, input, fresh, _sub: sub });
        cx.notify()
    }
    pub(super) fn finish_naming(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(n) = self.side.naming.take() else { return };
        let name = n.input.read(cx).value().trim().to_string();
        let same = name.is_empty() || name == self.item_name(n.item);
        match (n.item, n.fresh) {
            (_, Some(before)) if !keep => { if let Err(e) = self.store.arrange(&before) { self.say(e.to_string(), None, true, cx) } }
            (Item::Group(id), Some(before)) => {
                let r = if same { Ok(()) } else { self.store.rename_group(id, &name) };
                self.say(match &r { Ok(()) => "Group created".into(), Err(e) => e.to_string() }, Some(Undoable::Groups(before)), r.is_err(), cx)
            }
            _ if !keep || same => {}
            (Item::Group(id), None) => return self.arrange(format!("Renamed to {name}"), |s| s.rename_group(id, &name), cx),
            (Item::Account(id), _) => {
                let group = self.accounts.iter().find(|a| a.id == id).map(|a| a.group.clone()).unwrap_or_default();
                if let Err(e) = self.store.set_account_place(id, &name, &group) { self.say(e.to_string(), None, true, cx) }
            }
        }
        self.reload(cx);
    }

    // ----------------------------------------------------------- dragging

    pub(super) fn drag_area(&mut self, visible: Bounds<Pixels>) { self.side.area = visible }
    pub(super) fn drag_over_line(&mut self, line: Line, carried: Item, bounds: Bounds<Pixels>, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !bounds.contains(&at) || !self.side.area.contains(&at) { return }
        let shut = matches!(line.item, Item::Group(id) if self.group(id).is_some_and(|g| g.collapsed));
        let to = spot(&line, shut, (at.y - bounds.top()) / bounds.size.height);
        let parent = if let Spot::Into(p) = to { p } else { line.parent };
        // Next to itself changes nothing, and a group cannot go into itself.
        let fine = line.item != carried && !matches!(carried, Item::Group(id) if is_inside(&self.groups, parent, id));
        self.drop_at(fine.then_some(to), if let (true, Spot::Into(id)) = (shut, to) { id } else { None }, cx)
    }
    pub(super) fn drag_over_rest(&mut self, bounds: Bounds<Pixels>, at: Point<Pixels>, cx: &mut Context<Self>) {
        if bounds.contains(&at) && self.side.area.contains(&at) { self.drop_at(Some(Spot::Into(None)), None, cx) }
    }
    pub(super) fn drop_at(&mut self, to: Option<Spot>, open: Option<i64>, cx: &mut Context<Self>) {
        if self.side.drop == to { return }
        self.side.drop = to;
        self.side.opening = open.map(|id| cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OPENS_AFTER).await;
            let _ = this.update(cx, |this, cx| if cx.has_active_drag() && this.side.drop == Some(Spot::Into(Some(id))) { this.collapse(id, false, cx) });
        }));
        cx.notify()
    }
    pub(super) fn dropped(&mut self, item: Item, cx: &mut Context<Self>) {
        self.side.opening = None;
        if let Some(to) = self.side.drop.take() { self.move_to(item, to, cx) }
        cx.notify()
    }
    /// Whether there was something to cancel.
    pub fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        (self.side.drop, self.side.opening) = (None, None);
        cx.stop_active_drag(window)
    }
    /// What to mark while dragging.
    pub(super) fn drop_mark(&self, cx: &App) -> Option<Spot> { self.side.drop.filter(|_| cx.has_active_drag()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn the_part_of_the_line_decides() {
        let (g, a) = (Item::Group(1), Item::Account(2));
        let line = |item| Line { item, parent: None, depth: 0 };
        assert_eq!([0.1, 0.5, 0.9].map(|y| spot(&line(g), true, y)), [Spot::Before(g), Spot::Into(Some(1)), Spot::After(g)]);
        // Below the name of an open group is its inside.
        assert_eq!(spot(&line(g), false, 0.9), Spot::Into(Some(1)));
        assert_eq!([0.1, 0.9].map(|y| spot(&line(a), false, y)), [Spot::Before(a), Spot::After(a)]);
    }
}
