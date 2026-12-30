//! "Add calendar": the calendars of this Mac, of a mail account, of any calendar server, behind a link, or in a file.
//! What Ugot cannot connect in this version is not offered. All calls into the engine for calendars are in this file.

use super::*;
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use std::{future::Future, path::PathBuf};
use ugot_core::calendar::{sync::Source, Origin};
use ugot_core::Provider;
use ugot_mail::calendar::{Access, CalendarServer};
use ugot_mail::Engine;

/// More than any calendar file has.
const MOST: u64 = 64 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Page { Choices, /// The address of a calendar server or of a person there.
    Address, Password, Link, Browser }

pub(super) struct Add {
    me: WeakEntity<Ugot>,
    page: Page,
    address: Entity<InputState>, user: Entity<InputState>, password: Entity<InputState>, link: Entity<InputState>,
    server: Option<(CalendarServer, Option<i64>)>,
    url: String,
    /// The link is to one of Google's calendars, which has it in its settings.
    google: bool,
    /// What is being done right now. Dropping it stops it.
    work: Option<Task<()>>,
    trouble: Option<SharedString>,
    refocus: bool,
    _subs: Vec<Subscription>,
}

impl Ugot {
    pub(super) fn engine(&self) -> Option<Engine> { self.services.engine.clone() }
    pub fn add_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let view = cx.new(|cx| {
            let mut field = |hint: &'static str, hidden: bool| cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(hidden));
            let mut add = Add { address: field(t!("you@icloud.com"), false), user: field("", false), password: field("", true), link: field("https://… .ics", false), me, page: Page::Choices, server: None, url: String::new(), google: false, work: None, trouble: None, refocus: false, _subs: vec![] };
            add._subs = [&add.address, &add.user, &add.password, &add.link].map(|f| cx.subscribe_in(f, window, |this: &mut Add, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = e { match this.page { Page::Address => this.look(window, cx), Page::Password => this.enter(window, cx), Page::Link => this.follow(window, cx), _ => {} } })).into();
            add
        });
        window.open_dialog(cx, move |dialog, _, _| dialog.w(px(460.)).entrance(DialogEntrance::None).on_ok(|_, _, _| false).title(t!("Add calendar")).child(view.clone()));
    }
    fn calendars_came(&mut self, s: &Source, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        self.cal.stale = true;
        self.say(t!("Calendars added: {}", s.title), None, false, cx);
        self.go_calendar(window, cx)
    }
    /// A file with events becomes a calendar of its own. Read once more it only adds what is new.
    pub fn import_calendar(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move {
                let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
                if size > MOST { return Err(t!("This file is too large for a calendar").to_string()) }
                let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
                store.import_ics(&name, &String::from_utf8_lossy(&raw)).map_err(|e| e.to_string())
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.cal.stale = true;
                match r {
                    Ok(d) => {
                        let mut said = vec![n!(d.added, "{n} event added", "{n} events added")];
                        if d.changed > 0 { said.push(n!(d.changed, "{n} changed", "{n} changed")) }
                        if d.skipped > 0 { said.push(n!(d.skipped, "{n} could not be read", "{n} could not be read")) }
                        if d.cut > 0 { said.push(n!(d.cut, "{n} repeats in a way that Ugot cannot work out to the end, so later times are missing", "{n} repeat in a way that Ugot cannot work out to the end, so later times are missing")) }
                        this.say(said.join(" · "), None, false, cx)
                    }
                    Err(e) => this.say(e, None, true, cx),
                }
            });
        }).detach();
    }
    pub fn is_calendar_file(p: &std::path::Path) -> bool { p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ics") || e.eq_ignore_ascii_case("ical")) }
    /// Files that were dropped on the window.
    pub fn calendar_dropped(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<_> = paths.iter().filter(|p| Self::is_calendar_file(p)).cloned().collect();
        let Some(first) = files.first() else { return };
        let title = if files.len() == 1 { t!("Add the events of {}?", first.file_name().unwrap_or_default().to_string_lossy()) } else { n!(files.len(), "Add the events of {n} file?", "Add the events of {n} files?") };
        self.confirm_as(gpui_kit::component::button::ButtonVariant::Primary, title, t!("They get a calendar of their own, on this computer. No guest is told anything."), t!("Add"), move |this, window, cx| { for f in &files { this.import_calendar(f.clone(), cx) } this.go_calendar(window, cx) }, window, cx)
    }
    /// Takes the calendars of one place away from here; there they stay as they are.
    pub(super) fn forget_calendars(&mut self, s: &Source, window: &mut Window, cx: &mut Context<Self>) {
        let (id, lost) = (s.id, self.store.source_uploads(s.id).unwrap_or(0));
        let text = if lost == 0 { t!("They stay as they are where they come from.").to_string() } else { n!(lost, "They stay as they are where they come from, but {n} change made here has not arrived there and would be lost.", "They stay as they are where they come from, but {n} changes made here have not arrived there and would be lost.") };
        self.confirm(t!("Remove the calendars of {} from Ugot?", s.title), text, t!("Remove"), move |this, _, cx| {
            let Some(e) = this.engine() else { let r = this.store.remove_calendar_source(id); this.check(r, cx); (this.cal.stale, this.cal.chosen) = (true, None); return cx.notify() };
            cx.spawn(async move |this, cx| { let r = e.remove_calendars(id).await; let _ = this.update(cx, |this, cx| { (this.cal.stale, this.cal.chosen) = (true, None); if let Err(e) = r { this.say(e.to_string(), None, true, cx) } cx.notify() }); }).detach();
        }, window, cx)
    }
}

impl Add {
    fn engine(&self, cx: &App) -> Option<Engine> { self.me.upgrade()?.read(cx).engine() }
    fn text(&self, f: &Entity<InputState>, cx: &App) -> String { f.read(cx).value().trim().to_string() }
    fn go(&mut self, page: Page, cx: &mut Context<Self>) { (self.page, self.trouble, self.work, self.refocus) = (page, None, None, true); cx.notify() }
    fn failed(&mut self, e: impl Into<SharedString>, cx: &mut Context<Self>) { (self.trouble, self.work) = (Some(e.into()), None); cx.notify() }
    /// Until it is done nothing else can be pressed; Cancel drops it.
    fn wait(&mut self, f: impl Future<Output = ugot_mail::Result<Source>> + 'static, or: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.trouble = None;
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = f.await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(s) => { cx.activate(true); this.work = None; let me = this.me.clone(); window.defer(cx, move |window, cx| { let _ = me.update(cx, |m, cx| m.calendars_came(&s, window, cx)); }) }
                Err(e) => { if this.page != or { this.go(or, cx) } this.failed(e.to_string(), cx) }
            });
        }));
        cx.notify()
    }
    fn with_engine(&mut self, cx: &mut Context<Self>) -> Option<Engine> { let e = self.engine(cx); if e.is_none() { self.failed(t!("Nothing can be connected in this demo"), cx) } e }

    fn from_mac(&mut self, window: &mut Window, cx: &mut Context<Self>) { let Some(e) = self.with_engine(cx) else { return }; self.wait(async move { e.add_system_calendars().await }, Page::Choices, window, cx) }
    fn sign_in(&mut self, account: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.with_engine(cx) else { return };
        match e.begin_calendar_oauth(account) {
            Ok(flow) => { crate::views::connect::browse(&flow.url, cx); let url = flow.url.clone(); self.go(Page::Browser, cx); self.url = url; self.wait(flow.finish(), Page::Choices, window, cx) }
            Err(e) => self.failed(e.to_string(), cx),
        }
    }
    /// With the password that is here for its mail; when that is refused, the account's page asks for another one.
    fn of_account(&mut self, id: i64, email: String, server: CalendarServer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.with_engine(cx) else { return };
        self.server = Some((server.clone(), Some(id)));
        self.user.update(cx, |s, cx| s.set_value(email.clone(), window, cx));
        self.wait(async move { e.add_caldav(server, Some(id), email, None).await }, Page::Password, window, cx)
    }
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text(&self.address, cx);
        if typed.is_empty() || self.work.is_some() { return }
        let Some(e) = self.with_engine(cx) else { return };
        self.trouble = None;
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = e.calendar_server(typed.clone()).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(s) => { this.server = Some((s, None)); this.go(Page::Password, cx); if typed.contains('@') && !typed.contains("://") { this.user.update(cx, |s, cx| s.set_value(typed, window, cx)) } }
                Err(e) => this.failed(e.to_string(), cx),
            });
        }));
        cx.notify()
    }
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (user, password) = (self.text(&self.user, cx), self.password.read(cx).value().to_string());
        let Some((server, account)) = self.server.clone().filter(|_| !user.is_empty() && !password.is_empty() && self.work.is_none()) else { return };
        let Some(e) = self.with_engine(cx) else { return };
        self.wait(async move { e.add_caldav(server, account, user, Some(password)).await }, Page::Password, window, cx)
    }
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.text(&self.link, cx);
        if link.is_empty() || self.work.is_some() { return }
        let Some(e) = self.with_engine(cx) else { return };
        self.wait(async move { e.add_calendar_link(link, String::new()).await }, Page::Link, window, cx)
    }
    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(t!("Add").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| { let me = this.me.clone(); window.defer(cx, move |window, cx| { window.close_dialog(cx); let _ = me.update(cx, |m, cx| { for p in paths { m.import_calendar(p, cx) } m.go_calendar(window, cx) }); }) });
        }).detach();
    }

    // ------------------------------------------------------------ drawing

    fn choice(&self, id: impl Into<ElementId>, icon: IconName, name: impl Into<SharedString>, text: impl Into<SharedString>, cx: &mut Context<Self>, run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> AnyElement {
        let (c, name, text): (_, SharedString, SharedString) = (cx.theme().colors, name.into(), text.into());
        Button::new(id).ghost().w_full().h(px(48.)).justify_start().accessibility_label(format!("{name}. {text}"))
            .child(h_flex().w_full().gap_3().child(Icon::new(icon).size(px(16.)).text_color(c.muted_foreground)).child(v_flex().flex_1().min_w_0().items_start().child(div().child(name)).child(div().w_full().text_left().text_xs().truncate().text_color(c.muted_foreground).child(text))))
            .on_click(cx.listener(move |this, _, window, cx| if this.work.is_none() { run(this, window, cx) })).into_any_element()
    }
    fn choices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(me) = self.me.upgrade() else { return vec![] };
        let (engine, accounts, demo) = (self.engine(cx), me.read(cx).accounts.clone(), me.read(cx).services.demo);
        let have = me.read(cx).store.calendar_sources().unwrap_or_default();
        let new = |o: Origin, account: Option<i64>| !have.iter().any(|s| s.origin == o && s.account_id == account && s.error.is_none());
        let mut all = vec![];
        if cfg!(target_os = "macos") && new(Origin::System, None) && (demo || engine.as_ref().is_some_and(|e| e.system_calendar_access() != Access::Unavailable)) {
            all.push(self.choice("add-mac", IconName::Calendar, t!("Calendars on this Mac"), t!("All that the Calendar app shows. macOS asks you first."), cx, |this, window, cx| this.from_mac(window, cx)));
        }
        for a in &accounts {
            let (id, email) = (a.id, a.email.clone());
            let Some(e) = &engine else { continue };
            if matches!(a.provider, Provider::Google | Provider::Microsoft) {
                let (origin, name) = if a.provider == Provider::Google { (Origin::Google, "Google") } else { (Origin::Microsoft, "Outlook") };
                if e.can_connect_calendar(a.provider) && new(origin, Some(id)) { all.push(self.choice(("add-account", id as usize), IconName::AtSign, email.clone(), t!("{name}, with a sign-in of its own in the browser"), cx, move |this, window, cx| this.sign_in(id, window, cx))) }
                // Until Google has approved the direct way. On a Mac its calendars come through those of the Mac.
                else if cfg!(not(target_os = "macos")) && origin == Origin::Google && !e.can_connect_calendar(a.provider) { all.push(self.choice(("add-google", id as usize), IconName::AtSign, email, t!("Google Calendar, to look at only, by its secret address"), cx, |this, _, cx| { this.google = true; this.go(Page::Link, cx) })) }
            } else if let Some(s) = e.calendar_server_of(id).ok().flatten().filter(|_| new(Origin::CalDav, Some(id))) {
                all.push(self.choice(("add-account", id as usize), IconName::AtSign, email.clone(), t!("The calendars that belong to this account"), cx, move |this, window, cx| this.of_account(id, email.clone(), s.clone(), window, cx)));
            }
        }
        all.push(self.choice("add-server", IconName::Globe, t!("iCloud and others"), t!("Fastmail, Nextcloud, or any calendar server"), cx, |this, _, cx| this.go(Page::Address, cx)));
        all.push(self.choice("add-link", IconName::Link, t!("A link"), t!("A calendar somebody shares, to look at only"), cx, |this, _, cx| { this.google = false; this.go(Page::Link, cx) }));
        all.push(self.choice("add-file", IconName::File, t!("A file"), t!("An .ics file. Dropping it on the window works too."), cx, |this, window, cx| this.choose_file(window, cx)));
        all.push(self.choice("add-own", IconName::Plus, t!("A new, empty one"), t!("Kept on this computer"), cx, |this, window, cx| { let me = this.me.clone(); window.defer(cx, move |window, cx| { window.close_dialog(cx); let _ = me.update(cx, |m, cx| m.new_calendar(window, cx)); }) }));
        all
    }
    fn field(&self, id: &'static str, label: &'static str, f: &Entity<InputState>, hidden: bool, cx: &App) -> Div {
        v_flex().gap_1().child(div().text_xs().text_color(cx.theme().muted_foreground).child(label)).child(div().id(id).test_support().child(Input::new(f).when(hidden, |i| i.mask_toggle()).aria_label(label)))
    }
    fn buttons(&self, go: Option<(&'static str, fn(&mut Self, &mut Window, &mut Context<Self>))>, cx: &mut Context<Self>) -> Div {
        let busy = self.work.is_some();
        h_flex().gap_2().justify_end().when(busy, |d| d.child(Spinner::new()))
            .child(Button::new("add-back").ghost().label(if busy { t!("Cancel") } else { t!("Back") }).on_click(cx.listener(|this, _, _, cx| { let to = if this.work.is_some() && this.page != Page::Browser { this.page } else { Page::Choices }; this.go(to, cx) })))
            .children(go.map(|(label, run)| Button::new("add-go").primary().disabled(busy).label(label).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))))
    }
}
impl Render for Add {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            let to = match self.page { Page::Address => Some(&self.address), Page::Password if self.text(&self.user, cx).is_empty() => Some(&self.user), Page::Password => Some(&self.password), Page::Link => Some(&self.link), _ => None };
            if let Some(f) = to.cloned() { f.update(cx, |s, cx| s.focus(window, cx)) }
        }
        let c = cx.theme().colors;
        let small = |t: String| div().text_sm().text_color(c.muted_foreground).child(t);
        let body = match self.page {
            Page::Choices => v_flex().gap_1().children(self.choices(cx)).when(self.work.is_some(), |d| d.child(self.buttons(None, cx))),
            Page::Address => v_flex().gap_4().child(small(t!("Ugot finds the server by your address. No password goes anywhere yet.").into())).child(self.field("add-address", t!("Email address, or the address of the server"), &self.address, false, cx)).child(self.buttons(Some((t!("Next"), Self::look)), cx)),
            Page::Password => {
                let (host, help) = self.server.as_ref().map_or_else(Default::default, |s| (s.0.host.clone(), s.0.help.clone()));
                let apple = host.ends_with("icloud.com");
                v_flex().gap_4().child(small(t!("The password goes to {host} and to nobody else, and is kept with your other passwords.")))
                    .when(apple, |d| d.child(small(t!("Apple wants an app-specific password here, not the one of your Apple Account.").into())))
                    .when(!help.is_empty(), |d| d.child(h_flex().child(Button::new("add-help").small().outline().label(t!("How to get the password")).on_click(move |_, _, cx| crate::views::connect::browse(&help, cx)))))
                    .child(self.field("add-user", t!("Name or email address"), &self.user, false, cx)).child(self.field("add-password", if apple { t!("App-specific password") } else { t!("Password") }, &self.password, true, cx)).child(self.buttons(Some((t!("Add"), Self::enter)), cx))
            }
            Page::Link => v_flex().gap_4()
                .when(self.google, |d| d.child(small(t!("In Google Calendar in the browser, open the settings of your calendar and copy “Secret address in iCal format”. Changes made there come here, but here you can only look.").into()))
                    .child(h_flex().child(Button::new("add-google-page").small().outline().label(t!("Open Google Calendar")).on_click(|_, _, cx| crate::views::connect::browse("https://calendar.google.com/calendar/r/settings", cx)))))
                .child(small(t!("Such a link often ends in .ics. Whoever has it can see the calendar, so Ugot keeps it with your passwords.").into())).child(self.field("add-link-field", t!("Address of the calendar"), &self.link, false, cx)).child(self.buttons(Some((t!("Add"), Self::follow)), cx)),
            Page::Browser => {
                let url = self.url.clone();
                v_flex().gap_4().child(small(t!("Allow Ugot to see your calendars in the browser. The permission for your mail stays as it is. This page continues by itself.").into())).child(h_flex().child(Button::new("add-again").small().ghost().label(t!("Open the page again")).on_click(move |_, _, cx| crate::views::connect::browse(&url, cx)))).child(self.buttons(None, cx))
            }
        };
        v_flex().id("add-calendar").test_support().gap_4()
            .child(body).children(self.trouble.clone().map(|t| div().id("add-trouble").role(Role::Alert).aria_label(t.clone()).test_support().text_color(c.danger).child(t)))
    }
}
