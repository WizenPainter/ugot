//! How long keys take, from the press to the frame that shows it. Kept in memory for the hidden command
//! "Show timings" and gone with the app: never written down, never sent anywhere. What was typed is not kept.

use crate::app::Ugot;
use crate::commands::{key_label, Cmd, COMMANDS};
use crate::theme::px;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, WindowExt};
use gpui_kit::*;
use std::{cell::RefCell, collections::VecDeque, time::{Duration, Instant}};

const KEPT: usize = 500;
const TYPING: &str = ugot_core::lang::mark("Typing, or a key without a command");

#[derive(Default)]
struct Timings { now: Option<(Instant, &'static str)>, all: VecDeque<(&'static str, f32)>, slow: Vec<(&'static str, f32)> }
thread_local! { static T: RefCell<Timings> = RefCell::default(); }

impl Timings {
    fn add(&mut self, what: &'static str, t: Duration) {
        let ms = t.as_secs_f32() * 1000.;
        self.all.push_front((what, ms));
        self.all.truncate(KEPT);
        let i = self.slow.partition_point(|s| s.1 >= ms);
        self.slow.insert(i, (what, ms));
        self.slow.truncate(8);
    }
    fn at(&self, q: f32) -> f32 {
        let mut v: Vec<f32> = self.all.iter().map(|x| x.1).collect();
        v.sort_by(f32::total_cmp);
        v.get(((v.len().max(1) - 1) as f32 * q).round() as usize).copied().unwrap_or(0.)
    }
}

fn label(cmd: Cmd) -> &'static str { COMMANDS.iter().find(|c| c.cmd == cmd).map_or(ugot_core::lang::mark("Switch account"), |c| c.label) }
/// The key under way does this.
pub fn name(cmd: Cmd) { T.with_borrow_mut(|t| if let Some(n) = &mut t.now { if n.1 == TYPING { n.1 = label(cmd) } }) }
/// Something that comes a moment after its key.
pub fn later(what: &'static str, since: Instant, window: &Window) { window.on_next_frame(move |_, cx| after_drawing(cx, move |t| t.add(what, since.elapsed()))) }

/// The callback comes before the frame is drawn, and what is spawned there after it.
fn after_drawing(cx: &mut App, f: impl FnOnce(&mut Timings) + 'static) { cx.spawn(async move |_| T.with_borrow_mut(f)).detach() }

pub fn watch(window: &mut Window, cx: &mut App) {
    let _ = window;
    cx.intercept_keystrokes(|_, window, cx| {
        // Also the time the key had to wait for whatever came before it.
        let pressed = Instant::now().checked_sub(crate::system::key_waited()).unwrap_or_else(Instant::now);
        // Of keys in one frame, the first has waited longest.
        let first = T.with_borrow_mut(|t| t.now.is_none() && { t.now = Some((pressed, TYPING)); true });
        if first { window.on_next_frame(|_, cx| after_drawing(cx, |t| if let Some((at, what)) = t.now.take() { t.add(what, at.elapsed()) })) }
        let _ = cx;
    }).detach();
}

pub fn show(window: &mut Window, cx: &mut Context<Ugot>) {
    let (half, most, n, last, slow) = T.with_borrow(|t| (t.at(0.5), t.at(0.95), t.all.len(), t.all.iter().take(8).copied().collect::<Vec<_>>(), t.slow.clone()));
    window.open_dialog(cx, move |dialog, window, cx| {
        let c = cx.theme().colors;
        let line = |(what, ms): &(&'static str, f32)| {
            let key = COMMANDS.iter().find(|c| c.label == *what).map(|c| key_label(c.cmd)).unwrap_or_default();
            h_flex().gap_3().child(div().flex_1().min_w_0().truncate().child(ugot_core::lang::tr(what))).child(div().flex_none().text_xs().text_color(c.muted_foreground).child(key))
                .child(div().flex_none().w(px(64.)).text_right().text_color(if *ms > 100. { c.danger } else { c.foreground }).child(format!("{ms:.0} ms")))
        };
        let part = |title: &'static str, v: &[(&'static str, f32)]| v_flex().gap(px(3.)).child(div().pt_3().pb_1().font_weight(FontWeight::SEMIBOLD).child(title)).children(v.iter().map(line));
        dialog.w(px(520.)).title(t!("Timings")).child(v_flex().id("timings").max_h(window.viewport_size().height - px(130.)).overflow_y_scroll().text_size(px(13.))
            .child(div().child(if n == 0 { t!("No key has been pressed yet.").to_string() } else { t!("The last {n} keys: half took under {half:.0} ms, 95 of 100 under {most:.0} ms.") }))
            .child(div().text_xs().text_color(c.muted_foreground).child(t!("From the key press until the window is drawn. Only on {here}, and only until Ugot quits.", here = crate::words::here())))
            .child(part(t!("Slowest"), &slow)).child(part(t!("Last"), &last)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn keeps_the_last_and_the_slowest() {
        let mut t = Timings::default();
        t.add("slow", Duration::from_millis(300));
        for i in 0..600 { t.add("x", Duration::from_millis(i % 10)) }
        assert_eq!((t.all.len(), t.slow.len(), t.slow[0].0), (KEPT, 8, "slow"));
        assert!(t.at(0.5) < 6. && t.at(0.95) <= 9. && t.slow.windows(2).all(|w| w[0].1 >= w[1].1));
        assert_eq!(Timings::default().at(0.5), 0.);
    }
}
