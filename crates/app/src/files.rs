//! Attached files on this computer. Their names and contents come from strangers.

use std::{io::Write, path::{Path, PathBuf}};

/// What a file is, by its last extension: that is what the system goes by, whatever the mail claims.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Image, Pdf, Text, Sheet, Archive, Sound, Film, Mail, Other }

pub fn extension(name: &str) -> String { name.trim_end_matches(['.', ' ']).rsplit_once('.').map(|(_, e)| e.trim().to_lowercase()).unwrap_or_default() }

pub fn kind(name: &str) -> Kind {
    match extension(name).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "heic" | "webp" | "tiff" | "tif" | "bmp" | "svg" | "avif" => Kind::Image,
        "pdf" => Kind::Pdf,
        "txt" | "md" | "rtf" | "doc" | "docx" | "pages" | "odt" => Kind::Text,
        "csv" | "xls" | "xlsx" | "numbers" | "ods" => Kind::Sheet,
        "zip" | "gz" | "tgz" | "tar" | "7z" | "rar" | "bz2" | "xz" => Kind::Archive,
        "mp3" | "m4a" | "wav" | "aac" | "flac" | "ogg" => Kind::Sound,
        "mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm" => Kind::Film,
        "eml" => Kind::Mail,
        _ => Kind::Other,
    }
}

/// Why opening this deserves a second thought. Names without an extension count too: they can be programs.
pub fn risk(name: &str) -> Option<&'static str> {
    match extension(name).as_str() {
        "app" | "pkg" | "mpkg" | "dmg" | "iso" | "command" | "tool" | "sh" | "bash" | "zsh" | "csh" | "fish" | "terminal" | "scpt" | "scptd" | "applescript" | "osax" | "workflow" | "action" | "shortcut" | "jar" | "jnlp" | "py" | "pyc" | "pyw" | "rb"
            | "pl" | "php" | "js" | "jse" | "mjs" | "vbs" | "vbe" | "wsf" | "wsh" | "ps1" | "exe" | "msi" | "com" | "bat" | "cmd" | "scr" | "pif" | "lnk" | "hta" | "cpl" | "reg" | "dylib" | "so" | "kext" | "bundle" | "prefpane" | "saver" | "qlgenerator" | "xpc" | "plugin" | "xip"
            | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" | "msp" | "mst" | "vb" | "ws" | "wsc" | "sct" | "psm1" | "psd1" | "application" | "gadget" | "msc" | "chm" | "scf" | "library-ms" | "search-ms" | "img" | "vhd" | "vhdx" | "ade" | "adp" | "mdb"
            | "appimage" | "run" | "desktop" | "deb" | "rpm" | "flatpak" | "flatpakref" | "snap" | "bin" | "elf" => Some(&*Box::leak(t!("It can run a program on {here}.", here = crate::words::here()).into_boxed_str())),
        "mobileconfig" | "configprofile" | "provisionprofile" => Some(&*Box::leak(t!("It can change the settings of {here}.", here = crate::words::here()).into_boxed_str())),
        "docm" | "dotm" | "xlsm" | "xltm" | "xlam" | "pptm" | "potm" | "ppam" | "xll" | "slk" | "iqy" => Some(t!("It can contain macros, which are programs.")),
        "html" | "htm" | "xhtml" | "shtml" | "svg" | "webarchive" | "webloc" | "inetloc" | "fileloc" | "url" | "ics" | "vcf" => Some(t!("It can lead to a web page or change something in another app.")),
        "" => Some(t!("Its name does not tell what it is.")),
        _ => None,
    }
}

/// `invoice.pdf.app` and the like: made to look like something else.
pub fn disguised(name: &str) -> bool {
    let inner = name.trim_end_matches(['.', ' ']).rsplit_once('.').map_or("", |x| x.0);
    risk(name).is_some() && !extension(name).is_empty() && kind(inner) != Kind::Other
}

/// A name nobody has in this folder yet: "plan (2).pdf".
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') { Some((s, e)) if !s.is_empty() => (s, format!(".{e}")), _ => (name, String::new()) };
    (1..).map(|n| folder.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") })).find(|p| p.symlink_metadata().is_err()).unwrap_or_else(|| folder.join(name))
}

/// Into this folder, never over what is there. Two of the same name may come at once.
pub fn save_in(folder: &Path, name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let _ = std::fs::create_dir_all(folder);
    for _ in 0..100 {
        let p = free_name(folder, name);
        match put(&p, data, false) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(t!("Ugot may not write to {}. Allow it in the system settings, or choose “Save as…”.", folder.display())),
            Err(e) => return Err(format!("{}: {e}", folder.display())),
        }
    }
    Err(folder.join(name).display().to_string())
}

/// Writes it marked as downloaded, so that the system checks it before it runs. `replace` only where the user
/// chose the name in a save dialog, which has asked them.
pub fn write(path: &Path, data: &[u8], replace: bool) -> Result<(), String> { put(path, data, replace).map_err(|e| format!("{}: {e}", path.display())) }
fn put(path: &Path, data: &[u8], replace: bool) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    // A link left there must not lead the file somewhere else.
    if replace { if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) { std::fs::remove_file(path)? } o.create(true).truncate(true); } else { o.create_new(true); }
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; o.mode(0o644); }
    let mut f = o.open(path)?;
    quarantine(path);
    // Half a file would look like the whole one.
    f.write_all(data).inspect_err(|_| if !replace { let _ = std::fs::remove_file(path); })
}

/// Nothing on Linux asks for it.
#[cfg(not(any(target_os = "macos", windows)))]
fn quarantine(_: &Path) {}
/// "From the internet": Windows asks before it runs, and Office opens it in a safe view.
#[cfg(windows)]
fn quarantine(path: &Path) { let mut p = path.as_os_str().to_owned(); p.push(":Zone.Identifier"); let _ = std::fs::write(p, "[ZoneTransfer]\r\nZoneId=3\r\n"); }
#[cfg(target_os = "macos")]
fn quarantine(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(p) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    let value = format!("0083;{:x};Ugot;", ugot_core::now_ms() / 1000);
    // SAFETY: both strings end in a zero byte and outlive the call; the value's length is given.
    unsafe { libc::setxattr(p.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0); }
}

/// Where files are kept to be looked at, for as long as the app runs.
pub struct Shelf(PathBuf);
const SHELF: &str = "ugot-files-";
#[cfg(unix)]
fn gone(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
}
/// Files that a running Ugot shows are in use, and only one runs at a time.
#[cfg(windows)]
fn gone(pid: i32) -> bool {
    use windows::Win32::{Foundation::{CloseHandle, ERROR_INVALID_PARAMETER}, System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
    // SAFETY: the handle is closed at once.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid as u32) } { Ok(h) => { let _ = unsafe { CloseHandle(h) }; false } Err(e) => e.code() == ERROR_INVALID_PARAMETER.to_hresult() }
}
impl Shelf {
    pub fn new() -> Self {
        let temp = std::env::temp_dir();
        // Left behind by one that was killed.
        for e in std::fs::read_dir(&temp).into_iter().flatten().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.strip_prefix(SHELF)?.parse::<i32>().ok()) else { continue };
            if gone(pid) { let _ = std::fs::remove_dir_all(e.path()); }
        }
        Self(temp.join(format!("{SHELF}{}", std::process::id())))
    }
    /// `place` is a name of its own for each file.
    pub fn keep(&self, place: &str, name: &str, data: &[u8]) -> Result<PathBuf, String> {
        #[cfg(unix)]
        use std::os::unix::fs::DirBuilderExt;
        let dir = self.0.join(place);
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true);
        #[cfg(unix)]
        make.mode(0o700);
        make.create(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(crate::format::safe_filename(name));
        let _ = std::fs::remove_file(&path);
        write(&path, data, false)?;
        Ok(path)
    }
    pub fn clear(&self) { let _ = std::fs::remove_dir_all(&self.0); }
}
impl Drop for Shelf { fn drop(&mut self) { self.clear() } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_are_known_by_their_last_extension() {
        for bad in ["a.app", "invoice.pdf.command", "x.SH", "Photo.jpg.scpt", "run", "a.exe.", "b.pkg ", "p.mobileconfig", "m.docm", "l.inetloc"] { assert!(risk(bad).is_some(), "{bad}") }
        for fine in ["a.pdf", "b.PNG", "c.docx", "archive.tar.gz", "script.app.txt"] { assert!(risk(fine).is_none(), "{fine}") }
        assert!(disguised("invoice.pdf.command") && !disguised("setup.command") && !disguised("a.b.pdf"));
        assert_eq!((kind("a.PDF"), kind("x.jpeg"), kind("noext")), (Kind::Pdf, Kind::Image, Kind::Other));
    }
    #[test]
    fn stays_in_its_folder_and_replaces_nothing_unasked() {
        let dir = std::env::temp_dir().join(format!("ugot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shelf = Shelf(dir.join("shelf"));
        let p = shelf.keep("7-0", "../../../etc/pass\u{202e}wd\n.pdf", b"x").unwrap();
        assert!(p.starts_with(dir.join("shelf/7-0")) && p.parent() == Some(&dir.join("shelf/7-0")), "{p:?}");
        assert!(shelf.keep("7-0", "../../../etc/pass\u{202e}wd\n.pdf", b"yz").is_ok_and(|q| q == p) && std::fs::read(&p).unwrap() == b"yz");
        write(&free_name(&dir, "plan.pdf"), b"1", false).unwrap();
        // Several of one name at the same moment: each gets its own.
        let many = dir.join("new/many");
        std::thread::scope(|s| for n in 0..8u8 { let many = &many; s.spawn(move || save_in(many, "a.txt", &[n]).unwrap()); });
        let mut got: Vec<u8> = std::fs::read_dir(&many).unwrap().map(|e| std::fs::read(e.unwrap().path()).unwrap()[0]).collect();
        got.sort();
        assert_eq!(got, (0..8).collect::<Vec<u8>>());
        assert_eq!(free_name(&dir, "plan.pdf"), dir.join("plan (2).pdf"));
        assert!(write(&dir.join("plan.pdf"), b"2", false).is_err() && std::fs::read(dir.join("plan.pdf")).unwrap() == b"1");
        // A link is replaced, not followed.
        #[cfg(unix)]
        {
        std::os::unix::fs::symlink(dir.join("plan.pdf"), dir.join("link.pdf")).unwrap();
        write(&dir.join("link.pdf"), b"3", true).unwrap();
        assert_eq!((std::fs::read(dir.join("plan.pdf")).unwrap(), std::fs::read(dir.join("link.pdf")).unwrap()), (b"1".to_vec(), b"3".to_vec()));
        }
        #[cfg(windows)]
        assert!(std::fs::read_to_string(dir.join("plan.pdf:Zone.Identifier")).unwrap().contains("ZoneId=3"));
        #[cfg(target_os = "macos")]
        {
        let marked = std::process::Command::new("xattr").arg("-p").arg("com.apple.quarantine").arg(dir.join("plan.pdf")).output().unwrap();
        assert!(String::from_utf8_lossy(&marked.stdout).contains("Ugot"));
        }
        shelf.clear();
        assert!(!p.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
