//! Proton Mail through a server of one's own, from its name to the first mail, without a password for a device on any page.
//! What goes over the line is in `ugot_mail::server`.

use super::*;
use ugot_mail::server::{place, Do, Found, Now, Step};

/// The server being connected.
pub(super) struct Own { pub to: Found, now: Option<Now>,
    /// Ugot has got in. Before that it needs a code.
    inside: bool,
    /// The page for Proton's check has been opened, so that it can be done by now.
    checked: bool,
    /// The address that was tried last, for when a certificate is trusted.
    tried: Option<String>,
    /// Looks again by itself while something goes on there.
    poll: Option<Task<()>> }

const AGAIN: std::time::Duration = std::time::Duration::from_secs(2);

impl Connect {
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text(&self.f.server, cx);
        if self.busy { return }
        if typed.is_empty() { return self.say(t!("Enter the name of the server, such as bridge.example.com"), true, cx) }
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox cannot connect to real accounts"), true, cx) };
        (self.note, self.busy, self.check) = (None, true, None);
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = engine.find_server(typed.clone()).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match r {
                    Ok(f) if f.able => this.enter(f, window, cx),
                    // It has let this computer in before, so it is only away.
                    Ok(f) if f.known => this.say(f.why, true, cx),
                    Ok(f) => {
                        (this.old, this.refocus, this.reached) = (true, true, Some((typed, f.mail)));
                        this.say(format!("{} {}", f.why, t!("With a device password from its page, Ugot can still connect.")), false, cx)
                    }
                    Err(e) => this.say(e.to_string(), true, cx),
                }
            });
        }));
        cx.notify();
    }
    /// The code is not left in the field, where the next picture of the screen would show it.
    fn enter(&mut self, mut to: Found, window: &mut Window, cx: &mut Context<Self>) {
        self.f.server.update(cx, |s, cx| s.set_value(place(&to.at).to_string(), window, cx));
        let (code, inside) = (to.code.take(), to.known);
        self.own = Some(Own { to, now: None, inside, checked: false, tried: None, poll: None });
        self.go(Page::Server, cx);
        match code { Some(c) if !inside => self.join(c.to_string(), window, cx), _ if inside => self.look(cx), _ => {} }
    }
    /// For an account whose server this computer manages already: straight to what is wrong there.
    pub(super) fn known_server(&mut self, a: &Account, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.services.engine.as_ref().and_then(|e| e.manages(a)) else { return false };
        self.f.server.update(cx, |s, cx| s.set_value(place(&at).to_string(), window, cx));
        self.find(window, cx);
        true
    }

    fn join(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(own)) = (self.services.engine.clone(), &self.own) else { return };
        if self.busy { return }
        if code.is_empty() { return self.say(t!("Enter the code"), true, cx) }
        let to = own.to.clone();
        (self.note, self.busy) = (None, true);
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = engine.join_server(&to, code, crate::words::computer()).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.f.code.update(cx, |s, cx| s.set_value("", window, cx));
                match r {
                    Ok((addresses, manages)) => {
                        this.refocus = true;
                        if let Some(o) = &mut this.own { (o.inside, o.to.known) = (true, manages) }
                        if manages { this.look(cx) } else { this.add(&addresses, cx) }
                    }
                    Err(e) => this.say(e.to_string(), true, cx),
                }
            });
        }));
        cx.notify();
    }

    /// Asks the server how it is.
    fn look(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(own)) = (self.services.engine.clone(), &mut self.own) else { return };
        let at = own.to.at.clone();
        own.poll = Some(cx.spawn(async move |this, cx| {
            let r = engine.server_now(at).await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(n) => this.told(n, cx),
                // The key is no longer good: the server has removed this device.
                Err(e @ ugot_mail::Error::SignIn(_)) => { if let Some(o) = &mut this.own { (o.inside, o.to.known, o.now) = (false, false, None) } this.refocus = true; this.say(e.to_string(), true, cx) }
                Err(e) => { this.say(e.to_string(), true, cx); this.look_again(cx) }
            });
        }));
        cx.notify();
    }
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(own) = &mut self.own else { return };
        own.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGAIN).await;
            let _ = this.update(cx, |this, cx| this.look(cx));
        }));
    }
    fn told(&mut self, n: Now, cx: &mut Context<Self>) {
        let Some(own) = &mut self.own else { return };
        let before = own.now.replace(n.clone());
        if self.page == Page::Done {
            // Only to show how far it is.
            if n.sync.is_some_and(|s| s < 1.) { self.look_again(cx) }
            return cx.notify()
        }
        if before.as_ref().map(|b| (&b.step, b.up)) != Some((&n.step, n.up)) { self.refocus = true; if n.step != Step::Start || before.is_none() { self.note = None } }
        if n.signed_in { return self.add(&n.addresses, cx) }
        if !n.up || n.step == Step::Working { self.look_again(cx) }
        cx.notify();
    }

    /// The next thing the server needs from the person.
    fn step_on(&mut self, what: Do, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(own)) = (self.services.engine.clone(), &mut self.own) else { return };
        if self.busy { return }
        let at = own.to.at.clone();
        own.poll = None;
        (self.note, self.busy) = (None, true);
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = engine.server_do(at, what).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match r {
                    Ok(n) => {
                        // Proton's check needs the password a second time. After that nobody does.
                        if !matches!(n.step, Step::Human(_)) { for f in [&this.f.password, &this.f.mailbox] { f.update(cx, |s, cx| s.set_value("", window, cx)) } }
                        this.f.code.update(cx, |s, cx| s.set_value("", window, cx));
                        if let Some(o) = &mut this.own { o.checked = false }
                        this.told(n, cx)
                    }
                    Err(e) => { this.say(e.to_string(), true, cx); this.look(cx) }
                }
            });
        }));
        cx.notify();
    }
    /// The main button of this page, and Enter in its fields.
    pub(super) fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(own) = &self.own else { return };
        let code = self.text(&self.f.code, cx);
        if !own.inside { return self.join(code, window, cx) }
        let password = |f: &Entity<InputState>| -> zeroize::Zeroizing<String> { f.read(cx).value().to_string().into() };
        let Some(now) = &own.now else {
            // In, but without a say in the server: only the address can be missing.
            let email = self.text(&self.f.email, cx);
            return if own.to.known { self.look(cx) } else if ugot_core::actions::valid_email(&email) { self.add(&[email], cx) } else { self.say(t!("Enter a full address, such as you@example.com"), true, cx) }
        };
        let what = match &now.step {
            _ if now.signed_in => { let a = now.addresses.clone(); return self.add(&a, cx) }
            Step::Working => return,
            Step::Code if code.is_empty() => return self.say(t!("Enter the code"), true, cx),
            Step::Code => Do::Code(code),
            Step::Mailbox => Do::Mailbox(password(&self.f.mailbox)),
            step => {
                let (user, password) = (self.text(&self.f.email, cx), password(&self.f.password));
                if user.is_empty() { return self.say(t!("Enter a full address, such as you@example.com"), true, cx) }
                if password.is_empty() { return self.say(t!("Enter the password"), true, cx) }
                Do::Login { user, password, human: matches!(step, Step::Human(_)) }
            }
        };
        self.step_on(what, window, cx)
    }

    /// The account in Ugot, with the password this computer got from the server.
    fn add(&mut self, addresses: &[String], cx: &mut Context<Self>) {
        let (Some(engine), Some(own)) = (self.services.engine.clone(), &self.own) else { return };
        if self.busy { return }
        let typed = self.text(&self.f.email, cx).to_lowercase();
        let here: Vec<String> = self.services.store.accounts().unwrap_or_default().into_iter().map(|a| a.email).collect();
        let email = match &self.purpose {
            Purpose::Add => addresses.iter().find(|a| **a == typed).or_else(|| addresses.iter().find(|a| !here.contains(a))).or(addresses.first()).cloned(),
            Purpose::SignIn(a) | Purpose::Servers(a) | Purpose::ToServer(a) => {
                if !addresses.is_empty() && !addresses.contains(&a.email) { return self.say(t!("This server has the mail of {}, and not of {}.", addresses.join(", "), a.email), true, cx) }
                addresses.contains(&a.email).then(|| a.email.clone())
            }
        };
        let Some(email) = email else { return self.say(t!("Nobody is signed in to Proton on this server yet. Do that on the computer that manages it, or enter your address here once it is done."), true, cx) };
        let (to, name, trusted) = (own.to.clone(), self.text(&self.f.name, cx), self.trusted.clone());
        if let Some(o) = &mut self.own { o.tried = Some(email.clone()) }
        (self.note, self.busy, self.check) = (None, true, Some([Half::Waiting, Half::Waiting]));
        self.work = Some(cx.spawn(async move |this, cx| {
            let r = engine.add_from_server(&to, email, name, trusted).await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(a) => { this.done(a, cx); if this.page == Page::Done && this.own.as_ref().is_some_and(|o| o.to.known) { this.look(cx) } }
                Err(e) => this.refused(e, cx),
            });
        }));
        cx.notify();
    }

    /// The certificate of a server on this computer is trusted now.
    pub(super) fn add_again(&mut self, cx: &mut Context<Self>) {
        let email = self.own.as_ref().and_then(|o| o.tried.clone()).unwrap_or_else(|| self.text(&self.f.email, cx));
        let known = self.own.as_ref().and_then(|o| o.now.as_ref()).map(|n| n.addresses.clone()).filter(|a| !a.is_empty()).unwrap_or(vec![email]);
        self.add(&known, cx)
    }

    /// Whether leaving this page also has to end a sign-in at Proton that was begun.
    pub(super) fn leave_server(&mut self) {
        let Some(own) = self.own.take() else { return };
        if !own.now.is_some_and(|n| matches!(n.step, Step::Code | Step::Mailbox | Step::Human(_))) { return }
        if let Some(e) = self.services.engine.clone() { std::thread::spawn(move || { let _ = futures::executor::block_on(e.server_do(own.to.at, Do::Cancel)); }); }
    }

    pub(super) fn server_cursor(&self) -> Option<&Entity<InputState>> {
        let own = self.own.as_ref()?;
        if !own.inside { return Some(&self.f.code) }
        match own.now.as_ref() {
            None => (!own.to.known).then_some(&self.f.email),
            Some(n) if n.signed_in => None,
            Some(n) => match n.step { Step::Start => Some(&self.f.email), Step::Code => Some(&self.f.code), Step::Mailbox => Some(&self.f.mailbox), _ => None },
        }
    }

    // ----------------------------------------------------------- drawing

    /// The first page: only its name or its link.
    pub(super) fn ask_server(&self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        v_flex().gap_4()
            .child(div().child(t!("The server has to be on all the time, and then Proton Mail works on all your devices. Use one of your own. Whoever runs it can read your mail, because Bridge decrypts it there.")))
            .child(self.row(t!("Server with Bridge"), &self.f.server, cx))
            .child(div().text_xs().text_color(c.muted_foreground).child(t!("Its name, or the link that it shows after it is set up. Nothing is set up yet? The page about it says how.")))
            .child(Button::new("find-server").primary().w_full().loading(self.busy).label(t!("Continue")).on_click(cx.listener(|this, _, window, cx| this.find(window, cx))))
            .child(h_flex().gap_2().child(Button::new("server-help").small().outline().label(t!("Set up a server")).on_click(|_, _, cx| cx.open_url("https://github.com/WizenPainter/ugot/blob/main/server/README.md")))
                .child(Button::new("have-password").small().ghost().label(t!("I have a device password")).on_click(cx.listener(|this, _, _, cx| { (this.old, this.refocus, this.note) = (true, true, None); cx.notify() }))))
    }

    pub(super) fn server_page(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let Some(own) = &self.own else { return div() };
        let name = own.to.name.clone();
        let small = |t: String| div().text_xs().text_color(c.muted_foreground).child(t);
        let main = |label: &'static str, cx: &mut Context<Self>| Button::new("server-on").primary().w_full().loading(self.busy).label(label).on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx)));
        let cancel = |cx: &mut Context<Self>| h_flex().child(Button::new("server-cancel").small().ghost().label(t!("Start over")).on_click(cx.listener(|this, _, window, cx| this.step_on(Do::Cancel, window, cx))));
        let page = |title: &str, text: Option<String>| v_flex().gap_5().child(self.heading(title, text, cx));

        if !own.inside {
            let owned = own.to.owned;
            return page(&t!("Get into {name}"), Some(if owned { t!("This server is set up already. It lets a new device in with a code.") } else { t!("This server belongs to nobody yet. With its setup code it is yours, and this computer is its first device.") }.into()))
                .child(self.row(if owned { t!("Code") } else { t!("Setup code") }, &self.f.code, cx))
                .child(small(if owned { t!("On a device that manages the server, open Settings, Accounts, Devices, and choose “Add a device”. The server’s own page has codes too, and its admin password also works here.") } else { t!("It is at the end of what the setup printed, and in the log of the server. It works once.") }.into()))
                .child(main(t!("Continue"), cx))
        }
        if self.check.is_some() {
            // The server takes Ugot in, and now its mail has to.
            let lost = self.check.iter().flatten().any(|h| matches!(h, Half::Refused(_)));
            return page(t!("Getting your mail"), Some(name)).child(self.checks(cx))
                .when(!self.busy, |d| d.child(main(t!("Try again"), cx)))
                .when(lost, |d| d.child(h_flex().child(Button::new("new-code").small().outline().label(t!("Enter a new code")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(o) = &mut this.own { (o.inside, o.now, o.poll) = (false, None, None) }
                    (this.check, this.note, this.refocus) = (None, None, true);
                    cx.notify()
                })))))
        }
        let Some(now) = &own.now else {
            if own.to.known { return page(t!("Asking your server"), Some(name)).child(Spinner::new()) }
            return page(t!("Your address"), Some(name)).child(self.row(t!("Proton address"), &self.f.email, cx)).child(main(t!("Connect"), cx))
        };
        if !now.up { return page(t!("Proton Mail Bridge is starting on your server"), Some(t!("This page continues by itself.").into())).child(Spinner::new()) }
        let trouble = now.trouble.clone().or_else(|| now.offline.then(|| t!("The server cannot reach Proton right now. Try again in a few minutes.").into()))
            .map(|t| div().id("server-trouble").role(Role::Alert).aria_label(t.clone()).text_color(c.danger).child(t).test_support());
        match &now.step {
            _ if now.signed_in => page(t!("Getting your mail"), Some(name)).child(main(t!("Connect"), cx)),
            Step::Working => page(t!("Signing in to Proton"), Some(t!("This page continues by itself.").into())).child(Spinner::new()),
            Step::Start => page(t!("Sign in to Proton"), Some(if now.signed_out { t!("Proton has signed your server out. Sign in again, and everything stays as it is.") } else { t!("Your server signs in with this, once. After that it needs no password from you.") }.into()))
                .children(trouble)
                .child(self.row(t!("Proton address"), &self.f.email, cx))
                .child(div().id("own-server").child(t!("Only continue if {name} is your own server.")).test_support())
                .child(self.secret(t!("Proton password"), &self.f.password, cx))
                .child(small(t!("The password goes straight and encrypted to {name}, which hands it to Proton Mail Bridge. Ugot does not store it.")))
                .child(main(t!("Sign in"), cx)),
            Step::Human(url) => {
                let url = url.clone();
                page(t!("Proton wants to see a person"), Some(t!("Proton asks for this from time to time, more often from servers.").into())).children(trouble)
                    .child(v_flex().gap_3()
                        .child(self.step(1, t!("Open Proton’s page and solve the puzzle there"), None, cx))
                        .child(self.step(2, t!("When it says that you are done, close it and come back here"), None, cx))
                        .child(self.step(3, t!("Continue here"), None, cx)))
                    .child(Button::new("open-check").map(|b| if own.checked { b.outline() } else { b.primary() }).w_full().label(t!("Open Proton’s page")).on_click(cx.listener(move |this, _, _, cx| {
                        browse(&url, cx);
                        if let Some(o) = &mut this.own { o.checked = true }
                        cx.notify()
                    })))
                    .when(own.checked, |d| d.child(main(t!("I am done, continue"), cx)))
                    .child(small(t!("Each puzzle works for one try only. If Proton does not accept it, sign in again here and you get a new one.").into())).child(cancel(cx))
            }
            Step::Code => page(t!("Two-factor code"), Some(t!("From your authenticator app.").into())).children(trouble).child(self.row(t!("Code"), &self.f.code, cx)).child(main(t!("Continue"), cx)).child(cancel(cx)),
            Step::Mailbox => page(t!("Mailbox password"), Some(t!("Your Proton account has a second password, for the mailbox itself.").into())).children(trouble).child(self.secret(t!("Mailbox password"), &self.f.mailbox, cx)).child(main(t!("Continue"), cx)).child(cancel(cx)),
        }
    }

    /// On the last page, while the mail still comes from Proton.
    pub(super) fn fetching(&self, cx: &App) -> Option<Div> {
        let s = self.own.as_ref()?.now.as_ref()?.sync.filter(|s| *s < 1.)?;
        let percent = (s * 100.) as u32;
        Some(h_flex().gap_2().child(Spinner::new().small()).child(div().flex_1().min_w_0().text_color(cx.theme().muted_foreground).child(t!("Your server is getting your mail from Proton: {percent}%. That can take hours for a large mailbox, and Ugot need not stay open."))))
    }
}
