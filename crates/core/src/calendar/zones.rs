//! Time zones by whatever name a calendar gives them.

pub use jiff::tz::TimeZone;
use jiff::{civil::DateTime, Timestamp};

pub const DAY: i64 = 86_400;

/// `2026-03-18T09:30:00+01:00` in milliseconds.
pub fn rfc3339(s: &str) -> Option<i64> { s.trim().parse::<jiff::Timestamp>().ok().map(|t| t.as_millisecond()) }
pub fn utc() -> TimeZone { TimeZone::UTC }
static HERE: std::sync::RwLock<Option<TimeZone>> = std::sync::RwLock::new(None);
/// Where this device is, by the name its system says. A phone has no zone files that tell, and it travels.
pub fn settle(name: &str) { if let Some(z) = zone(name) { *HERE.write().unwrap_or_else(|e| e.into_inner()) = Some(z) } }
pub fn system() -> TimeZone { HERE.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(TimeZone::system) }
/// By its usual name, or the one Windows and Outlook use.
pub fn zone(name: &str) -> Option<TimeZone> {
    let name = name.trim().trim_matches('"');
    if name.is_empty() || name.len() > 200 { return None }
    if name.eq_ignore_ascii_case("utc") || name == "Z" { return Some(TimeZone::UTC) }
    if let Ok(z) = TimeZone::get(name) { return Some(z).filter(|z| z.iana_name().is_some()) }
    if let Some(iana) = from_windows(name) { return TimeZone::get(iana).ok() }
    // "/mozilla.org/20050126_1/America/Argentina/Buenos_Aires"
    let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty()).collect();
    (1..parts.len()).rev().take(3).filter(|_| name.starts_with('/')).filter_map(|n| TimeZone::get(&parts[n - 1..].join("/")).ok()).last()
}
/// The usual name of a zone, or "UTC" for what nobody knows.
pub fn named(name: &str) -> String { zone(name).and_then(|z| z.iana_name().map(String::from)).unwrap_or_else(|| "UTC".into()) }
/// Where this computer is.
pub fn here() -> String { system().iana_name().unwrap_or("UTC").into() }

pub fn from_windows(name: &str) -> Option<&'static str> { WINDOWS.iter().find(|z| z.0.eq_ignore_ascii_case(name)).map(|z| z.1) }
pub fn windows_name(iana: &str) -> Option<&'static str> { WINDOWS.iter().find(|z| z.1 == iana).map(|z| z.0) }

/// Seconds since 1970 as the clocks there show them.
pub fn local(ms: i64, z: &TimeZone) -> i64 {
    let s = ms.div_euclid(1000);
    Timestamp::from_second(s).map_or(s, |t| s + i64::from(z.to_offset(t).seconds()))
}
/// The moment when the clocks there show this. What they skip is as much later, and of what they show twice it is the first.
pub fn moment(local: i64, z: &TimeZone) -> Option<i64> {
    let (y, m, d) = date(local.div_euclid(DAY));
    let s = local.rem_euclid(DAY);
    let dt = DateTime::new(i16::try_from(y).ok()?, m as i8, d as i8, (s / 3600) as i8, (s / 60 % 60) as i8, (s % 60) as i8, 0).ok()?;
    Some(z.to_ambiguous_timestamp(dt).compatible().ok()?.as_millisecond())
}

/// Days since 1970, by the calendar everybody uses, without end in either direction.
pub fn days(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, m, d) = (y.div_euclid(400), i64::from(m), i64::from(d));
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
pub fn date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, (doy - (153 * mp + 2) / 5 + 1) as u32)
}
/// Monday is 0.
pub fn weekday(days: i64) -> u8 { (days + 3).rem_euclid(7) as u8 }
pub fn month_length(y: i64, m: u32) -> u32 { match m { 2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29, 2 => 28, 4 | 6 | 9 | 11 => 30, _ => 31 } }

/// Windows' names for the zones, as the Unicode consortium matches them (CLDR, windowsZones.xml).
pub const WINDOWS: &[(&str, &str)] = &[
    ("Dateline Standard Time", "Etc/GMT+12"), ("UTC-11", "Etc/GMT+11"), ("Aleutian Standard Time", "America/Adak"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"), ("Marquesas Standard Time", "Pacific/Marquesas"), ("Alaskan Standard Time", "America/Anchorage"),
    ("UTC-09", "Etc/GMT+9"), ("Pacific Standard Time (Mexico)", "America/Tijuana"), ("UTC-08", "Etc/GMT+8"),
    ("Pacific Standard Time", "America/Los_Angeles"), ("US Mountain Standard Time", "America/Phoenix"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"), ("Mountain Standard Time", "America/Denver"),
    ("British Columbia Standard Time", "America/Vancouver"), ("Yukon Standard Time", "America/Whitehorse"),
    ("Alberta Standard Time", "America/Edmonton"), ("Central America Standard Time", "America/Guatemala"),
    ("Central Standard Time", "America/Chicago"), ("Easter Island Standard Time", "Pacific/Easter"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"), ("Canada Central Standard Time", "America/Regina"),
    ("Manitoba Standard Time", "America/Winnipeg"), ("SA Pacific Standard Time", "America/Bogota"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"), ("Eastern Standard Time", "America/New_York"),
    ("Haiti Standard Time", "America/Port-au-Prince"), ("Cuba Standard Time", "America/Havana"), ("US Eastern Standard Time", "America/Indianapolis"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"), ("Paraguay Standard Time", "America/Asuncion"),
    ("Atlantic Standard Time", "America/Halifax"), ("Venezuela Standard Time", "America/Caracas"),
    ("Central Brazilian Standard Time", "America/Cuiaba"), ("SA Western Standard Time", "America/La_Paz"),
    ("Pacific SA Standard Time", "America/Santiago"), ("Newfoundland Standard Time", "America/St_Johns"),
    ("Tocantins Standard Time", "America/Araguaina"), ("E. South America Standard Time", "America/Sao_Paulo"),
    ("SA Eastern Standard Time", "America/Cayenne"), ("Argentina Standard Time", "America/Buenos_Aires"),
    ("Greenland Standard Time", "America/Godthab"), ("Montevideo Standard Time", "America/Montevideo"),
    ("Magallanes Standard Time", "America/Punta_Arenas"), ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Bahia Standard Time", "America/Bahia"), ("UTC-02", "Etc/GMT+2"), ("Azores Standard Time", "Atlantic/Azores"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"), ("UTC", "Etc/UTC"), ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"), ("Sao Tome Standard Time", "Africa/Sao_Tome"), ("Morocco Standard Time", "Africa/Casablanca"),
    ("W. Europe Standard Time", "Europe/Berlin"), ("Central Europe Standard Time", "Europe/Budapest"), ("Romance Standard Time", "Europe/Paris"),
    ("Central European Standard Time", "Europe/Warsaw"), ("W. Central Africa Standard Time", "Africa/Lagos"), ("Jordan Standard Time", "Asia/Amman"),
    ("GTB Standard Time", "Europe/Bucharest"), ("Middle East Standard Time", "Asia/Beirut"), ("Egypt Standard Time", "Africa/Cairo"),
    ("E. Europe Standard Time", "Europe/Chisinau"), ("Syria Standard Time", "Asia/Damascus"), ("West Bank Standard Time", "Asia/Hebron"),
    ("South Africa Standard Time", "Africa/Johannesburg"), ("FLE Standard Time", "Europe/Kiev"), ("Israel Standard Time", "Asia/Jerusalem"),
    ("South Sudan Standard Time", "Africa/Juba"), ("Kaliningrad Standard Time", "Europe/Kaliningrad"), ("Sudan Standard Time", "Africa/Khartoum"),
    ("Libya Standard Time", "Africa/Tripoli"), ("Namibia Standard Time", "Africa/Windhoek"), ("Arabic Standard Time", "Asia/Baghdad"),
    ("Turkey Standard Time", "Europe/Istanbul"), ("Arab Standard Time", "Asia/Riyadh"), ("Belarus Standard Time", "Europe/Minsk"),
    ("Russian Standard Time", "Europe/Moscow"), ("E. Africa Standard Time", "Africa/Nairobi"), ("Iran Standard Time", "Asia/Tehran"),
    ("Arabian Standard Time", "Asia/Dubai"), ("Astrakhan Standard Time", "Europe/Astrakhan"), ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Russia Time Zone 3", "Europe/Samara"), ("Mauritius Standard Time", "Indian/Mauritius"), ("Saratov Standard Time", "Europe/Saratov"),
    ("Georgian Standard Time", "Asia/Tbilisi"), ("Volgograd Standard Time", "Europe/Volgograd"), ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Afghanistan Standard Time", "Asia/Kabul"), ("West Asia Standard Time", "Asia/Tashkent"), ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("Pakistan Standard Time", "Asia/Karachi"), ("Qyzylorda Standard Time", "Asia/Qyzylorda"), ("India Standard Time", "Asia/Calcutta"),
    ("Sri Lanka Standard Time", "Asia/Colombo"), ("Nepal Standard Time", "Asia/Katmandu"), ("Central Asia Standard Time", "Asia/Bishkek"),
    ("Bangladesh Standard Time", "Asia/Dhaka"), ("Omsk Standard Time", "Asia/Omsk"), ("Myanmar Standard Time", "Asia/Rangoon"),
    ("SE Asia Standard Time", "Asia/Bangkok"), ("Altai Standard Time", "Asia/Barnaul"), ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"), ("N. Central Asia Standard Time", "Asia/Novosibirsk"), ("Tomsk Standard Time", "Asia/Tomsk"),
    ("China Standard Time", "Asia/Shanghai"), ("North Asia East Standard Time", "Asia/Irkutsk"), ("Singapore Standard Time", "Asia/Singapore"),
    ("W. Australia Standard Time", "Australia/Perth"), ("Taipei Standard Time", "Asia/Taipei"), ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Aus Central W. Standard Time", "Australia/Eucla"), ("Transbaikal Standard Time", "Asia/Chita"), ("Tokyo Standard Time", "Asia/Tokyo"),
    ("North Korea Standard Time", "Asia/Pyongyang"), ("Korea Standard Time", "Asia/Seoul"), ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"), ("AUS Central Standard Time", "Australia/Darwin"),
    ("E. Australia Standard Time", "Australia/Brisbane"), ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"), ("Tasmania Standard Time", "Australia/Hobart"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"), ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Bougainville Standard Time", "Pacific/Bougainville"), ("Russia Time Zone 10", "Asia/Srednekolymsk"), ("Magadan Standard Time", "Asia/Magadan"),
    ("Norfolk Standard Time", "Pacific/Norfolk"), ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"), ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("New Zealand Standard Time", "Pacific/Auckland"), ("UTC+12", "Etc/GMT-12"), ("Fiji Standard Time", "Pacific/Fiji"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"), ("UTC+13", "Etc/GMT-13"), ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Samoa Standard Time", "Pacific/Apia"), ("Line Islands Standard Time", "Pacific/Kiritimati"),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn days_and_dates() {
        assert_eq!((days(1970, 1, 1), days(2000, 2, 29), days(1969, 12, 31), date(-1), weekday(0)), (0, 11_016, -1, (1969, 12, 31), 3));
        for d in (-800_000..800_000).step_by(37) { let (y, m, n) = date(d); assert_eq!(days(y, m, n), d); assert!(n <= month_length(y, m)) }
    }
    #[test]
    fn zones_by_any_name() {
        for (n, want) in [("Europe/Berlin", "Europe/Berlin"), ("W. Europe Standard Time", "Europe/Berlin"), ("pacific standard time", "America/Los_Angeles"), ("/mozilla.org/20050126_1/America/Argentina/Buenos_Aires", "America/Argentina/Buenos_Aires"),
            ("/freeassociation.sourceforge.net/Europe/Paris", "Europe/Paris"), ("\"Asia/Tokyo\"", "Asia/Tokyo"), ("Nowhere/Land", "UTC"), ("", "UTC"), ("../../etc/passwd", "UTC"), ("Z", "UTC")] { assert_eq!(named(n), want, "{n}") }
        for (w, i) in WINDOWS { assert!(TimeZone::get(i).is_ok(), "{w}: {i}") }
    }
    #[test]
    fn skipped_and_doubled_hours() {
        let z = zone("Europe/Berlin").unwrap();
        let at = |m, d, h: i64, min: i64| days(2026, m, d) * DAY + h * 3600 + min * 60;
        // 2:30 does not exist on 29 March and is 3:30; on 25 October it is the first of two.
        assert_eq!(moment(at(3, 29, 2, 30), &z), Some((at(3, 29, 1, 30)) * 1000));
        assert_eq!(moment(at(10, 25, 2, 30), &z), Some((at(10, 25, 0, 30)) * 1000));
        assert_eq!(local(moment(at(7, 1, 9, 0), &z).unwrap(), &z), at(7, 1, 9, 0));
        assert_eq!(moment(i64::MAX / 4, &z), None);
    }
}
