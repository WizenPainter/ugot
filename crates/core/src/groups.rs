//! Groups of accounts, which can be inside each other, and the order of both
//! in the sidebar. None of this touches mail.

use crate::*;
use rusqlite::{params, Connection};

/// How many groups can be inside each other. Deeper ones have no room for a name in the sidebar.
pub const MAX_DEPTH: usize = 4;
const MAX_NAME: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group { pub id: i64, pub name: String, pub parent: Option<i64>, pub collapsed: bool, position: i64 }

/// What a group can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item { Group(i64), Account(i64) }

/// Where to put something. `Into(None)` is the end of the outermost level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot { Into(Option<i64>), Before(Item), After(Item) }

/// One line of the tree, `depth` groups deep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line { pub item: Item, pub parent: Option<i64>, pub depth: usize }

/// How everything was, for undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement { groups: Vec<Group>, accounts: Vec<(i64, Option<i64>, i64)> }

/// Everything in the order of the sidebar, also what is in collapsed groups.
pub fn tree(groups: &[Group], accounts: &[Account]) -> Vec<Line> {
    fn level(parent: Option<i64>, depth: usize, groups: &[Group], accounts: &[Account], out: &mut Vec<Line>) {
        if depth > MAX_DEPTH { return }
        let mut here: Vec<_> = groups.iter().filter(|g| g.parent == parent).map(|g| (g.position, 0, g.id, Item::Group(g.id)))
            .chain(accounts.iter().filter(|a| a.group_id == parent).map(|a| (a.position, 1, a.id, Item::Account(a.id)))).collect();
        here.sort_by_key(|x| (x.0, x.1, x.2));
        for (.., item) in here {
            out.push(Line { item, parent, depth });
            if let Item::Group(id) = item { level(Some(id), depth + 1, groups, accounts, out) }
        }
    }
    let mut out = vec![];
    level(None, 0, groups, accounts, &mut out);
    out
}
/// Whether `group` is `outer` or somewhere inside it.
pub fn is_inside(groups: &[Group], mut group: Option<i64>, outer: i64) -> bool {
    for _ in 0..=MAX_DEPTH {
        let Some(id) = group else { return false };
        if id == outer { return true }
        group = groups.iter().find(|g| g.id == id).and_then(|g| g.parent);
    }
    false
}
/// The names from the outside in: `Work/Clients`.
pub fn path(groups: &[Group], mut group: Option<i64>) -> String {
    let mut names = vec![];
    while let Some(g) = group.and_then(|id| groups.iter().find(|g| g.id == id)).filter(|_| names.len() < MAX_DEPTH) { names.insert(0, g.name.as_str()); group = g.parent }
    names.join("/")
}
/// The accounts meant by an address, an account's name, or a group's name or path, with those in the groups inside it.
pub fn accounts_called(accounts: &[Account], name: &str) -> Vec<i64> {
    let name = name.trim().trim_matches('/').to_lowercase();
    if name.is_empty() { return vec![]; }
    let by = |f: &dyn Fn(&Account) -> bool| accounts.iter().filter(|a| f(a)).map(|a| a.id).collect::<Vec<_>>();
    let under = |a: &Account| format!("{}/", a.group.to_lowercase());
    // From the outside first; then a group that is itself inside another, by its own name.
    [by(&|a| a.email.to_lowercase() == name), by(&|a| a.label.to_lowercase() == name), by(&|a| under(a).starts_with(&format!("{name}/"))), by(&|a| under(a).contains(&format!("/{name}/")))]
        .into_iter().find(|v| !v.is_empty()).unwrap_or_default()
}

pub(crate) fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim().to_string()
}
fn group_name(s: &str) -> Result<String> {
    let s = tidy(&s.replace('/', "-"));
    if s.is_empty() { Err(Error::Invalid(t!("Give the group a name").into())) } else { Ok(s) }
}
fn same(a: &str, b: &str) -> bool { a.to_lowercase() == b.to_lowercase() }

pub(crate) fn load(c: &Connection) -> Result<Vec<Group>> {
    let mut s = c.prepare_cached("SELECT id, name, parent, collapsed, position FROM account_groups ORDER BY position, id")?;
    let v = s.query_map([], |r| Ok(Group { id: r.get(0)?, name: r.get(1)?, parent: r.get(2)?, collapsed: r.get(3)?, position: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
fn taken(groups: &[Group], parent: Option<i64>, name: &str, but: Option<i64>) -> Option<i64> {
    groups.iter().find(|g| g.parent == parent && Some(g.id) != but && same(&g.name, name)).map(|g| g.id)
}
fn free_name(groups: &[Group], parent: Option<i64>, name: &str, but: Option<i64>) -> String {
    if taken(groups, parent, name, but).is_none() { return name.into() }
    let short: String = name.chars().take(MAX_NAME - 4).collect();
    (2..).map(|n| format!("{short} {n}")).find(|n| taken(groups, parent, n, but).is_none()).unwrap_or_default()
}
fn depth(groups: &[Group], group: Option<i64>) -> usize { if group.is_none() { 0 } else { path(groups, group).split('/').count() } }
/// How many levels a group takes, itself included.
fn height(groups: &[Group], id: i64) -> usize { 1 + groups.iter().filter(|g| g.parent == Some(id)).map(|g| height(groups, g.id)).max().unwrap_or(0) }
fn too_deep() -> Error { Error::Invalid(t!("Groups can be {MAX_DEPTH} levels deep at most")) }

fn insert(c: &Connection, groups: &mut Vec<Group>, parent: Option<i64>, name: String) -> Result<i64> {
    if depth(groups, parent) >= MAX_DEPTH { return Err(too_deep()) }
    c.execute("INSERT INTO account_groups (name, parent) VALUES (?, ?)", params![name, parent])?;
    let id = c.last_insert_rowid();
    groups.push(Group { id, name, parent, collapsed: false, position: 0 });
    Ok(id)
}
fn members(c: &Connection, parent: Option<i64>) -> Result<Vec<Item>> {
    let mut s = c.prepare_cached("SELECT 0 AS kind, id, position FROM account_groups WHERE parent IS ?1 UNION ALL SELECT 1, id, position FROM accounts WHERE group_id IS ?1 ORDER BY position, kind, id")?;
    let v = s.query_map([parent], |r| Ok(if r.get::<_, i64>(0)? == 0 { Item::Group(r.get(1)?) } else { Item::Account(r.get(1)?) }))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
fn put(c: &Connection, parent: Option<i64>, order: &[Item]) -> Result<()> {
    for (i, item) in order.iter().enumerate() {
        match item {
            Item::Group(id) => c.execute("UPDATE account_groups SET parent = ?, position = ? WHERE id = ?", params![parent, i as i64, id])?,
            Item::Account(id) => c.execute("UPDATE accounts SET group_id = ?, position = ? WHERE id = ?", params![parent, i as i64, id])?,
        };
    }
    Ok(())
}

impl Store {
    pub fn groups(&self) -> Result<Vec<Group>> { load(&self.read()) }

    /// A new, empty group at the end of `parent`. A name that is taken there gets a number.
    pub fn add_group(&self, name: &str, parent: Option<i64>) -> Result<i64> {
        let name = group_name(name)?;
        let id = self.transact(|c| { let mut g = load(c)?; let name = free_name(&g, parent, &name, None); insert(c, &mut g, parent, name) })?;
        self.emit(Event::Changed);
        Ok(id)
    }
    pub fn rename_group(&self, id: i64, name: &str) -> Result<()> {
        let name = group_name(name)?;
        self.transact(|c| {
            let g = load(c)?;
            let parent = g.iter().find(|g| g.id == id).ok_or_else(|| Error::Invalid(t!("That group is gone").into()))?.parent;
            if taken(&g, parent, &name, Some(id)).is_some() { return Err(Error::Invalid(t!("There is a group called {name} here already"))) }
            c.execute("UPDATE account_groups SET name = ? WHERE id = ?", params![name, id])?;
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }
    pub fn collapse_group(&self, id: i64, collapsed: bool) -> Result<()> {
        self.write().execute("UPDATE account_groups SET collapsed = ? WHERE id = ?", params![collapsed, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// What was in the group moves to where the group was. No account and no mail is deleted.
    pub fn dissolve_group(&self, id: i64) -> Result<()> {
        self.transact(|c| {
            let g = load(c)?;
            let Some(gone) = g.iter().find(|g| g.id == id) else { return Ok(()) };
            let mut order = members(c, gone.parent)?;
            let at = order.iter().position(|i| *i == Item::Group(id)).unwrap_or(order.len());
            let inside = members(c, Some(id))?;
            order.splice(at..(at + 1).min(order.len()), inside.iter().copied());
            put(c, gone.parent, &order)?;
            c.execute("DELETE FROM account_groups WHERE id = ?", [id])?;
            for i in inside {
                let (Item::Group(i), g) = (i, load(c)?) else { continue };
                let name = g.iter().find(|x| x.id == i).map(|x| x.name.clone()).unwrap_or_default();
                c.execute("UPDATE account_groups SET name = ? WHERE id = ?", params![free_name(&g, gone.parent, &name, Some(i)), i])?;
            }
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// Puts an account or a group with all it holds somewhere else.
    pub fn move_item(&self, item: Item, to: Spot) -> Result<()> {
        self.transact(|c| {
            let g = load(c)?;
            let gone = || Error::Invalid(t!("That group is gone").into());
            let beside = |i: Item| -> Result<Option<i64>> { Ok(match i {
                Item::Group(id) => g.iter().find(|g| g.id == id).ok_or_else(gone)?.parent,
                Item::Account(id) => c.query_row("SELECT group_id FROM accounts WHERE id = ?", [id], |r| r.get(0))?,
            }) };
            let parent = match to { Spot::Into(p) => p, Spot::Before(i) | Spot::After(i) => beside(i)? };
            if to == Spot::Before(item) || to == Spot::After(item) { return Ok(()) }
            if parent.is_some_and(|p| !g.iter().any(|g| g.id == p)) { return Err(gone()) }
            if let Item::Group(id) = item {
                let me = g.iter().find(|g| g.id == id).ok_or_else(gone)?;
                if is_inside(&g, parent, id) { return Err(Error::Invalid(t!("A group cannot be inside itself").into())) }
                if depth(&g, parent) + height(&g, id) > MAX_DEPTH { return Err(too_deep()) }
                if taken(&g, parent, &me.name, Some(id)).is_some() { return Err(Error::Invalid(t!("There is a group called {} there already", me.name))) }
            }
            let mut order: Vec<Item> = members(c, parent)?.into_iter().filter(|i| *i != item).collect();
            let at = match to {
                Spot::Into(_) => order.len(),
                Spot::Before(x) => order.iter().position(|i| *i == x).unwrap_or(order.len()),
                Spot::After(x) => order.iter().position(|i| *i == x).map_or(order.len(), |i| i + 1),
            };
            order.insert(at, item);
            put(c, parent, &order)
        })?;
        self.emit(Event::Changed);
        Ok(())
    }

    pub fn arrangement(&self) -> Result<Arrangement> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, group_id, position FROM accounts ORDER BY id")?;
        let accounts = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(Arrangement { groups: load(&c)?, accounts })
    }
    /// Brings back an earlier arrangement, with the names of the groups and those dissolved since.
    pub fn arrange(&self, a: &Arrangement) -> Result<()> {
        self.transact(|c| {
            // A parent may come after its child here.
            c.execute_batch("PRAGMA defer_foreign_keys = ON;")?;
            for g in &a.groups {
                c.execute("INSERT INTO account_groups (id, name, parent, position, collapsed) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET name = excluded.name, parent = excluded.parent, position = excluded.position",
                    params![g.id, g.name, g.parent, g.position, g.collapsed])?;
            }
            for (id, group, position) in &a.accounts { c.execute("UPDATE accounts SET group_id = ?, position = ? WHERE id = ?", params![group, position, id])?; }
            for g in load(c)? { if !a.groups.iter().any(|x| x.id == g.id) { c.execute("DELETE FROM account_groups WHERE id = ?", [g.id])?; } }
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }

    /// What the user calls the account, and the group it is in: a path such as `Work/Clients`, or the name of a
    /// group wherever it is. Groups that do not exist yet are made. Empty for none.
    pub fn set_account_place(&self, id: i64, label: &str, group: &str) -> Result<()> {
        let names: Vec<String> = group.split('/').map(tidy).filter(|n| !n.is_empty()).collect();
        self.transact(|c| {
            let mut g = load(c)?;
            let mut at = None;
            let anywhere = match &names[..] { [one] if taken(&g, None, one, None).is_none() => g.iter().find(|g| same(&g.name, one)).map(|g| g.id), _ => None };
            if anywhere.is_some() { at = anywhere } else {
                for n in names { at = Some(match taken(&g, at, &n, None) { Some(id) => id, None => insert(c, &mut g, at, n)? }) }
            }
            // It keeps its place in the order unless it changes groups.
            c.execute("UPDATE accounts SET label = ?1, position = CASE WHEN group_id IS ?2 THEN position ELSE 1000000 END, group_id = ?2 WHERE id = ?3", params![tidy(label), at, id])?;
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }
}
