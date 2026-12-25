//! WebView2 on a thread of its own, drawing into a visual that no window shows. Windows' screen capture hands over what it
//! draws. On its own thread it cannot take the keyboard from the window, nor call back into it halfway through something.
//!
//! The scripts of the page are off, and unlike in WebKit that also stops the listeners of our own script, so ours never
//! waits for an event. See `page.js`.

use super::From;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use std::{cell::{Cell, RefCell}, path::PathBuf, rc::Rc, sync::{mpsc, Arc, Mutex}};
use ugot_page::{Ask, Mouse, Pointer, Told, PAPER, SCRIPT, SETTLE};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::{w, Interface, Ref, Result, BOOL, PCWSTR, PWSTR};
use windows::{Foundation::TypedEventHandler, Graphics::{Capture::*, DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat}, SizeInt32}, System::DispatcherQueueController, UI::Composition::*};
use windows::Win32::{Foundation::*, Graphics::{Direct3D::*, Direct3D11::*, Dxgi::IDXGIDevice}, System::{Com::*, LibraryLoader::GetModuleHandleW, WinRT::{Direct3D11::*, *}}, UI::{Shell::SHCreateMemStream, WindowsAndMessaging::*}};

/// WebView2 says what the pointer should look like.
pub const ASK_POINTER: bool = false;
const MISSING: &str = ugot_core::lang::mark("Mail is shown as plain text, because Microsoft Edge WebView2 is missing. Install the WebView2 Runtime from microsoft.com and open Ugot again");
/// Never looked up: every request is answered here. A page from a string could have only 2 MB.
const HOME: &str = "http://ugot.localhost/";
const WAKE: u32 = WM_APP + 1;

pub struct Engine { asks: mpsc::Sender<Ask>, window: isize }

pub fn hopeless(why: &str) -> bool { why == MISSING }

impl Engine {
    pub fn start() -> std::result::Result<(Self, UnboundedReceiver<From>), String> {
        let (asks, from) = mpsc::channel();
        let (tell, told) = unbounded();
        let (ready, is_ready) = mpsc::channel();
        std::thread::Builder::new().name("page".into()).spawn(move || {
            let said = tell.clone();
            if let Err(e) = work(from, tell, ready) {
                let missing = e.code() == ERROR_FILE_NOT_FOUND.to_hresult() || e.code() == ERROR_PRODUCT_UNINSTALLED.to_hresult();
                let _ = said.unbounded_send(From::Told(Told::Gone(if missing { ugot_core::lang::tr(MISSING).into() } else { t!("Mail is shown as plain text, because the page could not be drawn ({e})") })));
            }
        }).map_err(|e| e.to_string())?;
        let window = is_ready.recv().map_err(|_| t!("Mail is shown as plain text, because Windows gave no window for the page").to_string())?;
        Ok((Self { asks, window }, told))
    }
    pub fn ask(&self, a: Ask) {
        if self.asks.send(a).is_err() { return }
        // SAFETY: only a message; if the window is gone, it goes nowhere.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), WAKE, WPARAM(0), LPARAM(0)) };
    }
}
impl Drop for Engine { fn drop(&mut self) { let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }; } }

thread_local! {
    static PAGE: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn window_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WAKE => {
            // Something below may run a message loop of its own. Whoever is at it already goes on with the rest.
            if !BUSY.replace(true) {
                while let Some(p) = PAGE.with_borrow(Clone::clone) { let Ok(a) = p.asks.try_recv() else { break }; if let Err(e) = p.answer(a) { log::warn!("page: {e}") } }
                BUSY.set(false);
            }
            LRESULT(0)
        }
        WM_TIMER => { if let Some(p) = PAGE.with_borrow(Clone::clone) { let _ = unsafe { KillTimer(Some(h), w.0) }; if let Err(e) = p.print() { p.say(Told::Paper(Some(e.message()))) } } LRESULT(0) }
        WM_CLOSE => { PAGE.with_borrow_mut(Option::take); unsafe { PostQuitMessage(0) }; LRESULT(0) }
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}

/// Runs until the window is told to close.
fn work(asks: mpsc::Receiver<Ask>, tell: UnboundedSender<From>, ready: mpsc::Sender<isize>) -> Result<()> {
    // SAFETY: plain calls on this thread, whose objects never leave it. Errors come back as such.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // Compositions want one on their thread.
        let _queue: DispatcherQueueController = CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE })?;
        let own = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: own.into(), lpszClassName: w!("UgotPage"), ..Default::default() });
        let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("UgotPage"), w!("Ugot"), WS_POPUP, 0, 0, 10, 10, None, None, Some(own.into()), None)?;
        let _ = ready.send(window.0 as isize);
        let page = Page::new(window, asks, tell)?;
        PAGE.set(Some(page));
        let _ = PostMessageW(Some(window), WAKE, WPARAM(0), LPARAM(0));
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        PAGE.with_borrow_mut(Option::take);
        let _ = DestroyWindow(window);
    }
    Ok(())
}

fn text(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_err() || p.is_null() { return String::new() }
    CoTaskMemPWSTR::from(p).to_string()
}
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn dead<T>() -> Result<T> { Err(E_FAIL.into()) }
fn known(e: webview2_com::Error) -> windows::core::Error { match e { webview2_com::Error::WindowsError(e) => e, _ => E_FAIL.into() } }

/// A web view with what it shows. What it may load is only what is given to it.
struct Sheet { controller: ICoreWebView2Controller4, mouse: ICoreWebView2CompositionController, web: ICoreWebView2, visual: ContainerVisual, given: Rc<RefCell<Given>> }
#[derive(Default)]
struct Given { url: String, html: Vec<u8>, images: bool }
impl Drop for Sheet { fn drop(&mut self) { let _ = unsafe { self.controller.Close() }; } }

impl Sheet {
    fn new(env: &ICoreWebView2Environment, window: HWND, compositor: &Compositor, clicked: impl Fn(String, bool) + 'static) -> Result<Self> {
        // SAFETY: see `work`.
        unsafe {
            let got = Rc::new(RefCell::new(None));
            let maker: ICoreWebView2Environment10 = env.cast()?;
            let options = maker.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(true)?;
            CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |h| maker.CreateCoreWebView2CompositionControllerWithOptions(window, &options, &h).map_err(webview2_com::Error::WindowsError)),
                Box::new({ let got = got.clone(); move |e, c| { *got.borrow_mut() = Some(e.map(|()| c)); Ok(()) } })).map_err(known)?;
            let Some(mouse) = got.take().transpose()?.flatten() else { return dead() };
            let controller: ICoreWebView2Controller4 = mouse.cast()?;
            let web = controller.CoreWebView2()?;
            let visual = compositor.CreateContainerVisual()?;
            mouse.SetRootVisualTarget(&visual)?;
            controller.SetShouldDetectMonitorScaleChanges(false)?;
            controller.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            controller.SetAllowExternalDrop(false)?;
            let s: ICoreWebView2Settings9 = web.Settings()?.cast()?;
            s.SetIsScriptEnabled(false)?;
            s.SetIsWebMessageEnabled(false)?;
            s.SetAreHostObjectsAllowed(false)?;
            s.SetAreDefaultScriptDialogsEnabled(false)?;
            s.SetAreDefaultContextMenusEnabled(false)?;
            s.SetAreDevToolsEnabled(false)?;
            s.SetIsStatusBarEnabled(false)?;
            s.SetIsZoomControlEnabled(false)?;
            s.SetIsPinchZoomEnabled(false)?;
            s.SetIsSwipeNavigationEnabled(false)?;
            s.SetAreBrowserAcceleratorKeysEnabled(false)?;
            s.SetIsBuiltInErrorPageEnabled(false)?;
            s.SetIsGeneralAutofillEnabled(false)?;
            s.SetIsPasswordAutosaveEnabled(false)?;
            // It would tell Microsoft where links in mail lead.
            s.SetIsReputationCheckingRequired(false)?;
            let given: Rc<RefCell<Given>> = Rc::default();

            let mut t = 0i64;
            let clicked = Rc::new(clicked);
            web.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new({ let (given, clicked) = (given.clone(), clicked.clone()); move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let (url, mut by_user) = (text(|p| a.Uri(p)), BOOL(0));
                if url == given.borrow().url { return Ok(()) }
                a.SetCancel(true)?;
                a.IsUserInitiated(&mut by_user)?;
                // One of our own that a newer one has overtaken also counts as the user's. It is not a link.
                if by_user.as_bool() && !url.starts_with(HOME) { clicked(url, true) }
                Ok(())
            }})), &mut t)?;
            web.add_FrameNavigationStarting(&NavigationStartingEventHandler::create(Box::new({ let clicked = clicked.clone(); move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let (url, mut by_user) = (text(|p| a.Uri(p)), BOOL(0));
                if url == "about:srcdoc" || url == "about:blank" { return Ok(()) }
                a.SetCancel(true)?;
                a.IsUserInitiated(&mut by_user)?;
                if by_user.as_bool() && !url.starts_with(HOME) { clicked(url, false) }
                Ok(())
            }})), &mut t)?;
            web.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(|_, a| { if let Some(a) = a { a.SetHandled(true)? } Ok(()) })), &mut t)?;
            web.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(|_, a| { if let Some(a) = a { a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)? } Ok(()) })), &mut t)?;
            web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&DownloadStartingEventHandler::create(Box::new(|_, a| { if let Some(a) = a { a.SetCancel(true)?; a.SetHandled(true)? } Ok(()) })), &mut t)?;
            // One more wall than on the other systems: whatever the page asks for passes here first.
            match web.cast::<ICoreWebView2_22>() {
                Ok(w) => w.AddWebResourceRequestedFilterWithRequestSourceKinds(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?,
                Err(_) => web.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
            }
            web.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new({ let (given, env) = (given.clone(), env.clone()); move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let (request, mut kind) = (a.Request()?, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
                a.ResourceContext(&mut kind)?;
                let (url, g) = (text(|p| request.Uri(p)), given.borrow());
                if url == g.url { return a.SetResponse(&env.CreateWebResourceResponse(SHCreateMemStream(Some(&g.html)).as_ref(), 200, w!("OK"), w!("Content-Type: text/html; charset=utf-8\nCache-Control: no-store"))?) }
                let picture = g.images && kind == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE && (url.starts_with("https://") || url.starts_with("http://")) && !url.starts_with(HOME);
                if picture || url.starts_with("data:") || url.starts_with("about:") { return Ok(()) }
                a.SetResponse(&env.CreateWebResourceResponse(None, 403, w!("No"), w!(""))?)
            }})), &mut t)?;
            Ok(Self { controller, mouse, web, visual, given })
        }
    }
    fn load(&self, html: &str, number: u32) -> Result<()> {
        let url = format!("{HOME}{number}");
        *self.given.borrow_mut() = Given { url: url.clone(), html: html.as_bytes().to_vec(), images: ugot_page::wants_images(html) };
        // SAFETY: the text ends in a zero and lives through the call.
        unsafe { self.web.Navigate(PCWSTR(wide(&url).as_ptr())) }
    }
    fn fit(&self, w: u32, h: u32) -> Result<()> {
        // SAFETY: a plain call.
        unsafe { self.controller.SetBounds(RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 })? };
        self.visual.SetSize(windows_numerics::Vector2 { X: w as f32, Y: h as f32 })
    }
    fn run(&self, js: &str, then: impl FnOnce(String) + 'static) -> Result<()> {
        // SAFETY: the text ends in a zero and lives through the call.
        unsafe { self.web.ExecuteScript(PCWSTR(wide(js).as_ptr()), &ExecuteScriptCompletedHandler::create(Box::new(move |_, r| { then(serde_json::from_str::<serde_json::Value>(&r).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()); Ok(()) }))) }
    }
}

struct Page {
    asks: mpsc::Receiver<Ask>, tell: UnboundedSender<From>, window: HWND, env: ICoreWebView2Environment, compositor: Compositor,
    sheet: Sheet, root: ContainerVisual, camera: Camera, number: Cell<u32>,
    paper: RefCell<Option<(Sheet, Option<PathBuf>)>>,
}

impl Page {
    fn say(&self, t: Told) { let _ = self.tell.unbounded_send(From::Told(t)); }

    fn new(window: HWND, asks: mpsc::Receiver<Ask>, tell: UnboundedSender<From>) -> Result<Rc<Self>> {
        // SAFETY: see `work`.
        unsafe {
            let folder = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Ugot").join("WebView2");
            let options = CoreWebView2EnvironmentOptions::default();
            options.set_additional_browser_arguments("--disable-background-networking --disable-component-update --disable-domain-reliability --no-pings --dns-prefetch-disable --disable-features=msSmartScreenProtection,msWebOOUI,msPdfOOUI".into());
            // A crash is not reported to Microsoft: there may be mail in it.
            options.set_is_custom_crash_reporting_enabled(true);
            let options: ICoreWebView2EnvironmentOptions = options.into();
            let got = Rc::new(RefCell::new(None));
            CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
                Box::new(move |h| CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), PCWSTR(wide(&folder.to_string_lossy()).as_ptr()), &options, &h).map_err(webview2_com::Error::WindowsError)),
                Box::new({ let got = got.clone(); move |e, v| { *got.borrow_mut() = Some(e.map(|()| v)); Ok(()) } })).map_err(known)?;
            let Some(env) = got.take().transpose()?.flatten() else { return dead() };
            let compositor = Compositor::new()?;
            let root = compositor.CreateContainerVisual()?;
            let sheet = Sheet::new(&env, window, &compositor, { let tell = tell.clone(); move |url, ours| { let _ = tell.unbounded_send(From::Told(Told::Link { url, ours })); } })?;
            root.Children()?.InsertAtTop(&sheet.visual)?;
            root.SetSize(windows_numerics::Vector2 { X: 800., Y: 600. })?;
            sheet.fit(800, 600)?;
            sheet.controller.SetIsVisible(true)?;

            let mut t = 0i64;
            sheet.web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new({ let tell = tell.clone(); move |web, _| {
                let (Some(web), tell) = (web, tell.clone()) else { return Ok(()) };
                web.ExecuteScript(PCWSTR(wide(SCRIPT).as_ptr()), &ExecuteScriptCompletedHandler::create(Box::new(move |_, _| { let _ = tell.unbounded_send(From::Told(Told::Loaded)); Ok(()) })))
            }})), &mut t)?;
            sheet.mouse.add_CursorChanged(&CursorChangedEventHandler::create(Box::new({ let tell = tell.clone(); move |c, _| {
                let mut id = 0;
                if let Some(c) = c { c.SystemCursorId(&mut id)? }
                let _ = tell.unbounded_send(From::Told(Told::Pointer(match PCWSTR(id as usize as *const u16) { IDC_HAND => Pointer::Hand, IDC_IBEAM => Pointer::Text, _ => Pointer::Arrow })));
                Ok(())
            }})), &mut t)?;
            let bar: ICoreWebView2_12 = sheet.web.cast()?;
            bar.add_StatusBarTextChanged(&StatusBarTextChangedEventHandler::create(Box::new({ let tell = tell.clone(); move |web, _| {
                if let Some(w) = web { let w: ICoreWebView2_12 = w.cast()?; let _ = tell.unbounded_send(From::Told(Told::Over(Some(text(|p| w.StatusBarText(p)))))); }
                Ok(())
            }})), &mut t)?;
            sheet.web.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new({ let tell = tell.clone(); move |_, a| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
                if let Some(a) = a { a.ProcessFailedKind(&mut kind)? }
                if [COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED].contains(&kind) { let _ = tell.unbounded_send(From::Told(Told::Gone(t!("The page stopped ({})", kind.0)))); }
                Ok(())
            }})), &mut t)?;
            let camera = Camera::new(&root, tell.clone())?;
            Ok(Rc::new(Self { asks, tell, window, env, compositor, sheet, root, camera, number: Cell::new(0), paper: RefCell::default() }))
        }
    }

    fn answer(&self, a: Ask) -> Result<()> {
        let (c, m) = (&self.sheet.controller, &self.sheet.mouse);
        let place = |x: f64, y: f64| POINT { x: x as i32, y: y as i32 };
        // SAFETY: see `work`.
        unsafe {
            match a {
                Ask::Load(html) => { self.number.set(self.number.get() + 1); self.sheet.load(&html, self.number.get()) }
                Ask::Size { w, h, scale } => {
                    let (w, h) = (w.clamp(1, 16_000), h.clamp(1, 16_000));
                    self.root.SetSize(windows_numerics::Vector2 { X: w as f32, Y: h as f32 })?;
                    self.camera.fit(w, h)?;
                    c.SetRasterizationScale(scale.clamp(0.25, 8.))?;
                    self.sheet.fit(w, h)
                }
                Ask::Zoom(z) => c.SetZoomFactor(z),
                Ask::Background([r, g, b]) => c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b }),
                Ask::Mouse { kind, x, y, down, clicks } => {
                    let held = if down { COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON } else { COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE };
                    let kind = match kind { Mouse::Move => COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, Mouse::Down if clicks == 2 => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK, Mouse::Down => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN, Mouse::Up => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, Mouse::Leave => return m.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, held, 0, POINT::default()) };
                    m.SendMouseInput(kind, held, 0, place(x, y))
                }
                Ask::Wheel { x, y, dx, dy } => {
                    // A step of 120 moves the page by 100 of its own pixels.
                    let mut scale = 1.;
                    c.RasterizationScale(&mut scale)?;
                    let step = |d: f64| ((d / scale * 1.2).round() as i32) as u32;
                    if dy != 0. { m.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, step(-dy), place(x, y))? }
                    if dx != 0. { m.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, step(dx), place(x, y))? }
                    Ok(())
                }
                Ask::Run { id, js } => { let tell = self.tell.clone(); self.sheet.run(&js, move |text| { let _ = tell.unbounded_send(From::Told(Told::Answer { id, text })); }) }
                Ask::Paper { html, to } => self.paper(&html, to).inspect_err(|e| self.say(Told::Paper(Some(e.message())))),
                Ask::Seen => { self.camera.seen(); Ok(()) }
            }
        }
    }

    fn paper(&self, html: &str, to: Option<PathBuf>) -> Result<()> {
        let sheet = Sheet::new(&self.env, self.window, &self.compositor, |_, _| {})?;
        sheet.fit(PAPER.0, PAPER.1)?;
        let mut t = 0i64;
        // SAFETY: see `work`. The timer belongs to our window and is answered in `window_proc`.
        unsafe {
            sheet.controller.SetIsVisible(true)?;
            let window = self.window.0 as isize;
            sheet.web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |web, _| {
                let Some(web) = web else { return Ok(()) };
                // The messages are put in their frames only now, and images take a moment.
                web.ExecuteScript(PCWSTR(wide(SCRIPT).as_ptr()), &ExecuteScriptCompletedHandler::create(Box::new(move |_, _| { SetTimer(Some(HWND(window as _)), 1, SETTLE as u32, None); Ok(()) })))
            })), &mut t)?;
        }
        self.number.set(self.number.get() + 1);
        sheet.load(html, self.number.get())?;
        *self.paper.borrow_mut() = Some((sheet, to));
        Ok(())
    }
    fn print(&self) -> Result<()> {
        let paper = self.paper.borrow();
        let Some((sheet, to)) = &*paper else { return Ok(()) };
        let (web, to, tell, env) = (sheet.web.clone(), to.clone(), self.tell.clone(), self.env.clone());
        sheet.run("ugot.tick()", move |_| {
            let done = tell.clone();
            // SAFETY: see `work`.
            let r = unsafe { (|| match &to {
                None => web.cast::<ICoreWebView2_16>()?.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM),
                Some(to) => {
                    let s = env.cast::<ICoreWebView2Environment6>()?.CreatePrintSettings()?;
                    // In inches.
                    let edge = 42. / 72.;
                    s.SetMarginTop(edge)?; s.SetMarginBottom(edge)?; s.SetMarginLeft(edge)?; s.SetMarginRight(edge)?;
                    s.SetShouldPrintBackgrounds(true)?;
                    s.SetShouldPrintHeaderAndFooter(false)?;
                    web.cast::<ICoreWebView2_7>()?.PrintToPdf(PCWSTR(wide(&to.to_string_lossy()).as_ptr()), &s, &PrintToPdfCompletedHandler::create(Box::new(move |e, ok| { let _ = done.unbounded_send(From::Told(Told::Paper(match e { Ok(()) if ok => None, Ok(()) => Some(t!("the file could not be written").into()), Err(e) => Some(e.message()) }))); Ok(()) })))
                }
            })() };
            if let Err(e) = r { let _ = tell.unbounded_send(From::Told(Told::Paper(Some(e.message())))); }
        })
    }
}

/// Takes pictures of a visual whenever it changes. The next one waits until the last was taken over.
struct Camera { shots: Arc<Mutex<Shots>>, pool: Direct3D11CaptureFramePool, session: GraphicsCaptureSession, device: IDirect3DDevice }
struct Shots { device: ID3D11Device, context: ID3D11DeviceContext, copy: Option<(ID3D11Texture2D, u32, u32)>, sent: bool, late: bool, tell: UnboundedSender<From> }
// SAFETY: a Direct3D 11 device may be used from any thread, and its context from one at a time, which the lock sees to.
unsafe impl Send for Shots {}

impl Camera {
    fn new(of: &ContainerVisual, tell: UnboundedSender<From>) -> Result<Self> {
        // SAFETY: plain calls with pointers to locals that live through them.
        unsafe {
            let (mut device, mut context) = (None, None);
            let mut make = |kind| D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context));
            make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP))?;
            let (Some(device), Some(context)) = (device, context) else { return dead() };
            // The capture works with the same device on a thread of its own.
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let shared: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let item = GraphicsCaptureItem::CreateFromVisual(of)?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&shared, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, SizeInt32 { Width: 800, Height: 600 })?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(false);
            let shots = Arc::new(Mutex::new(Shots { device, context, copy: None, sent: false, late: false, tell }));
            pool.FrameArrived(&TypedEventHandler::new({ let shots = shots.clone(); move |pool: Ref<Direct3D11CaptureFramePool>, _| {
                let Some(pool) = pool.as_ref() else { return Ok(()) };
                let frame = pool.TryGetNextFrame()?;
                let Ok(mut s) = shots.lock() else { return Ok(()) };
                s.take(&frame)?;
                if s.sent { s.late = true; Ok(()) } else { s.send() }
            }}))?;
            session.StartCapture()?;
            Ok(Self { shots, pool, session, device: shared })
        }
    }
    fn fit(&self, w: u32, h: u32) -> Result<()> { self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, SizeInt32 { Width: w as i32, Height: h as i32 }) }
    fn seen(&self) {
        let Ok(mut s) = self.shots.lock() else { return };
        s.sent = false;
        if std::mem::take(&mut s.late) { if let Err(e) = s.send() { log::warn!("page: {e}") } }
    }
}
impl Drop for Camera { fn drop(&mut self) { let _ = self.session.Close(); let _ = self.pool.Close(); } }

impl Shots {
    /// Keeps a copy that the processor can read.
    fn take(&mut self, frame: &Direct3D11CaptureFrame) -> Result<()> {
        // SAFETY: both textures belong to this device and have the same size and format.
        unsafe {
            let from: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            from.GetDesc(&mut d);
            if self.copy.as_ref().is_none_or(|c| (c.1, c.2) != (d.Width, d.Height)) {
                (d.Usage, d.BindFlags, d.CPUAccessFlags, d.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
                let mut t = None;
                self.device.CreateTexture2D(&d, None, Some(&mut t))?;
                let Some(t) = t else { return dead() };
                self.copy = Some((t, d.Width, d.Height));
            }
            if let Some(c) = &self.copy { self.context.CopyResource(&c.0, &from) }
        }
        Ok(())
    }
    fn send(&mut self) -> Result<()> {
        let Some((t, w, h)) = &self.copy else { return Ok(()) };
        let (row, mut data) = (*w as usize * 4, vec![0; *w as usize * *h as usize * 4]);
        // SAFETY: while it is mapped the texture has `h` rows of `RowPitch` bytes, of which at least `row` are pixels.
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for (y, to) in data.chunks_exact_mut(row).enumerate() { to.copy_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row)) }
            self.context.Unmap(t, 0);
        }
        self.sent = true;
        let _ = self.tell.unbounded_send(From::Picture(*w, *h, data));
        Ok(())
    }
}
