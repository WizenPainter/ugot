extern crate gpui_kit as gpui;

mod ai_apps;
mod app;
#[cfg(feature = "bench")]
mod bench;
mod commands;
mod demo;
mod files;
mod format;
mod fresh;
mod fuzzy;
mod html;
mod keys;
mod marks;
mod mac;
mod notify;
mod print;
#[cfg(feature = "driver")]
mod real;
mod scripts;
mod selection;
mod snippets;
mod services;
mod status;
mod theme;
mod timings;
mod updates;
mod views;
mod web;
mod when;
mod who;
mod window;
mod zones;

use ugot_core::{secrets, KeychainSecrets, MemorySecrets, SecretStore, Store};
use gpui_kit::*;
use std::{borrow::Cow, sync::Arc};

gpui_kit::assets::icon_assets!(Icons, [Archive, Trash, Clock, Send, Reply, ReplyAll, Forward, Sparkles, Paperclip, Mail, Pencil, Tag, X, CircleAlert, RefreshCw, Check, ArrowLeft, Plus, Eye, EyeOff, Inbox, Star, StarOff, Search, Settings, Folder, PanelLeft, ChevronRight, ChevronDown, Copy, Bold, Italic, Link, List, ListOrdered, TextQuote, ChevronUp, ShieldAlert, Bell, BellOff, File, FileText, FileArchive, Image, Music, Film, Sheet, Download]);

/// The app's icons, then those the components draw themselves.
struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match Icons.load(path)? { Some(b) => Ok(Some(b)), None => gpui_kit::assets::Assets.load(path) }
    }
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> { gpui_kit::assets::Assets.list(path) }
}

/// The version for the Mac App Store, which runs in Apple's sandbox.
pub const STORE: bool = cfg!(feature = "store");

fn support() -> std::path::PathBuf { std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support") }

/// The folder and the Keychain service. The app was called Courier once: a mailbox from then stays
/// where it is, because its files may be open and its key is kept under the same name.
/// The version from the App Store keeps its mail in its sandbox, but the Keychain is the same one. Under a name of its
/// own it can never replace the keys and passwords of a Ugot from the website.
fn name() -> &'static str { if STORE && cfg!(feature = "driver") { "Ugot Trial" } else if STORE { "Ugot App Store" } else { name_in(&support()) } }
fn name_in(support: &std::path::Path) -> &'static str {
    let has = |n: &str| support.join(n).join("mail.db").exists();
    if has("Courier") && !has("Ugot") { "Courier" } else { "Ugot" }
}

fn data_dir() -> std::path::PathBuf {
    support().join(name())
}

fn open_store(secrets: &dyn SecretStore) -> ugot_core::Result<Store> {
    let path = data_dir().join("mail.db");
    let key = secrets::database_key(secrets, path.exists())?;
    Store::open(&path, &key)
}

fn fail(what: &str, e: impl std::fmt::Display) -> ! { eprintln!("{what}: {e}"); std::process::exit(1) }

fn main() {
    #[cfg(feature = "bench")]
    let began = std::time::Instant::now();
    let arg = std::env::args().nth(1).unwrap_or_default();
    let bench = cfg!(feature = "bench") && arg == "--bench";
    let demo = arg == "--demo" || bench;
    // Test builds only: a throwaway mailbox on a mail server on this Mac.
    let test = cfg!(feature = "driver") && arg == "--test-server";
    // Another build may know this option. Without it the real mail would be opened.
    if arg.starts_with("--") && !demo && !test { fail(&arg, "this build of Ugot has no such option") }
    // For tests that quit and come back.
    let kept = std::env::var_os("UGOT_TEST_DB").filter(|_| test).map(std::path::PathBuf::from);
    let secrets: Arc<dyn SecretStore> = if demo || test { Arc::new(MemorySecrets::default()) } else { Arc::new(KeychainSecrets::new(name())) };
    let store = if bench { made_up() } else if demo { demo::store().and_then(|s| { if let Some(what) = std::env::args().nth(2) { demo::trouble(&s, &what)? } Ok(s) }) } else if let Some(p) = &kept { Store::open(p, &[7; 32]) } else if test { Store::open_in_memory() } else { open_store(&*secrets) }.unwrap_or_else(|e| fail("Ugot could not open its mail store", e));
    // Started by an AI app, which talks over standard input and output.
    if arg == "mcp" { return ugot_mcp::run_stdio(store).unwrap_or_else(|e| fail("ugot mcp", e)) }
    let (services, problem) = services::Services::start(store.clone(), secrets, demo);
    #[cfg(feature = "driver")]
    if test && std::env::args().len() > 2 { add_test_account(&services) }
    let (outside, from) = futures::channel::mpsc::unbounded();
    let app = gpui_kit::application().with_assets(Assets);
    // Kept until there is a window, because macOS starts the app with them.
    app.on_open_urls({ let outside = outside.clone(); move |urls| for u in urls { let _ = outside.unbounded_send(views::daily::Outside::Url(u)); } });
    app.run(move |cx| {
        gpui_kit::init(cx);
        #[cfg(feature = "driver")]
        real::start();
        cx.on_system_notification_response(move |r, _| { let _ = outside.unbounded_send(views::daily::Outside::Notice(r.tag.to_string(), r.action_id.map(|a| a.to_string()))); });
        cx.set_app_identity("co.ugotmai.app", "Ugot");
        theme::start(store.clone(), cx);
        scripts::start(if demo || test { None } else { Some(data_dir()) }, cx);
        let theirs = cx.key_bindings().borrow().bindings().len();
        bind_all(cx);
        keys::start(theirs, store.clone(), cx);
        cx.on_action(|_: &commands::Quit, cx| cx.quit());
        cx.on_action(|_: &commands::Hide, cx| cx.hide());
        // Closing the only window would end the app, and with it new mail.
        cx.on_action(|_: &commands::CloseWindow, cx| cx.hide());
        cx.on_action(|_: &commands::Minimize, cx| in_window(cx, |w| w.minimize_window()));
        cx.on_action(|_: &commands::Zoom, cx| in_window(cx, |w| w.zoom_window()));
        cx.on_action(|_: &commands::FullScreen, cx| in_window(cx, |w| w.toggle_fullscreen()));
        let remember = (!demo && !test || kept.is_some()).then(|| store.clone());
        let (bounds, display_id) = window::restore(remember.as_ref(), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            window_min_size: Some(window::MIN),
            titlebar: Some(TitlebarOptions { title: Some("Ugot".into()), appears_transparent: true, traffic_light_position: Some(point(px(14.), px(15.))) }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let view = cx.new(|cx| app::Ugot::new(services, window, cx));
            view.read(cx).focus.clone().focus(window, cx);
            if remember.is_some() { view.update(cx, |v, cx| v.tell_palette(cx)) }
            window::watch(remember, window, cx);
            timings::watch(window, cx);
            window.observe_window_appearance(|_, cx| if theme::looks(cx).mode.is_none() { theme::apply(cx) }).detach();
            view.update(cx, |v, cx| { v.listen(from, window, cx); v.follow_updates(cx) });
            #[cfg(feature = "bench")]
            if bench { bench::start(view.clone(), began, window, cx) }
            if let Some(p) = problem { view.update(cx, |v, cx| v.say(p, None, true, cx)) }
            view
        }).detach();
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        cx.activate(true);
    });
}

#[cfg(feature = "bench")]
fn made_up() -> ugot_core::Result<Store> { bench::store(std::path::Path::new(&std::env::args().nth(2).unwrap_or_else(|| fail("--bench", "needs a file")))) }
#[cfg(not(feature = "bench"))]
fn made_up() -> ugot_core::Result<Store> { demo::store() }

/// `ugot --test-server [IMAP_PORT SMTP_PORT]`: without ports it starts with no account.
#[cfg(feature = "driver")]
fn add_test_account(s: &services::Services) {
    use ugot_core::{Endpoint, Security, ServerSettings};
    let at = |n: usize| Endpoint::new("127.0.0.1", std::env::args().nth(n).and_then(|p| p.parse().ok()).unwrap_or(0), Security::None);
    let settings = ServerSettings::imap(at(2), at(3), "testuser");
    let engine = s.engine.as_ref().unwrap_or_else(|| fail("test server", "no mail engine"));
    if let Err(e) = futures::executor::block_on(engine.add_account(ugot_mail::Login { email: "me@test.dev".into(), name: "Jay".into(), password: "testpass".into(), outgoing_password: None, settings })) { fail("test server", format!("{e:?}")) }
}

fn in_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    cx.defer(move |cx| if let Some(w) = cx.active_window() { let _ = w.update(cx, |_, window, _| f(window)); });
}

/// The usual keys of every view. `keys` then puts the user's in their place.
fn bind_all(cx: &mut App) {
    commands::bind(cx);
    views::palette::bind(cx);
    views::composer::bind(cx);
    views::person::bind(cx);
    views::recipients::bind(cx);
    views::connect::bind(cx);
    views::settings::bind(cx);
    views::arrange::bind(cx);
    views::daily::bind(cx);
    views::clock::bind(cx);
}

fn menus(cx: &mut App) {
    use gpui_kit::component::input;
    use commands::{Cmd, Do};
    let item = |cmd: Cmd| MenuItem::action(commands::COMMANDS.iter().find(|c| c.cmd == cmd).map_or("", |c| c.label), Do(cmd));
    cx.set_menus([
        Menu::new("Ugot").items([item(Cmd::Settings), #[cfg(not(feature = "store"))] item(Cmd::Update), MenuItem::separator(), MenuItem::action("Hide Ugot", commands::Hide), MenuItem::separator(), MenuItem::action("Quit Ugot", commands::Quit)]),
        Menu::new("File").items([item(Cmd::Compose), MenuItem::separator(), item(Cmd::SaveFiles), item(Cmd::SaveMail), item(Cmd::SavePdf), item(Cmd::Print), MenuItem::separator(), MenuItem::action("Close Window", commands::CloseWindow)]),
        Menu::new("Edit").items([item(Cmd::Undo), MenuItem::separator(), MenuItem::os_action("Cut", input::Cut, OsAction::Cut), MenuItem::os_action("Copy", input::Copy, OsAction::Copy), MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll), MenuItem::separator(), item(Cmd::Find), item(Cmd::FindNext), item(Cmd::FindPrevious), item(Cmd::Search), MenuItem::separator(), item(Cmd::CopyText)]),
        Menu::new("Message").items([item(Cmd::Reply), item(Cmd::ReplyAll), item(Cmd::Forward), item(Cmd::IntroReply), MenuItem::separator(), item(Cmd::SendLater), item(Cmd::Remind), item(Cmd::Snippets), MenuItem::separator(),
            item(Cmd::Archive), item(Cmd::Trash), item(Cmd::Snooze), item(Cmd::ToggleStar), item(Cmd::ToggleRead), MenuItem::separator(),
            item(Cmd::MoveToInbox), item(Cmd::MoveTo), item(Cmd::Label), MenuItem::separator(), item(Cmd::Spam), item(Cmd::Block), item(Cmd::Mute), item(Cmd::DeleteMessage), MenuItem::separator(),
            item(Cmd::Look), item(Cmd::Source), MenuItem::separator(), item(Cmd::Unsubscribe), item(Cmd::Newsletters), item(Cmd::Zero), MenuItem::separator(), item(Cmd::ReadAll), item(Cmd::EmptySpam), item(Cmd::EmptyTrash)]),
        Menu::new("View").items([item(Cmd::Palette), item(Cmd::Unread), item(Cmd::WithFiles), item(Cmd::Refresh), MenuItem::separator(), item(Cmd::Sidebar), item(Cmd::NewGroup), MenuItem::separator(), item(Cmd::Larger), item(Cmd::Smaller), item(Cmd::NormalSize), MenuItem::separator(), item(Cmd::ToggleTheme)]),
        Menu::new("Window").items([MenuItem::action("Minimise", commands::Minimize), MenuItem::action("Zoom", commands::Zoom), MenuItem::action("Full Screen", commands::FullScreen)]),
        Menu::new("Help").items([MenuItem::action("Do anything by its name…", Do(Cmd::Palette)), item(Cmd::Shortcuts), MenuItem::action("Change shortcuts…", keys::DoEntry("Settings: Shortcuts".into()))]),
    ]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mailbox_from_before_the_new_name_is_found() {
        let d = std::env::temp_dir().join(format!("ugot-name-{}", std::process::id()));
        let add = |n: &str| { std::fs::create_dir_all(d.join(n)).unwrap(); std::fs::write(d.join(n).join("mail.db"), "").unwrap() };
        assert_eq!(super::name_in(&d), "Ugot");
        // A folder without a mailbox is no reason.
        std::fs::create_dir_all(d.join("Courier")).unwrap();
        assert_eq!(super::name_in(&d), "Ugot");
        add("Courier");
        assert_eq!(super::name_in(&d), "Courier");
        add("Ugot");
        assert_eq!(super::name_in(&d), "Ugot");
        std::fs::remove_dir_all(d).unwrap();
    }
}
