//! The clocks beside the hours: which ones, in what order, and what the user calls them. Kept once, for every calendar that
//! Ugot draws on this device.

use crate::{zones::Zone, Result, Store};
use std::collections::BTreeMap;

/// The ids of the zones, the nearest to the days first. Nothing stands for the one of this device.
const ZONES: &str = "calendar_zones";
/// What the user calls them, by id.
const NAMES: &str = "calendar_zone_names";
/// So many are kept. How many are drawn is a matter of room.
pub const MOST: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Clock { /// Called as it is to be shown.
    pub zone: Zone, /// The user's own name for it, if there is one.
    pub called: Option<String> }

/// All in order. The clock of this device is among them where the user has not taken it out.
pub fn all(s: &Store) -> Vec<Clock> {
    let ids: Vec<String> = s.setting(ZONES).ok().flatten().unwrap_or_default();
    let mut names: BTreeMap<String, String> = s.setting(NAMES).ok().flatten().unwrap_or_default();
    let here = Zone::here();
    let mut out: Vec<Clock> = vec![];
    for id in ids {
        let Some(mut zone) = (if id.is_empty() { Some(here.clone()) } else { Zone::by_id(&id) }) else { continue };
        if out.iter().any(|c| c.zone.id == zone.id) { continue }
        let called = names.remove(&id);
        if let Some(n) = &called { zone.name.clone_from(n) }
        out.push(Clock { zone, called });
    }
    out
}
/// Those besides the clock of this device.
pub fn beside(s: &Store) -> Vec<Clock> { let here = Zone::here().id; all(s).into_iter().filter(|c| c.zone.id != here).collect() }

/// Keeps those besides the one of this device, which stays where it is. A name that is empty or the usual one is none.
pub fn set_beside(s: &Store, clocks: &[(String, String)]) -> Result<()> {
    let (here, old) = (Zone::here().id, s.setting::<Vec<String>>(ZONES)?.unwrap_or_default());
    // On the Mac the days may go by another clock than its own.
    let own = |id: &String| id.is_empty() || *id == here;
    let at = old.iter().position(own).unwrap_or(0);
    let (mut ids, mut names): (Vec<String>, BTreeMap<String, String>) = (vec![], BTreeMap::new());
    for (id, name) in clocks {
        let Some(z) = Zone::by_id(id) else { continue };
        if own(id) || ids.contains(id) || ids.len() == MOST { continue }
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() && name != z.name { names.insert(id.clone(), name.chars().take(40).collect()); }
        ids.push(id.clone());
    }
    ids.insert(at.min(ids.len()), String::new());
    s.set_setting(ZONES, &ids)?;
    s.set_setting(NAMES, &names)?;
    s.emit(crate::Event::Changed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn zone(id: &str, name: &str) -> (String, String) { (id.into(), name.into()) }
    fn listed(s: &Store) -> Vec<String> { beside(s).into_iter().map(|c| c.zone.name).collect() }

    #[test]
    fn keeps_their_order_and_names() {
        let s = Store::open_in_memory().unwrap();
        assert!(all(&s).is_empty());
        let far = if Zone::here().id == "Asia/Tokyo" { "Asia/Seoul" } else { "Asia/Tokyo" };
        set_beside(&s, &[zone(far, " The  factory "), zone("Pacific/Auckland", "Auckland"), zone(far, "again"), zone("No/Such", "")]).unwrap();
        assert_eq!(listed(&s), ["The factory", "Auckland"]);
        assert_eq!(beside(&s).iter().map(|c| c.called.is_some()).collect::<Vec<_>>(), [true, false]);
        // As the Mac reads them.
        assert_eq!(s.setting::<Vec<String>>("calendar_zones").unwrap().unwrap(), ["", far, "Pacific/Auckland"]);
        set_beside(&s, &[zone("Pacific/Auckland", ""), zone(far, "")]).unwrap();
        assert_eq!(listed(&s), ["Auckland", Zone::by_id(far).unwrap().name.as_str()]);
        set_beside(&s, &[]).unwrap();
        assert!(beside(&s).is_empty() && all(&s).len() == 1);
    }
    /// The Mac's days go by Auckland, with its own clock beside it. That stays when a third is added.
    #[test]
    fn leaves_the_clock_of_the_days() {
        let s = Store::open_in_memory().unwrap();
        s.set_setting("calendar_zones", &["Pacific/Auckland", ""]).unwrap();
        set_beside(&s, &[zone("Pacific/Auckland", ""), zone("Asia/Kathmandu", "")]).unwrap();
        assert_eq!(s.setting::<Vec<String>>("calendar_zones").unwrap().unwrap(), ["Pacific/Auckland", "", "Asia/Kathmandu"]);
    }
}
