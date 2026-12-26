//! In Settings, under an account on a server of one's own: how that server is, and the devices it lets in.

use super::connect::Purpose;
use super::{phone::{picture, Code}, tick::yes_no};
use crate::{services::Services, theme::px};
use gpui_kit::{assets::IconName, component::{button::{Button, ButtonVariants}, h_flex, input::{Input, InputEvent, InputState}, spinner::Spinner, v_flex, ActiveTheme, Icon, Sizable}, prelude::FluentBuilder, *};
use std::{rc::Rc, time::{Duration, Instant}};
use ugot_core::Account;
use ugot_mail::server::{Device, Now};

pub enum DevicesEvent { Connect(Purpose) }

struct Shown { code: String, picture: Option<Rc<Code>>, until: Instant }

pub struct Devices {
    services: Services,
    pub account: Account,
    /// Where the server is asked. Without it, this computer may not manage it.
    at: Option<String>,
    now: Option<Now>,
    code: Entity<InputState>,
    /// A device is about to be added, and whether it may manage the server too.
    adding: bool,
    trusted: bool,
    shown: Option<Shown>,
    removing: Option<String>,
    busy: bool,
    note: Option<String>,
    poll: Option<Task<()>>,
    work: Option<Task<()>>,
    _sub: Subscription,
}
impl EventEmitter<DevicesEvent> for Devices {}

/// "today", in whole days.
fn last_used(d: &Device, now: i64) -> String {
    match d.used.map(|u| (now / 1000 - u).max(0) / 86_400) {
        None => t!("never used").into(),
        Some(0) => t!("used today").into(),
        Some(n) => n!(n as usize, "used {n} day ago", "used {n} days ago"),
    }
}

impl Devices {
    pub fn new(services: Services, account: Account, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let at = services.engine.as_ref().and_then(|e| e.manages(&account));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("abcd-efgh"));
        let _sub = cx.subscribe_in(&code, window, |this, _, e: &InputEvent, window, cx| if matches!(e, InputEvent::PressEnter { .. }) { this.manage(window, cx) });
        let mut this = Self { services, account, at, now: None, code, adding: false, trusted: false, shown: None, removing: None, busy: false, note: None, poll: None, work: None, _sub };
        this.look(cx);
        this
    }
    /// Now and every few seconds, so that a device that comes in is seen to come in, and trouble is seen to end.
    fn look(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(at)) = (self.services.engine.clone(), self.at.clone()) else { return };
        self.poll = Some(cx.spawn(async move |this, cx| loop {
            let r = engine.server_now(at.clone()).await;
            let Ok(quick) = this.update(cx, |this, cx| {
                match r {
                    Ok(n) => {
                        // The code has done its work.
                        if this.now.as_ref().is_some_and(|o| n.devices.len() > o.devices.len()) { this.shown = None }
                        (this.now, this.note) = (Some(n), None)
                    }
                    Err(e @ ugot_mail::Error::SignIn(_)) => { (this.now, this.at, this.note) = (None, None, Some(e.to_string())) }
                    Err(e) => (this.now, this.note) = (None, Some(e.to_string())),
                }
                if this.shown.as_ref().is_some_and(|s| s.until < Instant::now()) { this.shown = None }
                cx.notify();
                this.at.is_some().then_some(this.shown.is_some() || !this.now.as_ref().is_some_and(|n| n.up && n.signed_in))
            }) else { return };
            let Some(quick) = quick else { return };
            cx.background_executor().timer(Duration::from_secs(if quick { 2 } else { 10 })).await;
        }));
    }
    fn run<T: 'static>(&mut self, f: impl std::future::Future<Output = ugot_mail::Result<T>> + 'static, window: &mut Window, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static) {
        if self.busy { return }
        (self.busy, self.note) = (true, None);
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = f.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match r { Ok(v) => done(this, v, window, cx), Err(e) => this.note = Some(e.to_string()) }
                cx.notify();
            });
        }));
        cx.notify();
    }
    /// A computer that gets its mail there already becomes one that manages it.
    fn manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), code) = (self.services.engine.clone(), self.code.read(cx).value().trim().to_string()) else { return };
        if code.is_empty() { self.note = Some(t!("Enter the code").into()); return cx.notify() }
        let a = self.account.clone();
        self.run(async move { engine.manage_server(&a, code, crate::words::computer()).await }, window, cx, |this, (), window, cx| {
            this.code.update(cx, |s, cx| s.set_value("", window, cx));
            this.at = this.services.engine.as_ref().and_then(|e| e.manages(&this.account));
            this.look(cx)
        })
    }
    fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(at)) = (self.services.engine.clone(), self.at.clone()) else { return };
        let manages = self.trusted;
        self.run(async move { engine.invite_device(at, manages).await }, window, cx, |this, i, _, cx| {
            (this.adding, this.trusted) = (false, false);
            this.shown = Some(Shown { picture: Code::of(&i.link).map(Rc::new), code: i.code.to_uppercase(), until: Instant::now() + Duration::from_secs(i.seconds) });
            this.look(cx)
        })
    }
    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(at)) = (self.services.engine.clone(), self.at.clone()) else { return };
        self.removing = None;
        self.run(async move { engine.remove_device(at, id).await }, window, cx, |this, (), _, cx| this.look(cx))
    }

    // ----------------------------------------------------------- drawing

    fn device(&self, d: &Device, others: bool, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (id, sure) = (d.id.clone(), self.removing.as_deref() == Some(&d.id));
        let about = [d.you.then(|| crate::words::here_big().to_string()), Some(last_used(d, ugot_core::now_ms())), if d.removing { Some(t!("cut off, but not removed for good yet").into()) } else { d.manages.then(|| t!("manages the server").into()) }].into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        v_flex().gap_1()
            .child(h_flex().flex_wrap().justify_end().gap_2().child(v_flex().flex_1().min_w(px(170.)).child(div().truncate().child(d.name.clone())).child(div().text_xs().text_color(c.muted_foreground).child(about)))
                .when(sure, |d| d.child(Button::new("keep-device").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| { this.removing = None; cx.notify() }))))
                .child(Button::new(SharedString::from(format!("device-{id}"))).small().map(|b| if sure { b.danger() } else { b.ghost() }).label(t!("Remove")).accessibility_label(t!("Remove {}", d.name))
                    .on_click(cx.listener(move |this, _, window, cx| if sure { this.remove(id.clone(), window, cx) } else { this.removing = Some(id.clone()); cx.notify() }))))
            .when(sure, |e| e.child(div().text_xs().text_color(c.muted_foreground).child(match (d.you, others) {
                (true, true) => t!("This computer then gets no mail from this server any more."),
                (true, false) => t!("This computer then gets no mail from this server any more, and nobody can manage it until somebody uses the new setup code from its log."),
                _ if d.manages => t!("It gets no mail from this server any more, and codes that it made stop working. What it has already stays on it. It may have let others in, so look for devices here that you do not know, and remove those too."),
                _ => t!("It gets no mail from this server any more, from now on. What it has already stays on it."),
            })))
    }
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let small = |t: String| div().text_xs().text_color(c.muted_foreground).child(t);
        let host = self.at.as_deref().map(ugot_mail::server::place).unwrap_or(&self.account.settings.incoming.host).to_string();
        let panel = v_flex().id("devices-card").test_support().gap_3().p_4().rounded_lg().bg(c.muted)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("Devices on {host}")))
            .children(self.note.clone().map(|n| div().id("devices-note").role(Role::Alert).aria_label(n.clone()).text_color(c.danger).child(n).test_support()));
        if self.at.is_none() {
            return panel.child(t!("This computer gets its mail there, but may not manage the server yet. Enter a code from the server’s page, or its admin password."))
                .child(h_flex().gap_2().child(Input::new(&self.code).small().mask_toggle().aria_label(t!("Code"))).child(Button::new("manage").flex_none().small().primary().loading(self.busy).label(t!("Continue")).on_click(cx.listener(|this, _, window, cx| this.manage(window, cx)))))
        }
        let Some(now) = &self.now else {
            return if self.note.is_none() { panel.child(Spinner::new()) } else { panel.child(h_flex().child(Button::new("ask-again").small().outline().label(t!("Try again")).on_click(cx.listener(|this, _, _, cx| { this.note = None; this.look(cx); cx.notify() })))) }
        };
        let out = !now.signed_in;
        let bad = now.trouble.clone().or_else(|| (now.up && out).then(|| t!("Your server is not signed in to Proton, so no mail comes.").into())).or_else(|| (!now.up).then(|| t!("Proton Mail Bridge is not running on the server. It starts again by itself, so try again in a minute.").into()));
        let list: Vec<_> = now.devices.iter().map(|d| self.device(d, now.others, cx)).collect();
        panel
            .children(bad.map(|t| div().id("devices-trouble").role(Role::Alert).aria_label(t.clone()).text_color(c.danger).child(t).test_support()))
            .when(now.up && out, |d| { let a = self.account.clone(); d.child(h_flex().child(Button::new("proton-again").small().primary().label(t!("Sign in to Proton")).on_click(cx.listener(move |_, _, _, cx| cx.emit(DevicesEvent::Connect(Purpose::SignIn(a.clone()))))))) })
            .children(now.sync.filter(|s| *s < 1.).map(|s| small(t!("Mail is coming from Proton: {}%", (s * 100.) as u32))))
            .children(now.update.as_ref().map(|(v, needed)| div().when(!needed, |d| d.text_xs().text_color(c.muted_foreground)).child(if *needed { t!("Proton requires version {v} of Bridge. Update the server, as its README says, or mail stops.") } else { t!("Version {v} of Proton Mail Bridge is out. The server gets it with its next update.") })))
            .children(list)
            .map(|d| match &self.shown {
                Some(s) => d.child(v_flex().id("device-link").test_support().gap_2().items_center().p_4().rounded_lg().border_1().border_color(c.border).bg(c.background)
                    .child(div().text_center().child(t!("On the new device, add an account in Ugot, choose Proton Mail and “On a server”. Enter {host} there, and then this code:")))
                    .child(div().id("device-code").role(Role::Label).aria_label(s.code.clone()).text_center().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(s.code.clone()).test_support())
                    .children(s.picture.clone().map(|p| picture(p, t!("The code for the new device"))))
                    .child(small(t!("The picture holds both. It works once, within 10 minutes. Show it to nobody else: whoever uses it reads your mail.").into()).text_center())
                    .child(Button::new("hide-code").small().ghost().label(t!("Done")).on_click(cx.listener(|this, _, _, cx| { this.shown = None; cx.notify() })))),
                None if self.adding => d.child(v_flex().id("new-device").test_support().gap_3().p_4().rounded_lg().border_1().border_color(c.border).bg(c.background)
                    .child(v_flex().gap_1()
                        .child(yes_no("device-manages", self.trusted, t!("It may also manage the server"), { let this = cx.entity(); move |on, _, cx| this.update(cx, |this, cx| { this.trusted = *on; cx.notify() }) }))
                        .child(small(t!("It can then add and remove devices, and sign in to Proton there.").into())))
                    .child(h_flex().flex_wrap().gap_2().child(Button::new("make-code").small().primary().loading(self.busy).label(t!("Show the code")).on_click(cx.listener(|this, _, window, cx| this.invite(window, cx))))
                        .child(Button::new("add-nothing").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| { (this.adding, this.trusted) = (false, false); cx.notify() }))))),
                None => d.child(h_flex().child(Button::new("add-device").small().outline().icon(IconName::Plus).label(t!("Add a device")).on_click(cx.listener(|this, _, _, cx| { this.adding = true; cx.notify() })))),
            })
            .when(now.bridge.len() > 1, |d| d.child(h_flex().gap_1().child(Icon::new(IconName::Info).xsmall().text_color(c.muted_foreground)).child(small(format!("Proton Mail Bridge {}", now.bridge)))))
    }
}

#[cfg(test)]
mod tests {
    use super::{last_used, Device};
    #[test]
    fn when_a_device_was_there_last() {
        let d = |used| Device { id: "a".into(), name: "Phone".into(), created: 0, used, you: false, manages: false, removing: false };
        let now = 10 * 86_400_000;
        assert_eq!([None, Some(10 * 86_400), Some(9 * 86_400), Some(7 * 86_400 - 1), Some(99 * 86_400)].map(|u| last_used(&d(u), now)), ["never used", "used today", "used 1 day ago", "used 3 days ago", "used today"]);
    }
}
