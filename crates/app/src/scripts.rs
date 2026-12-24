//! The user's own scripts, run on conversations from the right-click menu and
//! the command palette, as in Shuffle.
//!
//! What a script is given was written by strangers. It goes in as JSON on
//! standard input and never into a command line, a file name or a variable.

use ugot_core::{Account, Address, Store, Thread};
use gpui_kit::{App, Global};
use serde_json::{json, Value};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::{fs::PermissionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const ENABLED: &str = "scripts";
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Clone, PartialEq, Debug)]
pub struct Script { pub name: String, pub path: PathBuf }

struct Folder(PathBuf);
impl Global for Folder {}

/// `None` for the demo and tests: a folder of their own among the temporary files.
pub fn start(data: Option<PathBuf>, cx: &mut App) { cx.set_global(Folder(data.unwrap_or_else(temporary).join("actions"))) }
fn temporary() -> PathBuf { std::env::temp_dir().join(format!("ugot-demo-{}", std::process::id())) }
pub fn folder(cx: &App) -> PathBuf { cx.try_global::<Folder>().map_or_else(|| temporary().join("actions"), |f| f.0.clone()) }

pub fn enabled(store: &Store) -> bool { !crate::STORE && store.setting::<bool>(ENABLED).ok().flatten().unwrap_or(false) }

/// The scripts to offer: none while the switch in Settings is off.
pub fn offered(store: &Store, cx: &App) -> Vec<Script> { if enabled(store) { find(&folder(cx)) } else { vec![] } }

#[cfg(unix)]
fn runs(_: &str, m: &std::fs::Metadata) -> bool { m.permissions().mode() & 0o111 != 0 }
/// Windows goes by the name.
#[cfg(windows)]
fn runs(file: &str, _: &std::fs::Metadata) -> bool { ["exe", "bat", "cmd", "ps1"].contains(&crate::files::extension(file).as_str()) }

/// Executable files in the folder, by name. The folder is small, so this is read each time.
pub fn find(dir: &Path) -> Vec<Script> {
    let mut out: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let (path, file) = (e.path(), e.file_name().to_string_lossy().into_owned());
        let m = std::fs::metadata(&path).ok()?;
        if file.starts_with('.') || file.eq_ignore_ascii_case("readme.md") || !m.is_file() || !runs(&file, &m) { return None }
        Some(Script { name: name(&path).unwrap_or_else(|| file.rsplit_once('.').map_or(file.as_str(), |x| x.0).to_string()), path })
    }).collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

/// `# @ugot.name: Copy subject` near the top of the file.
fn name(path: &Path) -> Option<String> {
    let mut head = vec![];
    std::fs::File::open(path).ok()?.take(4096).read_to_end(&mut head).ok()?;
    String::from_utf8_lossy(&head).lines().take(40).find_map(|l| {
        let l = l.trim().trim_start_matches(['#', '/', '-', ' ']);
        let (key, value) = l.split_once(':')?;
        (key.eq_ignore_ascii_case("@ugot.name") && !value.trim().is_empty()).then(|| value.trim().chars().take(60).collect())
    })
}

#[cfg(target_os = "macos")]
const README: &str = include_str!("scripts/README.md");
#[cfg(target_os = "macos")]
const EXAMPLES: [(&str, &str); 2] = [("Copy as quote.sh", include_str!("scripts/copy-as-quote.sh")), ("Save text to Downloads.sh", include_str!("scripts/save-text.sh"))];
#[cfg(windows)]
const README: &str = include_str!("scripts/README.windows.md");
#[cfg(windows)]
const EXAMPLES: [(&str, &str); 2] = [("Copy as quote.ps1", include_str!("scripts/copy-as-quote.ps1")), ("Save text to Downloads.ps1", include_str!("scripts/save-text.ps1"))];
#[cfg(not(any(target_os = "macos", windows)))]
const README: &str = include_str!("scripts/README.linux.md");
#[cfg(not(any(target_os = "macos", windows)))]
const EXAMPLES: [(&str, &str); 2] = [("Copy as quote.py", include_str!("scripts/copy-as-quote.py")), ("Save text to Downloads.py", include_str!("scripts/save-text.py"))];

/// Makes the folder. A new one gets an explanation and two harmless examples.
pub fn ensure(dir: &Path) -> std::io::Result<()> {
    if dir.exists() { return Ok(()) }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("README.md"), README)?;
    for (file, body) in EXAMPLES {
        let p = dir.join(file);
        std::fs::write(&p, body)?;
        #[cfg(unix)]
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

// ----------------------------------------------------------------- running

/// Everything a script learns. No passwords, tokens or server settings: they are not in here to begin with.
pub fn input(threads: &[Thread], accounts: &[Account]) -> Value {
    let one = |a: &Address| json!({ "name": a.name, "email": a.email });
    let all = |v: &[Address]| v.iter().map(one).collect::<Vec<_>>();
    let date = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339()).unwrap_or_default();
    json!({ "conversations": threads.iter().map(|t| {
        let a = accounts.iter().find(|a| a.id == t.summary.account_id);
        json!({
            "id": t.summary.id, "subject": t.summary.subject, "date": date(t.summary.date), "unread": t.summary.unread, "starred": t.summary.starred,
            "account": { "name": a.map_or("", |a| a.title()), "email": a.map_or("", |a| &a.email) },
            "messages": t.messages.iter().map(|m| json!({
                "from": one(&m.from), "to": all(&m.to), "cc": all(&m.cc), "date": date(m.date), "subject": m.subject, "text": m.text,
                "attachments": m.attachments.iter().map(|a| &a.filename).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }).collect::<Vec<_>>() })
}

/// No black window for a moment.
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// Runs a script and returns the first line it printed. Blocks: call it in the background.
pub fn run(script: &Script, input: &Value) -> Result<String, String> { run_for(script, input, TIMEOUT) }

fn run_for(script: &Script, input: &Value, timeout: Duration) -> Result<String, String> {
    let count = input["conversations"].as_array().map_or(0, |c| c.len());
    let env = |k: &str| std::env::var_os(k).unwrap_or_default();
    let mut command = Command::new(&script.path);
    #[cfg(windows)]
    if crate::files::extension(&script.path.to_string_lossy()) == "ps1" {
        command = Command::new("powershell.exe");
        // Windows runs no scripts unless told to. This one was put in the folder by the user.
        command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script.path);
    }
    // Only what a script needs to find programs and the user's files.
    command.env_clear();
    #[cfg(target_os = "macos")]
    command.env("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin").env("HOME", env("HOME")).env("USER", env("USER")).env("TMPDIR", std::env::temp_dir()).env("LANG", "en_US.UTF-8");
    #[cfg(windows)]
    for k in ["PATH", "PATHEXT", "SystemRoot", "SystemDrive", "ComSpec", "USERPROFILE", "USERNAME", "APPDATA", "LOCALAPPDATA", "ProgramFiles", "ProgramData", "TEMP", "TMP"] { command.env(k, env(k)); }
    // Where PowerShell keeps its list of modules. Without it, one with many modules looks through them all, every time.
    #[cfg(windows)]
    if let Some(v) = std::env::var_os("PSModuleAnalysisCachePath") { command.env("PSModuleAnalysisCachePath", v); }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        command.env("PATH", format!("{}/.local/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", env("HOME").to_string_lossy())).env("TMPDIR", std::env::temp_dir());
        // The last ones are for the clipboard and for programs with a window.
        for k in ["HOME", "USER", "LANG", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"] { if let Some(v) = std::env::var_os(k) { command.env(k, v); } }
    }
    // Its own group, so that what it started is stopped with it.
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, NO_WINDOW);
    let mut child = command.current_dir(script.path.parent().unwrap_or(Path::new("/")))
        .env("UGOT_COUNT", count.to_string()).env("UGOT_VERSION", env!("CARGO_PKG_VERSION"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("{} could not start: {e}", script.name))?;
    let (mut stdin, body) = (child.stdin.take(), input.to_string());
    // A script may ignore its input; then this write fails, which is fine.
    std::thread::spawn(move || if let Some(s) = &mut stdin { let _ = s.write_all(body.as_bytes()); });
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            other => {
                // Its children too.
                #[cfg(windows)]
                { let _ = std::os::windows::process::CommandExt::creation_flags(Command::new("taskkill.exe").args(["/T", "/F", "/PID", &child.id().to_string()]), NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status(); let _ = child.kill(); }
                // SAFETY: a plain system call; the group is the one made above and its leader is not yet reaped.
                #[cfg(unix)]
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                let _ = child.wait();
                return Err(match other { Err(e) => format!("{}: {e}", script.name), _ => format!("{} was stopped after {} seconds", script.name, timeout.as_secs()) });
            }
        }
    };
    // Something it left running may keep the pipe open; that is no reason to wait for more.
    let first = |(kept, done): Output| { let _ = done.recv_timeout(Duration::from_millis(500)); let k = kept.lock().map(|k| k.clone()).unwrap_or_default(); first_line(&k) };
    if status.success() { return Ok(first(out).unwrap_or_else(|| format!("{} is done", script.name))) }
    Err(format!("{}: {}", script.name, first(err).or_else(|| first(out)).unwrap_or_else(|| status.to_string())))
}

type Output = (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>);

/// Keeps the start of the output and throws the rest away, so the script never blocks on a full pipe.
fn reader(from: Option<impl Read + Send + 'static>) -> Output {
    let ((tx, rx), kept) = (mpsc::channel(), Arc::<Mutex<Vec<u8>>>::default());
    let to = kept.clone();
    std::thread::spawn(move || {
        let Some(mut from) = from else { return };
        let mut buf = [0; 8192];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            if let Ok(mut k) = to.lock() { let n = n.min(MAX_OUTPUT - k.len()); k.extend_from_slice(&buf[..n]) }
        }
        let _ = tx.send(());
    });
    (kept, rx)
}

fn first_line(out: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(out);
    let l: String = s.lines().map(str::trim).find(|l| !l.is_empty())?.chars().filter(|c| !c.is_control()).collect();
    Some(if l.chars().count() > 200 { l.chars().take(200).chain(['…']).collect() } else { l })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    fn dir(name: &str) -> Dir { let d = std::env::temp_dir().join(format!("ugot-test-{}-{name}", std::process::id())); let _ = std::fs::remove_dir_all(&d); Dir(d) }
    fn script(d: &Dir, body: &str) -> Script {
        std::fs::create_dir_all(&d.0).unwrap();
        let path = d.0.join("test.sh");
        std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Script { name: "Test".into(), path }
    }
    fn mail(subject: &str) -> Value {
        let s = crate::demo::store().unwrap();
        let id = s.threads(&ugot_core::ThreadQuery::new(ugot_core::View::Inbox)).unwrap().threads[0].id;
        let mut t = s.thread(id).unwrap().unwrap();
        t.summary.subject = subject.into();
        input(&[t], &s.accounts().unwrap())
    }

    #[test]
    fn a_new_folder_has_working_examples() {
        let d = dir("new");
        ensure(&d.0).unwrap();
        let found = find(&d.0);
        assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Copy as quote", "Save text to Downloads"]);
        for s in &found { assert!(if cfg!(target_os = "macos") { Command::new("/bin/bash").arg("-n").arg(&s.path).status() } else { Command::new("python3").args(["-c", "import sys; compile(open(sys.argv[1]).read(), 'x', 'exec')"]).arg(&s.path).status() }.unwrap().success(), "{}", s.name) }
        // Deleted examples stay deleted.
        std::fs::remove_file(&found[0].path).unwrap();
        ensure(&d.0).unwrap();
        assert_eq!(find(&d.0).len(), 1);
    }
    #[test]
    fn only_programs_are_offered_and_only_when_switched_on() {
        let d = dir("find");
        let s = script(&d, "# @ugot.name:  Büro: file it ");
        std::fs::write(d.0.join("notes.txt"), "x").unwrap();
        assert_eq!(find(&d.0), [Script { name: "Büro: file it".into(), path: s.path }]);
        assert!(find(Path::new("/nowhere")).is_empty());
        assert!(!enabled(&Store::open_in_memory().unwrap()));
    }
    #[test]
    fn hostile_mail_stays_data() {
        let d = dir("hostile");
        let evil = "\"; touch pwned; $(touch pwned) `touch pwned` '\n\u{0}--rm -rf";
        // Written the way the README explains it.
        let s = script(&d, if cfg!(target_os = "linux") { "subject=$(python3 -c 'import json,sys; print(json.load(sys.stdin)[\"conversations\"][0][\"subject\"])')\nprintf 'got %s' \"$subject\"" } else { "mail=$(cat)\nget() { /usr/bin/plutil -extract \"$1\" raw -o - - <<<\"$mail\"; }\nsubject=$(get conversations.0.subject)\nprintf 'got %s' \"$subject\"" });
        let out = run(&s, &mail(&evil.replace('\u{0}', ""))).unwrap();
        assert_eq!(out, "got \"; touch pwned; $(touch pwned) `touch pwned` '");
        assert!(!d.0.join("pwned").exists());
        // Nothing from the mail, and nothing of ours, is in the environment or the command line.
        let s = script(&d, "env | cut -d= -f1 | sort | tr '\\n' ' '; echo \"args $#\"");
        let names = run(&s, &mail(evil)).unwrap();
        for w in names.split(' ').filter(|w| !w.is_empty()) { assert!(["PATH", "HOME", "USER", "TMPDIR", "LANG", "PWD", "OLDPWD", "SHLVL", "_", "UGOT_COUNT", "UGOT_VERSION", "args", "0", "__CF_USER_TEXT_ENCODING", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"].contains(&w), "{w}") }
        assert!(names.ends_with("args 0"));
    }
    #[test]
    fn input_has_the_conversation_and_no_secrets() {
        let v = mail("Hello");
        let c = &v["conversations"][0];
        assert_eq!(c["account"]["name"], "Studio");
        assert_eq!(c["messages"].as_array().unwrap().len(), 3);
        assert!(c["messages"][0]["text"].as_str().unwrap().contains("floor plan"));
        let all = v.to_string().to_lowercase();
        for w in ["password", "token", "secret", "imap.example.com", "settings"] { assert!(!all.contains(w), "{w}") }
    }
    #[test]
    fn slow_loud_and_failing_scripts() {
        let (d, v) = (dir("slow"), json!({ "conversations": [] }));
        let t = Instant::now();
        let e = run_for(&script(&d, "sleep 30 & sleep 30"), &v, Duration::from_secs(1)).unwrap_err();
        assert_eq!(e, "Test was stopped after 1 seconds");
        // A child left behind must not hold up the answer.
        assert_eq!(run(&script(&d, "sleep 20 & echo started"), &v).unwrap(), "started");
        assert!(t.elapsed() < Duration::from_secs(8));
        let long = run(&script(&d, "head -c 3000000 /dev/zero | tr '\\0' a"), &v).unwrap();
        assert_eq!(long.chars().count(), 201);
        assert_eq!(run(&script(&d, "echo; echo 'no such note' >&2; exit 3"), &v).unwrap_err(), "Test: no such note");
        assert_eq!(run(&script(&d, "printf '\\033[31mred'"), &v).unwrap(), "[31mred");
        assert!(run(&Script { name: "Gone".into(), path: d.0.join("gone") }, &v).unwrap_err().starts_with("Gone could not start"));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn a_new_folder_has_working_examples() {
        let d = std::env::temp_dir().join(format!("ugot-test-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        ensure(&d).unwrap();
        assert_eq!(find(&d).iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Copy as quote", "Save text to Downloads"]);
        let script = |name: &str, body: &str| { let path = d.join(name); std::fs::write(&path, body).unwrap(); Script { name: "Test".into(), path } };
        let evil = "\"; New-Item pwned; $(New-Item pwned) é";
        let v = json!({ "conversations": [{ "subject": evil }] });
        let s = script("a.ps1", "[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\r\n$mail = [Console]::In.ReadToEnd() | ConvertFrom-Json\r\nWrite-Output \"got $($mail.conversations[0].subject)\"");
        assert_eq!(run(&s, &v).unwrap(), format!("got {evil}"));
        assert!(!d.join("pwned").exists());
        assert_eq!(run(&script("b.cmd", "@echo no such note 1>&2\r\n@exit /b 3"), &v).unwrap_err(), "Test: no such note");
        let t = Instant::now();
        assert_eq!(run_for(&script("c.cmd", "@ping -n 30 127.0.0.1 >nul"), &v, Duration::from_secs(1)).unwrap_err(), "Test was stopped after 1 seconds");
        assert!(t.elapsed() < Duration::from_secs(10));
        std::fs::remove_dir_all(d).unwrap();
    }
}
