//! For test builds: real AppKit events, as the keyboard and mouse send them.
//! The driver's own events start inside GPUI, and so can not show what the web
//! view does with a key. Reads lines from the pipe in UGOT_REAL, answers on
//! standard error.

use block2::RcBlock;
use objc2::{msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow};
use objc2_foundation::{NSOperationQueue, NSPoint, NSString};
use objc2_web_kit::WKWebView;
use std::io::BufRead;

pub fn start() {
    let Some(path) = std::env::var_os("UGOT_REAL") else { return };
    std::thread::spawn(move || {
        let Ok(f) = std::fs::File::open(path) else { return };
        for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
            let (tx, rx) = std::sync::mpsc::channel();
            let run = RcBlock::new(move || { if let Some(mtm) = MainThreadMarker::new() { one(&line, mtm) } let _ = tx.send(()); });
            // SAFETY: the block only touches AppKit once it is on the main thread.
            unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&run) };
            let _ = rx.recv();
        }
    });
}

fn web(v: &NSView) -> Option<Retained<WKWebView>> {
    v.subviews().iter().find_map(|s| s.clone().downcast::<WKWebView>().ok().or_else(|| web(&s)))
}

fn one(line: &str, mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    // Quick Look opens only for the window in front. A test asks for it, because it takes the focus from the user.
    if line == "front" {
        #[allow(deprecated)] // The newer call only asks, and is ignored for an app nobody clicked.
        app.activateIgnoringOtherApps(true);
        for w in app.windows().iter().filter(|w| w.contentView().is_some_and(|v| v.class().name() == c"GPUIView")) { w.makeKeyAndOrderFront(None) }
        return;
    }
    let Some(w) = app.windows().iter().find(|w| w.isVisible() && w.contentView().is_some_and(|v| web(&v).is_some())) else { return eprintln!("real: no window") };
    let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
    match what {
        "press" => for k in rest.split(' ') { press(&app, &w, k) },
        "click" | "drag" => {
            let n: Vec<f64> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
            let high = w.contentView().map_or(0., |v| v.frame().size.height);
            let at = |i: usize| NSPoint::new(n[i], high - n[i + 1]);
            mouse(&app, &w, NSEventType::LeftMouseDown, at(0));
            if what == "drag" { mouse(&app, &w, NSEventType::LeftMouseDragged, at(2)) }
            mouse(&app, &w, NSEventType::LeftMouseUp, at(n.len() - 2));
        }
        "js" => if let Some(web) = w.contentView().and_then(|v| web(&v)) {
            let said = RcBlock::new(|r: *mut AnyObject, _: *mut objc2_foundation::NSError| eprintln!("real: {}", unsafe { r.as_ref() }.and_then(|r| r.downcast_ref::<NSString>()).map(|s| s.to_string()).unwrap_or_default()));
            unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(rest), Some(&said)) }
        },
        "focus" => eprintln!("real: {} key={}", w.firstResponder().map(|r| r.class().name().to_string_lossy().to_string()).unwrap_or_default(), w.isKeyWindow()),
        _ => eprintln!("real: what is {what}?"),
    }
}

fn mouse(app: &NSApplication, w: &NSWindow, kind: NSEventType, at: NSPoint) {
    let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind, at, NSEventModifierFlags::empty(), now(), w.windowNumber(), None, 0, 1, 1.);
    if let Some(e) = e { app.sendEvent(&e) }
}
fn now() -> f64 { objc2_foundation::NSProcessInfo::processInfo().systemUptime() }

/// The key's place on the keyboard, and what it types there in the ABC layout.
fn place(k: &str) -> Option<(u16, String)> {
    const ROWS: &[(&str, &[u16])] = &[("asdfghjkl;'", &[0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39]), ("qwertyuiop[]", &[12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30]), ("zxcvbnm,./", &[6, 7, 8, 9, 11, 45, 46, 43, 47, 44]), ("1234567890-=", &[18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24]), ("\\`", &[42, 50])];
    let named = match k { "enter" => Some((36, "\r")), "tab" => Some((48, "\t")), "space" => Some((49, " ")), "backspace" => Some((51, "\u{7f}")), "escape" => Some((53, "\u{1b}")), "left" => Some((123, "\u{f702}")), "right" => Some((124, "\u{f703}")), "down" => Some((125, "\u{f701}")), "up" => Some((126, "\u{f700}")), _ => None };
    named.map(|(c, s)| (c, s.to_string())).or_else(|| ROWS.iter().find_map(|(row, codes)| row.find(k).map(|i| (codes[i], k.to_string()))))
}

fn press(app: &NSApplication, w: &NSWindow, stroke: &str) {
    let key = stroke.rsplit('-').next().filter(|k| !k.is_empty()).unwrap_or("-");
    let Some((code, mut text)) = place(key) else { return eprintln!("real: no key {key}") };
    let mut mods = NSEventModifierFlags::empty();
    for (name, m) in [("cmd-", NSEventModifierFlags::Command), ("shift-", NSEventModifierFlags::Shift), ("alt-", NSEventModifierFlags::Option), ("ctrl-", NSEventModifierFlags::Control)] { if stroke.contains(name) { mods |= m } }
    if mods.contains(NSEventModifierFlags::Shift) { text = match key { "/" => "?".into(), _ => text.to_uppercase() } }
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let t = NSString::from_str(&text);
        let Some(e) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, mods, now(), w.windowNumber(), None, &t, &t, false, code) else { return };
        if app.isActive() { app.sendEvent(&e); continue }
        // An app in the background has no key window. This is the order in which AppKit asks: window, menu bar, then the first responder.
        // SAFETY: plain methods of live objects on the main thread.
        let chord = kind == NSEventType::KeyDown && mods.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control);
        if chord && (unsafe { msg_send![w, performKeyEquivalent: &*e] } || app.mainMenu().is_some_and(|m| m.performKeyEquivalent(&e))) { continue }
        w.sendEvent(&e);
    }
}
