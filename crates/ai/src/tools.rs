//! What the model may do when it answers questions: read. There is
//! deliberately nothing here that changes, drafts or sends mail. What it may
//! prepare for the user to decide on is in `prepare.rs`.

use crate::{mail, prepare::Prepared, prompt, prompt::Fence, wire::{Call, Tool}};
use ugot_core::{accounts_called, Category, Store, ThreadQuery, View};
use serde_json::{json, Value};

pub(crate) struct MailTools<'a> { pub store: &'a Store, pub fence: &'a Fence, pub per_call: usize, pub left: usize, pub read: Vec<i64>,
    /// Whether the model may prepare things for the user, what it did, and how many of those the app has.
    pub may_prepare: bool, pub prepared: Vec<Prepared>, pub shown: usize }

pub(crate) const ACCOUNT: &str = "Only this account or group of accounts, by address or name; a group in a group is Work/Clients. Leave out for all.";

pub(crate) fn list() -> Vec<Tool> {
    let tool = |name, description, properties: Value, required: &[&str]| Tool { name, description, parameters: json!({ "type": "object", "properties": properties, "required": required }) };
    vec![
        tool("search_mail", "Search all mail except trash. Every word must match, by prefix and ignoring accents. Also understands from:, to:, subject:, is:unread, is:starred, has:attachment, in: for a folder or label of the user, such as in:travel, and \"exact phrases\". Returns up to 20 conversations, newest first.",
            json!({ "query": { "type": "string", "description": "For example: from:ana invoice" }, "account": { "type": "string", "description": ACCOUNT } }), &["query"]),
        tool("read_thread", "Read one conversation in full, by a thread_id that another tool returned.",
            json!({ "thread_id": { "type": "integer" } }), &["thread_id"]),
        tool("list_inbox", "List up to 30 conversations in the inbox, newest first.",
            json!({ "category": { "type": "string", "enum": Category::ALL, "description": "Leave out for every tab." }, "unread": { "type": "boolean", "description": "true for unread conversations only." }, "account": { "type": "string", "description": ACCOUNT } }), &[]),
    ]
}

impl MailTools<'_> {
    /// What to show the user while [`MailTools::run`] works.
    pub fn label(&self, c: &Call) -> String {
        match c.name.as_str() {
            "search_mail" => t!("Searching for {}", mail::line(c.args["query"].as_str().unwrap_or("mail"), 60)),
            "read_thread" => match self.thread(&c.args) {
                Ok(t) if !t.summary.subject.is_empty() => t!("Reading {}", mail::line(&t.summary.subject, 60)),
                _ => t!("Reading a conversation").into(),
            },
            "list_inbox" => t!("Looking at your inbox").into(),
            "list_folders" => t!("Looking at your folders").into(),
            "list_senders" => t!("Looking at who writes to you").into(),
            _ if self.may_prepare => t!("Preparing").into(),
            _ => t!("Thinking").into(),
        }
    }

    pub fn run(&mut self, c: &Call) -> Result<String, String> {
        if !c.args.is_object() { return Err("the arguments were not valid JSON".into()); }
        if self.may_prepare {
            if let Some(done) = self.prepare(&c.name, &c.args) {
                let (lead, text) = done?;
                let (text, _) = mail::cut(&text, self.per_call.min(self.left));
                self.left = self.left.saturating_sub(text.chars().count());
                return Ok(if text.is_empty() { lead } else { format!("{lead}\n{}", self.fence.wrap(text)) });
            }
        }
        if self.left < 500 { return Err("there is no room for more mail. Answer with what you have.".into()); }
        let room = self.per_call.min(self.left);
        let store = |e: ugot_core::Error| format!("the mailbox could not be read: {e}");
        let (lead, text) = match c.name.as_str() {
            "search_mail" => {
                let q = c.args["query"].as_str().map(str::trim).filter(|q| !q.is_empty()).ok_or("query is required")?;
                let q: String = q.chars().take(300).collect();
                rows(&self.store.search(&q, self.only(&c.args)?.as_deref(), 20).map_err(store)?)
            }
            "list_inbox" => {
                let category = match &c.args["category"] {
                    Value::Null => None,
                    v => Some(v.as_str().and_then(|s| s.parse().ok()).ok_or("unknown category")?),
                };
                rows(&self.store.threads(&ThreadQuery { category, accounts: self.only(&c.args)?, unread: (c.args["unread"] == true).then(Vec::new), limit: 30, ..ThreadQuery::new(View::Inbox) }).map_err(store)?.threads)
            }
            "read_thread" => {
                let t = self.thread(&c.args)?;
                let (text, note) = prompt::thread(&t, room);
                if !self.read.contains(&t.summary.id) { self.read.push(t.summary.id); }
                (format!("Conversation {}.{note}", t.summary.id), text)
            }
            other => return Err(format!("there is no tool called {}", mail::line(other, 60))),
        };
        let (text, missing) = mail::cut(&text, room);
        self.left = self.left.saturating_sub(text.chars().count());
        let lead = if missing > 0 { format!("{lead} The end was left out because it is too long.") } else { lead };
        let old = if c.name == "read_thread" { None } else { prompt::outdated(self.store, self.only(&c.args)?.as_deref()) };
        let lead = old.map_or(lead.clone(), |o| format!("{lead} {o}"));
        Ok(format!("{lead}\n{}", self.fence.wrap(text)))
    }

    pub(crate) fn only(&self, args: &Value) -> Result<Option<Vec<i64>>, String> {
        let Some(name) = args["account"].as_str().filter(|s| !s.trim().is_empty()) else { return Ok(None) };
        let found = accounts_called(&self.store.accounts().map_err(|e| e.to_string())?, name);
        if found.is_empty() { Err("there is no account or group with that name".into()) } else { Ok(Some(found)) }
    }

    pub(crate) fn thread(&self, args: &Value) -> Result<ugot_core::Thread, String> {
        let id = &args["thread_id"];
        let id = id.as_i64().or_else(|| id.as_str()?.trim().parse().ok()).ok_or("thread_id must be a number")?;
        self.store.thread(id).map_err(|e| e.to_string())?.ok_or_else(|| "there is no conversation with that thread_id".into())
    }
}

fn rows(list: &[ugot_core::ThreadSummary]) -> (String, String) {
    (format!("{} found.", list.len()), list.iter().map(prompt::row).collect::<Vec<_>>().join("\n"))
}
