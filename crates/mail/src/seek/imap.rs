use super::*;
use crate::{imap::{copied_uids, copied_under, envelope_id, uid_set, Cmd, Imap, Item}, sync::{find_folder, imap_date, parts_at, MAX_SOURCE}};
use ugot_core::{folders::decode, Folder};

/// So many messages of a folder are put in order by their dates. Beyond that the server's own order has to do.
const ORDERED: usize = 5000;
const DAY: i64 = 86_400_000;
const HEAD: &str = "BODY.PEEK[HEADER.FIELDS (DATE SUBJECT FROM TO CC MESSAGE-ID)]";

struct Box { path: String, role: Role, name: String, /// Gmail's "All Mail", where labels say what is what.
    all: bool }

fn any(mut keys: Vec<Cmd>) -> Cmd {
    let Some(mut one) = keys.pop() else { return Cmd::new("NOT ALL") };
    while let Some(k) = keys.pop() { one = Cmd::new("OR ").join(k).raw(" ").join(one); }
    one
}

impl Ask {
    /// The question in the words of IMAP. `gmail`: words as in the search field of Gmail, which knows more and is faster.
    /// Everything somebody typed is a quoted string or a literal, so it cannot become a command.
    fn criteria(&self, gmail: bool) -> Cmd {
        let (mut keys, mut raw): (Vec<Cmd>, Vec<String>) = (vec![Cmd::new("UNDRAFT")], vec![]);
        let field = |f: &str, v: &str| Cmd::new(format!("{f} ")).string(v);
        for p in &self.query.parts {
            let not = p.not;
            // Gmail reads operators within quotes as words. Which minus it understands before what is not said, so NOT comes from IMAP.
            let google = |fields: &[&str], v: &str| {
                let v = crate::one_line(&v.replace(['"', '\\'], " "), 500);
                let each: Vec<String> = fields.iter().map(|f| format!("{f}\"{v}\"")).collect();
                if each.len() > 1 { format!("{{{}}}", each.join(" ")) } else { each.concat() }
            };
            let mut key = |k: Cmd| keys.push(if not { Cmd::new("NOT ").join(k) } else { k });
            let mut words = |fields: &[&str], v: &str, plain: &[&str]| match (gmail, not) {
                (true, false) => raw.push(google(fields, v)),
                (true, true) => key(field("X-GM-RAW", &google(fields, v))),
                _ => key(any(plain.iter().map(|f| field(f, v)).collect())),
            };
            match &p.what {
                What::Word(v) | What::Subject(v) | What::From(v) | What::To(v) | What::With(v) if !v.chars().any(char::is_alphanumeric) => {}
                What::From(v) if v.eq_ignore_ascii_case("me") => key(any(self.own.iter().map(|e| field("FROM", e)).collect())),
                What::To(v) if v.eq_ignore_ascii_case("me") => key(any(self.own.iter().flat_map(|e| [field("TO", e), field("CC", e)]).collect())),
                // TEXT would be shorter, but it also finds "mail" or "plain" in the technical headers of nearly everything.
                What::Word(v) => words(&[""], v, &["SUBJECT", "FROM", "TO", "CC", "BODY"]),
                What::Subject(v) => words(&["subject:"], v, &["SUBJECT"]),
                What::From(v) => words(&["from:"], v, &["FROM"]),
                What::To(v) => words(&["to:", "cc:"], v, &["TO", "CC"]),
                What::With(v) => words(&["from:", "to:", "cc:"], v, &["FROM", "TO", "CC"]),
                What::Unread => key(Cmd::new("UNSEEN")),
                What::Starred => key(Cmd::new("FLAGGED")),
                // More would be a long line, and the rows are checked anyway.
                What::Vip if !not && self.vips.len() <= 30 => key(any(self.vips.iter().map(|e| field("FROM", e)).collect())),
                // Files are checked with each row, and this leaves fewer of them.
                What::HasFile(_) | What::FileName(_) if gmail && !not => raw.push("has:attachment".into()),
                What::Larger(n) if !not => key(Cmd::new(format!("LARGER {}", (*n).saturating_sub(1).min(u64::from(u32::MAX))))),
                _ => {}
            }
        }
        // Servers count days in a zone of their own, so a day more on each side, and the rows are checked.
        let before = |t: i64| Cmd::new(format!("SENTBEFORE {}", imap_date(t.saturating_add(2 * DAY))));
        let since = |t: i64| Cmd::new(format!("SENTSINCE {}", imap_date(t.saturating_sub(DAY))));
        for t in self.query.times(self.now, &self.zone) {
            match (t.not, t.from, t.to) {
                (false, a, b) => { keys.extend(a.map(since)); keys.extend(b.map(before)); }
                (true, a, b) => keys.push(any([a.map(before), b.map(since)].into_iter().flatten().collect())),
            }
        }
        if !raw.is_empty() { keys.push(Cmd::new("X-GM-RAW ").string(&raw.join(" "))); }
        keys.into_iter().reduce(|a, b| a.raw(" ").join(b)).expect("never empty")
    }
}

/// In the order in which they are asked: first where deleted mail is.
fn boxes(shared: &Shared, a: &Account, list: &[crate::imap::ListEntry], gmail: bool, bridge: bool, ask: &Ask) -> Result<Vec<Box>> {
    let known = shared.store.folders(a.id)?;
    let own = shared.store.user_folders()?;
    let has = |p: &str| list.iter().any(|l| l.path == p);
    let mut taken = vec![];
    let mut out: Vec<Box> = vec![];
    for role in [Role::Inbox, Role::Sent, Role::Trash, Role::Archive, Role::Spam] {
        let path = known.iter().find(|f| f.role == role && has(&f.path)).map(|f| f.path.clone()).or_else(|| find_folder(list, role, &taken));
        let Some(path) = path else { continue };
        taken.push(path.clone());
        let all = gmail && list.iter().any(|l| l.path == path && l.has("\\All"));
        out.push(Box { path, role, name: role.name().unwrap_or_default().into(), all });
    }
    for l in list {
        if taken.contains(&l.path) || ["\\Noselect", "\\NonExistent", "\\All", "\\Flagged", "\\Important", "\\Drafts"].iter().any(|f| l.has(f)) { continue }
        // Bridge shows everything once more there.
        if bridge && ["Labels/", "Starred", "All Mail", "Drafts"].iter().any(|p| l.path.starts_with(p)) { continue }
        let name = own.iter().find(|f| f.account_id == a.id && f.path == l.path).map_or_else(|| { let n = decode(&l.path); if l.delimiter.is_empty() { n } else { n.replace(&l.delimiter, "/") } }, |f| f.name.clone());
        out.push(Box { path: l.path.clone(), role: Role::Folder, name, all: false });
    }
    // All of Gmail is in three folders. The others only show parts of it.
    if gmail && out.iter().any(|b| b.all) && !ask.folders() { out.retain(|b| b.all || matches!(b.role, Role::Trash | Role::Spam) || ask.query.places().any(|p| *p != Place::Anywhere)); }
    out.retain(|b| b.all && !ask.folders() && ask.query.places().all(|p| matches!(p, Place::Archive | Place::Anywhere)) || !b.all && ask.covers(b.role, std::slice::from_ref(&b.name)));
    out.sort_by_key(|b| match b.role { Role::Trash => 0, Role::Archive => 1, Role::Inbox => 2, Role::Sent => 3, Role::Spam => 4, _ => 5 });
    Ok(out)
}

pub async fn search(shared: &Arc<Shared>, a: &Account, ask: &Ask, post: &Post, limit: usize) -> Result<()> {
    let mut imap = super::imap(shared, a).await?;
    let gmail = imap.has("X-GM-EXT-1");
    let list = imap.list().await?;
    let boxes = boxes(shared, a, &list, gmail, imap.gluon, ask)?;
    let (mut rows, mut charset, mut refused, mut searched) = (Rows::default(), true, None, false);
    for b in &boxes {
        match folder(a, ask, &mut imap, b, gmail, &mut charset, limit).await {
            Ok(None) => continue,
            Ok(Some((new, more))) => { searched = true; rows.add(shared, new)?; rows.more |= more; }
            Err(e @ Error::Server(_)) if !imap.lost => { refused = Some(e); rows.missed.push(b.name.clone()); }
            Err(e) => return Err(e),
        }
        rows.show(post, limit);
    }
    rows.end(post, limit);
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    match refused { Some(e) if !searched => Err(e), _ => Ok(()) }
}

/// `None` if it is empty.
async fn folder(a: &Account, ask: &Ask, imap: &mut Imap, b: &Box, gmail: bool, charset: &mut bool, limit: usize) -> Result<Option<(Vec<Row>, bool)>> {
    let at = imap.examine(&b.path).await?;
    if at.exists == Some(0) { return Ok(None) }
    let mut uids = look(imap, ask, gmail, charset).await?;
    uids.reverse();
    if uids.len() > limit {
        // Deleted or moved mail has new numbers, so they say little about its age.
        let n = uids.len().min(ORDERED);
        let mut dated: Vec<(i64, u32)> = vec![];
        for chunk in uids[..n].chunks(1000) { dated.extend(imap.fetch(&uid_set(chunk), "(UID INTERNALDATE)").await?.0.iter().map(|i| (mime::received(i).unwrap_or(0), i.uid()))); }
        dated.retain(|d| uids.contains(&d.1));
        dated.sort_unstable_by(|a, b| b.cmp(a));
        let rest = uids.split_off(n);
        uids = dated.into_iter().map(|d| d.1).chain(rest).collect();
    }
    let labels = if b.all { " X-GM-LABELS" } else { "" };
    let (mut out, mut seen) = (vec![], 0);
    for chunk in uids.chunks(PAGE) {
        if out.len() >= limit || seen >= LOOKED_THROUGH.max(limit) { break }
        seen += chunk.len();
        let items = async |imap: &mut Imap, set: &str| match imap.fetch(set, &format!("(UID FLAGS INTERNALDATE {HEAD} BODYSTRUCTURE{labels})")).await {
            // The description of its parts may be what is wrong.
            Err(Error::Server(_)) => imap.fetch(set, &format!("(UID FLAGS INTERNALDATE {HEAD}{labels})")).await,
            r => r,
        };
        for mut i in items(imap, &uid_set(chunk)).await?.0 {
            if !chunk.contains(&i.uid()) || i.flag("\\Draft") { continue }
            if let Some(r) = row(a, imap.validity, b, &mut i, ask)? { out.push(r); }
        }
    }
    Ok(Some((out, uids.len() > seen)))
}

async fn look(imap: &mut Imap, ask: &Ask, gmail: bool, charset: &mut bool) -> Result<Vec<u32>> {
    let key = ask.criteria(gmail);
    if key.is_ascii() { return imap.search(key).await }
    if *charset {
        match imap.search(Cmd::new("CHARSET UTF-8 ").join(key)).await {
            Err(Error::Server(_)) if !imap.lost => *charset = false,
            r => return r,
        }
    }
    // Some know only this, although they do not say so.
    imap.search(ask.criteria(gmail)).await
}

fn row(a: &Account, validity: Option<u32>, b: &Box, i: &mut Item, ask: &Ask) -> Result<Option<Row>> {
    let labels: Vec<String> = i.get("X-GM-LABELS").map(|v| v.list().iter().map(|l| l.text().into_owned()).collect()).unwrap_or_default();
    let marked = |l: &str| labels.iter().any(|x| x.trim_start_matches('\\').eq_ignore_ascii_case(l) && x.starts_with('\\'));
    if marked("Draft") || marked("Drafts") { return Ok(None) }
    let role = if !b.all { b.role } else if marked("Inbox") { Role::Inbox } else if marked("Sent") { Role::Sent } else { Role::Archive };
    let files = i.get("BODYSTRUCTURE").map(|s| mime::files(s).0);
    let Some(m) = mime::read(&mime::Place { account_id: a.id, folder_id: 0, role }, i) else { return Ok(None) };
    let r = Row {
        account_id: a.id, place: role, place_name: if b.all { role.name().unwrap_or_default().into() } else { b.name.clone() }, subject: m.subject, from: m.from, to: m.to, date: m.date, seen: m.seen, starred: m.flagged,
        files: files.clone().unwrap_or_default(), snippet: String::new(), here: None, key: Key { at: At::Imap { path: b.path.clone(), validity, uid: m.uid }, message_id: m.message_id },
    };
    let names = if b.all { labels } else { vec![b.name.clone()] };
    Ok((ask.covers(role, &names) && ask.fits(&r, files.as_deref())).then_some(r))
}

/// Opens its folder and makes sure that the number still means this message.
async fn open(shared: &Arc<Shared>, a: &Account, r: &Row, change: bool) -> Result<(Imap, u32)> {
    let At::Imap { path, validity, uid } = &r.key.at else { return Err(gone()) };
    let mut imap = super::imap(shared, a).await?;
    if change { imap.select(path).await?; } else { imap.examine(path).await?; }
    // The number only holds as long as the folder does, and an id can belong to two.
    if imap.validity != *validity || validity.is_none() { return Err(gone()) }
    let items = imap.fetch(&uid.to_string(), "(UID ENVELOPE)").await?.0;
    if !items.iter().any(|i| i.uid() == *uid && is(i, &r.key.message_id)) { return Err(gone()) }
    Ok((imap, *uid))
}
fn is(i: &Item, id: &str) -> bool { envelope_id(i).map_or(mime::is_made_up(id), |e| e == id) }

/// Also the id that it gets if its own is taken here.
async fn whole(imap: &mut Imap, uid: u32, place: &mime::Place) -> Result<(IncomingMessage, String)> {
    let slim = format!("UID FLAGS INTERNALDATE BODY.PEEK[]<0.{MAX_SOURCE}>");
    for items in [format!("({slim} BODYSTRUCTURE)"), format!("({slim})")] {
        match imap.fetch(&uid.to_string(), &items).await {
            Ok((mut v, _)) => if let Some(m) = v.iter_mut().find(|i| i.uid() == uid).and_then(|i| mime::read_named(place, i)) { return Ok(m) },
            Err(Error::Server(_)) if !imap.lost => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::Server(t!("The mail server did not deliver this message").into()))
}

pub async fn read(shared: &Arc<Shared>, a: &Account, r: &Row) -> Result<IncomingMessage> {
    let (mut imap, uid) = open(shared, a, r, false).await?;
    let m = whole(&mut imap, uid, &mime::Place { account_id: a.id, folder_id: 0, role: r.place }).await?.0;
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    Ok(m)
}

pub async fn file(shared: &Arc<Shared>, a: &Account, r: &Row, part: &str) -> Result<Vec<u8>> {
    let (mut imap, uid) = open(shared, a, r, false).await?;
    let data = parts_at(&mut imap, uid, |i| is(i, &r.key.message_id), &[part.to_string()], gone).await?.pop().ok_or_else(gone)?;
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    Ok(data)
}

/// Its number in the inbox, from a server that does not say it. Another mail there can have the same id.
async fn arrived(imap: &mut Imap, inbox: &Folder, m: &IncomingMessage, own: &str) -> Result<Option<(u32, Option<u32>)>> {
    if mime::is_made_up(&m.message_id) { return Ok(None) }
    imap.enter(&inbox.path).await?;
    let all = match imap.search(Cmd::new("HEADER Message-ID ").string(&m.message_id)).await {
        // Not every server can search for an id with odd letters in it.
        Err(Error::Server(_)) if !imap.lost && !m.message_id.is_ascii() => return Ok(None),
        r => r?,
    };
    let place = mime::Place { account_id: inbox.account_id, folder_id: inbox.id, role: Role::Inbox };
    for uid in all.into_iter().rev().take(20) {
        let (x, name) = match whole(imap, uid, &place).await { Err(Error::Server(_)) if !imap.lost => continue, r => r? };
        let files = |m: &IncomingMessage| m.attachments.iter().map(|a| (a.filename.clone(), a.size)).collect::<Vec<_>>();
        if name == own || x.from.email == m.from.email && ugot_core::alike(&x.subject, &m.subject) && ugot_core::alike(&x.text, &m.text) && ugot_core::alike(&x.html, &m.html) && files(&x) == files(m) { return Ok(Some((uid, imap.validity))) }
    }
    Ok(None)
}

/// Gives its id once it is in the inbox. Where the server cannot move, it is copied and the original stays: nothing is erased here.
pub async fn to_inbox(shared: &Arc<Shared>, a: &Account, r: &Row) -> Result<String> {
    let inbox: Folder = shared.store.folders(a.id)?.into_iter().find(|f| f.role == Role::Inbox).ok_or_else(|| Error::Server(t!("a mail folder is missing").into()))?;
    let (mut imap, uid) = open(shared, a, r, true).await?;
    let (mut m, own) = whole(&mut imap, uid, &mime::Place { account_id: a.id, folder_id: inbox.id, role: Role::Inbox }).await?;
    let At::Imap { path, validity, .. } = &r.key.at else { return Err(gone()) };
    let mut at = Some((uid, *validity));
    if *path != inbox.path {
        let moves = imap.has("MOVE");
        let done = imap.run(Cmd::new(format!("UID {} {uid} ", if moves { "MOVE" } else { "COPY" })).string(&inbox.path)).await?.expect(t!("The mail server did not move the message"))?;
        at = copied_uids(&done).and_then(|map| map.get(&uid).copied()).map(|new| (new, copied_under(&done)));
        if at.is_none() { at = arrived(&mut imap, &inbox, &m, &own).await?; }
        // "Done" is also what a server says about a number that another app has just taken away. Then what is left behind tells whether it was moved or copied.
        if at.is_none() {
            imap.select(path).await?;
            let stays = imap.validity == *validity && imap.fetch(&uid.to_string(), "(UID ENVELOPE)").await?.0.iter().any(|i| i.uid() == uid && is(i, &r.key.message_id));
            let sure = !mime::is_made_up(&m.message_id) && m.message_id.is_ascii();
            if if moves { stays || sure } else { !stays } { return Err(Error::Server(t!("The mail server did not move the message").into())) }
        }
    }
    give_id(shared, &mut m, own)?;
    // The inbox may just have been numbered anew. Then the ordinary sync finds it there.
    if let Some((new, Some(v))) = at { if inbox.uid_validity == Some(v) { m.uid = new; shared.store.ingest(&m)?; } }
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    Ok(m.message_id)
}
