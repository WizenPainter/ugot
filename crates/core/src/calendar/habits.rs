//! How the user likes the calendar to be, the same in every place that shows or reads one.

use super::typed;
use crate::{Result, Store};
use serde::{Deserialize, Serialize};
use std::sync::RwLock;

const KEY: &str = "calendar_habits";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Habits {
    /// The day weeks begin with, from Monday, 0. Otherwise as where the user lives.
    pub first: Option<u8>,
    pub week_numbers: bool,
    /// From when until when the user works, in minutes of the day.
    pub work: Option<(i32, i32)>,
    /// Minutes that an event takes when nobody says how long.
    pub length: i32,
    /// Where new events go. Otherwise the first calendar that can be written.
    pub calendar: Option<i64>,
    /// Events the user has said no to are shown too.
    pub declined: bool,
}
impl Default for Habits { fn default() -> Self { USUAL } }
const USUAL: Habits = Habits { first: None, week_numbers: false, work: None, length: typed::USUAL, calendar: None, declined: false };
static NOW: RwLock<Habits> = RwLock::new(USUAL);

/// Those in use.
pub fn now() -> Habits { *NOW.read().unwrap_or_else(|e| e.into_inner()) }

impl Habits {
    pub fn read(s: &Store) -> Self {
        let h: Self = s.setting(KEY).ok().flatten().unwrap_or_default();
        Self { first: h.first.filter(|d| *d < 7), work: h.work.filter(|(a, b)| 0 <= *a && a < b && *b <= 1440), length: h.length.clamp(5, 1440), ..h }
    }
    pub fn save(&self, s: &Store) -> Result<()> { s.set_setting(KEY, self) }
    /// From now on they hold everywhere.
    pub fn hold(self) { *NOW.write().unwrap_or_else(|e| e.into_inner()) = self }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_makes_no_sense_is_left_out() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(Habits::read(&s), USUAL);
        let h = Habits { first: Some(5), work: Some((420, 960)), length: 25, week_numbers: true, calendar: Some(3), declined: true };
        h.save(&s).unwrap();
        assert_eq!(Habits::read(&s), h);
        Habits { first: Some(7), work: Some((960, 420)), length: 0, ..h }.save(&s).unwrap();
        assert_eq!(Habits::read(&s), Habits { first: None, work: None, length: 5, ..h });
        // From a version that knows less.
        s.set_setting(KEY, &serde_json::json!({ "week_numbers": true })).unwrap();
        assert_eq!(Habits::read(&s), Habits { week_numbers: true, ..USUAL });
    }
}
