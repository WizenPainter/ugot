//! Building outgoing messages and sending what is due.

use crate::{escape_html, jmap_sync, mime, one_line, pop_sync, rich, smtp, sync, Error, Result, Shared};
use ugot_core::{actions::valid_email, now_ms, Account, AuthKind, Message, OutboxItem, Protocol, Provider, ReplyMode, Role};
use mail_builder::{headers::{address::Address, content_type::ContentType, message_id::MessageId}, mime::MimePart, MessageBuilder};
use std::{sync::{atomic::Ordering::SeqCst, Arc}, time::Duration};
use tokio::{sync::Semaphore, time::sleep};

/// About a day of "later".
const ENOUGH: u32 = 300;

pub async fn run(shared: Arc<Shared>) {
    let slots = Arc::new(Semaphore::new(4));
    loop {
        // Counted before claiming, so that shutdown can wait for what is on its way.
        shared.sending.fetch_add(1, SeqCst);
        let due = if shared.closing.load(SeqCst) { Ok(vec![]) } else { shared.store.claim_due(now_ms()) };
        for item in due.unwrap_or_else(|e| { log::warn!("outbox: {e}"); vec![] }) {
            shared.sending.fetch_add(1, SeqCst);
            let (shared, slots) = (shared.clone(), slots.clone());
            let all = shared.clone();
            all.tasks.keep(tokio::spawn(async move {
                let _slot = slots.acquire().await;
                crate::net::PATIENCE.scope(shared.services.pace.answer, deliver(&shared, item)).await;
                shared.sending.fetch_sub(1, SeqCst);
            }));
        }
        shared.sending.fetch_sub(1, SeqCst);
        let next = shared.store.next_send_at().ok().flatten().map_or(i64::MAX, |t| t - now_ms());
        // Not longer than this, because the clock can change and other processes can queue mail too.
        let rest = Duration::from_millis(next.clamp(50, 20_000) as u64);
        tokio::select! { _ = sleep(rest) => {} _ = shared.outbox.notified() => {} }
    }
}

async fn deliver(shared: &Arc<Shared>, item: OutboxItem) {
    let failed = |e: &Error| { let _ = shared.store.send_failed(item.id, &e.to_string()); };
    let account = match shared.store.account(item.draft.account_id) { Ok(Some(a)) => a, _ => return failed(&Error::Invalid(t!("This account is no longer here").into())) };
    let raw = match send(shared, &account, &item).await {
        Ok(raw) => raw,
        Err((e, at_the_door)) => {
            let e = e.explained();
            let tries = { let mut t = crate::lock(&shared.tries); let n = t.entry(item.id).or_default(); *n += 1; *n };
            // Only what certainly did not go out is tried again without asking. Offline that can take days; a server that keeps saying "later" means no after a while.
            let again = matches!(e, Error::Network(_) | Error::NoBridge) || matches!(e, Error::Busy(_)) && tries <= ENOUGH;
            let pause = shared.services.pace.pause(tries);
            // What is wrong with one message says nothing about the next.
            if at_the_door || matches!(e, Error::Network(_) | Error::NoBridge | Error::Busy(_) | Error::SignIn(_)) { shared.not_sent(&account, &e, if again { pause } else { shared.services.pace.rejected }); }
            if !again { crate::lock(&shared.tries).remove(&item.id); return failed(&e); }
            let _ = shared.store.send_postponed(item.id, now_ms() + pause.as_millis() as i64, &e.to_string());
            return;
        }
    };
    crate::lock(&shared.tries).remove(&item.id);
    shared.can_send(account.id, true);
    let _ = shared.set_cannot_send(account.id, None);
    if let Err(e) = shared.store.sent(item.id) { log::warn!("outbox: {e}"); }
    // Google and Microsoft file sent mail themselves. A failure here must not look like a failed send.
    if account.provider == Provider::Imap {
        let filed = match account.settings.protocol {
            Protocol::Imap => file_in_sent(shared, &account, &raw).await,
            Protocol::Pop => pop_sync::file_sent(shared, &account, &raw),
            Protocol::Jmap => Ok(()),
        };
        if let Err(e) = filed { log::warn!("account {}: no copy in Sent, {}", account.id, e.kind()); }
    }
    shared.wake(account.id);
}

/// An error comes with whether the server let us in at all.
async fn send(shared: &Shared, account: &Account, item: &OutboxItem) -> Result<Vec<u8>, (Error, bool)> {
    let inside = |e| (e, false);
    let raw = compose(shared, account, item).await.map_err(inside)?;
    let d = &item.draft;
    let mut to: Vec<String> = vec![];
    for a in d.to.iter().chain(&d.cc).chain(&d.bcc) { if !to.contains(a) { to.push(a.clone()); } }
    if account.settings.protocol == Protocol::Jmap { jmap_sync::send(shared, account, &to, &raw).await.map_err(inside)?; return Ok(raw); }
    match shared.smtp(account).await {
        Ok(mut smtp) => smtp.send(&account.email, &to, &raw).await.map_err(inside)?,
        // Refused at the door, so nothing was sent yet. Microsoft has a second way for these mailboxes.
        Err(Error::SignIn(why)) if account.provider == Provider::Microsoft && account.auth == AuthKind::OAuth => {
            let shown = |a: &&String| !d.to.contains(a) && !d.cc.contains(a);
            let bcc: Vec<String> = to.iter().filter(shown).cloned().collect();
            shared.tokens.graph_send(&shared.store, &*shared.secrets, account, &bcc, &raw).await.map_err(|e| if let Error::SignIn(_) = e { Error::SignIn(why) } else { e }).map_err(inside)?
        }
        Err(e) => return Err((e, true)),
    }
    Ok(raw)
}

async fn file_in_sent(shared: &Shared, account: &Account, raw: &[u8]) -> Result<()> {
    let Some(sent) = shared.store.folders(account.id)?.into_iter().find(|f| f.role == Role::Sent) else { return Err(Error::Server(t!("no Sent folder yet").into())) };
    let mut imap = shared.imap(account).await?;
    imap.run(crate::imap::Cmd::new("APPEND ").string(&sent.path).raw(" (\\Seen) ").literal(raw)).await?.expect("Could not save to Sent")?;
    let _ = imap.run(crate::imap::Cmd::new("LOGOUT")).await;
    Ok(())
}

fn to_html(s: &str) -> String { escape_html(s).replace("\r\n", "\n").replace('\n', "<br>") }

/// Wed, 18 Mar 2026 09:30:00 +0000
fn when(ms: i64) -> String { mail_parser::DateTime::from_timestamp(ms / 1000).to_rfc822() }

/// The line, or in a forward the lines, above the original.
pub fn quote_head(s: &Message, mode: ReplyMode) -> String {
    let who = if s.from.name.is_empty() { s.from.email.clone() } else { format!("{} <{}>", s.from.name, s.from.email) };
    if mode != ReplyMode::Forward { return t!("On {}, {who} wrote:", when(s.date)); }
    let to = s.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>().join(", ");
    t!("---------- Forwarded message ----------\nFrom: {who}\nDate: {}\nSubject: {}\nTo: {to}", when(s.date), s.subject)
}

async fn compose(shared: &Shared, account: &Account, item: &OutboxItem) -> Result<Vec<u8>> {
    let d = &item.draft;
    if let Some(bad) = d.to.iter().chain(&d.cc).chain(&d.bcc).chain([&account.email]).find(|a| !valid_email(a)) { return Err(Error::Invalid(t!("\"{}\" is not an email address", one_line(bad, 200)))); }
    let source = match d.source_id { Some(id) => shared.store.message(id)?.filter(|m| m.account_id == account.id), None => None };
    if source.is_none() && d.mode == ReplyMode::Forward { return Err(Error::Invalid(t!("The message to forward is no longer here").into())); }

    let mut text = if account.signature.trim().is_empty() { d.body.clone() } else { format!("{}\n\n{}", d.body, account.signature) };
    let mut html = rich::html(&d.body);
    if !account.signature.trim().is_empty() { html += &format!("<br><div>{}</div>", to_html(&account.signature)); }
    let mut files: Vec<(String, String, Vec<u8>)> = d.attachments.iter().map(|a| (a.mime.clone(), a.filename.clone(), a.data.clone())).collect();
    let people = |v: &[String]| Address::new_list(v.iter().map(|a| Address::new_address(None::<String>, a.clone())).collect());
    // No Bcc here, ever: it lives only in the envelope.
    let mut m = MessageBuilder::new().message_id(item.message_id.trim_matches(['<', '>']).to_string()).subject(one_line(&d.subject, 2000)).to(people(&d.to));
    let name = one_line(&account.name, 200);
    m = m.from(Address::new_address((!name.is_empty()).then_some(name), account.email.clone()));
    if !d.cc.is_empty() { m = m.cc(people(&d.cc)); }

    if let Some(s) = source {
        let head = quote_head(&s, d.mode);
        // Changed by the user: only what they left of it may go out, so not the HTML either.
        let quoted = match &d.quote { Some(q) => to_html(q), None if s.html.is_empty() => to_html(&s.text), None => s.html.clone() };
        let original = d.quote.as_ref().unwrap_or(&s.text);
        match d.mode {
            ReplyMode::Forward => {
                text += &format!("\n\n{head}\n\n{original}");
                html += &format!("<br><div>{}</div><br>{quoted}", to_html(&head));
                let parts: Vec<String> = s.attachments.iter().map(|a| a.part.clone()).collect();
                if !parts.is_empty() {
                    let data = sync::fetch_parts(shared, account, s.id, &parts).await?;
                    files.extend(s.attachments.into_iter().zip(data).map(|(a, data)| (a.mime, a.filename, data)));
                }
            }
            ReplyMode::Reply => {
                if d.quote.as_deref() != Some("") {
                text += &format!("\n\n{head}\n{}", original.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"));
                html += &format!("<br><div>{}</div><blockquote style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex\">{quoted}</blockquote>", escape_html(&head));
                }
                if !mime::is_made_up(&s.message_id) {
                    let bare = |id: &String| mime::message_id(id).map(|id| id.trim_matches(['<', '>']).to_string());
                    let refs: Vec<String> = s.references.iter().chain([&s.message_id]).filter_map(bare).collect();
                    if let Some(id) = refs.last() { m = m.in_reply_to(id.clone()); }
                    m = m.references(MessageId::new_list(refs.into_iter()));
                }
            }
            ReplyMode::New => {}
        }
    }
    // Other mail apps show the buttons for an invitation only when it is another form of the text, not a file beside it.
    let call = files.iter().position(|f| f.0.starts_with("text/calendar; method=")).map(|i| files.remove(i));
    let mut parts = vec![];
    for (mime, filename, data) in files {
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b));
        // Composite types must not be base64; servers and clients choke on that.
        let ok = mime.len() < 128 && mime.split_once('/').is_some_and(|(a, b)| plain(a) && plain(b) && !["multipart", "message"].contains(&a.to_ascii_lowercase().as_str()));
        let name = Some(mime::safe_name(&filename)).filter(|n| !n.is_empty()).unwrap_or_else(|| "attachment".into());
        parts.push((if ok { mime } else { "application/octet-stream".into() }, name, data));
    }
    if let Some((mime, _, data)) = call {
        let kind = ContentType::new("text/calendar").attribute("method", mime.rsplit('=').next().unwrap_or_default().to_string()).attribute("charset", "utf-8");
        let calendar = MimePart::new(kind, String::from_utf8_lossy(&data).into_owned());
        let mut all = vec![MimePart::new("multipart/alternative", vec![MimePart::new("text/plain", text), MimePart::new("text/html", html), calendar])];
        all.extend(parts.into_iter().map(|(mime, name, data)| MimePart::new(mime, data).attachment(name)));
        m = m.body(if all.len() == 1 { all.remove(0) } else { MimePart::new("multipart/mixed", all) });
    } else {
        m = m.text_body(text).html_body(html);
        for (mime, name, data) in parts { m = m.attachment(mime, name, data) }
    }
    Ok(smtp::crlf(&m.write_to_vec().map_err(|e| Error::Invalid(e.to_string()))?))
}
