//! People as the app shows them: initials, colours, whom a message went to, and
//! what is odd about a sender. No UI and no network: nobody learns what is read.

use ugot_core::{Account, Address, Message, Role};
use std::collections::{HashMap, HashSet};

/// The user's own name for someone and whether they are a VIP, by address in lower case.
pub type Known = HashMap<String, (String, bool)>;

/// Always the same for an address, from 0 to 1.
pub fn hue(email: &str) -> f32 {
    let h = email.to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    ((h ^ (h >> 29)) % 360) as f32 / 360.
}
pub fn initials(name: &str, email: &str) -> String {
    let words: Vec<char> = name.split(|c: char| c.is_whitespace() || c == '-').filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).collect();
    let two: Vec<char> = match words[..] { [] => email.chars().find(|c| c.is_alphanumeric()).into_iter().collect(), [a] => vec![a], [a, .., b] => vec![a, b] };
    if two.is_empty() { "?".into() } else { two.into_iter().flat_map(char::to_uppercase).collect() }
}

/// Without signs that turn text around or cannot be seen, which only serve to deceive in a name or an address.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')).collect()
}
/// What to call them: the user's own name, theirs, or the address.
pub fn name(a: &Address, known: &Known) -> String {
    let own = known.get(&a.email.to_lowercase()).map_or("", |k| k.0.as_str());
    let theirs = clean(&a.name);
    if !own.is_empty() { own.into() } else if theirs.trim().is_empty() { clean(&a.email) } else { theirs.trim().into() }
}
/// For the clipboard and for mail programs: `Ana Ruiz <ana@x.dev>`.
pub fn full(name: &str, email: &str) -> String {
    let n = clean(name).replace(['"', '\\'], "");
    let n = n.trim();
    if n.is_empty() || n.eq_ignore_ascii_case(email) { email.into() } else if n.contains([',', ';', '<', '>', '@', ':', '(', ')', '.']) { format!("\"{n}\" <{email}>") } else { format!("{n} <{email}>") }
}
pub fn is_me(email: &str, accounts: &[Account]) -> bool { accounts.iter().any(|a| a.email.eq_ignore_ascii_case(email)) }
pub fn is_mine(m: &Message, accounts: &[Account]) -> bool { m.role == Role::Sent || is_me(&m.from.email, accounts) }

/// "to me, Ana +3"
pub fn summary(m: &Message, accounts: &[Account], known: &Known) -> String {
    let mine = is_mine(m, accounts);
    let all: Vec<&Address> = m.to.iter().chain(&m.cc).chain(m.bcc.iter().flatten()).collect();
    if all.is_empty() { return "to nobody named".into() }
    // To the user first: that is what they want to know.
    let me = !mine && all.iter().any(|a| is_me(&a.email, accounts));
    let others: Vec<String> = all.iter().filter(|a| !me || !is_me(&a.email, accounts)).map(|a| { let n = name(a, known); if a.name.is_empty() || n.contains('@') { n } else { n.split(' ').next().unwrap_or(&n).trim_end_matches(',').to_string() } }).collect();
    let mut shown: Vec<String> = me.then(|| "me".into()).into_iter().chain(others).collect();
    let more = shown.len().saturating_sub(2);
    shown.truncate(2);
    format!("to {}{}", shown.join(", "), if more > 0 { format!(" +{more}") } else { String::new() })
}

/// An address someone put in their name.
fn address_in(name: &str) -> Option<String> {
    let name = clean(name).replace(['\u{ff20}', '\u{fe6b}'], "@").to_lowercase();
    name.split(|c: char| c.is_whitespace() || "<>()[]\"',;:|".contains(c)).map(|w| w.trim_matches('.')).find(|w| ugot_core::actions::valid_email(w)).map(Into::into)
}
/// The part of a domain that somebody registered. A short list of what stands in front of a country is enough for a hint.
fn site(domain: &str) -> String {
    let d = domain.to_lowercase();
    let l: Vec<&str> = d.trim_end_matches('.').split('.').collect();
    let n = if l.len() > 2 && l[l.len() - 1].len() == 2 && ["co", "com", "org", "net", "gob", "gov", "edu", "ac", "or", "ne"].contains(&l[l.len() - 2]) { 3 } else { 2 };
    l[l.len().saturating_sub(n)..].join(".")
}
fn domain(email: &str) -> &str { email.rsplit('@').next().unwrap_or("") }

/// What the user should know before trusting or answering this message.
pub fn odd(m: &Message, accounts: &[Account]) -> Vec<String> {
    let mut out = vec![];
    if is_mine(m, accounts) { return out }
    if let Some(a) = address_in(&m.from.name).filter(|a| !a.eq_ignore_ascii_case(&m.from.email)) { out.push(format!("The name shows {a}, but this came from {}.", clean(&m.from.email))) }
    if let Some(r) = m.reply_to.iter().find(|r| site(domain(&r.email)) != site(domain(&m.from.email))) { out.push(format!("Answers go to {}, which is at another domain than the sender.", clean(&r.email))) }
    out
}

/// Everyone in these messages once, without the user, unless there is nobody else.
pub fn everyone(messages: &[Message], accounts: &[Account]) -> Vec<Address> {
    let mut seen = HashSet::new();
    let all: Vec<&Address> = messages.iter().flat_map(|m| std::iter::once(&m.from).chain(&m.to).chain(&m.cc).chain(m.bcc.iter().flatten())).filter(|a| seen.insert(a.email.to_lowercase())).collect();
    let others: Vec<Address> = all.iter().filter(|a| !is_me(&a.email, accounts)).map(|a| (*a).clone()).collect();
    if others.is_empty() { all.into_iter().cloned().collect() } else { others }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(name: &str, email: &str, reply_to: &[&str]) -> Message {
        let a = |e: &str| Address::new("", e);
        Message { id: 1, thread_id: 1, account_id: 1, role: Role::Inbox, seen: true, starred: false, message_id: "".into(), references: vec![], subject: "".into(), from: Address::new(name, email), reply_to: reply_to.iter().map(|e| a(e)).collect(),
            to: vec![Address::new("Bo Lee", "bo@x.dev")], cc: vec![a("cy@x.dev")], bcc: None, date: 0, snippet: "".into(), text: "".into(), html: "".into(), attachments: vec![], unsubscribe: None }
    }
    #[test]
    fn says_what_is_odd_and_nothing_else() {
        let n = |name: &str, email: &str, r: &[&str]| odd(&message(name, email, r), &[]).len();
        assert_eq!(n("Ana", "ana@x.dev", &[]), 0);
        assert_eq!(n("ANA@x.dev", "ana@x.dev", &["team@mail.x.dev"]), 0);
        assert_eq!(n("Bank (help@bank.example)", "x1@evil.example", &[]), 1);
        assert_eq!(n("help\u{ff20}bank.exa\u{200b}mple", "x1@evil.example", &["y@other.example"]), 2);
        assert_eq!((n("Shop", "a@shop.co.uk", &["b@other.co.uk"]), n("Shop", "a@news.shop.com.mx", &["b@shop.com.mx"])), (1, 0));
    }
    #[test]
    fn names_and_letters() {
        assert_eq!([initials("Ana María Ruiz", ""), initials("", "bo@x"), initials("élan", ""), initials("😀", "?"), initials("Jean-Luc", "")], ["AR", "B", "É", "?", "JL"]);
        assert_eq!([full("Ruiz, Ana", "a@x.dev"), full("Ana", "a@x.dev"), full("a@x.dev", "a@x.dev"), full("a\u{202e}b\"", "a@x.dev")], ["\"Ruiz, Ana\" <a@x.dev>", "Ana <a@x.dev>", "a@x.dev", "ab <a@x.dev>"]);
        let known = Known::from([("bo@x.dev".into(), ("Boss".into(), false))]);
        let m = message("Ana", "ana@x.dev", &[]);
        assert_eq!((summary(&m, &[], &known), summary(&m, &[], &Known::new())), ("to Boss, cy@x.dev".into(), "to Bo, cy@x.dev".into()));
        assert_eq!(everyone(&[m.clone(), m], &[]).len(), 3);
        assert!(hue("Ana@x.dev") == hue("ana@x.dev") && hue("ana@x.dev") != hue("bo@x.dev"));
    }
}
