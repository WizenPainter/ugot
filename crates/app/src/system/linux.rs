//! What Ugot asks of a Linux desktop: the default mail app, files on the clipboard, and being there only once.

use std::{io::{BufRead, BufReader, Write}, os::unix::{fs::{DirBuilderExt, PermissionsExt}, net::{UnixListener, UnixStream}}, path::{Path, PathBuf}, process::{Command, Stdio}, time::Duration};

/// The name of our .desktop file, and of the window for the compositor.
pub const APP: &str = "ugot";
const MAILTO: &str = "x-scheme-handler/mailto";

/// A folder from a variable that must be a full path, or its usual place under home.
fn base(var: &str, usual: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(usual))
}
pub fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
pub fn support() -> PathBuf { base("XDG_DATA_HOME", ".local/share") }
pub fn config() -> PathBuf { base("XDG_CONFIG_HOME", ".config") }
/// As it was given when the account on this computer was made.
/// Asks before the app is there, in a window of its own. The toolkit starts only once in a process, so the answer starts Ugot again.
pub fn sure(title: &str, text: &str, yes: &str, _no: &str) -> bool {
    const ANSWERED: &str = "UGOT_WITHOUT_A_COPY";
    if std::env::var_os(ANSWERED).is_some() { return true }
    crate::background::ask(title.into(), text.into(), Some((yes.into(), || {
        use std::os::unix::process::CommandExt;
        let Ok(me) = std::env::current_exe() else { return };
        let e = std::process::Command::new(me).args(std::env::args_os().skip(1)).env(ANSWERED, "1").exec();
        eprintln!("{e}");
    })))
}

pub fn full_name() -> String {
    let me = std::env::var("USER").unwrap_or_default();
    let all = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    all.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|l| l.len() > 5 && l[0] == me).and_then(|l| l[4].split(',').next().map(|n| n.trim().to_string())).unwrap_or_default()
}
/// The user may have named it in their own language.
pub fn downloads() -> PathBuf {
    let said = std::fs::read_to_string(config().join("user-dirs.dirs")).unwrap_or_default();
    let named = said.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|v| v.trim_matches('"')).map(|v| v.strip_prefix("$HOME/").map_or_else(|| PathBuf::from(v), |r| home().join(r)));
    named.filter(|p| p.is_absolute() && p.is_dir()).unwrap_or_else(|| home().join("Downloads"))
}

/// Wayland and X11 do not tell.
/// Desktops say it in different ways, or not at all.
pub fn less_motion() -> bool { false }
pub fn key_waited() -> Duration { Duration::ZERO }
pub fn movable(_: bool) {}

/// Files open in the app the user has for them, so there is nothing to close here.
#[derive(Default)]
pub struct Look;
impl Look { pub fn close(&mut self) {} }

pub fn copy_file(p: &Path) -> Result<(), String> {
    let path: String = p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let mut c = if wayland { let mut c = Command::new("wl-copy"); c.args(["--type", "text/uri-list"]); c } else { let mut c = Command::new("xclip"); c.args(["-selection", "clipboard", "-t", "text/uri-list"]); c };
    let missing = t!("To copy files, install {}", if wayland { "wl-clipboard" } else { "xclip" });
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| missing)?;
    if let Some(mut i) = child.stdin.take() { i.write_all(format!("file://{path}\r\n").as_bytes()).map_err(|e| e.to_string())? }
    std::thread::spawn(move || child.wait());
    Ok(())
}

// ------------------------------------------------------ the default mail app

fn data_dirs() -> Vec<PathBuf> {
    let more = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(support()).chain(more.split(':').map(PathBuf::from)).collect()
}
fn entry(id: &str) -> Option<PathBuf> { if id.contains('/') { return None } data_dirs().into_iter().map(|d| d.join("applications").join(id)).find(|p| p.is_file()) }
fn value(text: &str, part: &str, key: &str) -> Option<String> {
    let mut here = false;
    text.lines().map(str::trim).find_map(|l| { if l.starts_with('[') { here = l == part; } if !here { return None } let (k, v) = l.split_once('=')?; (k.trim() == key).then(|| v.trim().to_string()) })
}
/// Where the desktop keeps who opens what, the user's own first.
fn chosen() -> Option<String> {
    let mut dirs = vec![config()];
    dirs.extend(std::env::var("XDG_CONFIG_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/etc/xdg".into()).split(':').map(PathBuf::from));
    dirs.extend(data_dirs().into_iter().map(|d| d.join("applications")));
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').filter(|d| !d.is_empty()).map(|d| format!("{}-mimeapps.list", d.to_lowercase())).chain(["mimeapps.list".into()]).collect();
    dirs.iter().flat_map(|d| desktops.iter().map(move |n| d.join(n))).filter_map(|f| std::fs::read_to_string(f).ok()).filter_map(|t| value(&t, "[Default Applications]", MAILTO))
        .flat_map(|v| v.split(';').map(str::to_string).collect::<Vec<_>>()).find(|id| entry(id).is_some())
}
/// Where other programs start Ugot.
pub fn program() -> std::io::Result<std::path::PathBuf> { std::env::current_exe() }
/// The app that opens mail addresses now, and whether that is this one. None unless Ugot is installed.
pub fn default_mail_app() -> Option<(String, bool)> {
    let own = format!("{APP}.desktop");
    entry(&own)?;
    let Some(now) = chosen() else { return Some((t!("no app").into(), false)) };
    let name = entry(&now).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| value(&t, "[Desktop Entry]", "Name")).unwrap_or_else(|| now.trim_end_matches(".desktop").into());
    Some((name, now == own))
}
/// `done` gets what went wrong.
pub fn become_default(done: impl Fn(Option<String>) + 'static) {
    let r = Command::new("xdg-mime").args(["default", &format!("{APP}.desktop"), MAILTO]).stdin(Stdio::null()).output();
    done(match r {
        Err(_) => Some(t!("To change this, install xdg-utils").into()),
        Ok(o) if !o.status.success() => Some(t!("The system refused: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or(t!("it gave no reason")))),
        Ok(_) => None,
    })
}

// ----------------------------------------------------------------- only once

/// Only this user can reach it.
fn meeting() -> std::io::Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| support().join("Ugot"));
    if !dir.exists() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)? }
    Ok(dir.join("ugot.sock"))
}
/// Hands `word` to the Ugot that is open, if there is one. Otherwise this is the one, and `heard` gets what later ones say.
pub fn only_one(word: &str, heard: impl Fn(String) + Send + 'static) -> bool {
    let Ok(at) = meeting() else { return true };
    if let Ok(mut s) = UnixStream::connect(&at) {
        let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
        if s.write_all(format!("{}\n", word.replace('\n', " ")).as_bytes()).is_ok() { return false }
    }
    // Left behind by one that was killed.
    let _ = std::fs::remove_file(&at);
    let Ok(l) = UnixListener::bind(&at) else { return true };
    let _ = std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600));
    std::thread::spawn(move || for s in l.incoming().flatten() {
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        let mut w = String::new();
        if BufReader::new(std::io::Read::take(s, 100_000)).read_line(&mut w).is_ok() { heard(w.trim_end().to_string()) }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_right_part_of_a_file_is_read() {
        let t = "[Added Associations]\nx-scheme-handler/mailto=a.desktop;\n[Default Applications]\nx-scheme-handler/mailto=b.desktop;c.desktop\n";
        assert_eq!(value(t, "[Default Applications]", MAILTO).as_deref(), Some("b.desktop;c.desktop"));
        assert_eq!(value(t, "[Other]", MAILTO), None);
        assert_eq!(entry("../../etc/passwd"), None);
    }
}
