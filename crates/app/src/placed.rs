//! Another build of Ugot was put where this one was started from, while it runs. Then a line in the sidebar offers to restart.
//! Only on the Mac: elsewhere a program that runs cannot be replaced, or nothing says which build a file is.

use crate::{app::Ugot, updates::{bundle_of, reopen, run, Version, OURS}};
use gpui_kit::*;
use std::{fs, os::unix::fs::MetadataExt, path::{Path, PathBuf}, sync::OnceLock, time::Duration};

fn every() -> Duration {
    #[cfg(feature = "driver")]
    if let Some(s) = std::env::var("UGOT_TEST_EVERY").ok().and_then(|s| s.parse().ok()) { return Duration::from_secs(s) }
    Duration::from_secs(60)
}
/// Copying an app takes a moment, and half of one is not offered.
const SETTLED: Duration = Duration::from_secs(3);
/// As long as a message may take to leave.
const PATIENCE: Duration = Duration::from_secs(120);

/// Which file it is. Another program at the same place differs in one of these.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp { device: u64, file: u64, size: u64, changed: (i64, i64) }
impl Stamp { fn of(exe: &Path) -> Option<Self> { let m = fs::metadata(exe).ok()?; Some(Self { device: m.dev(), file: m.ino(), size: m.len(), changed: (m.mtime(), m.mtime_nsec()) }) } }

/// Version, then the date and time of the build. Before there were builds, the second was the version again, which is less than any date.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Build { version: Version, number: Vec<u32>, text: String }
impl Build {
    fn of(app: &Path) -> Option<Self> { Self::read(&fs::read_to_string(app.join("Contents/Info.plist")).ok()?) }
    fn read(plist: &str) -> Option<Self> {
        let says = |key: &str| Some(plist.split_once(&format!("<key>{key}</key>"))?.1.trim_start().strip_prefix("<string>")?.split_once("</string>")?.0.trim().to_string());
        let text = says("CFBundleVersion")?;
        Some(Self { version: Version::read(&says("CFBundleShortVersionString")?)?, number: text.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?, text })
    }
}

/// What this program was when it started.
struct Own { exe: PathBuf, app: PathBuf, stamp: Stamp, build: Build }
static OWN: OnceLock<Option<Own>> = OnceLock::new();
impl Own { fn at(exe: PathBuf) -> Option<Self> { let app = bundle_of(&exe)?; Some(Self { stamp: Stamp::of(&exe)?, build: Build::of(&app)?, exe, app }) } }
/// Called first of all, before somebody can replace it.
pub fn remember() { OWN.get_or_init(|| Own::at(std::env::current_exe().ok()?)); }
fn own() -> Option<&'static Own> { OWN.get()?.as_ref() }
/// The build that runs, for people to tell apart.
pub fn number() -> Option<&'static str> { own().map(|o| o.build.text.as_str()) }

/// What stands there now, if that is not what runs.
fn other(own: &Own) -> Option<Stamp> { Stamp::of(&own.exe).filter(|s| *s != own.stamp) }
/// Whether that is a newer build. One that went back to an older one could not read the mail database any more.
fn newer(own: &Own) -> Option<Build> { Build::of(&own.app).filter(|b| *b > own.build) }

/// Signed by us, or whoever put it there could be anybody. A build from this Mac has not been to Apple, so nobody asks Apple.
fn ours(app: &Path) -> Result<(), String> {
    #[cfg(feature = "driver")]
    let test = std::env::var("UGOT_TEST_SIGNED").ok();
    #[cfg(not(feature = "driver"))]
    let test: Option<String> = None;
    signed(app, test.as_deref().unwrap_or(OURS))
}
fn signed(app: &Path, by: &str) -> Result<(), String> {
    run("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), "-R".as_ref(), by.as_ref(), app.as_os_str()]).map(drop)
        .map_err(|_| t!("The new version is not signed by us, so Ugot does not start it. This one goes on running.").into())
}

/// A newer build that is there, and whether the restart has begun.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placed { stamp: Stamp, pub busy: bool }

impl Ugot {
    /// Looks when the window comes to the front, and every minute. That is one question to the disk.
    pub fn follow_placed(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(own) = own().filter(|_| !crate::ALONE) else { return };
        let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
        cx.observe_window_activation(window, move |_, window, _| if window.is_window_active() { let _ = wake.unbounded_send(()); }).detach();
        cx.spawn(async move |this, cx| loop {
            use futures::{future::{select, Either}, StreamExt};
            // Without a window there is nobody to tell.
            if let Either::Left((None, _)) = select(woken.next(), cx.background_executor().timer(every())).await { break }
            while woken.try_recv().is_ok() {}
            let mut found = other(own);
            if let Some(s) = found {
                cx.background_executor().timer(SETTLED).await;
                found = other(own).filter(|now| *now == s && newer(own).is_some());
            }
            let ok = this.update(cx, |this, cx| {
                if this.placed.is_some_and(|p| p.busy) || this.placed.map(|p| p.stamp) == found { return }
                this.placed = found.map(|stamp| Placed { stamp, busy: false });
                cx.notify()
            });
            if ok.is_err() { break }
        }).detach();
    }

    /// Quits, and opens the build that is there now. What is being written is kept, and what is being sent leaves first.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let (Some(own), Some(p)) = (own(), self.placed) else { return };
        if p.busy { return }
        self.placed = Some(Placed { busy: true, ..p });
        cx.notify();
        let engine = self.services.engine.clone();
        cx.spawn(async move |this, cx| {
            let r = cx.background_spawn({ let engine = engine.clone(); async move {
                ours(&own.app)?;
                // Not another one that came while this was checked.
                if other(own) != Some(p.stamp) { return Err(t!("The new version is still being copied. Try again in a moment.").to_string()) }
                if engine.is_some_and(|e| !e.pause_sending(PATIENCE)) { return Err(t!("A message is still being sent. Try again once it has left.").into()) }
                Ok(())
            }}).await;
            let _ = this.update(cx, |this, cx| {
                let start = r.and_then(|()| {
                    this.put_away_composer(cx);
                    this.come_back_here();
                    let args: Vec<String> = std::env::args().skip(1).collect();
                    #[cfg(feature = "driver")]
                    let open = std::env::var("UGOT_TEST_OPEN").unwrap_or_else(|_| "/usr/bin/open".into());
                    #[cfg(not(feature = "driver"))]
                    let open = "/usr/bin/open".to_string();
                    reopen(&own.app, std::process::id(), &open, &args).map(drop).map_err(|e| { if let Some(e) = &engine { e.go_on_sending() } e.to_string() })
                });
                match start { Ok(()) => crate::quit::quit(cx), Err(e) => { this.placed = Some(Placed { busy: false, ..p }); this.say(e, None, true, cx) } }
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn app(at: &Path, version: &str, build: &str, program: &str) {
        fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        fs::write(at.join("Contents/Info.plist"), format!("<plist><dict>\n<key>CFBundleShortVersionString</key><string>{version}</string><key>CFBundleVersion</key>\n <string>{build}</string></dict></plist>")).unwrap();
        fs::write(at.join("Contents/MacOS/ugot"), program).unwrap();
    }

    #[test]
    fn builds_are_compared_by_version_then_by_time() {
        let b = |v: &str, n: &str| Build::read(&format!("<key>CFBundleShortVersionString</key><string>{v}</string><key>CFBundleVersion</key><string>{n}</string>")).unwrap();
        assert!(b("0.1.3", "20261225.1843") > b("0.1.3", "20261225.0901") && b("0.1.3", "20261225.0901") > b("0.1.3", "0.1.3") && b("0.1.4", "20261225.0901") > b("0.1.3", "20270101.0000"));
        for bad in ["", "<key>CFBundleVersion</key><string>1</string>", "<key>CFBundleShortVersionString</key><string>0.1.3</string><key>CFBundleVersion</key><string>x</string>"] { assert!(Build::read(bad).is_none(), "{bad}") }
        // What the script writes is what is read.
        let o = std::process::Command::new("sh").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/info.sh")).args(["0.1.3", "co.ugotmai.app", "20261225.0009"]).output().unwrap();
        assert_eq!(Build::read(&String::from_utf8(o.stdout).unwrap()), Some(b("0.1.3", "20261225.0009")));
    }

    #[test]
    fn a_replaced_app_is_noticed_and_an_older_one_not_offered() {
        let d = std::env::temp_dir().join(format!("ugot placed {}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let at = d.join("Apps/Ugot.app");
        app(&at, "0.1.3", "20261225.0900", "one");
        let own = Own::at(at.join("Contents/MacOS/ugot")).unwrap();
        assert!(other(&own).is_none());
        let put = |v: &str, n: &str| { let new = d.join("new.app"); app(&new, v, n, "two"); fs::rename(&at, d.join(format!("old {v} {n}"))).unwrap(); fs::rename(&new, &at).unwrap(); };
        // The same size, so only the file and its time tell.
        put("0.1.3", "20261225.0901");
        assert!(other(&own).is_some() && newer(&own).unwrap().text == "20261225.0901");
        put("0.1.3", "20261224.0901");
        assert!(other(&own).is_some() && newer(&own).is_none());
        // Written over, not moved.
        put("0.1.3", "20261225.0902");
        let before = other(&own).unwrap();
        fs::write(&own.exe, "three").unwrap();
        assert_ne!(other(&own).unwrap(), before);
        fs::remove_dir_all(&at).unwrap();
        assert!(other(&own).is_none() && newer(&own).is_none(), "gone is not replaced");
        assert!(signed(Path::new("/System/Applications/Calculator.app"), OURS).unwrap_err().contains("not signed by us"));
        fs::remove_dir_all(d).unwrap();
    }
}
