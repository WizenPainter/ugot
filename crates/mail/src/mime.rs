//! Turning hostile bytes into an [`IncomingMessage`]. Whatever arrives, the
//! result is bounded and nothing here may panic or loop.

use crate::{imap::{Item, Val}, one_line};
use base64::{prelude::BASE64_STANDARD, Engine as _};
use ugot_core::{actions::DirtyMessage, alike, now_ms, Address, Attachment, Automatic, IncomingMessage, Message, Role};
use mail_parser::{decoders::html::html_to_text, MessageParser, MimeHeaders, PartType};
use sha2::{Digest, Sha256};

/// Room for one message with its inlined pictures.
const MAX_HTML: usize = 6 << 20;
const MAX_TEXT: usize = 2 << 20;
const MAX_ATTACHMENTS: usize = 200;
const MAX_ADDRESSES: usize = 500;

/// Where a fetched message belongs.
pub struct Place { pub account_id: i64, pub folder_id: i64, pub role: Role }

pub fn read(place: &Place, item: &mut Item) -> Option<IncomingMessage> { read_named(place, item).map(|r| r.0) }
/// Also the id that it gets if its own is taken.
pub fn read_named(place: &Place, item: &mut Item) -> Option<(IncomingMessage, String)> {
    let source = item.body()?;
    let (parts, inline) = item.get("BODYSTRUCTURE").map(files).unwrap_or_default();
    let received = received(item);
    let blank = IncomingMessage { uid: item.uid(), seen: item.flag("\\Seen"), flagged: item.flag("\\Flagged"), date: received.unwrap_or_else(now_ms).min(now_ms()), attachments: parts, ..blank(place, &source) };
    let own = blank.message_id.clone();
    Some((careful(&source, blank, Some(inline)), own))
}
/// The mail that has its id already is another one, so this gets its own. Anybody who knows an id can write one.
pub fn rename(m: &mut IncomingMessage, own: String) {
    let taken = std::mem::replace(&mut m.message_id, own);
    m.references.retain(|r| *r != taken);
    m.references.push(taken);
}

/// Whether two messages with one id say the same. Ordinary copies do not agree in everything: a mailing list adds a line at the end or a mark to the
/// subject, and some servers write the HTML anew. So one piece more or less in one place is still the same, and of HTML only what can be read counts.
pub fn same_content(known: &Message, m: &IncomingMessage) -> bool {
    let files = |all: &[Attachment]| all.iter().map(|a| (a.filename.clone(), a.size)).collect::<Vec<_>>();
    let seen = |html: &str| html_to_text(html);
    m.from.email.eq_ignore_ascii_case(&known.from.email) && nearly(&known.subject, &m.subject) && nearly(&known.text, &m.text) && files(&known.attachments) == files(&m.attachments)
        && (alike(&known.html, &m.html) || nearly(&seen(&known.html), &seen(&m.html)))
}
/// Whether another mail that is here has the id of this one.
pub fn is_taken(store: &ugot_core::Store, m: &IncomingMessage) -> crate::Result<bool> {
    let Some((id, _)) = store.find_message(m.account_id, &m.message_id)? else { return Ok(false) };
    Ok(store.message(id)?.is_some_and(|known| !same_content(&known, m)))
}
pub fn nearly(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split_whitespace().collect(), b.split_whitespace().collect());
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let start = short.iter().zip(&long).take_while(|(x, y)| x == y).count();
    let end = short.iter().rev().zip(long.iter().rev()).take_while(|(x, y)| x == y).count();
    start + end >= short.len() && long.len() - short.len() <= 200
}
/// Whether what the server calls by this id can be that message.
pub fn answers_to(known: &Message, id: Option<String>) -> bool { id.map_or(is_made_up(&known.message_id), |id| id == known.message_id || is_made_up(&known.message_id) && known.references.contains(&id)) }

/// Whether what was just read is the message that was chosen. If that was found by its id alone, the text counts as well.
pub fn is_chosen(m: &DirtyMessage, known: &Message, r: &IncomingMessage) -> bool {
    let id = if is_made_up(&m.message_id) { (is_made_up(&r.message_id) || known.references.contains(&r.message_id)) && !m.traced } else { r.message_id == m.message_id };
    // A date in the future is shown as that of now.
    let date = r.date == known.date || r.date > now_ms() - 60_000;
    id && date && r.from.email.eq_ignore_ascii_case(&known.from.email) && alike(&r.subject, &known.subject) && (!m.traced || alike(&r.text, &known.text))
}

/// When the server got it.
pub fn received(item: &Item) -> Option<i64> { item.get("INTERNALDATE").and_then(|v| internal_date(&v.text())) }

/// For mail without an id, or with one that is taken.
pub fn made_up(source: &[u8]) -> String { format!("<{}@ugot.local>", Sha256::digest(source).iter().take(16).map(|b| format!("{b:02x}")).collect::<String>()) }

fn blank(place: &Place, source: &[u8]) -> IncomingMessage {
    IncomingMessage {
        account_id: place.account_id, folder_id: place.folder_id, uid: 0, role: place.role, seen: false, flagged: false,
        // The same mail gives the same made-up id in every folder, so a move still finds it.
        message_id: made_up(source), references: vec![], subject: String::new(), from: Address::new("", "unknown"), reply_to: vec![], to: vec![], cc: vec![], bcc: vec![],
        date: now_ms(), text: String::new(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default(),
    }
}

/// A message that is here from start to end, so its attachments are read from the message itself.
pub fn read_whole(place: &Place, source: &[u8]) -> IncomingMessage {
    careful(source, blank(place, source), None)
}

/// A message whose attachments the server described.
pub fn read_described(place: &Place, source: &[u8], received: Option<i64>, attachments: Vec<Attachment>, inline: Vec<(String, Attachment)>) -> IncomingMessage {
    careful(source, IncomingMessage { date: received.unwrap_or_else(now_ms).min(now_ms()), attachments, ..blank(place, source) }, Some(inline))
}

fn careful(source: &[u8], blank: IncomingMessage, inline: Option<Vec<(String, Attachment)>>) -> IncomingMessage {
    let parsed = std::panic::catch_unwind(|| parse(source, blank.clone(), inline));
    parsed.unwrap_or_else(|_| IncomingMessage { subject: "(This message could not be read)".into(), ..blank })
}

/// When the last server on its way took this message, or else when it says it was written.
pub fn received_at(head: &[u8]) -> Option<i64> {
    let p = MessageParser::default().parse_headers(head).map(Parsed)?;
    let date = p.0.received().and_then(|r| r.date).or_else(|| p.0.date().copied()).filter(|d| d.is_valid())?;
    Some(date.to_timestamp().saturating_mul(1000)).filter(|d| *d > 0)
}

/// Messages within messages, tens of thousands deep, would overflow the stack when
/// dropped the ordinary way. This takes them apart one by one.
struct Parsed<'a>(mail_parser::Message<'a>);
impl Drop for Parsed<'_> {
    fn drop(&mut self) {
        let mut todo = vec![std::mem::take(&mut self.0)];
        while let Some(mut m) = todo.pop() {
            for part in m.parts.drain(..) { if let PartType::Message(inner) = part.body { todo.push(inner); } }
        }
    }
}

fn parse(source: &[u8], mut m: IncomingMessage, inline: Option<Vec<(String, Attachment)>>) -> IncomingMessage {
    let Some(parsed) = MessageParser::default().parse(source).map(Parsed) else { return m };
    let p = &parsed.0;
    let cut_off = inline.is_some() && source.len() >= crate::sync::MAX_SOURCE;
    let mut inline = inline.unwrap_or_else(|| {
        let (parts, inline) = files_in(p);
        m.attachments = parts;
        inline
    });
    let raw = |name: &'static str| p.header_raw(name).unwrap_or_default();
    if let Some(id) = message_id(raw("Message-ID")) { m.message_id = id; }
    m.references = ids(raw("References"));
    m.references.extend(ids(raw("In-Reply-To")));
    m.subject = one_line(p.subject().unwrap_or_default(), 1000);
    if let Some(a) = addresses(p.from()).into_iter().next() { m.from = a; }
    m.reply_to = addresses(p.reply_to());
    m.to = addresses(p.to());
    m.cc = addresses(p.cc());
    m.bcc = addresses(p.bcc());
    if let Some(d) = p.date().filter(|d| d.is_valid()).map(|d| d.to_timestamp().saturating_mul(1000)).filter(|d| *d > 0) { m.date = d.min(now_ms()); }
    m.unsubscribe = unsubscribe(raw("List-Unsubscribe"));
    m.list_id = p.header_raw("List-ID").is_some();
    let kind = |t: Option<&mail_parser::ContentType>, a: &str, b: &str| t.is_some_and(|t| t.c_type.eq_ignore_ascii_case(a) && t.c_subtype.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(b)));
    let said = |name: &'static str| { let v = raw(name).trim().to_ascii_lowercase(); !v.is_empty() && v != "no" };
    let report = kind(p.content_type(), "multipart", "report");
    if report || said("Auto-Submitted") || said("X-Autoreply") || said("X-Autorespond") || raw("Precedence").trim().eq_ignore_ascii_case("auto_reply") || raw("Return-Path").trim() == "<>" { m.extra.automatic = Automatic::Reply; }
    if report {
        let part = |i: usize| p.parts.get(i).and_then(|x| source.get(x.offset_body as usize..x.offset_end as usize)).unwrap_or_default();
        let all = || (0..p.parts.len()).take(MAX_ATTACHMENTS);
        // Not when it is only late.
        let failed = |b: &[u8]| String::from_utf8_lossy(&b[..b.len().min(100_000)]).lines().any(|l| l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("action") && v.trim().eq_ignore_ascii_case("failed")));
        if all().any(|i| kind(p.parts[i].content_type(), "message", "delivery-status") && failed(part(i))) { m.extra.automatic = Automatic::Bounce; }
        // Few servers say which message it is about in the headers, but all send it back.
        for i in all() { if kind(p.parts[i].content_type(), "message", "rfc822") || kind(p.parts[i].content_type(), "text", "rfc822-headers") { if let Some(id) = id_of(part(i)).filter(|id| !m.references.contains(id)) { m.references.push(id); } } }
    }
    m.extra.utc_offset = p.date().filter(|d| d.is_valid()).map(|d| (i32::from(d.tz_hour) * 60 + i32::from(d.tz_minute)) * if d.tz_before_gmt { -1 } else { 1 });
    m.extra.invitation = p.parts.iter().filter(|x| kind(x.content_type(), "text", "calendar") || kind(x.content_type(), "application", "ics")).take(10).find_map(|x| {
        let text = match &x.body { PartType::Text(t) => t.to_string(), PartType::Binary(b) | PartType::InlineBinary(b) => String::from_utf8_lossy(b).into_owned(), _ => return None };
        ugot_core::calendar::is_invitation(&text).then_some(text)
    });
    m.bulk = ["bulk", "list", "junk"].contains(&raw("Precedence").trim().to_ascii_lowercase().as_str());

    for part in p.text_bodies() {
        match &part.body {
            PartType::Html(h) => append(&mut m.text, &html_to_text(cut(h, MAX_TEXT)), MAX_TEXT),
            PartType::Text(t) => append(&mut m.text, t, MAX_TEXT),
            _ => {}
        }
    }
    if p.html_bodies().any(|b| matches!(b.body, PartType::Html(_))) {
        for part in p.html_bodies() {
            match &part.body {
                PartType::Html(h) => append(&mut m.html, h, MAX_HTML),
                PartType::Text(t) => append(&mut m.html, &format!("<pre style=\"white-space:pre-wrap\">{}</pre>", crate::escape_html(t)), MAX_HTML),
                _ => {}
            }
        }
        // Pictures sent along with the message are shown in place; the page itself may load nothing.
        for part in p.parts.iter().filter(|p| p.content_id().is_some()).take(MAX_ATTACHMENTS) {
            let (Some(cid), PartType::Binary(data) | PartType::InlineBinary(data)) = (part.content_id(), &part.body) else { continue };
            let Some(kind) = part.content_type().filter(|t| t.c_type.eq_ignore_ascii_case("image")).and_then(|t| t.c_subtype.as_deref()).filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))) else { continue };
            // An image cut off by the size limit stays a normal attachment.
            if cut_off && part.offset_end as usize >= source.len() { continue; }
            let cid = cid.trim_matches(['<', '>', ' ']);
            let needle = format!("cid:{cid}");
            let uses = if cid.is_empty() { 0 } else { m.html.matches(&needle).count() };
            if uses == 0 || (data.len() / 3 + 1).saturating_mul(4).saturating_mul(uses).saturating_add(m.html.len()) > MAX_HTML { continue; }
            m.html = m.html.replace(&needle, &format!("data:image/{kind};base64,{}", BASE64_STANDARD.encode(data)));
            inline.retain(|(id, _)| id != cid);
        }
    }
    // A picture that found no place in the text would otherwise be invisible.
    m.attachments.extend(inline.into_iter().map(|(_, a)| a));
    m.attachments.truncate(MAX_ATTACHMENTS);
    m
}

fn cut(s: &str, max: usize) -> &str {
    let mut n = max.min(s.len());
    while !s.is_char_boundary(n) { n -= 1; }
    &s[..n]
}
fn append(to: &mut String, s: &str, max: usize) {
    if !to.is_empty() && !s.is_empty() { to.push('\n'); }
    to.push_str(cut(s, max.saturating_sub(to.len())));
}

fn addresses(a: Option<&mail_parser::Address>) -> Vec<Address> {
    let one = |a: &mail_parser::Addr| {
        let email = one_line(a.address()?, 320).replace([' ', '<', '>'], "");
        (!email.is_empty()).then(|| Address::new(one_line(a.name().unwrap_or_default(), 200), email))
    };
    a.map(|a| a.iter().filter_map(one).take(MAX_ADDRESSES).collect()).unwrap_or_default()
}

pub fn blind_copies(head: &[u8]) -> Vec<Address> { std::panic::catch_unwind(|| MessageParser::default().parse_headers(head).map(|p| addresses(p.bcc()))).ok().flatten().unwrap_or_default() }
pub fn id_of(head: &[u8]) -> Option<String> { std::panic::catch_unwind(|| MessageParser::default().parse_headers(head).and_then(|p| message_id(p.header_raw("Message-ID")?))).ok().flatten() }

/// Every `<id>` in a References or In-Reply-To header.
fn ids(raw: &str) -> Vec<String> {
    let all: Vec<String> = raw.split('<').skip(1).filter_map(|s| s.split_once('>')).filter_map(|(id, _)| message_id(id)).collect();
    all[all.len().saturating_sub(100)..].to_vec()
}

/// One form for the header, the envelope and the search, always in angle brackets.
pub fn message_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let id = raw.split_once('<').map_or(raw, |(_, r)| r.split('>').next().unwrap_or(r)).trim();
    let bad = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>');
    (!id.is_empty() && id.len() <= 900 && !id.contains(bad)).then(|| format!("<{id}>"))
}

/// For mail that came without an id; the server cannot search for it.
pub fn is_made_up(id: &str) -> bool { id.ends_with("@ugot.local>") }

pub fn unsubscribe(raw: &str) -> Option<String> {
    let raw: String = raw.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    let links: Vec<&str> = raw.split('<').skip(1).filter_map(|s| s.split_once('>')).map(|(u, _)| u).filter(|u| u.len() < 4000).collect();
    let find = |scheme: &str| links.iter().find(|u| u.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme)));
    find("https:").or_else(|| find("mailto:")).map(|s| s.to_string())
}

/// `17-Jul-1996 02:44:25 -0700`
fn internal_date(s: &str) -> Option<i64> {
    let (day, rest) = s.trim().split_once(' ')?;
    let d = mail_parser::DateTime::parse_rfc822(&format!("{} {rest}", day.replace('-', " ")))?;
    (d.is_valid() && d.to_timestamp() > 0).then(|| d.to_timestamp() * 1000)
}

/// Attachments, and separately the pictures that the HTML is expected to show, by Content-ID.
pub fn files(structure: &Val) -> (Vec<Attachment>, Vec<(String, Attachment)>) {
    let (mut out, mut inline) = (vec![], vec![]);
    walk(structure, "", &mut |leaf| {
        if out.len() + inline.len() >= MAX_ATTACHMENTS { return; }
        let mime = leaf.mime();
        let (kind, params) = leaf.disposition();
        let name = file_name(leaf.v.get(2).map(Val::list).unwrap_or_default(), params);
        let attached = kind.eq_ignore_ascii_case("attachment");
        if !attached && name.is_none() && mime != "message/rfc822" && !mime.starts_with("image/") { return; }
        let id = leaf.v.get(3).map(|v| v.text().trim_matches(['<', '>', ' ']).to_string()).unwrap_or_default();
        let filename = name.unwrap_or_else(|| if mime == "message/rfc822" { "message.eml".into() } else { "attachment".into() });
        let a = Attachment { part: leaf.part.clone(), filename, size: leaf.size(), mime };
        if !attached && !id.is_empty() && a.mime.starts_with("image/") { inline.push((id, a)); } else { out.push(a); }
    });
    (out, inline)
}

/// The same from the message itself. Parts are named by their place in it, as [`part_of`] finds them.
fn files_in(p: &mail_parser::Message) -> (Vec<Attachment>, Vec<(String, Attachment)>) {
    let (mut out, mut inline) = (vec![], vec![]);
    for (i, part) in p.parts.iter().enumerate() {
        if matches!(part.body, PartType::Multipart(_)) || out.len() + inline.len() >= MAX_ATTACHMENTS { continue; }
        let mime = match (&part.body, part.content_type()) {
            (PartType::Message(_), _) => "message/rfc822".into(),
            (_, Some(t)) => format!("{}/{}", t.c_type, t.c_subtype.as_deref().unwrap_or("plain")).to_ascii_lowercase(),
            _ => "text/plain".to_string(),
        };
        let mime = if mime.len() < 128 && mime.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+-._".contains(&b)) { mime } else { "application/octet-stream".into() };
        let attached = part.content_disposition().is_some_and(|d| d.is_attachment());
        let name = part.attachment_name().map(safe_name).filter(|n| !n.is_empty());
        if !attached && name.is_none() && mime != "message/rfc822" && !mime.starts_with("image/") { continue; }
        let filename = name.unwrap_or_else(|| if mime == "message/rfc822" { "message.eml".into() } else { "attachment".into() });
        let id = part.content_id().map(|c| c.trim_matches(['<', '>', ' ']).to_string()).unwrap_or_default();
        let a = Attachment { part: i.to_string(), filename, size: u64::from(part.offset_end.saturating_sub(part.offset_body)), mime };
        if !attached && !id.is_empty() && a.mime.starts_with("image/") { inline.push((id, a)); } else { out.push(a); }
    }
    (out, inline)
}

/// The decoded content of a part that [`read_whole`] listed.
pub fn part_of(source: &[u8], part: &str) -> Option<Vec<u8>> {
    let read = || {
        let p = MessageParser::default().parse(source).map(Parsed)?;
        let part = p.0.parts.get(part.parse::<usize>().ok()?)?;
        let body = source.get(part.offset_body as usize..part.offset_end as usize)?.to_vec();
        Some(decode(match part.encoding { mail_parser::Encoding::Base64 => "base64", mail_parser::Encoding::QuotedPrintable => "quoted-printable", mail_parser::Encoding::None => "" }, body))
    };
    std::panic::catch_unwind(read).ok().flatten()
}

/// Transfer encoding and encoded size of one part, if the message has it.
pub fn encoding_of(structure: &Val, part: &str) -> Option<(String, u64)> {
    let mut found = None;
    walk(structure, "", &mut |leaf| if leaf.part == part { found = Some((leaf.v.get(5).map(|v| v.text().to_ascii_lowercase()).unwrap_or_default(), leaf.size())); });
    found
}

pub fn decode(encoding: &str, body: Vec<u8>) -> Vec<u8> {
    match encoding {
        "base64" => {
            let clean: Vec<u8> = body.iter().copied().filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')).collect();
            let lenient = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent));
            // One leftover character carries no data.
            let n = if clean.len() % 4 == 1 { clean.len() - 1 } else { clean.len() };
            lenient.decode(&clean[..n]).unwrap_or(body)
        }
        "quoted-printable" => {
            let hex = |i: usize| body.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
            let (mut out, mut i) = (Vec::with_capacity(body.len()), 0);
            while i < body.len() {
                if body[i] != b'=' { out.push(body[i]); i += 1; }
                else if let Some(b) = hex(i + 1) { out.push(b); i += 3; }
                else if body[i + 1..].starts_with(b"\r\n") { i += 3; }
                else if body[i + 1..].starts_with(b"\n") { i += 2; }
                else { out.push(b'='); i += 1; }
            }
            out
        }
        _ => body,
    }
}

struct Leaf<'a> { part: String, v: &'a [Val] }
impl Leaf<'_> {
    fn mime(&self) -> String {
        let s = format!("{}/{}", self.v[0].text(), self.v.get(1).map(Val::text).unwrap_or_default()).to_ascii_lowercase();
        if s.len() < 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+-._".contains(&b)) { s } else { "application/octet-stream".into() }
    }
    fn size(&self) -> u64 { self.v.get(6).and_then(|v| v.text().parse().ok()).unwrap_or(0) }
    fn disposition(&self) -> (String, &[Val]) {
        let at = match self.mime().as_str() { "message/rfc822" => 11, m if m.starts_with("text/") => 9, _ => 8 };
        let d = self.v.get(at).map(Val::list).unwrap_or_default();
        (d.first().map(|v| v.text().into_owned()).unwrap_or_default(), d.get(1).map(Val::list).unwrap_or_default())
    }
}

/// Visits every non-multipart part. An attached message counts as one part.
fn walk(v: &Val, part: &str, f: &mut dyn FnMut(Leaf)) {
    let list = v.list();
    match list.first() {
        Some(Val::List(_)) => {
            for (i, child) in list.iter().take_while(|c| matches!(c, Val::List(_))).enumerate() {
                walk(child, &if part.is_empty() { (i + 1).to_string() } else { format!("{part}.{}", i + 1) }, f);
            }
        }
        Some(_) => f(Leaf { part: if part.is_empty() { "1".into() } else { part.into() }, v: list }),
        None => {}
    }
}

/// The name from either header, whichever of the many encodings it uses.
fn file_name(content_type: &[Val], disposition: &[Val]) -> Option<String> {
    let header = |params: &[Val], key: &str| {
        let mut h = String::new();
        for [k, v] in params.as_chunks::<2>().0.iter().take(100) {
            let (k, v) = (k.text(), one_line(&v.text(), 2000));
            if !k.get(..key.len()).is_some_and(|s| s.eq_ignore_ascii_case(key)) || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'*') { continue; }
            // Percent-encoded values are only recognised without quotes.
            if k.ends_with('*') { h += &format!("; {k}={}", v.replace([';', '"', ' '], "")); } else { h += &format!("; {k}=\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")); }
        }
        h
    };
    let fake = format!("Content-Type: a/b{}\r\nContent-Disposition: attachment{}\r\n\r\n", header(content_type, "name"), header(disposition, "filename"));
    let p = MessageParser::default().parse_headers(fake.as_bytes())?;
    let mut name = p.parts.first()?.attachment_name()?.to_string();
    if name.contains("=?") { name = MessageParser::default().parse_headers(format!("Subject: {name}\r\n\r\n").as_bytes())?.subject().unwrap_or(&name).to_string(); }
    Some(safe_name(&name)).filter(|n| !n.is_empty())
}

/// A name that is only a name: no folders, no invisible characters that disguise the ending.
pub fn safe_name(name: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let s: String = name.chars().filter(|c| !hidden(*c)).map(|c| if matches!(c, '/' | '\\' | ':') { '_' } else { c }).collect();
    let s = s.trim().trim_start_matches('.');
    // Keep the ending of a very long name.
    let n = s.chars().count();
    if n <= 200 { s.into() } else { s.chars().take(150).chain(s.chars().skip(n - 50)).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(source: &[u8], inline: Vec<(String, Attachment)>) -> IncomingMessage {
        let blank = IncomingMessage {
            account_id: 1, folder_id: 1, uid: 1, role: Role::Inbox, seen: false, flagged: false, message_id: "<made@ugot.local>".into(), references: vec![], subject: String::new(), from: Address::new("", "unknown"),
            reply_to: vec![], to: vec![], cc: vec![], bcc: vec![], date: 5, text: String::new(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default(),
        };
        parse(source, blank, Some(inline))
    }
    fn s(v: &str) -> Val { Val::Str(v.into()) }

    #[test]
    fn reads_headers_charsets_and_pictures() {
        let raw = b"From: =?iso-8859-1?Q?Jos=E9?= <Jose@X.dev>\r\nBcc: C <c@x.dev>\r\nTo: Team: a@x.dev, \"B, C\" <b@x.dev>;\r\nSubject: =?windows-1252?Q?caf=E9_=80?=\r\nReferences: <1@x>\r\n <2@x>\r\nIn-Reply-To: <2@x>\r\nMessage-ID: <3@x>\r\nPrecedence: Bulk\r\nList-Id: <l.x>\r\nList-Unsubscribe: <mailto:u@x.dev>,\r\n <https://x.dev/u>\r\nDate: Wed, 18 Mar 2026 09:30:00 +0100\r\nContent-Type: multipart/related; boundary=B\r\n\r\n--B\r\nContent-Type: text/html; charset=koi8-r\r\n\r\n<p>\xf0\xd2\xc9 <img src=\"cid:pic@x\">\r\n--B\r\nContent-Type: image/png\r\nContent-ID: <pic@x>\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC\r\n--B--\r\n";
        let pic = |id: &str| (id.to_string(), Attachment { part: "2".into(), filename: id.into(), mime: "image/png".into(), size: 4 });
        let m = message(raw, vec![pic("pic@x"), pic("lost@x")]);
        assert_eq!((m.from, m.subject.as_str(), m.message_id.as_str()), (Address::new("José", "Jose@X.dev"), "café €", "<3@x>"));
        assert_eq!(m.to, [Address::new("", "a@x.dev"), Address::new("B, C", "b@x.dev")]);
        assert_eq!((m.bcc, blind_copies(raw), id_of(raw).as_deref()), (vec![Address::new("C", "c@x.dev")], vec![Address::new("C", "c@x.dev")], Some("<3@x>")));
        assert_eq!(m.references, ["<1@x>", "<2@x>", "<2@x>"]);
        assert!(m.bulk && m.list_id && m.unsubscribe.as_deref() == Some("https://x.dev/u"));
        assert!(m.html.contains("При <img src=\"data:image/png;base64,AAEC\">"), "{}", m.html);
        assert_eq!((m.text.trim(), m.date), ("При", 1_773_822_600_000));
        // Shown in the text, so not listed; the other one would be invisible otherwise.
        assert_eq!(m.attachments.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(), ["lost@x"]);
    }

    #[test]
    fn tells_machines_from_people_and_where_they_are() {
        let is = |head: &str| { let m = message(format!("From: a@x.dev\r\nDate: Tue, 22 Dec 2026 09:00:00 +0530\r\n{head}\r\n\r\nx").as_bytes(), vec![]); (m.extra.automatic, m.extra.utc_offset) };
        for head in ["Auto-Submitted: auto-replied", "X-Autoreply: yes", "Precedence: auto_reply", "Return-Path: <>"] { assert_eq!(is(head), (Automatic::Reply, Some(330)), "{head}") }
        for head in ["Auto-Submitted: no", "Precedence: bulk", "Subject: Automatic reply", "Return-Path: <a@x.dev>"] { assert_eq!(is(head).0, Automatic::No, "{head}") }
        // Only late, not lost.
        let report = |action: &str| message(format!("From: d@x.dev\r\nContent-Type: multipart/report; boundary=R\r\n\r\n--R\r\nContent-Type: text/plain\r\n\r\nx\r\n--R\r\nContent-Type: message/delivery-status\r\n\r\nReporting-MTA: dns; x\r\n\r\nAction: {action}\r\n\r\n--R--\r\n").as_bytes(), vec![]).extra.automatic;
        assert_eq!((report("delayed"), report("failed")), (Automatic::Reply, Automatic::Bounce));
        let west = message(b"From: a@x.dev\r\nDate: Tue, 22 Dec 2026 09:00:00 -0330\r\n\r\nx", vec![]);
        assert_eq!(west.extra.utc_offset, Some(-210));
    }

    #[test]
    fn lists_attachments_with_safe_names() {
        let leaf = |a: &str, b: &str, params: Vec<Val>, id: Val, disposition: Val| {
            let mut v = vec![s(a), s(b), Val::List(params), id, Val::Nil, s("BASE64"), Val::Atom("12".into())];
            if a == "text" { v.push(Val::Atom("1".into())); }
            v.extend([Val::Nil, disposition]);
            Val::List(v)
        };
        let named = |k: &str, v: &str| Val::List(vec![s("attachment"), Val::List(vec![s(k), s(v)])]);
        let tree = Val::List(vec![
            Val::List(vec![leaf("text", "plain", vec![], Val::Nil, Val::Nil), leaf("image", "png", vec![], s("<c@x>"), Val::Nil), s("related")]),
            leaf("application", "pdf", vec![], Val::Nil, named("filename*", "UTF-8''a%20%C3%B1.pdf")),
            leaf("text", "csv", vec![s("name"), s("=?utf-8?Q?=C3=B1.csv?=")], Val::Nil, Val::Nil),
            leaf("application", "x", vec![], Val::Nil, named("filename", "../../etc/\u{202e}fdp.exe")),
            leaf("application", "bad type\r\n", vec![], Val::Nil, Val::List(vec![s("attachment")])),
            s("mixed"),
        ]);
        let (files, inline) = files(&tree);
        assert_eq!(files.iter().map(|a| (a.part.as_str(), a.filename.as_str(), a.mime.as_str())).collect::<Vec<_>>(),
            [("2", "a ñ.pdf", "application/pdf"), ("3", "ñ.csv", "text/csv"), ("4", "_.._etc_fdp.exe", "application/x"), ("5", "attachment", "application/octet-stream")]);
        assert_eq!((inline.len(), inline[0].1.part.as_str()), (1, "1.2"));
        assert_eq!(encoding_of(&tree, "1.2"), Some(("base64".into(), 12)));
        assert_eq!(encoding_of(&tree, "9"), None);
    }

    #[test]
    fn decodes_leniently() {
        assert_eq!(decode("base64", b"UERG\r\n REFUQQ==junk!".to_vec())[..7], *b"PDFDATA");
        assert_eq!(decode("base64", b"A".to_vec()), b"");
        assert_eq!(decode("quoted-printable", b"a=3Db=\r\nc=ZZ=".to_vec()), b"a=bc=ZZ=");
        assert_eq!(internal_date("17-Jul-1996 02:44:25 -0700"), Some(837_596_665_000));
        assert_eq!(internal_date("rubbish"), None);
    }

    /// On a thread as small as the ones the engine runs on, because a stack overflow cannot be caught.
    #[test]
    fn hostile_messages_stay_bounded() {
        let started = std::time::Instant::now();
        let big = crate::sync::MAX_SOURCE;
        let fill = |unit: &str| unit.repeat(big / unit.len());
        let picture = format!("Content-Type: multipart/related; boundary=B\r\n\r\n--B\r\nContent-Type: text/html\r\n\r\n{}\r\n--B\r\nContent-Type: image/png\r\nContent-ID: <c>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--B--", "<img src=cid:c>".repeat(20_000), "AAAA".repeat(200_000));
        let sources = [
            fill("Content-Type: message/rfc822\r\n\r\n"),
            fill("Content-Type: multipart/mixed; boundary=A\r\n\r\n--A\r\n"),
            format!("Content-Type: multipart/mixed; boundary=A\r\n\r\n{}", fill("--A\r\n\r\n")),
            format!("Content-Type: text/html\r\n\r\n{}", fill("<div>")),
            format!("Content-Type: text/html\r\n\r\n{}", fill("<!--")),
            format!("To: {}\r\n\r\n", fill("(")),
            format!("To: {}\r\n\r\n", fill("a@b.c, ")),
            format!("Subject: {}\r\n\r\n", fill("=?utf-8?Q?=")),
            fill("X: \r\n"),
            picture,
        ];
        std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
            for source in &sources {
                let m = message(source.as_bytes(), vec![]);
                assert!(m.html.len() <= MAX_HTML && m.text.len() <= MAX_TEXT + 1 && m.to.len() <= MAX_ADDRESSES);
            }
            // Any damage to a normal message, at any place.
            let raw = b"From: a <a@x>\r\nContent-Type: multipart/mixed; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/html; charset=utf-16\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>=C3=B1\r\n--B\r\nContent-Type: message/rfc822\r\n\r\nSubject: x\r\n\r\ny\r\n--B--\r\n";
            for i in 0..raw.len() {
                message(&raw[..i], vec![]);
                for b in [0, b'\n', b'"', b'=', 0xff] { let mut r = raw.to_vec(); r[i] = b; message(&r, vec![]); }
            }
        }).unwrap().join().unwrap();
        assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    }
}
