//! The window opens where and as large as it was when it was last used.

use ugot_core::Store;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MIN: Size<Pixels> = Size { width: px(980.), height: px(560.) };
const FIRST: Size<Pixels> = Size { width: px(1320.), height: px(840.) };
const KEY: &str = "window";
/// Off means: always open at the first size, in the middle.
pub const REMEMBER: &str = "remember_window";

/// The free part of a top strip. On the Mac, where there is no title bar, the window is dragged by it.
pub fn strip<E: InteractiveElement>(e: E) -> E { if cfg!(target_os = "macos") { e.window_control_area(WindowControlArea::Drag) } else { e } }

/// Where the desktop draws no title bar, such as GNOME on Wayland, there is one of ours above everything.
pub fn framed(e: impl IntoElement, _window: &Window) -> AnyElement {
    #[cfg(target_os = "linux")]
    if matches!(_window.window_decorations(), Decorations::Client { .. }) {
        return div().size_full().flex().flex_col().child(gpui_kit::component::TitleBar::new().child("Ugot")).child(div().flex_1().min_h_0().child(e)).into_any_element()
    }
    e.into_any_element()
}

/// Measured from the top left of its screen.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Saved { x: f32, y: f32, w: f32, h: f32, #[serde(default)] screen: String }

pub fn remembers(store: &Store) -> bool { store.setting::<bool>(REMEMBER).ok().flatten().unwrap_or(true) }

/// Where to open, on which of `screens` (their names and usable areas, the main one first).
fn place(saved: Option<Saved>, screens: &[(String, Bounds<Pixels>)]) -> (Bounds<Pixels>, usize) {
    let saved = saved.filter(|s| [s.x, s.y, s.w, s.h].iter().all(|v| v.is_finite()) && s.w > 0. && s.h > 0.);
    let on = saved.as_ref().and_then(|s| screens.iter().position(|x| x.0 == s.screen));
    let want = saved.as_ref().map_or(FIRST, |s| size(px(s.w), px(s.h)));
    // macOS lists no screens while they sleep or are locked. It keeps the window in sight itself.
    let Some((_, area)) = screens.get(on.unwrap_or(0)) else {
        let origin = saved.as_ref().map_or(point(px(0.), px(0.)), |s| point(px(s.x.max(0.)), px(s.y.max(0.))));
        return (Bounds::new(origin, want.max(&MIN)), 0)
    };
    // A screen smaller than the minimum cannot show all of the window anyway.
    let size = size(want.width.min(area.size.width).max(MIN.width), want.height.min(area.size.height).max(MIN.height));
    let origin = match (&saved, on) {
        (Some(s), Some(_)) => point(px(s.x), px(s.y)),
        _ => area.center() - point(size.width / 2., size.height / 2.),
    };
    let fit = |v: Pixels, from: Pixels, room: Pixels| v.min(from + room).max(from);
    (Bounds::new(point(fit(origin.x, area.left(), area.size.width - size.width), fit(origin.y, area.top(), area.size.height - size.height)), size), on.unwrap_or(0))
}

/// The room for what is in a window. On Windows the title bar and the edges are around that.
fn inside(b: Bounds<Pixels>) -> Bounds<Pixels> {
    if !cfg!(windows) { return b }
    Bounds::new(b.origin + point(px(8.), px(32.)), size(b.size.width - px(16.), b.size.height - px(40.)))
}

/// `store` is `None` for the demo and for tests, which leave nothing behind.
pub fn restore(store: Option<&Store>, cx: &App) -> (Bounds<Pixels>, Option<DisplayId>) {
    let main = cx.primary_display().map(|d| d.id());
    let mut displays = cx.displays();
    displays.sort_by_key(|d| Some(d.id()) != main);
    let screens: Vec<_> = displays.iter().map(|d| (d.uuid().map(|u| u.to_string()).unwrap_or_default(), inside(d.visible_bounds()))).collect();
    let saved = store.filter(|s| remembers(s) || s.setting::<bool>(crate::views::daily::COME_BACK).ok().flatten().unwrap_or(false)).and_then(|s| s.setting::<Saved>(KEY).ok().flatten());
    let (bounds, i) = place(saved, &screens);
    (bounds, displays.get(i).map(|d| d.id()))
}

fn save(store: &Store, window: &Window, cx: &App) {
    // In full screen this is the size the window goes back to.
    let b = window.window_bounds().get_bounds();
    let screen = window.display(cx).and_then(|d| d.uuid().ok()).map(|u| u.to_string()).unwrap_or_default();
    let s = Saved { x: b.origin.x.into(), y: b.origin.y.into(), w: b.size.width.into(), h: b.size.height.into(), screen };
    if let Err(e) = store.set_setting(KEY, &s) { log::warn!("window size not saved: {e}") }
}

/// Saves half a second after the last change, and when the window closes or the app quits.
pub fn watch(store: Option<Store>, window: &mut Window, cx: &mut App) {
    let Some(store) = store else { return };
    let handle = window.window_handle();
    window.on_window_should_close(cx, { let store = store.clone(); move |window, cx| { save(&store, window, cx); true } });
    cx.on_app_quit({ let store = store.clone(); move |cx| { let _ = handle.update(cx, |_, window, cx| save(&store, window, cx)); async {} } }).detach();
    let watch = cx.new(|cx: &mut Context<Watch>| {
        cx.observe_window_bounds(window, move |this, window, cx| {
            let store = store.clone();
            this.0 = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let _ = cx.update(|window, cx| save(&store, window, cx));
            }));
        }).detach();
        Watch(None)
    });
    cx.set_global(Watching(watch));
}
/// The save that is waiting for the window to rest.
struct Watch(Option<Task<()>>);
struct Watching(#[allow(dead_code)] Entity<Watch>);
impl Global for Watching {}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> { Bounds::new(point(px(x), px(y)), size(px(w), px(h))) }
    fn at(x: f32, y: f32, w: f32, h: f32, screen: &str) -> Option<Saved> { Some(Saved { x, y, w, h, screen: screen.into() }) }

    #[test]
    fn opens_where_it_was_but_always_in_sight() {
        let screens = [("main".to_string(), area(0., 25., 1728., 1050.)), ("side".to_string(), area(0., 0., 1200., 800.))];
        let middle = (area(204., 130., 1320., 840.), 0);
        assert_eq!(place(None, &screens), middle);
        assert_eq!(place(at(100., 60., 1100., 700., "main"), &screens), (area(100., 60., 1100., 700.), 0));
        assert_eq!(place(at(50., 40., 1000., 600., "side"), &screens), (area(50., 40., 1000., 600.), 1));
        // Off the edge, under the menu bar, too small, too large.
        assert_eq!(place(at(1600., -90., 1100., 700., "main"), &screens), (area(628., 25., 1100., 700.), 0));
        assert_eq!(place(at(-700., 5000., 10., 10., "main"), &screens), (area(0., 515., 980., 560.), 0));
        assert_eq!(place(at(0., 0., 9000., 9000., "main"), &screens), (area(0., 25., 1728., 1050.), 0));
        // The screen it was on is gone: keep the size, in the middle of the main one.
        assert_eq!(place(at(50., 40., 1000., 600., "gone"), &screens), (area(364., 250., 1000., 600.), 0));
        // Damaged values.
        for (w, h) in [(f32::NAN, 700.), (1100., f32::INFINITY), (-5., 700.), (0., 0.)] { assert_eq!(place(at(0., 25., w, h, "main"), &screens), middle) }
        assert_eq!(place(at(30., 40., 1100., 700., "main"), &[]), (area(30., 40., 1100., 700.), 0));
        assert_eq!((place(None, &[]).0.size, place(at(0., 0., 5., 5., ""), &[]).0.size), (FIRST, MIN));
        // A screen smaller than the smallest window: its top left corner stays in sight.
        assert_eq!(place(at(300., 300., 1100., 700., "s"), &[("s".into(), area(0., 25., 800., 500.))]), (area(0., 25., 980., 560.), 0));
    }

    #[gpui_kit::test]
    fn saved_after_a_change_and_only_when_asked(cx: &mut TestAppContext) {
        let store = Store::open_in_memory().unwrap();
        store.set_setting(KEY, &"damaged").unwrap();
        cx.update(|cx| { let (b, _) = restore(Some(&store), cx); assert_eq!(b.size.width.min(FIRST.width), b.size.width) });
        let s = store.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| { watch(Some(s), window, cx); Empty });
        cx.simulate_resize(size(px(1111.), px(777.)));
        cx.run_until_parked();
        assert_eq!(store.setting::<Saved>(KEY).ok().flatten(), None, "waits until the window rests");
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        let saved = store.setting::<Saved>(KEY).unwrap().unwrap();
        assert_eq!((saved.w, saved.h), (1111., 777.));
        store.set_setting(REMEMBER, &false).unwrap();
        cx.update(|_, cx| assert_ne!(restore(Some(&store), cx).0.size.width, px(1111.)));
    }
}
