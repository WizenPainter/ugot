// No console window behind the app. Where another program started it, such as an AI app, its input and output still work.
#![cfg_attr(all(windows, not(any(test, feature = "driver"))), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

#[macro_use]
extern crate ugot_say;

mod ai_apps;
mod app;
#[cfg(not(target_os = "macos"))]
mod background;
#[cfg(feature = "bench")]
mod bench;
/// What the calendar is about, apart from drawing it, is shared with the iPhone.
mod calendar { pub use ugot_core::calendar::{days::*, demo, typed}; }
mod commands;
mod demo;
mod files;
mod fresh;
mod fuzzy;
mod html;
mod keys;
mod marks;
mod notify;
mod print;
mod quit;
#[cfg(all(feature = "driver", target_os = "macos"))]
mod real;
#[cfg(target_os = "macos")]
mod placed;
mod scripts;
mod selection;
mod snippets;
mod services;
mod status;
#[cfg_attr(target_os = "macos", path = "system/mac.rs")]
#[cfg_attr(windows, path = "system/windows.rs")]
#[cfg_attr(not(any(target_os = "macos", windows)), path = "system/linux.rs")]
mod system;
mod theme;
mod timings;
mod updates;
mod views;
#[cfg_attr(not(target_os = "macos"), path = "web/drawn.rs")]
mod web;
mod window;
mod words;

use ugot_core::{format, when, who, zones};
use ugot_core::{secrets, KeychainSecrets, MemorySecrets, SecretStore, Store};
use gpui_kit::*;
use std::{borrow::Cow, sync::Arc};

// Those the components have by default are only in a finished app: a debug build looks for them on the computer that made it.
gpui_kit::assets::icon_assets!(Icons, [Ellipsis, Archive, Trash, Clock, Send, Reply, ReplyAll, Forward, Sparkles, Paperclip, Mail, Pencil, Tag, X, CircleAlert, RefreshCw, Check, ArrowLeft, Plus, Eye, EyeOff, Inbox, Star, StarOff, Search, Settings, Folder, PanelLeft, ChevronRight, ChevronDown, Copy, Bold, Italic, Link, List, ListOrdered, TextQuote, ChevronUp, ShieldAlert, Bell, BellOff, CalendarDays, ChevronLeft, Globe, Repeat, Video, MapPin, Users, File, FileText, FileArchive, Image, Music, Film, Sheet, Download, Lock, Minus, Plane, Luggage, TriangleAlert, AtSign, Calendar, CircleCheck, ExternalLink, Info, Loader, Palette, StarFill, SlidersHorizontal, Cloud, CloudOff]);

/// The app's icons, then those the components draw themselves.
struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match Icons.load(path)? { Some(b) => Ok(Some(b)), None => gpui_kit::assets::Assets.load(path) }
    }
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> { gpui_kit::assets::Assets.list(path) }
}

/// The version for the Mac App Store, which runs in Apple's sandbox, or for the Microsoft Store.
pub const STORE: bool = cfg!(feature = "store");
/// The one to try things with, beside the installed Ugot. It never looks for that one's mail or passwords.
pub const TRIAL: bool = cfg!(feature = "trial");
#[cfg(all(feature = "trial", any(feature = "store", not(target_os = "macos"))))]
compile_error!("the trial is made for the Mac only, by UGOT_TRIAL=1 ./make_app.sh");
/// It does not update itself, and leaves the settings of other apps alone.
pub const ALONE: bool = STORE || TRIAL;
/// What it is called, and what macOS knows it by. The same stand in make_app.sh.
pub const TITLE: &str = if TRIAL { "Ugot Trial" } else { "Ugot" };
#[cfg(target_os = "macos")]
const ID: &str = if TRIAL { "co.ugotmai.trial" } else { "co.ugotmai.app" };

/// The folder and the Keychain service. The app was called Courier once: a mailbox from then stays
/// where it is, because its files may be open and its key is kept under the same name.
/// The version from the App Store keeps its mail in its sandbox, but the Keychain is the same one. Under a name of its
/// own it can never replace the keys and passwords of a Ugot from the website.
fn name() -> &'static str { if TRIAL { "Ugot Trial App" } else if STORE && cfg!(feature = "driver") { "Ugot Trial" } else if STORE { "Ugot App Store" } else { name_in(&system::support()) } }
fn name_in(support: &std::path::Path) -> &'static str {
    let has = |n: &str| support.join(n).join("mail.db").exists();
    if has("Courier") && !has("Ugot") { "Courier" } else { "Ugot" }
}

fn data_dir() -> std::path::PathBuf {
    system::support().join(name())
}
/// Only this user may look inside. The Mac's folders are that way already.
#[cfg(target_os = "linux")]
fn private(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

fn open_store(secrets: &dyn SecretStore) -> ugot_core::Result<Store> {
    let path = data_dir().join("mail.db");
    #[cfg(target_os = "linux")]
    private(&data_dir()).map_err(|e| ugot_core::Error::Invalid(format!("{}: {e}", data_dir().display())))?;
    let key = secrets::database_key(secrets, path.exists())?;
    open_at(&path, &key)
}
/// A database from an older Ugot is copied before it changes. If that cannot be done, a person says whether to go on. Nobody else may.
fn open_at(path: &std::path::Path, key: &[u8; 32]) -> ugot_core::Result<Store> {
    let why = match Store::open_with_copy(path, key) { Err(ugot_core::Error::NoCopy(why)) => why, r => return r };
    log::warn!("no copy of the database: {why}");
    if std::env::args().nth(1).is_some_and(|a| a == "mcp") { return Err(ugot_core::Error::Invalid(t!("Ugot could not copy its mail database before the update: {why}. Open Ugot to decide what to do").into())) }
    if !go_on_without(&why) { std::process::exit(0) }
    Store::open(path, key)
}
fn go_on_without(why: &str) -> bool {
    #[cfg(feature = "driver")]
    if let Ok(a) = std::env::var("UGOT_TEST_ANSWER") { eprintln!("asked: {why}"); return a == "yes" }
    let title = t!("Ugot could not make a copy of your mail database");
    let text = t!("This version of Ugot changes how it keeps your mail. Before that it makes a copy, but: {why}.\n\nYou can make room and open Ugot again. Or go on without a copy: if something goes wrong then, Ugot has to fetch your mail again, and what is only on this computer would be lost, such as drafts and snoozed mail.");
    system::sure(title, &text, t!("Go on without a copy"), t!("Quit"))
}
/// Before the settings can be read: in the language of the system.
fn speak_early(system: &[String]) { ugot_core::lang::choose(ugot_core::lang::fitting(system)) }

fn fail(what: &str, e: impl std::fmt::Display) -> ! {
    #[cfg(not(target_os = "macos"))]
    if what.starts_with("Ugot ") && std::env::args().nth(1).is_none_or(|a| a != "mcp") { background::explain(format!("{what}: {e}.")) }
    eprintln!("{what}: {e}"); std::process::exit(1)
}

fn main() {
    #[cfg(feature = "bench")]
    let began = std::time::Instant::now();
    #[cfg(target_os = "macos")]
    placed::remember();
    let arg = std::env::args().nth(1).unwrap_or_default();
    let bench = cfg!(feature = "bench") && arg == "--bench";
    let demo = arg == "--demo" || bench;
    // Test builds only: a throwaway mailbox on a mail server on this Mac.
    let test = cfg!(feature = "driver") && arg == "--test-server";
    // Another build may know this option. Without it the real mail would be opened.
    if arg.starts_with("--") && !demo && !test { fail(&arg, "this build of Ugot has no such option") }
    let (outside, from) = futures::channel::mpsc::unbounded();
    #[cfg(not(target_os = "macos"))]
    if !demo && !test && arg != "mcp" {
        // A mail address that another app wants to write to comes as the first word.
        let outside = outside.clone();
        if !system::only_one(&arg, { let outside = outside.clone(); move |word| { let _ = outside.unbounded_send(views::daily::Outside::Url(word)); } }) { return }
        if !arg.is_empty() { let _ = outside.unbounded_send(views::daily::Outside::Url(arg.clone())); }
    }
    // For tests that quit and come back.
    let kept = std::env::var_os("UGOT_TEST_DB").filter(|_| test).map(std::path::PathBuf::from);
    let secrets: Arc<dyn SecretStore> = if demo || test { Arc::new(MemorySecrets::default()) } else { Arc::new(KeychainSecrets::new(name())) };
    let spoken: Vec<String> = if demo || test { std::env::var("UGOT_TEST_LANG").into_iter().collect() } else { sys_locale::get_locales().collect() };
    speak_early(&spoken);
    let store = if bench { made_up() } else if demo { demo::store().and_then(|s| { let what = std::env::args().nth(2); if let Some(what) = what.as_ref().filter(|w| *w != "calendar") { demo::trouble(&s, what)? } calendar::demo::fill(&s, what.as_deref() == Some("calendar"))?; Ok(s) }) } else if let Some(p) = &kept { open_at(p, &[7; 32]) } else if test { Store::open_in_memory() } else { open_store(&*secrets) }.unwrap_or_else(|e| fail("Ugot could not open its mail store", e));
    // Started by an AI app, which talks over standard input and output.
    if arg == "mcp" { return ugot_mcp::run_stdio(store).unwrap_or_else(|e| fail("ugot mcp", e)) }
    // Before anything is said. Tests and the demo stay English unless they ask.
    speak(&store, spoken);
    ugot_core::when::set_region(&views::calendar::region());
    let (services, problem) = services::Services::start(store.clone(), secrets, demo);
    #[cfg(feature = "driver")]
    if test && std::env::args().len() > 2 { add_test_account(&services) }
    // Else it is light or dark as the system is at that hour.
    #[cfg(feature = "driver")]
    if let (true, Ok(t)) = (demo || test, std::env::var("UGOT_TEST_THEME")) { let _ = store.set_setting("theme", &t); }
    #[cfg(feature = "driver")]
    if let (true, Some(n)) = (demo || test, std::env::var("UGOT_TEST_SIZE").ok().and_then(|n| n.parse::<u32>().ok())) { let _ = store.set_setting("looks", &theme::Looks { size: n, ..Default::default() }); }
    #[cfg(feature = "driver")]
    if test && std::env::var_os("UGOT_TEST_PHONE").is_some() { add_accounts_for_a_phone(&services).unwrap_or_else(|e| fail("test accounts", e)) }
    // A made-up model on this computer.
    #[cfg(feature = "driver")]
    if let (true, Ok(url), Some(a)) = (demo || test, std::env::var("UGOT_TEST_AI"), &services.assistant) { if let Err(e) = a.configure(ugot_ai::ProviderConfig { preset: "custom".into(), base_url: url, model: "test".into() }, None) { fail("test model", e) } }
    let app = gpui_kit::application().with_assets(Assets);
    #[cfg(not(target_os = "macos"))]
    let app = app.with_quit_mode(QuitMode::Explicit);
    // Kept until there is a window, because macOS starts the app with them.
    app.on_open_urls({ let outside = outside.clone(); move |urls| for u in urls { let _ = outside.unbounded_send(views::daily::Outside::Url(u)); } });
    app.run(move |cx| {
        gpui_kit::init(cx);
        #[cfg(all(feature = "driver", target_os = "macos"))]
        real::start();
        cx.on_system_notification_response(move |r, _| { let _ = outside.unbounded_send(views::daily::Outside::Notice(r.tag.to_string(), r.action_id.map(|a| a.to_string()))); });
        #[cfg(target_os = "macos")]
        cx.set_app_identity(ID, TITLE);
        #[cfg(not(target_os = "macos"))]
        cx.set_app_identity(system::APP, "Ugot");
        #[cfg(not(target_os = "macos"))]
        web::bind(cx);
        theme::start(store.clone(), cx);
        scripts::start(if demo || test { None } else { Some(data_dir()) }, cx);
        let theirs = cx.key_bindings().borrow().bindings().len();
        bind_all(cx);
        keys::start(theirs, store.clone(), cx);
        #[cfg(feature = "driver")]
        if std::env::var_os("UGOT_TEST_PAGE").is_some() { cx.observe_keystrokes(|e, _, _| eprintln!("key: {:?} {:?}", e.keystroke, e.action.as_ref().map(|a| a.name()))).detach() }
        cx.on_action(|_: &commands::Quit, cx| quit::quit(cx));
        quit::start(cx);
        cx.on_action(|_: &commands::Hide, cx| cx.hide());
        // Closing the only window would end the app, and with it new mail.
        #[cfg(target_os = "macos")]
        cx.on_action(|_: &commands::CloseWindow, cx| cx.hide());
        #[cfg(not(target_os = "macos"))]
        cx.on_action(|_: &commands::CloseWindow, cx| in_window(cx, |w| w.remove_window()));
        cx.on_action(|_: &commands::Minimize, cx| in_window(cx, |w| w.minimize_window()));
        cx.on_action(|_: &commands::Zoom, cx| in_window(cx, |w| w.zoom_window()));
        cx.on_action(|_: &commands::FullScreen, cx| in_window(cx, |w| w.toggle_fullscreen()));
        let remember = (!demo && !test || kept.is_some()).then(|| store.clone());
        let problem = std::cell::RefCell::new(problem);
        let open = move |services: services::Services, from, cx: &mut App| {
        let (remember, problem) = (remember.clone(), problem.take());
        let (bounds, display_id) = window::restore(remember.as_ref(), cx);
        let least = Some(window::MIN);
        // Windows makes no window smaller than that, not even for a test of what fits.
        #[cfg(feature = "driver")]
        let least = least.filter(|_| std::env::var_os("GPUI_KIT_DRIVER_SIZE").is_none());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            window_min_size: least,
            // A test need not take the screen of whoever works here.
            #[cfg(feature = "driver")]
            show: std::env::var_os("UGOT_TEST_HIDDEN").is_none(),
            titlebar: Some(TitlebarOptions { title: Some(TITLE.into()), appears_transparent: cfg!(target_os = "macos"), traffic_light_position: Some(point(px(14.), px(15.))) }),
            window_background: WindowBackgroundAppearance::Opaque,
            // The name of the .desktop file, by which a Linux desktop finds the icon.
            app_id: cfg!(target_os = "linux").then(|| "ugot".into()),
            ..Default::default()
        };
        let shown = std::rc::Rc::new(std::cell::RefCell::new(None));
        gpui_kit::open_window(options, cx, { let shown = shown.clone(); move |window, cx| {
            let view = cx.new(|cx| app::Ugot::new(services, window, cx));
            view.read(cx).focus.clone().focus(window, cx);
            if remember.is_some() { view.update(cx, |v, cx| v.tell_palette(cx)) }
            window::watch(remember, window, cx);
            timings::watch(window, cx);
            window.observe_window_appearance(|_, cx| if theme::looks(cx).mode.is_none() { theme::apply(cx) }).detach();
            view.update(cx, |v, cx| { v.listen(from, window, cx); v.follow_updates(cx); #[cfg(target_os = "macos")] v.follow_placed(window, cx) });
            #[cfg(feature = "bench")]
            if bench { bench::start(view.clone(), began, window, cx) }
            if let Some(p) = problem { view.update(cx, |v, cx| v.say(p, None, true, cx)) }
            *shown.borrow_mut() = Some(view.clone());
            view
        }}).detach();
        shown.take()
        };
        #[cfg(target_os = "macos")]
        {
            open(services, from, cx);
            cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        }
        #[cfg(not(target_os = "macos"))]
        background::start(services, from, open, cx);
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
    if let Ok(t) = std::env::var("UGOT_TEST_THEME") { let _ = s.store.set_setting("theme", &t); }
    // More of them, each with a server of its own: `UGOT_TEST_MORE='[{"name":"Studio","imap":143,"smtp":25}]'`, or "pop", "jmap" and "bridge": true.
    let more: Vec<serde_json::Value> = std::env::var("UGOT_TEST_MORE").ok().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    for m in more {
        let at = |k: &str| Endpoint::new("127.0.0.1", m[k].as_u64().unwrap_or(0) as u16, Security::None);
        let mut settings = ServerSettings { bridge: m["bridge"] == true, ..ServerSettings::imap(at("imap"), at("smtp"), "testuser") };
        if m["pop"].is_u64() { (settings.protocol, settings.incoming) = (ugot_core::Protocol::Pop, at("pop")) }
        if let Some(p) = m["jmap"].as_u64() { (settings.protocol, settings.jmap_url) = (ugot_core::Protocol::Jmap, Some(format!("http://127.0.0.1:{p}/.well-known/jmap"))) }
        let name = m["name"].as_str().unwrap_or("More");
        match futures::executor::block_on(engine.add_account(ugot_mail::Login { email: format!("{}@test.dev", name.to_lowercase()), name: "Jay".into(), password: "testpass".into(), outgoing_password: None, settings })) {
            Ok(a) => { let _ = s.store.set_account_place(a.id, name, ""); }
            Err(e) => fail("test server", format!("{e:?}")),
        }
    }
}

/// One of every kind that "Set up your phone" tells apart. Their servers do not exist, and nothing asks for them.
#[cfg(feature = "driver")]
fn add_accounts_for_a_phone(s: &services::Services) -> ugot_core::Result<()> {
    use ugot_core::{AuthKind, Endpoint, NewAccount, Provider, Security, ServerSettings};
    let add = |email: &str, label: &str, provider, auth, host: &str, bridge| {
        let settings = ServerSettings { bridge, ..ServerSettings::imap(Endpoint::new(host, 993, Security::Tls), Endpoint::new(host, 465, Security::Tls), email) };
        let a = s.store.save_account(NewAccount { email: email.into(), name: "Alex Rivera".into(), provider, auth, settings })?;
        s.store.set_account_place(a.id, label, "")?;
        s.store.set_account_status(a.id, ugot_core::AccountStatus::Ok, None)?;
        s.secrets.set(&a.secret_key(), "test secret")
    };
    // The same colours to begin with on every computer.
    s.store.set_setting("theme", &"light")?;
    add("alex@example.com", "Studio", Provider::Imap, AuthKind::Password, "mail.example.invalid", false)?;
    add("alex.demo@example.org", "Gmail", Provider::Google, AuthKind::OAuth, "imap.example.invalid", false)?;
    add("alex@example.net", "Proton", Provider::Imap, AuthKind::Password, "bridge.example.invalid", true)?;
    add("home@example.com", "", Provider::Imap, AuthKind::Password, "nas.local", false)?;
    add("alex@example.org", "Proton 2", Provider::Imap, AuthKind::Password, "127.0.0.1", true)
}

fn in_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    cx.defer(move |cx| if let Some(w) = cx.active_window() { let _ = w.update(cx, |_, window, _| f(window)); });
}

/// The user's choice, or empty for what the system speaks.
pub const LANGUAGE: &str = "language";
/// What the system speaks, best first.
static SYSTEM: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
fn speak(store: &Store, system: Vec<String>) {
    let _ = SYSTEM.set(system);
    let chosen: String = store.setting(LANGUAGE).ok().flatten().unwrap_or_default();
    let code = if ugot_core::lang::ALL.iter().any(|l| l.code == chosen) { &chosen } else { ugot_core::lang::fitting(SYSTEM.get().map_or(&[][..], |v| v)) };
    ugot_core::lang::choose(code);
    // The menus of text fields are not ours.
    gpui_kit::component::set_locale(match code { "zh-Hans" => "zh-CN", "zh-Hant" => "zh-TW", "pt-BR" => "pt-BR", c => c.split('-').next().unwrap_or("en") });
}
/// From the settings: everything on the screen changes at once.
pub fn change_language(store: &Store, code: &str, cx: &mut App) {
    if store.set_setting(LANGUAGE, &code).is_err() { return }
    speak(store, vec![]);
    menus(cx);
    cx.refresh_windows();
}

/// The usual keys of every view. `keys` then puts the user's in their place.
fn bind_all(cx: &mut App) {
    commands::bind(cx);
    views::palette::bind(cx);
    views::composer::bind(cx);
    views::person::bind(cx);
    views::recipients::bind(cx);
    views::search::bind(cx);
    views::connect::bind(cx);
    views::phone::bind(cx);
    views::settings::bind(cx);
    views::arrange::bind(cx);
    views::daily::bind(cx);
    views::clock::bind(cx);
    views::calendar::bind(cx);
}

fn menus(cx: &mut App) {
    use gpui_kit::component::input;
    use commands::{Cmd, Do};
    let item = |cmd: Cmd| MenuItem::action(commands::COMMANDS.iter().find(|c| c.cmd == cmd).map_or("", |c| ugot_core::lang::tr(c.label)), Do(cmd));
    cx.set_menus([
        Menu::new(TITLE).items([item(Cmd::Settings), #[cfg(not(any(feature = "store", feature = "trial")))] item(Cmd::Update), MenuItem::separator(), #[cfg(target_os = "macos")] MenuItem::action(t!("Hide Ugot"), commands::Hide), #[cfg(target_os = "macos")] MenuItem::separator(), MenuItem::action(t!("Quit Ugot"), commands::Quit)]),
        Menu::new(t!("File||a menu")).items([item(Cmd::Compose), MenuItem::separator(), item(Cmd::SaveFiles), item(Cmd::SaveFilesAs), item(Cmd::SaveMail), item(Cmd::SavePdf), item(Cmd::Print), MenuItem::separator(), MenuItem::action(t!("Close Window"), commands::CloseWindow)]),
        Menu::new(t!("Edit||a menu")).items([item(Cmd::Undo), MenuItem::separator(), MenuItem::os_action(t!("Cut"), input::Cut, OsAction::Cut), MenuItem::os_action(t!("Copy"), input::Copy, OsAction::Copy), MenuItem::os_action(t!("Paste"), input::Paste, OsAction::Paste),
            MenuItem::os_action(t!("Select All"), input::SelectAll, OsAction::SelectAll), MenuItem::separator(), item(Cmd::Find), item(Cmd::FindNext), item(Cmd::FindPrevious), item(Cmd::Search), MenuItem::separator(), item(Cmd::CopyText)]),
        Menu::new(t!("Message||a menu")).items([item(Cmd::Reply), item(Cmd::ReplyAll), item(Cmd::Forward), item(Cmd::IntroReply), MenuItem::separator(), item(Cmd::SendLater), item(Cmd::Remind), item(Cmd::Snippets), item(Cmd::FreeTimes), MenuItem::separator(),
            item(Cmd::Archive), item(Cmd::Trash), item(Cmd::Snooze), item(Cmd::ToggleStar), item(Cmd::ToggleRead), MenuItem::separator(),
            item(Cmd::MoveToInbox), item(Cmd::MoveTo), item(Cmd::Label), MenuItem::separator(), item(Cmd::Spam), item(Cmd::Block), item(Cmd::Mute), item(Cmd::DeleteMessage), MenuItem::separator(),
            item(Cmd::Look), item(Cmd::Source), MenuItem::separator(), item(Cmd::Unsubscribe), item(Cmd::Newsletters), item(Cmd::Zero), MenuItem::separator(), item(Cmd::ReadAll), item(Cmd::EmptySpam), item(Cmd::EmptyTrash)]),
        Menu::new(t!("View||a menu")).items([item(Cmd::Palette), item(Cmd::Unread), item(Cmd::WithFiles), item(Cmd::Refresh), MenuItem::separator(), item(Cmd::Sidebar), item(Cmd::NewGroup), MenuItem::separator(), item(Cmd::Larger), item(Cmd::Smaller), item(Cmd::NormalSize), MenuItem::separator(), item(Cmd::ToggleTheme)]),
        Menu::new(t!("Window||a menu")).items([MenuItem::action(t!("Minimise"), commands::Minimize), MenuItem::action(t!("Zoom"), commands::Zoom), MenuItem::action(t!("Full Screen"), commands::FullScreen)]),
        Menu::new(t!("Help||a menu")).items([MenuItem::action(t!("Do anything by its name…"), Do(Cmd::Palette)), item(Cmd::Shortcuts), MenuItem::action(t!("Change shortcuts…"), keys::DoEntry("Settings: Shortcuts".into()))]),
    ]);
}

#[cfg(test)]
mod tests {
    /// Whatever stands in the home folder, and it is the same that the script writes into the app.
    #[cfg(feature = "trial")]
    #[test]
    fn the_trial_is_an_app_of_its_own() {
        assert_eq!((super::name(), super::TITLE, super::ID), ("Ugot Trial App", "Ugot Trial", "co.ugotmai.trial"));
        assert!(super::data_dir().ends_with("Library/Application Support/Ugot Trial App"));
        let script = include_str!("../../../make_app.sh");
        assert!(script.contains(&format!("NAME=\"{}\"", super::TITLE)) && script.contains(&format!("ID={}\n", super::ID)));
        let o = std::process::Command::new("sh").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/info.sh")).args(["0.1.3", super::ID, "20261225.0009", super::TITLE]).output().unwrap();
        let info = String::from_utf8(o.stdout).unwrap();
        // It cannot be chosen for mail addresses, and may ask for the calendars.
        assert!(info.contains("<string>co.ugotmai.trial</string>") && !info.contains("co.ugotmai.app") && !info.contains("mailto") && info.contains("NSCalendarsFullAccessUsageDescription"));
    }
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

#[cfg(test)]
mod icon_tests {
    use super::*;
    use core::prelude::v1::test;
    /// One that is not in the list above is an empty space, and nothing says so.
    #[test]
    fn every_icon_is_packed() {
        fn walk(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
            for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() { walk(&e, found); continue }
                let text = std::fs::read_to_string(&e).unwrap_or_default();
                found.extend(text.split("IconName::").skip(1).map(|t| t.chars().take_while(|c| c.is_alphanumeric()).collect()));
            }
        }
        // The spinner's, which is only named inside the library.
        let mut names = std::collections::BTreeSet::from(["Loader".to_string()]);
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut names);
        let file = |n: &str| { let mut f = String::new(); for (i, c) in n.char_indices() { if i > 0 && (c.is_uppercase() || c.is_ascii_digit()) { f.push('-') } f.extend(c.to_lowercase()) } format!("icons/{f}.svg") };
        let missing: Vec<&String> = names.iter().filter(|n| n.starts_with(char::is_uppercase) && !matches!(Assets.load(&file(n)), Ok(Some(_)))).collect();
        assert!(names.len() > 50 && missing.is_empty(), "{missing:?} of {}", names.len());
    }
}
