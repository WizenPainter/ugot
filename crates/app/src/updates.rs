//! Newer versions of Ugot. Once a day it asks GitHub for the number of the newest release, which says nothing about
//! the user, and shows a line in the sidebar. Only a click there fetches one, and only what Apple has checked,
//! our certificate has signed and is newer than this one is installed. On Windows and Linux there is no such
//! signature yet, so there a click only opens the page to download it from. They come out on other days than the Mac's,
//! so only a release that has a file for this system counts.

use crate::app::Ugot;
use crate::theme::px;
use gpui_kit::{assets::IconName, component::{h_flex, tooltip::Tooltip, ActiveTheme, Icon, Sizable}, prelude::FluentBuilder, Role, *};
#[cfg(target_os = "macos")]
use std::{path::{Path, PathBuf}, process::{Command, Stdio}};
use std::time::Duration;

pub const KEY: &str = "look_for_updates";
/// When GitHub answered last.
pub const LOOKED: &str = "looked_for_updates_at";
#[cfg(target_os = "macos")]
const NEWEST: &str = "https://api.github.com/repos/WizenPainter/ugot/releases/latest";
#[cfg(not(target_os = "macos"))]
const NEWEST: &str = "https://api.github.com/repos/WizenPainter/ugot/releases?per_page=100";
/// How the file for this system is called: what is before the version, and after it.
#[cfg(not(target_os = "macos"))]
const FILE: (&str, &str) = if cfg!(windows) { ("Ugot-", "-windows-x64-setup.exe") } else { ("ugot-", "-linux-x86_64.tar.gz") };
/// Where the newest one is, once GitHub has said it.
#[cfg(not(target_os = "macos"))]
static PAGE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
#[cfg(not(target_os = "macos"))]
const RELEASES: &str = "https://github.com/WizenPainter/ugot/releases";
#[cfg(target_os = "macos")]
const FILES: &str = "https://github.com/WizenPainter/ugot/releases/download";
#[cfg(target_os = "macos")]
/// What codesign must find: Apple's root, this app and the developer who signs it.
pub(crate) const OURS: &str = "=anchor apple generic and identifier \"co.ugotmai.app\" and certificate leaf[subject.OU] = \"Z69U4AQSH3\"";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version([u32; 3]);
impl Version {
    pub fn read(s: &str) -> Option<Self> {
        let s = s.trim(); let mut p = s.strip_prefix('v').unwrap_or(s).split('.').map(|n| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok()).flatten());
        let v = Self([p.next()??, p.next()??, p.next()??]);
        p.next().is_none().then_some(v)
    }
    pub fn own() -> Self {
        // So that a test can go from a pretended old version to one that is out.
        #[cfg(feature = "driver")]
        if let Some(v) = std::env::var("UGOT_TEST_OWN").ok().and_then(|v| Self::read(&v)) { return v }
        Self::read(env!("CARGO_PKG_VERSION")).unwrap_or(Self([0; 3]))
    }
}
impl std::fmt::Display for Version { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2]) } }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Update { Ready(Version), #[cfg_attr(not(target_os = "macos"), allow(dead_code))] Working(Version, Step) }
/// How far an update is. The size is 0 until the server has said it.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Step { Loading { done: u64, all: u64 }, Checking, Restarting }
impl Step {
    /// The part of the bar that is full, in percent. The download is nearly all of the time. `None` when nobody can tell.
    fn full(self) -> Option<f32> {
        match self {
            Step::Loading { all: 0, .. } => None,
            Step::Loading { done, all } => Some((done as f64 / all as f64).min(1.) as f32 * 90.),
            Step::Checking => Some(95.),
            Step::Restarting => Some(100.),
        }
    }
}

/// The build that runs, for people to tell apart. Only a Mac app says one.
pub fn build() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    { crate::placed::number() }
    #[cfg(not(target_os = "macos"))]
    { None }
}

#[cfg(target_os = "macos")]
pub(crate) fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let o = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{program}: {e}"))?;
    if o.status.success() { Ok(o.stdout) } else { log::warn!("{program}: {}", String::from_utf8_lossy(&o.stderr).trim()); Err(t!("{program} said no")) }
}
#[cfg(target_os = "macos")]
macro_rules! run { ($p:expr, $($a:expr),+) => { run($p, &[$(AsRef::<std::ffi::OsStr>::as_ref($a)),+]) } }

fn newest() -> Result<Version, String> {
    #[cfg(feature = "driver")]
    if let Ok(v) = std::env::var("UGOT_TEST_UPDATE") { return Version::read(&v).ok_or_else(|| t!("The newest version could not be read").into()) }
    #[cfg(not(target_os = "macos"))]
    let answer = ask().map_err(|e| { log::warn!("updates: {e}"); t!("Could not ask GitHub for the newest version. Are you online?") })?;
    #[cfg(target_os = "macos")]
    let answer = run!("/usr/bin/curl", "-sfL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "15", "--max-filesize", "2000000", "-A", "Ugot", "-H", "Accept: application/vnd.github+json", NEWEST)
        .map_err(|_| t!("Could not ask GitHub for the newest version. Are you online?"))?;
    let v: serde_json::Value = serde_json::from_slice(&answer).unwrap_or_default();
    #[cfg(target_os = "macos")]
    let found = v["tag_name"].as_str().and_then(Version::read);
    #[cfg(not(target_os = "macos"))]
    let found = newest_with(&v, FILE).map(|(n, tag)| { if let Ok(mut p) = PAGE.lock() { *p = Some(format!("{RELEASES}/tag/{tag}")) } n });
    found.ok_or_else(|| t!("The newest version could not be read").into())
}
/// The newest of all releases that has this file, and its tag, which goes into an address.
#[cfg(any(test, not(target_os = "macos")))]
fn newest_with(all: &serde_json::Value, (before, after): (&str, &str)) -> Option<(Version, String)> {
    all.as_array()?.iter().filter(|r| r["draft"] != true).filter_map(|r| {
        let tag = r["tag_name"].as_str().filter(|t| t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)))?;
        let v = r["assets"].as_array()?.iter().filter_map(|a| Version::read(a["name"].as_str()?.strip_prefix(before)?.strip_suffix(after)?)).max()?;
        Some((v, tag.to_string()))
    }).max_by_key(|r| r.0)
}

#[cfg(not(target_os = "macos"))]
fn ask() -> Result<Vec<u8>, String> {
    let work = async {
        let r = reqwest::Client::builder().https_only(true).timeout(Duration::from_secs(15)).user_agent("Ugot").build()?.get(NEWEST).header("Accept", "application/vnd.github+json").send().await?.error_for_status()?;
        r.bytes().await
    };
    let b = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?.block_on(work).map_err(|e| e.to_string())?;
    Ok(b.to_vec())
}
/// Built and started by hand, or not.
#[cfg(target_os = "macos")]
fn installed() -> bool { bundle().is_some() }
#[cfg(not(target_os = "macos"))]
fn installed() -> bool { std::env::current_exe().is_ok_and(|e| !e.components().any(|c| c.as_os_str() == "target")) }

#[cfg(target_os = "macos")]
/// The app this program runs in.
fn bundle() -> Option<PathBuf> { bundle_of(&std::env::current_exe().ok()?) }
#[cfg(target_os = "macos")]
pub(crate) fn bundle_of(exe: &Path) -> Option<PathBuf> { exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf) }

#[cfg(target_os = "macos")]
/// Where the new one goes, if it can go there.
fn place() -> Result<PathBuf, String> {
    let app = bundle().ok_or(t!("Only the installed app can update itself"))?;
    // Opened from the disk image, or moved out of sight by macOS because it came straight from the browser.
    if app.starts_with("/Volumes") || app.components().any(|c| c.as_os_str() == "AppTranslocation") { return Err(t!("Drag Ugot to your Applications folder first, then open it from there and update").into()) }
    Ok(app)
}

#[cfg(target_os = "macos")]
/// A disk image that is open. Closed again when it is not needed.
struct Fetched { dir: PathBuf }
#[cfg(target_os = "macos")]
impl Fetched {
    fn disk(&self) -> PathBuf { self.dir.join("disk") }
    fn app(&self) -> PathBuf { self.disk().join("Ugot.app") }
}
#[cfg(target_os = "macos")]
impl Drop for Fetched {
    fn drop(&mut self) {
        let _ = run!("/usr/bin/hdiutil", "detach", "-quiet", "-force", &self.disk());
        // Not everything below it: if the image is still open, its files are not ours to remove.
        let _ = std::fs::remove_file(self.dir.join("Ugot.dmg"));
        let _ = std::fs::remove_file(self.dir.join("head"));
        let _ = std::fs::remove_dir(self.disk());
        let _ = std::fs::remove_dir(&self.dir);
    }
}

#[cfg(target_os = "macos")]
/// The size of what is on its way. GitHub sends the reader on, so there are several answers, and the last one counts.
fn length(head: &str) -> u64 {
    let last = head.rfind("HTTP/").map_or(head, |at| &head[at..]);
    last.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, n)| n.trim().parse().ok()).unwrap_or(0)
}

#[cfg(target_os = "macos")]
/// Downloads into a file and says how far it is while it does. `head` is a file for the server's answers, gone afterwards.
fn load(url: &str, to: &Path, head: &Path, protocols: &str, tell: &dyn Fn(Step)) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut curl = Command::new("/usr/bin/curl").args(["-sfL", "--proto", protocols, "--proto-redir", protocols, "--connect-timeout", "20", "--speed-limit", "1000", "--speed-time", "30", "--max-filesize", "500000000", "-A", "Ugot", "-D"])
        .arg(head).arg("-o").arg(to).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(e)?;
    let mut all = 0;
    let ended = loop {
        let ended = curl.try_wait().map_err(e)?;
        let done = std::fs::metadata(to).map_or(0, |m| m.len());
        // Read once the file has begun: then the last answer is there.
        if all == 0 && done > 0 { all = std::fs::read_to_string(head).map_or(0, |h| length(&h)) }
        tell(Step::Loading { done, all });
        if let Some(s) = ended { break s }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = std::fs::remove_file(head);
    if ended.success() { Ok(()) } else { log::warn!("the update could not be downloaded: {ended}"); Err(t!("The update could not be downloaded. Try again later").into()) }
}

#[cfg(target_os = "macos")]
fn fetch(v: Version, tell: &dyn Fn(Step)) -> Result<Fetched, String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("ugot-update-{}-{}", std::process::id(), ugot_core::now_ms()));
    // Fails if it exists, and nobody else may look inside.
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| e.to_string())?;
    let f = Fetched { dir };
    let dmg = f.dir.join("Ugot.dmg");
    // A test gives it from this computer. What it gives is checked like any other.
    #[cfg(feature = "driver")]
    let (files, protocols) = std::env::var("UGOT_TEST_FILES").map_or((FILES.to_string(), "=https"), |f| (f, "=http"));
    #[cfg(not(feature = "driver"))]
    let (files, protocols) = (FILES, "=https");
    load(&format!("{files}/v{v}/Ugot.dmg"), &dmg, &f.dir.join("head"), protocols, tell)?;
    tell(Step::Checking);
    std::fs::create_dir(f.disk()).map_err(|e| e.to_string())?;
    run!("/usr/bin/hdiutil", "attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint", &f.disk(), &dmg).map_err(|_| t!("The update could not be opened"))?;
    genuine(&f.app(), v)?;
    Ok(f)
}

#[cfg(target_os = "macos")]
fn genuine(app: &Path, v: Version) -> Result<(), String> {
    run!("/usr/bin/codesign", "--verify", "--deep", "--strict", "-R", OURS, app).map_err(|_| t!("The update is not signed by us, so it was not installed"))?;
    run!("/usr/sbin/spctl", "-a", "-t", "exec", app).map_err(|_| t!("Apple has not checked this update, so it was not installed"))?;
    let says = run!("/usr/libexec/PlistBuddy", "-c", "Print :CFBundleShortVersionString", &app.join("Contents/Info.plist")).ok().and_then(|o| Version::read(&String::from_utf8_lossy(&o)));
    if says != Some(v) || v <= Version::own() { return Err(t!("The update is not the version it should be, so it was not installed").into()) }
    Ok(())
}

#[cfg(target_os = "macos")]
/// Waits until Ugot has quit, puts the new app in its place and opens it. The old one goes to the Trash: macOS takes
/// deleting an app for removing it, and then forgets what it was allowed to do. Whatever fails, one of the two stays.
/// $1 the installed app, $2 the new one, $3 folder of the download, $4 process to wait for, $5 Trash, $6 what opens an app, then arguments.
const SWAP: &str = r#"
APP=$1 NEW=$2 DIR=$3 PID=$4 TRASH=$5 OPEN=$6; shift 6
i=0; while kill -0 "$PID" 2>/dev/null && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done
if ! kill -0 "$PID" 2>/dev/null; then
  NEXT="${APP%.app}.new-$$.app" OLD="$TRASH/Ugot old $$.app"
  if /usr/bin/ditto "$NEW" "$NEXT"; then
    mv "$APP" "$OLD" 2>/dev/null || { OLD="${APP%.app}.old-$$.app"; mv "$APP" "$OLD"; }
    if [ ! -e "$APP" ]; then mv "$NEXT" "$APP" || mv "$OLD" "$APP"; fi
  fi
  [ ! -e "$NEXT" ] || rm -rf "$NEXT"
fi
/usr/bin/hdiutil detach -quiet -force "$DIR/disk"; rm -f "$DIR/Ugot.dmg"; rmdir "$DIR/disk" "$DIR"
if [ $# -gt 0 ]; then "$OPEN" "$APP" --args "$@"; else "$OPEN" "$APP"; fi
"#;

#[cfg(target_os = "macos")]
fn swap(app: &Path, new: &Path, dir: &Path, wait_for: u32, trash: &Path, open: &str, args: &[String]) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    // A group of its own, so that it lives on when Ugot quits.
    Command::new("/bin/bash").args(["-c", SWAP, "ugot-update"]).arg(app).arg(new).arg(dir).arg(wait_for.to_string()).arg(trash).arg(open).args(args)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()
}

#[cfg(target_os = "macos")]
/// Waits until Ugot has quit and opens what is in its place now. If it does not quit, nothing happens.
/// $1 the app, $2 process to wait for, $3 what opens an app, then arguments.
const REOPEN: &str = r#"
APP=$1 PID=$2 OPEN=$3; shift 3
i=0; while kill -0 "$PID" 2>/dev/null && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done
kill -0 "$PID" 2>/dev/null && exit 1
if [ $# -gt 0 ]; then "$OPEN" "$APP" --args "$@"; else "$OPEN" "$APP"; fi
"#;
#[cfg(target_os = "macos")]
pub(crate) fn reopen(app: &Path, wait_for: u32, open: &str, args: &[String]) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    Command::new("/bin/bash").args(["-c", REOPEN, "ugot-restart"]).arg(app).arg(wait_for.to_string()).arg(open).args(args)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()
}

impl Ugot {
    pub fn looks_for_updates(&self) -> bool { self.store.setting::<bool>(KEY).ok().flatten().unwrap_or(true) }

    /// At the start, and once a day while it runs. Not for a program that was built and started by hand.
    pub fn follow_updates(&self, cx: &mut Context<Self>) {
        #[cfg(feature = "driver")]
        let forced = std::env::var_os("UGOT_TEST_UPDATE").is_some();
        #[cfg(not(feature = "driver"))]
        let forced = false;
        if crate::ALONE || !forced && (self.services.demo || !installed()) { return }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(if forced { 1 } else { 15 })).await;
            loop {
                let Ok(on) = this.update(cx, |this, _| this.looks_for_updates() && this.update.is_none()) else { break };
                if on {
                    let r = cx.background_spawn(async { newest() }).await;
                    if r.is_ok() { let _ = this.update(cx, |this, _| this.looked()); }
                    match r {
                        Ok(v) if v > Version::own() => { let _ = this.update(cx, |this, cx| { if this.update.is_none() { this.update = Some(Update::Ready(v)) } cx.notify() }); }
                        Ok(_) => {}
                        Err(e) => log::info!("updates: {e}"),
                    }
                }
                cx.background_executor().timer(Duration::from_secs(24 * 3600)).await;
            }
        }).detach();
    }

    fn looked(&self) { let _ = self.store.set_setting(LOOKED, &ugot_core::now_ms()); }

    /// The user asked.
    pub fn ask_for_update(&mut self, cx: &mut Context<Self>) {
        if crate::ALONE || matches!(self.update, Some(Update::Working(..))) { return }
        #[cfg(target_os = "macos")]
        if self.placed.is_some() { return self.say(t!("A new version is ready. Restart Ugot at the bottom of the sidebar"), None, false, cx) }
        self.say(t!("Looking for a new version…"), None, false, cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async { newest() }).await;
            let _ = this.update(cx, |this, cx| { if r.is_ok() { this.looked(); if let Some(s) = &this.settings { s.update(cx, |_, cx| cx.notify()) } } match r {
                Ok(v) if v > Version::own() => { this.update = Some(Update::Ready(v)); this.say(t!("Ugot {v} is out. {}", if cfg!(target_os = "macos") { t!("Update at the bottom of the sidebar") } else { t!("Get it at the bottom of the sidebar") }), None, false, cx) }
                Ok(_) => { this.update = None; this.say(t!("You have the newest version, {}", Version::own()), None, false, cx) }
                Err(e) => this.say(e, None, true, cx),
            } });
        }).detach();
    }

    /// Nothing is installed by itself where nobody could tell whether it is really from us.
    #[cfg(not(target_os = "macos"))]
    pub fn install_update(&mut self, cx: &mut Context<Self>) { if !crate::ALONE { cx.open_url(PAGE.lock().ok().and_then(|p| p.clone()).as_deref().unwrap_or(RELEASES)) } }
    #[cfg(target_os = "macos")]
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        if crate::ALONE { return }
        let Some(Update::Ready(v)) = self.update else { return };
        let app = match place() { Ok(a) => a, Err(e) => return self.say(e, None, true, cx) };
        let step = Step::Loading { done: 0, all: 0 };
        self.update = Some(Update::Working(v, step));
        cx.notify();
        let now = std::sync::Arc::new(std::sync::Mutex::new(step));
        let tell = { let now = now.clone(); move |s| if let Ok(mut n) = now.lock() { *n = s } };
        // The window looks how far it is, and is drawn again only when that has changed.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let Some(s) = now.lock().ok().map(|n| *n) else { break };
            let on = this.update(cx, |this, cx| {
                let Some(Update::Working(_, shown)) = &mut this.update else { return false };
                if *shown != s && *shown != Step::Restarting { *shown = s; cx.notify() }
                true
            });
            if !on.unwrap_or(false) { break }
        }).detach();
        cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move { fetch(v, &tell) }).await;
            if r.is_ok() {
                let _ = this.update(cx, |this, cx| { this.update = Some(Update::Working(v, Step::Restarting)); cx.notify() });
                // Long enough to read why the window closes.
                cx.background_executor().timer(Duration::from_millis(900)).await;
            }
            let _ = this.update(cx, |this, cx| {
                let start = r.and_then(|f| {
                    // Keeps what is being written as a draft.
                    this.put_away_composer(cx);
                    let trash = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".Trash");
                    let args: Vec<String> = std::env::args().skip(1).collect();
                    swap(&app, &f.app(), &f.dir, std::process::id(), &trash, "/usr/bin/open", &args).map_err(|e| e.to_string())?;
                    // The script closes the image.
                    std::mem::forget(f);
                    Ok(())
                });
                match start { Ok(()) => crate::quit::quit(cx), Err(e) => { this.update = Some(Update::Ready(v)); this.say(e, None, true, cx) } }
            });
        }).detach();
    }

    /// A build that was put here goes first: it needs no download.
    #[cfg(target_os = "macos")]
    fn placed_line(&self, rail: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        use gpui_kit::component::{button::{Button, ButtonVariants}, v_flex};
        let (busy, c) = (self.placed?.busy, cx.theme().colors);
        let text = if busy { t!("Restarting once everything is saved and sent…") } else { t!("A new version is ready") };
        let go = Button::new("restart").primary().small().loading(busy).accessibility_label(t!("Restart Ugot")).on_click(cx.listener(|this, _, _, cx| this.restart(cx)));
        Some(if rail { h_flex().justify_center().pb_1().child(go.icon(IconName::RefreshCw).tooltip(t!("A new version is ready. Restart Ugot"))).into_any_element() }
        else { v_flex().id("placed").role(Role::Group).aria_label(text).test_support().flex_none().mb_2().p_2().gap_2().rounded_lg().bg(c.sidebar_accent).text_sm()
            .child(h_flex().items_start().gap_2().child(Icon::new(IconName::Sparkles).small().flex_none().mt(px(3.)).text_color(c.primary)).child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(text)))
            .child(go.w_full().label(t!("Restart"))).into_any_element() })
    }

    /// What the update is doing, with a bar.
    fn update_progress(&self, v: Version, step: Step, rail: bool, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::{progress::Progress, v_flex};
        let c = cx.theme().colors;
        let name = format!("Ugot {v}");
        let text: SharedString = match step { Step::Loading { .. } => t!("Downloading {name}").into(), Step::Checking => t!("Checking the update…").into(), Step::Restarting => t!("Installing. Ugot restarts in a moment").into() };
        let size = match step { Step::Loading { done, all } if all > 0 => Some(t!("{} of {}", crate::format::size(done.min(all)), crate::format::size(all))), _ => None };
        let bar = Progress::new("update-bar").xsmall().color(c.primary).accessibility_label(text.clone()).loading(step.full().is_none()).value(step.full().unwrap_or(0.));
        let d = v_flex().id("update").role(Role::Group).aria_label(text.clone()).test_support().flex_none().px_2().py_2().gap(px(6.)).text_sm();
        if rail { return d.px_1().child(h_flex().justify_center().child(Icon::new(IconName::Download).small().text_color(c.primary))).child(bar).tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)).into_any_element() }
        d.child(div().font_weight(FontWeight::MEDIUM).child(text)).child(bar)
            .children(size.map(|s| div().id("update-size").test_support().text_xs().text_color(c.muted_foreground).child(s)))
            .tooltip(|window, cx| Tooltip::new(t!("Ugot restarts by itself when it is ready")).build(window, cx)).into_any_element()
    }

    pub fn update_line(&self, rail: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(target_os = "macos")]
        if let Some(l) = self.placed_line(rail, cx) { return Some(l) }
        let text = match self.update? { Update::Ready(v) => if cfg!(target_os = "macos") { t!("Update to {v}") } else { t!("Get Ugot {v}") }, Update::Working(v, step) => return Some(self.update_progress(v, step, rail, cx)) };
        let c = cx.theme().colors;
        let icon = Icon::new(IconName::Download).small().text_color(c.primary);
        Some(h_flex().id("update").role(Role::Button).aria_label(text.clone()).min_h(px(32.)).flex_none().px_2().gap_2().rounded_md().text_sm().font_weight(FontWeight::MEDIUM)
            .cursor_pointer().hover(|s| s.bg(c.sidebar_accent))
            .map(|d| if rail { d.justify_center().px_0().child(icon) } else { d.child(icon.flex_none()).child(div().flex_1().min_w_0().child(text)) })
            .tooltip(move |window, cx| Tooltip::new(if cfg!(target_os = "macos") { t!("Downloads it, then restarts Ugot") } else { t!("Opens the page to download it from") }).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
            .test_support().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[cfg(target_os = "macos")]
    use std::fs;

    #[test]
    fn elsewhere_only_a_release_for_this_system_counts() {
        let r = |tag: &str, files: &[&str]| serde_json::json!({ "tag_name": tag, "draft": false, "assets": files.iter().map(|f| serde_json::json!({ "name": f })).collect::<Vec<_>>() });
        let (win, linux) = (("Ugot-", "-windows-x64-setup.exe"), ("ugot-", "-linux-x86_64.tar.gz"));
        let mut all = vec![r("v0.1.9", &["Ugot-0.1.9.dmg", "Ugot.dmg"]), r("desktop-0.1.3", &["PKGBUILD", "Ugot-0.1.3-windows-x64-setup.exe", "Ugot-0.1.3-windows-x64.zip", "ugot-0.1.3-linux-x86_64.tar.gz"]), r("v0.1.3", &["Ugot.dmg"])];
        let ask = |all: &[serde_json::Value], f| newest_with(&serde_json::json!(all), f).map(|(v, t)| (v.to_string(), t));
        assert_eq!(ask(&all, win), Some(("0.1.3".into(), "desktop-0.1.3".into())), "the Mac is ahead");
        // Of one version only what is there for this system.
        all.push(r("v0.1.10", &["Ugot-0.1.10.dmg", "Ugot-0.1.10-windows-x64-setup.exe"]));
        assert_eq!((ask(&all, win).unwrap(), ask(&all, linux).unwrap().0), (("0.1.10".into(), "v0.1.10".into()), "0.1.3".into()));
        all.push(r("v9.0.0/../x", &["Ugot-9.0.0-windows-x64-setup.exe"]));
        all.push(serde_json::json!({ "tag_name": "desktop-8.0.0", "draft": true, "assets": [{ "name": "Ugot-8.0.0-windows-x64-setup.exe" }] }));
        assert_eq!(ask(&all, win).unwrap().0, "0.1.10");
        assert!(ask(&[], win).is_none() && newest_with(&serde_json::json!({ "message": "rate limit" }), win).is_none());
    }
    #[test]
    fn versions_are_compared_as_numbers() {
        let v = |s| Version::read(s).unwrap();
        assert!(v("v0.10.0") > v("0.9.9") && v("1.0.0") > v("0.99.99") && v("v0.1.0") == v("0.1.0\n"));
        for bad in ["", "v1", "1.2", "1.2.3.4", "1.2.x", "1.2.-3", "1.2.+3", "../../x", "1.2.3-beta", "1..3", "99999999999.0.0"] { assert_eq!(Version::read(bad), None, "{bad}") }
        assert_eq!(v("0.1.12").to_string(), "0.1.12");
        #[cfg(target_os = "macos")]
        { assert_eq!(bundle_of(Path::new("/Applications/Ugot.app/Contents/MacOS/ugot")).unwrap(), Path::new("/Applications/Ugot.app"));
        assert_eq!(bundle_of(Path::new("/x/target/debug/ugot")), None); }
    }

    #[cfg(target_os = "macos")]
    /// Folders that stand for the apps, and a script that notes what it was asked to open.
    fn stage(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ugot swap {name} {}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for p in ["Apps/Ugot.app", "dl/disk/Ugot.app", "Trash"] { fs::create_dir_all(d.join(p)).unwrap() }
        fs::write(d.join("Apps/Ugot.app/v"), "old").unwrap();
        fs::write(d.join("dl/disk/Ugot.app/v"), "new").unwrap();
        fs::write(d.join("dl/Ugot.dmg"), "").unwrap();
        fs::write(d.join("open"), format!("#!/bin/sh\necho \"$@\" > '{}'\n", d.join("opened").display())).unwrap();
        fs::set_permissions(d.join("open"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        d
    }
    #[cfg(target_os = "macos")]
    fn go(d: &Path, new: &str, pid: u32, args: &[String]) {
        swap(&d.join("Apps/Ugot.app"), &d.join(new), &d.join("dl"), pid, &d.join("Trash"), d.join("open").to_str().unwrap(), args).unwrap().wait().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_new_app_takes_the_place_of_the_old_once_it_quit() {
        let d = stage("ok");
        let mut old = Command::new("/bin/sleep").arg("1").spawn().unwrap();
        let (pid, seen) = (old.id(), d.join("Apps/Ugot.app/v"));
        let waiting = std::thread::spawn({ let d = d.clone(); move || go(&d, "dl/disk/Ugot.app", pid, &["--demo".into()]) });
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(fs::read_to_string(&seen).unwrap(), "old", "not while it runs");
        old.wait().unwrap();
        waiting.join().unwrap();
        assert_eq!(fs::read_to_string(&seen).unwrap(), "new");
        let trash: Vec<_> = fs::read_dir(d.join("Trash")).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!((trash.len(), fs::read_to_string(trash[0].join("v")).unwrap().as_str()), (1, "old"));
        assert_eq!(fs::read_dir(d.join("Apps")).unwrap().count(), 1, "nothing left beside it");
        assert!(fs::read_to_string(d.join("opened")).unwrap().trim().ends_with("Ugot.app --args --demo"));
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_old_app_stays_when_the_new_one_cannot_be_copied() {
        let d = stage("bad");
        go(&d, "dl/disk/Missing.app", 999_999, &[]);
        assert_eq!(fs::read_to_string(d.join("Apps/Ugot.app/v")).unwrap(), "old");
        assert_eq!((fs::read_dir(d.join("Apps")).unwrap().count(), fs::read_dir(d.join("Trash")).unwrap().count()), (1, 0));
        assert!(fs::read_to_string(d.join("opened")).unwrap().trim().ends_with("Ugot.app"), "and opens again");
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_was_put_in_its_place_opens_once_the_old_one_quit() {
        let d = stage("again");
        let mut old = Command::new("/bin/sleep").arg("1").spawn().unwrap();
        let mut waits = reopen(&d.join("Apps/Ugot.app"), old.id(), d.join("open").to_str().unwrap(), &["--demo".into()]).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(!d.join("opened").exists(), "not while it runs");
        old.wait().unwrap();
        assert!(waits.wait().unwrap().success());
        assert!(fs::read_to_string(d.join("opened")).unwrap().trim().ends_with("Apps/Ugot.app --args --demo"));
        assert_eq!(fs::read_to_string(d.join("Apps/Ugot.app/v")).unwrap(), "old", "nothing is moved");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_bar_only_goes_forward() {
        let l = |done, all| Step::Loading { done, all }.full();
        assert_eq!((l(0, 0), l(5, 0), l(0, 100), l(50, 100), l(100, 100), l(200, 100)), (None, None, Some(0.), Some(45.), Some(90.), Some(90.)));
        assert!(l(100, 100) < Step::Checking.full() && Step::Checking.full() < Step::Restarting.full());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_download_says_how_far_it_is() {
        use std::io::{Read, Write};
        assert_eq!(length("HTTP/2 302\r\ncontent-length: 0\r\nlocation: x\r\n\r\nHTTP/2 200\r\nContent-Length: 50881668\r\n\r\n"), 50_881_668);
        assert_eq!((length(""), length("HTTP/1.1 200 OK\r\ncontent-length: many\r\n")), (0, 0));
        const PART: usize = 200_000;
        // Sends the reader on once, as GitHub does, then gives the file in four parts.
        let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", web.local_addr().unwrap());
        let serve = std::thread::spawn({ let at = at.clone(); move || for n in 0..3 {
            let (mut s, _) = web.accept().unwrap();
            let mut asked = [0; 4096]; let _ = s.read(&mut asked).unwrap();
            match n {
                0 => write!(s, "HTTP/1.1 302 Found\r\nLocation: {at}/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap(),
                1 => { write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PART * 4).unwrap(); for _ in 0..4 { s.write_all(&vec![7; PART]).unwrap(); s.flush().unwrap(); std::thread::sleep(Duration::from_millis(300)) } }
                _ => write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap(),
            }
        } });
        let d = stage("load");
        let (to, head, told) = (d.join("dl/Ugot.dmg"), d.join("dl/head"), std::cell::RefCell::new(vec![]));
        load(&at, &to, &head, "=http", &|s| told.borrow_mut().push(s)).unwrap();
        let full: Vec<f32> = told.borrow().iter().filter_map(|s| s.full()).collect();
        assert!(full.is_sorted() && full.iter().any(|f| *f > 0. && *f < 90.) && full.last() == Some(&90.), "{full:?}");
        assert_eq!((fs::metadata(&to).unwrap().len(), head.exists()), (PART as u64 * 4, false));
        assert!(load(&at, &to, &head, "=http", &|_| {}).is_err());
        assert!(load(&at, &to, &head, "=https", &|_| {}).is_err(), "nothing without a lock");
        serve.join().unwrap();
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_of_somebody_else_is_refused() {
        let apple = Path::new("/System/Applications/Calculator.app");
        assert!(genuine(apple, Version([9, 0, 0])).unwrap_err().contains("not signed by us"));
        let d = stage("unsigned");
        assert!(genuine(&d.join("Apps/Ugot.app"), Version([9, 0, 0])).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}
