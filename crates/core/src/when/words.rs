//! The words that times are made of, in the other languages of the app, put into the English that `when` reads.

/// Written without accents. The longer ones come before their parts.
const FR: &[(&str, &str)] = &[("apres-demain", "overmorrow"), ("apres demain", "overmorrow"), ("demain", "tomorrow"), ("aujourd hui", "today"), ("ce soir", "tonight"), ("cet apres-midi", "today afternoon"), ("la semaine prochaine", "next week"), ("semaine prochaine", "next week"), ("ce week-end", "weekend"), ("week-end", "weekend"),
    ("du matin", "am"), ("du soir", "pm"), ("matin", "morning"), ("apres-midi", "afternoon"), ("soir", "evening"), ("midi", "noon"), ("lundi", "monday"), ("mardi", "tuesday"), ("mercredi", "wednesday"), ("jeudi", "thursday"), ("vendredi", "friday"), ("samedi", "saturday"), ("dimanche", "sunday"),
    ("janvier", "january"), ("fevrier", "february"), ("mars", "march"), ("avril", "april"), ("mai", "may"), ("juin", "june"), ("juillet", "july"), ("aout", "august"), ("septembre", "september"), ("octobre", "october"), ("novembre", "november"), ("decembre", "december"),
    ("dans", "in"), ("une", "an"), ("un", "an"), ("a", "at"), ("heures", "hours"), ("heure", "hour"), ("jours", "days"), ("jour", "day"), ("semaines", "weeks"), ("semaine", "week"), ("mois", "months"), ("prochain", "LAST"), ("le", "")];
const DE: &[(&str, &str)] = &[("ubermorgen", "overmorrow"), ("morgen fruh", "tomorrow morning"), ("morgen", "tomorrow"), ("heute abend", "tonight"), ("heute", "today"), ("nachste woche", "next week"), ("nachsten", "next"), ("nachster", "next"), ("am wochenende", "weekend"), ("wochenende", "weekend"),
    ("vormittag", "morning"), ("vormittags", "morning"), ("fruh", "morning"), ("nachmittag", "afternoon"), ("nachmittags", "afternoon"), ("abend", "evening"), ("abends", "evening"), ("mittag", "noon"), ("mittags", "noon"), ("montag", "monday"), ("dienstag", "tuesday"), ("mittwoch", "wednesday"), ("donnerstag", "thursday"), ("freitag", "friday"), ("samstag", "saturday"), ("sonnabend", "saturday"), ("sonntag", "sunday"),
   
    ("januar", "january"), ("februar", "february"), ("marz", "march"), ("mai", "may"), ("juni", "june"), ("juli", "july"), ("oktober", "october"), ("dezember", "december"),
    ("um", "at"), ("am", ""), ("einer", "an"), ("einem", "an"), ("eine", "an"), ("stunden", "hours"), ("stunde", "hour"), ("std", "hours"), ("minuten", "minutes"), ("tagen", "days"), ("tage", "days"), ("tag", "day"), ("wochen", "weeks"), ("woche", "week"), ("monaten", "months"), ("monate", "months"), ("monat", "month"), ("uhr", "O'CLOCK")];
const PT: &[(&str, &str)] = &[("depois de amanha", "overmorrow"), ("amanha", "tomorrow"), ("hoje a noite", "tonight"), ("hoje", "today"), ("esta noite", "tonight"), ("na proxima semana", "next week"), ("proxima semana", "next week"), ("semana que vem", "next week"), ("fim de semana", "weekend"), ("proxima", "next"), ("proximo", "next"),
    ("da manha", "am"), ("da tarde", "pm"), ("da noite", "pm"), ("de manha", "morning"), ("pela manha", "morning"), ("manha", "morning"), ("a tarde", "afternoon"), ("de tarde", "afternoon"), ("a noite", "evening"), ("de noite", "evening"), ("ao meio-dia", "noon"), ("meio-dia", "noon"),
    ("segunda-feira", "monday"), ("terca-feira", "tuesday"), ("quarta-feira", "wednesday"), ("quinta-feira", "thursday"), ("sexta-feira", "friday"), ("segunda", "monday"), ("terca", "tuesday"), ("quarta", "wednesday"), ("quinta", "thursday"), ("sexta", "friday"), ("sabado", "saturday"), ("domingo", "sunday"),
    ("janeiro", "january"), ("fevereiro", "february"), ("marco", "march"), ("abril", "april"), ("maio", "may"), ("junho", "june"), ("julho", "july"), ("agosto", "august"), ("setembro", "september"), ("outubro", "october"), ("novembro", "november"), ("dezembro", "december"),
    ("daqui a", "in"), ("dentro de", "in"), ("em", "in"), ("as", "at"), ("uma", "an"), ("um", "an"), ("horas", "hours"), ("hora", "hour"), ("minutos", "minutes"), ("dias", "days"), ("dia", "day"), ("semanas", "weeks"), ("semana", "week"), ("meses", "months"), ("mes", "month"), ("de", ""), ("na", ""), ("no", "")];
const IT: &[(&str, &str)] = &[("dopodomani", "overmorrow"), ("domani mattina", "tomorrow morning"), ("domattina", "tomorrow morning"), ("domani", "tomorrow"), ("oggi", "today"), ("stasera", "tonight"), ("la prossima settimana", "next week"), ("prossima settimana", "next week"), ("settimana prossima", "next week"), ("fine settimana", "weekend"), ("prossimo", "LAST"), ("prossima", "LAST"),
    ("di mattina", "am"), ("del mattino", "am"), ("di sera", "pm"), ("mattina", "morning"), ("mattino", "morning"), ("pomeriggio", "afternoon"), ("sera", "evening"), ("mezzogiorno", "noon"), ("lunedi", "monday"), ("martedi", "tuesday"), ("mercoledi", "wednesday"), ("giovedi", "thursday"), ("venerdi", "friday"), ("sabato", "saturday"), ("domenica", "sunday"),
    ("gennaio", "january"), ("febbraio", "february"), ("marzo", "march"), ("aprile", "april"), ("maggio", "may"), ("giugno", "june"), ("luglio", "july"), ("agosto", "august"), ("settembre", "september"), ("ottobre", "october"), ("novembre", "november"), ("dicembre", "december"),
    ("alle ore", "at"), ("alle", "at"), ("tra", "in"), ("fra", "in"), ("un ora", "an hour"), ("una", "an"), ("un", "an"), ("ore", "hours"), ("ora", "hour"), ("minuti", "minutes"), ("giorni", "days"), ("giorno", "day"), ("settimane", "weeks"), ("settimana", "week"), ("mesi", "months"), ("mese", "month"), ("di", ""), ("il", "")];

/// The short forms, which are also what the app shows: days from Monday, then months.
const SHORT: &[(&str, &str, &str)] = &[("es", "lun mar mie jue vie sab dom", "ene feb mar abr may jun jul ago sep oct nov dic"), ("fr", "lun mar mer jeu ven sam dim", "janv fevr mars avr mai juin juil aout sept oct nov dec"),
    ("de", "mo di mi do fr sa so", "jan feb mrz apr mai jun jul aug sep okt nov dez"), ("pt-BR", "seg ter qua qui sex sab dom", "jan fev mar abr mai jun jul ago set out nov dez"), ("it", "lun mar mer gio ven sab dom", "gen feb mar apr mag giu lug ago set ott nov dic")];
fn spelled_out(t: &str, code: &str) -> String {
    let Some((_, days, months)) = SHORT.iter().find(|s| code.starts_with(s.0)) else { return t.into() };
    let w: Vec<&str> = t.split_whitespace().collect();
    let number = |i: Option<usize>| i.and_then(|i| w.get(i)).is_some_and(|x| x.trim_end_matches('.').parse::<u32>().is_ok());
    let out: Vec<&str> = w.iter().enumerate().map(|(i, x)| {
        let short = x.trim_end_matches('.');
        let (day, month) = (days.split(' ').position(|d| d == short), months.split(' ').position(|m| m == short));
        // "mar" is a Tuesday, but "24 mar" is in March.
        match (day, month) { (_, Some(m)) if number(i.checked_sub(1)) || day.is_none() => MONTHS[m], (Some(d), _) => DAYS[d], _ => x }
    }).collect();
    format!(" {} ", out.join(" "))
}

fn is_clock(w: &str) -> bool { !w.is_empty() && w.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.') }

/// `t`: small letters without accents, with a space on both sides.
pub fn european(t: &str, code: &str) -> String {
    let t = &spelled_out(&t.replace(',', " "), code);
    let words = match code { "fr" => FR, "de" => DE, "pt-BR" => PT, "it" => IT, _ => return t.into() };
    let mut t = t.replace("  ", " ");
    for (from, to) in words { t = t.replace(&format!(" {from} "), &format!(" {to} ")).replace("  ", " ") }
    let mut out: Vec<String> = vec![];
    for w in t.split_whitespace() {
        let after_in = out.last().is_some_and(|l| l == "in");
        // "14h30" and "9h" are clocks, but "dans 3h" is not.
        if let Some((h, m)) = w.split_once('h').filter(|(h, m)| !after_in && !h.is_empty() && h.chars().chain(m.chars()).all(|c| c.is_ascii_digit())) { out.push(format!("{h}:{}", if m.is_empty() { "00" } else { m })); continue }
        match (w, out.last_mut()) {
            ("O'CLOCK", Some(l)) if is_clock(l) => if !l.contains([':', '.']) { l.push_str(":00") },
            // The day comes first: "lundi prochain".
            ("LAST", Some(l)) => { let day = std::mem::replace(l, "next".into()); out.push(day) }
            _ => out.push(w.into()),
        }
    }
    format!(" {} ", out.join(" "))
}

const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
/// Chinese in both scripts, Japanese and Korean. The longer ones come before their parts.
const EAST: &[(&str, &str)] = &[("明天早上", "tomorrow morning"), ("明日の朝", "tomorrow morning"), ("明後日", "overmorrow"), ("あさって", "overmorrow"), ("后天", "overmorrow"), ("後天", "overmorrow"), ("모레", "overmorrow"), ("明早", "tomorrow morning"), ("明朝", "tomorrow morning"), ("明晚", "tomorrow evening"), ("明晩", "tomorrow evening"), ("明天", "tomorrow"), ("明日", "tomorrow"), ("あした", "tomorrow"), ("내일", "tomorrow"),
    ("今晚", "tonight"), ("今晩", "tonight"), ("今夜", "tonight"), ("오늘 밤", "tonight"), ("오늘 저녁", "tonight"), ("今天", "today"), ("今日", "today"), ("오늘", "today"), ("周末", "weekend"), ("週末", "weekend"), ("주말", "weekend"),
    ("上午", "AM"), ("早上", "AM"), ("早晨", "AM"), ("午前", "AM"), ("오전", "AM"), ("아침", "AM"), ("朝", "AM"), ("下午", "PM"), ("晚上", "PM"), ("午後", "PM"), ("오후", "PM"), ("저녁", "PM evening"), ("夜", "PM evening"), ("밤", "PM evening"), ("夕方", "PM evening"), ("中午", "noon"), ("正午", "noon"), ("昼", "noon"), ("정오", "noon")];
const WEEK: &[&str] = &["星期", "礼拜", "禮拜", "周", "週"];
const NEXT: &[&str] = &["下个", "下個", "下", "来", "來", "다음 ", "다음"];
/// How many letters, and what they count.
const SPANS: &[(&str, &str)] = &[("个小时", "hours"), ("個小時", "hours"), ("小时", "hours"), ("小時", "hours"), ("時間", "hours"), ("시간", "hours"), ("分钟", "minutes"), ("分鐘", "minutes"), ("分", "minutes"), ("분", "minutes"), ("个星期", "weeks"), ("個星期", "weeks"), ("週間", "weeks"), ("周", "weeks"), ("週", "weeks"), ("주", "weeks"), ("个月", "months"), ("個月", "months"), ("か月", "months"), ("ヶ月", "months"), ("カ月", "months"), ("개월", "months"), ("天", "days"), ("日", "days"), ("일", "days")];
const LATER: &[&str] = &["之后", "之後", "以后", "以後", "后", "後", " 후", "후", " 뒤", "뒤"];

fn number(s: &str) -> Option<(u32, usize)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 { return s[..digits].parse().ok().map(|n| (n, digits)) }
    let one = |c: char| "零一二三四五六七八九".chars().position(|x| x == c).or("两兩".contains(c).then_some(2)).map(|n| n as u32);
    let c: Vec<char> = s.chars().take(3).collect();
    let (n, taken) = match c[..] { ['十', b, ..] if one(b).is_some() => (10 + one(b)?, 2), ['十', ..] => (10, 1), [a, '十', b] if one(a).is_some() && one(b).is_some() => (one(a)? * 10 + one(b)?, 3), [a, '十', ..] if one(a).is_some() => (one(a)? * 10, 2), [a, ..] => (one(a)?, 1), _ => return None };
    Some((n, c[..taken].iter().map(|c| c.len_utf8()).sum()))
}
fn first<'a>(s: &'a str, of: &[&str]) -> Option<&'a str> { of.iter().find_map(|p| s.strip_prefix(p)) }
/// "周一", "月曜日", "월요일" as Monday.
fn weekday(s: &str) -> Option<(usize, &str)> {
    if let Some(r) = first(s, WEEK) { let c = r.chars().next()?; return "一二三四五六日天".chars().position(|x| x == c).map(|i| (i.min(6), &r[c.len_utf8()..])) }
    let c = s.chars().next()?;
    let r = &s[c.len_utf8()..];
    if let Some(i) = "月火水木金土日".chars().position(|x| x == c) { let r = r.strip_prefix('曜')?; return Some((i, r.strip_prefix('日').unwrap_or(r))) }
    "월화수목금토일".chars().position(|x| x == c).and_then(|i| Some((i, r.strip_prefix("요일")?)))
}

pub fn eastern(typed: &str) -> String {
    if !typed.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}')) { return typed.into() }
    let (mut out, mut half, mut s) = (Vec::<String>::new(), None::<&str>, typed.trim());
    // "下午" stands before the time that it belongs to, or alone.
    let settle = |half: &mut Option<&str>, out: &mut Vec<String>| if let Some(h) = half.take() { out.push(match h { "AM" => "morning", "PM" => "afternoon", h => h.trim_start_matches("PM ") }.into()) };
    while !s.is_empty() {
        // "(火)"
        if let Some((d, r)) = first(s, &["(", "（"]).and_then(|r| { let c = r.chars().next()?; let d = "月火水木金土日".chars().position(|x| x == c).or_else(|| "월화수목금토일".chars().position(|x| x == c))?; Some((d, first(&r[c.len_utf8()..], &[")", "）"])?)) }) { settle(&mut half, &mut out); out.push(DAYS[d].into()); s = r; continue }
        if let Some(r) = first(s, &[" ", ",", "，", "、", "(", ")", "（", "）", "的", "の", "に", "へ", "에 ", "在", "于"]) { s = r; continue }
        if let Some(len) = crate::zones::at_the_start(s) { settle(&mut half, &mut out); out.push(s[..len].into()); s = first(&s[len..], &["时间", "時間", " 시간", "시간"]).unwrap_or(&s[len..]); continue }
        if let Some((d, r)) = first(s, NEXT).and_then(|r| weekday(r).or_else(|| first(r, &["週の", "週", "주 ", "주"]).and_then(weekday))) { settle(&mut half, &mut out); out.push(format!("next {}", DAYS[d])); s = r; continue }
        if let Some(r) = first(s, &["下周末", "下週末"]) { out.push("next saturday".into()); s = r; continue }
        if let Some(r) = first(s, NEXT).and_then(|r| first(r, &["星期", "周", "週", "주"])) { out.push("next week".into()); s = r; continue }
        if let Some((from, to)) = EAST.iter().find(|x| s.starts_with(x.0)) {
            settle(&mut half, &mut out);
            if to.starts_with(['A', 'P']) { half = Some(to) } else { out.push((*to).into()) }
            s = &s[from.len()..];
            continue
        }
        if let Some((d, r)) = weekday(s) { settle(&mut half, &mut out); out.push(DAYS[d].into()); s = r; continue }
        if let Some((n, len)) = number(s) {
            let r = &s[len..];
            // "2027年1月25日"
            if let Some((y, r)) = first(r, &["年", "년"]).filter(|_| (1900..2200).contains(&n)).map(|r| (n, r.trim_start())) {
                if let Some((m, d, r)) = number(r).and_then(|(m, len)| { let r = first(&r[len..], &["月", "월"])?.trim_start(); let (d, len) = number(r)?; Some((m, d, first(&r[len..], &["日", "号", "號", "일"])?)) }).filter(|x| (1..=12).contains(&x.0)) { settle(&mut half, &mut out); out.push(format!("{d} {} {y}", MONTHS[m as usize - 1])); s = r; continue }
            }
            // "12月24日"
            if let Some((m, r)) = first(r, &["月", "월"]).and_then(|r| { let r = r.trim_start(); let (d, len) = number(r)?; Some((d, first(&r[len..], &["日", "号", "號", "일"])?)) }).filter(|_| (1..=12).contains(&n)) { out.push(format!("{m} {}", MONTHS[n as usize - 1])); s = r; continue }
            if let Some((unit, r)) = SPANS.iter().find_map(|(u, e)| Some((*e, first(r.trim_start().strip_prefix(u)?, LATER)?))) { out.push(format!("in {n} {unit}")); s = r; continue }
            // "3点半", "15時30分", "9:30"
            let clock = if let Some(r) = first(r, &["点钟", "點鐘", "点", "點", "時", "时", "시"]) {
                let r = r.trim_start();
                if let Some(r) = first(r, &["半", "반"]) { Some((30, r)) } else if let Some((m, len)) = number(r) { Some((m, first(&r[len..], &["分", "분"]).unwrap_or(&r[len..]))) } else { Some((0, r)) }
            } else { r.strip_prefix(':').and_then(|r| number(r).map(|(m, len)| (m, &r[len..]))) };
            if let Some((m, r)) = clock {
                let suffix = match half.take() { Some("AM") if n <= 12 => "am", Some(_) if (1..=12).contains(&n) => "pm", _ => "" };
                out.push(format!("{}:{m:02}{suffix}", if suffix.is_empty() { format!("{n:02}") } else { n.to_string() }));
                s = r;
                continue
            }
        }
        // Something else, such as a city: as it is, up to the next space.
        let end = s.find(' ').unwrap_or(s.len());
        settle(&mut half, &mut out);
        out.push(s[..end].into());
        s = &s[end..];
    }
    settle(&mut half, &mut out);
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn east_asian_times() {
        for (typed, want) in [("明天9点", "tomorrow 09:00"), ("明天下午3点半", "tomorrow 3:30pm"), ("后天上午十点", "overmorrow 10:00am"), ("下周一 14:00", "next monday 14:00"), ("周五 14:00", "friday 14:00"), ("3小时后", "in 3 hours"), ("两个小时后", "in 2 hours"), ("12月24日 14:00", "24 december 14:00"), ("下週", "next week"), ("明天早上", "tomorrow morning"), ("三天後", "in 3 days"), ("今晚", "tonight"), ("週五下午", "friday afternoon"), ("星期日", "sunday"),
            ("明日9時", "tomorrow 09:00"), ("明日の午後3時", "tomorrow 3:00pm"), ("金曜日 14:00", "friday 14:00"), ("来週の月曜日", "next monday"), ("3時間後", "in 3 hours"), ("12月24日15時30分", "24 december 15:30"), ("2週間後", "in 2 weeks"), ("明日の朝", "tomorrow morning"),
            ("내일 9시", "tomorrow 09:00"), ("내일 오후 3시 30분", "tomorrow 3:30pm"), ("금요일 14:00", "friday 14:00"), ("다음 주 월요일", "next monday"), ("다음 주", "next week"), ("3시간 후", "in 3 hours"), ("12월 24일 오전 9시", "24 december 9:00am"), ("내일 아침", "tomorrow morning"), ("明天早上新加坡时间", "tomorrow morning 新加坡"), ("明日の朝シンガポール時間", "tomorrow morning シンガポール"), ("내일 아침 싱가포르 시간", "tomorrow morning 싱가포르"), ("tomorrow 9", "tomorrow 9")] { assert_eq!(eastern(typed), want, "{typed}") }
    }
    #[test]
    fn european_times() {
        for (code, typed, want) in [("fr", "demain a 9h", "tomorrow at 9:00"), ("fr", "ven. 14h30", "friday 14:30"), ("fr", "24 mars", "24 march"), ("fr", "aujourd hui 18h", "today 18:00"), ("it", "tra un ora", "in an hour"), ("it", "mar 9:00", "tuesday 9:00"), ("it", "24 mar", "24 march"), ("es-419", "vie 14:00", "friday 14:00"), ("de", "24. dez. 14:00", "24. december 14:00"), ("fr", "vendredi 14h30", "friday 14:30"), ("fr", "dans 3 heures", "in 3 hours"), ("fr", "lundi prochain", "next monday"), ("fr", "24 decembre 14:00", "24 december 14:00"), ("de", "morgen 9 uhr", "tomorrow 9:00"), ("de", "morgen fruh", "tomorrow morning"), ("de", "am freitag um 14:00", "friday at 14:00"), ("de", "in einer stunde", "in an hour"), ("de", "nachsten montag", "next monday"),
            ("pt-BR", "amanha as 9h", "tomorrow at 9:00"), ("pt-BR", "sexta-feira 14:00", "friday 14:00"), ("pt-BR", "em 3 horas", "in 3 hours"), ("pt-BR", "24 de dezembro", "24 december"), ("it", "domani alle 9", "tomorrow at 9"), ("it", "venerdi 14:00", "friday 14:00"), ("it", "tra 3 ore", "in 3 hours"), ("it", "lunedi prossimo", "next monday"), ("en", "fri 9", "fri 9")] { assert_eq!(european(&format!(" {typed} "), code).trim(), want, "{typed}") }
    }
}
