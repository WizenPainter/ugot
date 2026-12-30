//! Storing messages, joining them into conversations, and the queries behind every list.

use crate::script::apart;
use crate::{daily::HIDDEN, store::{json, tabs_of}, *};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};

fn snippet_of(text: &str) -> String {
    let mut out = String::new();
    let words = text.lines().filter(|l| !l.starts_with('>')).flat_map(str::split_whitespace).filter(|w| !w.starts_with("http://") && !w.starts_with("https://"));
    for w in words {
        let w: String = w.chars().filter(|c| !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{34f}' | '\u{ad}' | '\u{feff}')).collect();
        if w.is_empty() { continue; }
        if !out.is_empty() { out.push(' '); }
        out.push_str(&w);
        if out.len() > 220 { break; }
    }
    out.chars().take(200).collect()
}

/// The conversation this message belongs to, joining any it turns out to connect.
fn thread_for(c: &Connection, account: i64, message_id: &str, refs: &[String]) -> Result<i64> {
    let mut found = std::collections::BTreeSet::new();
    let mut by_id = c.prepare_cached("SELECT thread_id FROM messages WHERE account_id = ? AND message_id = ?")?;
    let mut by_ref = c.prepare_cached("SELECT thread_id FROM message_refs WHERE account_id = ? AND ref = ?")?;
    for r in refs.iter().map(String::as_str).chain([message_id]) {
        for s in [&mut by_id, &mut by_ref] {
            for t in s.query_map(params![account, r], |r| r.get::<_, i64>(0))? { found.insert(t?); }
        }
    }
    let mut ids = found.into_iter();
    let Some(keep) = ids.next() else {
        c.execute("INSERT INTO threads (account_id) VALUES (?)", [account])?;
        return Ok(c.last_insert_rowid());
    };
    for t in ids {
        c.execute("UPDATE messages SET thread_id = ? WHERE thread_id = ?", [keep, t])?;
        c.execute("UPDATE OR IGNORE message_refs SET thread_id = ? WHERE thread_id = ?", [keep, t])?;
        c.execute("UPDATE threads SET snoozed_until = COALESCE(snoozed_until, (SELECT snoozed_until FROM threads WHERE id = ?1)) WHERE id = ?2", [t, keep])?;
        c.execute("UPDATE threads SET muted = MAX(muted, (SELECT muted FROM threads WHERE id = ?1)) WHERE id = ?2", [t, keep])?;
        c.execute("DELETE FROM threads WHERE id = ?", [t])?;
    }
    Ok(keep)
}

/// Your choice for a sender wins, then the provider's verdict, then: people you write to are Primary.
pub(crate) const CATEGORY: &str = "COALESCE(k.category, CASE WHEN m.category_by_server OR k.sent IS NULL OR k.sent = 0 THEN m.category ELSE 'primary' END)";

/// [`CATEGORY`] as each account's tabs show it.
fn shown(c: &Connection) -> Result<String> {
    let mut s = c.prepare_cached("SELECT id, provider, tabs FROM accounts")?;
    let accounts = s.query_map([], |r| Ok((r.get::<_, i64>(0)?, tabs_of(r.get(1)?, &r.get::<_, String>(2)?))))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if accounts.is_empty() { return Ok(CATEGORY.into()); }
    let each: String = accounts.iter().map(|(id, tabs)| {
        let moved: String = Category::ALL.iter().map(|k| format!(" WHEN '{}' THEN '{}'", k.as_str(), k.shown_in(tabs).as_str())).collect();
        format!(" WHEN {id} THEN CASE {CATEGORY}{moved} ELSE 'primary' END")
    }).collect();
    Ok(format!("CASE m.account_id{each} END"))
}

/// Whether this is the message that is stored, going by what is in it.
fn is_same(c: &Connection, id: i64, m: &IncomingMessage) -> Result<bool> {
    let (subject, from, date, text): (String, String, i64, String) = c.query_row("SELECT m.subject, m.from_email, m.date, b.text FROM messages m JOIN bodies b ON b.message_id = m.id WHERE m.id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(date == m.date && from == m.from.email.to_lowercase() && alike(&subject, &m.subject) && alike(&text, &m.text))
}
/// The same files, by name, or also by size.
pub(crate) fn same_files(c: &Connection, id: i64, m: &IncomingMessage, sizes: bool) -> Result<bool> {
    let ours: String = c.query_row("SELECT attachments FROM messages WHERE id = ?", [id], |r| r.get(0))?;
    let ours: Vec<Attachment> = serde_json::from_str(&ours)?;
    Ok(ours.iter().map(|a| (&a.filename, sizes.then_some(a.size))).eq(m.attachments.iter().map(|a| (&a.filename, sizes.then_some(a.size)))))
}
/// But for spaces and line ends, which a server may write in its own way.
pub fn alike(a: &str, b: &str) -> bool { a.split_whitespace().eq(b.split_whitespace()) }

/// Which messages of a conversation count.
#[derive(Clone, Copy)]
pub(crate) enum Of { Live, Trash, Spam, Any }
impl Of {
    fn view(v: View) -> Of { match v { View::Trash => Of::Trash, View::Spam => Of::Spam, _ => Of::Live } }
    fn sql(self) -> &'static str { match self { Of::Live => "m.role NOT IN ('trash', 'spam', 'gone')", Of::Trash => "m.role = 'trash'", Of::Spam => "m.role = 'spam'", Of::Any => "m.role != 'gone'" } }
}

impl Store {
    /// Store one message. `Some(id)` when it is new. There is one row per
    /// message: a copy in All Mail or Sent never hides the one in the inbox.
    pub fn ingest(&self, m: &IncomingMessage) -> Result<Option<i64>> {
        let mut odd = false;
        let r = self.transact(|c| {
            let old = c.query_row("SELECT id, role, dirty, uid IS NOT NULL FROM messages WHERE account_id = ? AND message_id = ?", params![m.account_id, m.message_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Role>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?))).optional()?;
            // Mail without an id has one that comes from its bytes, which a server that builds its mail anew may write a little differently.
            let old = match old {
                None if m.message_id.ends_with("@ugot.local>") => {
                    let mut s = c.prepare_cached("SELECT m.id, m.role, m.dirty, m.uid IS NOT NULL, b.text FROM messages m JOIN bodies b ON b.message_id = m.id WHERE m.account_id = ? AND m.folder_id = ? AND m.message_id LIKE '%@ugot.local>' AND m.date = ? AND m.from_email = ? AND m.subject = ?")?;
                    let all: Vec<(i64, Role, i64, bool, String)> = s.query_map(params![m.account_id, m.folder_id, m.date, m.from.email.to_lowercase(), m.subject], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
                    // Programs send several in one second. Then the text has to tell them apart, and what fits more than one is taken for none of them.
                    let text = |t: &str| t.split_whitespace().map(String::from).collect::<Vec<_>>();
                    let ours = text(&m.text);
                    let alike: Vec<_> = all.iter().filter(|o| !o.3 && text(&o.4) == ours).collect();
                    let same = match (&alike[..], &all[..]) { ([o], _) => Some(*o), ([], [o]) if !o.3 => Some(o), _ => None }.map(|o| (o.0, o.1, o.2, false));
                    if let Some(o) = &same { c.execute("UPDATE messages SET message_id = ? WHERE id = ?", params![m.message_id, o.0])?; }
                    same
                }
                old => old,
            };
            if let Some((id, role, dirty, placed)) = old {
                // About to be deleted for good, but another app has just taken it out of the bin: it stays.
                // Also without a number: that is how it looks once it was not found in the bin any more.
                if role == Role::Gone && !matches!(m.role, Role::Trash | Role::Spam) && (!placed || c.query_row("SELECT EXISTS (SELECT 1 FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ? AND f.role IN ('trash', 'spam'))", [id], |r| r.get(0))?) {
                    crate::folders::rescue(c, id, (m.folder_id, m.role), m.uid, (m.seen, m.flagged))?;
                    odd = true;
                    return Ok(None);
                }
                // One more with its id must not take the place of the one that was chosen, also when nobody knows where that is now.
                if role == Role::Gone { return Ok(None); }
                if placed && (role == Role::Inbox && m.role != Role::Inbox || role == Role::Sent && matches!(m.role, Role::Archive | Role::Folder)) { return Ok(None); }
                // On its way to a bin, and this is the copy that stays, such as the one in Sent.
                if placed && dirty != 0 && matches!(role, Role::Trash | Role::Spam) && matches!(m.role, Role::Sent | Role::Archive | Role::Folder) { return Ok(None); }
                // Two can have one id, such as what a mailing list sends to somebody who gets it directly as well.
                let sure = is_same(c, id, m)?;
                // Each protocol names attachments its own way, so after a change of servers the new names count. But what may be the only copy
                // of sent mail goes only for the same mail with the same files.
                if !placed && (!c.query_row("SELECT EXISTS (SELECT 1 FROM sources WHERE message_id = ?)", [id], |r| r.get(0))? || sure && same_files(c, id, m, false)? && !crate::remote::is_pop(c, m.account_id)?) {
                    c.execute("UPDATE messages SET attachments = ? WHERE id = ?", params![serde_json::to_string(&m.attachments)?, id])?;
                    c.execute("DELETE FROM sources WHERE message_id = ?", [id])?;
                }
                c.execute(&format!("UPDATE messages SET {} WHERE id = ?", if sure { "traced = CASE WHEN erasing THEN 2 ELSE 0 END" } else { crate::actions::FOUND }), [id])?;
                if dirty != 0 {
                    c.execute("UPDATE messages SET folder_id = ?, uid = ? WHERE id = ?", params![m.folder_id, m.uid, id])?;
                } else {
                    c.execute("UPDATE messages SET folder_id = ?, uid = ?, role = ?, seen = ?, flagged = ? WHERE id = ?", params![m.folder_id, m.uid, m.role, m.seen, m.flagged, id])?;
                    crate::folders::refile(c, id, m.role, Some(m.folder_id))?;
                }
                return Ok(None);
            }
            let mut refs: Vec<String> = Vec::new();
            for r in &m.references { if *r != m.message_id && !refs.contains(r) { refs.push(r.clone()); } }
            if refs.len() > 50 { refs.drain(..refs.len() - 50); }
            let thread = thread_for(c, m.account_id, &m.message_id, &refs)?;
            let from = m.from.email.to_lowercase();
            c.prepare_cached("INSERT INTO messages (account_id, thread_id, folder_id, uid, role, seen, flagged, message_id, refs, subject, from_name, from_email, reply_to, to_json, cc_json,
                date, snippet, attachments, category, category_by_server, unsubscribe) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?
                .execute(params![m.account_id, thread, m.folder_id, m.uid, m.role, m.seen, m.flagged, m.message_id, serde_json::to_string(&refs)?, m.subject, m.from.name, from,
                    serde_json::to_string(&m.reply_to)?, serde_json::to_string(&m.to)?, serde_json::to_string(&m.cc)?, m.date, snippet_of(&m.text), serde_json::to_string(&m.attachments)?,
                    m.category.unwrap_or_else(|| classify::classify(m)), m.category.is_some(), m.unsubscribe])?;
            let id = c.last_insert_rowid();
            crate::folders::refile(c, id, m.role, Some(m.folder_id))?;
            c.prepare_cached("INSERT INTO bodies VALUES (?, ?, ?)")?.execute(params![id, m.text, m.html])?;
            for r in &refs { c.prepare_cached("INSERT OR IGNORE INTO message_refs VALUES (?, ?, ?)")?.execute(params![m.account_id, r, thread])?; }
            let people: String = m.to.iter().chain(&m.cc).map(|a| format!("{} {} ", a.name, a.email)).collect();
            let body: String = m.text.chars().take(200_000).collect();
            c.prepare_cached("INSERT INTO fts (rowid, subject, sender, recipients, body) VALUES (?, ?, ?, ?, ?)")?.execute(params![id, apart(&m.subject), apart(&format!("{} {from}", m.from.name)), apart(&people), apart(&body)])?;
            if let Some(i) = &m.extra.invitation { crate::calendar::invitations::keep(c, id, i)? }
            // Nobody writes to those who send spam.
            if m.role == Role::Spam { return Ok(Some(id)); }
            crate::calendar::flights::keep(c, id, &m.html)?;
            crate::people::note(c, id, m)?;
            crate::later::note(c, id, thread, m)?;
            Ok(Some(id))
        })?;
        if odd { self.told_rescued(m.account_id, m.folder_id)?; }
        Ok(r)
    }

    /// Call for each genuinely new inbox message after the first sync. A reply
    /// ends a snooze; unread Primary mail raises [`Event::NewMail`].
    /// Mail of a blocked sender or a muted conversation leaves the inbox instead.
    pub fn announce(&self, message_id: i64) -> Result<()> {
        if self.sort_in(message_id)? { return Ok(()); }
        let e = self.transact(|c| {
            let row = c.query_row(&format!("SELECT m.account_id, m.thread_id, m.seen, m.from_name, m.from_email, m.subject, m.snippet, {CATEGORY} FROM messages m LEFT JOIN contacts k ON k.email = m.from_email WHERE m.id = ? AND m.role = 'inbox'"), [message_id],
                |r| Ok((r.get::<_, bool>(2)?, r.get::<_, Category>(7)?, Event::NewMail { account_id: r.get(0)?, thread_id: r.get(1)?, from: { let n: String = r.get(3)?; if n.is_empty() { r.get(4)? } else { n } }, subject: r.get(5)?, snippet: r.get(6)? }))).optional()?;
            let Some((seen, category, event)) = row else { return Ok(None) };
            if let Event::NewMail { thread_id, .. } = event { c.execute("UPDATE threads SET snoozed_until = NULL WHERE id = ?", [thread_id])?; }
            Ok((!seen && category == Category::Primary).then_some(event))
        })?;
        if let Some(e) = e { self.emit(e); }
        Ok(())
    }

    /// The provider's category for messages already stored, by Message-ID.
    pub fn set_server_category(&self, account_id: i64, message_id: &str, category: Category) -> Result<()> {
        self.write().execute("UPDATE messages SET category = ?, category_by_server = 1 WHERE account_id = ? AND message_id = ?", params![category, account_id, message_id])?;
        Ok(())
    }

    pub(crate) fn summarize(c: &Connection, ids: &[i64], of: Of) -> Result<Vec<ThreadSummary>> {
        let of = of.sql();
        let mut rows = c.prepare_cached(&format!("SELECT m.account_id, m.role, m.seen, m.flagged, m.subject, COALESCE(NULLIF(k.alias, ''), m.from_name), m.from_email, m.date, m.snippet, m.attachments != '[]', t.snoozed_until, {}, t.muted
            FROM messages m JOIN threads t ON t.id = m.thread_id LEFT JOIN contacts k ON k.email = m.from_email WHERE m.thread_id = ?1 AND {of} ORDER BY m.date, m.id", shown(c)?))?;
        let mut filed = c.prepare_cached(&format!("SELECT DISTINCT f.folder_id FROM messages m JOIN filed f ON f.message_id = m.id JOIN folders o ON o.id = f.folder_id WHERE m.thread_id = ?1 AND {of} AND f.change >= 0 AND o.change != 'delete' ORDER BY o.name"))?;
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            let mut q = rows.query([id])?;
            let mut s: Option<ThreadSummary> = None;
            while let Some(r) = q.next()? {
                let role: Role = r.get(1)?;
                let email: String = r.get(6)?;
                let t = match s.as_mut() {
                    Some(t) => t,
                    None => s.insert(ThreadSummary { id, account_id: r.get(0)?, subject: r.get(4)?, snippet: String::new(), senders: vec![], from_email: email.clone(), date: 0, count: 0,
                        unread: false, starred: false, has_attachments: false, snoozed_until: r.get(10)?, muted: r.get(12)?, category: r.get(11)?, folders: vec![] }),
                };
                let name: String = r.get(5)?;
                let who = if role == Role::Sent { t!("Me").into() } else if name.is_empty() { email.clone() } else { name };
                if !t.senders.contains(&who) { t.senders.push(who); }
                if role != Role::Sent { t.from_email = email; t.category = r.get(11)?; }
                t.unread |= !r.get::<_, bool>(2)?;
                t.starred |= r.get::<_, bool>(3)?;
                t.has_attachments |= r.get::<_, bool>(9)?;
                t.date = r.get(7)?;
                t.snippet = r.get(8)?;
                t.count += 1;
            }
            if let Some(t) = &mut s { t.folders = filed.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?; }
            out.extend(s);
        }
        Ok(out)
    }

    pub fn threads(&self, q: &ThreadQuery) -> Result<Page> {
        let rows = self.places(q)?;
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        Ok(Page { threads: Self::summarize(&self.read(), &ids, if q.folder.is_none() { Of::view(q.view) } else { Of::Live })?, next: if rows.len() == q.limit { rows.last().copied() } else { None } })
    }
    /// Conversations as a list or a search now shows them, without asking whether they still belong there.
    pub fn summaries(&self, ids: &[i64], view: View) -> Result<Vec<ThreadSummary>> { Self::summarize(&self.read(), ids, Of::view(view)) }
    /// Every conversation in a list, however long it is.
    pub fn thread_ids(&self, q: &ThreadQuery) -> Result<Vec<i64>> {
        Ok(self.places(&ThreadQuery { after: None, limit: i64::MAX as usize, ..q.clone() })?.into_iter().map(|r| r.id).collect())
    }

    fn places(&self, q: &ThreadQuery) -> Result<Vec<Cursor>> {
        let mut args: Vec<Value> = vec![];
        let mut inner = match q.view {
            View::Inbox => "m.role = 'inbox' AND t.snoozed_until IS NULL",
            View::Starred => "m.flagged = 1 AND m.role NOT IN ('trash', 'spam', 'gone')",
            View::Snoozed => "t.snoozed_until IS NOT NULL AND m.role NOT IN ('trash', 'spam', 'gone')",
            View::Sent => "m.role = 'sent'",
            View::Archive => "m.role = 'archive' AND NOT EXISTS (SELECT 1 FROM messages i WHERE i.thread_id = m.thread_id AND i.role = 'inbox')",
            View::Trash => "m.role = 'trash'",
            View::Spam => "m.role = 'spam'",
        }.to_string();
        // What nobody answered is back, wherever its messages are.
        let due = if q.view == View::Inbox && q.folder.is_none() { self.due_threads()? } else { vec![] };
        if !due.is_empty() { inner = format!("(m.role = 'inbox' OR m.thread_id IN ({}) AND m.role NOT IN {HIDDEN}) AND t.snoozed_until IS NULL", list(&due)); }
        if let Some(f) = q.folder { inner = format!("{} AND m.role NOT IN {HIDDEN}", within(f)); }
        if let Some(a) = &q.accounts { inner += &format!(" AND {}", only(a)); }
        if let Some(keep) = &q.unread { inner += &format!(" AND {}", unread(keep, if q.folder.is_none() { q.view } else { View::Archive })); }
        if let Some(a) = &q.among { inner += " AND m.thread_id IN (SELECT value FROM json_each(?))"; args.push(serde_json::to_string(a)?.into()); }
        let mut outer = String::from("1");
        if let (View::Inbox, Some(k), None) = (q.view, q.category, q.folder) { outer += " AND category = ?"; args.push(k.as_str().to_string().into()); }
        if let Some(a) = q.after { outer += " AND (d, id) < (?, ?)"; args.extend([a.date.into(), a.id.into()]); }
        args.push((q.limit as i64).into());
        let c = self.read();
        let category = shown(&c)?;
        let category = if due.is_empty() { category } else { format!("CASE WHEN m.thread_id IN ({}) THEN 'primary' ELSE {category} END", list(&due)) };
        // With a single MAX() and no MIN(), SQLite takes the bare columns from the row holding the maximum: the latest message.
        let mut s = c.prepare_cached(&format!("SELECT id, d FROM (
              SELECT m.thread_id id, MAX(m.md, m.bumped_at) d, {category} category FROM (
                SELECT m.thread_id, m.account_id, MAX(m.date) md, t.bumped_at, m.from_email, m.category, m.category_by_server
                FROM messages m JOIN threads t ON t.id = m.thread_id WHERE {inner} GROUP BY m.thread_id
              ) m LEFT JOIN contacts k ON k.email = m.from_email
            ) WHERE {outer} ORDER BY d DESC, id DESC LIMIT ?"))?;
        let rows: Vec<Cursor> = s.query_map(params_from_iter(args), |r| Ok(Cursor { id: r.get(0)?, date: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Without what is in Trash or Spam, unless there is nothing else.
    pub fn thread(&self, id: i64) -> Result<Option<Thread>> {
        let live: bool = self.read().query_row(&format!("SELECT EXISTS (SELECT 1 FROM messages WHERE thread_id = ? AND role NOT IN {HIDDEN})"), [id], |r| r.get(0))?;
        self.thread_of(id, if live { Of::Live } else { Of::Any })
    }
    /// As this list shows it: in Trash and Spam only what is there.
    pub fn thread_in(&self, id: i64, view: View) -> Result<Option<Thread>> { match Of::view(view) { Of::Live => self.thread(id), of => self.thread_of(id, of) } }
    fn thread_of(&self, id: i64, of: Of) -> Result<Option<Thread>> {
        let c = self.read();
        let Some(summary) = Self::summarize(&c, &[id], of)?.pop() else { return Ok(None) };
        let mut s = c.prepare_cached(&format!("SELECT m.*, b.text, b.html, h.bcc FROM messages m JOIN bodies b ON b.message_id = m.id LEFT JOIN blind h ON h.account_id = m.account_id AND h.message_id = m.message_id WHERE m.thread_id = ?1 AND {} ORDER BY m.date, m.id", of.sql()))?;
        let messages = s.query_map([id], message_row)?.collect::<rusqlite::Result<_>>()?;
        Ok(Some(Thread { summary, messages }))
    }
    pub fn message(&self, id: i64) -> Result<Option<Message>> {
        Ok(self.read().query_row("SELECT m.*, b.text, b.html, h.bcc FROM messages m JOIN bodies b ON b.message_id = m.id LEFT JOIN blind h ON h.account_id = m.account_id AND h.message_id = m.message_id WHERE m.id = ?", [id], message_row).optional()?)
    }
    /// Whether there are different messages with this id here. The others go by an id that Ugot made up, and name this one last among those they refer to.
    pub fn is_shared(&self, account: i64, message_id: &str) -> Result<bool> {
        Ok(self.read().prepare_cached("SELECT EXISTS (SELECT 1 FROM messages o WHERE o.thread_id IN (SELECT thread_id FROM messages WHERE account_id = ?1 AND message_id = ?2)
            AND o.message_id LIKE '%@ugot.local>' AND json_extract(o.refs, '$[#-1]') = ?2)")?.query_row(params![account, message_id], |r| r.get(0))?)
    }
    /// Folder path and UID, for fetching parts from the server.
    pub fn location(&self, message_id: i64) -> Result<Option<(String, u32)>> {
        Ok(self.read().query_row("SELECT CASE WHEN f.was = '' THEN f.path ELSE f.was END, m.uid FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ? AND m.uid IS NOT NULL", [message_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// Words match by prefix and ignore accents. Also `from: to: with: subject: is:unread is:starred is:vip has:attachment in:folder in:spam in:trash` and "quoted phrases".
    pub fn search(&self, query: &str, accounts: Option<&[i64]>, limit: usize) -> Result<Vec<ThreadSummary>> { self.search_in(query, accounts, None, None, limit) }
    /// The same within one of the user's folders. `only_unread`: as [`ThreadQuery::unread`].
    pub fn search_in(&self, query: &str, accounts: Option<&[i64]>, folder: Option<i64>, only_unread: Option<&[i64]>, limit: usize) -> Result<Vec<ThreadSummary>> {
        let (mut wheres, mut args, mut terms) = (vec![format!("m.role NOT IN {HIDDEN}")], Vec::<Value>::new(), Vec::new());
        let mut of = Of::Live;
        for (op, v) in search_terms(query) {
            let col = match (op.as_str(), v.as_str()) {
                ("is", "unread") => { wheres.push("m.seen = 0".into()); continue }
                ("is", "starred") => { wheres.push("m.flagged = 1".into()); continue }
                ("is", "vip") => { wheres.push("m.from_email IN (SELECT email FROM contacts WHERE vip)".into()); continue }
                // To or from exactly this address, or with it in copy.
                ("with", _) => {
                    let v = v.to_lowercase();
                    wheres.push("m.id IN (SELECT id FROM messages WHERE from_email = ? UNION SELECT message_id FROM written WHERE email = ? UNION SELECT rowid FROM fts WHERE fts MATCH ?)".into());
                    args.extend([v.clone().into(), v.clone().into(), format!("recipients : \"{}\"", v.replace('"', "")).into()]);
                    continue
                }
                ("has", _) => { wheres.push("m.attachments != '[]'".into()); continue }
                // Only for those who ask for it.
                ("in", _) if matches!(v.to_lowercase().as_str(), "spam" | "junk" | "trash" | "bin") => {
                    of = if matches!(v.to_lowercase().as_str(), "spam" | "junk") { Of::Spam } else { Of::Trash };
                    wheres[0] = of.sql().into();
                    wheres.push("1".into());
                    continue
                }
                ("in", _) => {
                    let (v, all) = (v.to_lowercase(), self.user_folders()?);
                    let ids: Vec<String> = all.iter().filter(|f| { let n = f.name.to_lowercase(); n == v || n.ends_with(&format!("/{v}")) }).map(|f| within(f.id)).collect();
                    wheres.push(if ids.is_empty() { "0".into() } else { format!("({})", ids.join(" OR ")) });
                    continue
                }
                ("from", _) => "sender : ",
                ("to", _) => "recipients : ",
                ("subject", _) => "subject : ",
                _ => "",
            };
            if v.chars().any(char::is_alphanumeric) { terms.push(format!("{col}\"{}\"*", apart(&v.replace('"', "")))); }
        }
        if terms.is_empty() && wheres.len() == 1 { return Ok(vec![]); }
        if !terms.is_empty() { wheres.push("m.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)".into()); args.push(terms.join(" AND ").into()); }
        if let Some(a) = accounts { wheres.push(only(a)); }
        if let Some(keep) = only_unread { wheres.push(unread(keep, match of { Of::Spam => View::Spam, Of::Trash => View::Trash, _ => View::Archive })); }
        if let Some(f) = folder { wheres.push(within(f)); }
        let c = self.read();
        // Common words are in most messages. Finding the latest of each conversation here takes half as long as with GROUP BY.
        let mut latest: std::collections::HashMap<i64, i64> = Default::default();
        {
            let mut s = c.prepare_cached(&format!("SELECT m.thread_id, m.date FROM messages m {} WHERE {}", if terms.is_empty() { "" } else { "INDEXED BY messages_brief" }, wheres.join(" AND ")))?;
            let mut rows = s.query(params_from_iter(args))?;
            while let Some(r) = rows.next()? { let (id, date): (i64, i64) = (r.get(0)?, r.get(1)?); latest.entry(id).and_modify(|d| *d = date.max(*d)).or_insert(date); }
        }
        let mut found: Vec<(i64, i64)> = latest.into_iter().map(|(id, d)| (d, id)).collect();
        if found.len() > limit { found.select_nth_unstable_by(limit, |a, b| b.cmp(a)); found.truncate(limit); }
        found.sort_unstable_by(|a, b| b.cmp(a));
        let ids: Vec<i64> = found.into_iter().map(|f| f.1).collect();
        Self::summarize(&c, &ids, of)
    }

    /// Unread inbox conversations per account and tab.
    pub fn unread_counts(&self) -> Result<Vec<UnreadCount>> {
        let c = self.read();
        let mut s = c.prepare_cached(&format!("SELECT m.account_id, {} category, COUNT(*) FROM (
              SELECT m.account_id, MAX(m.date), m.from_email, m.category, m.category_by_server FROM messages m JOIN threads t ON t.id = m.thread_id
              WHERE m.role = 'inbox' AND t.snoozed_until IS NULL GROUP BY m.thread_id HAVING SUM(m.seen = 0) > 0
            ) m LEFT JOIN contacts k ON k.email = m.from_email GROUP BY 1, 2", shown(&c)?))?;
        let v = s.query_map([], |r| Ok(UnreadCount { account_id: r.get(0)?, category: r.get(1)?, count: r.get::<_, i64>(2)? as usize }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn contacts(&self, query: &str, limit: usize) -> Result<Vec<Address>> {
        let like = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let c = self.read();
        // Often and lately: a month without writing halves what a person counts, two months leave a third.
        let mut s = c.prepare_cached("SELECT COALESCE(NULLIF(alias, ''), name), email FROM contacts WHERE (email LIKE ?1 ESCAPE '\\' OR name LIKE ?1 ESCAPE '\\' OR alias LIKE ?1 ESCAPE '\\') AND (sent > 0 OR alias != '' OR email NOT LIKE '%reply%')
            ORDER BY sent / (1 + MAX(?3 - last_sent, 0) / 2592000000.0) DESC, vip DESC, alias != '' DESC, email LIMIT ?2")?;
        let v = s.query_map(params![like, limit as i64, now_ms()], |r| Ok(Address { name: r.get(0)?, email: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
}

/// No accounts match nothing, which is not the same as no filter.
fn only(accounts: &[i64]) -> String { format!("m.account_id IN ({})", list(accounts)) }
fn list(ids: &[i64]) -> String { ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",") }

/// What the list shows as unread: a message nobody has seen anywhere in the conversation. Naming
/// the roles lets SQLite answer from the index alone.
fn unread(keep: &[i64], view: View) -> String {
    format!("(m.thread_id IN (SELECT u.thread_id FROM messages u WHERE u.role IN ('inbox', 'archive', 'sent', 'folder'{}) AND u.seen = 0) OR m.thread_id IN ({}))", match view { View::Trash => ", 'trash'", View::Spam => ", 'spam'", _ => "" }, list(keep))
}

fn within(folder: i64) -> String { format!("m.id IN (SELECT message_id FROM filed WHERE folder_id = {folder} AND change >= 0)") }

/// `from:ana "two words" plain` → [("from","ana"), ("","two words"), ("","plain")]
fn search_terms(q: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = q.trim_start();
    while !rest.is_empty() {
        let mut op = String::new();
        for k in ["from", "to", "with", "subject", "is", "has", "in"] {
            if rest.get(..k.len()).is_some_and(|h| h.eq_ignore_ascii_case(k)) && rest[k.len()..].starts_with(':') { op = k.into(); rest = &rest[k.len() + 1..]; break; }
        }
        let (v, next) = if let Some(r) = rest.strip_prefix('"') { r.split_once('"').unwrap_or((r, "")) } else { rest.split_once(char::is_whitespace).unwrap_or((rest, "")) };
        if !v.trim().is_empty() { out.push((op, v.trim().to_string())); }
        rest = next.trim_start();
    }
    out
}

fn message_row(r: &Row) -> rusqlite::Result<Message> {
    Ok(Message { id: r.get("id")?, thread_id: r.get("thread_id")?, account_id: r.get("account_id")?, role: r.get("role")?, seen: r.get("seen")?, starred: r.get("flagged")?,
        message_id: r.get("message_id")?, references: json(r, "refs")?, subject: r.get("subject")?, from: Address { name: r.get("from_name")?, email: r.get("from_email")? },
        reply_to: json(r, "reply_to")?, to: json(r, "to_json")?, cc: json(r, "cc_json")?, bcc: if r.get_ref("bcc")? == rusqlite::types::ValueRef::Null { None } else { Some(json(r, "bcc")?) }, date: r.get("date")?, snippet: r.get("snippet")?, text: r.get("text")?, html: r.get("html")?,
        attachments: json(r, "attachments")?, unsubscribe: r.get("unsubscribe")? })
}
