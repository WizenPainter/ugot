//! When new mail makes itself heard, and the number on the Dock icon.

use ugot_core::{Category, Event, Store, UnreadCount};
use gpui_kit::{SystemNotification, SystemNotificationAction};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Badge { #[default] Primary, All, Off }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub on: bool,
    /// Accounts that stay silent.
    pub silent: Vec<i64>,
    /// Only who wrote, not what.
    pub discreet: bool,
    pub quiet: bool,
    /// Minutes since midnight. May go past it.
    pub from: u32, pub until: u32,
    pub badge: Badge,
}
impl Default for Prefs { fn default() -> Self { Self { on: true, silent: vec![], discreet: false, quiet: false, from: 22 * 60, until: 7 * 60, badge: Badge::Primary } } }

impl Prefs {
    pub fn load(store: &Store) -> Self { store.setting("notify").ok().flatten().unwrap_or_default() }
    pub fn save(&self, store: &Store) -> ugot_core::Result<()> { store.set_setting("notify", self)?; store.emit(Event::Changed); Ok(()) }
    fn hushed(&self, minute: u32) -> bool {
        self.quiet && if self.from <= self.until { (self.from..self.until).contains(&minute) } else { minute >= self.from || minute < self.until }
    }
    pub fn wanted(&self, minute: u32) -> bool { self.on && !self.hushed(minute) }
    /// What to show for new mail, if anything. The core never announces muted, blocked or spam mail.
    pub fn notice(&self, e: &Event, minute: u32) -> Option<SystemNotification> {
        let Event::NewMail { account_id, thread_id, from, subject, snippet } = e else { return None };
        if !self.on || self.silent.contains(account_id) || self.hushed(minute) { return None }
        let line = |s: &str, n: usize| crate::format::shorten(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), n);
        Some(SystemNotification { tag: format!("thread:{thread_id}").into(), title: line(from, 80).into(),
            body: if self.discreet { t!("New message").into() } else { format!("{}\n{}", if subject.is_empty() { t!("(no subject)").into() } else { line(subject, 140) }, line(snippet, 200)).into() },
            actions: vec![SystemNotificationAction { id: "archive".into(), label: t!("Archive").into() }, SystemNotificationAction { id: "read".into(), label: t!("Mark as read").into() }] })
    }
    pub fn count(&self, unread: &[UnreadCount]) -> usize {
        unread.iter().filter(|u| match self.badge { Badge::Primary => u.category == Category::Primary, Badge::All => true, Badge::Off => false }).map(|u| u.count).sum()
    }
}

pub fn clock(minutes: u32) -> String { format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60) }

/// The words come from whoever wrote the mail. On Linux the desktop reads them as markup, which could hide or fake something.
pub fn show(n: gpui_kit::SystemNotification, cx: &gpui_kit::App) {
    #[cfg(target_os = "linux")]
    let n = gpui_kit::SystemNotification { body: n.body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").into(), ..n };
    cx.show_system_notification(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_when_wanted() {
        let e = Event::NewMail { account_id: 2, thread_id: 9, from: "Ana".into(), subject: "Lunch\u{7}".into(), snippet: "At noon".into() };
        let p = Prefs::default();
        let n = p.notice(&e, 0).unwrap();
        assert_eq!((&*n.tag, &*n.title, &*n.body, n.actions.len()), ("thread:9", "Ana", "Lunch \nAt noon", 2));
        assert_eq!(&*Prefs { discreet: true, ..p.clone() }.notice(&e, 0).unwrap().body, "New message");
        assert!(Prefs { on: false, ..p.clone() }.notice(&e, 0).is_none() && Prefs { silent: vec![2], ..p.clone() }.notice(&e, 0).is_none() && p.notice(&Event::Changed, 0).is_none());
        let night = Prefs { quiet: true, ..p.clone() };
        assert_eq!([0, 6 * 60 + 59, 7 * 60, 21 * 60, 22 * 60].map(|m| night.notice(&e, m).is_some()), [false, false, true, true, false]);
        let day = Prefs { quiet: true, from: 540, until: 600, ..p };
        assert_eq!([539, 540, 600].map(|m| day.notice(&e, m).is_some()), [true, false, true]);
        assert_eq!((clock(450), clock(1440)), ("07:30".into(), "00:00".into()));
    }
    #[test]
    fn counts_what_was_chosen() {
        let u = |category, count| UnreadCount { account_id: 1, category, count };
        let all = [u(Category::Primary, 3), u(Category::Social, 4)];
        assert_eq!([Badge::Primary, Badge::All, Badge::Off].map(|badge| Prefs { badge, ..Default::default() }.count(&all)), [3, 7, 0]);
    }
}
