//! Telling other AI apps about Ugot's MCP server, each in the way it wants.

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AiApp { ClaudeCode, Codex, ClaudeDesktop }

impl AiApp {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::ClaudeDesktop];
    pub fn name(self) -> &'static str { match self { Self::ClaudeCode => "Claude Code", Self::Codex => "Codex", Self::ClaudeDesktop => "Claude desktop app" } }
}

const PATIENCE: Duration = Duration::from_secs(45);
/// Separates what the user's shell prints while starting from what matters.
#[cfg(unix)]
const MARK: &str = "--ugot-starts-here--";
// The path is an argument, never part of the script. An older entry goes first, because Ugot may have moved.
const CLAUDE: &str = r#"exec 2>&1; echo "--ugot-starts-here--"; command -v claude >/dev/null || exit 127
claude mcp remove --scope user ugot >/dev/null; exec claude mcp add --scope user ugot -- "$1" mcp"#;
const CODEX: &str = r#"exec 2>&1; echo "--ugot-starts-here--"; command -v codex >/dev/null || exit 127
exec codex mcp add ugot -- "$1" mcp"#;

/// Blocks, for up to [`PATIENCE`]. Says what to tell the user.
pub fn connect(app: AiApp, exe: &Path, home: &Path) -> Result<String, String> {
    match app {
        AiApp::ClaudeCode => run(app, CLAUDE, exe, &[]).map(|()| "Claude Code can use Ugot now. Start a new session to see it.".into()),
        AiApp::Codex => run(app, CODEX, exe, &[]).map(|()| "Codex can use Ugot now. Start a new session to see it.".into()),
        AiApp::ClaudeDesktop => desktop(exe, &claude_folder(home)).map(|()| "Quit and reopen the Claude app to finish.".into()),
    }
}

#[cfg(target_os = "macos")]
fn claude_folder(home: &Path) -> PathBuf { home.join("Library/Application Support/Claude") }
#[cfg(not(target_os = "macos"))]
fn claude_folder(_: &Path) -> PathBuf {
    let usual = crate::system::config().join("Claude");
    // From the Microsoft Store it has a folder of its own.
    #[cfg(windows)]
    if !usual.is_dir() {
        let packages = std::fs::read_dir(crate::system::support().join("Packages")).into_iter().flatten().flatten();
        if let Some(p) = packages.filter(|e| e.file_name().to_string_lossy().starts_with("Claude_")).map(|e| e.path().join("LocalCache/Roaming/Claude")).find(|p| p.is_dir()) { return p }
    }
    usual
}

/// The user's own shell, if it understands the scripts above.
#[cfg(unix)]
fn shell() -> PathBuf {
    if cfg!(target_os = "macos") { return "/bin/zsh".into() }
    std::env::var_os("SHELL").map(PathBuf::from).filter(|s| s.is_file() && s.file_name().is_some_and(|n| n == "bash" || n == "zsh")).unwrap_or_else(|| "/bin/bash".into())
}

#[cfg(windows)]
fn run(app: AiApp, _: &str, exe: &Path, _: &[(&str, &Path)]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let name = if app == AiApp::Codex { "codex" } else { "claude" };
    let home = crate::system::home();
    let folders = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).chain([home.join(".local/bin"), crate::system::config().join("npm")]).collect::<Vec<_>>();
    let tool = folders.iter().flat_map(|f| ["exe", "cmd"].map(|e| f.join(name).with_extension(e))).find(|p| p.is_absolute() && p.is_file()).ok_or_else(|| format!("{} was not found on this computer. For another app, use “Copy setup”.", app.name()))?;
    let go = |args: &[&std::ffi::OsStr]| -> Result<(), String> {
        let mut child = Command::new(&tool).args(args).creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        let mut err = child.stderr.take().ok_or("Could not read its answer")?;
        let said = std::thread::spawn(move || { let mut b = vec![]; let _ = err.read_to_end(&mut b); String::from_utf8_lossy(&b).into_owned() });
        let began = std::time::Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? { break s }
            if began.elapsed() > PATIENCE { let _ = child.kill(); let _ = child.wait(); return Err(format!("{} did not answer in time.", app.name())) }
            std::thread::sleep(Duration::from_millis(50));
        };
        if status.success() { return Ok(()) }
        let said: String = said.join().unwrap_or_default().lines().take(3).collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(300).collect();
        Err(format!("{} refused: {}", app.name(), if said.is_empty() { "it gave no reason".into() } else { said }))
    };
    let (s, exe) = (|s: &'static str| std::ffi::OsStr::new(s), exe.as_os_str());
    if app == AiApp::Codex { return go(&[s("mcp"), s("add"), s("ugot"), s("--"), exe, s("mcp")]) }
    // An older entry goes first, because Ugot may have moved.
    let _ = go(&[s("mcp"), s("remove"), s("--scope"), s("user"), s("ugot")]);
    go(&[s("mcp"), s("add"), s("--scope"), s("user"), s("ugot"), s("--"), exe, s("mcp")])
}

#[cfg(unix)]
/// Through the user's own shell: an app started from the desktop does not know where their tools are.
fn run(app: AiApp, script: &str, exe: &Path, env: &[(&str, &Path)]) -> Result<(), String> {
    let mut child = Command::new(shell()).args(["-ilc", script, "ugot"]).arg(exe).envs(env.iter().copied())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Could not start a shell: {e}"))?;
    let (done, said) = std::sync::mpsc::channel();
    let mut out = child.stdout.take().ok_or("Could not read from the shell")?;
    std::thread::spawn(move || { let mut b = vec![]; let _ = out.read_to_end(&mut b); let _ = done.send(String::from_utf8_lossy(&b).into_owned()); });
    let Ok(said) = said.recv_timeout(PATIENCE) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{} did not answer in time.", app.name()));
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() { return Ok(()) }
    if status.code() == Some(127) { return Err(format!("{} was not found on {}. For another app, use “Copy setup”.", app.name(), crate::words::HERE)) }
    let said = said.rsplit_once(MARK).map_or(&*said, |p| p.1).trim();
    // The first lines name the problem; what follows is usually a stack trace.
    let said: String = said.lines().filter(|l| !l.trim_start().starts_with("at ")).take(3).collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(300).collect();
    Err(format!("{} refused: {}", app.name(), if said.is_empty() { "it gave no reason".into() } else { said }))
}

pub fn entry(exe: &Path) -> Value { json!({ "command": exe.to_string_lossy(), "args": ["mcp"] }) }

/// For any other app that takes the usual JSON.
pub fn setup(exe: &Path) -> String { serde_json::to_string_pretty(&json!({ "mcpServers": { "ugot": entry(exe) } })).unwrap_or_default() }

/// The file with Ugot in it, or `None` when it is there already. Everything else stays.
fn merged(old: &str, exe: &Path) -> Result<Option<String>, String> {
    let odd = "Claude’s settings file has an unexpected form, so it was left alone. Use “Copy setup” and add Ugot by hand.";
    let mut all: Value = if old.trim().is_empty() { json!({}) } else { serde_json::from_str(old).map_err(|_| odd)? };
    let servers = all.as_object_mut().ok_or(odd)?.entry("mcpServers").or_insert_with(|| Value::Object(Map::new())).as_object_mut().ok_or(odd)?;
    let new = entry(exe);
    if servers.get("ugot") == Some(&new) { return Ok(None) }
    servers.insert("ugot".into(), new);
    serde_json::to_string_pretty(&all).map(Some).map_err(|e| e.to_string())
}

fn desktop(exe: &Path, dir: &Path) -> Result<(), String> {
    if !dir.is_dir() { return Err(format!("The Claude app was not found on {}.", crate::words::HERE)) }
    let file = dir.join("claude_desktop_config.json");
    // Written where a link leads, not over the link.
    let file: PathBuf = file.canonicalize().unwrap_or(file);
    let failed = |e: std::io::Error| format!("Could not change Claude’s settings file: {e}");
    let old = match std::fs::read_to_string(&file) { Ok(s) => Some(s), Err(e) if e.kind() == std::io::ErrorKind::NotFound => None, Err(e) => return Err(failed(e)) };
    let Some(new) = merged(old.as_deref().unwrap_or_default(), exe)? else { return Ok(()) };
    let beside = |ending: &str| file.with_file_name(format!("claude_desktop_config.{ending}"));
    let draft = beside("ugot-new.json");
    if old.is_some() { std::fs::copy(&file, beside("before-ugot.json")).map_err(failed)?; std::fs::copy(&file, &draft).map_err(failed)?; } // keeps the permissions
    let written = std::fs::write(&draft, new).and_then(|()| std::fs::File::options().write(true).open(&draft)?.sync_all()).and_then(|()| std::fs::rename(&draft, &file));
    written.map_err(|e| { let _ = std::fs::remove_file(&draft); failed(e) })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ugot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn other_settings_survive() {
        let exe = Path::new("/Apps/It's \"mine\"/ugot");
        let old = r#"{ "preferences": { "a": [1, null] }, "mcpServers": { "other": { "command": "x" }, "ugot": { "command": "/old" } } }"#;
        let new: Value = serde_json::from_str(&merged(old, exe).unwrap().unwrap()).unwrap();
        assert_eq!(new, json!({ "preferences": { "a": [1, null] }, "mcpServers": { "other": { "command": "x" }, "ugot": entry(exe) } }));
        assert_eq!(merged(&new.to_string(), exe), Ok(None));
        assert!(merged("", exe).unwrap().is_some());
        for bad in ["{ broken", "[]", r#"{ "mcpServers": [] }"#, "// comment\n{}"] { assert!(merged(bad, exe).is_err(), "{bad}") }
    }
    #[test]
    fn the_file_is_backed_up_and_a_broken_one_left_alone() {
        let d = temp("desktop");
        let (file, exe) = (d.join("claude_desktop_config.json"), Path::new("/a/ugot"));
        desktop(exe, &d).unwrap();
        std::fs::write(&file, r#"{"preferences":1}"#).unwrap();
        desktop(exe, &d).unwrap();
        desktop(exe, &d).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("claude_desktop_config.before-ugot.json")).unwrap(), r#"{"preferences":1}"#);
        assert!(std::fs::read_to_string(&file).unwrap().contains("/a/ugot"));
        std::fs::write(&file, "{ broken").unwrap();
        assert!(desktop(exe, &d).is_err() && std::fs::read_to_string(&file).unwrap() == "{ broken");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        assert!(desktop(exe, &d.join("missing")).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
    #[cfg(unix)]
    /// With a home folder and tools of its own, so that no real app hears about it.
    #[test]
    fn tools_are_found_through_the_shell_and_the_path_stays_one_argument() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("shell");
        for rc in [".zshrc", ".bashrc", ".bash_profile"] { std::fs::write(d.join(rc), "echo noise; PATH=$HOME/bin:/usr/bin:/bin\n").unwrap() }
        let env: [(&str, &Path); 2] = [("HOME", &d), ("ZDOTDIR", &d)];
        let exe = Path::new("/Apps/$(touch hacked) 'x' \"y\"/ugot");
        assert!(run(AiApp::Codex, CODEX, exe, &env).unwrap_err().contains("not found"));
        std::fs::create_dir(d.join("bin")).unwrap();
        let tool = |name: &str, text: &str| { let p = d.join("bin").join(name); std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap(); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap() };
        tool("claude", "printf '%s\\n' \"$@\" > \"$HOME/args\"");
        tool("codex", "echo 'no such thing' >&2; exit 3");
        run(AiApp::ClaudeCode, CLAUDE, exe, &env).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("args")).unwrap(), format!("mcp\nadd\n--scope\nuser\nugot\n--\n{}\nmcp\n", exe.display()));
        let e = run(AiApp::Codex, CODEX, exe, &env).unwrap_err();
        assert!(e.ends_with("no such thing") && !e.contains("noise"), "{e}");
        std::fs::remove_dir_all(d).unwrap();
    }
}
