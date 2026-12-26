//! What the model may prepare for the user. **Nothing here is carried out.**
//! A mail may have talked the model into it, so the app shows each of these
//! with all it touches, and does it only when the user presses its button.

use crate::{mail, prompt, tools::MailTools, wire::Tool};
use ugot_core::{actions::valid_email, folders, now_ms, Category, Protocol, Role, ThreadQuery, ThreadSummary, UserFolder, View};
use serde_json::{json, Value};

/// The most conversations one step can hold.
pub const MOST: usize = 5000;
const MAX_IDS: usize = 200;
const MAX_STEPS: usize = 30;
const MAX_SENDERS: usize = 150;
const DAY: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change { Archive, Inbox, Trash, Read, Unread, Star, Unstar, Snooze(i64), Spam, NotSpam, Mute, Unmute,
    /// By name, because each account has its own folders. See [`folder_called`].
    File(String), Label(String), Unlabel(String) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { New, Reply, ReplyAll, Forward }

/// A message for the user to read, change and send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter { pub kind: Kind, /// What it answers or forwards.
    pub thread: Option<i64>, pub account: Option<i64>, pub to: Vec<String>, pub cc: Vec<String>, pub subject: String, pub body: String }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    Mail { change: Change, threads: Vec<i64> },
    Folder { account: i64, name: String },
    Write(Letter),
    /// Back in the inbox at this time if nobody has answered.
    Remind { thread: i64, at: i64 },
    /// `None` is automatic.
    Sort { email: String, category: Option<Category> },
    /// Where new mail from there goes; `None` takes the block away.
    Block { email: String, to: Option<Role> },
    Unsubscribe { threads: Vec<i64> },
    /// The name and group an account gets.
    Account { id: i64, name: String, group: String },
    /// Put this search in the list.
    Show { query: String },
}

/// The folder of this account that a name means: its full name, or its last part if only one ends so.
/// `label`: only a label will do. Otherwise a folder comes first, where an account has both.
pub fn folder_called<'a>(all: &'a [UserFolder], account: i64, name: &str, label: bool) -> Option<&'a UserFolder> {
    let name = name.to_lowercase();
    let of = |labels: bool| {
        let mine = || all.iter().filter(|f| f.account_id == account && (f.kind == folders::Kind::Label) == labels);
        mine().find(|f| f.name.to_lowercase() == name).or_else(|| {
            let mut ends = mine().filter(|f| f.leaf().to_lowercase() == name);
            ends.next().filter(|_| ends.next().is_none())
        })
    };
    if label { of(true) } else { of(false).or_else(|| of(true)) }
}

const CHANGES: [&str; 15] = ["archive", "move_to_inbox", "trash", "mark_read", "mark_unread", "star", "unstar", "snooze", "spam", "not_spam", "mute", "unmute", "move_to_folder", "add_label", "remove_label"];

pub(crate) fn list(account: &str) -> Vec<Tool> {
    let tool = |name, description, properties: Value, required: &[&str]| Tool { name, description, parameters: json!({ "type": "object", "properties": properties, "required": required }) };
    let ids = json!({ "type": "array", "items": { "type": "integer" }, "description": "thread_ids that another tool returned." });
    let time = "In the user's own time, as 2027-01-31 09:00.";
    vec![
        tool("list_folders", "List the user's own folders and labels. Gmail has only labels, Proton Mail has both, others have only folders. Inbox, Archive and Trash are not among them.", json!({ "account": { "type": "string", "description": account } }), &[]),
        tool("list_senders", "List who sends the user mail, by company or person, most mail first, with how much there is, how much of it is in the inbox and unread. Start with this to organize or clean up. Names are often remembered or spelled a little differently: if contains finds nothing, try a shorter part of it, such as beck for Beckers.",
            json!({ "account": { "type": "string", "description": account }, "contains": { "type": "string", "description": "Only senders with this in their name or address." }, "inbox": { "type": "boolean", "description": "true for only senders with mail in the inbox." } }), &[]),
        tool("change_mail", "Prepare one change to conversations, for the user to confirm. Choose them with exactly one of from, query, inbox or thread_ids. For everything from a shop, company or person use from, and put all senders that get the same change into one call; query also finds mail that only mentions a word. from, query and inbox cover up to 5000 conversations, also those you have not seen. archive only touches what is in the inbox.",
            json!({
                "change": { "type": "string", "enum": CHANGES, "description": "Moving to a label adds it and archives." },
                "thread_ids": ids,
                "from": { "type": "array", "items": { "type": "string" }, "description": "Everything any of these wrote, in the inbox or not: addresses, domains such as alibaba.com (with all below them), or a name such as Tom Beckers." },
                "query": { "type": "string", "description": "Everything this finds, written as for search_mail." },
                "inbox": { "type": "boolean", "description": "true for everything in the inbox." },
                "account": { "type": "string", "description": account },
                "category": { "type": "string", "enum": Category::ALL, "description": "Of what from, query or inbox gives, only this tab." },
                "unread": { "type": "boolean", "description": "Of what from, query or inbox gives, true for only unread, false for only read." },
                "older_than_days": { "type": "integer", "description": "Of what from, query or inbox gives, only what is older." },
                "newer_than_days": { "type": "integer", "description": "Of what from, query or inbox gives, only what is newer." },
                "except": { "type": "array", "items": { "type": "integer" }, "description": "thread_ids to leave alone." },
                "folder": { "type": "string", "description": "For move_to_folder, add_label and remove_label: its name, such as Travel or Clients/Acme. One that does not exist is made. Mail stays in its account, so each account gets its own folder of that name; one call does it for all accounts." },
                "until": { "type": "string", "description": format!("For snooze. {time}") }
            }), &["change"]),
        tool("write_mail", "Prepare a message, which the user reads, changes and sends, or not. Write only the body, without a signature or quoted text. Leave gaps in square brackets, such as [date], for what you were not told.",
            json!({
                "kind": { "type": "string", "enum": ["new", "reply", "reply_all", "forward"] },
                "thread_id": { "type": "integer", "description": "The conversation to answer or forward." },
                "account": { "type": "string", "description": "For a new message: the address or name of the account to write from." },
                "to": { "type": "array", "items": { "type": "string" }, "description": "Addresses. Leave out for a reply." },
                "cc": { "type": "array", "items": { "type": "string" } },
                "subject": { "type": "string", "description": "For a new message." },
                "body": { "type": "string" }
            }), &["kind", "body"]),
        tool("remind_if_no_reply", "Prepare a reminder: a conversation where the user wrote last comes back if nobody has answered by then.", json!({ "thread_id": { "type": "integer" }, "at": { "type": "string", "description": time } }), &["thread_id", "at"]),
        tool("set_sender", "Prepare what happens to new mail from an address from now on: always in one tab, or blocked.",
            json!({ "email": { "type": "string" }, "goes_to": { "type": "string", "enum": Category::ALL.iter().map(|c| c.as_str()).chain(["automatic", "trash", "spam", "unblock"]).collect::<Vec<_>>(), "description": "A tab, automatic for no fixed tab, trash or spam to block, unblock to end that." } }), &["email", "goes_to"]),
        tool("unsubscribe", "Prepare leaving the mailing lists that sent these conversations.", json!({ "thread_ids": ids }), &["thread_ids"]),
        tool("new_folder", "Prepare an empty folder or label. Not needed before change_mail, which makes missing ones.", json!({ "account": { "type": "string", "description": "Address or name of one account." }, "name": { "type": "string", "description": "Such as Travel or Clients/Acme." } }), &["account", "name"]),
        tool("set_account", "Prepare another name or group for one of the user's accounts.", json!({ "account": { "type": "string", "description": "Address or name of one account." }, "name": { "type": "string" }, "group": { "type": "string", "description": "Such as Work or Work/Clients; empty for none." } }), &["account"]),
        tool("show_search", "Offer to show a search in the user's list, when seeing the mail itself helps more than an answer.", json!({ "query": { "type": "string", "description": "Written as for search_mail." } }), &["query"]),
    ]
}

fn words(a: &Value, max: usize) -> Option<String> { a.as_str().map(|s| mail::line(s, max)).filter(|s| !s.is_empty()) }
fn number(v: &Value) -> Option<i64> { v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()) }
fn broken(e: ugot_core::Error) -> String { format!("the mailbox could not be read: {e}") }

fn numbers(v: &Value, what: &str) -> Result<Vec<i64>, String> {
    let Some(list) = v.as_array() else { return if v.is_null() { Ok(vec![]) } else { Err(format!("{what} must be a list of numbers")) } };
    if list.len() > MAX_IDS { return Err(format!("{what} can have at most {MAX_IDS}. Use query or inbox for more")) }
    let mut out = vec![];
    for n in list { let n = number(n).ok_or_else(|| format!("{what} must be a list of numbers"))?; if !out.contains(&n) { out.push(n) } }
    Ok(out)
}

fn time(v: &Value) -> Result<i64, String> {
    use chrono::{Local, NaiveDateTime, TimeZone};
    let s = v.as_str().unwrap_or_default().trim().replace('T', " ");
    let t = NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M").or_else(|_| NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S")).map_err(|_| "the time must look like 2027-01-31 09:00")?;
    // An hour that a clock change skips does not exist.
    let ms = Local.from_local_datetime(&t).earliest().ok_or("that time does not exist here, because the clocks change")?.timestamp_millis();
    if ms <= now_ms() { return Err("that time is over".into()) }
    if ms > now_ms() + 5 * 366 * DAY { return Err("that is too far away".into()) }
    Ok(ms)
}

fn people(v: &Value) -> Result<Vec<String>, String> {
    let list: Vec<&str> = match v { Value::Null => vec![], Value::String(s) => s.split(',').collect(), v => v.as_array().ok_or("addresses must be a list")?.iter().filter_map(Value::as_str).collect() };
    if list.len() > 50 { return Err("at most 50 addresses".into()) }
    list.into_iter().filter(|s| !s.trim().is_empty()).map(address).collect()
}
/// Accepts `a@b.c` and `Name <a@b.c>`.
fn address(s: &str) -> Result<String, String> {
    let e = s.trim().strip_suffix('>').and_then(|s| s.rsplit_once('<')).map_or(s.trim(), |p| p.1);
    if valid_email(e) { Ok(e.to_string()) } else { Err(format!("\"{}\" is not an email address. Never guess one: look it up or ask the user", mail::line(s, 100))) }
}

fn conversations(n: usize) -> String { format!("{n} conversation{}", if n == 1 { "" } else { "s" }) }

impl MailTools<'_> {
    /// `None` when there is no such tool. The text goes back to the model, with mail for the fence apart.
    pub(crate) fn prepare(&mut self, name: &str, args: &Value) -> Option<Result<(String, String), String>> {
        Some(match name {
            "list_folders" => self.folders(args),
            "list_senders" => self.senders(args),
            "change_mail" => self.change(args),
            "write_mail" => self.letter(args),
            "remind_if_no_reply" => self.thread(args).and_then(|t| { let at = time(&args["at"])?; self.keep(Prepared::Remind { thread: t.summary.id, at }, "a reminder".into(), String::new()) }),
            "set_sender" => self.sender(args),
            "unsubscribe" => self.unsubscribe(args),
            "new_folder" => self.one_account(args).and_then(|(id, _, _)| {
                self.can_file(&[id], false)?;
                let name = folder_name(&args["name"])?;
                if folder_called(&self.store.user_folders().map_err(broken)?, id, &name, false).is_some() { return Err("that folder is there already".into()) }
                self.keep(Prepared::Folder { account: id, name }, "a new folder".into(), String::new())
            }),
            "set_account" => self.one_account(args).and_then(|(id, name, group)| {
                let short = |k: &str, old: String| match args[k].as_str() { Some(s) if s.split('/').any(|p| p.chars().count() > 40) => Err("names can have at most 40 characters".to_string()), Some(s) => Ok(mail::line(s, 200)), None => Ok(old) };
                let (new, into) = (short("name", name.clone())?, short("group", group.clone())?);
                if (&new, &into) == (&name, &group) { return Err("that is how it is already".into()) }
                self.keep(Prepared::Account { id, name: new, group: into }, "another name or group for the account".into(), String::new())
            }),
            "show_search" => words(&args["query"], 300).ok_or("query is required".into()).and_then(|query| self.keep(Prepared::Show { query }, "a button that shows this search".into(), String::new())),
            _ => return None,
        })
    }

    fn keep(&mut self, p: Prepared, what: String, mail: String) -> Result<(String, String), String> {
        if self.prepared.contains(&p) { return Err("you have prepared exactly that already".into()) }
        if self.prepared.len() >= MAX_STEPS { return Err("that is enough for one answer. Tell the user what is left".into()) }
        self.prepared.push(p);
        Ok((format!("Prepared, not done: {what}. The user now sees it and decides with a button. Do not say that it is done."), mail))
    }

    fn folders(&self, args: &Value) -> Result<(String, String), String> {
        let (only, accounts) = (self.only(args)?, self.store.accounts().map_err(broken)?);
        let rows: Vec<String> = self.store.user_folders().map_err(broken)?.iter().filter(|f| only.as_ref().is_none_or(|o| o.contains(&f.account_id)))
            .map(|f| { let a = accounts.iter().find(|a| a.id == f.account_id); format!("{} | {} | {}", mail::line(&f.name, 200), a.map_or(String::new(), |a| mail::line(&a.email, 200)), if f.kind == folders::Kind::Label { "label" } else { "folder" }) }).collect();
        Ok((format!("{} found.", rows.len()), rows.join("\n")))
    }

    fn senders(&self, args: &Value) -> Result<(String, String), String> {
        let part = words(&args["contains"], 100).map(|s| s.to_lowercase());
        // Address, its name, all of it, in the inbox, unread.
        type Group = (Vec<(String, String)>, usize, usize, usize);
        let mut groups: std::collections::HashMap<String, Group> = Default::default();
        for s in self.store.senders(self.only(args)?.as_deref()).map_err(broken)? {
            if args["inbox"] == true && s.inbox == 0 || part.as_ref().is_some_and(|p| !s.email.contains(p) && !s.name.to_lowercase().contains(p)) { continue }
            let g = groups.entry(company(&s.email)).or_default();
            g.0.push((s.email, s.name));
            (g.1, g.2, g.3) = (g.1 + s.count, g.2 + s.inbox, g.3 + s.unread);
        }
        let mut list: Vec<_> = groups.into_iter().collect();
        list.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
        let total = list.len();
        let rows: Vec<String> = list.into_iter().take(MAX_SENDERS).map(|(who, (from, all, inbox, unread))| {
            let mut names: Vec<String> = vec![];
            for (e, n) in &from { let n = mail::line(if n.trim().is_empty() { e } else { n }, 50); if names.len() < 3 && !names.contains(&n) { names.push(n) } }
            format!("{} | {} | {all} messages, {inbox} in the inbox, {unread} unread", mail::line(&who, 100), names.join(", "))
        }).collect();
        Ok((format!("{total} found.{}", if total > rows.len() { format!(" These are the {} with the most mail.", rows.len()) } else { String::new() }), rows.join("\n")))
    }

    fn one_account(&self, args: &Value) -> Result<(i64, String, String), String> {
        let found = self.only(args)?.unwrap_or_default();
        let [id] = found[..] else { return Err("name exactly one account".into()) };
        let a = self.store.account(id).map_err(broken)?.ok_or("that account is gone")?;
        Ok((id, a.label, a.group))
    }

    fn can_file(&self, accounts: &[i64], label: bool) -> Result<(), String> {
        let both = self.store.have_both().map_err(broken)?;
        for a in self.store.accounts().map_err(broken)?.iter().filter(|a| accounts.contains(&a.id)) {
            if a.settings.protocol == Protocol::Pop { return Err(format!("{} is read over POP, which has no folders", mail::line(&a.email, 200))) }
            if label && !a.labels && !both.contains(&a.id) { return Err(format!("{} has folders instead of labels. Use move_to_folder", mail::line(&a.email, 200))) }
        }
        Ok(())
    }

    fn change(&mut self, args: &Value) -> Result<(String, String), String> {
        let name = args["change"].as_str().unwrap_or_default();
        let change_is = name;
        let folder = || folder_name(&args["folder"]);
        let change = match name {
            "archive" => Change::Archive, "move_to_inbox" => Change::Inbox, "trash" => Change::Trash, "mark_read" => Change::Read, "mark_unread" => Change::Unread,
            "star" => Change::Star, "unstar" => Change::Unstar, "spam" => Change::Spam, "not_spam" => Change::NotSpam, "mute" => Change::Mute, "unmute" => Change::Unmute,
            "snooze" => Change::Snooze(time(&args["until"])?),
            "move_to_folder" => Change::File(folder()?), "add_label" => Change::Label(folder()?), "remove_label" => Change::Unlabel(folder()?),
            _ => return Err(format!("change must be one of {}", CHANGES.join(", "))),
        };
        let (mut rows, more) = self.choose(args, &change)?;
        let mut left = String::new();
        if matches!(change, Change::File(_)) {
            // One account without folders is no reason to leave the others as they are.
            let pop: Vec<_> = self.store.accounts().map_err(broken)?.into_iter().filter(|a| a.settings.protocol == Protocol::Pop && rows.iter().any(|t| t.account_id == a.id)).collect();
            if rows.iter().any(|t| !pop.iter().any(|a| a.id == t.account_id)) {
                let before = rows.len();
                rows.retain(|t| !pop.iter().any(|a| a.id == t.account_id));
                if !pop.is_empty() { left = format!(" Left out {} in {}, which is read over POP and has no folders.", conversations(before - rows.len()), pop.iter().map(|a| mail::line(&a.email, 200)).collect::<Vec<_>>().join(", ")) }
            }
        }
        // A conversation can only go to one place, so the first step that takes it keeps it.
        let moves = |c: &Change| matches!(c, Change::File(_) | Change::Trash | Change::Spam | Change::Archive | Change::Inbox | Change::Snooze(_));
        if moves(&change) {
            let taken: std::collections::HashSet<i64> = self.prepared.iter().filter_map(|p| if let Prepared::Mail { change: c, threads } = p { (moves(c) && *c != change).then_some(threads) } else { None }).flatten().copied().collect();
            let before = rows.len();
            rows.retain(|t| !taken.contains(&t.id));
            if rows.is_empty() && before > 0 { return Err("your earlier steps already move all of these somewhere else".into()) }
            if rows.len() < before { left += &format!(" Left out {} that your earlier steps already move.", conversations(before - rows.len())) }
        }
        let chosen = rows.len();
        rows.retain(|t| match change { Change::Read => t.unread, Change::Unread => !t.unread, Change::Star => !t.starred, Change::Unstar => t.starred, _ => true });
        if rows.is_empty() { return Err(if chosen > 0 { "all of them are like that already".into() } else { "that gives no conversations, so there is nothing to change".into() }) }
        let mut accounts: Vec<i64> = rows.iter().map(|t| t.account_id).collect();
        accounts.sort_unstable();
        accounts.dedup();
        let mut new = "";
        if let Change::File(f) | Change::Label(f) | Change::Unlabel(f) = &change {
            self.can_file(&accounts, !matches!(change, Change::File(_)))?;
            let all = self.store.user_folders().map_err(broken)?;
            let missing = accounts.iter().filter(|a| folder_called(&all, **a, f, !matches!(change, Change::File(_))).is_none()).count();
            if matches!(change, Change::Unlabel(_)) { if missing > 0 { return Err("there is no such label. Call list_folders for the names".into()) } }
            else if missing > 0 { new = " The folder does not exist yet and will be made." }
        }
        // Enough for the model to see what it chose. The user sees all of them.
        let sample = rows.iter().take(10).map(prompt::row).collect::<Vec<_>>().join("\n");
        let what = format!("{name} for {}{}", conversations(rows.len()), if more { format!(", the newest {MOST}; there are more") } else { String::new() });
        let (mut lead, text) = self.keep(Prepared::Mail { change, threads: rows.iter().map(|t| t.id).collect() }, what, sample)?;
        lead += new;
        lead += &left;
        if matches!(change_is, "trash" | "spam") {
            let (starred, answered) = (rows.iter().filter(|t| t.starred).count(), rows.iter().filter(|t| t.senders.iter().any(|s| s == t!("Me"))).count());
            if starred + answered > 0 { lead += &format!(" Among them the user starred {starred} and wrote in {answered}; mention that.") }
        }
        if rows.len() > 10 { lead += " These are the first 10:" }
        Ok((lead, text))
    }

    /// The conversations meant, newest first, and whether there are more than fit.
    fn choose(&self, args: &Value, change: &Change) -> Result<(Vec<ThreadSummary>, bool), String> {
        let ids = numbers(&args["thread_ids"], "thread_ids")?;
        let (query, inbox) = (words(&args["query"], 300), args["inbox"] == true);
        let from: Vec<String> = match &args["from"] {
            Value::Null => vec![],
            Value::String(s) => vec![mail::line(s, 200)],
            v => v.as_array().ok_or("from must be a list")?.iter().filter_map(|w| words(w, 200)).collect(),
        };
        if from.len() > 100 { return Err("from can have at most 100".into()) }
        // A letter or two would match half of everything.
        if let Some(w) = from.iter().find(|w| w.chars().filter(|c| c.is_alphanumeric()).count() < 3) { return Err(format!("\"{w}\" is too short for from")) }
        if [!ids.is_empty(), query.is_some(), inbox, !from.is_empty()].iter().filter(|x| **x).count() != 1 { return Err("give exactly one of from, query, inbox or thread_ids".into()) }
        let except = numbers(&args["except"], "except")?;
        let only = self.only(args)?;
        let here = || self.store.thread_ids(&ThreadQuery { accounts: only.clone(), ..ThreadQuery::new(View::Inbox) }).map(|v| v.into_iter().collect::<std::collections::HashSet<i64>>()).map_err(broken);
        if !ids.is_empty() {
            let mut rows = vec![];
            for id in ids {
                let t = self.store.thread(id).map_err(broken)?.ok_or_else(|| format!("there is no conversation {id}. Nothing was prepared"))?;
                if !except.contains(&id) { rows.push(t.summary) }
            }
            // Archiving would take what is in a folder out of it.
            if *change == Change::Archive { let here = here()?; rows.retain(|t| here.contains(&t.id)) }
            return Ok((rows, false))
        }
        let category: Option<Category> = match &args["category"] { Value::Null => None, v => Some(v.as_str().and_then(|s| s.parse().ok()).ok_or("unknown category")?) };
        let mut rows = match &query {
            // All of it, because the filters come after.
            Some(q) => self.store.search(q, only.as_deref(), 100_000).map_err(broken)?,
            None if !from.is_empty() => {
                let mut rows = self.store.summaries(&self.store.threads_from(&from, only.as_deref()).map_err(broken)?, View::Archive).map_err(broken)?;
                rows.sort_by_key(|t| std::cmp::Reverse(t.date));
                rows
            }
            None => self.store.threads(&ThreadQuery { accounts: only.clone(), limit: 100_000, ..ThreadQuery::new(View::Inbox) }).map_err(broken)?.threads,
        };
        if !inbox && matches!(change, Change::Archive | Change::Snooze(_)) { let here = here()?; rows.retain(|t| here.contains(&t.id)) }
        if let Change::File(f) = change {
            // What is there already and not in the inbox too.
            let (all, here) = (self.store.user_folders().map_err(broken)?, here()?);
            rows.retain(|t| here.contains(&t.id) || !folder_called(&all, t.account_id, f, false).is_some_and(|f| t.folders.contains(&f.id)));
        }
        let days = |k: &str| match &args[k] { Value::Null => Ok(None), v => number(v).filter(|n| (0..=36_500).contains(n)).map(|n| Some(now_ms() - n * DAY)).ok_or(format!("{k} must be a number of days")) };
        let (before, after, unread) = (days("older_than_days")?, days("newer_than_days")?, args["unread"].as_bool());
        rows.retain(|t| category.is_none_or(|c| c == t.category) && unread.is_none_or(|u| u == t.unread) && before.is_none_or(|b| t.date < b) && after.is_none_or(|a| t.date > a) && !except.contains(&t.id));
        let more = rows.len() > MOST;
        rows.truncate(MOST);
        Ok((rows, more))
    }

    fn letter(&mut self, args: &Value) -> Result<(String, String), String> {
        let kind = match args["kind"].as_str() { Some("new") => Kind::New, Some("reply") => Kind::Reply, Some("reply_all") => Kind::ReplyAll, Some("forward") => Kind::Forward, _ => return Err("kind must be new, reply, reply_all or forward".into()) };
        let body = mail::clean(args["body"].as_str().unwrap_or_default()).trim().to_string();
        if body.is_empty() && kind != Kind::Forward { return Err("body is required".into()) }
        if body.chars().count() > 50_000 { return Err("body is too long".into()) }
        let (thread, account) = if kind == Kind::New {
            (None, match self.only(args)?.as_deref() { None => None, Some([id]) => Some(*id), Some(_) => return Err("account must be a single account to write from".into()) })
        } else { (Some(self.thread(args)?.summary.id), None) };
        let l = Letter { kind, thread, account, to: people(&args["to"])?, cc: people(&args["cc"])?, subject: if kind == Kind::New { words(&args["subject"], 400).unwrap_or_default() } else { String::new() }, body };
        self.keep(Prepared::Write(l), "a message for the user to read and send".into(), String::new())
    }

    fn sender(&mut self, args: &Value) -> Result<(String, String), String> {
        let email = address(args["email"].as_str().unwrap_or_default())?.to_lowercase();
        if self.store.accounts().map_err(broken)?.iter().any(|a| a.email.eq_ignore_ascii_case(&email)) { return Err("that is the user's own address".into()) }
        let p = match args["goes_to"].as_str().unwrap_or_default() {
            "automatic" => Prepared::Sort { email, category: None },
            "trash" => Prepared::Block { email, to: Some(Role::Trash) },
            "spam" => Prepared::Block { email, to: Some(Role::Spam) },
            "unblock" => Prepared::Block { email, to: None },
            c => Prepared::Sort { email, category: Some(c.parse().map_err(|_| "unknown goes_to")?) },
        };
        self.keep(p, "a rule for this sender".into(), String::new())
    }

    fn unsubscribe(&mut self, args: &Value) -> Result<(String, String), String> {
        let ids = numbers(&args["thread_ids"], "thread_ids")?;
        if ids.is_empty() { return Err("thread_ids is required".into()) }
        let lists = self.store.newsletters(None, Some(&ids), MOST).map_err(broken)?;
        if lists.is_empty() { return Err("none of these senders gives a way to unsubscribe. The user can block them instead".into()) }
        self.keep(Prepared::Unsubscribe { threads: ids }, format!("unsubscribing from {} sender{}", lists.len(), if lists.len() == 1 { "" } else { "s" }), String::new())
    }
}

/// What belongs together: the domain without what is before it, or the address where anybody can have one.
fn company(email: &str) -> String {
    let host = email.rsplit('@').next().unwrap_or(email);
    let parts: Vec<&str> = host.split('.').collect();
    let n = parts.len();
    // Such as com.mx and co.uk.
    let ends = if n >= 3 && parts[n - 1].len() == 2 && ["com", "co", "org", "net", "gob", "gov", "edu", "ac"].contains(&parts[n - 2]) { 3 } else { 2 };
    let main = parts[n.saturating_sub(ends)..].join(".");
    let open = ["gmail", "googlemail", "hotmail", "outlook", "live", "msn", "yahoo", "ymail", "icloud", "me", "mac", "aol", "proton", "protonmail", "pm", "gmx", "prodigy"];
    if open.contains(&main.split('.').next().unwrap_or_default()) { email.to_string() } else { main }
}

fn folder_name(v: &Value) -> Result<String, String> {
    let name: Vec<String> = v.as_str().unwrap_or_default().split('/').map(|p| mail::line(p, 100)).filter(|p| !p.is_empty()).collect();
    let name = name.join("/");
    if name.is_empty() { return Err("the name of the folder is required".into()) }
    if ["inbox", "archive", "trash", "spam", "sent", "drafts"].contains(&&*name.to_lowercase()) { return Err("that is not one of the user's own folders. Use another change, such as archive or trash".into()) }
    Ok(name)
}
