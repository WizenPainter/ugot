//! The web view that shows mail: no scripts from the page, nothing kept on
//! disk, and no navigation. A clicked link is reported instead of followed.

use block2::DynBlock;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::*;
use crate::commands::{Cmd, COMMANDS};
use objc2::{define_class, msg_send, sel, rc::Retained, runtime::{AnyObject, ProtocolObject}, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSMenu, NSMenuItem, NSUserInterfaceItemIdentification};
use objc2_foundation::{ns_string, NSError, NSNumber, NSObject, NSObjectNSKeyValueCoding, NSObjectProtocol, NSRect, NSString};
use objc2_web_kit::*;
use std::{cell::Cell, ptr::NonNull, rc::Rc};

pub struct Clicked {
    pub url: String,
    /// From our own page around the mail, not from inside a message.
    pub ours: bool,
}
pub enum FromPage { Link(Clicked), /// About this message, if the click was on one.
    Menu(Cmd, Option<i64>), /// The n-th of so many.
    Found(usize, usize) }

pub const SCRIPT: &str = include_str!("page.js");

struct Ivars { clicks: UnboundedSender<FromPage>, ready: Rc<Cell<bool>> }

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UgotMailNavigation"]
    #[ivars = Ivars]
    struct Navigation;

    unsafe impl NSObjectProtocol for Navigation {}

    unsafe impl WKNavigationDelegate for Navigation {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _view: &WKWebView, action: &WKNavigationAction, reply: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let (url, kind, ours) = unsafe {
                let url = action.request().URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
                (url, action.navigationType(), action.sourceFrame().is_some_and(|f| f.isMainFrame()))
            };
            // Only the page we load ourselves and the frames inside it.
            let loading = kind == WKNavigationType::Other && (url.starts_with("about:") || url.is_empty());
            if kind == WKNavigationType::LinkActivated { let _ = self.ivars().clicks.unbounded_send(FromPage::Link(Clicked { url, ours })); }
            reply.call((if loading { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            let ready = self.ivars().ready.clone();
            ask(view, SCRIPT, move |_| ready.set(true));
        }
    }
);

/// WebKit's own items that make sense for mail. "Open link" goes through
/// `decide` like a click. Reload, Back, Share, downloads and whatever a later
/// macOS adds are left out.
fn wanted(id: &str) -> bool {
    id.strip_prefix("WKMenuItemIdentifier").is_some_and(|i| ["OpenLink", "CopyLink", "Copy", "CopyImage", "LookUp"].contains(&i))
}
/// Below those, the same commands as the buttons and keys.
const MENU: &[Option<Cmd>] = &[Some(Cmd::Reply), Some(Cmd::ReplyAll), Some(Cmd::Forward), None, Some(Cmd::Archive), Some(Cmd::Trash), Some(Cmd::DeleteMessage), None, Some(Cmd::Find), Some(Cmd::CopyText), Some(Cmd::Source), Some(Cmd::Print)];

struct PageIvars { clicks: UnboundedSender<FromPage> }

define_class!(
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "UgotMailView"]
    #[ivars = PageIvars]
    struct Page;

    impl Page {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open(&self, menu: &NSMenu, _event: &NSEvent) {
            let mtm = self.mtm();
            for item in menu.itemArray() {
                if !item.identifier().is_some_and(|i| wanted(&i.to_string())) { menu.removeItem(&item) }
            }
            if menu.numberOfItems() > 0 { menu.addItem(&NSMenuItem::separatorItem(mtm)) }
            for (n, cmd) in MENU.iter().enumerate() {
                let Some(c) = cmd.and_then(|cmd| COMMANDS.iter().find(|c| c.cmd == cmd)) else { menu.addItem(&NSMenuItem::separatorItem(mtm)); continue };
                let (key, on) = crate::keys::for_menu(c.cmd).unwrap_or_default();
                let mods = [NSEventModifierFlags::Command, NSEventModifierFlags::Control, NSEventModifierFlags::Option, NSEventModifierFlags::Shift].into_iter().zip(on).filter(|m| m.1).fold(NSEventModifierFlags::empty(), |a, m| a | m.0);
                let label = if c.cmd == Cmd::DeleteMessage { t!("Delete only this message") } else { ugot_core::lang::tr(c.label) };
                // SAFETY: the action is the method below, and this view outlives its menu.
                unsafe {
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(label), Some(sel!(ugotMenu:)), &NSString::from_str(&key));
                    item.setKeyEquivalentModifierMask(mods);
                    item.setTarget(Some(self));
                    item.setTag(n as isize);
                    menu.addItem(&item);
                }
            }
        }
        #[unsafe(method(ugotMenu:))]
        fn chosen(&self, item: &NSMenuItem) {
            let Some(Some(cmd)) = MENU.get(item.tag() as usize) else { return };
            let (cmd, clicks) = (*cmd, self.ivars().clicks.clone());
            ask(self, "window.ugotAt || ''", move |id| { let _ = clicks.unbounded_send(FromPage::Menu(cmd, id.parse().ok())); });
        }
    }
);

/// Runs our own script on the page and hands back the text it ends with.
fn ask(web: &WKWebView, js: &str, then: impl Fn(String) + 'static) {
    let block = block2::RcBlock::new(move |r: *mut AnyObject, _: *mut NSError| {
        // SAFETY: null or a live object for the length of the call.
        then(unsafe { r.as_ref() }.and_then(|r| r.downcast_ref::<NSString>()).map(|s| s.to_string()).unwrap_or_default())
    });
    unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&block)) };
}

/// No scripts from the page, and nothing kept on disk.
pub fn sealed(mtm: MainThreadMarker) -> Retained<WKWebViewConfiguration> {
    // SAFETY: plain setters on a new object, on the main thread.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        config.defaultWebpagePreferences().setAllowsContentJavaScript(false);
        config
    }
}

pub struct MailPage { pub view: NativeView, web: Retained<Page>, _navigation: Retained<Navigation>, clicks: UnboundedSender<FromPage>, ready: Rc<Cell<bool>> }

impl MailPage {
    pub fn new(clicks: UnboundedSender<FromPage>, window: &mut Window, cx: &mut App) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        // SAFETY: on the main thread, with live objects of the declared classes.
        unsafe {
            let ready = Rc::new(Cell::new(true));
            let config = sealed(mtm);
            let web: Retained<Page> = msg_send![super(Page::alloc(mtm).set_ivars(PageIvars { clicks: clicks.clone() })), initWithFrame: NSRect::ZERO, configuration: &*config];
            // The app's own background shows around the messages.
            web.setValue_forKey(Some(&NSNumber::new_bool(false)), ns_string!("drawsBackground"));
            let navigation: Retained<Navigation> = msg_send![super(Navigation::alloc(mtm).set_ivars(Ivars { clicks: clicks.clone(), ready: ready.clone() })), init];
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation)));
            let view = NativeView::new(NonNull::from(&*web).cast(), window, cx).ok()?;
            // Every shortcut works while the page has the keyboard, before the page sees it. The page cannot send one: these are keys pressed on the keyboard.
            view.reserve_action::<crate::commands::Do>();
            view.reserve_action::<crate::keys::DoEntry>();
            Some(Self { view, web, _navigation: navigation, clicks, ready })
        }
    }
    /// Selects the text if the page has the keyboard. WebKit leaves ⌘A to the menu bar, so the page never takes it by itself.
    pub fn select_all(&self) -> bool {
        // SAFETY: the web view is live, on the main thread, and `selectAll:` takes any sender or none.
        unsafe {
            let here = self.web.window().and_then(|w| w.firstResponder()).is_some_and(|r| r.downcast_ref::<objc2_app_kit::NSView>().is_some_and(|v| v.isDescendantOf(&self.web)));
            if here { let _: () = msg_send![&*self.web, selectAll: None::<&AnyObject>]; }
            here
        }
    }
    /// Most of a page down or up.
    pub fn scroll(&self, down: bool) {
        let js = format!("scrollBy({{ top: innerHeight * {}, behavior: 'smooth' }})", if down { "0.85" } else { "-0.85" });
        unsafe { self.web.evaluateJavaScript_completionHandler(&NSString::from_str(&js), None) };
    }
    /// Shows or hides who the newest message went to.
    pub fn details(&self) {
        unsafe { self.web.evaluateJavaScript_completionHandler(&NSString::from_str("(() => { const d = [...document.querySelectorAll('.msg[open]>.more')].pop(); if (d) { d.open = !d.open; if (d.open) d.scrollIntoView({ block: 'nearest', behavior: 'smooth' }) } })()"), None) };
    }

    /// Marks these words. `step` is 1 for the next place, -1 for the one before, 0 to begin. Nothing typed takes the marks away.
    pub fn find(&self, words: &str, step: i32) {
        let Ok(words) = serde_json::to_string(words) else { return };
        let clicks = self.clicks.clone();
        ask(&self.web, &format!("{}({words},{step})", include_str!("find.js").trim_end().trim_end_matches(';')), move |r| if let Some((a, b)) = r.split_once('/') {
            let _ = clicks.unbounded_send(FromPage::Found(a.parse().unwrap_or(0), b.parse().unwrap_or(0)));
        });
    }
    /// The last page loaded is laid out.
    #[cfg(feature = "bench")]
    pub fn ready(&self) -> bool { self.ready.get() }
    /// The size of everything on the page, 1 being normal.
    pub fn zoom(&self, z: f32) { unsafe { self.web.setPageZoom(z as f64) }; }
    pub fn load(&self, html: &str) { self.ready.set(false); unsafe { self.web.loadHTMLString_baseURL(&NSString::from_str(html), None) }; }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_harmless_items_stay_in_the_menu() {
        for i in ["OpenLink", "CopyLink", "Copy", "CopyImage", "LookUp"] { assert!(super::wanted(&format!("WKMenuItemIdentifier{i}"))) }
        for i in ["Reload", "GoBack", "GoForward", "InspectElement", "OpenLinkInNewWindow", "DownloadLinkedFile", "DownloadImage", "OpenImageInNewWindow", "ShareMenu", "SearchWeb"] { assert!(!super::wanted(&format!("WKMenuItemIdentifier{i}"))) }
        assert!(!super::wanted("") && !super::wanted("OpenLink"));
    }
}
