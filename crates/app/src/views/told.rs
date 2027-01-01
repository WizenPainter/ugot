//! What the server refused and was taken back is told to somebody who looks, one after the other. Until then it is kept, see `ugot_core::untold`.

use super::*;
use crate::app::Toast;
use gpui_kit::component::WindowExt;
use std::{hash::{BuildHasher, Hasher}, rc::Rc, time::Duration};
use ugot_core::Untold;

/// More than so many at once are one line that opens a list.
const FEW: usize = 3;
/// Well before the store takes this window for gone.
const ASK_AGAIN: u64 = 10;

pub fn window_id() -> u64 { std::hash::RandomState::new().build_hasher().finish() }
/// Seconds. A long sentence stays until it can have been read.
fn stays(text: &str) -> u64 { (text.chars().count() as u64 / 12).max(12) }

impl Ugot {
    /// The next one, if nothing else is being said: above all a line with Undo keeps its time.
    pub(crate) fn tell_refused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.toast.is_some() { return }
        let all = self.store.hold_untold(self.me);
        let Some(first) = all.first().cloned() else { return };
        let n = all.len();
        let many = n > FEW;
        self.toasts += 1;
        let id = self.toasts;
        let offers: Vec<(SharedString, crate::views::palette::Run)> = if many { vec![(t!("Show").into(), Rc::new(|this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| this.list_refused(window, cx)))] } else { vec![] };
        let text: SharedString = if many { count(n).into() } else { first.text.clone().into() };
        let full = stays(&text);
        self.toast = Some(Toast { text, undo: false, bad: true, show: None, offers, id });
        cx.spawn_in(window, async move |this, cx| {
            let (mut seen, mut passed) = (0, 0);
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                passed += 1;
                let on = this.update_in(cx, |this, window, cx| {
                    // Something else took its place. It is told again after that, and then for its full time.
                    if this.toast.as_ref().is_none_or(|t| t.id != id) { return false }
                    if passed % ASK_AGAIN == 0 {
                        let mine = this.store.hold_untold(this.me);
                        // Told elsewhere while this computer slept, or there are more by now than fit one after the other.
                        if !mine.iter().any(|u| u.id == first.id) || mine.len() > FEW && mine.len() != n { this.toast = None; this.tell_refused(window, cx); cx.notify(); return false }
                    }
                    if this.looked_at(window, cx) { seen += 1 }
                    // One that stands for several waits for its click.
                    if many || seen < full { return true }
                    let _ = this.store.told(&[first.id]);
                    this.toast = None;
                    this.tell_refused(window, cx);
                    cx.notify();
                    false
                });
                if !on.unwrap_or(false) { break }
            }
        }).detach();
        cx.notify();
    }
    /// Whether the line can be read: the window is in front, and nothing covers it.
    fn looked_at(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.connect.is_none() && self.phone.is_none() && window.is_window_active() && !window.has_active_dialog(cx)
    }
    fn list_refused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Also those that came since.
        let all: Vec<Untold> = self.store.hold_untold(self.me);
        if all.is_empty() { return }
        let title = count(all.len());
        let texts: Rc<Vec<SharedString>> = Rc::new(all.iter().map(|u| u.text.clone().into()).collect());
        window.open_dialog(cx, move |dialog, window, cx| {
            let c = cx.theme().colors;
            dialog.w(px(560.)).title(title.clone()).child(v_flex().id("refused-list").gap_2().max_h((window.viewport_size().height - px(240.)).max(px(120.))).overflow_y_scroll()
                .children(texts.iter().enumerate().map(|(i, t)| div().id(("refused", i)).role(Role::Label).aria_label(t.clone()).p_2().rounded_md().bg(c.muted).child(t.clone()).test_support())))
        });
        let _ = self.store.told(&all.iter().map(|u| u.id).collect::<Vec<_>>());
    }
}
fn count(n: usize) -> String { n!(n, "{n} notice about your mail", "{n} notices about your mail") }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use ugot_core::{actions::Action, Event, MemorySecrets};

    fn open(cx: &mut TestAppContext) -> (Entity<Ugot>, &mut VisualTestContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let (services, _) = crate::services::Services::start(crate::demo::store().unwrap(), std::sync::Arc::new(MemorySecrets::default()), true);
        let mut view = None;
        let (_, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); view = Some(v.clone()); gpui_kit::component::Root::new(v, window, cx) });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        (view.unwrap(), cx)
    }
    fn refuse(v: &Entity<Ugot>, cx: &mut VisualTestContext, texts: &[&str]) {
        v.update(cx, |v, _| for t in texts { v.store.emit(Event::Refused { account_id: 1, text: t.to_string() }) });
        pass(cx, 1);
    }
    fn pass(cx: &mut VisualTestContext, seconds: u64) { for _ in 0..seconds * 2 { cx.executor().advance_clock(Duration::from_millis(500)); cx.run_until_parked(); } }
    fn said(v: &Entity<Ugot>, cx: &mut VisualTestContext) -> Option<String> { v.update(cx, |v, _| v.toast.as_ref().map(|t| t.text.to_string())) }
    fn left(v: &Entity<Ugot>, cx: &mut VisualTestContext) -> usize { v.update(cx, |v, _| v.store.hold_untold(v.me).len()) }
    fn is(s: &str) -> Option<String> { Some(s.into()) }

    #[gpui_kit::test]
    fn two_at_once_are_told_one_after_the_other(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        refuse(&v, cx, &["one", "two"]);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("one"), 2));
        pass(cx, 10);
        assert_eq!(said(&v, cx), is("one"));
        pass(cx, 3);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("two"), 1));
        pass(cx, 13);
        assert_eq!((said(&v, cx), left(&v, cx)), (None, 0));
    }
    #[gpui_kit::test]
    fn undo_keeps_its_time_and_what_is_covered_is_told_again(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        v.update_in(cx, |v, window, cx| v.act(Action::Archive, "Archived", window, cx));
        refuse(&v, cx, &["one"]);
        pass(cx, 5);
        assert!(v.update(cx, |v, _| v.toast.as_ref().is_some_and(|t| t.undo)), "{:?}", said(&v, cx));
        pass(cx, 5);
        assert_eq!(said(&v, cx), is("one"));
        pass(cx, 7);
        v.update(cx, |v, cx| v.say("Draft saved", None, false, cx));
        pass(cx, 7);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("Draft saved"), 1));
        pass(cx, 4);
        // For its full time again, not for the rest of it.
        for _ in 0..8 { assert_eq!(said(&v, cx), is("one")); pass(cx, 1); }
        pass(cx, 6);
        assert_eq!((said(&v, cx), left(&v, cx)), (None, 0));
    }
    #[gpui_kit::test]
    fn time_in_which_nobody_can_see_it_does_not_count(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        cx.deactivate_window();
        refuse(&v, cx, &["one"]);
        pass(cx, 60);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("one"), 1));
        cx.update(|window, _| window.activate_window());
        pass(cx, 5);
        // Under a dialog.
        cx.update(|window, cx| window.open_dialog(cx, |d, _, _| d.title("Over it")));
        pass(cx, 60);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("one"), 1));
        cx.update(|window, cx| window.close_dialog(cx));
        pass(cx, 9);
        assert_eq!((said(&v, cx), left(&v, cx)), (None, 0));
    }
    #[gpui_kit::test]
    fn many_are_one_line_that_opens_a_list(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        refuse(&v, cx, &["1", "2", "3"]);
        assert_eq!(said(&v, cx), is("1"));
        // More come while the first is told.
        refuse(&v, cx, &["4", "5"]);
        pass(cx, 11);
        assert_eq!(said(&v, cx), is("5 notices about your mail"));
        pass(cx, 120);
        assert_eq!((said(&v, cx), left(&v, cx)), (is("5 notices about your mail"), 5));
        v.update_in(cx, |v, window, cx| { let run = v.toast.take().unwrap().offers[0].1.clone(); run(v, window, cx) });
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        pass(cx, 3);
        assert_eq!((said(&v, cx), left(&v, cx)), (None, 0));
    }
    /// The window closes in the middle of it, and another one opens.
    #[gpui_kit::test]
    fn the_next_window_tells_it(cx: &mut TestAppContext) {
        let (v, cx) = open(cx);
        refuse(&v, cx, &["one"]);
        pass(cx, 5);
        let store = v.update(cx, |v, _| v.store.clone());
        assert!(store.hold_untold(7).is_empty(), "only one tells it");
        drop(v);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(store.hold_untold(7).len(), 1);
    }
}
