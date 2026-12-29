//! "Share…": who has access to a calendar, its address for everybody, what others offer, and a copy of it as a file or a mail.
//! Nobody gets access or mail before the button that says so was pressed.

use super::*;
use crate::theme::px;
use crate::views::{connect::browse, recipients::Recipients, tick::Tick};
use crate::who;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use std::{future::Future, sync::{Arc, OnceLock}};
use ugot_core::{actions::valid_email, calendar::{export::Export, Origin}};
use ugot_mail::calendar::share::{Demo, Joined, Link, Mails, Offer, Offers, Person, Right, Shareable, Sharing, Who};
use ugot_mail::{Engine, Result};

#[derive(Clone)]
enum Behind { Real(Engine), MadeUp(Arc<Demo>) }
/// One step, agreed to by the user. The flag: the service may mail the person.
enum Act { Add(Vec<String>, Right, bool), Change(Person, Right, bool), End(Person, bool), Link(Option<Right>) }
impl Behind {
    async fn look(self, k: Calendar) -> Result<Shareable> { match self { Self::Real(e) => e.sharing(k.id).await, Self::MadeUp(d) => d.sharing(&k).await } }
    async fn act(self, id: i64, a: Act) -> Result<Option<Sharing>> {
        Ok(Some(match (self, a) {
            (Self::Real(e), Act::Change(p, r, mail)) => e.change_share(id, p, r, mail).await?,
            (Self::Real(e), Act::End(p, mail)) => e.end_share(id, p, mail).await?,
            (Self::Real(e), Act::Link(r)) => e.set_calendar_link(id, r).await?,
            (Self::MadeUp(d), Act::Change(p, r, mail)) => d.change_share(p, r, mail).await?,
            (Self::MadeUp(d), Act::End(p, mail)) => d.end_share(p, mail).await?,
            (Self::MadeUp(d), Act::Link(r)) => d.set_calendar_link(r).await?,
            // One after the other: the first that fails ends it, and the list says who is in by then.
            (b, Act::Add(all, r, mail)) => {
                let mut now = None;
                for m in all { now = Some(match &b { Self::Real(e) => e.share_calendar(id, m, r, mail).await?, Self::MadeUp(d) => d.share_calendar(m, r, mail).await? }) }
                return Ok(now)
            }
        }))
    }
    async fn offers(self, source: i64) -> Result<Offers> { match self { Self::Real(e) => e.shared_with_me(source).await, Self::MadeUp(d) => d.shared_with_me().await } }
    async fn answer(self, source: i64, o: Offer, yes: bool) -> Result<()> { match self { Self::Real(e) => e.answer_share(source, o, yes).await, Self::MadeUp(d) => d.answer_share(o, yes).await } }
}

#[derive(Clone, PartialEq)]
enum Page { Access, /// Before it is done.
    Change(Person, Right), End(Person), Link(Option<Right>), Browser, /// A copy, as a mail or as a file.
    Copy(bool) }

pub(super) struct Share {
    me: WeakEntity<Ugot>, calendar: Calendar, behind: Option<Behind>,
    page: Page,
    now: Option<Shareable>, offers: Option<Offers>,
    to: Entity<Recipients>, role: Option<Right>, /// The box about a mail, empty at first and after every step.
    mail: bool,
    copy: Export, /// Which of [`SPANS`].
    span: usize,
    url: String,
    /// What is being done right now. Dropping it only stops waiting for it.
    work: Option<Task<()>>, trouble: Option<SharedString>, done: Option<SharedString>, spot: Spot,
    focus: FocusHandle,
}
/// Where something was pressed, and so where the user looks for what came of it.
#[derive(Clone, Copy, PartialEq)]
enum Spot { Top, Add, Link, Offers }
/// Days from today that a copy is for.
const SPANS: [Option<i32>; 3] = [None, Some(31), Some(365)];
fn span_label(d: Option<i32>) -> &'static str { match d { None => t!("Everything, also what is over"), Some(31) => t!("The next month"), _ => t!("The next year") } }
/// What everybody with the address sees.
fn sees(r: Right) -> &'static str { if r == Right::Busy { t!("They see when you are busy, and nothing else.") } else { t!("They see everything in it: titles, places and notes.") } }

impl Ugot {
    pub(super) fn share_calendar(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        static MADE_UP: OnceLock<Arc<Demo>> = OnceLock::new();
        let Some(mut calendar) = self.cal.calendars.iter().find(|k| k.id == id).cloned() else { return };
        // The window test says what the made-up service is like.
        let like = std::env::var("UGOT_TEST_SHARING").ok().filter(|_| cfg!(feature = "driver") && self.services.demo).unwrap_or_default();
        if like == "elsewhere" { calendar.origin = Origin::System }
        let behind = if self.services.demo { Some(Behind::MadeUp(MADE_UP.get_or_init(|| Demo::new(like)).clone())) } else { self.engine().map(Behind::Real) };
        let (me, store, title) = (cx.weak_entity(), self.store.clone(), t!("Share {}||a calendar", format::shorten(&calendar.name, 60)));
        let view = cx.new(|cx| {
            let to = cx.new(|cx| Recipients::new(t!("Give access to"), &[], store, window, cx).in_line());
            cx.observe(&to, |_, _, cx| cx.notify()).detach();
            let mut s = Share { me, calendar, behind, page: Page::Access, now: None, offers: None, to, role: None, mail: false, copy: Export::default(), span: 0, url: String::new(), work: None, trouble: None, done: None, spot: Spot::Top, focus: cx.focus_handle() };
            s.look(window, cx);
            s
        });
        let focus = view.read(cx).focus.clone();
        window.open_dialog(cx, move |dialog, _, _| dialog.w(px(500.)).entrance(DialogEntrance::None).on_ok(|_, _, _| false).title(title.clone()).child(view.clone()));
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }
}

impl Share {
    fn source(&self) -> Option<i64> { self.calendar.source_id }
    /// Who is on the other side, for a sentence.
    fn service(&self, cx: &App) -> String {
        match self.calendar.origin { Origin::Google => "Google".into(), Origin::Microsoft => "Microsoft".into(), _ => self.me.upgrade().and_then(|m| m.read(cx).store.calendar_source(self.source()?).ok()?).map_or_else(|| t!("The service").into(), |s| s.title) }
    }
    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        (self.page, self.mail, self.trouble, self.done, self.spot) = (page, false, None, None, Spot::Top);
        // What was pressed is not there any more, and the keys go on from here.
        self.focus.focus(window, cx);
        cx.notify()
    }
    fn wait<T: 'static>(&mut self, f: impl Future<Output = T> + 'static, then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        self.work = Some(cx.spawn_in(window, async move |this, cx| { let r = f.await; let _ = this.update_in(cx, |this, window, cx| { this.work = None; then(this, r, window, cx); cx.notify() }); }));
        cx.notify()
    }
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.behind.clone() else { return };
        let (k, source) = (self.calendar.clone(), self.source());
        // What others offer matters less, so it says nothing when it cannot be read.
        self.wait(async move { let now = b.clone().look(k).await; let offers = match source { Some(s) if now.is_ok() => b.offers(s).await.ok(), _ => None }; (now, offers) }, |this, (now, offers), _, _| {
            this.offers = offers;
            match now { Ok(s) => this.now = Some(s), Err(e) => { this.now = None; this.trouble = Some(this.trouble.take().unwrap_or_else(|| e.to_string().into())) } }
        }, window, cx)
    }
    fn act(&mut self, a: Act, done: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.behind.clone().filter(|_| self.work.is_none()) else { return };
        let (id, added) = (self.calendar.id, matches!(a, Act::Add(..)));
        self.go(Page::Access, window, cx);
        if added { self.spot = Spot::Add }
        self.wait(b.act(id, a), move |this, r, window, cx| match r {
            Ok(s) => {
                if let Some(s) = s { this.now = Some(Shareable::Here(s)) }
                this.done = Some(done.into());
                if added { this.to.update(cx, |t, cx| t.clear(window, cx)) }
            }
            // It may have been done in part, or by somebody else: the list is what counts.
            Err(e) => { this.trouble = Some(e.to_string().into()); this.look(window, cx) }
        }, window, cx)
    }
    fn add(&mut self, role: Right, mail: bool, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.to.read(cx).emails(cx);
        self.spot = Spot::Add;
        if let Some(bad) = all.iter().find(|m| !valid_email(m)) { self.trouble = Some(t!("“{bad}” is not an email address").into()); return cx.notify() }
        if all.is_empty() { return self.to.update(cx, |t, cx| t.focus(window, cx)) }
        let said = t!("Access given to {}: {}", all.join(", "), role.label());
        self.act(Act::Add(all, role, mail), said, window, cx)
    }
    fn allow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let came = |this: &mut Self, r: Result<Shareable>, window: &mut Window, cx: &mut Context<Self>| { this.go(Page::Access, window, cx); match r { Ok(s) => { cx.activate(true); this.now = Some(s) } Err(e) => this.trouble = Some(e.to_string().into()) } };
        match self.behind.clone() {
            Some(Behind::Real(e)) => match e.begin_sharing_oauth(self.calendar.id) {
                Ok(f) => { browse(&f.url, cx); self.go(Page::Browser, window, cx); self.url = f.url.clone(); self.wait(f.finish(), came, window, cx) }
                Err(e) => { self.trouble = Some(e.to_string().into()); cx.notify() }
            },
            Some(Behind::MadeUp(d)) => self.wait(async move { d.allow().await }, came, window, cx),
            None => {}
        }
    }
    fn answer(&mut self, o: Offer, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(b), Some(source)) = (self.behind.clone().filter(|_| self.work.is_none()), self.source()) else { return };
        (self.trouble, self.done, self.spot) = (None, None, Spot::Offers);
        let title = o.title.clone();
        self.wait(async move { let r = b.clone().answer(source, o, yes).await; (r, b.offers(source).await.ok()) }, move |this, (r, offers), window, cx| {
            this.focus.focus(window, cx);
            this.offers = offers;
            match r {
                Ok(()) => { this.done = Some(if yes { t!("“{title}” is among your calendars in a moment").into() } else { t!("“{title}” was declined").into() }); let _ = this.me.update(cx, |m, cx| { m.cal.stale = true; cx.notify() }); }
                Err(e) => this.trouble = Some(e.to_string().into()),
            }
        }, window, cx)
    }
    /// The file as it is chosen here, saved or in a mail that the user addresses and sends.
    fn give(&mut self, mail: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(me) = self.me.upgrade() else { return };
        let z = Zone::here();
        let today = spot(&z, now_ms()).0;
        let o = Export { range: SPANS[self.span].map(|d| (moment(&z, today, 0), moment(&z, today + d, 0))), ..self.copy.clone() };
        let (id, store) = (self.calendar.id, me.read(cx).store.clone());
        if mail {
            let accounts = &me.read(cx).accounts;
            let theirs = self.source().and_then(|s| store.calendar_source(s).ok()??.account_id).filter(|a| accounts.iter().any(|x| x.id == *a));
            let from = theirs.or(accounts.first().map(|a| a.id)).unwrap_or_default();
            match store.mail_calendar(id, &o, from) {
                Ok(d) => window.defer(cx, move |window, cx| { window.close_dialog(cx); me.update(cx, |m, cx| m.compose(d, window, cx)) }),
                Err(e) => { self.trouble = Some(e.to_string().into()); cx.notify() }
            }
            return
        }
        let x = match store.export_calendar(id, &o) { Ok(x) => x, Err(e) => { self.trouble = Some(e.to_string().into()); return cx.notify() } };
        let path = me.update(cx, |m, cx| m.ask_path(&x.filename, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = path.await else { return };
            let (to, n, hidden) = (path.clone(), x.events, x.hidden);
            let r = cx.background_spawn(async move { crate::files::write(&to, x.ics.as_bytes(), true) }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(()) => { let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned(); let mut said = n!(n, "Saved {name} with {n} event", "Saved {name} with {n} events"); if hidden > 0 { said = format!("{said} · {}", n!(hidden, "{n} private one is only “Busy”", "{n} private ones are only “Busy”")) }
                    window.defer(cx, move |window, cx| { window.close_dialog(cx); me.update(cx, |m, cx| m.saved(said, path, cx)) }) }
                Err(e) => { this.trouble = Some(t!("{} could not be saved: {e}", path.display()).into()); cx.notify() }
            });
        }).detach();
    }

    // ------------------------------------------------------------ drawing

    fn small(&self, t: impl Into<SharedString>, cx: &App) -> Div { div().min_w_0().text_sm().text_color(cx.theme().colors.muted_foreground).child(t.into()) }
    fn head(&self, t: &'static str) -> Div { div().font_weight(FontWeight::SEMIBOLD).child(t) }
    /// What came of the last step, or that it is still going on.
    fn said(&self, at: Spot, cx: &App) -> Option<AnyElement> {
        let there = match (self.spot, &self.now) { (Spot::Offers, _) if self.offers.is_some() => Spot::Offers, (s @ (Spot::Add | Spot::Link), Some(Shareable::Here(_))) => s, _ => Spot::Top };
        if at != there { return None }
        let c = cx.theme().colors;
        if self.work.is_some() && self.now.is_some() && self.page != Page::Browser { return Some(h_flex().gap_2().child(Spinner::new()).child(self.small(t!("One moment…"), cx)).into_any_element()) }
        if let Some(t) = self.trouble.clone() { return Some(div().id("share-trouble").role(Role::Alert).aria_label(t.clone()).test_support().text_color(c.danger).child(t).into_any_element()) }
        self.done.clone().map(|t| h_flex().id("share-done").role(Role::Status).aria_label(t.clone()).test_support().items_start().gap_2().text_sm().child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::Check).xsmall().text_color(c.success))).child(div().flex_1().min_w_0().child(t)).into_any_element())
    }
    /// What somebody may do, to choose from.
    fn rights(&self, id: impl Into<ElementId>, name: String, now: Right, all: &[Right], cx: &Context<Self>, set: impl Fn(&mut Self, Right, &mut Window, &mut Context<Self>) + 'static) -> impl IntoElement {
        let (this, all, set) = (cx.weak_entity(), all.to_vec(), Rc::new(set));
        Button::new(id).outline().small().disabled(self.work.is_some()).label(now.label()).dropdown_caret(true).accessibility_label(format!("{name}: {}", now.label())).dropdown_menu(move |menu, _, _| all.iter().fold(menu, |menu, r| {
            let (this, set, r) = (this.clone(), set.clone(), *r);
            menu.item(PopupMenuItem::new(r.label()).checked(r == now).on_click(move |_, window, cx| { let _ = this.update(cx, |this, cx| set(this, r, window, cx)); }))
        }))
    }
    /// Whether the person hears of it from the service, said before it is done.
    fn mails(&self, m: Mails, new: bool, cx: &Context<Self>) -> AnyElement {
        let service = self.service(cx);
        match m {
            Mails::Choice => { let this = cx.weak_entity(); let text = t!("{service} sends them a mail about it"); div().text_sm().child(Tick::new("share-mail", self.mail, text.clone(), move |on, _, cx| { let _ = this.update(cx, |this, cx| { this.mail = on; cx.notify() }); }).text(text)).into_any_element() }
            Mails::Maybe => h_flex().id("share-may-mail").test_support().items_start().gap_2().child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::Mail).xsmall().text_color(cx.theme().colors.warning))).child(div().flex_1().min_w_0().text_sm().child(t!("{service} may mail them about it by itself. Ugot can neither prevent that nor find out."))).into_any_element(),
            Mails::Never => self.small(if new { t!("Nobody gets a mail about it, so tell them yourself.") } else { t!("Nobody gets a mail about it.") }, cx).into_any_element(),
        }
    }
    fn person(&self, i: usize, p: &Person, mails: Mails, cx: &Context<Self>) -> AnyElement {
        let name = who::clean(p.label());
        let mut more: Vec<String> = vec![];
        if !p.name.is_empty() && !p.email.is_empty() { more.push(who::clean(&p.email)) }
        match p.who { Who::Group => more.push(t!("a group of people").into()), Who::Organization => more.push(t!("everybody in your company").into()), Who::Person => {} }
        match p.joined { Joined::Waiting => more.push(t!("has not answered yet").into()), Joined::No => more.push(t!("has declined").into()), _ => {} }
        let more = more.join(" · ");
        h_flex().id(("share-person", i)).role(Role::ListItem).aria_label([&*name, &*more, &*p.role.label()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")).test_support().flex_wrap().gap_x_2().gap_y_1().py_1()
            .child(v_flex().flex_1().min_w(px(150.)).child(div().truncate().child(name.clone())).when(!more.is_empty(), |d| d.child(self.small(more, cx).truncate())))
            .child(h_flex().flex_none().max_w_full().gap_1().map(|d| if p.roles.is_empty() { d.child(self.small(p.role.label(), cx)) } else {
                let q = p.clone();
                d.child(self.rights(("share-right", i), t!("What {name} may do"), p.role, &p.roles, cx, move |this, r, window, cx| if r != q.role { if mails == Mails::Never { let said = t!("{} has access now: {}", q.label(), r.label()); this.act(Act::Change(q.clone(), r, false), said, window, cx) } else { this.go(Page::Change(q.clone(), r), window, cx) } }))
            }).when(p.removable, |d| { let q = p.clone(); d.child(Button::new(("share-off", i)).ghost().xsmall().icon(IconName::X).disabled(self.work.is_some()).accessibility_label(t!("Take the access of {name} away")).on_click(cx.listener(move |this, _, window, cx| this.go(Page::End(q.clone()), window, cx)))) })).into_any_element()
    }
    fn add_part(&self, s: &Sharing, cx: &Context<Self>) -> Option<Div> {
        let role = self.role.filter(|r| s.roles.contains(r)).or(s.roles.iter().copied().find(|r| *r == Right::See)).or(s.roles.first().copied())?;
        let (maybe, mail) = (s.mails == Mails::Maybe, s.mails == Mails::Maybe || s.mails == Mails::Choice && self.mail);
        Some(v_flex().gap_2().child(self.head(t!("Give access to")))
            .child(div().id("share-to").test_support().px_2().rounded_md().border_1().border_color(cx.theme().colors.input).child(self.to.clone()))
            .child(h_flex().flex_wrap().gap_2().justify_between().child(self.rights("share-role", t!("What they may do").into(), role, &s.roles, cx, |this, r, _, cx| { this.role = Some(r); cx.notify() }))
                .child(Button::new("share-add").primary().small().disabled(self.work.is_some() || self.to.read(cx).emails(cx).is_empty()).label(if maybe { t!("Give access, even if they get a mail") } else { t!("Give access") }).on_click(cx.listener(move |this, _, window, cx| this.add(role, mail, window, cx)))))
            .child(self.mails(s.mails, true, cx)).children(self.said(Spot::Add, cx)))
    }
    fn warning(&self, l: &Link, r: Right, cx: &App) -> Div {
        let c = cx.theme().colors;
        h_flex().items_start().gap_2().p_2().rounded_md().bg(c.warning.opacity(0.13)).text_sm().child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::TriangleAlert).xsmall().text_color(c.warning)))
            .child(div().flex_1().min_w_0().child(format!("{} {}", if l.public { t!("Anybody can find this calendar on the internet and read it, and you do not see who does.") } else { t!("Whoever has this address can read the calendar, also when it was passed on, and you do not see who does.") }, sees(r))))
    }
    fn said_why(&self, why: &str, cx: &App) -> impl IntoElement + use<> { self.small(why.to_string(), cx).id("share-why").role(Role::Label).aria_label(why.to_string()).test_support() }
    fn link_off(&self, l: &Link, cx: &Context<Self>) -> Button { Button::new("share-link-off").small().ghost().disabled(self.work.is_some()).label(if l.public { t!("Make it private again…") } else { t!("Take the address away…") }).on_click(cx.listener(|this, _, window, cx| this.go(Page::Link(None), window, cx))) }
    fn link_part(&self, l: &Link, cx: &Context<Self>) -> Div {
        let busy = self.work.is_some();
        v_flex().gap_2().child(self.head(if l.public { t!("An address for everybody") } else { t!("A secret address") })).map(|d| match l.role {
            None if !l.sure => d.child(self.said_why(&l.why, cx)).child(h_flex().child(self.link_off(l, cx))),
            None => { let first = l.roles.first().copied(); d.child(self.small(if l.public { t!("The calendar is not public.") } else { t!("There is none.||an address") }, cx)).child(h_flex().child(Button::new("share-link").small().outline().disabled(busy || first.is_none()).label(if l.public { t!("Make it public…") } else { t!("Make one…||an address") }).on_click(cx.listener(move |this, _, window, cx| this.go(Page::Link(first), window, cx))))) }
            Some(r) => {
                let (address, copied) = (l.address.clone(), l.address.clone());
                d.child(self.warning(l, r, cx)).when(address.is_empty() && !l.why.is_empty(), |d| d.child(self.said_why(&l.why, cx)))
                    .when(!address.is_empty(), |d| d.child(h_flex().gap_2().child(div().id("share-address").role(Role::Label).aria_label(address.clone()).test_support().flex_1().min_w_0().truncate().px_2().py_1().rounded_md().bg(cx.theme().colors.muted).text_sm().child(address))
                        .child(Button::new("share-copy").small().outline().icon(IconName::Copy).label(t!("Copy")).on_click(cx.listener(move |this, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())); (this.done, this.trouble, this.spot) = (Some(t!("The address is copied").into()), None, Spot::Link); cx.notify() })))))
                    .child(h_flex().flex_wrap().gap_2().when(l.roles.len() > 1, |d| d.child(self.rights("share-link-right", t!("What everybody sees").into(), r, &l.roles, cx, move |this, to, window, cx| if to != r { this.go(Page::Link(Some(to)), window, cx) })))
                        .child(self.link_off(l, cx)))
            }
        }).children(self.said(Spot::Link, cx))
    }
    fn offers_part(&self, o: &Offers, cx: &Context<Self>) -> Div {
        let busy = self.work.is_some();
        v_flex().gap_2().child(self.head(t!("What others share with you"))).children(self.said(Spot::Offers, cx)).children(o.list.iter().enumerate().map(|(i, o)| {
            let (from, title, right) = (who::clean(&o.from), who::clean(&o.title), o.role.label());
            let answer = |id: &'static str, yes: bool, label: &'static str, said: String| { let o = o.clone(); Button::new((id, i)).small().map(|b| if yes { b.primary() } else { b.outline() }).disabled(busy).label(label).accessibility_label(said).on_click(cx.listener(move |this, _, window, cx| this.answer(o.clone(), yes, window, cx))) };
            h_flex().id(("share-offer", i)).role(Role::ListItem).aria_label(format!("{title}, {from}, {right}")).test_support().flex_wrap().gap_x_2().gap_y_1().py_1().child(v_flex().flex_1().min_w(px(150.)).child(div().truncate().child(title.clone())).child(self.small(format!("{from} · {right}"), cx).truncate()))
                .child(h_flex().flex_none().gap_1().child(answer("share-accept", true, t!("Accept"), t!("Accept {title}"))).child(answer("share-decline", false, t!("Decline"), t!("Decline {title}"))))
        })).child(self.small(o.how.clone(), cx))
    }
    fn copy_part(&self, cx: &Context<Self>) -> Div {
        v_flex().gap_2().child(self.head(t!("Give away a copy"))).child(self.small(t!("As the calendar is now. Later changes do not reach it."), cx))
            .child(h_flex().flex_wrap().gap_2().children([("share-file", false, IconName::File, t!("Send as a file…")), ("share-by-mail", true, IconName::Mail, t!("Send by mail…"))].map(|(id, mail, icon, label)| Button::new(id).small().outline().icon(icon).label(label).disabled(self.work.is_some()).on_click(cx.listener(move |this, _, window, cx| this.go(Page::Copy(mail), window, cx))))))
    }
    /// A page of its own before something is done, with a way back first.
    fn ask(&self, text: String, more: Vec<AnyElement>, yes: &'static str, cx: &Context<Self>, run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> Div {
        v_flex().gap_4().child(div().id("share-question").role(Role::Label).aria_label(text.clone()).test_support().child(text)).children(more).child(h_flex().flex_wrap().gap_2().justify_end()
            .child(Button::new("share-back").ghost().label(t!("Back")).on_click(cx.listener(|this, _, window, cx| this.go(Page::Access, window, cx))))
            .child(Button::new("share-yes").primary().label(yes).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))))
    }
    fn access(&self, cx: &Context<Self>) -> Div {
        let page = |url: &str, label: String| { let url = url.to_string(); h_flex().child(Button::new("share-page").small().outline().icon(IconName::ExternalLink).label(label).on_click(move |_, _, cx| browse(&url, cx))) };
        let d = v_flex().gap_5();
        let d = match &self.now {
            _ if self.behind.is_none() => d.child(self.small(t!("Nothing is connected right now"), cx)),
            None if self.work.is_some() => d.child(h_flex().gap_2().child(Spinner::new()).child(self.small(t!("Looking who has access…"), cx))),
            None => d.child(h_flex().child(Button::new("share-again").small().outline().label(t!("Try again")).on_click(cx.listener(|this, _, window, cx| { this.trouble = None; this.look(window, cx) })))),
            Some(Shareable::Here(s)) => d.child(v_flex().id("share-people").role(Role::List).aria_label(t!("Who has access")).child(self.head(t!("Who has access"))).children(s.people.iter().enumerate().map(|(i, p)| self.person(i, p, s.mails, cx))).when(s.people.is_empty(), |d| d.child(self.small(t!("Nobody but you"), cx))))
                .children(self.add_part(s, cx)).map(|d| match &s.link { Some(l) => d.child(self.link_part(l, cx)), None => d.child(self.said_why(t!("Ugot cannot see whether this calendar also has an address for everybody. The page of the service shows it."), cx)) }).when(!s.page.is_empty(), |d| d.child(page(&s.page, t!("More of this at {}", self.service(cx))))),
            Some(Shareable::Ask { why }) => d.child(v_flex().gap_3().child(div().child(why.clone())).child(h_flex().child(Button::new("share-allow").small().primary().disabled(self.work.is_some()).label(t!("Continue in the browser")).on_click(cx.listener(|this, _, window, cx| this.allow(window, cx)))))),
            Some(Shareable::Elsewhere { why, page: url }) => d.child(v_flex().gap_3().child(div().child(why.clone())).when(!url.is_empty(), |d| d.child(page(url, t!("Open the page").into())))),
            Some(Shareable::No { why }) => d.child(div().child(why.clone())),
        };
        d.children(self.offers.as_ref().filter(|o| !o.list.is_empty() || !o.how.is_empty()).map(|o| self.offers_part(o, cx))).child(self.copy_part(cx))
    }
    fn copy_page(&self, mail: bool, cx: &Context<Self>) -> Div {
        let (this, o) = (cx.weak_entity(), &self.copy);
        let tick = |id: &'static str, on: bool, text: &'static str, set: fn(&mut Export, bool)| { let this = this.clone(); Tick::new(id, on, text, move |on, _, cx| { let _ = this.update(cx, |this, cx| { set(&mut this.copy, on); cx.notify() }); }).text(text.into()) };
        let spans = { let this = this.clone(); let now = self.span; Button::new("share-span").small().outline().label(span_label(SPANS[now])).accessibility_label(t!("Which days: {}", span_label(SPANS[now]))).dropdown_caret(true).dropdown_menu(move |menu, _, _| SPANS.iter().enumerate().fold(menu, |menu, (i, d)| { let this = this.clone(); menu.item(PopupMenuItem::new(span_label(*d)).checked(i == now).on_click(move |_, _, cx| { let _ = this.update(cx, |this, cx| { this.span = i; cx.notify() }); })) })) };
        let boxes = v_flex().gap_2().text_sm().child(tick("share-busy", o.only_busy, t!("Only when I am busy, nothing else"), |o, on| o.only_busy = on))
            // With only "Busy" there is nothing more to choose.
            .when(!o.only_busy, |d| d.child(tick("share-notes", o.notes, t!("Notes and links of calls"), |o, on| o.notes = on)).child(tick("share-guests", o.guests, t!("Guests, with their addresses"), |o, on| o.guests = on))
                .child(tick("share-alerts", o.alerts, t!("Alerts"), |o, on| o.alerts = on)).when(self.calendar.origin != Origin::System, |d| d.child(tick("share-private", o.private, t!("What private events say. Otherwise they are only “Busy”."), |o, on| o.private = on))));
        let written = (!o.notes && !o.only_busy).then(|| self.said_why(t!("Titles and places are in the copy as they are written, only without web addresses. A phone number or a password for a call that stands there goes along."), cx));
        let mac = (self.calendar.origin == Origin::System && !o.only_busy).then(|| h_flex().id("share-mac").test_support().items_start().gap_2().child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::TriangleAlert).xsmall().text_color(cx.theme().colors.warning))).child(div().flex_1().min_w_0().text_sm().child(t!("macOS does not say which events are private, so they are in the copy like all others."))));
        let text = if mail { t!("A new message with the calendar attached. You choose who gets it, and nothing is sent before you do.") } else { t!("A file that every calendar can read. Titles, times and places are always in it.") };
        self.ask(text.into(), [Some(h_flex().child(spans).into_any_element()), Some(boxes.into_any_element()), written.map(IntoElement::into_any_element), mac.map(IntoElement::into_any_element)].into_iter().flatten().collect(), if mail { t!("Write the message") } else { t!("Save the file…") }, cx, move |this, window, cx| this.give(mail, window, cx))
    }
}
impl Render for Share {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sharing = match &self.now { Some(Shareable::Here(s)) => Some(s), _ => None };
        let yes = |m: Mails, plain: &'static str| if m == Mails::Maybe { t!("Yes, even if they get a mail") } else { plain };
        // What the user agreed to, as they saw it.
        let agreed = |this: &Self, m: Mails| m == Mails::Maybe || m == Mails::Choice && this.mail;
        let body = match (&self.page, sharing) {
            (Page::Copy(mail), _) => self.copy_page(*mail, cx),
            (Page::Browser, _) => {
                let url = self.url.clone();
                v_flex().gap_4().child(self.small(t!("Say yes in the browser. This permission is only for sharing, and this page continues by itself."), cx)).child(h_flex().flex_wrap().gap_2().child(Spinner::new()).child(Button::new("share-open").small().outline().label(t!("Open the page again")).on_click(move |_, _, cx| browse(&url, cx)))
                    .child(Button::new("share-stop").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| { this.work = None; this.go(Page::Access, window, cx) }))))
            }
            (Page::Change(p, r), Some(s)) => { let (p, r, m) = (p.clone(), *r, s.mails); self.ask(t!("From now on {} may: {}", who::clean(p.label()), r.label()), vec![self.mails(m, false, cx)], yes(m, t!("Change||what somebody may do")), cx, move |this, window, cx| { let (said, mail) = (t!("{} has access now: {}", p.label(), r.label()), agreed(this, m)); this.act(Act::Change(p.clone(), r, mail), said, window, cx) }) }
            (Page::End(p), Some(s)) => { let (p, m) = (p.clone(), s.mails_off); self.ask(t!("{} will not see this calendar any more.", who::clean(p.label())), vec![self.mails(m, false, cx)], yes(m, t!("Take the access away")), cx, move |this, window, cx| { let (said, mail) = (t!("{} has no access any more", p.label()), agreed(this, m)); this.act(Act::End(p.clone(), mail), said, window, cx) }) }
            (Page::Link(to), Some(Sharing { link: Some(l), .. })) => match *to {
                Some(r) => {
                    let more = [(l.roles.len() > 1).then(|| h_flex().child(self.rights("share-link-role", t!("What everybody sees").into(), r, &l.roles, cx, |this, r, window, cx| this.go(Page::Link(Some(r)), window, cx))).into_any_element()), Some(self.warning(l, r, cx).into_any_element())].into_iter().flatten().collect();
                    self.ask(if l.public { t!("Make this calendar public?").into() } else { t!("Make an address for this calendar?").into() }, more, if l.public { t!("Make it public") } else { t!("Make the address") }, cx, move |this, window, cx| this.act(Act::Link(Some(r)), t!("The address is there now").into(), window, cx))
                }
                None => self.ask(if l.public { t!("The calendar becomes private again, and its address leads nowhere. Whoever has a copy keeps it.").into() } else { t!("The address leads nowhere from then on. A new one is another address, and whoever has a copy keeps it.").into() }, vec![], if l.public { t!("Make it private") } else { t!("Take the address away") }, cx, |this, window, cx| this.act(Act::Link(None), t!("The address is gone").into(), window, cx)),
            },
            _ => self.access(cx),
        };
        v_flex().id("share").test_support().track_focus(&self.focus).gap_4()
            .children(self.said(Spot::Top, cx)).child(body)
    }
}
