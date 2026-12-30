//! Quitting. A message that is being sent right now still leaves, with the window already gone, for up to five seconds.
//! What only waits for its time stays for the next start, and what is cut off after that says so then and is not sent again by itself.

use gpui_kit::*;
use std::sync::{atomic::{AtomicBool, Ordering::SeqCst}, Mutex};
use ugot_mail::Engine;

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static LEAVING: AtomicBool = AtomicBool::new(false);

/// The one that sends now.
pub fn follow(e: Option<Engine>) { *ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = e }
/// Unless nothing is on its way. Then nothing starts any more either.
fn sending() -> Option<Engine> { ENGINE.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|e| !e.pause_sending(std::time::Duration::ZERO)) }

/// Every way out of Ugot that is its own.
pub fn quit(cx: &mut App) {
    if LEAVING.load(SeqCst) { return }
    let Some(engine) = sending() else { return cx.quit() };
    LEAVING.store(true, SeqCst);
    // Not from inside the window that is to go.
    cx.defer(move |cx| {
        #[cfg(target_os = "macos")]
        cx.hide();
        #[cfg(not(target_os = "macos"))]
        for w in cx.windows() { let _ = w.update(cx, |_, window, _| window.remove_window()); }
        let left = cx.background_spawn(async move { engine.shutdown() });
        cx.spawn(async move |cx| { left.await; cx.update(|cx| cx.quit()) }).detach();
    });
}
/// Also when the system ends it, as from the Dock or when the computer is switched off.
pub fn start(cx: &mut App) {
    cx.on_app_quit(|cx| { if let Some(e) = sending() { cx.hide(); e.shutdown() } async {} }).detach();
}
