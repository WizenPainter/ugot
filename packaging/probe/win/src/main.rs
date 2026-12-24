#![allow(unused)]
use std::{cell::RefCell, rc::Rc, sync::{atomic::{AtomicU32, Ordering::SeqCst}, Arc}, time::{Duration, Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::Result;
use windows::{core::*, Foundation::TypedEventHandler, Graphics::{Capture::*, DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat}, SizeInt32}, System::DispatcherQueueController, UI::Composition::*, Win32::{Foundation::*, Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, IDXGIDevice}}, System::{Com::*, LibraryLoader::*, WinRT::{*, Direct3D11::*}}, UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*}}};

fn pump(ms: u64) { let end = Instant::now() + Duration::from_millis(ms); unsafe { while Instant::now() < end { let mut m = MSG::default(); while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { let _ = TranslateMessage(&m); DispatchMessageW(&m); } std::thread::sleep(Duration::from_millis(2)); } } }
fn js(w: &ICoreWebView2, code: &str) {
    let (c, short) = (CoTaskMemPWSTR::from(code), code.chars().take(40).collect::<String>());
    unsafe { let _ = w.ExecuteScript(*c.as_ref().as_pcwstr(), &ExecuteScriptCompletedHandler::create(Box::new(move |e, r| { println!("js {short} -> {r} {e:?}"); Ok(()) }))); }
}
extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { unsafe { DefWindowProcW(h, m, w, l) } }

fn main() -> Result<()> { unsafe {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    println!("capture supported: {:?}", GraphicsCaptureSession::IsSupported());
    let queue = CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE });
    println!("queue {:?}", queue.is_ok());
    let inst = GetModuleHandleW(None)?;
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: w!("probe"), ..Default::default() });
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("probe"), w!("probe"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 900, 700, None, None, Some(inst.into()), None)?;
    let mut dev = None; let mut ctx = None;
    let mut kind = D3D_DRIVER_TYPE_HARDWARE;
    if D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)).is_err() { kind = D3D_DRIVER_TYPE_WARP; D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))?; }
    println!("device {kind:?}");
    let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
    let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;
    let comp = Compositor::new()?;
    let root = comp.CreateContainerVisual()?;
    root.SetSize(windows_numerics::Vector2 { X: 800., Y: 600. })?;
    let web = comp.CreateContainerVisual()?;
    web.SetRelativeSizeAdjustment(windows_numerics::Vector2 { X: 1., Y: 1. })?;
    root.Children()?.InsertAtTop(&web)?;
    let env: Rc<RefCell<Option<ICoreWebView2Environment>>> = Default::default();
    let dir = CoTaskMemPWSTR::from(std::env::temp_dir().join("probe-web").to_str().unwrap());
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(Box::new({ let dir = dir; move |h| CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), *dir.as_ref().as_pcwstr(), None, &h).map_err(webview2_com::Error::WindowsError) }), Box::new({ let env = env.clone(); move |e, v| { println!("env {e:?}"); *env.borrow_mut() = v; Ok(()) } })).unwrap();
    let env: ICoreWebView2Environment3 = env.borrow().clone().unwrap().cast()?;
    let got: Rc<RefCell<Option<ICoreWebView2CompositionController>>> = Default::default();
    CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(Box::new(move |h| env.CreateCoreWebView2CompositionController(hwnd, &h).map_err(webview2_com::Error::WindowsError)), Box::new({ let got = got.clone(); move |e, v| { println!("controller {e:?}"); *got.borrow_mut() = v; Ok(()) } })).unwrap();
    let cc = got.borrow().clone().unwrap();
    cc.SetRootVisualTarget(&web)?;
    let c: ICoreWebView2Controller = cc.cast()?;
    c.SetBounds(RECT { left: 0, top: 0, right: 800, bottom: 600 })?;
    c.SetIsVisible(true)?;
    let v = c.CoreWebView2()?;
    v.Settings()?.SetIsScriptEnabled(std::env::args().nth(1).as_deref() == Some("scripts"))?;
    let mut t = 0i64;
    v.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(|_, a| { let a = a.unwrap(); let mut u = PWSTR::null(); a.Uri(&mut u)?; let u = u.to_string().unwrap(); println!("navigate {}", u.chars().take(60).collect::<String>()); if u.starts_with("http") { a.SetCancel(true)?; } Ok(()) })), &mut t)?;
    v.add_FrameNavigationStarting(&NavigationStartingEventHandler::create(Box::new(|_, a| { let a = a.unwrap(); let mut u = PWSTR::null(); a.Uri(&mut u)?; let u = u.to_string().unwrap(); println!("frame navigates {}", u.chars().take(60).collect::<String>()); if u.starts_with("http") { a.SetCancel(true)?; } Ok(()) })), &mut t)?;
    c.add_GotFocus(&FocusChangedEventHandler::create(Box::new(|_, _| { println!("got focus"); Ok(()) })), &mut t)?;
    cc.add_CursorChanged(&CursorChangedEventHandler::create(Box::new(|c, _| { let mut id = 0u32; c.unwrap().SystemCursorId(&mut id)?; println!("cursor {id}"); Ok(()) })), &mut t)?;
    // capture
    let item = GraphicsCaptureItem::CreateFromVisual(&root)?;
    let size = item.Size()?; println!("item {size:?}");
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, SizeInt32 { Width: 800, Height: 600 })?;
    let session = pool.CreateCaptureSession(&item)?;
    let n = Arc::new(AtomicU32::new(0));
    pool.FrameArrived(&TypedEventHandler::new({ let n = n.clone(); move |p: Ref<Direct3D11CaptureFramePool>, _| {
        if let Ok(f) = p.as_ref().unwrap().TryGetNextFrame() {
            let k = n.fetch_add(1, SeqCst);
            let tex: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut d = D3D11_TEXTURE2D_DESC::default(); tex.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags, d.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
            let mut s = None; dev.CreateTexture2D(&d, None, Some(&mut s))?; let s = s.unwrap();
            ctx.CopyResource(&s, &tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default(); ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut px = Vec::new();
            for y in 0..d.Height as usize { let r = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), d.Width as usize * 4); for p in r.chunks(4) { px.extend([p[2], p[1], p[0], p[3]]) } }
            ctx.Unmap(&s, 0);
            let mut e = png::Encoder::new(std::fs::File::create(format!("out/frame-{:03}.png", k.min(999))).unwrap(), d.Width, d.Height); e.set_color(png::ColorType::Rgba); e.set_depth(png::BitDepth::Eight); e.write_header().unwrap().write_image_data(&px).unwrap();
        }
        Ok(())
    } }))?;
    session.StartCapture()?;
    let html = CoTaskMemPWSTR::from(format!("<meta http-equiv='Content-Security-Policy' content=\"default-src 'none'; style-src 'unsafe-inline'; frame-src https:\"><script>document.title='RAN'</script><h1>Captured</h1><details id=d><summary>fold</summary>inside</details><iframe sandbox='allow-same-origin' data-mail='<a id=l href=\"https://real.example/\">link in the mail</a>'></iframe>{}", (0..200).map(|i| format!("<p>Line {i} <a href='https://x.example/{i}'>link</a></p>")).collect::<String>()).as_str());
    v.NavigateToString(*html.as_ref().as_pcwstr())?;
    pump(2500); println!("frames {}", n.load(SeqCst));
    js(&v, "window.n=[];document.addEventListener('click',e=>window.n.push('click'));addEventListener('scroll',()=>window.n.push('scroll'));document.querySelector('#d').addEventListener('toggle',()=>window.n.push('toggle'));addEventListener('contextmenu',()=>window.n.push('menu'));const f=document.querySelector('iframe');f.addEventListener('load',()=>window.n.push('load'));f.srcdoc=f.dataset.mail;document.title+' '+devicePixelRatio");
    pump(700);
    js(&v, "document.querySelector('iframe').contentDocument.body.innerText");
    cc.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, (-120i32) as u32, POINT { x: 100, y: 400 })?;
    pump(700); println!("frames {}", n.load(SeqCst));
    js(&v, "document.querySelector('#d').open=true;String(scrollY)"); pump(500);
    js(&v, "scrollTo(0,0);''"); pump(500);
    js(&v, "(()=>{const r=document.querySelector('p a').getBoundingClientRect();return [r.x,r.y].join()})()"); pump(200);
    for k in [COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP] { cc.SendMouseInput(k, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, 0, POINT { x: 30, y: 85 })?; pump(100) }
    pump(500); println!("frames {} focus {:?} ours {:?}", n.load(SeqCst), GetFocus(), hwnd);
    js(&v, "document.querySelector('p a').click();document.querySelector('iframe').contentDocument.querySelector('#l').click();''"); pump(600);
    js(&v, "window.n.join()+' '+document.title+' '+document.querySelector('#d').open"); pump(500);
    println!("border {:?} cursor {:?}", session.SetIsBorderRequired(false), session.SetIsCursorCaptureEnabled(false));
    println!("clear {:?}", c.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 }));
    let a = n.load(SeqCst);
    for _ in 0..60 { cc.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, (-30i32) as u32, POINT { x: 100, y: 400 })?; pump(33) }
    println!("frames while scrolling 2 s: {}", n.load(SeqCst) - a);
    js(&v, "document.addEventListener('mouseup',()=>window.n.push('up'));setTimeout(()=>window.n.push('timer'),10);requestAnimationFrame(()=>window.n.push('raf'));new ResizeObserver(()=>window.n.push('observer')).observe(document.body);window.p=new Promise(r=>r()).then(()=>window.n.push('promise'));''"); pump(400);
    js(&v, "window.n.join()"); pump(300);
    Ok(())
} }
