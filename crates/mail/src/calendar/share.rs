//! Who else may see a calendar.
//!
//! Everything here happens because the user pressed something, once. Nothing is kept to be done later: the sync, undo and a retry know
//! nothing of it, and no AI may call it (crates/ai/tests/safety.rs). Every step first looks who has access now, and afterwards whether
//! the service did what was asked.
//!
//! What the window calls, all of it on [`Engine`]:
//!
//! ```text
//! sharing(calendar_id) -> Shareable                       what can be done with this calendar, and who has access
//! begin_sharing_oauth(calendar_id) -> SharingFlow         only for Shareable::Ask
//! share_calendar(calendar_id, email, Right, mail) -> Sharing
//! change_share(calendar_id, Person, Right, mail) -> Sharing
//! end_share(calendar_id, Person, mail) -> Sharing
//! set_calendar_link(calendar_id, Option<Right>) -> Sharing a public or secret address, `None` takes it away
//! shared_with_me(source_id) -> Offers                     what others offer the user
//! answer_share(source_id, Offer, bool) -> ()
//! ```
//!
//! `mail`: the user was told that this may mail the person, and wants it. See [`Mails`]. A calendar of any kind can also be given away as
//! a file: `Store::export_calendar` and `Store::mail_calendar`.

mod dav;
mod demo;
mod google;
mod graph;

pub use demo::Demo;
use super::{caldav::CalDav, google::Google, graph::Graph};
use crate::{oauth::same_google, Engine, Error, Result, Shared};
use std::{future::Future, sync::Arc};
use ugot_core::{actions::valid_email, calendar::{sync::Source, Calendar, Origin}};

/// What somebody may do. Ugot offers the first four; which of them a service knows is in [`Sharing::roles`] and [`Person::roles`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    /// When the user is busy, and nothing else.
    Busy,
    /// Also titles and places. Only at Microsoft.
    Titles,
    /// Everything, but private events only as busy.
    See,
    /// The same, and add, change and delete events. At Google and Microsoft private events stay hidden.
    Change,
    /// Nothing. Only for a company at Microsoft, which stays in the list.
    None,
    /// Also decide who has access. Never offered, only shown.
    Manage,
    /// Something that Ugot has no word for, such as a delegate at Microsoft. Only shown.
    Other,
}
impl Right {
    /// For a menu, in the user's language.
    pub fn label(self) -> String {
        match self { Right::Busy => t!("See only when I am busy"), Right::Titles => t!("See titles and places"), Right::See => t!("See everything"), Right::Change => t!("Change events"), Right::None => t!("No access"), Right::Manage => t!("Change events and access"), Right::Other => t!("Special access") }.into()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who { Person, Group, /// Everybody in the user's company.
    Organization }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joined { Yes, Waiting, No, /// Most services do not say.
    Unknown }
/// Somebody with access. Give it back as it is: a step fails when it is not true any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub(crate) id: String,
    pub(crate) etag: String,
    /// May be empty, then there is a name.
    pub email: String,
    pub name: String,
    pub who: Who,
    pub role: Right,
    /// What it can be changed to. Empty when it cannot.
    pub roles: Vec<Right>,
    /// Whether access can be taken away.
    pub removable: bool,
    pub joined: Joined,
}
/// Whether the service mails the person by itself. To be said before the user presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mails {
    /// As the user wants: show a box to tick, and give it as `mail`.
    Choice,
    /// It may, and Ugot can neither prevent it nor find out. Say so, and give `mail: true` when the user goes on. With `false` nothing is done.
    Maybe,
    Never,
}
/// An address under which anybody can read the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// What everybody with the address sees. `None` when there is none now, which is only so where it is `sure`.
    pub role: Option<Right>,
    /// For the clipboard. Empty when there is none, or when it cannot be shown: then `why` says the reason.
    pub address: String,
    pub why: String,
    /// The service did say whether there is one. Otherwise `why` says that it did not, and it can only be taken away.
    pub sure: bool,
    pub roles: Vec<Right>,
    /// The calendar becomes public, so it can be found and its address can be guessed. Otherwise only who has the address gets in. Taken
    /// away and made anew, such a secret address is another one.
    pub public: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sharing {
    pub people: Vec<Person>,
    /// What can be given to somebody new.
    pub roles: Vec<Right>,
    /// For somebody new, and when a role changes.
    pub mails: Mails,
    /// When access is taken away.
    pub mails_off: Mails,
    /// `None` when the service has none, or does not tell Ugot about it. Then nobody may take the calendar for not public.
    pub link: Option<Link>,
    /// Where the provider has the same and more, such as a secret address. May be empty.
    pub page: String,
}
/// The one answer for a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shareable {
    Here(Sharing),
    /// The service wants another permission first: say `why`, and let a click lead to [`Engine::begin_sharing_oauth`].
    Ask { why: String },
    /// Only in the provider's own settings.
    Elsewhere { why: String, page: String },
    No { why: String },
}
/// A calendar that somebody offers to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer { pub(crate) id: String, pub(crate) uid: String, pub(crate) host: String, pub(crate) me: String, /// Who offers it: a name or a mail address.
    pub from: String, pub title: String, pub role: Right }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offers { pub list: Vec<Offer>,
    /// How calendars that others share get here otherwise.
    pub how: String }

pub(crate) enum Step { Add { email: String, role: Right }, Change { seen: Person, role: Right }, End { seen: Person }, Link(Option<Right>) }
/// Somebody to add, as the service calls them. An empty `id`: by the mail address.
pub(crate) struct To { pub id: String, pub email: String }

/// One service, for one calendar.
pub(crate) trait Shares: Sync {
    fn look(&self) -> impl Future<Output = Result<Shareable>> + Send;
    fn find(&self, email: &str, _now: &Sharing) -> impl Future<Output = Result<To>> + Send { async move { Ok(To { id: String::new(), email: email.into() }) } }
    fn add(&self, to: &To, role: Right, mail: bool) -> impl Future<Output = Result<()>> + Send;
    fn change(&self, p: &Person, role: Right, mail: bool) -> impl Future<Output = Result<()>> + Send;
    fn end(&self, p: &Person) -> impl Future<Output = Result<()>> + Send;
    fn link(&self, now: &Link, role: Option<Right>) -> impl Future<Output = Result<()>> + Send;
}

fn moved(p: &Person) -> Error { Error::Invalid(t!("The access of {} was changed somewhere else in the meantime. Look at it again.", p.label())) }
pub(crate) fn clash() -> Error { Error::Invalid(t!("The access was changed somewhere else in the meantime. Look at it again.").into()) }
impl Person { /// The name, or the address.
    pub fn label(&self) -> &str { if self.name.is_empty() { &self.email } else { &self.name } } }

async fn here(s: &impl Shares) -> Result<Sharing> {
    match s.look().await? {
        Shareable::Here(x) => Ok(x),
        Shareable::Ask { why } | Shareable::Elsewhere { why, .. } | Shareable::No { why } => Err(Error::Invalid(why)),
    }
}
/// Looks, does it once, and looks again.
async fn carry_out(s: &impl Shares, step: &Step, mail: bool) -> Result<Sharing> {
    let now = here(s).await?;
    let mails = if matches!(step, Step::End { .. }) { now.mails_off } else { now.mails };
    let agreed = || if mails == Mails::Maybe && !mail { Err(Error::Invalid(t!("The service may mail this person by itself. Nothing was changed, because you have not agreed to that.").into())) } else { Ok(()) };
    let same = |a: &Person, id: &str, email: &str| if id.is_empty() { !a.email.is_empty() && same_google(&a.email, email) } else { a.id == id };
    let mut who = To { id: String::new(), email: String::new() };
    let done = match step {
        Step::Add { email, role } => {
            if !now.roles.contains(role) { return Err(Error::Invalid(t!("This service cannot give that access").into())) }
            agreed()?;
            who = s.find(email, &now).await?;
            // Asked for a second time it must neither widen nor narrow what there is.
            if let Some(p) = now.people.iter().find(|p| same(p, &who.id, &who.email)) {
                return if p.role == *role { Ok(now) } else { Err(Error::Invalid(t!("{} has access already: {}. Change it in the list.", p.label(), p.role.label()))) }
            }
            s.add(&who, *role, mail).await
        }
        Step::Change { seen, role } => {
            let p = now.people.iter().find(|p| p.id == seen.id).ok_or_else(|| moved(seen))?;
            if p.role == *role { return Ok(now) }
            if p.role != seen.role { return Err(moved(seen)) }
            if !p.roles.contains(role) { return Err(Error::Invalid(t!("This service cannot give that access").into())) }
            agreed()?;
            s.change(p, *role, mail).await
        }
        Step::End { seen } => {
            let Some(p) = now.people.iter().find(|p| p.id == seen.id) else { return Ok(now) };
            if !p.removable { return Err(Error::Invalid(t!("This access cannot be taken away").into())) }
            agreed()?;
            s.end(p).await
        }
        Step::Link(role) => {
            let l = now.link.as_ref().ok_or_else(|| Error::Invalid(t!("This service has no address for a calendar that Ugot could make").into()))?;
            // What was believed before does not count when it is to be taken away: the service is asked in any case.
            if role.is_some() && l.sure && l.role == *role { return Ok(now) }
            if role.is_some_and(|r| !l.roles.contains(&r)) { return Err(Error::Invalid(t!("This service cannot give that access").into())) }
            s.link(l, *role).await
        }
    };
    // Turned away at the door: it was not done, and may be tried with a new token.
    if let Err(e @ Error::SignIn(_)) = done { return Err(e) }
    let after = match here(s).await {
        Ok(a) => a,
        Err(_) => return Err(Error::Network(t!("Ugot cannot tell whether this arrived. Look at the list again before you repeat it.").into())),
    };
    let new = || after.people.iter().find(|p| !now.people.iter().any(|o| o.id == p.id));
    let (fine, is) = match step {
        // The service may know the person under another address than the one that was typed.
        Step::Add { role, .. } => { let p = after.people.iter().find(|p| same(p, &who.id, &who.email)).or_else(new); (p.is_some_and(|p| p.role == *role), p) }
        Step::Change { seen, role } => { let p = after.people.iter().find(|p| p.id == seen.id); (p.is_some_and(|p| p.role == *role), p) }
        Step::End { seen } => { let p = after.people.iter().find(|p| p.id == seen.id); (p.is_none_or(|p| p.role != seen.role && !p.removable), p) }
        Step::Link(role) => (after.link.as_ref().is_some_and(|l| l.sure && l.role == *role), None),
    };
    // Also when the answer got lost on the way.
    if fine { return Ok(after) }
    done?;
    if matches!(step, Step::Link(_)) && after.link.as_ref().is_none_or(|l| !l.sure) { return Err(Error::Server(untold())) }
    // Somebody who is there under another name.
    let is = is.or_else(|| after.people.iter().find(|p| now.people.iter().any(|o| o.id == p.id && o.role != p.role)));
    Err(Error::Server(match is { Some(p) => t!("The service did something else than was asked. {} has this access now: {}.", p.label(), p.role.label()), None => t!("The service said yes, but nothing has changed there").into() }))
}

fn untold() -> String { t!("The server does not say whether this calendar can be read by everybody with an address. Look at it on the page of the server.").into() }
const SETTINGS: &str = "https://calendar.google.com/calendar/r/settings";
fn on_this_computer() -> String { t!("This calendar is only on this computer, so nobody else can look into it. Send it as a file instead.").into() }
fn not_yours() -> Shareable { Shareable::No { why: t!("Only whoever owns this calendar can share it").into() } }

impl Shared {
    fn shared_calendar(&self, id: i64) -> Result<(Calendar, Option<Source>)> {
        let k = self.store.calendars()?.into_iter().find(|c| c.id == id).ok_or_else(|| Error::Invalid(t!("This calendar is gone").into()))?;
        let s = k.source_id.map(|s| self.store.calendar_source(s)).transpose()?.flatten();
        Ok((k, s))
    }
    /// Looks, or does one step.
    async fn share(&self, calendar_id: i64, step: Option<(Step, bool)>) -> Result<Shareable> {
        let (k, source) = self.shared_calendar(calendar_id)?;
        let answer = |a: Shareable| match (step.is_some(), &a) { (true, Shareable::No { why } | Shareable::Elsewhere { why, .. } | Shareable::Ask { why }) => Err(Error::Invalid(why.clone())), _ => Ok(a) };
        async fn go(s: impl Shares, step: &Option<(Step, bool)>) -> Result<Shareable> { match step { None => s.look().await, Some((step, mail)) => carry_out(&s, step, *mail).await.map(Shareable::Here) } }
        let Some(s) = source else { return answer(Shareable::No { why: on_this_computer() }) };
        match s.origin {
            Origin::Ugot => answer(Shareable::No { why: on_this_computer() }),
            Origin::Link => answer(Shareable::No { why: t!("You only read this calendar. Whoever gave you its address can share it.").into() }),
            Origin::System => answer(Shareable::Elsewhere { why: t!("macOS lets no app share its calendars. Do it in the Calendar app of this Mac, or for iCloud on this page.").into(), page: dav::ICLOUD.into() }),
            Origin::CalDav => {
                if let Some(a) = dav::elsewhere(&s.address) { return answer(a) }
                let password = self.secret_of(&s)?;
                go(dav::Dav::new(CalDav::new(&s.address, &s.username, &password).await?, &k.remote_id)?, &step).await
            }
            Origin::Google if !self.config.google_sharing => answer(Shareable::Elsewhere { why: t!("This version of Ugot cannot share calendars of Google yet. Google can, in its settings.").into(), page: SETTINGS.into() }),
            Origin::Google | Origin::Microsoft => {
                for renew in [false, true] {
                    let token = self.tokens.calendar_access(self, &s, renew).await?;
                    let r = if s.origin == Origin::Google {
                        let more = self.tokens.sharing_access(self, &s, renew).await?.map(|t| Google::new(&self.services.google_calendar, &t)).transpose()?;
                        go(google::Shares { list: Google::new(&self.services.google_calendar, &token)?, more, id: k.remote_id.clone(), me: s.username.clone() }, &step).await
                    } else { go(graph::Shares { graph: Graph::new(&self.services.graph_calendar, &token, &s.username)?, id: k.remote_id.clone(), me: s.username.clone() }, &step).await };
                    match r { Err(Error::SignIn(_)) if !renew => {} r => return r }
                }
                Err(Error::SignIn(t!("The sign-in for this calendar is missing. Connect it again.").into()))
            }
        }
    }
    async fn dav_of(&self, source_id: i64) -> Result<Result<CalDav, String>> {
        let s = self.store.calendar_source(source_id)?.ok_or_else(|| Error::Invalid(t!("These calendars are gone").into()))?;
        let how = match s.origin {
            Origin::Google => t!("Google mails you a link. Open it and add the calendar there, and it is here after the next look."),
            Origin::Microsoft => t!("Microsoft mails you an invitation. Accept it in Outlook, and the calendar is here after the next look."),
            Origin::System => t!("Accept it in the Calendar app of this Mac, and it is here at once."),
            Origin::Ugot | Origin::Link => t!("Add a calendar that somebody shares by its address."),
            Origin::CalDav => match dav::elsewhere(&s.address) {
                Some(_) => t!("Accept it where your provider shows it, and the calendar is here after the next look."),
                None => { let password = self.secret_of(&s)?; return Ok(Ok(CalDav::new(&s.address, &s.username, &password).await?)) }
            },
        };
        Ok(Err(how.into()))
    }
}

/// A sign-in in progress that asks Google for the permission to share, and for nothing else. Dropping it cancels.
pub struct SharingFlow { /// To open in the browser.
    pub url: String, task: crate::Task<Shareable> }
impl SharingFlow { /// What can be done now.
    pub async fn finish(self) -> Result<Shareable> { self.task.await } }

impl Engine {
    /// One step, to the end even if nobody waits for it any more, and never two at once in the same place.
    async fn share_step(&self, calendar_id: i64, step: Step, mail: bool) -> Result<Sharing> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let turn = shared.sharing_turn(&shared.shared_calendar(calendar_id)?.0);
            let _inside = turn.lock().await;
            match shared.share(calendar_id, Some((step, mail))).await? { Shareable::Here(s) => Ok(s), _ => Err(clash()) }
        }).await
    }
    /// What can be done with this calendar, and who has access. Asks the service and changes nothing.
    pub async fn sharing(&self, calendar_id: i64) -> Result<Shareable> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { shared.share(calendar_id, None).await }).await
    }
    /// Lets somebody in. Whoever has access already keeps what they have, and the error says so.
    pub async fn share_calendar(&self, calendar_id: i64, email: String, role: Right, mail: bool) -> Result<Sharing> {
        let email = email.trim().to_lowercase();
        if !valid_email(&email) { return Err(Error::Invalid(t!("That is not a mail address").into())) }
        self.share_step(calendar_id, Step::Add { email, role }, mail).await
    }
    pub async fn change_share(&self, calendar_id: i64, person: Person, role: Right, mail: bool) -> Result<Sharing> { self.share_step(calendar_id, Step::Change { seen: person, role }, mail).await }
    /// Takes the access away.
    pub async fn end_share(&self, calendar_id: i64, person: Person, mail: bool) -> Result<Sharing> { self.share_step(calendar_id, Step::End { seen: person }, mail).await }
    /// Makes the address of [`Sharing::link`], changes what it shows, or with `None` takes it away.
    pub async fn set_calendar_link(&self, calendar_id: i64, role: Option<Right>) -> Result<Sharing> { self.share_step(calendar_id, Step::Link(role), false).await }

    /// For [`Shareable::Ask`], after the user pressed the button.
    pub fn begin_sharing_oauth(&self, calendar_id: i64) -> Result<SharingFlow> {
        let shared = self.inner.shared.clone();
        let s = shared.shared_calendar(calendar_id)?.1.filter(|s| s.origin == Origin::Google && shared.config.google_sharing).ok_or_else(|| Error::Invalid(t!("This calendar needs no other permission").into()))?;
        let pending = shared.tokens.begin_sharing(&s.username)?;
        let url = pending.url.clone();
        let task = self.spawn(async move {
            let (kept, who) = shared.tokens.finish_sharing(pending).await?;
            if !who.iter().any(|w| same_google(w, &s.username)) { return Err(Error::Invalid(t!("You signed in as {}, but this account is {}. Choose that one in the browser.", who.first().map_or("?", |w| w), s.username))) }
            // It may have been removed or connected anew while the browser was open.
            let s = shared.store.calendar_source(s.id)?.ok_or_else(|| Error::Invalid(t!("These calendars are gone").into()))?;
            let text = serde_json::to_string(&kept).map_err(|e| Error::Invalid(e.to_string()))?;
            tokio::task::block_in_place(|| shared.secrets.set(&s.sharing_key(), &text))?;
            shared.tokens.forget_calendar(s.id);
            shared.share(calendar_id, None).await
        });
        Ok(SharingFlow { url, task })
    }

    /// Calendars that others offer the user there, and how they get here otherwise.
    pub async fn shared_with_me(&self, source_id: i64) -> Result<Offers> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { match shared.dav_of(source_id).await? { Ok(d) => dav::offers(&d).await, Err(how) => Ok(Offers { list: vec![], how }) } }).await
    }
    /// Takes the calendar, or declines it. Whoever offered it hears the answer from the server.
    pub async fn answer_share(&self, source_id: i64, offer: Offer, yes: bool) -> Result<()> {
        let shared: Arc<Shared> = self.inner.shared.clone();
        self.keep_on(async move {
            match shared.dav_of(source_id).await? { Ok(d) => dav::answer(&d, &offer, yes).await?, Err(how) => return Err(Error::Invalid(how)) }
            shared.calendars.notify_one();
            Ok(())
        }).await
    }
}
