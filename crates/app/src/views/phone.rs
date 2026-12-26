//! "Set up your phone": which accounts, then a code for its camera, then the question whether it is really that phone.
//! What the two say to each other is in `ugot_mail::pair`.

use super::{connect::Purpose, tick::{yes_no, Tick}};
use crate::{services::Services, theme::px};
use gpui_kit::{assets::IconName, component::{button::{Button, ButtonVariants}, h_flex, spinner::Spinner, v_flex, ActiveTheme, Disableable, Icon, Sizable}, prelude::FluentBuilder, *};
use std::collections::HashSet;
use ugot_core::Account;
use ugot_mail::pair::{only_nearby, way, Answer, Chosen, End, Step, Took, Way};

actions!(phone, [Back]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Back, Some("Phone"))]) }

pub enum PhoneEvent { Close, Connect(Purpose) }

/// The dark squares of the code, a side at a time.
pub(super) struct Code { side: usize, dark: Vec<bool> }
impl Code {
    pub(super) fn of(text: &str) -> Option<Self> {
        let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
        let n = q.size();
        Some(Self { side: n as usize, dark: (0..n * n).map(|i| q.get_module(i % n, i / n)).collect() })
    }
    fn at(&self, x: usize, y: usize) -> bool { x < self.side && y < self.side && self.dark[y * self.side + x] }
}
/// The empty margin a camera needs around it, in squares, and the size of one.
const MARGIN: usize = 4;
const DOT: f32 = 5.;

/// Always dark on white, whatever the theme: not every camera reads it the other way round.
pub(super) fn picture(code: std::rc::Rc<Code>, what: &'static str) -> impl IntoElement {
    let side = gpui_kit::px((code.side + 2 * MARGIN) as f32 * DOT);
    div().id("phone-code").role(Role::Image).aria_label(what).size(side).rounded_lg().bg(white()).child(canvas(|_, _, _| (), move |b, _, window, _| {
        for y in 0..code.side { for x in 0..code.side { if code.at(x, y) {
            // A little into the next one, so that no light line shows between them on screens with odd scaling.
            let over = |next: bool| if next { 0.5 } else { 0. };
            let at = |n: usize| gpui_kit::px((n + MARGIN) as f32 * DOT);
            window.paint_quad(fill(Bounds::new(b.origin + point(at(x), at(y)), size(gpui_kit::px(DOT + over(code.at(x + 1, y))), gpui_kit::px(DOT + over(code.at(x, y + 1))))), black()));
        } } }
    }).size_full()).test_support()
}

enum Stage { Choosing, Waiting(std::rc::Rc<Code>), Asking { phone: String, code: String }, Sending { phone: String }, Done(Took),
    /// Why it came to nothing, and whether the network may be the reason.
    Over(String, bool) }

pub struct Phone {
    services: Services,
    accounts: Vec<(Account, Way)>,
    off: HashSet<i64>,
    /// Accounts whose device password goes along.
    lent: HashSet<i64>,
    /// Those whose own server makes a password for the phone.
    served: HashSet<i64>,
    /// The addresses for which it did not.
    without: Vec<String>,
    stage: Stage,
    answer: Option<Answer>,
    /// Holds the open port. Without it, nothing listens.
    work: Option<Task<()>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}
impl EventEmitter<PhoneEvent> for Phone {}

fn ended(e: End) -> String {
    match e {
        End::Nobody => t!("No phone came, so the code is no longer valid."),
        End::Attempts => t!("Something in your network tried to get in without the right code, so Ugot stopped. Nothing was sent."),
        End::Unanswered => t!("Nobody answered in time. Nothing was sent."),
        End::Refused => t!("You refused. Nothing was sent."),
        End::Gone => t!("Your phone hung up before anything was sent. Keep Ugot open on it until it is done."),
        End::Unsure => t!("The accounts were sent, but your phone did not say that they arrived. Look there whether you see them."),
    }.into()
}

impl Phone {
    pub fn new(services: Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let accounts: Vec<_> = services.store.accounts().unwrap_or_default().into_iter().map(|a| { let w = way(&a); (a, w) }).collect();
        let served = accounts.iter().filter(|(a, w): &&(Account, Way)| *w == Way::OwnPassword && services.engine.as_ref().is_some_and(|e| e.manages(a).is_some())).map(|(a, _)| a.id).collect();
        Self { services, accounts, off: HashSet::new(), lent: HashSet::new(), served, without: vec![], stage: Stage::Choosing, answer: None, work: None, focus, scroll: ScrollHandle::new() }
    }
    fn chosen(&self) -> Vec<Chosen> {
        self.accounts.iter().filter(|(a, w)| !matches!(w, Way::Stays { .. }) && !self.off.contains(&a.id)).map(|(a, _)| Chosen { account: a.id, password: self.lent.contains(&a.id) }).collect()
    }
    fn go(&mut self, stage: Stage, cx: &mut Context<Self>) { self.stage = stage; self.scroll.set_offset(point(px(0.), px(0.))); cx.notify() }
    fn back(&mut self, cx: &mut Context<Self>) {
        (self.work, self.answer) = (None, None);
        if matches!(self.stage, Stage::Choosing | Stage::Done(_)) { cx.emit(PhoneEvent::Close) } else { self.go(Stage::Choosing, cx) }
    }
    fn show_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(engine) = self.services.engine.clone() else { return };
        #[allow(unused_mut)]
        let mut offer = None;
        // A test must not open a port to the network.
        #[cfg(feature = "driver")]
        if std::env::var_os("UGOT_TEST_PHONE").is_some() { offer = Some(engine.offer_at(vec![std::net::Ipv4Addr::LOCALHOST], self.chosen(), Default::default())) }
        let offer = match offer.unwrap_or_else(|| engine.offer(self.chosen())) { Ok(o) => o, Err(e) => return self.go(Stage::Over(e.to_string(), false), cx) };
        let Some(code) = Code::of(&offer.link) else { return };
        self.answer = Some(offer.answer);
        let mut steps = offer.steps;
        self.work = Some(cx.spawn(async move |this, cx| while let Some(s) = steps.next().await {
            let Ok(()) = this.update(cx, |this, cx| this.go(match s { Step::Without(who) => { this.without = who; return } Step::Asks { phone, code } => Stage::Asking { phone, code }, Step::Done(t) => Stage::Done(t), Step::Ended(e) => { let net = e == End::Nobody; Stage::Over(ended(e), net) } }, cx)) else { return };
        }));
        self.go(Stage::Waiting(code.into()), cx)
    }
    fn decide(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if let Some(a) = self.answer.take() { a.give(allow) }
        if let (true, Stage::Asking { phone, .. }) = (allow, &self.stage) { let phone = phone.clone(); self.go(Stage::Sending { phone }, cx) }
    }

    // ----------------------------------------------------------- drawing

    fn heading(&self, title: &str, text: &str, cx: &App) -> Div {
        v_flex().gap_1().child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string())).child(div().text_color(cx.theme().muted_foreground).child(text.to_string()))
    }
    fn warning(&self, title: &str, text: &str, cx: &App) -> impl IntoElement {
        let c = cx.theme().colors;
        h_flex().id("phone-warning").role(Role::Alert).aria_label(format!("{title}. {text}")).items_start().gap_3().p_4().rounded_lg().border_1().border_color(c.warning).bg(c.warning.opacity(0.08))
            .child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::Info).text_color(c.warning)))
            .child(v_flex().flex_1().min_w_0().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_string())).child(text.to_string()))
            .test_support()
    }
    fn choose_page(&self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (stay, go): (Vec<_>, Vec<_>) = self.accounts.iter().cloned().partition(|(_, w)| matches!(w, Way::Stays { .. }));
        let small = move |t: String| div().text_xs().text_color(c.muted_foreground).child(t);
        let name = move |a: &Account| v_flex().min_w_0().child(div().truncate().font_weight(FontWeight::MEDIUM).child(a.title().to_string())).when(!a.label.is_empty(), |d| d.child(div().truncate().text_xs().text_color(c.muted_foreground).child(a.email.clone())));
        let none = self.chosen().is_empty();
        v_flex().gap_5()
            .child(self.heading(t!("Set up your phone"), t!("Scan a code with Ugot on your phone, and your accounts are there too. Your mail comes from the mail servers, as here."), cx))
            .when(!go.is_empty(), |d| d.child(self.warning(t!("Whoever scans the code gets into these accounts"), t!("Do this only with your own phone, and let nobody take a picture of the screen."), cx)))
            .child(v_flex().gap_3().children(go.into_iter().map(|(a, w)| {
                let (id, on) = (a.id, !self.off.contains(&a.id));
                let about = match w {
                    Way::SignIn => Some(t!("Your phone asks you to sign in at {}. That sign-in belongs to one device, so it is not copied.", if a.provider == ugot_core::Provider::Google { "Google" } else { "Microsoft" })),
                    Way::OwnPassword if self.served.contains(&id) => Some(t!("Your server with Bridge makes a password for your phone, and Ugot sends it along. You can remove the phone there later.").into()),
                    Way::OwnPassword if !self.lent.contains(&id) => Some(t!("Your phone asks for a device password of its own. You get it from your server with Bridge.").into()),
                    Way::OwnPassword => Some(t!("Both devices then have the same device password. If you lose the phone, you have to block it for this computer too.").into()),
                    _ => None,
                };
                h_flex().items_start().gap_3()
                    .child(Tick::new(("account", id as usize), on, a.title().to_string(), { let this = cx.entity(); move |on, _, cx| this.update(cx, |this, cx| { if on { this.off.remove(&id); } else { this.off.insert(id); } cx.notify() }) }))
                    .child(v_flex().flex_1().min_w_0().gap_1().child(name(&a))
                        .when(on, |d| d.children(about.map(small)).when(only_nearby(&a), |d| d.child(small(t!("Its mail server is in your own network. Elsewhere your phone does not reach it.").into())))
                            .when(w == Way::OwnPassword && !self.served.contains(&id), |d| d.child(yes_no(("lend", id as usize), self.lent.contains(&id), t!("Send the device password of this computer instead"), { let this = cx.entity();
                                move |on, _, cx| this.update(cx, |this, cx| { if *on { this.lent.insert(id); } else { this.lent.remove(&id); } cx.notify() }) })))))
            })))
            .when(!stay.is_empty(), |d| d.child(v_flex().gap_3().p_4().rounded_lg().bg(c.muted).child(div().font_weight(FontWeight::SEMIBOLD).child(t!("These cannot come along"))).children(stay.into_iter().map(|(a, w)| {
                let bridge = w == Way::Stays { bridge: true };
                v_flex().gap_1().child(name(&a)).child(small(if bridge { t!("Proton Mail Bridge runs on this computer, and your phone cannot reach it. With Bridge on a server, Proton Mail works on your phone too.") } else { t!("Its mail server runs on this computer, and your phone cannot reach it.") }.into()))
                    .when(bridge, |d| d.child(h_flex().pt_1().child(Button::new(("to-server", a.id as usize)).small().outline().label(t!("Use a server with Bridge")).on_click(cx.listener(move |_, _, _, cx| cx.emit(PhoneEvent::Connect(Purpose::ToServer(a.clone()))))))))
            }))))
            .child(v_flex().gap_2()
                .child(small(t!("Your phone and this computer have to be in the same Wi-Fi, or both in Tailscale. They talk to each other directly and encrypted. No server is in between.").into()))
                .when(cfg!(windows), |d| d.child(small(t!("Windows may ask whether Ugot may accept connections. Allow it for private networks, or your phone does not get through.").into()))))
            .child(Button::new("show-code").primary().w_full().disabled(none).label(t!("Show the code")).on_click(cx.listener(|this, _, window, cx| this.show_code(window, cx))))
    }
    fn wait_page(&self, code: std::rc::Rc<Code>, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        v_flex().gap_5()
            .child(self.heading(t!("Scan this with your phone"), t!("Open Ugot on your phone and scan the code there. It is valid once, for two minutes."), cx))
            .child(h_flex().justify_center().child(picture(code, t!("The code for your phone"))))
            .child(v_flex().gap_1().text_xs().text_color(c.muted_foreground).child(div().font_weight(FontWeight::SEMIBOLD).child(t!("Your phone finds nothing?"))).child(self.hints()))
            .child(h_flex().child(Button::new("stop").outline().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| this.back(cx)))))
    }
    fn hints(&self) -> &'static str {
        if cfg!(windows) { t!("Both have to be in the same Wi-Fi. Guest networks often keep devices apart. In Windows, the firewall has to let Ugot through in private networks.") }
        else { t!("Both have to be in the same Wi-Fi. Guest networks often keep devices apart. If this computer has a firewall, it has to let Ugot accept connections.") }
    }
    fn ask_page(&self, phone: &str, code: &str, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let n = self.chosen().len();
        v_flex().gap_5()
            .child(self.heading(t!("Is this your phone?"), &n!(n, "“{phone}” wants one of your accounts.", "“{phone}” wants {n} of your accounts."), cx))
            .child(v_flex().items_center().gap_2().p_4().rounded_lg().bg(c.muted).child(div().text_xs().text_color(c.muted_foreground).child(t!("The number on your phone")))
                .child(div().id("phone-number").role(Role::Label).aria_label(code.to_string()).text_size(px(40.)).font_weight(FontWeight::SEMIBOLD).child(code.to_string()).test_support()))
            .child(self.warning(t!("Compare the numbers"), t!("Allow it only if your phone shows exactly this number. Otherwise somebody else has scanned the code."), cx))
            .child(h_flex().gap_2().child(Button::new("allow").primary().label(t!("Allow")).on_click(cx.listener(|this, _, window, cx| this.decide(true, window, cx))))
                .child(Button::new("refuse").outline().label(t!("Refuse")).on_click(cx.listener(|this, _, window, cx| this.decide(false, window, cx)))))
    }
    fn done_page(&self, t: Took, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let rest = [(t.already > 0).then(|| n!(t.already, "It already had one of them, which stayed as it was.", "It already had {n} of them, which stayed as they were.")), (t.refused > 0).then(|| n!(t.refused, "It could not store one of them. Add that one there by hand.", "It could not store {n} of them. Add those there by hand."))];
        let asks = self.accounts.iter().any(|(a, w)| !self.off.contains(&a.id) && (*w == Way::SignIn || *w == Way::OwnPassword && !self.lent.contains(&a.id) && !self.served.contains(&a.id)));
        v_flex().gap_5()
            .child(self.heading(t!("Your phone is set up"), &n!(t.added, "It has got one account.", "It has got {n} accounts."), cx))
            .children(rest.into_iter().flatten().map(|t| div().child(t)))
            .when(!self.without.is_empty(), |d| d.child(self.warning(t!("One password is missing"), &t!("The server with Bridge did not answer, so there is no password for {} yet. Your phone asks for one, which you get on the server’s page.", self.without.join(", ")), cx)))
            .when(asks && t.added > 0, |d| d.child(div().text_color(c.muted_foreground).child(t!("For some of them your phone now asks you to sign in, one after another."))))
            .child(h_flex().child(Button::new("phone-done").primary().label(t!("Done")).on_click(cx.listener(|this, _, _, cx| this.back(cx)))))
    }
}

impl Render for Phone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.stage {
            Stage::Choosing => self.choose_page(cx),
            Stage::Waiting(code) => self.wait_page(code.clone(), cx),
            Stage::Asking { phone, code } => { let (phone, code) = (phone.clone(), code.clone()); self.ask_page(&phone, &code, cx) }
            Stage::Sending { phone } => v_flex().gap_5().child(self.heading(t!("Sending the accounts"), &t!("Leave Ugot open on “{phone}”."), cx)).child(Spinner::new()),
            Stage::Done(t) => self.done_page(*t, cx),
            Stage::Over(why, net) => v_flex().gap_5()
                .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(t!("Your phone is not set up")))
                .child(div().id("phone-over").role(Role::Alert).aria_label(why.clone()).child(why.clone()).test_support())
                .when(*net, |d| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child(self.hints())))
                .child(h_flex().gap_2().child(Button::new("again-code").primary().label(t!("Show a new code")).on_click(cx.listener(|this, _, window, cx| this.show_code(window, cx)))).child(Button::new("other-accounts").outline().label(t!("Back")).on_click(cx.listener(|this, _, _, cx| this.back(cx))))),
        };
        v_flex().size_full().bg(cx.theme().background).key_context("Phone").track_focus(&self.focus).on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            .child(h_flex().h(px(52.)).flex_none().pl(px(if cfg!(target_os = "macos") { 84. } else { 16. })).map(crate::window::strip)
                .child(Button::new("back").ghost().small().icon(IconName::ArrowLeft).tooltip(t!("Back  ESC")).accessibility_label(t!("Back")).on_click(cx.listener(|this, _, _, cx| this.back(cx)))))
            .child(div().id("phone-body").test_support().track_scroll(&self.scroll).flex_1().min_h_0().overflow_y_scroll().child(v_flex().w_full().items_center().pt(px(40.)).pb(px(48.)).child(v_flex().id("phone-page").test_support().w(px(456.)).child(body))))
    }
}

#[cfg(test)]
mod tests {
    use super::Code;
    #[test]
    fn the_code_has_dark_corners_and_nothing_outside() {
        let c = Code::of("ugot://pair?v=1&a=192.168.1.5&p=50123#x").unwrap();
        assert!(c.at(0, 0) && c.at(c.side - 1, 0) && c.at(0, c.side - 1) && !c.at(c.side, 0) && !c.at(0, c.side));
    }
}
