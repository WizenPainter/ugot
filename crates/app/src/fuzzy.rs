//! Matching what was typed with names, forgiving about typing mistakes.

/// Lower case without accents, so "buro" finds "Büro".
pub fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).map(|c| match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a', 'ç' | 'ć' | 'č' => 'c', 'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e', 'ì'..='ï' | 'ī' => 'i', 'ł' => 'l', 'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o', 'ś' | 'š' | 'ş' => 's', 'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u', 'ý' | 'ÿ' => 'y', 'ź' | 'ż' | 'ž' => 'z', c => c,
    }).collect()
}
fn words(s: &str) -> Vec<String> { fold(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(Into::into).collect() }

/// How many letters are wrong, missing, extra or swapped.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows = vec![(0..=b.len()).collect::<Vec<_>>()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let mut d = (rows[i - 1][j] + 1).min(row[j - 1] + 1).min(rows[i - 1][j - 1] + (a[i - 1] != b[j - 1]) as usize);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] { d = d.min(rows[i - 2][j - 2] + 1) }
            row.push(d);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

fn word(typed: &str, there: &str) -> Option<i32> {
    if typed == there { return Some(100) }
    if there.starts_with(typed) { return Some(85) }
    let (t, w): (Vec<char>, Vec<char>) = (typed.chars().collect(), there.chars().collect());
    if t.len() >= 3 && there.contains(typed) { return Some(45) }
    // Short words are too easily mistaken for each other.
    let allowed = match t.len() { 0..=3 => return None, 4..=7 => 1, _ => 2 };
    // Also when the word is not finished yet.
    let d = [t.len() - 1, t.len(), t.len() + 1, w.len()].iter().map(|n| distance(&t, &w[..w.len().min(*n)])).min()?;
    (d <= allowed).then(|| 45 - 10 * d as i32)
}

/// Higher is better; `None` when some word matches nothing. `aliases` count a little less than the label.
pub fn score(typed: &str, label: &str, aliases: &str) -> Option<i32> {
    let (q, l, a) = (words(typed), words(label), words(aliases));
    if q.is_empty() { return Some(0) }
    // "ra" for "Reply all".
    let initials: String = l.iter().filter_map(|w| w.chars().next()).collect();
    let short = (q.len() == 1 && q[0].len() > 1 && initials.starts_with(q[0].as_str())).then(|| if initials == q[0] { 95 } else { 70 });
    let mut total = 0;
    for t in &q {
        let own = l.iter().enumerate().filter_map(|(i, w)| Some(word(t, w)? + if i == 0 { 8 } else { 0 })).max();
        let other = a.iter().filter_map(|w| Some(word(t, w)? - 12)).max();
        total += own.max(other).max(short)?;
    }
    let mut n = total / q.len() as i32;
    if fold(label).starts_with(&fold(typed.trim())) { n += 20 }
    // The small words of "Go to the calendar" do not make it a worse answer to "calendar" than "Add calendar".
    Some(n - (l.iter().filter(|w| !matches!(w.as_str(), "go" | "to" | "the")).count() as i32).min(8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::COMMANDS;
    fn best(typed: &str) -> &'static str {
        COMMANDS.iter().enumerate().filter_map(|(i, c)| Some((score(typed, c.label, c.words)?, -(i as i32), c.label))).max().map_or("", |x| x.2)
    }
    #[test]
    fn finds_what_was_meant() {
        for (typed, label) in [("calendar", "Go to the calendar"), ("reply", "Reply"), ("reply all", "Reply all"), ("ra", "Reply all"), ("compose", "New message"), ("write", "New message"), ("bin", "Delete"), ("delete", "Delete"), ("remove", "Delete"),
            ("arch", "Archive"), ("archvie", "Archive"), ("delte", "Delete"), ("snoze", "Snooze"), ("forwrad", "Forward"), ("SNOOZE", "Snooze"), ("setings", "Settings"), ("go starred", "Go to Starred"), ("unsub", "Unsubscribe")] {
            assert_eq!(best(typed), label, "{typed}");
        }
        for nothing in ["marta", "invoice", "xq", "zzzzzz"] { assert_eq!(best(nothing), "", "{nothing}") }
    }
    #[test]
    fn accents_and_distance() {
        assert!(score("buro", "Büro Zürich", "").is_some() && score("zurich buro", "Büro Zürich", "").is_some());
        let d = |a: &str, b: &str| distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        assert_eq!((d("abc", "abc"), d("abc", "acb"), d("abc", "ab"), d("", "ab")), (0, 1, 1, 2));
        assert_eq!(score("", "x", ""), Some(0));
    }
}
