//! Asking the store.

use super::{marks::Wanted, *};
use crate::{script::apart, threads::{only, unread, within, Of}, *};
use rusqlite::{params_from_iter, types::Value};
use std::collections::{hash_map::Entry, HashMap};

/// What a list asks for. Everything but `query` and `limit` only narrows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look { pub query: Query, pub accounts: Option<Vec<i64>>, /// One of the user's folders.
    pub folder: Option<i64>, /// As [`ThreadQuery::unread`].
    pub unread: Option<Vec<i64>>, /// Of each kind of [`Found`], but of Trash and Spam no more than [`FEW`] unless they are asked for.
    pub limit: usize, /// For so many of each kind [`Hit::excerpt`] is looked up.
    pub excerpts: usize }

/// Beside other mail. [`Counts`] tells how many there are, and `in:trash` shows them all.
pub const FEW: usize = 50;

/// Conversations, the newest first. Each is there once, by the best place that something in it was found in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found { /// Everywhere but in Trash and Spam.
    pub mail: Vec<Hit>, /// Found only in Trash.
    pub trash: Vec<Hit>, /// Found only in Spam. Empty unless `in:spam` or `in:anywhere` asks for it, or there is nothing else; see [`Counts::spam`].
    pub spam: Vec<Hit>, pub counts: Counts }
impl Found {
    /// In the order for one list: mail, then Trash, then Spam.
    pub fn all(&self) -> impl Iterator<Item = &Hit> { self.mail.iter().chain(&self.trash).chain(&self.spam) }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Hit { /// As the list of [`Hit::view`] shows it.
    pub thread: ThreadSummary, /// The newest message that fits.
    pub message: i64, /// Where that message is.
    pub place: Role, /// Its name on the screen, such as "Trash" or "Clients/Acme".
    pub place_name: String, /// For [`Store::thread_in`]. Trash and Spam only if nothing was found elsewhere.
    pub view: View, /// So many more messages of this conversation were found in Trash and in Spam, which `view` does not show.
    pub in_trash: usize, pub in_spam: usize, /// The text around what was found, in pieces, with whether each is what was looked for. `None` if it is not in the text; then there is still [`ThreadSummary::snippet`].
    pub excerpt: Option<Vec<(String, bool)>> }
/// Of conversations, all of them and not only those that are listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts { /// How long the three lists of [`Found`] are without a limit.
    pub mail: usize, pub trash: usize, pub spam: usize, /// With something found in this place, so one can count for several.
    pub places: Vec<(Role, usize)>, /// Without what is only in Spam, as for the years.
    pub accounts: Vec<(i64, usize)>, /// By the date of what was found, the latest first.
    pub years: Vec<(i32, usize)> }

/// The conditions on `messages m`.
#[derive(Default)]
struct Terms { wheres: Vec<String>, args: Vec<Value>, /// All of the words at once.
    words: Vec<String>, /// None of these.
    not: Vec<String>, /// Something is asked at all.
    any: bool }
impl Terms {
    fn add(&mut self, not: bool, sql: String, args: impl IntoIterator<Item = Value>) {
        self.any = true;
        self.wheres.push(format!("{}({sql})", if not { "NOT " } else { "" }));
        self.args.extend(args);
    }
    fn text(&mut self, not: bool, column: &str, v: &str) {
        let v = v.replace('"', "");
        if !v.chars().any(char::is_alphanumeric) { return }
        let word = format!("{column}\"{}\"*", apart(&v));
        self.any = true;
        if not { &mut self.not } else { &mut self.words }.push(word);
    }
    /// The words go last, and with them the conditions that are the same for every search.
    fn close(mut self, more: impl IntoIterator<Item = String>) -> (String, Vec<Value>) {
        let (words, not) = (self.words.join(" AND "), self.not.join(" OR "));
        let from = if words.is_empty() {
            if !not.is_empty() { self.wheres.push(format!("m.id NOT IN ({FTS})")); self.args.push(not.into()); }
            "messages m"
        } else {
            self.wheres.insert(0, "fts MATCH ? AND m.id = fts.rowid".into());
            self.args.insert(0, if not.is_empty() { words } else { format!("({words}) NOT ({not})") }.into());
            // Side by side, since both are in the order of the ids. A list of what fits would have to be built first.
            "fts CROSS JOIN messages m INDEXED BY messages_brief"
        };
        self.wheres.extend(more);
        (format!("FROM {from} WHERE {}", self.wheres.join(" AND ")), self.args)
    }
}
const FTS: &str = "SELECT rowid FROM fts WHERE fts MATCH ?";
const OWN: &str = "SELECT email FROM accounts";

fn phrase(v: &str) -> String { format!("\"{}\"", v.replace('"', "")) }

/// Most mail is in few conversations, and common words are in most mail. The usual hash takes longer than all else.
#[derive(Default)]
struct Mix(u64);
impl std::hash::Hasher for Mix {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, b: &[u8]) { for b in b { self.write_u64(u64::from(*b)) } }
    fn write_u64(&mut self, n: u64) { self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(26); }
    fn write_i64(&mut self, n: i64) { self.write_u64(n as u64) }
}
type ByThread<T> = HashMap<i64, T, std::hash::BuildHasherDefault<Mix>>;

/// The latest of these, that is so many of them, the latest first.
fn latest(mut v: Vec<(i64, i64)>, limit: usize) -> Vec<(i64, i64)> {
    if v.len() > limit { v.select_nth_unstable_by(limit, |a, b| b.cmp(a)); v.truncate(limit); }
    v.sort_unstable_by(|a, b| b.cmp(a));
    v
}

/// Of a conversation, what fits in mail, Trash or Spam. Small, since a common word fits most of all mail.
#[derive(Clone, Copy)]
struct Seen { date: i64, /// The latest that fits.
    id: i64, n: u32, account: u16, roles: u8 }
const ROLES: [Role; 6] = [Role::Inbox, Role::Archive, Role::Sent, Role::Folder, Role::Trash, Role::Spam];

impl Store {
    /// Words match by prefix and ignore accents. Also `from: to: with: subject: is:unread is:starred is:vip has:attachment in:folder in:spam in:trash` and "quoted phrases".
    ///
    /// Trash and Spam only for those who ask for them. That is for programs that act on what they find; people search with [`Store::find`].
    pub fn search(&self, query: &str, accounts: Option<&[i64]>, limit: usize) -> Result<Vec<ThreadSummary>> { self.search_in(query, accounts, None, None, limit) }
    /// The same within one of the user's folders. `only_unread`: as [`ThreadQuery::unread`].
    pub fn search_in(&self, query: &str, accounts: Option<&[i64]>, folder: Option<i64>, only_unread: Option<&[i64]>, limit: usize) -> Result<Vec<ThreadSummary>> {
        let (q, bin) = Query::simple(query);
        let of = match bin { Some(Place::Spam) => Of::Spam, Some(_) => Of::Trash, None => Of::Live };
        let mut t = self.terms(&q, false)?;
        t.any |= bin.is_some();
        if !t.any { return Ok(vec![]) }
        let mut more = vec![of.sql().to_string()];
        more.extend(accounts.map(only));
        more.extend(only_unread.map(|keep| unread(keep, match of { Of::Spam => View::Spam, Of::Trash => View::Trash, _ => View::Archive })));
        more.extend(folder.map(within));
        let (from, args) = t.close(more);
        let c = self.read();
        // Finding the latest of each conversation here takes half as long as with GROUP BY.
        let mut last: ByThread<i64> = Default::default();
        {
            let mut s = c.prepare_cached(&format!("SELECT m.thread_id, m.date {from}"))?;
            let mut rows = s.query(params_from_iter(args))?;
            while let Some(r) = rows.next()? { let (id, date): (i64, i64) = (r.get(0)?, r.get(1)?); last.entry(id).and_modify(|d| *d = date.max(*d)).or_insert(date); }
        }
        let ids: Vec<i64> = latest(last.into_iter().map(|(id, d)| (d, id)).collect(), limit).into_iter().map(|f| f.1).collect();
        Self::summarize(&c, &ids, of)
    }

    /// Everywhere, for a person who looks for something: also in Trash, which is told apart, while of Spam mostly only the number is given.
    /// What is only on the mail server is not here.
    pub fn find(&self, look: &Look) -> Result<Found> {
        let q = &look.query;
        let t = self.terms(q, true)?;
        if !t.any { return Ok(Found::default()) }
        let places: Vec<&Place> = q.places().filter(|p| !matches!(p, Place::Folder(_))).collect();
        let anywhere = places.is_empty() || places.contains(&&Place::Anywhere);
        let roles: Vec<&str> = places.iter().filter_map(|p| Some(match p { Place::Inbox => "'inbox'", Place::Sent => "'sent'", Place::Archive => "'archive'", Place::Trash => "'trash'", Place::Spam => "'spam'", _ => return None })).collect();
        let mut more = vec![if anywhere { "m.role != 'gone'".into() } else { format!("m.role IN ({})", roles.join(",")) }];
        more.extend(look.accounts.as_deref().map(only));
        more.extend(look.unread.as_deref().map(|k| format!("CASE m.role WHEN 'trash' THEN {} WHEN 'spam' THEN {} ELSE {} END", unread_in(k, "'trash'"), unread_in(k, "'spam'"), unread(k, View::Archive))));
        more.extend(look.folder.map(within));
        let (from, args) = t.close(more);
        let c = self.read();
        // In mail, Trash and Spam.
        let mut seen: [ByThread<Seen>; 3] = Default::default();
        let mut accounts: Vec<(i64, usize)> = vec![];
        {
            let mut s = c.prepare_cached(&format!("SELECT m.thread_id, m.date, m.id, m.role, m.account_id {from}"))?;
            let mut rows = s.query(params_from_iter(args))?;
            while let Some(r) = rows.next()? {
                let (thread, date, id): (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                let role = match r.get_ref(3)?.as_bytes().unwrap_or_default() { b"inbox" => 0, b"archive" => 1, b"sent" => 2, b"folder" => 3, b"trash" => 4, _ => 5 };
                match seen[if role < 4 { 0 } else { role - 3 }].entry(thread) {
                    Entry::Occupied(e) => { let x = e.into_mut(); if (date, id) > (x.date, x.id) { (x.date, x.id) = (date, id) } x.n += 1; x.roles |= 1 << role; }
                    Entry::Vacant(e) => {
                        let of: i64 = r.get(4)?;
                        let account = accounts.iter().position(|a| a.0 == of).unwrap_or_else(|| { accounts.push((of, 0)); accounts.len() - 1 });
                        e.insert(Seen { date, id, n: 1, account: account as u16, roles: 1 << role });
                    }
                }
            }
        }
        let spam_too = places.contains(&&Place::Spam) || places.contains(&&Place::Anywhere);
        let mut lists: [Vec<(i64, i64)>; 3] = Default::default();
        let (mut roles, mut years) = ([0; 6], Years::default());
        for (kind, some) in seen.iter().enumerate() {
            lists[kind].reserve(some.len());
            for (id, x) in some {
                for (i, n) in roles.iter_mut().enumerate() { *n += usize::from(x.roles >> i & 1) }
                if seen[..kind].iter().any(|better| better.contains_key(id)) { continue }
                lists[kind].push((x.date, *id));
                if kind < 2 || spam_too { accounts[usize::from(x.account)].1 += 1; years.add(x.date); }
            }
        }
        accounts.retain(|a| a.1 > 0);
        accounts.sort_unstable();
        let [mail, trash, spam] = lists;
        let counts = Counts { mail: mail.len(), trash: trash.len(), spam: spam.len(), places: ROLES.into_iter().zip(roles).filter(|x| x.1 > 0).collect(), accounts, years: years.0.into_iter().rev().map(|y| (y.0, y.3)).collect() };
        let spam = if !places.is_empty() || mail.is_empty() && trash.is_empty() { spam } else { vec![] };
        let wanted = Wanted::new(q, false);
        let mut lists = [(mail, Of::Live, View::Archive), (trash, Of::Trash, View::Trash), (spam, Of::Spam, View::Spam)].into_iter().enumerate().map(|(kind, (list, of, view))| {
            let ids: Vec<i64> = latest(list, if kind > 0 && places.is_empty() { look.limit.min(FEW) } else { look.limit }).into_iter().map(|x| x.1).collect();
            let mut body = c.prepare_cached("SELECT text FROM bodies WHERE message_id = ?")?;
            let mut place = c.prepare_cached("SELECT m.role, (SELECT f.name FROM filed x JOIN folders f ON f.id = x.folder_id WHERE x.message_id = m.id AND x.change >= 0 ORDER BY f.name LIMIT 1) FROM messages m WHERE m.id = ?")?;
            Self::summarize(&c, &ids, of)?.into_iter().enumerate().map(|(i, thread)| {
                let message = seen[kind][&thread.id].id;
                let id = thread.id;
                let more = |k: usize| if k > kind { seen[k].get(&id).map_or(0, |x| x.n as usize) } else { 0 };
                let (role, folder): (Role, Option<String>) = place.query_row([message], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let excerpt = if i < look.excerpts { body.query_row([message], |r| Ok(wanted.excerpt(r.get_ref(0)?.as_str()?)))? } else { None };
                Ok(Hit { thread, message, place: role, place_name: role.name().map(String::from).or(folder).unwrap_or_default(), view, in_trash: more(1), in_spam: more(2), excerpt })
            }).collect::<Result<Vec<Hit>>>()
        }).collect::<Result<Vec<_>>>()?.into_iter();
        let mut one = || lists.next().unwrap_or_default();
        Ok(Found { mail: one(), trash: one(), spam: one(), counts })
    }

    /// `full`: as [`Store::find`] understands it. [`Store::search`] knows no `me`, and `with:` only whole addresses.
    fn terms(&self, q: &Query, full: bool) -> Result<Terms> {
        let mut t = Terms::default();
        let mut files: Option<Vec<(i64, Vec<Attachment>)>> = None;
        for Part { not, what } in &q.parts {
            let not = *not;
            match what {
                What::Word(v) => t.text(not, "", v),
                What::Subject(v) => t.text(not, "subject : ", v),
                What::From(v) if full && v.eq_ignore_ascii_case("me") => t.add(not, format!("m.from_email IN ({OWN})"), []),
                What::To(v) if full && v.eq_ignore_ascii_case("me") => {
                    let own: Vec<String> = self.accounts()?.iter().map(|a| format!("recipients : {}", phrase(&a.email))).collect();
                    if own.is_empty() { t.add(not, "0".into(), []) } else { t.add(not, format!("m.id IN ({FTS})"), [own.join(" OR ").into()]) }
                }
                What::From(v) => t.text(not, "sender : ", v),
                What::To(v) => t.text(not, "recipients : ", v),
                What::With(v) if full && !v.contains('@') => t.text(not, "{sender recipients} : ", v),
                // To or from exactly this address, or with it in copy.
                What::With(v) => {
                    let v = v.to_lowercase();
                    let to = format!("recipients : {}", phrase(&v));
                    t.add(not, format!("m.id IN (SELECT id FROM messages WHERE from_email = ? UNION SELECT message_id FROM written WHERE email = ? UNION {FTS})"), [v.clone().into(), v.into(), to.into()]);
                }
                What::Unread => t.add(not, "m.seen = 0".into(), []),
                What::Starred => t.add(not, "m.flagged = 1".into(), []),
                What::Vip => t.add(not, "m.from_email IN (SELECT email FROM contacts WHERE vip)".into(), []),
                What::HasFile(None) => t.add(not, "m.attachments != '[]'".into(), []),
                What::Account(v) => { let ids = accounts_called(&self.accounts()?, v); t.add(not, only(&ids), []) }
                What::In(Place::Folder(v)) => {
                    let (v, all) = (v.to_lowercase(), self.user_folders()?);
                    let ids: Vec<String> = all.iter().filter(|f| { let n = f.name.to_lowercase(); n == v || n.ends_with(&format!("/{v}")) }).map(|f| within(f.id)).collect();
                    t.add(not, if ids.is_empty() { "0".into() } else { ids.join(" OR ") }, []);
                }
                // The places to look in are up to the caller.
                What::In(_) if !not => t.any = true,
                What::In(p) => t.add(true, match p { Place::Inbox => "m.role = 'inbox'", Place::Sent => "m.role = 'sent'", Place::Archive => "m.role = 'archive'", Place::Trash => "m.role = 'trash'", Place::Spam => "m.role = 'spam'", _ => "1" }.into(), []),
                What::Before(_) | What::After(_) | What::On(_) | What::Older(_) | What::Newer(_) => {
                    let one = Query { parts: vec![Part { not, what: what.clone() }] };
                    for x in one.times(now_ms(), &Zone::here()) {
                        t.add(not, [x.from.map(|a| format!("m.date >= {a}")), x.to.map(|b| format!("m.date < {b}"))].into_iter().flatten().collect::<Vec<_>>().join(" AND "), []);
                    }
                }
                What::HasFile(_) | What::FileName(_) | What::Larger(_) | What::Smaller(_) => {
                    if files.is_none() { files = Some(self.files()?) }
                    // Most mail has no files, so of those that are small it is easier to say which are not.
                    let small = matches!(what, What::Smaller(_));
                    let ids: Vec<i64> = files.iter().flatten().filter(|f| what.fits_files(&f.1) != Some(small)).map(|f| f.0).collect();
                    t.add(not != small, "m.id IN (SELECT value FROM json_each(?))".into(), [serde_json::to_string(&ids)?.into()]);
                }
                What::Unclear(_) => {}
            }
        }
        Ok(t)
    }
    fn files(&self) -> Result<Vec<(i64, Vec<Attachment>)>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, attachments FROM messages WHERE attachments != '[]'")?;
        let v = s.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?.map(|r| { let (id, j) = r?; Ok((id, serde_json::from_str(&j)?)) }).collect::<Result<_>>()?;
        Ok(v)
    }
}
fn unread_in(keep: &[i64], role: &str) -> String {
    format!("(m.thread_id IN (SELECT u.thread_id FROM messages u WHERE u.role = {role} AND u.seen = 0) OR m.thread_id IN ({}))", keep.iter().map(i64::to_string).collect::<Vec<_>>().join(","))
}

/// When each year begins here, so that not every date has to be taken apart.
#[derive(Default)]
struct Years(Vec<(i32, i64, i64, usize)>);
impl Years {
    fn add(&mut self, at: i64) {
        if let Some(y) = self.0.iter_mut().find(|y| y.1 <= at && at < y.2) { y.3 += 1; return }
        let (z, year) = (Zone::here(), crate::format::local(at).year());
        let (a, b) = Date::Year(year).span(at, &z);
        let i = self.0.partition_point(|y| y.0 < year);
        if self.0.get(i).is_some_and(|y| y.0 == year) { self.0[i].3 += 1 } else { self.0.insert(i, (year, a, b, 1)) }
    }
}
