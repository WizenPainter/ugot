//! Writing without spaces between words. The search index splits at spaces, so a Chinese sentence would be one word
//! that is only found by its beginning. With every sign on its own, and what is typed taken as a phrase, any part is found.

/// Han, kana and Hangul.
pub fn stands_alone(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{2fdf}' | '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{30ff}' | '\u{3130}'..='\u{318f}' | '\u{31f0}'..='\u{31ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ff9f}' | '\u{20000}'..='\u{323af}')
}
pub fn needs(s: &str) -> bool { s.chars().any(stands_alone) }

pub fn apart(s: &str) -> std::borrow::Cow<'_, str> {
    if !needs(s) { return s.into() }
    let (mut out, mut before) = (String::with_capacity(s.len() * 4 / 3 + 8), None);
    for c in s.chars() {
        if before.is_some_and(|b: char| (stands_alone(b) || stands_alone(c)) && !b.is_whitespace() && !c.is_whitespace()) { out.push(' ') }
        out.push(c);
        before = Some(c);
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::apart;
    #[test]
    fn only_these_scripts_are_split() {
        assert_eq!(apart("Zürich café, привет"), "Zürich café, привет");
        assert_eq!(apart("请查收iPhone发票 2026"), "请 查 收 iPhone 发 票 2026");
        assert_eq!(apart("회의 일정"), "회 의 일 정");
        assert_eq!(apart(&apart("東京タワー")), apart("東京タワー"));
    }
}
