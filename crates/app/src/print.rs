//! A message or conversation on paper: full headers, dark on white, and the
//! same precautions as on screen (see `html.rs`).

use crate::{format, html::{defuse, escape}};
use ugot_core::{Address, Message};
use std::fmt::Write;

fn people(v: &[Address]) -> String { v.iter().map(|a| if a.name.is_empty() { escape(&a.email) } else { format!("{} &lt;{}&gt;", escape(&a.name), escape(&a.email)) }).collect::<Vec<_>>().join(", ") }

pub fn page(subject: &str, messages: &[Message], images: bool) -> String {
    let img = if images { "data: https: http:" } else { "data:" };
    let mut o = format!(r#"<!doctype html><html><head><meta charset="utf-8"><title>{0}</title>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src {img}; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'">
<meta name="referrer" content="no-referrer"><style>
body{{margin:0;font:12px/1.5 -apple-system,sans-serif;color:#000;background:#fff;overflow-wrap:break-word}}
h1{{font-size:18px;line-height:1.3;margin:0 0 14px}} table.head{{border-collapse:collapse;margin:0 0 12px;width:100%}}
table.head td{{padding:1px 0;vertical-align:top}} table.head td:first-child{{color:#666;width:64px}}
section{{border-top:1px solid #bbb;padding:12px 0 18px}} .text{{white-space:pre-wrap}} iframe{{display:block;width:100%;height:120px;border:0}} .files{{color:#444;margin-top:12px}}
</style></head><body><h1>{0}</h1>"#, if subject.is_empty() { t!("(no subject)").into() } else { escape(subject) });
    for m in messages {
        let _ = write!(o, r#"<section><table class="head"><tr><td>{}</td><td>{}</td></tr><tr><td>{}</td><td>{}</td></tr>"#, t!("From"), people(std::slice::from_ref(&m.from)), t!("To"), people(&m.to));
        if !m.cc.is_empty() { let _ = write!(o, "<tr><td>{}</td><td>{}</td></tr>", t!("Cc"), people(&m.cc)); }
        let _ = write!(o, "<tr><td>{}</td><td>{}</td></tr></table>", t!("Date"), escape(&format::long_date(m.date)));
        if m.html.trim().is_empty() { let _ = write!(o, r#"<div class="text">{}</div>"#, escape(m.text.trim())); }
        else {
            let body = format!("<style>html,body{{margin:0;padding:0;height:auto!important}}body{{font:12px/1.5 -apple-system,sans-serif;color:#000;overflow-wrap:break-word}}img{{max-width:100%;height:auto}}</style>{}", defuse(&m.html));
            let _ = write!(o, r#"<iframe sandbox="allow-same-origin" data-mail="{}"></iframe>"#, escape(&body));
        }
        if !m.attachments.is_empty() { let _ = write!(o, r#"<div class="files">{} {}</div>"#, t!("Attached:"), m.attachments.iter().map(|a| format!("{} ({})", escape(&a.filename), format::size(a.size))).collect::<Vec<_>>().join(", ")); }
        o.push_str("</section>");
    }
    o + "</body></html>"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headers_are_text_and_images_stay_out() {
        let s = crate::demo::store().unwrap();
        let id = s.threads(&ugot_core::ThreadQuery::new(ugot_core::View::Inbox)).unwrap().threads[0].id;
        let mut m = s.thread(id).unwrap().unwrap().messages.remove(0);
        (m.from, m.cc, m.html) = (Address::new("<b>Eve</b>", "eve@x.dev"), vec![Address::new("", "cc@x.dev")], "<meta http-equiv=refresh><p onclick=\"x\">hi</p>".into());
        let p = page("<script>1</script>", &[m], false);
        assert!(p.contains("&lt;b&gt;Eve&lt;/b&gt; &lt;eve@x.dev&gt;") && p.contains("cc@x.dev") && !p.contains("<script>") && p.contains("img-src data:;") && p.contains("x-meta"));
    }
}
