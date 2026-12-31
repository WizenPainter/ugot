use super::*;
use crate::{jmap::{boxes, Jmap}, jmap_sync::{built, files, number, said, strings, text}};
use mail_parser::DateTime;
use serde_json::{json, Value};

const DAY: i64 = 86_400_000;

struct Mailbox { id: String, role: Role, name: String }

fn when(ms: i64) -> String { DateTime::from_timestamp(ms.max(0) / 1000).to_rfc3339().replace("+00:00", "Z") }
fn op(name: &str, list: Vec<Value>) -> Value { json!({ "operator": name, "conditions": list }) }

impl Ask {
    fn filter(&self) -> Vec<Value> {
        let mut all = vec![json!({ "notKeyword": "$draft" })];
        for p in &self.query.parts {
            // In quotes, or words with signs in them would mean something else.
            let is = |field: &str, v: &str| json!({ field: format!("\"{}\"", crate::one_line(&v.replace(['"', '\\'], " "), 500)) });
            let own = |fields: &[&str]| op("OR", self.own.iter().flat_map(|e| fields.iter().map(move |f| is(f, e))).collect());
            let one = match &p.what {
                What::Word(v) | What::Subject(v) | What::From(v) | What::To(v) | What::With(v) if !v.chars().any(char::is_alphanumeric) => continue,
                What::From(v) if v.eq_ignore_ascii_case("me") => own(&["from"]),
                What::To(v) if v.eq_ignore_ascii_case("me") => own(&["to", "cc"]),
                What::Word(v) => is("text", v),
                What::Subject(v) => is("subject", v),
                What::From(v) => is("from", v),
                What::To(v) => op("OR", vec![is("to", v), is("cc", v)]),
                What::With(v) => op("OR", vec![is("from", v), is("to", v), is("cc", v)]),
                What::Unread => json!({ "notKeyword": "$seen" }),
                What::Starred => json!({ "hasKeyword": "$flagged" }),
                What::Vip if !p.not && (1..=30).contains(&self.vips.len()) => op("OR", self.vips.iter().map(|e| is("from", e)).collect()),
                What::HasFile(_) | What::FileName(_) if !p.not => json!({ "hasAttachment": true }),
                What::Larger(n) if !p.not => json!({ "minSize": n }),
                _ => continue,
            };
            all.push(if p.not { op("NOT", vec![one]) } else { one });
        }
        // The server goes by when it got the mail, which is nearly when it was sent. The rows are checked.
        for t in self.query.times(self.now, &self.zone).iter().filter(|t| !t.not) {
            all.extend(t.from.map(|a| json!({ "after": when(a.saturating_sub(DAY)) })));
            all.extend(t.to.map(|b| json!({ "before": when(b.saturating_add(DAY)) })));
        }
        all
    }
}

async fn mailboxes(shared: &Shared, a: &Account, jmap: &Jmap) -> Result<Vec<Mailbox>> {
    let known = shared.store.folders(a.id)?;
    let v = jmap.one("Mailbox/get", json!({ "ids": null, "properties": ["id", "name", "role", "parentId"] })).await?;
    let list = v["list"].as_array().cloned().unwrap_or_default();
    Ok(list.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        let role = known.iter().find(|f| f.path == id).map(|f| f.role).unwrap_or_else(|| match m["role"].as_str() { Some("inbox") => Role::Inbox, Some("sent") => Role::Sent, Some("trash") => Role::Trash, Some("archive") => Role::Archive, Some("junk") => Role::Spam, _ => Role::Folder });
        let mut name = crate::one_line(m["name"].as_str().unwrap_or_default(), 200);
        let mut up = m;
        // Not for ever, should they be inside each other.
        for _ in 0..20 { let Some(p) = up["parentId"].as_str().and_then(|p| list.iter().find(|m| m["id"] == p)) else { break }; name = format!("{}/{name}", crate::one_line(p["name"].as_str().unwrap_or_default(), 200)); up = p; }
        Some(Mailbox { id: id.into(), role, name: role.name().map_or(name, Into::into) })
    }).collect())
}

pub async fn search(shared: &Arc<Shared>, a: &Account, ask: &Ask, post: &Post, limit: usize) -> Result<()> {
    let jmap = super::jmap(shared, a).await?;
    let all = mailboxes(shared, a, &jmap).await?;
    let within: Vec<Value> = all.iter().filter(|b| ask.covers(b.role, std::slice::from_ref(&b.name))).map(|b| json!({ "inMailbox": b.id })).collect();
    let mut rows = Rows::default();
    if within.is_empty() { rows.end(post, limit); return Ok(()) }
    let mut filter = ask.filter();
    if within.len() < all.len() { filter.push(op("OR", within)); }
    let filter = op("AND", filter);
    let (mut position, mut have) = (0, HashSet::new());
    loop {
        let v = jmap.one("Email/query", json!({ "filter": filter, "sort": [{ "property": "receivedAt", "isAscending": false }], "position": position, "limit": PAGE.min(jmap.max_get) })).await?;
        let page = strings(&v["ids"]);
        if page.is_empty() { break }
        position += page.len();
        // Something may have come in since the last page, and then some are there twice.
        let ids: Vec<&String> = page.iter().filter(|id| have.insert((*id).clone())).collect();
        if ids.is_empty() { continue }
        let v = jmap.one("Email/get", json!({ "ids": ids, "properties": ["id", "mailboxIds", "keywords", "receivedAt", "sentAt", "subject", "from", "to", "messageId", "preview", "attachments"], "bodyProperties": ["blobId", "name", "type", "size", "cid", "disposition"] })).await?;
        let new: Vec<Row> = v["list"].as_array().into_iter().flatten().filter_map(|e| row(a, &all, e, ask)).collect();
        rows.add(shared, new)?;
        rows.show(post, limit);
        // One more than there is room for says that there is more.
        if rows.more || position >= LOOKED_THROUGH.max(2 * limit) { rows.more = true; break }
    }
    rows.end(post, limit);
    Ok(())
}

fn people(v: &Value) -> Vec<Address> {
    v.as_array().into_iter().flatten().take(500).filter_map(|p| Some(Address::new(crate::one_line(p["name"].as_str().unwrap_or_default(), 200), crate::one_line(p["email"].as_str()?, 320)))).collect()
}
fn row(a: &Account, all: &[Mailbox], e: &Value, ask: &Ask) -> Option<Row> {
    let id = e["id"].as_str()?;
    let within = boxes(e);
    let mut places: Vec<&Mailbox> = all.iter().filter(|b| within.contains(&b.id.as_str())).collect();
    // As the sync has it: in the inbox and elsewhere is in the inbox.
    places.sort_by_key(|b| match b.role { Role::Inbox => 0, Role::Trash => 1, Role::Spam => 2, Role::Sent => 3, Role::Archive => 4, _ => 5 });
    let place = places.first()?;
    let names: Vec<String> = places.iter().map(|b| b.name.clone()).collect();
    let time = |k: &str| e[k].as_str().and_then(DateTime::parse_rfc3339).filter(|d| d.is_valid()).map(|d| d.to_timestamp().saturating_mul(1000)).filter(|t| *t > 0);
    let files = files(&e["attachments"]).0;
    let r = Row {
        account_id: a.id, place: place.role, place_name: place.name.clone(), subject: crate::one_line(e["subject"].as_str().unwrap_or_default(), 1000), from: people(&e["from"]).into_iter().next().unwrap_or_else(|| Address::new("", "unknown")), to: people(&e["to"]),
        date: time("sentAt").or(time("receivedAt")).unwrap_or(0).min(now_ms()), seen: e["keywords"]["$seen"] == true, starred: e["keywords"]["$flagged"] == true, files, snippet: crate::one_line(e["preview"].as_str().unwrap_or_default(), 200), here: None,
        key: Key { at: At::Jmap { id: id.into() }, message_id: e["messageId"][0].as_str().and_then(mime::message_id).unwrap_or_else(|| format!("<{id}@ugot.local>")) },
    };
    (ask.covers(place.role, &names) && ask.fits(&r, Some(&r.files))).then_some(r)
}

/// The message, the id that it gets if its own is taken here, and the connection it came over.
pub async fn read(shared: &Arc<Shared>, a: &Account, r: &Row, id: &str) -> Result<(IncomingMessage, String, Jmap)> {
    let jmap = super::jmap(shared, a).await?;
    let v = jmap.one("Email/get", json!({ "ids": [id], "properties": ["id", "blobId", "keywords", "receivedAt", "size", "attachments"], "bodyProperties": ["blobId", "name", "type", "size", "cid", "disposition"] })).await?;
    let e = &v["list"][0];
    if e["id"] != id { return Err(gone()) }
    let received = e["receivedAt"].as_str().and_then(DateTime::parse_rfc3339).map(|d| d.to_timestamp() * 1000);
    let (parts, inline) = files(&e["attachments"]);
    let source = built(&jmap, e).await?;
    let mut m = mime::read_described(&mime::Place { account_id: a.id, folder_id: 0, role: r.place }, &source, received, parts, inline);
    (m.seen, m.flagged) = (e["keywords"]["$seen"] == true, e["keywords"]["$flagged"] == true);
    Ok((m, mime::made_up(&source), jmap))
}

/// Gives its id once it is in the inbox. It leaves a bin and the archive for that, and stays in every folder that it was put into, also by another app since the search.
pub async fn to_inbox(shared: &Arc<Shared>, a: &Account, r: &Row, id: &str) -> Result<String> {
    let inbox = shared.store.folders(a.id)?.into_iter().find(|f| f.role == Role::Inbox).ok_or_else(|| Error::Server(t!("a mail folder is missing").into()))?;
    let (mut m, own, jmap) = read(shared, a, r, id).await?;
    let all = mailboxes(shared, a, &jmap).await?;
    let refused = |why: &str| Error::Server(format!("{}: {}", t!("The mail server did not move the message"), crate::one_line(why, 200)));
    let at = |p: &str| format!("mailboxIds/{}", p.replace('~', "~0").replace('/', "~1"));
    // The row can be minutes old and the request can hang on the way. So it goes by where the message is now, and only if nothing has changed since that look.
    for _ in 0..5 {
        let v = jmap.one("Email/get", json!({ "ids": [id], "properties": ["id", "mailboxIds"] })).await?;
        let e = &v["list"][0];
        if e["id"] != id { return Err(gone()) }
        let there = boxes(e);
        let (Some(state), false) = (v["state"].as_str(), there.is_empty()) else { return Err(Error::Server(t!("the server gave an incomplete answer").into())) };
        // It has come here meanwhile. Somebody may even have deleted it for good here.
        if known(shared, r)?.is_some() { return Err(here()) }
        let mut patch = serde_json::Map::from_iter([(at(&inbox.path), json!(true))]);
        patch.extend(all.iter().filter(|b| matches!(b.role, Role::Trash | Role::Spam | Role::Archive) && there.contains(&b.id.as_str())).map(|b| (at(&b.id), Value::Null)));
        let [v] = jmap.call([("Email/set", json!({ "ifInState": state, "update": { id: patch } }))]).await?;
        let v = match v { Err(e) if e == "stateMismatch" => continue, v => said(v)? };
        if !v["updated"].as_object().is_some_and(|u| u.contains_key(id)) {
            let why = &v["notUpdated"][id];
            if why["type"] == "notFound" { return Err(gone()) }
            return Err(refused(&text(&why["description"]).or_else(|_| text(&why["type"])).unwrap_or_default()));
        }
        let filed = shared.store.user_folders()?.into_iter().filter(|f| f.account_id == a.id && all.iter().any(|b| b.id == f.path && there.contains(&b.id.as_str()))).map(|f| f.id).collect();
        (m.folder_id, m.role, m.uid) = (inbox.id, Role::Inbox, number(id));
        give_id(shared, &mut m, own)?;
        let row = shared.store.ingest(&m)?.or(shared.store.find_message(a.id, &m.message_id)?.map(|x| x.0));
        shared.store.link_remote(a.id, id, row)?;
        // Or else its folders would be news to the next change made here, which would take it out of them.
        if let Some(row) = row { shared.store.set_filed(row, &filed)?; }
        return Ok(m.message_id);
    }
    Err(refused(t!("the mailbox is changing too fast to read")))
}
