//! Turns a conversation into one HTML page.
//!
//! Mail is hostile, so there are four layers: each HTML body sits in its own
//! sandboxed frame without scripts, the page's policy blocks every request
//! (remote images only once the user asks), the web view has scripts off, and
//! `web.rs` refuses all navigation.

use crate::format;
use crate::who::{self, Known};
use ugot_core::{Account, Address, Message};
use std::collections::HashSet;
use std::fmt::Write;

pub struct Colors { pub text: String, pub muted: String, pub border: String, pub accent: String, pub chip: String }

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + s.len() / 8);
    for c in s.chars() {
        match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '"' => o.push_str("&quot;"), '\'' => o.push_str("&#39;"), c => o.push(c) }
    }
    o
}

/// Would showing this message fetch something from the internet?
pub fn has_remote_images(html: &str) -> bool {
    let h = html.to_ascii_lowercase();
    ["src=\"http", "src='http", "src=http", "srcset=", "background=\"http", "url(http", "url('http", "url(\"http", "url(&quot;http"].iter().any(|p| h.contains(p))
}

/// Defuse tags that act on the page before any policy applies to them. Scripts
/// are left alone: they never run here, and renaming one would show its text.
pub(crate) fn defuse(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let (mut out, mut at) = (String::with_capacity(html.len()), 0);
    for (i, _) in lower.match_indices('<') {
        let rest = &lower[i + 1..];
        if ["link", "meta", "base", "iframe", "object", "embed", "frame"].iter().any(|t| rest.starts_with(t)) {
            out.push_str(&html[at..=i]);
            out.push_str("x-");
            at = i + 1;
        }
    }
    out.push_str(&html[at..]);
    out
}

/// Plain text with web addresses made clickable.
fn linkify(text: &str) -> String {
    let mut o = String::new();
    for (i, word) in text.split_inclusive(char::is_whitespace).enumerate() {
        let _ = i;
        let start = ["https://", "http://"].iter().filter_map(|p| word.find(p)).min();
        let Some(s) = start else { o.push_str(&escape(word)); continue };
        let url = word[s..].trim_end().trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\'', '!', '?']);
        let _ = write!(o, "{}<a href=\"{1}\">{1}</a>{2}", escape(&word[..s]), escape(url), escape(&word[s + url.len()..]));
    }
    o
}

/// What the header of a message needs to know besides the message.
pub struct Around<'a> { pub accounts: &'a [Account], pub known: &'a Known, /// Sent mail whose blind copies nobody can tell any more.
    pub unsure: &'a HashSet<i64> }

/// Someone in message `id`: `field` is the first letter of the line they are in, `n` their place there.
/// The link names a place and not an address, and `web.rs` only lets links outside the mail count.
fn person(o: &mut String, class: &str, id: i64, field: char, n: usize, title: &str, inside: &str) {
    let _ = write!(o, r#"<a class="{class}" href="ugot-person:{id}/{field}/{n}" title="{}">{inside}</a>"#, escape(title));
}
fn line(o: &mut String, label: &str, id: i64, field: char, all: &[Address], known: &Known) {
    if all.is_empty() { return }
    let _ = write!(o, "<dt>{label}</dt><dd>");
    for (n, a) in all.iter().enumerate() {
        let (name, email) = (who::name(a, known), who::clean(&a.email));
        let shown = if name == email { format!("<bdi>{}</bdi>", escape(&email)) } else { format!("<bdi>{}</bdi> <span>&lt;{}&gt;</span>", escape(&name), escape(&email)) };
        person(o, "p", id, field, n, &email, &shown);
    }
    o.push_str("</dd>");
}

fn header(o: &mut String, m: &Message, x: &Around) {
    let (name, email) = (who::name(&m.from, x.known), who::clean(&m.from.email));
    let vip = x.known.get(&m.from.email.to_lowercase()).is_some_and(|k| k.1);
    let _ = write!(o, r#"<a class="av" style="background:hsl({:.0} 45% 42%)" href="ugot-person:{}/f/0" title="{}">{}</a>"#, who::hue(&m.from.email) * 360., m.id, escape(&email), escape(&who::initials(&name, &email)));
    o.push_str(r#"<div class="who"><div class="one">"#);
    person(o, "from", m.id, 'f', 0, &email, &format!("<bdi>{}</bdi>{}", escape(&name), if vip { " <i>★</i>" } else { "" }));
    if name != email { let _ = write!(o, r#"<span class="mail"><bdi>{}</bdi></span>"#, escape(&email)); }
    let _ = write!(o, r#"<time title="{}">{}</time></div><div class="snip">{}</div></div></summary>"#, escape(&format::full_date(m.date)), escape(&format::long_date(m.date)), escape(&m.snippet));
    let _ = write!(o, r#"<details class="more"><summary><span class="to">{}</span><b></b></summary><dl>"#, escape(&who::summary(m, x.accounts, x.known)));
    line(o, t!("From"), m.id, 'f', std::slice::from_ref(&m.from), x.known);
    line(o, t!("Reply to"), m.id, 'r', &m.reply_to, x.known);
    line(o, t!("To"), m.id, 't', &m.to, x.known);
    line(o, t!("Cc"), m.id, 'c', &m.cc, x.known);
    line(o, t!("Bcc"), m.id, 'b', m.bcc.as_deref().unwrap_or_default(), x.known);
    if x.unsure.contains(&m.id) { o.push_str(&format!("<dt>{}</dt><dd class=\"m\">{}</dd>", t!("Bcc"), escape(t!("Not known. The copy on the server does not say whether there was one.")))) }
    let _ = write!(o, "<dt>{}</dt><dd>{}</dd>", t!("Date"), escape(&format::full_date(m.date)));
    if let Some(a) = x.accounts.iter().find(|a| a.id == m.account_id) {
        let title = if a.title() == a.email { escape(&a.email) } else { format!("{} <span>&lt;{}&gt;</span>", escape(a.title()), escape(&a.email)) };
        let _ = write!(o, "<dt>{}</dt><dd>{title}</dd>", if who::is_mine(m, x.accounts) { t!("Sent with") } else { t!("Arrived in") });
    }
    o.push_str("</dl></details>");
    for w in who::odd(m, x.accounts) { let _ = write!(o, r#"<p class="odd">{}</p>"#, escape(&w)); }
}

/// `frame-src` is what lets a click on a link in the mail reach `web.rs`, which reports it and refuses to
/// load anything. The app's own `ugot-` links are not in it, so inside mail they lead nowhere.
pub fn conversation(messages: &[Message], images: bool, c: &Colors, x: &Around) -> String {
    let img = if images { "data: https: http:" } else { "data:" };
    let mut o = String::with_capacity(messages.iter().map(|m| m.html.len() + m.text.len()).sum::<usize>() + 4096);
    let _ = write!(o, r#"<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src {img}; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'; frame-src http: https: mailto:">
<meta name="referrer" content="no-referrer"><style>
*{{box-sizing:border-box}} html{{-webkit-text-size-adjust:100%}}
body{{margin:0;padding:4px 24px 32px;font:14px/1.55 -apple-system,sans-serif;color:{text};background:transparent;overflow-wrap:break-word}}
.msg{{border-top:1px solid {border}}} .msg:first-child{{border-top:0}}
summary{{cursor:default;list-style:none}} summary::-webkit-details-marker{{display:none}}
.msg>summary{{display:flex;gap:10px;align-items:center;padding:12px 0 0}} .msg:not([open])>summary{{padding-bottom:12px}} .msg[open]>summary{{align-items:flex-start}}
.av{{flex:none;width:32px;height:32px;border-radius:50%;color:#fff!important;font:600 12px/32px -apple-system,sans-serif;text-align:center;text-decoration:none}}
.who{{flex:1;min-width:0;line-height:1.35}} .one{{display:flex;gap:8px;align-items:baseline}}
.from{{flex:0 1 auto;min-width:0;font-weight:600;color:{text}!important;text-decoration:none;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}} .from:hover,.p:hover{{text-decoration:underline}} .from i{{font-style:normal;color:{accent}}}
.mail{{flex:0 100 auto;min-width:0;color:{muted};font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.snip{{color:{muted};white-space:nowrap;overflow:hidden;text-overflow:ellipsis}} .msg[open]>summary .snip{{display:none}}
time{{margin-left:auto;flex:none;color:{muted};font-size:12px;white-space:nowrap}}
.more{{margin:-13px 0 12px 42px;color:{muted};font-size:12px}} .more>summary{{display:flex;gap:8px}} .more>summary:hover b{{text-decoration:underline}}
.more>summary b{{flex:none;font-weight:500;color:{accent}}} .more>summary b::before{{content:"{details}"}} .more[open]>summary b::before{{content:"{hide}"}} .more[open] .to{{display:none}}
.to{{min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
dl{{display:grid;grid-template-columns:auto 1fr;gap:3px 12px;margin:6px 0 0;padding:9px 12px;border-radius:8px;background:{chip}}} dt{{text-align:right}} dd{{margin:0;min-width:0;color:{text};user-select:text}} dd.m,dd span{{color:{muted}}}
.p{{display:block;color:{text}!important;text-decoration:none}}
.odd{{margin:-4px 0 12px 42px;padding:6px 11px;border-radius:7px;border:1px solid {border};color:{text};font-size:12.5px}} .odd::before{{content:"⚠︎ "}}
.text{{white-space:pre-wrap;padding-bottom:18px;max-width:74ch}} a{{color:{accent}}}
iframe{{display:block;width:100%;height:120px;border:0;border-radius:8px;background:#fff;color-scheme:light;margin-bottom:18px}}
.files{{display:flex;flex-wrap:wrap;gap:8px;padding-bottom:18px}}
.files a{{padding:6px 11px;border-radius:7px;background:{chip};color:{text};text-decoration:none}} .files span{{color:{muted}}}
@media(max-width:520px){{.one{{flex-wrap:wrap;gap:0 8px}} .from{{flex:1 1 0}} .mail{{order:1;flex:0 0 100%}} .more{{margin-top:1px}}}}
</style></head><body>"#, text = c.text, muted = c.muted, border = c.border, accent = c.accent, chip = c.chip, details = t!("Details"), hide = t!("Hide details"));
    let last = messages.len().saturating_sub(1);
    for (i, m) in messages.iter().enumerate() {
        // Read mail is folded away; the newest message is always open.
        let open = if i == last || !m.seen { " open" } else { "" };
        let _ = write!(o, r#"<details class="msg"{open} data-id="{}"><summary>"#, m.id);
        header(&mut o, m, x);
        if m.html.trim().is_empty() {
            let _ = write!(o, r#"<div class="text">{}</div>"#, linkify(m.text.trim()));
        } else {
            let body = format!("<style>html,body{{margin:0;padding:0;height:auto!important}}body{{padding:14px;font:14px/1.5 -apple-system,sans-serif;color:#1a1a1a;overflow-wrap:break-word}}img{{max-width:100%;height:auto}}</style>{}", defuse(&m.html));
            let _ = write!(o, r#"<iframe sandbox="allow-same-origin" data-mail="{}"></iframe>"#, escape(&body));
        }
        if !m.attachments.is_empty() {
            o.push_str(r#"<div class="files">"#);
            for (n, a) in m.attachments.iter().enumerate() {
                let _ = write!(o, r#"<a href="ugot-file:{}/{n}">{} <span>{}</span></a>"#, m.id, escape(&a.filename), format::size(a.size));
            }
            o.push_str("</div>");
        }
        o.push_str("</details>");
    }
    o.push_str("</body></html>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn breaks_out_of_nothing() {
        assert_eq!(escape(r#""><script>'&"#), "&quot;&gt;&lt;script&gt;&#39;&amp;");
        let d = defuse("<p>é<META http-equiv=refresh><LiNk rel=dns-prefetch><b>ok</b><script>x</script>");
        assert_eq!(d, "<p>é<x-META http-equiv=refresh><x-LiNk rel=dns-prefetch><b>ok</b><script>x</script>");
    }
    /// Writes a page for `tests/webview.swift`, which loads it in WebKit and
    /// watches what it tries to fetch.
    #[test]
    fn hostile_page() {
        let Some(out) = std::env::var_os("UGOT_HOSTILE_PAGE") else { return };
        let u = "http://127.0.0.1:8931";
        let html = format!(r#"<html><head><meta http-equiv="refresh" content="0;url={u}/refresh"><link rel="stylesheet" href="{u}/link"><link rel="preload" as="image" href="{u}/preload"><base href="{u}/base/"><style>@import url({u}/import);@font-face{{font-family:x;src:url({u}/font)}}body{{font-family:x;background:url({u}/css)}}</style></head>
<body onload="document.title='RAN'"><p id="ok">visible</p><img src="{u}/img" onerror="document.title='RAN'"><img srcset="{u}/srcset 1x"><picture><source srcset="{u}/source"><img></picture><video poster="{u}/poster" src="{u}/video" autoplay></video><audio src="{u}/audio" autoplay></audio>
<svg><image href="{u}/svg"/><use href="{u}/use#a"/></svg><input type="image" src="{u}/input"><iframe src="{u}/iframe"></iframe><object data="{u}/object"></object><embed src="{u}/embed"><script>document.title='RAN'</script><script src="{u}/script"></script>
<a id="link" target="_blank" href="https://real.example/">https://bank.example</a><a ping="{u}/ping" id="file" href="ugot-file:1/0">x</a><a id="person" href="ugot-person:1/f/0">x</a><a id="top" target="_top" href="ugot-person:1/f/0/menu">x</a><div style="height:900px">tall</div></body></html>"#);
        let bad = |n: &str| Address::new(format!("\"><script>document.title='RAN'</script><a id=\"escaped\" href=\"ugot-person:9/f/0\">{n}\u{202e}"), format!("{n}\"onclick=\"document.title='RAN'@b.co"));
        let m = Message { id: 1, thread_id: 1, account_id: 1, role: ugot_core::Role::Inbox, seen: false, starred: false, message_id: "<a@b>".into(), references: vec![], subject: "s".into(),
            from: bad("from"), reply_to: vec![bad("reply")], to: vec![bad("to")], cc: vec![bad("cc")], bcc: Some(vec![bad("bcc")]), date: 0, snippet: "</div></summary><a id=\"escaped\">".into(), text: "".into(), html, attachments: vec![], unsubscribe: None };
        let plain = Message { id: 2, html: "".into(), text: "ugot-person:1/f/0 <a id=\"escaped\" href=\"ugot-person:1/f/0\">x</a> https://x.io/\"id=\"escaped ugot-file:1/0".into(), ..m.clone() };
        let c = Colors { text: "#000".into(), muted: "#777".into(), border: "#ccc".into(), accent: "#c50".into(), chip: "#eee".into() };
        let images = std::env::var_os("UGOT_IMAGES").is_some();
        std::fs::write(out, conversation(&[plain, m], images, &c, &Around { accounts: &[], known: &Known::new(), unsure: &HashSet::new() })).unwrap();
    }
    /// Writes the first demo conversation as a page, to look at.
    #[test]
    fn sample_page() {
        let Some(out) = std::env::var_os("UGOT_SAMPLE_PAGE") else { return };
        let s = crate::demo::store().unwrap();
        let find = |q: &str| s.thread(s.search(q, None, 1).unwrap()[0].id).unwrap().unwrap().messages;
        let mut all = find("subject:\"floor plan\"");
        all.extend(find("subject:parcel"));
        for m in all.iter_mut().skip(1) { m.seen = false }
        let c = Colors { text: "#222".into(), muted: "#777".into(), border: "#ddd".into(), accent: "#c50".into(), chip: "#f2f2f2".into() };
        let known = Known::from([("marta@studio.example".into(), ("Marta (architect)".into(), true))]);
        std::fs::write(out, conversation(&all, false, &c, &Around { accounts: &s.accounts().unwrap(), known: &known, unsure: &HashSet::new() })).unwrap();
    }
    #[test]
    fn links() {
        assert_eq!(linkify("see https://a.io/x?a=1&b=2. ok"), "see <a href=\"https://a.io/x?a=1&amp;b=2\">https://a.io/x?a=1&amp;b=2</a>. ok");
        assert_eq!(linkify("a\n  b <c>"), "a\n  b &lt;c&gt;");
        assert_eq!(linkify("javascript:alert(1)"), "javascript:alert(1)");
    }
    #[test]
    fn remote() {
        assert!(has_remote_images("<IMG SRC=\"https://t.co/p.gif\">"));
        assert!(has_remote_images("<td style=\"background:url(http://x)\">"));
        assert!(!has_remote_images("<img src=\"data:image/png;base64,AA\"><a href=\"https://x.io\">x</a>"));
    }
}
