//! Settings: how the list behaves, notifications, blocked senders and the default mail app.

use super::daily::{After, Ways};
use super::settings::{Settings, SettingsEvent};
use super::tick::yes_no;
use crate::notify::{clock, Badge, Prefs};
use crate::theme::px;
use crate::system;
use ugot_core::{Event, Role as Box_};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

impl Settings {
    fn ways(&self) -> Ways { self.services.store.setting("ways").ok().flatten().unwrap_or_default() }
    fn set_ways(&mut self, f: impl FnOnce(&mut Ways), cx: &mut Context<Self>) {
        let mut w = self.ways();
        f(&mut w);
        if let Err(e) = self.services.store.set_setting("ways", &w) { cx.emit(SettingsEvent::Say(e.to_string())) }
        self.services.store.emit(Event::Changed);
        cx.notify();
    }
    fn set_prefs(&mut self, f: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        let mut p = Prefs::load(&self.services.store);
        f(&mut p);
        if let Err(e) = p.save(&self.services.store) { cx.emit(SettingsEvent::Say(e.to_string())) }
        cx.notify();
    }

    pub(super) fn mail_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (w, p) = (self.ways(), Prefs::load(&self.services.store));
        let title = |t: &'static str| div().font_weight(FontWeight::MEDIUM).child(t);
        let hint = |t: &str| div().text_color(c.muted_foreground).child(t.to_string());
        let part = || v_flex().gap_3().pt_4().border_t_1().border_color(c.border);
        let row = |t: &'static str, choices: Vec<Button>| v_flex().gap_2().child(t).child(h_flex().flex_wrap().gap_2().children(choices));
        let after = [(After::Next, "after-next", t!("Next one")), (After::Previous, "after-previous", t!("Previous one")), (After::List, "after-list", t!("Only the list"))].map(|(v, id, label)|
            Button::new(id).small().label(label).selected(w.after == v).on_click(cx.listener(move |this, _, _, cx| this.set_ways(|w| w.after = v, cx))));
        let rows = [(false, "roomy", t!("Comfortable")), (true, "compact", t!("Compact"))].map(|(v, id, label)| Button::new(id).small().label(label).selected(w.compact == v).on_click(cx.listener(move |this, _, _, cx| this.set_ways(|w| w.compact = v, cx))));
        let badge = [(Badge::Primary, "badge-primary", t!("First tab")), (Badge::All, "badge-all", t!("Whole inbox")), (Badge::Off, "badge-off", t!("Off"))].map(|(v, id, label)| Button::new(id).small().label(label).selected(p.badge == v).on_click(cx.listener(move |this, _, _, cx| this.set_prefs(|p| p.badge = v, cx))));
        let time = |id: &'static str, now: u32, set: fn(&mut Prefs, u32), cx: &mut Context<Self>| h_flex().gap_1()
            .child(Button::new(SharedString::from(format!("{id}-less"))).ghost().xsmall().label("−").accessibility_label(t!("Half an hour earlier")).on_click(cx.listener(move |this, _, _, cx| this.set_prefs(|p| set(p, (now + 1410) % 1440), cx))))
            .child(div().w(px(40.)).text_center().child(clock(now)))
            .child(Button::new(SharedString::from(format!("{id}-more"))).ghost().xsmall().label("+").accessibility_label(t!("Half an hour later")).on_click(cx.listener(move |this, _, _, cx| this.set_prefs(|p| set(p, (now + 30) % 1440), cx))));
        let quiet = p.quiet.then(|| h_flex().flex_wrap().gap_2().child(t!("From||a time")).child(time("from", p.from, |p, v| p.from = v, cx)).child(t!("until||a time")).child(time("until", p.until, |p, v| p.until = v, cx)));
        let accounts = self.services.store.accounts().unwrap_or_default();
        let blocked = self.services.store.blocked().unwrap_or_default();

        v_flex().gap_4()
            .child(title(t!("The list")))
            .child(row(t!("After archiving or deleting, show"), after.into()))
            .child(row(t!("Lines"), rows.into()))
            .child(yes_no("resume", w.resume, t!("Start where I left off"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_ways(|w| w.resume = v, cx) })))
            .child(part().child(title(t!("Sending")))
                .child(row(t!("Time to take back a message after sending"), super::later::undo_choices(&self.services.store, cx)))
                .child(hint(t!("Undo brings it back to change it. When off, a message leaves at once."))))
            .child(part().child(title(t!("Notifications")))
                .child(yes_no("notify", p.on, t!("Tell me about new mail"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_prefs(|p| p.on = v, cx) })))
                .when(p.on, |d| d.when(accounts.len() > 1, |d| d.child(h_flex().flex_wrap().pl_4().gap_x_4().gap_y_2().children(accounts.iter().map(|a| { let id = a.id; yes_no(("notify", id as usize), !p.silent.contains(&id), &a.title(), cx.listener(move |this, v: &bool, _, cx| { let v = *v; this.set_prefs(|p| { p.silent.retain(|x| *x != id); if !v { p.silent.push(id) } }, cx) })) }))))
                    .child(yes_no("discreet", p.discreet, t!("Show only who wrote, not what"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_prefs(|p| p.discreet = v, cx) })))
                    .child(yes_no("quiet", p.quiet, t!("Quiet hours"), cx.listener(|this, v: &bool, _, cx| { let v = *v; this.set_prefs(|p| p.quiet = v, cx) })))
                    .children(quiet)
                    .when(p.quiet, |d| d.child(hint(t!("Alerts of events in the calendar are silent in these hours too.")))))
                .child(hint(t!("Muted conversations, blocked senders and spam never notify.")))
                .when(cfg!(not(target_os = "macos")), |d| d.child(yes_no("stay", self.services.store.setting::<bool>("stay").ok().flatten().unwrap_or(false), t!("Keep getting mail after the window is closed"), cx.listener(|this, v: &bool, _, cx| { if let Err(e) = this.services.store.set_setting("stay", v) { cx.emit(SettingsEvent::Say(e.to_string())) } cx.notify() })))
                    .child(hint(&t!("Snoozed mail, messages for later and alerts of events need this too. Start Ugot again to see its window. {} quits.", crate::keys::label("ugot::Quit")))))
                .child(row(crate::words::count(), badge.into())))
            .child(part().child(title(t!("Blocked senders")))
                .when(blocked.is_empty(), |d| d.child(hint(&crate::keys::tip(t!("Nobody. To block someone, right-click a conversation or use the command palette on it."), "palette"))))
                .children(blocked.into_iter().enumerate().map(|(i, b)| h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(b.email.clone())).child(div().flex_none().text_color(c.muted_foreground).child(if b.goes_to == Box_::Spam { t!("to Spam") } else { t!("to Trash") }))
                    .child(Button::new(("unblock", i)).small().label(t!("Unblock")).on_click(cx.listener(move |this, _, _, cx| { if let Err(e) = this.services.store.unblock(&b.email) { cx.emit(SettingsEvent::Say(e.to_string())) } cx.notify() }))))))
            .when(!crate::TRIAL, |d| d.child(part().child(title(t!("Default mail app"))).map(|d| match system::default_mail_app() {
                None => d.child(hint(t!("Available in the installed app."))),
                Some((_, true)) => d.child(hint(t!("Mail addresses in other apps open in Ugot."))),
                Some((name, false)) => d.child(h_flex().flex_wrap().gap_3().child(div().flex_1().min_w(px(180.)).text_color(c.muted_foreground).child(t!("Mail addresses in other apps open in {name}.")))
                    .child(Button::new("default-app").small().label(t!("Use Ugot")).on_click(cx.listener(|_, _, window, cx| {
                        let (tx, rx) = futures::channel::oneshot::channel();
                        let tx = std::cell::RefCell::new(Some(tx));
                        system::become_default(move |e| if let Some(tx) = tx.borrow_mut().take() { let _ = tx.send(e); });
                        cx.spawn_in(window, async move |this, cx| { let e = rx.await.ok().flatten(); let _ = this.update(cx, |_, cx| { if let Some(e) = e { cx.emit(SettingsEvent::Say(e)) } cx.notify() }); }).detach();
                    })))),
            })))
    }
}
