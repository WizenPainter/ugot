//! Started by Ugot with the number of a piece of shared memory. Asked on standard input, answers on standard output,
//! and ends when the input does. Pictures go through the memory.
//!
//! The web view sits in a GtkOffscreenWindow, which no compositor ever hears of, so it works the same on Wayland and X11.

use glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use std::{cell::{Cell, RefCell}, fs::File, io::{BufRead, Write}, os::unix::fs::FileExt, path::PathBuf, rc::Rc, time::{Duration, Instant}};
use ugot_page::{line, Ask, Mouse, Told, PAPER, SCRIPT, SETTLE};
use webkit2gtk::{PrintOperationExt, SettingsExt, WebViewExt, *};

fn tell(t: Told) { let mut o = std::io::stdout().lock(); if o.write_all(line(&t).as_bytes()).and_then(|()| o.flush()).is_err() { std::process::exit(0) } }

struct Page {
    web: WebView, window: gtk::OffscreenWindow, memory: File,
    size: Cell<(u32, u32)>, scale: Cell<f64>, zoom: Cell<f64>,
    /// A picture was sent and not taken over yet; something changed since.
    sent: Cell<bool>, changed: Cell<bool>, queued: Cell<bool>,
    pressed: Cell<bool>, started: Instant,
    paper: RefCell<Option<Paper>>,
}
struct Paper { _web: WebView, _window: gtk::OffscreenWindow, _print: Option<PrintOperation> }

thread_local! { static PAGE: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) }; }

pub fn main() {
    let memory = std::env::args().nth(1).and_then(|n| n.parse::<u32>().ok()).and_then(|n| std::fs::OpenOptions::new().read(true).write(true).open(format!("/proc/self/fd/{n}")).ok());
    let Some(memory) = memory else { eprintln!("ugot-page is a part of Ugot and is started by it."); std::process::exit(2) };
    if let Err(e) = gtk::init() { tell(Told::Gone(format!("GTK could not start: {e}"))); std::process::exit(1) }
    glib::set_prgname(Some("ugot"));
    let page = Rc::new(Page::new(memory));
    page.listen();
    PAGE.set(Some(page));
    std::thread::spawn(|| {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(ask) = serde_json::from_str::<Ask>(&l) else { eprintln!("ugot-page: not understood"); continue };
            glib::MainContext::default().invoke_with_priority(glib::Priority::DEFAULT, move || if let Some(p) = PAGE.with_borrow(Clone::clone) { p.answer(ask) });
        }
        std::process::exit(0)
    });
    gtk::main();
}

/// No scripts from the page, nothing kept on disk, and nothing else a mail has no use for.
fn sealed() -> WebView {
    let context = WebContext::new_ephemeral();
    // WebKit's own sandbox around the process that reads the mail.
    context.set_sandbox_enabled(std::env::var_os("UGOT_PAGE_NO_SANDBOX").is_none());
    context.set_cache_model(CacheModel::DocumentViewer);
    let web: WebView = glib::Object::builder().property("web-context", &context).build();
    if let Some(s) = WebViewExt::settings(&web) {
        s.set_enable_javascript_markup(false);
        s.set_javascript_can_open_windows_automatically(false);
        s.set_javascript_can_access_clipboard(false);
        s.set_enable_webgl(false);
        s.set_enable_webaudio(false);
        s.set_enable_media(false);
        s.set_enable_media_stream(false);
        s.set_enable_html5_database(false);
        s.set_enable_html5_local_storage(false);
        s.set_enable_page_cache(false);
        s.set_enable_developer_extras(false);
        // Drawn in memory, which is where we want it.
        s.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
    }
    web.connect_create(|_, _| None);
    web.connect_context_menu(|_, _, _, _| true);
    web.connect_script_dialog(|_, _| true);
    web.connect_permission_request(|_, r| { r.deny(); true });
    web.connect_enter_fullscreen(|_| true);
    context.connect_download_started(|_, d| d.cancel());
    web
}

/// Only the page we load ourselves and the frames inside it. `clicked` gets a link instead of it being followed.
fn stay(web: &WebView, clicked: impl Fn(String) + 'static) {
    web.connect_decide_policy(move |_, d, kind| {
        if kind == PolicyDecisionType::Response { return false }
        let action = d.downcast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action());
        let url = action.as_ref().and_then(|a| a.clone().request()).and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
        let how = action.map(|a| a.navigation_type());
        if kind == PolicyDecisionType::NavigationAction && how == Some(NavigationType::Other) && (url.is_empty() || url.starts_with("about:")) { d.use_(); return true }
        if how == Some(NavigationType::LinkClicked) { clicked(url) }
        d.ignore();
        true
    });
}

/// Our own script, and the text it ends with.
fn run(web: &WebView, js: &str, then: impl FnOnce(String) + 'static) {
    web.evaluate_javascript(js, None, None, gtk::gio::Cancellable::NONE, move |r| then(r.map(|v| v.to_string()).unwrap_or_default()));
}

impl Page {
    fn new(memory: File) -> Self {
        let (web, window) = (sealed(), gtk::OffscreenWindow::new());
        window.add(&web);
        window.set_default_size(800, 600);
        window.show_all();
        Self { web, window, memory, size: Cell::new((800, 600)), scale: Cell::new(1.), zoom: Cell::new(1.), sent: Cell::default(), changed: Cell::default(), queued: Cell::default(), pressed: Cell::default(), started: Instant::now(), paper: RefCell::default() }
    }

    fn listen(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        stay(&self.web, move |url| {
            // A link of ours counts only if our own page was clicked. Inside mail it is one more trick.
            if !url.starts_with("ugot-") { return tell(Told::Link { url, ours: false }) }
            let Some(me) = me.upgrade() else { return };
            run(&me.web, "window.ugot ? ugot.own() : ''", move |own| tell(Told::Link { ours: own == url, url }));
        });
        self.web.connect_load_changed(|web, e| if e == LoadEvent::Finished { run(web, SCRIPT, |_| tell(Told::Loaded)) });
        self.web.connect_mouse_target_changed(|_, hit, _| tell(Told::Over(hit.link_uri().map(|u| u.to_string()))));
        self.web.connect_web_process_terminated(|_, r| { tell(Told::Gone(format!("The page stopped ({r:?})"))); std::process::exit(1) });
        let me = Rc::downgrade(self);
        self.window.connect_damage_event(move |_, _| { if let Some(me) = me.upgrade() { me.changed.set(true); me.show() } false });
    }

    /// Sends a picture once GTK is done drawing, if the last one was taken over.
    fn show(self: &Rc<Self>) {
        if self.sent.get() || !self.changed.get() || self.queued.replace(true) { return }
        let me = self.clone();
        glib::idle_add_local_full(glib::Priority::DEFAULT_IDLE, move || {
            me.queued.set(false);
            if !me.sent.get() && me.changed.replace(false) { if let Some((w, h)) = me.picture() { me.sent.set(true); tell(Told::Picture { w, h }) } }
            glib::ControlFlow::Break
        });
    }
    fn picture(&self) -> Option<(u32, u32)> {
        let from = self.window.surface()?;
        let (w, h) = self.size.get();
        let f = self.window.scale_factor().max(1) as f64;
        let mut image = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
        {
            let c = cairo::Context::new(&image).ok()?;
            c.scale(f, f);
            c.set_source_surface(&from, 0., 0.).ok()?;
            c.paint().ok()?;
        }
        image.flush();
        let row = image.stride() as usize;
        let data = image.data().ok()?;
        debug_assert_eq!(row, w as usize * 4);
        self.memory.write_all_at(&data[..row * h as usize], 0).ok()?;
        Some((w, h))
    }

    fn fit(&self) {
        let ((w, h), f) = (self.size.get(), self.window.scale_factor().max(1) as f64);
        let (w, h) = ((w as f64 / f).ceil() as i32, (h as f64 / f).ceil() as i32);
        self.web.set_size_request(w, h);
        self.window.set_default_size(w, h);
        self.window.resize(w, h);
        self.web.set_zoom_level(self.scale.get() / f * self.zoom.get());
    }

    fn answer(self: &Rc<Self>, ask: Ask) {
        match ask {
            Ask::Load(html) => self.web.load_html(&html, None),
            Ask::Size { w, h, scale } => { self.size.set((w.clamp(1, 16_000), h.clamp(1, 16_000))); self.scale.set(scale.clamp(0.25, 8.)); self.fit(); self.changed.set(true); self.show() }
            Ask::Zoom(z) => { self.zoom.set(z); self.fit() }
            Ask::Background([r, g, b]) => self.web.set_background_color(&gdk::RGBA::new(r as f64 / 255., g as f64 / 255., b as f64 / 255., 1.)),
            Ask::Mouse { kind, x, y, down, .. } => self.mouse(kind, x, y, down),
            Ask::Wheel { x, y, dx, dy } => self.wheel(x, y, dx, dy),
            Ask::Run { id, js } => run(&self.web, &js, move |text| tell(Told::Answer { id, text })),
            Ask::Paper { html, to } => self.paper(html, to),
            Ask::Seen => { self.sent.set(false); self.show() }
        }
    }

    /// An event as GDK would have made it from a real mouse. `fill` gets the C structure.
    fn event(&self, kind: gdk::EventType, fill: impl FnOnce(*mut gdk::ffi::GdkEvent, u32, f64)) {
        let (Some(window), Some(mouse)) = (self.web.window(), gdk::Display::default().and_then(|d| d.default_seat()).and_then(|s| s.pointer())) else { return };
        let mut e = gdk::Event::new(kind);
        let at = self.started.elapsed().as_millis() as u32 + 1;
        // SAFETY: a new event of the kind `fill` writes to; the window is counted once more, because the event gives it up when it goes.
        unsafe {
            let p: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
            (*p).any.window = ToGlibPtr::<*mut gdk::ffi::GdkWindow>::to_glib_full(&window);
            fill(p, at, 1. / self.window.scale_factor().max(1) as f64);
        }
        e.set_device(Some(&mouse));
        self.web.event(&e);
    }
    fn mouse(&self, kind: Mouse, x: f64, y: f64, down: bool) {
        use gdk::EventType as T;
        let held = if down { gdk::ffi::GDK_BUTTON1_MASK } else { 0 };
        // SAFETY for all of these: the member of the union is the one for this kind of event.
        match kind {
            Mouse::Move => self.event(T::MotionNotify, |e, at, f| unsafe { let m = &mut (*e).motion; (m.time, m.x, m.y, m.x_root, m.y_root, m.state) = (at, x * f, y * f, x * f, y * f, held) }),
            Mouse::Down | Mouse::Up => {
                self.pressed.set(kind == Mouse::Down);
                self.event(if kind == Mouse::Down { T::ButtonPress } else { T::ButtonRelease }, |e, at, f| unsafe { let b = &mut (*e).button; (b.time, b.x, b.y, b.x_root, b.y_root, b.button, b.state) = (at, x * f, y * f, x * f, y * f, 1, if kind == Mouse::Up { gdk::ffi::GDK_BUTTON1_MASK } else { 0 }) })
            }
            Mouse::Leave => { self.event(T::MotionNotify, |e, at, _| unsafe { let m = &mut (*e).motion; (m.time, m.x, m.y) = (at, -10., -10.) }); tell(Told::Over(None)) }
        }
    }
    fn wheel(&self, x: f64, y: f64, dx: f64, dy: f64) {
        // WebKitGTK moves by the power 2/3 of the view's height for each whole step.
        let f = self.window.scale_factor().max(1) as f64;
        let step = (self.web.allocated_height().max(1) as f64).powf(2. / 3.);
        self.event(gdk::EventType::Scroll, |e, at, _| unsafe {
            let s = &mut (*e).scroll;
            (s.time, s.x, s.y, s.direction, s.delta_x, s.delta_y) = (at, x / f, y / f, gdk::ffi::GDK_SCROLL_SMOOTH, dx / f / step, dy / f / step);
        });
    }

    // ---------------------------------------------------------------- paper

    fn paper(self: &Rc<Self>, html: String, to: Option<PathBuf>) {
        let (web, window) = (sealed(), gtk::OffscreenWindow::new());
        web.set_size_request(PAPER.0 as i32, PAPER.1 as i32);
        window.add(&web);
        window.show_all();
        stay(&web, |_| {});
        let (me, started) = (Rc::downgrade(self), Cell::new(false));
        web.connect_load_changed(move |web, e| {
            if e != LoadEvent::Finished || started.replace(true) { return }
            let (me, web, to) = (me.clone(), web.clone(), to.clone());
            run(&web.clone(), SCRIPT, move |_| {
                // The messages are put in their frames only now, and images take a moment.
                glib::timeout_add_local_once(Duration::from_millis(SETTLE), move || run(&web.clone(), "ugot.tick()", move |_| if let Some(me) = me.upgrade() { me.print(&web, to) }));
            });
        });
        web.load_html(&html, None);
        *self.paper.borrow_mut() = Some(Paper { _web: web, _window: window, _print: None });
    }
    fn print(&self, web: &WebView, to: Option<PathBuf>) {
        let op = PrintOperation::new(web);
        let setup = gtk::PageSetup::new();
        for set in [gtk::PageSetup::set_top_margin, gtk::PageSetup::set_bottom_margin, gtk::PageSetup::set_left_margin, gtk::PageSetup::set_right_margin] { set(&setup, 42., gtk::Unit::Points) }
        op.set_page_setup(&setup);
        op.connect_failed(|_, e| tell(Told::Paper(Some(e.to_string()))));
        op.connect_finished(|_| tell(Told::Paper(None)));
        match to {
            None => { op.run_dialog(gtk::Window::NONE); }
            Some(to) => {
                let Some(name) = pdf_printer() else { return tell(Told::Paper(Some("GTK cannot write PDF files here".into()))) };
                let s = gtk::PrintSettings::new();
                s.set_printer(&name);
                s.set("output-file-format", Some("pdf"));
                let Ok(uri) = glib::filename_to_uri(&to, None) else { return tell(Told::Paper(Some("This file name cannot be used".into()))) };
                s.set("output-uri", Some(&uri));
                op.set_print_settings(&s);
                op.print();
            }
        }
        if let Some(p) = self.paper.borrow_mut().as_mut() { p._print = Some(op) }
    }
}

/// The printer of GTK that writes files. Its name is in the user's language.
fn pdf_printer() -> Option<String> {
    use std::ffi::{c_char, c_int, c_void, CStr};
    #[link(name = "gtk-3")]
    extern "C" {
        fn gtk_enumerate_printers(f: extern "C" fn(*mut c_void, *mut c_void) -> c_int, data: *mut c_void, gone: *const c_void, wait: c_int);
        fn gtk_printer_get_name(p: *mut c_void) -> *const c_char;
        fn gtk_printer_get_backend(p: *mut c_void) -> *mut c_void;
        fn g_type_name_from_instance(i: *mut c_void) -> *const c_char;
    }
    extern "C" fn look(p: *mut c_void, out: *mut c_void) -> c_int {
        // SAFETY: GTK hands over a live printer, and `out` is the option below, which outlives the call.
        unsafe {
            let b = gtk_printer_get_backend(p);
            if b.is_null() || CStr::from_ptr(g_type_name_from_instance(b)).to_bytes() != b"GtkPrintBackendFile" { return 0 }
            *out.cast::<Option<String>>() = Some(CStr::from_ptr(gtk_printer_get_name(p)).to_string_lossy().into_owned());
            1
        }
    }
    let mut out: Option<String> = None;
    // SAFETY: waits until all printers were seen, so nothing uses `out` afterwards.
    unsafe { gtk_enumerate_printers(look, (&raw mut out).cast(), std::ptr::null(), 1) };
    out
}
