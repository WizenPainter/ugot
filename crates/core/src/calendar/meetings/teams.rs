//! Microsoft Teams: Microsoft makes the meeting together with the event, for accounts of work or school, and never takes it off again.
use super::{Service, Way};
use crate::calendar::Origin;
pub const TEAMS: Service = Service { id: "teams", name: "Microsoft Teams", way: Way::Calendar { origin: Origin::Microsoft, stays: true }, note: || t!("Needs an account of work or school. It can only be taken off by deleting the event.") };
