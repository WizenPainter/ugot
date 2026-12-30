//! What goes on when the window is closed, on systems where that ends an app. On the Mac closing only hides it.
//! A message that is on its way still leaves. With the switch in Settings everything goes on until the user quits,
//! and starting Ugot again opens the window.

use crate::{app::Ugot, notify::Prefs, services::Services, views::{daily::Outside, later}};
use chrono::Timelike;
use futures::{channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender}, StreamExt};
use gpui_kit::*;
use std::{cell::RefCell, rc::Rc, time::{Duration, Instant}};
use ugot_core::{now_ms, Event, SendStatus, Store};

pub const KEY: &str = "stay";
/// As long as a message may take to leave.
const PATIENCE: Duration = Duration::from_secs(120);

pub fn stays(store: &Store) -> bool { store.setting::<bool>(KEY).ok().flatten().unwrap_or(false) }

/// A message the user has sent, which leaves within a minute if nothing keeps it.
fn leaving(store: &Store) -> bool {
    store.outbox().is_ok_and(|o| o.iter().any(|m| m.status == SendStatus::Sending || m.status == SendStatus::Queued && m.send_at < now_ms() + 60_000))
}

/// Opens the first window, and another whenever something comes from outside while there is none.
pub fn start(services: Services, mut from: UnboundedReceiver<Outside>, open: impl Fn(Services, UnboundedReceiver<Outside>, &mut App) -> Option<Entity<Ugot>> + 'static, cx: &mut App) {
    // The engine may be another one by the time the window closes.
    let services = Rc::new(RefCell::new(services));
    let show = Rc::new({ let services = services.clone(); move |cx: &mut App| -> UnboundedSender<Outside> {
        let (to, inside) = unbounded();
        let now = services.borrow().clone();
        if let Some(view) = open(now, inside, cx) {
            let services = services.clone();
            cx.observe_release(&view, move |v, _| *services.borrow_mut() = v.services.clone()).detach();
        }
        to
    }});
    let mut to = show(cx);
    cx.on_window_closed({ let services = services.clone(); move |cx, _| if cx.windows().is_empty() { closed(services.borrow().store.clone(), cx) } }).detach();
    cx.spawn(async move |cx| while let Some(o) = from.next().await {
        cx.update(|cx| {
            if cx.windows().is_empty() { to = show(cx) }
            let _ = to.unbounded_send(o);
        });
    }).detach();
}

fn closed(store: Store, cx: &mut App) {
    let (began, mut events, mut looked) = (Instant::now(), store.subscribe(), 0);
    cx.spawn(async move |cx| loop {
        let more = cx.update(|cx| {
            if !cx.windows().is_empty() { return false }
            if !stays(&store) && (began.elapsed() > PATIENCE || !leaving(&store)) { crate::quit::quit(cx); return false }
            let (now, prefs) = (chrono::Local::now(), Prefs::load(&store));
            let minute = now.hour() * 60 + now.minute();
            let _ = store.wake_snoozed(now_ms());
            for r in store.wake_reminders(now_ms()).unwrap_or_default() { if let Some(n) = later::notice(&r, &store, &prefs, minute) { crate::notify::show(n, cx) } }
            if looked != now_ms() / 60_000 {
                looked = now_ms() / 60_000;
                for a in store.due_alerts(now_ms()).unwrap_or_default() { if let Some(n) = crate::views::calendar::next::notice(&a, &prefs) { crate::notify::show(n, cx) } }
            }
            loop {
                use tokio::sync::broadcast::error::TryRecvError;
                match events.try_recv() {
                    Ok(Event::Alert { tag, title, text }) => crate::notify::show(SystemNotification { tag: tag.into(), title: title.into(), body: text.into(), actions: vec![] }, cx),
                    Ok(e) => if let Some(n) = prefs.notice(&e, minute) { crate::notify::show(n, cx) },
                    Err(TryRecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
            true
        });
        if !more { break }
        cx.background_executor().timer(Duration::from_secs(1)).await;
    }).detach();
}

/// Ugot cannot start, and nobody sees what a program prints that was started from a menu.
pub fn explain(what: String) -> ! { ask(t!("Ugot could not open").into(), what, None) }
/// The same with another way out.
pub fn ask(title: String, what: String, other: Option<(String, fn())>) -> ! {
    eprintln!("{what}");
    gpui_kit::application().with_assets(crate::Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_app_identity(crate::system::APP, "Ugot");
        let options = WindowOptions { window_bounds: Some(WindowBounds::centered(None, size(px(560.), px(330.)), cx)), titlebar: Some(TitlebarOptions { title: Some("Ugot".into()), ..Default::default() }), app_id: Some(crate::system::APP.into()), ..Default::default() };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Ugot");
            cx.new(|_| Why { title: title.into(), text: what.into(), other })
        }).detach();
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        cx.activate(true);
    });
    std::process::exit(1)
}
struct Why { title: SharedString, text: SharedString, other: Option<(String, fn())> }
impl Render for Why {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::component::{button::{Button, ButtonVariants}, v_flex, ActiveTheme};
        let c = cx.theme().colors;
        v_flex().size_full().p_6().gap_4().bg(c.background).text_color(c.foreground).text_size(px(14.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(self.title.clone()))
            .child(div().id("why").flex_1().min_h_0().overflow_y_scroll().child(self.text.clone()))
            .child(div().flex().justify_end().gap_2().children(self.other.clone().map(|(label, go)| Button::new("other").label(label).on_click(move |_, _, _| go()))).child(Button::new("quit").primary().label(t!("Quit")).on_click(|_, _, cx| cx.quit())))
    }
}
