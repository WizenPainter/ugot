//! Where in the world a time is meant: cities, countries, abbreviations and
//! offsets as people write them. What can mean several places gives all of
//! them, for the user to choose. The rules come from the system's zone files.

mod names;
pub use crate::calendar::zones::settle;
pub use names::at_the_start;
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use jiff::{civil, tz::{Offset, TimeZone}, Timestamp};

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    tz: TimeZone,
    /// Such as "Asia/Singapore"; empty for a bare offset.
    pub id: String,
    /// "Singapore", "Chicago (US Central time)" or "UTC+8".
    pub name: String,
}
impl Zone {
    /// By its name in the zone files, called as such.
    pub fn named(id: &str, name: &str) -> Option<Self> { Some(Self { tz: TimeZone::get(id).ok()?, id: id.into(), name: name.into() }) }
    pub fn by_id(id: &str) -> Option<Self> { Self::named(id, &city(id)) }
    /// Where this computer is.
    pub fn here() -> Self {
        let tz = crate::calendar::zones::system();
        let id = tz.iana_name().unwrap_or_default().to_string();
        Self { name: if id.is_empty() || id == "UTC" { "UTC".into() } else { city(&id) }, tz, id }
    }
    pub fn fixed(minutes: i32) -> Option<Self> {
        if minutes.abs() > 14 * 60 { return None }
        let (h, m) = (minutes.abs() / 60, minutes.abs() % 60);
        let name = format!("UTC{}{h}{}", if minutes < 0 { "−" } else { "+" }, if m > 0 { format!(":{m:02}") } else { String::new() });
        Some(Self { tz: TimeZone::fixed(Offset::from_seconds(minutes * 60).ok()?), id: String::new(), name: if minutes == 0 { "UTC".into() } else { name } })
    }
    /// Minutes east of UTC at that moment.
    pub fn offset(&self, at: i64) -> i32 { Timestamp::from_millisecond(at).map_or(0, |t| self.tz.to_offset(t).seconds() / 60) }
    pub fn clock(&self, at: i64) -> NaiveDateTime { chrono::DateTime::from_timestamp_millis(at + i64::from(self.offset(at)) * 60_000).unwrap_or_default().naive_utc() }
    /// A time that a change of the clocks skips is taken as the one an hour on, as calendars do.
    pub fn moment(&self, t: NaiveDateTime) -> Option<i64> {
        let d = civil::Date::new(t.year() as i16, t.month() as i8, t.day() as i8).ok()?.at(t.hour() as i8, t.minute() as i8, 0, 0);
        Some(self.tz.to_ambiguous_timestamp(d).compatible().ok()?.as_millisecond())
    }
    /// "in Singapore", "at UTC+8".
    pub fn place(&self) -> String { if self.id.is_empty() { t!("at {}||a time zone", self.name) } else { t!("in {}||a city", self.name) } }
}

fn city(id: &str) -> String { id.rsplit('/').next().unwrap_or(id).replace('_', " ") }

/// Small letters without accents, words by single spaces.
pub fn plain(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        out.push_str(match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => "a", 'é' | 'è' | 'ê' | 'ë' => "e", 'í' | 'ì' | 'î' | 'ï' => "i", 'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => "o", 'ú' | 'ù' | 'û' | 'ü' => "u",
            'ñ' => "n", 'ç' => "c", 'ß' => "ss", 'ł' => "l", '−' | '–' => "-", ',' | ';' | '(' | ')' | '’' | '\'' => " ", '\u{301}' | '\u{303}' | '\u{308}' => "",
            c => { out.push(c); continue }
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Names, what they are called in full, and the zone. A name on several lines means all of them, the likeliest first.
const PLACES: &[(&str, &str, &str)] = &[
    // Abbreviations, summer and winter alike: nobody means the wrong half of the year.
    ("et|est|edt|eastern", "US Eastern time", "America/New_York"), ("ct|cst|cdt|central", "US Central time", "America/Chicago"), ("cst", "China time", "Asia/Shanghai"), ("cst", "Cuba time", "America/Havana"),
    ("mt|mst|mdt|mountain", "US Mountain time", "America/Denver"), ("pt|pst|pdt|pacific", "US Pacific time", "America/Los_Angeles"), ("akst|akdt", "Alaska time", "America/Anchorage"), ("hst", "Hawaii time", "Pacific/Honolulu"),
    ("ast|adt", "Atlantic time", "America/Halifax"), ("ast", "Arabia time", "Asia/Riyadh"), ("nst|ndt", "Newfoundland time", "America/St_Johns"),
    ("bst", "British Summer Time", "Europe/London"), ("bst", "Bangladesh time", "Asia/Dhaka"), ("ist", "India time", "Asia/Kolkata"), ("ist", "Israel time", "Asia/Jerusalem"), ("ist", "Irish time", "Europe/Dublin"),
    ("cet|cest", "Central European time", "Europe/Berlin"), ("eet|eest", "Eastern European time", "Europe/Athens"), ("wet|west", "Western European time", "Europe/Lisbon"), ("msk", "Moscow time", "Europe/Moscow"), ("trt", "Turkey time", "Europe/Istanbul"),
    ("sgt|sst", "Singapore time", "Asia/Singapore"), ("hkt", "Hong Kong time", "Asia/Hong_Kong"), ("jst", "Japan time", "Asia/Tokyo"), ("kst", "Korea time", "Asia/Seoul"), ("ict", "Indochina time", "Asia/Bangkok"), ("wib", "Western Indonesia time", "Asia/Jakarta"),
    ("pht", "Philippine time", "Asia/Manila"), ("pkt", "Pakistan time", "Asia/Karachi"), ("npt", "Nepal time", "Asia/Kathmandu"), ("gst", "Gulf time", "Asia/Dubai"), ("irst", "Iran time", "Asia/Tehran"),
    ("aet|aest|aedt", "Eastern Australia time", "Australia/Sydney"), ("aest", "Queensland time", "Australia/Brisbane"), ("acst|acdt", "Central Australia time", "Australia/Adelaide"), ("awst", "Western Australia time", "Australia/Perth"), ("nzt|nzst|nzdt", "New Zealand time", "Pacific/Auckland"),
    ("brt", "Brasília time", "America/Sao_Paulo"), ("art", "Argentina time", "America/Argentina/Buenos_Aires"), ("clt|clst", "Chile time", "America/Santiago"), ("cot", "Colombia time", "America/Bogota"), ("pet", "Peru time", "America/Lima"), ("vet", "Venezuela time", "America/Caracas"),
    ("sast", "South Africa time", "Africa/Johannesburg"), ("cat", "Central Africa time", "Africa/Maputo"), ("wat", "West Africa time", "Africa/Lagos"), ("eat", "East Africa time", "Africa/Nairobi"),
    // Countries with one time, or where one is meant unless a place is named.
    ("spain|espana", "Spain", "Europe/Madrid"), ("portugal", "Portugal", "Europe/Lisbon"), ("france|francia", "France", "Europe/Paris"), ("germany|alemania|deutschland", "Germany", "Europe/Berlin"), ("italy|italia", "Italy", "Europe/Rome"),
    ("uk|united kingdom|great britain|britain|england|scotland|wales|reino unido|inglaterra", "UK", "Europe/London"), ("ireland|irlanda", "Ireland", "Europe/Dublin"), ("netherlands|the netherlands|holland|paises bajos|holanda", "Netherlands", "Europe/Amsterdam"), ("belgium|belgica", "Belgium", "Europe/Brussels"),
    ("switzerland|suiza", "Switzerland", "Europe/Zurich"), ("austria", "Austria", "Europe/Vienna"), ("sweden|suecia", "Sweden", "Europe/Stockholm"), ("norway|noruega", "Norway", "Europe/Oslo"), ("denmark|dinamarca", "Denmark", "Europe/Copenhagen"), ("finland|finlandia", "Finland", "Europe/Helsinki"), ("iceland|islandia", "Iceland", "Atlantic/Reykjavik"),
    ("poland|polonia", "Poland", "Europe/Warsaw"), ("czech republic|czechia|chequia", "Czechia", "Europe/Prague"), ("hungary|hungria", "Hungary", "Europe/Budapest"), ("greece|grecia", "Greece", "Europe/Athens"), ("romania|rumania", "Romania", "Europe/Bucharest"), ("bulgaria", "Bulgaria", "Europe/Sofia"), ("croatia|croacia", "Croatia", "Europe/Zagreb"), ("serbia", "Serbia", "Europe/Belgrade"), ("ukraine|ucrania", "Ukraine", "Europe/Kyiv"),
    ("turkey|turkiye|turquia", "Turkey", "Europe/Istanbul"), ("israel", "Israel", "Asia/Jerusalem"), ("egypt|egipto", "Egypt", "Africa/Cairo"), ("morocco|marruecos", "Morocco", "Africa/Casablanca"), ("nigeria", "Nigeria", "Africa/Lagos"), ("kenya|kenia", "Kenya", "Africa/Nairobi"), ("south africa|sudafrica", "South Africa", "Africa/Johannesburg"), ("ethiopia|etiopia", "Ethiopia", "Africa/Addis_Ababa"), ("ghana", "Ghana", "Africa/Accra"),
    ("saudi arabia|arabia saudi|arabia saudita", "Saudi Arabia", "Asia/Riyadh"), ("uae|united arab emirates|emirates|emiratos|abu dhabi", "UAE", "Asia/Dubai"), ("qatar", "Qatar", "Asia/Qatar"), ("iran", "Iran", "Asia/Tehran"), ("pakistan", "Pakistan", "Asia/Karachi"), ("india|bharat", "India", "Asia/Kolkata"), ("bangladesh", "Bangladesh", "Asia/Dhaka"), ("nepal", "Nepal", "Asia/Kathmandu"), ("sri lanka", "Sri Lanka", "Asia/Colombo"), ("kazakhstan", "Kazakhstan", "Asia/Almaty"),
    ("china", "China", "Asia/Shanghai"), ("taiwan", "Taiwan", "Asia/Taipei"), ("japan|japon", "Japan", "Asia/Tokyo"), ("korea|south korea|corea|corea del sur", "South Korea", "Asia/Seoul"), ("thailand|tailandia", "Thailand", "Asia/Bangkok"), ("vietnam", "Vietnam", "Asia/Ho_Chi_Minh"), ("malaysia|malasia", "Malaysia", "Asia/Kuala_Lumpur"), ("philippines|the philippines|filipinas", "Philippines", "Asia/Manila"), ("cambodia|camboya", "Cambodia", "Asia/Phnom_Penh"), ("new zealand|nueva zelanda|nz", "New Zealand", "Pacific/Auckland"),
    ("argentina", "Argentina", "America/Argentina/Buenos_Aires"), ("chile", "Chile", "America/Santiago"), ("colombia", "Colombia", "America/Bogota"), ("peru", "Peru", "America/Lima"), ("venezuela", "Venezuela", "America/Caracas"), ("ecuador", "Ecuador", "America/Guayaquil"), ("bolivia", "Bolivia", "America/La_Paz"), ("uruguay", "Uruguay", "America/Montevideo"), ("paraguay", "Paraguay", "America/Asuncion"),
    ("costa rica", "Costa Rica", "America/Costa_Rica"), ("panama", "Panama", "America/Panama"), ("guatemala", "Guatemala", "America/Guatemala"), ("honduras", "Honduras", "America/Tegucigalpa"), ("nicaragua", "Nicaragua", "America/Managua"), ("cuba", "Cuba", "America/Havana"), ("dominican republic|republica dominicana", "Dominican Republic", "America/Santo_Domingo"), ("puerto rico|san juan", "Puerto Rico", "America/Puerto_Rico"), ("jamaica", "Jamaica", "America/Jamaica"),
    // Cities without a zone of their own name, and those of which there are several.
    ("nyc|new york city|nueva york|boston|philadelphia|washington dc|washington d.c.|dc|miami|orlando|atlanta|charlotte|baltimore|pittsburgh|cleveland|ohio|massachusetts|pennsylvania|new jersey|north carolina|virginia|quantico", "", "America/New_York"), ("florida", "most of Florida", "America/New_York"), ("florida", "west of Florida", "America/Chicago"),
    ("dallas|houston|austin|san antonio|new orleans|nashville|minneapolis|milwaukee|st louis|kansas city|memphis|illinois|minnesota|wisconsin|louisiana", "", "America/Chicago"), ("texas|tejas", "most of Texas", "America/Chicago"), ("texas|tejas|el paso", "El Paso", "America/Denver"),
    ("colorado|salt lake city|utah|albuquerque|new mexico|santa fe", "", "America/Denver"), ("arizona|tucson", "Arizona", "America/Phoenix"), ("sf|san francisco|la|los angeles|san diego|sacramento|seattle|las vegas|california|silicon valley|palo alto|oakland|nevada|washington state", "", "America/Los_Angeles"), ("hawaii|hawai", "Hawaii", "Pacific/Honolulu"), ("alaska", "Alaska", "America/Anchorage"),
    ("portland|oregon", "Portland, Oregon", "America/Los_Angeles"), ("portland|maine", "Portland, Maine", "America/New_York"), ("san jose", "San José, California", "America/Los_Angeles"), ("san jose", "San José, Costa Rica", "America/Costa_Rica"), ("washington", "Washington, D.C.", "America/New_York"), ("washington", "Washington State", "America/Los_Angeles"),
    ("georgia", "Georgia, US", "America/New_York"), ("georgia", "Georgia, the country", "Asia/Tbilisi"), ("birmingham", "Birmingham, England", "Europe/London"), ("birmingham", "Birmingham, Alabama", "America/Chicago"), ("cambridge", "Cambridge, England", "Europe/London"), ("cambridge", "Cambridge, Massachusetts", "America/New_York"),
    ("cdmx|mexico city|ciudad de mexico|mexico df|mexico d.f.|puebla|queretaro|toluca|oaxaca|veracruz", "Mexico City", "America/Mexico_City"), ("guadalajara", "Guadalajara, Mexico", "America/Mexico_City"), ("guadalajara", "Guadalajara, Spain", "Europe/Madrid"), ("leon", "León, Mexico", "America/Mexico_City"), ("leon", "León, Spain", "Europe/Madrid"), ("merida", "Mérida, Mexico", "America/Merida"), ("merida", "Mérida, Spain", "Europe/Madrid"),
    ("playa del carmen|tulum|quintana roo", "", "America/Cancun"), ("la paz", "La Paz, Bolivia", "America/La_Paz"), ("la paz|los cabos|cabo san lucas", "Baja California Sur", "America/Mazatlan"), ("valencia", "Valencia, Spain", "Europe/Madrid"), ("valencia", "Valencia, Venezuela", "America/Caracas"), ("cordoba", "Córdoba, Spain", "Europe/Madrid"), ("cordoba", "Córdoba, Argentina", "America/Argentina/Cordoba"),
    ("santiago", "Santiago, Chile", "America/Santiago"), ("santiago|santiago de compostela", "Santiago de Compostela", "Europe/Madrid"), ("cartagena", "Cartagena, Colombia", "America/Bogota"), ("cartagena", "Cartagena, Spain", "Europe/Madrid"), ("medellin|cali|barranquilla", "", "America/Bogota"), ("quito", "", "America/Guayaquil"), ("buenos aires|rosario|mendoza", "", "America/Argentina/Buenos_Aires"),
    ("barcelona|sevilla|seville|bilbao|malaga|zaragoza|granada|palma|mallorca|marbella|alicante|murcia|vigo|san sebastian", "", "Europe/Madrid"), ("canary islands|canarias|islas canarias|las palmas|tenerife|gran canaria|lanzarote", "Canary Islands", "Atlantic/Canary"), ("porto|oporto", "", "Europe/Lisbon"), ("azores", "Azores", "Atlantic/Azores"),
    ("londres|manchester|edinburgh|glasgow|liverpool|bristol|leeds|oxford", "", "Europe/London"), ("munich|hamburg|frankfurt|cologne|dusseldorf|stuttgart|leipzig", "", "Europe/Berlin"), ("lyon|marseille|nice|toulouse|bordeaux", "", "Europe/Paris"), ("milan|naples|turin|florence|venice|bologna", "", "Europe/Rome"), ("geneva|ginebra|basel|bern|lausanne", "", "Europe/Zurich"), ("rotterdam|the hague|utrecht|eindhoven", "", "Europe/Amsterdam"), ("krakow|gdansk|wroclaw", "", "Europe/Warsaw"), ("antwerp|ghent", "", "Europe/Brussels"), ("st petersburg|saint petersburg", "", "Europe/Moscow"),
    ("rio|rio de janeiro|brasilia|sao paulo|belo horizonte|porto alegre|curitiba", "", "America/Sao_Paulo"), ("montreal|ottawa|quebec|ontario", "", "America/Toronto"), ("calgary|alberta", "", "America/Edmonton"), ("victoria|british columbia", "", "America/Vancouver"), ("saskatchewan|saskatoon", "", "America/Regina"), ("manitoba", "", "America/Winnipeg"), ("nova scotia", "", "America/Halifax"),
    ("mumbai|bombay|delhi|new delhi|bangalore|bengaluru|chennai|hyderabad|pune|calcutta", "", "Asia/Kolkata"), ("beijing|pekin|shenzhen|guangzhou|hangzhou|chengdu", "", "Asia/Shanghai"), ("osaka|kyoto|nagoya|fukuoka", "", "Asia/Tokyo"), ("busan", "", "Asia/Seoul"), ("hanoi|saigon|ho chi minh city|da nang", "", "Asia/Ho_Chi_Minh"), ("bali|denpasar", "", "Asia/Makassar"), ("chiang mai|phuket", "", "Asia/Bangkok"), ("islamabad|lahore", "", "Asia/Karachi"), ("tel aviv", "", "Asia/Jerusalem"), ("jeddah|mecca", "", "Asia/Riyadh"), ("doha", "", "Asia/Qatar"), ("cebu", "", "Asia/Manila"), ("macau", "", "Asia/Macau"),
    ("canberra|new south wales", "", "Australia/Sydney"), ("queensland|gold coast|cairns", "", "Australia/Brisbane"), ("tasmania", "", "Australia/Hobart"), ("wellington|christchurch|queenstown", "", "Pacific/Auckland"), ("cape town|ciudad del cabo|durban|pretoria", "", "Africa/Johannesburg"), ("marrakech|marrakesh|rabat", "", "Africa/Casablanca"), ("abuja", "", "Africa/Lagos"),
];
/// Countries with several times, by the places people there go by.
const WIDE: &[(&str, &str, &[&str])] = &[
    ("us|usa|u.s.|united states|the us|the usa|the states|america|estados unidos|eeuu|ee.uu.", "The US", &["America/New_York", "America/Chicago", "America/Denver", "America/Los_Angeles", "America/Phoenix", "America/Anchorage", "Pacific/Honolulu"]),
    ("mexico", "Mexico", &["America/Mexico_City", "America/Cancun", "America/Mazatlan", "America/Hermosillo", "America/Tijuana"]),
    ("brazil|brasil", "Brazil", &["America/Sao_Paulo", "America/Manaus", "America/Rio_Branco", "America/Noronha"]),
    ("australia", "Australia", &["Australia/Sydney", "Australia/Brisbane", "Australia/Adelaide", "Australia/Darwin", "Australia/Perth"]),
    ("canada", "Canada", &["America/Toronto", "America/Vancouver", "America/Edmonton", "America/Winnipeg", "America/Halifax", "America/St_Johns"]),
    ("russia|rusia", "Russia", &["Europe/Moscow", "Europe/Kaliningrad", "Asia/Yekaterinburg", "Asia/Novosibirsk", "Asia/Krasnoyarsk", "Asia/Irkutsk", "Asia/Vladivostok"]),
    ("indonesia", "Indonesia", &["Asia/Jakarta", "Asia/Makassar", "Asia/Jayapura"]), ("mongolia", "Mongolia", &["Asia/Ulaanbaatar", "Asia/Hovd"]), ("dr congo|democratic republic of the congo", "DR Congo", &["Africa/Kinshasa", "Africa/Lubumbashi"]),
];

/// What a name can mean.
#[derive(Default)]
pub struct Found { pub zones: Vec<Zone>, /// Why there are several, as a heading.
    pub ask: Option<String> }

fn names(all: &str, w: &str) -> bool { all.split('|').any(|n| n == w) }
/// "san francisco" and "nyc" as they are written.
fn capital(w: &str) -> String {
    if w.len() == 2 || w == "nyc" { return w.to_uppercase() }
    w.split(' ').map(|w| { let mut c = w.chars(); match c.next() { Some(f) if !matches!(w, "de" | "del" | "of") => f.to_uppercase().chain(c).collect(), _ => w.to_string() } }).collect::<Vec<_>>().join(" ")
}

/// Exactly this name, already [`plain`].
pub fn find(w: &str) -> Found {
    if w.is_empty() { return Found::default() }
    if let Some(z) = offset(w) { return Found { zones: vec![z], ask: None } }
    if let Some((_, name, ids)) = WIDE.iter().find(|x| names(x.0, w)) {
        return Found { zones: ids.iter().filter_map(|id| Zone::by_id(id)).collect(), ask: Some(t!("{name} has several time zones")) }
    }
    let mut zones: Vec<Zone> = PLACES.iter().filter(|p| names(p.0, w)).filter_map(|(_, full, id)| {
        let city = city(id);
        // The place first, as it is what tells whether it was understood.
        Zone::named(id, &if full.is_empty() { capital(w) } else if full.contains(',') || plain(full) == plain(&city) { full.to_string() } else { format!("{city} ({full})") })
    }).collect();
    if zones.is_empty() { zones.extend(names::NAMES.iter().filter(|p| names(p.0, w)).filter_map(|p| Zone::named(p.1, &capital(w)))) }
    if zones.is_empty() { zones.extend(from_files(w)) }
    // "guadalajara mexico", "portland maine": the city, if it is there.
    if zones.is_empty() {
        for (i, _) in w.match_indices(' ') {
            let (a, b) = (find(&w[..i]), find(&w[i + 1..]));
            let hit: Vec<Zone> = a.zones.into_iter().filter(|z| b.zones.iter().any(|x| x.id == z.id)).collect();
            if !hit.is_empty() { return Found { zones: hit, ask: None } }
        }
    }
    let ask = (zones.len() > 1).then(|| t!("“{}” can mean several places", if w.len() <= 4 { w.to_uppercase() } else { capital(w) }));
    Found { zones, ask }
}
/// Every city that the zone files name.
fn from_files(w: &str) -> Option<Zone> {
    static ALL: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| jiff::tz::db().available().map(|n| n.as_str().to_string()).filter(|n| ["Africa/", "America/", "Asia/", "Atlantic/", "Australia/", "Europe/", "Indian/", "Pacific/"].iter().any(|p| n.starts_with(p)))
        // Words that mean something else in a time.
        .filter(|n| !["Center", "Knox", "Easter", "West", "East", "North", "South", "ACT", "NSW", "LHI", "Yap", "Truk"].contains(&n.rsplit('/').next().unwrap_or(""))).map(|n| (plain(&city(&n)).replace('-', " "), n)).collect());
    let w = w.replace('-', " ");
    all.iter().find(|x| x.0 == w).and_then(|x| Zone::by_id(&x.1))
}
/// "utc", "gmt+5:30", "utc-0300", "+08:00".
fn offset(w: &str) -> Option<Zone> {
    let (rest, bare) = match w.strip_prefix("utc").or_else(|| w.strip_prefix("gmt")) { Some(r) => (r.trim(), false), None if w == "z" => ("", false), None => (w, true) };
    if rest.is_empty() { return Zone::fixed(0) }
    let (sign, digits) = if let Some(d) = rest.strip_prefix('+') { (1, d) } else { (-1, rest.strip_prefix('-')?) };
    if bare && !digits.contains(':') { return None }
    let (h, m) = match digits.split_once([':', '.']) { Some((h, m)) => (h, m), None if digits.len() > 2 => digits.split_at_checked(digits.len() - 2)?, None => (digits, "0") };
    let number = |s: &str| (!s.is_empty() && s.len() < 3 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i32>().ok()).flatten();
    let (h, m) = (number(h)?, number(m)?);
    if m > 59 { return None }
    Zone::fixed(sign * (h * 60 + m))
}

/// "14 h ahead", "5 h 30 min behind" or "the same time", for `there` seen from `here`, both in minutes east of UTC.
pub fn difference(there: i32, here: i32) -> String {
    let d = there - here;
    if d == 0 { return t!("the same time").into() }
    let (h, m) = (d.abs() / 60, d.abs() % 60);
    let long = match (h, m) { (0, m) => t!("{m} min"), (h, 0) => t!("{h} h"), (h, m) => t!("{h} h {m} min") };
    if d > 0 { t!("{long} ahead") } else { t!("{long} behind") }
}
pub fn here(at: i64) -> i32 { crate::format::local(at).offset().local_minus_utc() / 60 }

/// "Tue 09:00", or with the date when it is further away.
fn day(t: NaiveDateTime, today: NaiveDate) -> String { crate::format::write_there(t, if (0..7).contains(&(t.date() - today).num_days()) { crate::format::WEEKDAY_AND_TIME } else { crate::format::WEEKDAY_DAY_AND_TIME }) }
/// "Tue 09:00 in Singapore", "Mon 19:00 for you · they are 14 h ahead": as it is on that day, not today.
/// The third is the second in few words.
pub fn both(at: i64, z: &Zone, now: i64) -> (String, String, String) {
    let (mine, today) = (crate::format::local(at).naive_local(), crate::format::local(now).date_naive());
    let (there, here) = (z.offset(at), here(at));
    let (d, mine) = (difference(there, here), day(mine, today));
    let short = t!("{mine} for you · {d}");
    (t!("{} {}||time, place", day(z.clock(at), today), z.place()), if there == here { short.clone() } else { t!("{mine} for you · they are {d}") }, short)
}
/// Few are awake.
pub fn night(t: NaiveDateTime) -> bool {
    // So that a picture does not depend on when it was taken.
    #[cfg(debug_assertions)]
    if std::env::var_os("UGOT_TEST_NIGHT").is_some() { return true }
    !(7..22).contains(&t.hour())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part { Work, /// Awake, but not at work: early, late, or at the weekend.
    Off, Night }
/// What people do at that hour, as far as anybody can guess.
pub fn part(t: NaiveDateTime) -> Part { if night(t) { Part::Night } else if (9..18).contains(&t.hour()) && t.weekday().number_from_monday() < 6 { Part::Work } else { Part::Off } }

/// Someone's time zone, and how it is known: "as of their last mail, 3 Dec", or nothing when the user said so.
pub fn of(store: &ugot_core::Store, email: &str) -> Option<(Zone, Option<String>)> {
    if let Some(z) = store.zone_of(email).ok().filter(|z| !z.is_empty()).and_then(|z| Zone::by_id(&z)) { return Some((z, None)) }
    let (minutes, at) = store.offset_of(email).ok()??;
    Some((Zone::fixed(minutes)?, Some(t!("as of their last mail, {}", crate::format::short_date(at, ugot_core::now_ms())))))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn every_line_works() {
        for (all, _, id) in PLACES { assert!(Zone::by_id(id).is_some(), "{id}"); for n in all.split('|') { assert!(plain(n) == n && find(n).zones.iter().any(|z| z.id == *id), "{n}") } }
        for (all, _, ids) in WIDE { for n in all.split('|') { assert_eq!(find(n).zones.len(), ids.len(), "{n}") } }
    }
    #[test]
    fn the_difference_in_words() {
        assert_eq!([(480, -360), (-360, 60), (330, 0), (345, 330), (60, 60)].map(|(a, b)| difference(a, b)), ["14 h ahead", "7 h behind", "5 h 30 min ahead", "15 min ahead", "the same time"]);
        let now = 1_797_438_600_000;
        let (z, at) = (Zone::by_id("Asia/Singapore").unwrap(), now + 3 * 86_400_000);
        let (there, mine, _) = both(at, &z, now);
        assert!(there.ends_with(" in Singapore") && there.starts_with(&z.clock(at).format("%a %H:%M").to_string()));
        assert!(mine.contains(" for you · ") && mine.ends_with(&if here(at) == 480 { "the same time".to_string() } else { format!("they are {}", difference(480, here(at))) }));
        assert!(night(z.clock(1_797_438_600_000)) && !night(z.clock(1_797_438_600_000 + 10 * 3_600_000)));
    }
}
