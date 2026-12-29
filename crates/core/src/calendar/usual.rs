//! The alerts that a new event in a calendar has from the beginning.

use crate::{Result, Store};
use std::collections::BTreeMap;

/// For each calendar those of an event with a time and those of a whole day, in minutes before it.
pub(super) const USUAL: &str = "calendar_usual_alerts";
type All = BTreeMap<i64, [Vec<i32>; 2]>;

pub fn alerts(s: &Store, calendar: i64, all_day: bool) -> Vec<i32> { pick(s.setting(USUAL).ok().flatten(), calendar, all_day) }
/// The same out of the setting as it is stored.
pub(super) fn of(setting: Option<&str>, calendar: i64, all_day: bool) -> Vec<i32> { pick(setting.and_then(|s| serde_json::from_str(s).ok()), calendar, all_day) }
fn pick(all: Option<All>, calendar: i64, all_day: bool) -> Vec<i32> { all.and_then(|mut a| a.remove(&calendar)).map(|[timed, whole]| if all_day { whole } else { timed }).unwrap_or_default() }
pub fn set_alerts(s: &Store, calendar: i64, all_day: bool, alerts: &[i32]) -> Result<()> {
    let mut all: All = s.setting(USUAL)?.unwrap_or_default();
    let mut a = alerts.to_vec();
    a.sort_unstable(); a.dedup();
    all.entry(calendar).or_default()[usize::from(all_day)] = a;
    all.retain(|_, v| v.iter().any(|x| !x.is_empty()));
    s.set_setting(USUAL, &all)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_calendar_has_its_own() {
        let s = Store::open_in_memory().unwrap();
        assert!(alerts(&s, 1, false).is_empty());
        set_alerts(&s, 1, false, &[30, 10, 10]).unwrap();
        set_alerts(&s, 2, true, &[-540]).unwrap();
        assert_eq!([alerts(&s, 1, false), alerts(&s, 1, true), alerts(&s, 2, true), alerts(&s, 2, false)], [vec![10, 30], vec![], vec![-540], vec![]]);
        set_alerts(&s, 1, false, &[]).unwrap();
        assert!(alerts(&s, 1, false).is_empty() && alerts(&s, 2, true) == [-540]);
    }
}
