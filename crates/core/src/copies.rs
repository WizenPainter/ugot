//! Before a newer Ugot changes how mail is kept, the database as it was is copied next to it, under the same key.
//! SQLite does the copying, because the file itself is not whole while other connections write.

use crate::{Error, Result};
use rusqlite::{backup::{Backup, StepResult}, Connection};
use std::path::{Path, PathBuf};

/// So many are kept, and none for longer than six weeks.
const KEEP: usize = 2;
const FOR: i64 = 42 * 24 * 3_600_000;

/// A copy of the whole database, encrypted as it is itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept { pub path: PathBuf, /// The version of the database, not of Ugot.
    pub step: i64, /// When it was made.
    pub at: i64, pub bytes: u64 }

fn stem(db: &Path) -> String { db.file_stem().unwrap_or_default().to_string_lossy().into_owned() }
fn named(db: &Path, step: i64, at: i64) -> PathBuf { db.with_file_name(format!("{}-copy-v{step}-{at}.db", stem(db))) }

impl Kept { /// When it is removed.
    pub fn until(&self) -> i64 { self.at + FOR } }

/// Those there are, newest first.
pub fn kept(db: &Path) -> Vec<Kept> {
    let before = format!("{}-copy-v", stem(db));
    let mut all: Vec<Kept> = db.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let (step, at) = name.strip_prefix(&before)?.strip_suffix(".db")?.split_once('-')?;
        Some(Kept { path: e.path(), step: step.parse().ok()?, at: at.parse().ok()?, bytes: e.metadata().ok()?.len() })
    }).collect();
    all.sort_by_key(|k| -k.at);
    all
}

/// Removes what is too old or too many.
pub(crate) fn tidy(db: &Path, now: i64) {
    for k in kept(db).into_iter().enumerate().filter(|(i, k)| *i >= KEEP || now - k.at > FOR).map(|x| x.1) {
        if let Err(e) = std::fs::remove_file(&k.path) { eprintln!("{}: {e}", k.path.display()) }
    }
}

/// `from` is the open database at `db`, `open` opens another file with the same key.
pub(crate) fn make(from: &Connection, db: &Path, step: i64, now: i64, room: Option<u64>, open: impl Fn(&Path) -> Result<Connection>) -> Result<PathBuf> {
    // What is still in its log counts too.
    let size: u64 = ["", "-wal"].iter().filter_map(|end| std::fs::metadata(format!("{}{end}", db.display())).ok()).map(|m| m.len()).sum();
    // The change itself needs some room too.
    let need = size + size / 4 + (64 << 20);
    if let Some(room) = room.filter(|r| *r < need) {
        let mb = |b: u64| b.div_ceil(1 << 20);
        return Err(Error::NoCopy(t!("it needs {} MB and {} MB are free", mb(need), mb(room))));
    }
    let (to, part) = (named(db, step, now), db.with_file_name(format!("{}-copy.part{}", stem(db), std::process::id())));
    let done = write(from, &part, step, open).and_then(|()| std::fs::rename(&part, &to).map_err(|e| Error::NoCopy(e.to_string())));
    if let Err(e) = done {
        for end in ["", "-wal", "-shm", "-journal"] { let _ = std::fs::remove_file(format!("{}{end}", part.display())); }
        return Err(match e { Error::NoCopy(_) => e, e => Error::NoCopy(e.to_string()) });
    }
    Ok(to)
}

fn write(from: &Connection, part: &Path, step: i64, open: impl Fn(&Path) -> Result<Connection>) -> Result<()> {
    let io = |e: std::io::Error| Error::NoCopy(e.to_string());
    let _ = std::fs::remove_file(part);
    let mut new = std::fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; new.mode(0o600); }
    new.open(part).map_err(io)?;
    let mut to = open(part)?;
    {
        let work = Backup::new(from, &mut to)?;
        // All in one go: in pieces it would begin again whenever something is written.
        let mut tries = 0;
        loop {
            match work.step(-1)? {
                StepResult::Done => break,
                _ if tries < 100 => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(100)) }
                _ => return Err(Error::NoCopy(t!("the database is busy").into())),
            }
        }
    }
    // One file, not one and its log.
    to.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
    drop(to);
    // Read again from the disk, by somebody who knows only the key.
    let to = open(part)?;
    let (is, whole): (i64, String) = (to.query_row("PRAGMA user_version", [], |r| r.get(0))?, to.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?);
    if is != step || whole != "ok" { return Err(Error::NoCopy(t!("the copy could not be read back").into())) }
    drop(to);
    std::fs::File::options().write(true).open(part).and_then(|f| f.sync_all()).map_err(io)
}

/// What this user may still write there, as far as the system says.
#[cfg(unix)]
pub(crate) fn room(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a string that ends in zero, and a place for the answer that is read only when there is one.
    unsafe { (libc::statvfs(dir.as_ptr(), s.as_mut_ptr()) == 0).then(|| { let s = s.assume_init(); s.f_bavail as u64 * s.f_frsize as u64 }) }
}
#[cfg(windows)]
pub(crate) fn room(dir: &Path) -> Option<u64> {
    use windows::{core::HSTRING, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};
    let mut free = 0u64;
    // SAFETY: the string lives as long as the call, and the number is written before it is read.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free)
}
