//! Jitsi: a room is only a name in a link, so nothing has to be made. Whoever opens it first has to sign in there.
use super::{Service, Way};
pub const JITSI: Service = Service { id: "jitsi", name: "Jitsi", way: Way::Link(|| Ok(format!("https://meet.jit.si/Ugot-{}", crate::calendar::store::random_id()?))), note: || t!("You open the room and sign in there with Google, GitHub or Facebook. Guests need no account.") };
