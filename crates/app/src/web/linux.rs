//! Starts `ugot-page`, which draws the mail with WebKitGTK, and talks to it. The pictures come through a piece of shared
//! memory that has no name, so no other program can find it.

use super::From;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use std::{fs::File, io::{BufRead, BufReader, Read, Write}, os::{fd::{AsRawFd, FromRawFd}, unix::fs::FileExt}, path::PathBuf, process::{Command, Stdio}, sync::mpsc};
use ugot_page::{line, Ask, Told};

/// WebKitGTK does not tell, so our script is asked.
pub const ASK_POINTER: bool = true;
const MISSING: &str = ugot_core::lang::mark("WebKitGTK is not installed");
const PLAIN: &str = ugot_core::lang::mark("Mail is shown as plain text, because WebKitGTK is missing. Install webkit2gtk-4.1 (on Debian and Ubuntu libwebkit2gtk-4.1-0) and open Ugot again");

pub struct Engine(mpsc::Sender<Ask>);

/// Trying again does not help.
pub fn hopeless(why: &str) -> bool { why == PLAIN }

fn program() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    // Beside it after a build, else as it is packed.
    [own.with_file_name("ugot-page"), own.parent()?.with_file_name("lib").join("ugot/ugot-page"), "/usr/lib/ugot/ugot-page".into()].into_iter().find(|p| p.is_file())
}

fn memory() -> std::io::Result<File> {
    // SAFETY: a plain system call; the number it gives is a new file that is ours. It stays open in the program started with it.
    let fd = unsafe { libc::memfd_create(c"ugot-page".as_ptr(), 0) };
    if fd < 0 { Err(std::io::Error::last_os_error()) } else { Ok(unsafe { File::from_raw_fd(fd) }) }
}

impl Engine {
    pub fn start() -> Result<(Self, UnboundedReceiver<From>), String> {
        let program = program().ok_or(t!("Mail is shown as plain text, because the program ugot-page is missing beside Ugot"))?;
        let memory = memory().map_err(|e| t!("Mail is shown as plain text: {e}"))?;
        let mut child = Command::new(program).arg(memory.as_raw_fd().to_string())
            // Sizes are ours to decide, and the page has nothing to tell a screen reader that the window does not.
            .env("GDK_SCALE", "1").env("GDK_DPI_SCALE", "1").env("NO_AT_BRIDGE", "1").env_remove("GTK_MODULES")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| t!("Mail is shown as plain text: {e}"))?;
        let (Some(mut to), Some(out), Some(mut err)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else { return Err(t!("Mail is shown as plain text").into()) };
        let (ask, asks) = mpsc::channel::<Ask>();
        let (tell, from) = unbounded();
        std::thread::spawn(move || for a in asks { if to.write_all(line(&a).as_bytes()).and_then(|()| to.flush()).is_err() { break } });
        // What GTK has to say goes to the log; the last of it explains an end.
        let said = std::thread::spawn(move || { let mut last = String::new(); for l in BufReader::new(&mut err).lines().map_while(Result::ok) { log::info!("ugot-page: {l}"); if !l.trim().is_empty() { last = l } } last });
        std::thread::spawn(move || {
            hear(out, &memory, &tell);
            let _ = child.wait();
            let last = said.join().unwrap_or_default();
            let _ = tell.unbounded_send(From::Told(Told::Gone(if last.contains("shared libraries") { log::warn!("{MISSING}: {last}"); ugot_core::lang::tr(PLAIN).into() } else { t!("Mail is shown as plain text, because the page could not be drawn. {last}") })));
        });
        Ok((Self(ask), from))
    }
    pub fn ask(&self, a: Ask) { let _ = self.0.send(a); }
}

fn hear(out: impl Read, memory: &File, tell: &UnboundedSender<From>) {
    for l in BufReader::new(out).lines().map_while(Result::ok) {
        let f = match serde_json::from_str(&l) {
            Ok(Told::Picture { w, h }) if w <= 16_000 && h <= 16_000 => {
                let mut data = vec![0; w as usize * h as usize * 4];
                if memory.read_exact_at(&mut data, 0).is_err() { continue }
                From::Picture(w, h, data)
            }
            // Its end is told once, by the thread that waits for it.
            Ok(Told::Gone(why)) => { log::warn!("ugot-page: {why}"); continue }
            Ok(t) => From::Told(t),
            Err(_) => { log::info!("ugot-page: {l}"); continue }
        };
        if tell.unbounded_send(f).is_err() { break }
    }
}
