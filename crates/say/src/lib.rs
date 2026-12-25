//! `t!` and `n!`: text for people, in their language. They are written like `format!`, with the English text in place,
//! and that text is also the key to the translations in crates/core/lang.
//!
//! `t!("Archive")` is a `&'static str`, and `t!("{name} is gone")` or `t!("Until {}", when)` a `String`.
//! `n!(count, "{n} message", "{n} messages")` picks the form for a number, which is `{n}` in it.
//! The same English for two meanings gets a note that nobody sees: `t!("Archive||the folder")`.

use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

fn parts(input: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut all = vec![vec![]];
    for t in input {
        match &t { TokenTree::Punct(p) if p.as_char() == ',' => all.push(vec![]), _ => all.last_mut().unwrap().push(t) }
    }
    if all.last().is_some_and(Vec::is_empty) { all.pop(); }
    all
}
fn text(part: Option<&Vec<TokenTree>>) -> Result<(Literal, String), String> {
    let mut t = match part.map(Vec::as_slice) { Some([one]) => one.clone(), _ => return Err("the text has to be written out here".into()) };
    // From a macro_rules macro, literals arrive wrapped.
    while let TokenTree::Group(g) = &t { t = g.stream().into_iter().next().ok_or("no text")?; }
    match t { TokenTree::Literal(l) if l.to_string().starts_with('"') => { let s = l.to_string(); Ok((l, s[1..s.len() - 1].to_string())) } _ => Err("the text has to be written out here".into()) }
}
/// The names within braces, with how they are to be written.
fn holes(s: &str) -> Vec<(String, String)> {
    let (mut out, mut rest) = (vec![], s);
    while let Some(i) = rest.find(['{', '}']) {
        if rest[i..].starts_with("{{") || rest[i..].starts_with("}}") { rest = &rest[i + 2..]; continue }
        let Some(j) = rest[i..].find('}') else { break };
        let inner = &rest[i + 1..i + j];
        let (name, how) = inner.split_once(':').unwrap_or((inner, ""));
        out.push((name.to_string(), how.to_string()));
        rest = &rest[i + j + 1..];
    }
    out
}

/// `[("name", format!("{}", value)), …]`
fn values(l: &Literal, s: &str, given: &[Vec<TokenTree>]) -> Result<Vec<TokenStream>, String> {
    let named = |g: &Vec<TokenTree>| match &g[..] {
        [TokenTree::Ident(i), TokenTree::Punct(p), third, ..] if p.as_char() == '=' && p.spacing() == Spacing::Alone && !matches!(third, TokenTree::Punct(q) if q.as_char() == '=') => Some(i.to_string()),
        _ => None,
    };
    let (mut next, mut used, mut out, mut done) = (0, vec![false; given.len()], vec![], vec![]);
    for (name, how) in holes(s) {
        let key = if name.is_empty() { next += 1; (next - 1).to_string() } else { name.clone() };
        if done.contains(&key) { continue }
        let at = if name.is_empty() { Some(next - 1) } else if let Ok(n) = name.parse::<usize>() { Some(n) } else { given.iter().position(|g| named(g).as_ref() == Some(&name)) };
        let value: TokenStream = match at {
            Some(n) => { let g = given.get(n).ok_or(format!("nothing is given for {{{name}}}"))?; used[n] = true; g.iter().skip(if named(g).is_some() { 2 } else { 0 }).cloned().collect() }
            None => TokenTree::Ident(Ident::new(&name, l.span())).into(),
        };
        let written = if how.is_empty() { "{}".to_string() } else { format!("{{:{how}}}") };
        let args: TokenStream = [TokenTree::Literal(Literal::string(&written)), TokenTree::Punct(Punct::new(',', Spacing::Alone)), TokenTree::Group(Group::new(Delimiter::None, value))].into_iter().collect();
        let mut pair: TokenStream = [TokenTree::Literal(Literal::string(&key)), TokenTree::Punct(Punct::new(',', Spacing::Alone))].into_iter().collect();
        pair.extend("::std::format!".parse::<TokenStream>().unwrap());
        pair.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, args))]);
        out.push([TokenTree::Group(Group::new(Delimiter::Parenthesis, pair)), TokenTree::Punct(Punct::new(',', Spacing::Alone))].into_iter().collect());
        done.push(key);
    }
    if used.contains(&false) { return Err("something is given that the text does not show".into()) }
    Ok(out)
}
fn call(path: &str, args: TokenStream) -> TokenStream {
    let mut out: TokenStream = path.parse().unwrap();
    out.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, args))]);
    out
}
fn list(all: Vec<TokenStream>) -> TokenStream {
    [TokenTree::Punct(Punct::new('&', Spacing::Alone)), TokenTree::Group(Group::new(Delimiter::Bracket, all.into_iter().collect()))].into_iter().collect()
}
fn comma() -> TokenTree { TokenTree::Punct(Punct::new(',', Spacing::Alone)) }
fn or_say(r: Result<TokenStream, String>) -> TokenStream { r.unwrap_or_else(|e| format!("::std::compile_error!({e:?})").parse().unwrap()) }

#[proc_macro]
pub fn t(input: TokenStream) -> TokenStream {
    or_say((|| {
        let all = parts(input);
        let (l, s) = text(all.first())?;
        let of = values(&l, &s, &all[1..])?;
        let mut args: TokenStream = TokenTree::Literal(l).into();
        if of.is_empty() && !s.contains('{') { return Ok(call("::ugot_core::lang::tr", args)) }
        args.extend([comma()]);
        args.extend(list(of));
        Ok(call("::ugot_core::lang::fill", args))
    })())
}

#[proc_macro]
pub fn n(input: TokenStream) -> TokenStream {
    or_say((|| {
        let all = parts(input);
        let count: TokenStream = all.first().ok_or("which number?")?.iter().cloned().collect();
        let ((one, _), (many, s)) = (text(all.get(1))?, text(all.get(2))?);
        // `{n}` is the number itself.
        let mut given = all[3..].to_vec();
        if holes(&s).iter().any(|h| h.0 == "n") {
            let mut n = vec![TokenTree::Ident(Ident::new("n", Span::call_site())), TokenTree::Punct(Punct::new('=', Spacing::Alone))];
            n.extend(count.clone());
            given.push(n);
        }
        let of = values(&many, &s, &given)?;
        let mut args: TokenStream = [TokenTree::Group(Group::new(Delimiter::None, count))].into_iter().collect();
        args.extend(" as i64".parse::<TokenStream>().unwrap());
        args.extend([comma(), TokenTree::Literal(one), comma(), TokenTree::Literal(many), comma()]);
        args.extend(list(of));
        Ok(call("::ugot_core::lang::count", args))
    })())
}
