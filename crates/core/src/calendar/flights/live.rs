//! What a data service says about a flight and an airport, in the words of no particular service.

use super::Flight;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status { #[default] Unknown, Expected, CheckIn, Boarding, GateClosed, Departed, Arrived, Delayed, Cancelled, Diverted }
impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Self::Unknown => t!("No news"), Self::Expected => t!("As planned||a flight"), Self::CheckIn => t!("Check-in is open"), Self::Boarding => t!("Boarding"), Self::GateClosed => t!("The gate is closed"),
            Self::Departed => t!("In the air"), Self::Arrived => t!("Landed"), Self::Delayed => t!("Delayed||a flight"), Self::Cancelled => t!("Cancelled||a flight"), Self::Diverted => t!("Goes to another airport"),
        }
    }
    pub fn over(self) -> bool { matches!(self, Self::Arrived | Self::Cancelled | Self::Diverted) }
}

/// One answer about one flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// As planned, with the airports, terminals, gates, desk and belt that the service knows.
    pub flight: Flight,
    pub status: Status,
    /// When it is expected to leave and to land by now, if the service says more than the plan.
    pub departs: Option<i64>, pub arrives: Option<i64>,
}
/// The last of them that a trip got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Live { pub seen: Seen, /// Who said so, and when Ugot asked.
    pub source: String, pub at: i64 }

/// How busy an airport is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Busy {
    pub airport: String, pub source: String, pub at: i64,
    /// At security.
    pub queues: Vec<Queue>,
    /// Delays and closures in the words of the source, which are not translated.
    pub notes: Vec<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue { pub name: String, pub terminal: String, pub minutes: i32, pub fast: bool }
impl Busy {
    /// The longest queue that the user may stand in, because nobody knows which one they take.
    pub fn minutes(&self, terminal: &str, fast: bool) -> Option<i32> {
        let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let there = |q: &&Queue| terminal.is_empty() || q.terminal.is_empty() || q.terminal.eq_ignore_ascii_case(terminal) || !digits(terminal).is_empty() && digits(terminal) == digits(&q.terminal);
        let of = |fast: bool| self.queues.iter().filter(|q| q.fast == fast).filter(there).map(|q| q.minutes.clamp(0, 600)).max();
        if fast { of(true).or_else(|| of(false)) } else { of(false) }
    }
}
