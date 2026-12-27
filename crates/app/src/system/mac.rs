//! What only macOS can do, asked of it directly: the Dock icon, the default mail app, Quick Look, the clipboard and paper.

use crate::web::{sealed, SCRIPT};
use objc2::{define_class, msg_send, rc::Retained, runtime::{AnyClass, ProtocolObject}, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use std::{cell::RefCell, path::{Path, PathBuf}, process::{Child, Command, Stdio}};

pub fn badge(n: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let text = NSString::from_str(&n.to_string());
    NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel((n > 0).then_some(&*text));
}

/// How long ago the key being dealt with was pressed.
/// Whether this person asked the system for less movement.
pub fn less_motion() -> bool { NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() }
pub fn key_waited() -> std::time::Duration {
    let since = MainThreadMarker::new().and_then(|m| NSApplication::sharedApplication(m).currentEvent()).filter(|e| e.r#type() == NSEventType::KeyDown).map_or(0., |e| NSProcessInfo::processInfo().systemUptime() - e.timestamp());
    std::time::Duration::from_secs_f64(if (0. ..10.).contains(&since) { since } else { 0. })
}

/// Asks before there is an app that could ask. The second button is the one that Return presses.
pub fn sure(title: &str, text: &str, yes: &str, no: &str) -> bool {
    use std::ffi::c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFUserNotificationDisplayAlert(timeout: f64, flags: usize, icon: *const c_void, sound: *const c_void, localization: *const c_void, header: *const NSString, message: *const NSString,
            default: *const NSString, alternate: *const NSString, other: *const NSString, answer: *mut usize) -> i32;
    }
    let [title, text, yes, no] = [title, text, yes, no].map(NSString::from_str);
    let mut answer = 0;
    // SAFETY: NSString is CFString, all live until the call is over, and what is missing may be null.
    let shown = unsafe { CFUserNotificationDisplayAlert(0., 1, std::ptr::null(), std::ptr::null(), std::ptr::null(), &*title, &*text, &*no, &*yes, std::ptr::null(), &mut answer) } == 0;
    // 0 is the default button, 1 the other one, 3 that it went away without an answer.
    shown && answer & 3 == 1
}

pub fn full_name() -> String { objc2_foundation::NSFullUserName().to_string() }
pub fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
pub fn support() -> PathBuf { home().join("Library/Application Support") }
pub fn downloads() -> PathBuf { home().join("Downloads") }

fn file(p: &Path) -> Retained<NSURL> { NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())) }

pub fn copy_file(p: &Path) -> Result<(), String> {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.writeObjects(&NSArray::from_retained_slice(&[ProtocolObject::<dyn NSPasteboardWriting>::from_retained(file(p))]));
    Ok(())
}

/// The preview panel of macOS, in a process of its own: a file that breaks it does not take the mail with it.
#[derive(Default)]
pub struct Look(Option<(Child, PathBuf)>);
impl Look {
    /// Again on the same file closes it.
    pub fn toggle(&mut self, p: &Path) -> Result<(), String> {
        let open = self.0.as_mut().is_some_and(|(c, q)| q == p && matches!(c.try_wait(), Ok(None)));
        self.close();
        if !open { self.0 = Some((Command::new("/usr/bin/qlmanage").arg("-p").arg(p).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?, p.into())); }
        Ok(())
    }
    pub fn close(&mut self) { if crate::STORE { close_panel(false); } if let Some((mut c, _)) = self.0.take() { let _ = c.kill(); let _ = c.wait(); } }
}
impl Drop for Look { fn drop(&mut self) { self.close() } }

/// Closes the preview panel inside this app, which the App Store version uses. With `front`, only while it has the keys.
/// The menu takes its shortcut before the panel can.
pub fn close_panel(front: bool) -> bool {
    let (Some(_), Some(class)) = (MainThreadMarker::new(), AnyClass::get(c"QLPreviewPanel")) else { return false };
    // SAFETY: on the main thread, and these are the panel's documented methods.
    unsafe {
        let there: bool = msg_send![class, sharedPreviewPanelExists];
        if !there { return false }
        let panel: Retained<NSPanel> = msg_send![class, sharedPreviewPanel];
        let close = if front { panel.isKeyWindow() } else { panel.isVisible() };
        if close { panel.close() }
        close
    }
}

/// macOS moves the window when its top strip is dragged, also from a field there, where dragging should select text.
pub fn movable(on: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    if let Some(w) = NSApplication::sharedApplication(mtm).mainWindow() { w.setMovable(on) }
}

/// This app, when it runs as one and not as a bare program.
fn bundle() -> Option<Retained<NSURL>> { let u = NSBundle::mainBundle().bundleURL(); u.path()?.to_string().ends_with(".app").then_some(u) }

/// Where other programs start Ugot.
pub fn program() -> std::io::Result<std::path::PathBuf> { std::env::current_exe() }
/// The app that opens mail addresses now, and whether that is this one. None outside an app bundle.
pub fn default_mail_app() -> Option<(String, bool)> {
    let own = bundle()?;
    let now = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&*NSURL::URLWithString(ns_string!("mailto:a@example.com"))?);
    let path = |u: &NSURL| u.path().map(|p| p.to_string()).unwrap_or_default();
    Some(now.map_or((t!("no app").into(), false), |u| (Path::new(&path(&u)).file_stem().unwrap_or_default().to_string_lossy().into_owned(), path(&u) == path(&own))))
}
/// macOS asks the user itself. `done` gets what went wrong.
pub fn become_default(done: impl Fn(Option<String>) + 'static) {
    let Some(own) = bundle().filter(|_| !crate::TRIAL) else { return done(Some(t!("Only the installed app can be the default").into())) };
    let block = block2::RcBlock::new(move |e: *mut NSError| {
        // SAFETY: null or a live error for the length of the call.
        done(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()))
    });
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(&own, ns_string!("mailto"), Some(&block));
}

/// A page on its way to the printer, or into a PDF file.
pub struct Paper { web: Retained<WKWebView>, _delegate: Retained<Ready> }
struct ReadyIvars { to: RefCell<Option<PathBuf>>, started: std::cell::Cell<bool> }

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UgotPaper"]
    #[ivars = ReadyIvars]
    struct Ready;
    unsafe impl NSObjectProtocol for Ready {}
    unsafe impl WKNavigationDelegate for Ready {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _view: &WKWebView, action: &WKNavigationAction, reply: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let ok = unsafe { action.navigationType() == WKNavigationType::Other && action.request().URL().and_then(|u| u.absoluteString()).is_none_or(|u| u.to_string().starts_with("about:")) };
            reply.call((if ok { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
        }
        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            if self.ivars().started.replace(true) { return }
            unsafe {
                view.evaluateJavaScript_completionHandler(&NSString::from_str(SCRIPT), None);
                // The messages are put in their frames only now, and images take a moment.
                let _: () = msg_send![self, performSelector: objc2::sel!(print:), withObject: view, afterDelay: 1.2f64];
            }
        }
    }
    impl Ready {
        #[unsafe(method(print:))]
        fn print(&self, view: &WKWebView) {
            let to = self.ivars().to.borrow_mut().take();
            let Some(window) = NSApplication::sharedApplication(self.mtm()).windows().iter().find(|w| w.isVisible()) else { return };
            // SAFETY: on the main thread; the dictionary gets the types these keys are documented to hold.
            unsafe {
                let info: Retained<NSPrintInfo> = objc2::rc::Retained::cast_unchecked(NSPrintInfo::sharedPrintInfo().copy());
                info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
                info.setVerticalPagination(NSPrintingPaginationMode::Automatic);
                info.setVerticallyCentered(false);
                for set in [NSPrintInfo::setTopMargin, NSPrintInfo::setBottomMargin, NSPrintInfo::setLeftMargin, NSPrintInfo::setRightMargin] { set(&info, 42.) }
                if let Some(p) = &to {
                    info.setJobDisposition(NSPrintSaveJob);
                    let _: () = msg_send![&*info.dictionary(), setObject: &*file(p), forKey: NSPrintJobSavingURL];
                }
                let op = view.printOperationWithPrintInfo(&info);
                op.setShowsPrintPanel(to.is_none());
                op.setShowsProgressPanel(to.is_none());
                // Without a size WebKit prints nothing.
                if let Some(v) = op.view() { v.setFrame(view.frame()) }
                op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&window, None, None, std::ptr::null_mut());
            }
        }
    }
);

impl Paper {
    /// Shows the print panel, or without it writes a PDF to `to`.
    pub fn new(html: &str, to: Option<PathBuf>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        // SAFETY: on the main thread, with live objects of the declared classes.
        unsafe {
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(720., 960.)), &sealed(mtm));
            let ready: Retained<Ready> = msg_send![super(Ready::alloc(mtm).set_ivars(ReadyIvars { to: RefCell::new(to), started: Default::default() })), init];
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*ready)));
            web.loadHTMLString_baseURL(&NSString::from_str(html), None);
            Some(Self { web, _delegate: ready })
        }
    }
}
impl Drop for Paper { fn drop(&mut self) { unsafe { self.web.setNavigationDelegate(None) } } }
