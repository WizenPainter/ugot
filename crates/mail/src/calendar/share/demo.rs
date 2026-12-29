//! Made-up people with access, for `ugot --demo` and the window test: the same steps as with a real service, and nothing leaves this computer.

use super::*;
use std::sync::Mutex;

/// `how`: what the service is like. Empty for one that asks whether to mail, or `maybe`, `never`, `ask`, `elsewhere`, `fails`, `offers`, `public`, `untold`.
pub struct Demo { how: String, /// Who has access, what others offer, and whether Ugot may look.
    now: Mutex<(Sharing, Vec<Offer>, bool)> }

fn person(id: &str, name: &str, email: &str, who: Who, role: Right, roles: &[Right], joined: Joined) -> Person { Person { id: id.into(), etag: String::new(), email: email.into(), name: name.into(), who, role, roles: roles.into(), removable: role != Right::Manage, joined } }
impl Demo {
    pub fn new(how: String) -> Arc<Self> {
        let roles = if how == "never" { vec![Right::See, Right::Change] } else { vec![Right::Busy, Right::See, Right::Change] };
        let mails = match how.as_str() { "maybe" => Mails::Maybe, "never" => Mails::Never, _ => Mails::Choice };
        let link = match how.as_str() { "maybe" => None, "public" | "untold" => Some(Link { role: (how == "public").then_some(Right::See), address: String::new(), why: if how == "public" { t!("The server gives an address without https://, where others on the way could read along. So it is not shown here.").into() } else { untold() }, sure: how == "public", roles: vec![Right::See], public: false }), "never" => Some(Link { role: Some(Right::See), address: "https://calendar.example/public/3f9a1c77d2".into(), why: String::new(), sure: true, roles: vec![Right::See], public: false }), _ => Some(Link { role: None, address: String::new(), why: String::new(), sure: true, roles: vec![Right::Busy, Right::See], public: true }) };
        let people = vec![person("me", "", "alex.demo@example.org", Who::Person, Right::Manage, &[], Joined::Unknown), person("marta", "Marta Lind", "marta@studio.example", Who::Person, Right::Change, &roles, Joined::Yes),
            person("tom", "", "tom@becker.example", Who::Person, Right::See, &roles, Joined::Waiting), person("all", "Studio", "", Who::Organization, Right::Busy, &roles, Joined::Unknown)];
        let offer = |id: &str, from: &str, title: &str, role| Offer { id: id.into(), uid: String::new(), host: String::new(), me: String::new(), from: from.into(), title: title.into(), role };
        let offers = if how == "offers" { vec![offer("1", "Ines Moreau", "Harbour Street", Right::See), offer("2", "priya@nair.example", "Samples", Right::Change)] } else { vec![] };
        let s = Sharing { people, roles, mails, mails_off: if mails == Mails::Choice { Mails::Never } else { mails }, link, page: if how == "never" { String::new() } else { "https://calendar.example/settings".into() } };
        Arc::new(Self { now: Mutex::new((s, offers, how != "ask")), how })
    }
    fn with<T>(&self, f: impl FnOnce(&mut (Sharing, Vec<Offer>, bool)) -> T) -> Result<T> { self.now.lock().map(|mut n| f(&mut n)).map_err(|_| Error::Closed) }
    pub async fn sharing(&self, k: &Calendar) -> Result<Shareable> {
        if k.source_id.is_none() { return Ok(Shareable::No { why: on_this_computer() }) }
        if !k.writable { return Ok(not_yours()) }
        self.look().await
    }
    async fn step(&self, step: Step, mail: bool) -> Result<Sharing> { carry_out(&self, &step, mail).await }
    pub async fn share_calendar(&self, email: String, role: Right, mail: bool) -> Result<Sharing> {
        if !valid_email(&email) { return Err(Error::Invalid(t!("That is not a mail address").into())) }
        self.step(Step::Add { email, role }, mail).await
    }
    pub async fn change_share(&self, seen: Person, role: Right, mail: bool) -> Result<Sharing> { self.step(Step::Change { seen, role }, mail).await }
    pub async fn end_share(&self, seen: Person, mail: bool) -> Result<Sharing> { self.step(Step::End { seen }, mail).await }
    pub async fn set_calendar_link(&self, role: Option<Right>) -> Result<Sharing> { self.step(Step::Link(role), false).await }
    /// As if the user had said yes in the browser.
    pub async fn allow(&self) -> Result<Shareable> { self.with(|n| n.2 = true)?; self.look().await }
    pub async fn shared_with_me(&self) -> Result<Offers> { self.with(|n| Offers { list: n.1.clone(), how: t!("Google mails you a link. Open it and add the calendar there, and it is here after the next look.").into() }) }
    pub async fn answer_share(&self, o: Offer, _yes: bool) -> Result<()> { self.with(|n| n.1.retain(|x| x.id != o.id)) }
}
impl Shares for &Demo {
    async fn look(&self) -> Result<Shareable> {
        if self.how == "elsewhere" { return Ok(Shareable::Elsewhere { why: t!("macOS lets no app share its calendars. Do it in the Calendar app of this Mac, or for iCloud on this page.").into(), page: dav::ICLOUD.into() }) }
        self.with(|n| if n.2 { Shareable::Here(n.0.clone()) } else { Shareable::Ask { why: google::why() } })
    }
    async fn add(&self, to: &To, role: Right, _mail: bool) -> Result<()> {
        if self.how == "fails" { return Err(Error::Network(t!("the calendar server answered {}", 502))) }
        self.with(|n| { let roles = n.0.roles.clone(); n.0.people.push(person(&to.email, "", &to.email, Who::Person, role, &roles, Joined::Waiting)) })
    }
    async fn change(&self, p: &Person, role: Right, _mail: bool) -> Result<()> { self.with(|n| for x in n.0.people.iter_mut().filter(|x| x.id == p.id) { x.role = role }) }
    async fn end(&self, p: &Person) -> Result<()> { self.with(|n| n.0.people.retain(|x| x.id != p.id)) }
    async fn link(&self, now: &Link, role: Option<Right>) -> Result<()> {
        let address = role.map(|_| "https://calendar.example/public/alex-demo/clients.ics".to_string()).unwrap_or_default();
        self.with(|n| n.0.link = Some(Link { role, address, why: String::new(), sure: true, ..now.clone() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_made_up_one_asks_like_a_real_one() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = Demo::new("maybe".into());
        let add = |mail| rt.block_on(d.share_calendar("ann@test.example".into(), Right::See, mail));
        assert!(add(false).unwrap_err().to_string().contains("not agreed"));
        assert_eq!(add(true).unwrap().people.len(), 5);
        let d = Demo::new("fails".into());
        assert!(rt.block_on(d.share_calendar("ann@test.example".into(), Right::See, false)).is_err());
        assert_eq!(rt.block_on(d.set_calendar_link(Some(Right::Busy))).unwrap().link.unwrap().role, Some(Right::Busy));
    }
}
