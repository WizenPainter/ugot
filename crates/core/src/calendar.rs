//! Calendars and what is in them. Times are milliseconds since 1970, like everywhere in Ugot; the zone an event
//! was made in is kept beside them, because a weekly meeting stays at nine when the clocks change.

use serde::{Deserialize, Serialize};

pub mod changes;
pub mod clocks;
pub mod days;
pub mod demo;
pub mod edit;
pub mod habits;
pub mod export;
pub mod flights;
pub mod ics;
pub mod invitations;
pub mod known;
pub mod meetings;
pub mod pattern;
pub mod repeats;
pub mod store;
pub mod sync;
pub mod typed;
pub mod usual;
pub mod words;
pub mod zones;

pub use export::{Export, Exported};
pub use invitations::{is_invitation, Invitation, InvitationState};
pub use store::{Alert, EventUndo, Imported};

/// Where a calendar comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Only here, or read from a file.
    Ugot,
    /// The calendars macOS already has, whichever service they belong to.
    System,
    Google, Microsoft, CalDav,
    /// A link to an .ics file that is fetched again from time to time. Never written.
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: i64,
    pub origin: Origin,
    /// The [`sync::Source`] it comes from. `None` for Ugot's own.
    #[serde(default)] pub source_id: Option<i64>,
    /// The mail account it belongs to, if it came with one.
    pub account_id: Option<i64>,
    /// What the service calls it.
    pub remote_id: String,
    pub name: String,
    /// 0xRRGGBB.
    pub color: u32,
    pub writable: bool,
    pub shown: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer { Waiting, Yes, Maybe, No }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guest { pub email: String, pub name: String, pub answer: Answer, pub organizer: bool }

/// What the user writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDraft {
    pub calendar_id: i64,
    pub title: String,
    /// For a whole day: midnight UTC of the first day, and of the day after the last.
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// Such as "America/Mexico_City".
    pub zone: String,
    pub place: String,
    pub notes: String,
    /// An RRULE without its name, such as "FREQ=WEEKLY;BYDAY=MO". Empty when it happens once.
    pub repeats: String,
    pub guests: Vec<Guest>,
    /// Minutes before the start.
    pub alerts: Vec<i32>,
    /// Others see the time as free.
    pub free: bool,
    /// The clock of the end, where it is not that of the start, as of a flight. Otherwise empty.
    #[serde(default, skip_serializing_if = "String::is_empty")] pub end_zone: String,
    /// Those who may look at the calendar only see that there is something.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub private: bool,
    /// 0xRRGGBB, where it is not that of its calendar.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub color: Option<u32>,
}

/// One block on the calendar: an event, or one of the times that a repeating event happens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub event_id: i64,
    /// The start the rule gave this one, which names it even after it was moved. Equals `start` for a single event.
    pub original_start: i64,
    /// With `start` and `end` of this one.
    pub event: EventDraft,
    /// The user's own answer, when somebody else invited them.
    pub answer: Option<Answer>,
    pub cancelled: bool,
    /// To join the call, if the event has a link for that.
    pub join: Option<String>,
    /// A change that the service does not have yet.
    pub pending: bool,
}

/// Which of a repeating event a change is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope { This, Following, All }

/// Mail and tasks that have a time, so that the calendar can show them beside the events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    /// Goes out then.
    Mail { outbox_id: i64, at: i64, subject: String, to: Vec<String> },
    /// Comes back to the inbox then.
    Snoozed { thread_id: i64, at: i64, subject: String },
    /// Comes back then if nobody has answered.
    Reminder { thread_id: Option<i64>, at: i64, subject: String },
}

/* What the store offers to the view (for flights see flights.rs):

    calendars() -> Result<Vec<Calendar>>
    show_calendar(id, bool) -> Result<()>
    occurrences(from, to) -> Result<Vec<Occurrence>>        shown calendars only, sorted by start, repeats already worked out
    planned(from, to) -> Result<Vec<Planned>>
    add_event(&EventDraft) -> Result<i64>
    change_event(id, original_start, Scope, &EventDraft) -> Result<EventUndo>
    remove_event(id, original_start, Scope) -> Result<EventUndo>
    undo_event(EventUndo) -> Result<()>
    find_events(text, limit) -> Result<Vec<Occurrence>>
    import_ics(name, &str) -> Result<Imported>              Imported { calendar_id, added, skipped }
    export_calendar(id, &Export) -> Result<Exported>        a file for somebody else, without alerts, notes, guests and private events unless chosen
    mail_calendar(id, &Export, account_id) -> Result<Draft> the same as a mail that the user addresses and sends
    guests_ready(id) -> Result<Vec<Guest>>                  whom an invitation or a change would be mailed to; nothing leaves before the user's click
   Every change emits Event::Changed.

   Nobody is ever mailed by the functions above. When the user has pressed the button that says that the guests will be mailed:

    guest_mail(calendar_id, Option<event_id>) -> Result<GuestMail>      who can do it, asked before that button is shown
    add_event_and_tell(&EventDraft) -> Result<i64>
    change_event_and_tell(id, original_start, Scope, &EventDraft) -> Result<EventUndo>
    remove_event_and_tell(id, original_start, Scope) -> Result<EventUndo>
    undo_event_and_tell(EventUndo) -> Result<()>            the guests hear that it is as before
    undo_tells(&EventUndo) -> Result<bool>                  whether only that one can take it back; undo_event refuses then
   These are for GuestMail::Service and Always and fail for Ugot, where the mail is a draft of the user's own instead.
   With Always the functions without "tell" fail before anything is changed. Never both a draft and these: guests would hear twice.

   Invitations in mail:

    invitation(message_id) -> Result<Option<Invitation>>                what the mail says, and what can be done with it
    answer_invitation(message_id, Answer, Option<calendar_id>) -> Result<(Draft, EventUndo)>    the draft is the answer; queue it, the press was the consent
    take_invitation(message_id, Option<calendar_id>) -> Result<EventUndo>   without an answer: add, change, cancel, note a guest's answer
    event_invitation(event_id, Option<original_start>) -> Result<Invitation>    the mail behind an event, or an error that says why there is none
    answer_event(event_id, Option<original_start>, Answer) -> Result<(Draft, EventUndo)>    the same as answer_invitation, from the calendar
    invite_guests(event_id) -> Result<Option<Draft>>                    for GuestMail::Ugot: to show or to queue after the user's click
    news_for_guests(&EventUndo) -> Result<Vec<Draft>>                   the same after a change or removal
   Who else may see a calendar is in the mail engine alone, see ugot_mail::calendar::share.

   All that name a message, and answer_event, are in the mail engine too, where they look at the server first.

   Online meetings, see meetings.rs. `online`: Some(true) for one of the calendar's own service, Some(false) to take it off:

    add_event_online(&EventDraft, tell, online) -> Result<i64>
    change_event_online(id, original_start, Scope, &EventDraft, tell, online) -> Result<EventUndo>
    meeting(&Occurrence) -> Result<Meeting>

   No AI model and no AI app may call them, see crates/ai/tests/safety.rs. */

/// How the guests of an event can hear about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestMail {
    /// Ugot prepares a mail that the user sends.
    Ugot,
    /// The service mails them and keeps track of the answers, if the user wants that.
    Service,
    /// The service already has the guests and mails them with every change, whether anybody wants that or not. The user has to
    /// know before, so such a change goes only through the functions that end in `_and_tell`.
    Always,
}

/// All that is kept of an event, or of one changed time of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub draft: EventDraft,
    /// Starts beside those of the rule, and starts of the rule that are left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub more: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub without: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub join: Option<String>,
    /// Which of the guests the user is, where the service said so.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub me: Option<String>,
    /// Goes up with every change that the guests have to know about, and when the last one was made.
    #[serde(default)] pub sequence: i64,
    #[serde(default)] pub changed: i64,
    #[serde(default)] pub cancelled: bool,
    /// The service does not know about the guests, because it would mail them by itself.
    #[serde(default)] pub guests_here: bool,
    /// The service knows them, and mails them as soon as something changes.
    #[serde(default)] pub served: bool,
    /// Somebody calls this together whom the file names in a way that is no mail address. It is not the user as far as Ugot can tell, and
    /// what the file says about its guests stays as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub host_hidden: bool,
    /// What the service still has to do about the online meeting. It says nothing about one that is there.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub online: Option<meetings::Online>,
    /// While a change waits: what the user left as the service has it. Never said to the service.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub kept: Vec<known::Field>,
    /// What nobody has said yet, because it was read by a version that did not look at it. What stands here is a guess, and is never sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub unknown: Vec<known::Field>,
}
impl Entry {
    pub fn new(draft: EventDraft) -> Self { Self { draft, more: vec![], without: vec![], join: None, me: None, sequence: 0, changed: 0, cancelled: false, guests_here: false, served: false, host_hidden: false, online: None, kept: vec![], unknown: vec![] } }
}
/// One time of a repeating event that is not as the rule has it. Cancelled, it does not happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved { pub original_start: i64, pub entry: Entry }
/// An event as a file or a server has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found { pub uid: String, pub entry: Entry, pub times: Vec<Moved> }

impl Origin {
    pub const ALL: [Origin; 6] = [Origin::Ugot, Origin::System, Origin::Google, Origin::Microsoft, Origin::CalDav, Origin::Link];
    pub fn as_str(self) -> &'static str { match self { Origin::Ugot => "ugot", Origin::System => "system", Origin::Google => "google", Origin::Microsoft => "microsoft", Origin::CalDav => "caldav", Origin::Link => "link" } }
}
impl rusqlite::ToSql for Origin { fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> { Ok(self.as_str().into()) } }
impl rusqlite::types::FromSql for Origin {
    fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> { let s = v.as_str()?; Origin::ALL.into_iter().find(|o| o.as_str() == s).ok_or(rusqlite::types::FromSqlError::InvalidType) }
}
