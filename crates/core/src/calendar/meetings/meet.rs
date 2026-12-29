//! Google Meet: Google makes the meeting together with the event. Changes and deletions of the event take it along.
use super::{Service, Way};
use crate::calendar::Origin;
pub const MEET: Service = Service { id: "meet", name: "Google Meet", way: Way::Calendar { origin: Origin::Google, stays: false }, note: || "" };
