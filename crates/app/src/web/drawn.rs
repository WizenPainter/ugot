//! The page that shows mail on Windows and Linux, where the window library cannot hold a web view: an engine draws
//! it out of sight, this shows the pictures and passes on what the mouse does. The keyboard never leaves the window, so
//! every shortcut works here too, and menus and messages of the app are drawn over the page like over anything else.
//!
//! The same rules as on the Mac: no scripts from the page, nothing kept on disk, no navigation. See `html.rs`.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod engine;

use crate::commands::{Cmd, Do, COMMANDS};
use futures::{channel::mpsc::{UnboundedReceiver, UnboundedSender}, StreamExt};
use gpui_kit::component::{menu::{PopupMenu, PopupMenuItem}, spinner::Spinner, ActiveTheme};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::{cell::{Cell, RefCell}, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc, time::{Duration, Instant}};
use ugot_page::{Ask, Mouse, Pointer, Told};

pub struct Clicked {
    pub url: String,
    /// From our own page around the mail, not from inside a message.
    pub ours: bool,
}
pub enum FromPage { Link(Clicked), /// About this message, if the click was on one.
    Menu(Cmd, Option<i64>), /// The n-th of so many.
    Found(usize, usize), /// There is no page any more, and why.
    Gone(String), /// Printing did not work, and why.
    Paper(String) }

/// What an engine sends: words, or a picture with its size.
pub enum From { Told(Told), Picture(u32, u32, Vec<u8>) }

/// Below what belongs to the page, the same commands as the buttons and keys.
const MENU: &[Option<Cmd>] = &[Some(Cmd::Reply), Some(Cmd::ReplyAll), Some(Cmd::Forward), None, Some(Cmd::Archive), Some(Cmd::Trash), Some(Cmd::DeleteMessage), None, Some(Cmd::Find), Some(Cmd::CopyText), Some(Cmd::Source), Some(Cmd::Print)];

actions!(page, [CopyChosen]);
/// Before the app's own keys, so that the user's changes leave these alone. ctrl-c is copied by hand here, because the engine never sees it.
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("ctrl-c", CopyChosen, Some("Page")), KeyBinding::new("ctrl-insert", CopyChosen, Some("Page"))]) }

type Then = Box<dyn FnOnce(String, &mut Page, &mut Window, &mut Context<Page>)>;

/// What the app asks for, from places that have no window at hand.
struct Line {
    engine: RefCell<Option<engine::Engine>>, clicks: UnboundedSender<FromPage>,
    html: RefCell<String>, zoom: Cell<f32>, ground: Cell<[u8; 3]>, size: Cell<(u32, u32, f64)>,
    next: Cell<u32>, waiting: RefCell<HashMap<u32, Then>>,
    loaded: Cell<bool>, focused: Cell<bool>, at: Cell<(f64, f64)>,
}
impl Line {
    fn ask(&self, a: Ask) { if let Some(e) = &*self.engine.borrow() { e.ask(a) } }
    fn run(&self, js: impl Into<String>, then: impl FnOnce(String, &mut Page, &mut Window, &mut Context<Page>) + 'static) {
        let id = self.next.get() + 1;
        self.next.set(id);
        self.waiting.borrow_mut().insert(id, Box::new(then));
        self.ask(Ask::Run { id, js: js.into() });
    }
    fn dress(&self) {
        let c = self.ground.get();
        self.ask(Ask::Background(c));
        if self.loaded.get() { let dark = c.iter().map(|v| *v as u32).sum::<u32>() < 384; self.run(format!("ugot.dark({dark})"), |_, _, _, _| {}) }
    }
    /// Everything a new engine has to know.
    fn begin(&self) {
        self.waiting.borrow_mut().clear();
        self.loaded.set(false);
        let (w, h, scale) = self.size.get();
        if w > 0 { self.ask(Ask::Size { w, h, scale }) }
        self.ask(Ask::Background(self.ground.get()));
        self.ask(Ask::Zoom(self.zoom.get() as f64));
        self.ask(Ask::Load(self.html.borrow().clone()));
    }
}

/// The part of the window with the page in it.
pub struct Page {
    line: Rc<Line>, focus: FocusHandle,
    image: Option<Arc<RenderImage>>, size: (u32, u32),
    over: Option<String>, pointer: Pointer, held: bool, looked: Instant,
    ticking: bool, late: bool,
    /// A page was there. The first engine after a new installation takes seconds.
    begun: bool,
    menu: Option<(Point<Pixels>, Entity<PopupMenu>, Subscription)>,
    /// When the engine had to be started again.
    ended: Vec<Instant>,
    _listen: Task<()>, _focus: [Subscription; 2],
}

#[derive(Clone)]
pub struct View(Entity<Page>);
impl View {
    pub fn set_background(&self, c: Hsla, cx: &mut App) {
        let c: Rgba = c.into();
        let line = self.0.read(cx).line.clone();
        line.ground.set([c.r, c.g, c.b].map(|v| (v * 255.).round() as u8));
        line.dress();
    }
}
impl IntoElement for View { type Element = <Entity<Page> as IntoElement>::Element; fn into_element(self) -> Self::Element { self.0.into_element() } }

pub struct MailPage { pub view: View, line: Rc<Line> }

impl MailPage {
    pub fn new(clicks: UnboundedSender<FromPage>, window: &mut Window, cx: &mut App) -> Option<Self> {
        // The demo inside tests draws nothing.
        if cfg!(test) { return None }
        let (engine, from) = match engine::Engine::start() { Ok(e) => e, Err(e) => { let _ = clicks.unbounded_send(FromPage::Gone(e)); return None } };
        let line = Rc::new(Line { engine: RefCell::new(Some(engine)), clicks, html: RefCell::default(), zoom: Cell::new(1.), ground: Cell::new([255; 3]), size: Cell::default(), next: Cell::default(), waiting: RefCell::default(), loaded: Cell::default(), focused: Cell::default(), at: Cell::default() });
        let view = cx.new(|cx| Page::new(line.clone(), from, window, cx));
        Some(Self { view: View(view), line })
    }
    /// Selects the text if the page was clicked last.
    pub fn select_all(&self) -> bool {
        if !self.line.focused.get() { return false }
        let (x, y) = self.line.at.get();
        self.line.run(format!("ugot.all({x},{y})"), |_, _, _, _| {});
        true
    }
    /// Most of a page down or up.
    pub fn scroll(&self, down: bool) { self.line.run(format!("scrollBy({{ top: innerHeight * {}, behavior: 'smooth' }}); ''", if down { "0.85" } else { "-0.85" }), |_, _, _, _| {}) }
    /// Shows or hides who the newest message went to.
    pub fn details(&self) { self.line.run("(() => { const d = [...document.querySelectorAll('.msg[open]>.more')].pop(); if (d) { d.open = !d.open; if (d.open) d.scrollIntoView({ block: 'nearest', behavior: 'smooth' }) } return '' })()", |_, _, _, _| {}) }
    /// Marks these words. `step` is 1 for the next place, -1 for the one before, 0 to begin. Nothing typed takes the marks away.
    pub fn find(&self, words: &str, step: i32) {
        let Ok(words) = serde_json::to_string(words) else { return };
        self.line.run(format!("{}({words},{step})", include_str!("../find.js").trim_end().trim_end_matches(';')), |r, page, _, _| if let Some((a, b)) = r.split_once('/') {
            let _ = page.line.clicks.unbounded_send(FromPage::Found(a.parse().unwrap_or(0), b.parse().unwrap_or(0)));
        });
    }
    /// The last page loaded is laid out.
    #[cfg(feature = "bench")]
    pub fn ready(&self) -> bool { self.line.loaded.get() }
    /// The size of everything on the page, 1 being normal.
    pub fn zoom(&self, z: f32) { if self.line.zoom.replace(z) != z { self.line.ask(Ask::Zoom(z as f64)) } }
    pub fn load(&self, html: &str) {
        let html = html.replace("-apple-system,", "system-ui,");
        self.line.loaded.set(false);
        // Answers about the page before are of no use any more.
        self.line.waiting.borrow_mut().clear();
        self.line.ask(Ask::Load(html.clone()));
        *self.line.html.borrow_mut() = html;
    }
    /// Shows the print dialog, or without it writes a PDF to `to`.
    pub fn paper(&self, html: &str, to: Option<PathBuf>) { self.line.ask(Ask::Paper { html: html.replace("-apple-system,", "system-ui,"), to }) }
}

impl Page {
    fn new(line: Rc<Line>, from: UnboundedReceiver<From>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subs = [cx.on_focus(&focus, window, |this, _, _| this.line.focused.set(true)), cx.on_blur(&focus, window, |this, _, _| this.line.focused.set(false))];
        let listen = Self::listen(from, window, cx);
        Self { line, focus, image: None, size: (0, 0), over: None, pointer: Pointer::Arrow, held: false, looked: Instant::now(), ticking: false, late: false, begun: false, menu: None, ended: vec![], _listen: listen, _focus: subs }
    }
    fn listen(mut from: UnboundedReceiver<From>, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| while let Some(f) = from.next().await {
            if this.update_in(cx, |this, window, cx| this.hear(f, window, cx)).is_err() { break }
        })
    }

    fn hear(&mut self, f: From, window: &mut Window, cx: &mut Context<Self>) {
        match f {
            From::Picture(w, h, data) => {
                self.line.ask(Ask::Seen);
                let Some(image) = image::RgbaImage::from_raw(w, h, data) else { return };
                let old = self.image.replace(Arc::new(RenderImage::new(vec![image::Frame::new(image)])));
                if let Some(old) = old { let _ = window.drop_image(old); }
                self.size = (w, h);
                self.tick(window, cx);
                cx.notify();
            }
            From::Told(t) => match t {
                Told::Loaded => {
                    self.line.loaded.set(true);
                    if !std::mem::replace(&mut self.begun, true) { cx.notify() }
                    (self.ticking, self.late) = (false, false);
                    self.line.dress();
                    self.tick(window, cx);
                    // For tests, whether anything in the mail could run, and how high it is.
                    #[cfg(feature = "driver")]
                    if std::env::var_os("UGOT_TEST_PAGE").is_some() {
                        cx.spawn_in(window, async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(1500)).await;
                            let _ = this.update(cx, |this, _| this.line.run("JSON.stringify({title: document.title, own: window.ugotOwn === undefined, frames: [...document.querySelectorAll('iframe')].map(f => { const d = f.contentDocument; return { high: f.clientHeight, title: d ? d.title : '', text: d && d.body ? d.body.innerText.slice(0, 60) : '' } })})", |r, _, _, _| eprintln!("page: {r}")));
                        }).detach();
                    }
                    // A picture further down that arrives changes nothing in sight, but the height of its message.
                    cx.spawn_in(window, async move |this, cx| for ms in [60, 200, 600, 1500, 4000] {
                        cx.background_executor().timer(Duration::from_millis(ms)).await;
                        if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() { break }
                    }).detach();
                }
                Told::Answer { id, text } => { let then = self.line.waiting.borrow_mut().remove(&id); if let Some(f) = then { f(text, self, window, cx) } }
                Told::Link { url, ours } => { let _ = self.line.clicks.unbounded_send(FromPage::Link(Clicked { url, ours })); }
                Told::Over(url) => { let url = url.filter(|u| !u.is_empty()); if self.over != url { self.over = url; cx.notify() } }
                Told::Pointer(p) => if self.pointer != p { self.pointer = p; cx.notify() },
                Told::Paper(Some(e)) => { let _ = self.line.clicks.unbounded_send(FromPage::Paper(e)); }
                Told::Paper(None) | Told::Picture { .. } => {}
                Told::Gone(why) => self.gone(why, window, cx),
            },
        }
    }
    /// A mail may crash the engine. Then there is a new one, unless that keeps happening.
    fn gone(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        log::warn!("the page is gone: {why}");
        self.line.engine.borrow_mut().take();
        self.ended.retain(|t| t.elapsed() < Duration::from_secs(60));
        self.ended.push(Instant::now());
        let again = if self.ended.len() > 3 || engine::hopeless(&why) { Err(why) } else { engine::Engine::start() };
        match again {
            Ok((e, from)) => { *self.line.engine.borrow_mut() = Some(e); self._listen = Self::listen(from, window, cx); self.line.begin() }
            Err(e) => { let _ = self.line.clicks.unbounded_send(FromPage::Gone(e)); }
        }
    }
    /// Gives every message its height, now that something was drawn.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.line.loaded.get() { return }
        if self.ticking { self.late = true; return }
        self.ticking = true;
        let _ = window;
        self.line.run("ugot.tick()", |_, this, window, cx| {
            let _ = &window;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let _ = this.update_in(cx, |this, window, cx| { this.ticking = false; if std::mem::take(&mut this.late) { this.tick(window, cx) } });
            }).detach();
            let _ = this;
        });
        let _ = cx;
    }

    /// From the window to the page, in real pixels.
    fn inside(&self, p: Point<Pixels>, bounds: Bounds<Pixels>, scale: f32) -> (f64, f64) { let d = p - bounds.origin; ((f32::from(d.x) * scale) as f64, (f32::from(d.y) * scale) as f64) }
    /// In the pixels of the page's own script, which its size changes.
    fn script_place(&self, (x, y): (f64, f64)) -> (f64, f64) { let z = self.line.size.get().2 * self.line.zoom.get() as f64; if z > 0. { (x / z, y / z) } else { (x, y) } }

    fn right_click(&mut self, at: Point<Pixels>, inside: (f64, f64), cx: &mut Context<Self>) {
        let _ = cx;
        let (x, y) = self.script_place(inside);
        self.line.run(format!("ugot.at({x},{y})"), move |r, this, window, cx| {
            let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
            let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            let (link, chosen, id, ours) = (text("link"), text("text"), text("id").parse::<i64>().ok(), v["ours"] == true);
            let clicks = this.line.clicks.clone();
            // On someone: the app shows its own menu.
            if ours && link.starts_with("ugot-person:") { let _ = clicks.unbounded_send(FromPage::Link(Clicked { url: format!("{link}/menu"), ours })); return }
            let web = link.get(..4).is_some_and(|l| l.eq_ignore_ascii_case("http")) || link.get(..7).is_some_and(|l| l.eq_ignore_ascii_case("mailto:"));
            let menu = PopupMenu::build(window, cx, |mut menu, _, _| {
                let put = |label: &'static str, text: String| PopupMenuItem::new(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
                if web {
                    let (clicks, url) = (clicks.clone(), link.clone());
                    menu = menu.item(PopupMenuItem::new(t!("Open link")).on_click(move |_, _, _| { let _ = clicks.unbounded_send(FromPage::Link(Clicked { url: url.clone(), ours: false })); })).item(put(t!("Copy link"), link.clone()));
                }
                if !chosen.is_empty() { menu = menu.item(put(t!("Copy"), chosen.clone())) }
                if web || !chosen.is_empty() { menu = menu.separator() }
                for cmd in MENU {
                    let Some(c) = cmd.and_then(|cmd| COMMANDS.iter().find(|c| c.cmd == cmd)) else { menu = menu.separator(); continue };
                    let (cmd, clicks) = (c.cmd, clicks.clone());
                    menu = menu.item(PopupMenuItem::new(if cmd == Cmd::DeleteMessage { t!("Delete only this message") } else { ugot_core::lang::tr(c.label) }).action(Box::new(Do(cmd))).on_click(move |_, _, _| { let _ = clicks.unbounded_send(FromPage::Menu(cmd, id)); }));
                }
                menu
            });
            let sub = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| { this.menu = None; this.focus.focus(window, cx); cx.notify() });
            menu.focus_handle(cx).focus(window, cx);
            this.menu = Some((at, menu, sub));
            cx.notify();
        });
    }
    fn copy(&mut self, _: &CopyChosen, _: &mut Window, _: &mut Context<Self>) {
        self.line.run("ugot.chosen()", |text, _, _, cx| if !text.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(text)) });
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let c = cx.theme().colors;
        let paint = canvas(move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal), {
            let me = me.clone();
            move |bounds, hitbox, window, cx| {
                let scale = window.scale_factor();
                let pixels = |v: Pixels| (f32::from(v) * scale).round().max(1.) as u32;
                let want = (pixels(bounds.size.width), pixels(bounds.size.height), scale as f64);
                let (image, size, pointer, line) = { let p = me.read(cx); (p.image.clone(), p.size, p.pointer, p.line.clone()) };
                if line.size.replace(want) != want { line.ask(Ask::Size { w: want.0, h: want.1, scale: want.2 }) }
                if let Some(image) = image {
                    // At its own size, also while the window is being resized and the next picture is not there yet.
                    let own = Bounds::new(bounds.origin, gpui_kit::size(px(size.0 as f32 / scale), px(size.1 as f32 / scale)));
                    window.with_content_mask(Some(ContentMask { bounds, ..Default::default() }), |window| { let _ = window.paint_image(own, own, Corners::default(), image, 0, false); });
                }
                window.set_cursor_style(match pointer { Pointer::Arrow => CursorStyle::Arrow, Pointer::Hand => CursorStyle::PointingHand, Pointer::Text => CursorStyle::IBeam }, &hitbox);
                window.on_mouse_event({ let (me, hitbox) = (me.clone(), hitbox.clone()); move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) { return }
                    me.update(cx, |this, cx| {
                        let at = this.inside(e.position, bounds, scale);
                        this.focus.focus(window, cx);
                        match e.button {
                            MouseButton::Left => { this.held = true; this.line.at.set(this.script_place(at)); this.line.ask(Ask::Mouse { kind: Mouse::Down, x: at.0, y: at.1, down: true, clicks: e.click_count as u32 }) }
                            MouseButton::Right => this.right_click(e.position, at, cx),
                            _ => {}
                        }
                    });
                    cx.stop_propagation();
                }});
                window.on_mouse_event({ let me = me.clone(); move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !me.read(cx).held { return }
                    me.update(cx, |this, _| { this.held = false; let at = this.inside(e.position, bounds, scale); this.line.ask(Ask::Mouse { kind: Mouse::Up, x: at.0, y: at.1, down: false, clicks: e.click_count as u32 }) });
                }});
                window.on_mouse_event({ let (me, hitbox) = (me.clone(), hitbox.clone()); move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble { return }
                    let (held, here) = (me.read(cx).held, hitbox.is_hovered(window));
                    if !held && !here { if me.read(cx).over.is_some() || me.read(cx).pointer != Pointer::Arrow { me.update(cx, |this, cx| { (this.over, this.pointer) = (None, Pointer::Arrow); this.line.ask(Ask::Mouse { kind: Mouse::Leave, x: 0., y: 0., down: false, clicks: 0 }); cx.notify() }) } return }
                    me.update(cx, |this, cx| {
                        let at = this.inside(e.position, bounds, scale);
                        this.line.ask(Ask::Mouse { kind: Mouse::Move, x: at.0, y: at.1, down: held, clicks: 0 });
                        // The engine on Linux does not say what the pointer should look like.
                        if engine::ASK_POINTER && !held && this.looked.elapsed() > Duration::from_millis(80) && this.line.loaded.get() {
                            this.looked = Instant::now();
                            let (x, y) = this.script_place(at);
                            this.line.run(format!("ugot.text({x},{y})"), |r, this, _, cx| { let p = if this.over.is_some() { Pointer::Hand } else if r == "text" { Pointer::Text } else { Pointer::Arrow }; if this.pointer != p { this.pointer = p; cx.notify() } });
                        }
                        let _ = cx;
                    });
                }});
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.should_handle_scroll(window) { return }
                    me.update(cx, |this, _| {
                        let ((x, y), d) = (this.inside(e.position, bounds, scale), e.delta.pixel_delta(px(33.)));
                        this.line.ask(Ask::Wheel { x, y, dx: (-f32::from(d.x) * scale) as f64, dy: (-f32::from(d.y) * scale) as f64 });
                    });
                    cx.stop_propagation();
                });
            }
        }).size_full();
        div().id("page").role(Role::Document).aria_label(t!("Message")).size_full().relative().overflow_hidden().key_context("Page").track_focus(&self.focus).on_action(cx.listener(Self::copy))
            .child(paint)
            .when(!self.begun && !self.line.html.borrow().is_empty(), |d| d.child(div().id("page-waits").absolute().inset_0().flex().items_center().justify_center().child(Spinner::new())))
            // Where a link really leads, before it is clicked.
            .when_some(self.over.clone().filter(|u| !u.starts_with("ugot-")), |d, url| d.child(div().absolute().bottom_0().left_0().max_w(relative(0.8)).px_2().py(px(2.)).rounded_tr_md().border_1().border_color(c.border).bg(c.popover).text_color(c.popover_foreground).text_xs().truncate().child(crate::format::shorten(&url, 200))))
            .children(self.menu.as_ref().map(|(at, menu, _)| deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(div().occlude().child(menu.clone()))).with_priority(2)))
    }
}
