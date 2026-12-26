//! What Ugot asks of Windows: the default mail app, files on the clipboard, and being there only once.

use std::{fs::OpenOptions, io::{Read, Write}, os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::FromRawHandle}, path::{Path, PathBuf}, time::Duration};
use windows::core::{w, Result as Win, PCWSTR};
use windows::Win32::{Foundation::*, Storage::FileSystem::*, System::{DataExchange::*, Memory::*, Ole::CF_HDROP, Pipes::*, Registry::*, Threading::*}, UI::{Shell::*, WindowsAndMessaging::*}};

/// What Windows calls this app: on the taskbar, for notifications and among the default apps.
pub const APP: &str = "co.ugotmai.app";
const KIND: &str = "Ugot.mailto";

fn folder(id: *const windows::core::GUID, var: &str) -> PathBuf {
    // SAFETY: a known id; the text that comes back is ours to give back.
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().and_then(|p| { let s = p.to_string().ok(); windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _)); s }) }.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os(var).unwrap_or_default()))
}
pub fn home() -> PathBuf { folder(&FOLDERID_Profile, "USERPROFILE") }
/// Not the folder that follows the user to other computers: the key to the mail stays on this one.
pub fn support() -> PathBuf { folder(&FOLDERID_LocalAppData, "LOCALAPPDATA") }
pub fn config() -> PathBuf { folder(&FOLDERID_RoamingAppData, "APPDATA") }
pub fn downloads() -> PathBuf { folder(&FOLDERID_Downloads, "USERPROFILE") }

/// As it is in the user's account.
/// Asks before there is a window that could ask. Windows names the buttons itself, so the question is in the text.
pub fn sure(title: &str, text: &str, yes: &str, _no: &str) -> bool {
    let (title, text) = (windows::core::HSTRING::from(title), windows::core::HSTRING::from(format!("{text}\n\n{yes}?")));
    // SAFETY: both strings live until the call is over.
    unsafe { MessageBoxW(None, &text, &title, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND) == IDYES }
}

pub fn full_name() -> String {
    use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
    let (mut b, mut n) = ([0u16; 256], 256u32);
    // SAFETY: `n` is the size of the space in letters.
    if unsafe { GetUserNameExW(NameDisplay, Some(windows::core::PWSTR(b.as_mut_ptr())), &mut n) } { String::from_utf16_lossy(&b[..(n as usize).min(255)]) } else { String::new() }
}

/// Whether this person asked the system for less movement.
pub fn less_motion() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: this question writes one BOOL.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok() && !on.as_bool()
}
pub fn key_waited() -> Duration { Duration::ZERO }
pub fn movable(_: bool) {}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> { s.as_ref().encode_wide().chain([0]).collect() }

/// Files open in the app the user has for them, so there is nothing to close here.
#[derive(Default)]
pub struct Look;
impl Look { pub fn close(&mut self) {} }

pub fn copy_file(p: &Path) -> Result<(), String> {
    let put = || -> Win<()> {
        // A list of names that ends with an empty one, after a header that says where it begins.
        let names: Vec<u16> = p.as_os_str().encode_wide().chain([0, 0]).collect();
        let head = size_of::<DROPFILES>();
        // SAFETY: the memory is as large as what is written to it, and belongs to the clipboard once that took it.
        unsafe {
            let m = GlobalAlloc(GMEM_MOVEABLE, head + names.len() * 2)?;
            let at = GlobalLock(m) as *mut u8;
            if at.is_null() { return Err(windows::core::Error::from_thread()) }
            at.cast::<DROPFILES>().write_unaligned(DROPFILES { pFiles: head as u32, pt: POINT::default(), fNC: false.into(), fWide: true.into() });
            std::ptr::copy_nonoverlapping(names.as_ptr().cast::<u8>(), at.add(head), names.len() * 2);
            let _ = GlobalUnlock(m);
            OpenClipboard(None)?;
            let r = EmptyClipboard().and_then(|()| SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(m.0))).map(|_| ()));
            CloseClipboard()?;
            r
        }
    };
    put().map_err(|e| t!("The file could not be copied: {}", e.message()))
}

// ------------------------------------------------------ the default mail app

fn read(path: &str, name: &str) -> Option<String> {
    let (path, name, mut b, mut n) = (wide(path), wide(name), [0u16; 1024], 2048u32);
    // SAFETY: the texts end in zeros, and `n` is the size of the space in bytes.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)) }.ok().ok()?;
    Some(String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}
fn write(path: &str, name: &str, value: &str) -> Win<()> {
    let (path, name, value) = (wide(path), wide(name), wide(value));
    // SAFETY: the texts end in zeros and live through the call; the size is in bytes.
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(value.as_ptr().cast()), value.len() as u32 * 2) }.ok()
}
/// The name Windows gave the package from the Microsoft Store. `None` outside of one.
fn package() -> Option<String> {
    let (mut b, mut n) = ([0u16; 256], 256u32);
    // SAFETY: `n` is the size of the space in letters.
    unsafe { windows::Win32::Storage::Packaging::Appx::GetCurrentApplicationUserModelId(&mut n, Some(windows::core::PWSTR(b.as_mut_ptr()))) }.ok().ok()?;
    Some(String::from_utf16_lossy(&b[..(n as usize).saturating_sub(1).min(255)]))
}
/// Where other programs start Ugot. The folder of a package has the version in its name, so there it is the short way
/// that Windows keeps for it, see packaging/windows/store.py.
pub fn program() -> std::io::Result<PathBuf> {
    if package().is_some() { Ok(support().join("Microsoft").join("WindowsApps").join("ugot.exe")) } else { std::env::current_exe() }
}
/// Tells Windows that Ugot can open mail addresses. For this user only, so no administrator is needed.
/// A package says so in its manifest, and what it writes here only it would see.
fn register() -> Result<(), String> {
    if package().is_some() { return Ok(()) }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
    let class = format!("Software\\Classes\\{KIND}");
    let all: [(&str, &str, &str); 9] = [
        (&class, "", "URL:Mail address"), (&class, "URL Protocol", ""), (&format!("{class}\\DefaultIcon"), "", &format!("\"{exe}\",0")), (&format!("{class}\\shell\\open\\command"), "", &format!("\"{exe}\" \"%1\"")),
        ("Software\\Ugot\\Capabilities", "ApplicationName", "Ugot"), ("Software\\Ugot\\Capabilities", "ApplicationDescription", "Mail"), ("Software\\Ugot\\Capabilities", "ApplicationIcon", &format!("\"{exe}\",0")),
        ("Software\\Ugot\\Capabilities\\URLAssociations", "mailto", KIND), ("Software\\RegisteredApplications", "Ugot", "Software\\Ugot\\Capabilities"),
    ];
    for (path, name, value) in all { write(path, name, value).map_err(|e| e.message())? }
    // SAFETY: only a notice.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}
/// The app that opens mail addresses now, and whether that is this one.
pub fn default_mail_app() -> Option<(String, bool)> {
    let ask = |what| {
        let (mut b, mut n) = ([0u16; 512], 512u32);
        // SAFETY: `n` is the size of the space in letters.
        let found = unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, what, w!("mailto"), w!("open"), Some(windows::core::PWSTR(b.as_mut_ptr())), &mut n) }.is_ok();
        Some(String::from_utf16_lossy(&b[..(n as usize).saturating_sub(1).min(511)])).filter(|s| found && !s.is_empty())
    };
    let own = match package() {
        Some(id) => ask(ASSOCSTR_APPID).is_some_and(|a| a.eq_ignore_ascii_case(&id)),
        None => read("Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\mailto\\UserChoice", "ProgId").as_deref() == Some(KIND),
    };
    if own { return Some(("Ugot".into(), true)) }
    Some((ask(ASSOCSTR_FRIENDLYAPPNAME).unwrap_or_else(|| t!("no app").into()), false))
}
/// Windows lets only the user choose, in its own Settings. `done` gets what went wrong.
pub fn become_default(done: impl Fn(Option<String>) + 'static) {
    if let Err(e) = register() { return done(Some(e)) }
    let page = wide(match package() { Some(id) => format!("ms-settings:defaultapps?registeredAUMID={id}"), None => "ms-settings:defaultapps?registeredAppUser=Ugot".into() });
    // SAFETY: the texts end in zeros and live through the call.
    let r = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(page.as_ptr()), None, None, SW_SHOWNORMAL) };
    done(Some(if r.0 as isize > 32 { t!("Choose Ugot for MAILTO in the Settings window that opened") } else { t!("Open Settings › Apps › Default apps, and choose Ugot for MAILTO") }.into()))
}

// ----------------------------------------------------------------- only once

/// One for each user who is logged in, and only they can open it.
fn meeting() -> Vec<u16> {
    let mut session = 0;
    // SAFETY: a plain question about our own process.
    unsafe { let _ = windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(GetCurrentProcessId(), &mut session); }
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
    wide(format!("\\\\.\\pipe\\ugot-{session}-{user}"))
}
/// Hands `word` to the Ugot that is open, if there is one. Otherwise this is the one, and `heard` gets what later ones say.
pub fn only_one(word: &str, heard: impl Fn(String) + Send + 'static) -> bool {
    let name = meeting();
    let path = String::from_utf16_lossy(&name[..name.len() - 1]);
    let first = |first: bool| {
        let open = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
        // SAFETY: the name ends in a zero. Without a list of who may, that is the user and the system.
        unsafe { CreateNamedPipeW(PCWSTR(name.as_ptr()), open, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 65536, 0, None) }
    };
    let pipe = first(true);
    if pipe.is_invalid() {
        for _ in 0..30 {
            // The one that is open may come to the front only if this one, which the user just started, allows it.
            unsafe { let _ = AllowSetForegroundWindow(ASFW_ANY); }
            // It learns who we are but cannot act as us.
            if let Ok(mut f) = OpenOptions::new().write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(&path) { if f.write_all(format!("{}\n", word.replace('\n', " ")).as_bytes()).is_ok() { return false } }
            std::thread::sleep(Duration::from_millis(100));
        }
        return true
    }
    let own = pipe.0 as isize;
    std::thread::spawn({ let name = name.clone(); move || {
        let mut pipe = HANDLE(own as _);
        loop {
            // SAFETY: a live pipe; the file made of it closes it.
            let mut f = unsafe {
                if ConnectNamedPipe(pipe, None).is_err() && GetLastError() != ERROR_PIPE_CONNECTED { let _ = CloseHandle(pipe); return }
                std::fs::File::from_raw_handle(pipe.0)
            };
            // The next one is there before this one is read, so that nobody finds the door closed.
            pipe = unsafe { CreateNamedPipeW(PCWSTR(name.as_ptr()), PIPE_ACCESS_INBOUND, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 65536, 0, None) };
            let mut w = vec![];
            let _ = Read::by_ref(&mut f).take(100_000).read_to_end(&mut w);
            heard(String::from_utf8_lossy(&w).trim_end().to_string());
            if pipe.is_invalid() { return }
        }
    }});
    true
}
