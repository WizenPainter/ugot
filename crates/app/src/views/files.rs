//! The row of attached files under a conversation, also under one that is only on the mail server. Nothing is
//! fetched before the user points at it, and nothing is opened that could be a program without asking.
//!
//! Each file has two halves: its name shows it, the button at its end downloads it. What became of a download is
//! told on the button itself, and it goes on when the user turns to something else.

use super::menu::{item, Me};
use crate::app::Ugot;
use crate::commands::Cmd;
use crate::files::{self, Kind};
use crate::theme::px;
use crate::{format, system, words};
use ugot_core::Attachment;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::component::Placement;
use std::{cell::Cell, rc::Rc, collections::{HashMap, VecDeque}, future::Future, path::{Path, PathBuf}, time::{Duration, Instant, SystemTime}};
use ugot_mail::seek::Row;

/// The message a file is in: one of the store, or one that is only on the mail server, by its name there.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Of { Here(i64), Far(String) }
/// Message, and which of its files.
pub type Key = (Of, usize);
#[derive(Clone)]
struct File { key: Key, a: Attachment, /// Where to ask for it, when it is not in the store.
    row: Option<Row> }

#[derive(Clone, PartialEq, Debug)]
pub enum To { /// Under a name nobody has there yet.
    Folder(PathBuf), /// The place chosen in a panel, which has asked before anything is replaced.
    Exactly(PathBuf) }
#[derive(Clone, PartialEq, Debug)]
pub enum Want { Look, Open, Copy, Save(To) }
pub enum Kept { /// On its way, and what to do then.
    Busy(Vec<Want>), /// And when it was written: another app may have changed it since.
    Ready(PathBuf, Option<SystemTime>) }

/// What became of a download. It is told as long as the app runs and the file is there.
#[derive(Clone, PartialEq, Debug)]
enum Down { Busy(Instant), Done(PathBuf), Failed(String) }
/// Several with one click.
struct Batch { total: usize, left: Vec<Key>, bad: Vec<String>, last: Option<PathBuf> }
#[derive(Default)]
pub struct Saves { down: HashMap<Key, Down>, batches: Vec<Batch>, /// One after the other, and the one that is fetched now.
    queue: VecDeque<(File, To)>, now: Option<Key>, /// For who cannot see it.
    told: String, watch: Option<Task<()>>, /// All rows of files are shown, not only the first.
    open: bool, seen: Rc<Seen> }
/// What the last drawing came to: how wide the row was, how many files had no room, how high all of them are, and how far above the lower edge of the window the row begins.
#[derive(Default)]
struct Seen { wide: Cell<Pixels>, hidden: Cell<usize>, high: Cell<Pixels>, above: Cell<Pixels>, scroll: ScrollHandle }
/// Below this there is only room for the name of a file. What becomes of it is told by the button.
const NARROW: f32 = 280.;
/// Below this each file has a row to itself, and what is about all of them stands beneath.
const STACKED: f32 = 440.;
/// So many rows at first, and only whole ones. One more is shown as well if it is the last: the button would need as much room.
const ROWS: usize = 2;
fn rows(n: usize) -> Pixels { px(n as f32 * 44. - 8.) }

/// A name over two lines, where one would be too short for it: how it begins, and how it ends, from the start of a word if there is one. Only the first is shortened.
fn two_lines(name: &str) -> (String, Option<String>) {
    const LINE: usize = 11;
    let wide = |s: &str| s.chars().map(|c| if c >= '\u{1100}' { 2 } else { 1 }).sum::<usize>();
    if wide(name) <= LINE { return (name.into(), None) }
    let fits = |(i, _): &(usize, char)| wide(&name[*i..]) <= LINE;
    let word = |(i, _): &(usize, char)| name[..*i].ends_with([' ', '-', '_']);
    let dot = name.rfind('.').unwrap_or(name.len());
    let at = name.char_indices().filter(fits).find(|c| word(c) && c.0 < dot).or_else(|| name.char_indices().find(fits)).map_or(0, |c| c.0);
    (name[..at].trim_end().into(), Some(name[at..].into()))
}

/// Above the pointer, as what comes below the files are the buttons to answer. It is so high that the window has no room for it below.
struct Above(AnyView);
impl Render for Above { fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement { v_flex().h(window.viewport_size().height / 2.).justify_end().items_start().child(self.0.clone()) } }
fn above(text: String, window: &mut Window, cx: &mut App) -> AnyView { let tip = Tooltip::new(text).build(window, cx); cx.new(|_| Above(tip)).into() }

/// Fetched when the pointer rests on them, so that they can be dragged out.
const SMALL: u64 = 10 << 20;
/// So long at least the button shows that something happens. The file itself does not wait for it.
const SEEN: Duration = Duration::from_millis(300);
/// How often it is looked whether a downloaded file on the screen is still there.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Dragged { name: SharedString, path: Option<PathBuf> }
impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement { let c = cx.theme().colors; div().px_2().py_1().rounded_md().bg(c.foreground).text_color(c.background).text_size(px(12.)).child(self.name.clone()) }
}

/// Names come from strangers: no line breaks and nothing that turns the text around.
fn shown(name: &str) -> String { format::shorten(&format::safe_filename(name), 120) }
fn written(p: &Path) -> Option<SystemTime> { p.metadata().and_then(|m| m.modified()).ok() }
/// Only when it is known: a disk that does not answer has not lost it.
fn gone(p: &Path) -> bool { p.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) }

impl Ugot {
    fn attached(&self) -> Vec<File> {
        if self.far_open() {
            let (Some(row), Some(m)) = (self.far_mail(), self.far_message()) else { return vec![] };
            return m.attachments.iter().enumerate().map(|(n, a)| File { key: (Of::Far(row.id()), n), a: a.clone(), row: Some(row.clone()) }).collect();
        }
        self.open.iter().flat_map(|t| &t.messages).flat_map(|m| m.attachments.iter().enumerate().map(|(n, a)| File { key: (Of::Here(m.id), n), a: a.clone(), row: None })).collect()
    }
    pub(super) fn has_files(&self) -> bool { if self.far_open() { self.far_message().is_some_and(|m| !m.attachments.is_empty()) } else { self.open.as_ref().is_some_and(|t| t.messages.iter().any(|m| !m.attachments.is_empty())) } }
    /// A file named in the page: "message/which".
    pub(crate) fn file_clicked(&mut self, rest: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((m, n)) = rest.split_once('/').and_then(|(m, n)| Some((m.parse::<i64>().ok()?, n.parse::<usize>().ok()?))) else { return };
        let of = match self.far_mail() { Some(r) => Of::Far(r.id()), None => Of::Here(m) };
        self.look(Some((of, n)), window, cx)
    }

    pub(super) fn closed_in_spam(&mut self, cx: &mut Context<Self>) -> bool {
        let spam = self.in_spam();
        if spam { self.say(t!("Files stay closed in Spam. If you trust this message, choose Not spam first"), None, false, cx) }
        spam
    }

    /// Preview of this file, or of the one chosen last, or the first.
    pub(crate) fn look(&mut self, key: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.meant(key) else { return self.say(t!("Nothing is attached here"), None, false, cx) };
        self.daily.chosen = Some(f.key.clone());
        cx.notify();
        if self.closed_in_spam(cx) { return }
        if let Some(why) = files::risk(&f.a.filename) { return self.say(t!("No preview of {}. {why} Right-click it to save or open it", shown(&f.a.filename)), None, false, cx) }
        self.with(f, Want::Look, window, cx)
    }
    fn meant(&self, key: Option<Key>) -> Option<File> {
        let key = key.or(self.daily.chosen.clone());
        self.attached().into_iter().find(|f| key.as_ref().is_none_or(|k| *k == f.key))
    }
    fn open_file(&mut self, f: File, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_in_spam(cx) { return }
        let name = &f.a.filename;
        let Some(why) = files::risk(name) else { return self.with(f, Want::Open, window, cx) };
        let text = t!("{why}{} Open it only if you expected it from this sender.", looks(name));
        self.confirm(t!("Open {}?", format::shorten(&shown(name), 60)), text, t!("Open anyway"), move |this, window, cx| this.with(f.clone(), Want::Open, window, cx), window, cx)
    }

    /// Whatever is wanted of a file: it is fetched once, however much is wanted.
    fn with(&mut self, f: File, want: Want, window: &mut Window, cx: &mut Context<Self>) {
        match self.daily.kept.get_mut(&f.key) {
            Some(Kept::Ready(p, at)) if p.exists() => {
                let (p, same) = (p.clone(), at.is_some() && written(p) == *at);
                match want {
                    Want::Save(to) if same => self.put(f, to, cx.background_executor().spawn(async move { std::fs::read(&p).map_err(|e| e.to_string()) }), window, cx),
                    // The user changed the one that is open: that stays theirs, and what is saved is what was sent.
                    Want::Save(to) => { let bytes = self.bytes(&f, cx); self.put(f, to, bytes, window, cx) }
                    w => self.use_file(w, p, window, cx),
                }
            }
            Some(Kept::Busy(v)) => { if !v.contains(&want) { v.push(want); cx.notify() } }
            _ => self.fetch(f, vec![want], window, cx),
        }
    }
    fn use_file(&mut self, want: Want, p: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let _ = &window;
        match want {
            // The sandbox does not let another program read the file.
            #[cfg(target_os = "macos")]
            Want::Look if crate::STORE => if !system::close_panel(true) { window.preview_file(&p, &crate::commands::Do(crate::commands::Cmd::Look)) },
            #[cfg(target_os = "macos")]
            Want::Look => if let Err(e) = self.daily.look.toggle(&p) { self.say(e, None, true, cx) },
            #[cfg(not(target_os = "macos"))]
            Want::Look => cx.open_with_system(&p),
            Want::Open => cx.open_with_system(&p),
            Want::Copy => match system::copy_file(&p) { Ok(()) => self.say(t!("File copied"), None, false, cx), Err(e) => self.say(e, None, true, cx) },
            Want::Save(_) => {}
        }
    }
    /// From the mail server.
    fn bytes(&self, f: &File, cx: &mut Context<Self>) -> Task<Result<Vec<u8>, String>> {
        let Some(engine) = self.services.engine.clone() else { return Task::ready(Err(t!("The demo mailbox has no files to open").into())) };
        let (of, part, row) = (f.key.0.clone(), f.a.part.clone(), f.row.clone());
        cx.spawn(async move |_, _| match (of, row) {
            (Of::Here(id), _) => engine.attachment(id, part).await.map_err(|e| e.to_string()),
            (_, Some(row)) => engine.server_file(&row, part).await.map_err(|e| e.plainly().0),
            _ => Err(String::new()),
        })
    }
    fn fetch(&mut self, f: File, wants: Vec<Want>, window: &mut Window, cx: &mut Context<Self>) {
        if self.services.engine.is_none() { if !wants.is_empty() { self.say(t!("The demo mailbox has no files to open"), None, true, cx) } return }
        self.daily.kept.insert(f.key.clone(), Kept::Busy(wants));
        let (shelf, bytes) = (self.daily.shelf.clone(), self.bytes(&f, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = bytes.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let wants = match this.daily.kept.remove(&f.key) { Some(Kept::Busy(w)) => w, _ => vec![] };
                match r.and_then(|data| shelf.keep(&place(&f.key), &f.a.filename, &data)) {
                    Ok(p) => {
                        this.daily.kept.insert(f.key.clone(), Kept::Ready(p.clone(), written(&p)));
                        // Not over another conversation that was opened meanwhile. A download has nothing to do with what is open.
                        let open = this.attached().iter().any(|x| x.key == f.key);
                        for w in wants { if open || matches!(w, Want::Save(_)) { this.with(f.clone(), w, window, cx) } }
                    }
                    Err(e) => {
                        if wants.iter().any(|w| !matches!(w, Want::Save(_))) { this.say(t!("{} could not be fetched: {e}", shown(&f.a.filename)), None, true, cx) }
                        if wants.iter().any(|w| matches!(w, Want::Save(_))) { this.ended(f, Err(e), window, cx) }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    // --------------------------------------------------------- downloading

    /// Where to save it. Tests name a folder instead of using the panel of macOS.
    pub(super) fn ask_path(&self, name: &str, cx: &mut Context<Self>) -> impl Future<Output = Option<PathBuf>> + 'static {
        let name = format::safe_filename(name);
        let fixed = test_folder().map(|d| d.join(&name));
        let asked = fixed.is_none().then(|| cx.prompt_for_new_path(&downloads(), Some(&name)));
        async move { match asked { Some(a) => a.await.ok()?.ok()?, None => fixed } }
    }
    fn is_busy(&self, key: &Key) -> bool { matches!(self.daily.saves.down.get(key), Some(Down::Busy(_))) }

    /// The one looked at last, or the first.
    pub(crate) fn download_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.meant(None) else { return self.say(t!("Nothing is attached here"), None, false, cx) };
        self.download(f, false, window, cx)
    }
    /// The button: what it does depends on what it shows.
    fn button_pressed(&mut self, f: File, elsewhere: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.daily.saves.down.get(&f.key) {
            Some(Down::Busy(_)) => {}
            Some(Down::Done(p)) if !elsewhere => if gone(p) { self.daily.saves.down.remove(&f.key); cx.notify() } else { cx.reveal_path(p) },
            _ => self.download(f, elsewhere, window, cx),
        }
    }
    /// Straight into the folder for downloads, or `elsewhere`, which asks where.
    fn download(&mut self, f: File, elsewhere: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy(&f.key) || self.closed_in_spam(cx) { return }
        if self.services.engine.is_none() { return self.say(t!("The demo mailbox has no files to save"), None, true, cx) }
        // The App Store's sandbox leaves the app only what is chosen in a panel.
        if elsewhere || crate::STORE {
            let chosen = self.ask_path(&f.a.filename, cx);
            cx.spawn_in(window, async move |this, cx| {
                let Some(path) = chosen.await else { return };
                let _ = this.update_in(cx, |this, window, cx| this.begin(f, To::Exactly(path), window, cx));
            }).detach();
            return;
        }
        let name = &f.a.filename;
        // There is no panel any more in which the user reads the whole name, so this asks.
        let Some(why) = files::risk(name) else { return self.begin(f, To::Folder(downloads()), window, cx) };
        let text = t!("{why}{} Download it only if you expected it from this sender.", looks(name));
        self.confirm(t!("Download {}?", format::shorten(&shown(name), 60)), text, t!("Download anyway"), move |this, window, cx| this.begin(f.clone(), To::Folder(downloads()), window, cx), window, cx)
    }
    fn begin(&mut self, f: File, to: To, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy(&f.key) { return }
        self.daily.saves.down.insert(f.key.clone(), Down::Busy(Instant::now()));
        self.daily.saves.told = t!("Downloading {name}", name = shown(&f.a.filename));
        cx.notify();
        self.with(f, Want::Save(to), window, cx)
    }
    fn put(&mut self, f: File, to: To, bytes: Task<Result<Vec<u8>, String>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let name = format::safe_filename(&f.a.filename);
            let r = match bytes.await {
                Ok(data) => cx.background_executor().spawn(async move { match to { To::Folder(d) => files::save_in(&d, &name, &data), To::Exactly(p) => files::write(&p, &data, true).map(|()| p) } }).await,
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| this.ended(f, r, window, cx));
        }).detach();
    }
    /// It is there, or it is not. The next one begins, and the button tells it once it was seen to be busy.
    fn ended(&mut self, f: File, r: Result<PathBuf, String>, window: &mut Window, cx: &mut Context<Self>) {
        let left = match self.daily.saves.down.get(&f.key) { Some(Down::Busy(since)) => SEEN.saturating_sub(since.elapsed()), _ => Duration::ZERO };
        if self.daily.saves.now.as_ref() == Some(&f.key) { self.daily.saves.now = None; self.next_download(window, cx) }
        cx.spawn(async move |this, cx| {
            if !left.is_zero() { cx.background_executor().timer(left).await }
            let _ = this.update(cx, |this, cx| this.tell_download(&f, r, cx));
        }).detach();
    }
    fn tell_download(&mut self, f: &File, r: Result<PathBuf, String>, cx: &mut Context<Self>) {
        let (name, here) = (shown(&f.a.filename), self.on_screen(&f.key));
        self.daily.saves.told = match &r { Ok(_) => t!("Downloaded {name}"), Err(e) => t!("{name} could not be saved: {e}") };
        self.daily.saves.down.insert(f.key.clone(), match &r { Ok(p) => Down::Done(p.clone()), Err(e) => Down::Failed(e.clone()) });
        if let Some(i) = self.daily.saves.batches.iter().position(|b| b.left.contains(&f.key)) {
            let b = &mut self.daily.saves.batches[i];
            b.left.retain(|k| *k != f.key);
            match r { Ok(p) => b.last = Some(p), Err(e) => b.bad.push(format!("{name}: {e}")) }
            if b.left.is_empty() {
                let b = self.daily.saves.batches.remove(i);
                match (b.bad.first(), b.last) {
                    (Some(e), _) => self.say(t!("{} of {total} could not be saved. {e}", b.bad.len(), total = b.total), None, true, cx),
                    (None, Some(p)) if !here => self.saved(n!(b.total, "Saved {n} file", "Saved {n} files"), p, cx),
                    _ => {}
                }
            }
        } else {
            match r { Err(e) => self.say(t!("{name} could not be saved: {e}"), None, true, cx), Ok(p) if !here => self.saved(t!("Downloaded {name}"), p, cx), _ => {} }
        }
        self.watch_files(cx);
        cx.notify();
    }
    /// Whether the user sees the button of this file.
    fn on_screen(&self, key: &Key) -> bool {
        let covered = self.connect.is_some() || self.phone.is_some() || self.composer.is_some() || self.settings.is_some() || self.status.open || self.asking && self.ask.is_some() || self.place == crate::app::Place::Calendar && self.query.is_empty();
        !covered && self.attached().iter().any(|f| f.key == *key)
    }

    /// All of them, one after the other. Those that are downloaded already are not fetched twice, except to a place that is asked for.
    pub(crate) fn save_all(&mut self, elsewhere: bool, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.attached();
        if all.is_empty() { return self.say(t!("Nothing is attached here"), None, false, cx) }
        if self.closed_in_spam(cx) { return }
        if self.services.engine.is_none() { return self.say(t!("The demo mailbox has no files to save"), None, true, cx) }
        if let Some(f) = all.iter().find(|f| self.is_busy(&f.key)).filter(|_| elsewhere || self.batch().is_some()) { return self.say(t!("Downloading {name}", name = shown(&f.a.filename)), None, false, cx) }
        let ask = elsewhere || crate::STORE;
        if !ask && all.iter().all(|f| self.saved_at(&f.key).is_some_and(|p| !gone(p))) {
            if let Some(p) = all.last().and_then(|f| self.saved_at(&f.key)) { cx.reveal_path(p) }
            return;
        }
        let risky: Vec<String> = all.iter().filter(|f| files::risk(&f.a.filename).is_some()).map(|f| format::shorten(&shown(&f.a.filename), 60)).collect();
        if risky.is_empty() { return self.all_to(all, ask, window, cx) }
        let text = t!("{} can be or contain programs, or change something in other apps. Download them only if you expected them from this sender.", format::shorten(&risky.join(", "), 300));
        self.confirm(t!("Download all files?"), text, t!("Download anyway"), move |this, window, cx| this.all_to(all.clone(), ask, window, cx), window, cx)
    }
    fn all_to(&mut self, all: Vec<File>, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !ask { return self.begin_all(all, downloads(), false, window, cx) }
        let fixed = test_folder();
        let asked = fixed.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t!("Save here").into()) }));
        cx.spawn_in(window, async move |this, cx| {
            let dir = match asked { Some(a) => match a.await { Ok(Ok(Some(v))) => v.into_iter().next(), _ => None }, None => fixed };
            let Some(dir) = dir else { return };
            let _ = this.update_in(cx, |this, window, cx| this.begin_all(all, dir, true, window, cx));
        }).detach();
    }
    fn begin_all(&mut self, all: Vec<File>, dir: PathBuf, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut b = Batch { total: all.len(), left: vec![], bad: vec![], last: None };
        for f in all {
            if !again && self.saved_at(&f.key).is_some_and(|p| !gone(p)) { continue }
            b.left.push(f.key.clone());
            // One that is on its way already only counts.
            if self.is_busy(&f.key) { continue }
            self.daily.saves.down.insert(f.key.clone(), Down::Busy(Instant::now()));
            self.daily.saves.queue.push_back((f, To::Folder(dir.clone())));
        }
        if b.left.is_empty() { return }
        self.daily.saves.told = n!(b.left.len(), "Downloading {n} file", "Downloading {n} files");
        self.daily.saves.batches.push(b);
        self.next_download(window, cx);
        cx.notify();
    }
    fn next_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.daily.saves.now.is_some() { return }
        let Some((f, to)) = self.daily.saves.queue.pop_front() else { return };
        self.daily.saves.now = Some(f.key.clone());
        self.with(f, Want::Save(to), window, cx)
    }
    fn saved_at(&self, key: &Key) -> Option<&PathBuf> { match self.daily.saves.down.get(key) { Some(Down::Done(p)) => Some(p), _ => None } }
    /// The one that is about what is open.
    fn batch(&self) -> Option<&Batch> { let all = self.attached(); self.daily.saves.batches.iter().find(|b| all.iter().any(|f| b.left.contains(&f.key))) }

    /// While a downloaded file is on the screen: once it is deleted or moved, the button offers the download again.
    pub(crate) fn watch_files(&mut self, cx: &mut Context<Self>) {
        if self.daily.saves.watch.is_some() || !self.attached().iter().any(|f| self.saved_at(&f.key).is_some()) { return }
        self.daily.saves.watch = Some(cx.spawn(async move |this, cx| loop {
            let Ok(there) = this.update(cx, |this, _| this.attached().into_iter().filter_map(|f| { let p = this.saved_at(&f.key)?.clone(); Some((f.key, p)) }).collect::<Vec<_>>()) else { return };
            if there.is_empty() { let _ = this.update(cx, |this, _| this.daily.saves.watch = None); return }
            let lost = cx.background_executor().spawn(async move { there.into_iter().filter(|(_, p)| gone(p)).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |this, cx| for (k, p) in lost { if this.saved_at(&k) == Some(&p) { this.daily.saves.down.remove(&k); cx.notify() } });
            cx.background_executor().timer(LOOK_AGAIN).await;
        }));
    }
    /// Another message is open: why something failed there was said, and it can be tried again.
    pub(crate) fn forget_failed(&mut self) { self.daily.saves.down.retain(|_, d| !matches!(d, Down::Failed(_))); self.daily.saves.told.clear(); self.daily.saves.open = false; }

    // ------------------------------------------------------------- drawing

    /// The message has little width, which the last drawing tells.
    pub(super) fn short_of_room(&self) -> bool { self.below(NARROW) }
    /// How far from the lower edge something has to stay to leave the files free.
    pub(super) fn above_files(&self) -> Pixels { if self.has_files() { self.daily.saves.seen.above.get() + px(12.) } else { px(72.) } }
    fn below(&self, limit: f32) -> bool { let w = self.daily.saves.seen.wide.get(); w > Pixels::ZERO && w < px(limit) }
    /// Takes no room, and notes how wide the row is that it stands in.
    pub(super) fn measure(&self) -> impl IntoElement {
        let seen = self.daily.saves.seen.clone();
        canvas(move |b, window, _| if seen.wide.replace(b.size.width) != b.size.width { window.request_animation_frame() }, |_, _, _, _| {}).absolute().left_0().top_0().w_full().h(px(1.))
    }
    pub(super) fn files_row(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let all = self.attached();
        if all.is_empty() { return None }
        let (c, many) = (cx.theme().colors, all.len() > 1);
        let (seen, open) = (self.daily.saves.seen.clone(), self.daily.saves.open);
        let (narrow, stacked) = (self.short_of_room(), self.below(STACKED));
        // Opened there may still be more than the window has room for: then they scroll.
        let most = if open { ((window.viewport_size().height * 0.4 + px(8.)) / px(44.)) as usize } else if seen.high.get() <= rows(ROWS + 1) + px(1.) { ROWS + 1 } else { ROWS }.max(ROWS);
        let me = cx.weak_entity();
        let save_all = many.then(|| {
            let done = all.iter().all(|f| self.saved_at(&f.key).is_some());
            let (text, tip) = match self.batch() {
                Some(b) => (t!("{} of {}", (b.total - b.left.len() + 1).min(b.total), b.total), None),
                None if done => (t!("Downloaded").into(), Some(words::reveal())),
                None => (t!("Download all").into(), None),
            };
            div().id("save-all-menu").max_w_full().when(!stacked, |d| d.mt(px(4.))).flex().child(target(Button::new("save-all").small(), false, cx).when(narrow, |b| b.xsmall().px_1()).h(px(26.)).max_w_full().tooltip_placement(Placement::Top).label(text).loading(self.batch().is_some())
                    .icon(if done { IconName::Check } else { IconName::Download }).when_some(tip, |b, t| b.tooltip(t))
                    .on_click(cx.listener(|this, e: &ClickEvent, window, cx| this.save_all(e.modifiers().alt, window, cx))))
                .context_menu(move |menu, _, _| all_menu(menu, &me))
        });
        let more = (open || seen.hidden.get() > 0).then(|| {
            let (text, icon) = if open { (t!("Show less").to_string(), IconName::ChevronUp) } else { (t!("{n} more", n = seen.hidden.get()), IconName::ChevronDown) };
            Button::new("files-more").ghost().small().when(narrow, |b| b.xsmall().px_1()).h(px(26.)).max_w_full().icon(icon).label(text)
                .on_click(cx.listener(|this, _, _, cx| { let s = &mut this.daily.saves; s.open = !s.open; s.seen.scroll.set_offset(Point::default()); cx.notify() }))
        });
        let list = h_flex().id("files").flex_wrap().gap_2().max_h(rows(most)).track_scroll(&seen.scroll).map(|d| if open { d.overflow_y_scroll() } else { d.overflow_hidden() })
            .children(all.into_iter().map(|f| self.file_chip(f, many, narrow, stacked, cx))).test_support();
        Some(h_flex().relative().flex_none().items_start().py_2().gap_2().border_t_1().border_color(c.border).when(stacked, |d| d.flex_col().items_stretch().gap_1()).map(|d| if narrow { d.px_3() } else { d.px_6() })
            .child(v_flex().min_w_0().gap_1().when(!stacked, |d| d.flex_1()).child(list).children(more.map(|b| h_flex().child(b))))
            .children(save_all)
            // After the files, so that it knows where they came to be.
            .child(self.measure()).child(canvas(move |b, window, _| {
                let n = seen.scroll.children_count();
                let hidden = if open { 0 } else { (0..n).filter(|i| seen.scroll.bounds_for_item(*i).is_some_and(|b| b.top() >= seen.scroll.bounds().bottom())).count() };
                let high = n.checked_sub(1).and_then(|l| Some(seen.scroll.bounds_for_item(l)?.bottom() - seen.scroll.bounds_for_item(0)?.top())).unwrap_or_default();
                let above = window.viewport_size().height - b.top();
                if (seen.hidden.replace(hidden), seen.high.replace(high), seen.above.replace(above)) != (hidden, high, above) { window.request_animation_frame() }
            }, |_, _, _, _| {}).absolute().left_0().top_0().size_0())
            .child(LiveRegion::new("files-told", self.daily.saves.told.clone()).absolute().size_0().overflow_hidden()))
    }
    fn file_chip(&self, f: File, many: bool, narrow: bool, stacked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let (name, risky, on) = (shown(&f.a.filename), files::risk(&f.a.filename), self.daily.chosen.as_ref() == Some(&f.key));
        let kept = self.daily.kept.get(&f.key);
        let busy = matches!(kept, Some(Kept::Busy(w)) if w.iter().any(|w| !matches!(w, Want::Save(_))));
        let path = if let Some(Kept::Ready(p, _)) = kept { Some(p.clone()) } else { None };
        let icon = if risky.is_some() { IconName::ShieldAlert } else { match files::kind(&f.a.filename) { Kind::Image => IconName::Image, Kind::Pdf | Kind::Text => IconName::FileText, Kind::Sheet => IconName::Sheet, Kind::Archive => IconName::FileArchive, Kind::Sound => IconName::Music, Kind::Film => IconName::Film, Kind::Mail => IconName::Mail, Kind::Other => IconName::File } };
        let tip = match risky { Some(why) => format!("{name}\n{why}"), None => name.clone() };
        let small = f.a.size <= SMALL as _ && path.is_none() && risky.is_none() && !self.in_spam();
        let dragged = Dragged { name: name.clone().into(), path: path.filter(|_| risky.is_none()) };
        let down = self.daily.saves.down.get(&f.key).cloned();
        let id = |what: &str| ElementId::Name(match &f.key { (Of::Here(m), n) => format!("{what}-{m}-{n}"), (Of::Far(_), n) => format!("{what}-far-{n}") }.into());
        let size = format::size(f.a.size);
        let words = [size.clone(), t!("Fetching…").to_string(), t!("Downloading…").to_string(), t!("Downloaded").to_string()];
        let now = match &down { Some(Down::Busy(_)) => words[2].clone(), Some(Down::Done(_)) => words[3].clone(), _ if busy => words[1].clone(), _ => size };
        let (label, hint) = match &down {
            Some(Down::Busy(_)) => (t!("Downloading {name}"), None),
            Some(Down::Done(_)) => (t!("Downloaded {name}"), Some(words::reveal().to_string())),
            Some(Down::Failed(e)) => (t!("Try to download {name} again"), Some(format!("{}\n{e}", t!("Try again")))),
            None => (t!("Download {name}"), Some(match risky { Some(why) => format!("{}\n{why}", t!("Download")), None => t!("Download").to_string() })),
        };
        let (me, of, looked, over) = (cx.weak_entity(), f.clone(), f.key.clone(), f.clone());
        // The button stands beside what shows the file, not in it: each has its own place, and only that one lights up.
        h_flex().id(id("chip")).min_w_0().h(px(36.)).map(|d| if stacked { d.w_full() } else { d.max_w(px(360.)) }).map(|d| if narrow { d.pr(px(2.)) } else { d.pr(px(4.)).gap_1() }).rounded_md().border_1().border_color(if on { c.primary } else { c.border })
            .on_hover(cx.listener(move |this, on: &bool, window, cx| if *on && small && !this.daily.kept.contains_key(&over.key) && this.services.engine.is_some() { this.fetch(over.clone(), vec![], window, cx) }))
            .child(h_flex().id(id("file")).role(Role::Button).aria_label(t!("Attachment {name}")).min_w_0().h_full().when(stacked, |d| d.flex_1()).map(|d| if narrow { d.px_1().gap_1() } else { d.px_2().gap_2() }).rounded_l_md().cursor_pointer()
                .hover(|s| s.bg(c.muted)).active(|s| s.bg(c.accent))
                .child(div().flex_none().w(px(16.)).child(if busy { Spinner::new().small().color(c.muted_foreground).into_any_element() } else { Icon::new(icon).small().text_color(if risky.is_some() { c.danger } else { c.muted_foreground }).into_any_element() }))
                // Shortened in the middle: the end tells what kind of file it is.
                .child(if narrow { { let (a, b) = two_lines(&name); v_flex().flex_1().min_w_0().text_xs().line_height(px(15.)).child(div().max_w_full().truncate().child(a)).children(b.map(|b| div().max_w_full().truncate().child(b))) } } else { div().flex_shrink(1000.).min_w(px(20.)).when(stacked, |d| d.flex_grow(1.)).overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(name) })
                // As wide as the longest of what may stand here, so that the button stays under the pointer.
                .when(!narrow, |d| d.child(v_flex().flex_shrink(1.).min_w_0().overflow_hidden().items_end().text_xs().text_color(c.muted_foreground).whitespace_nowrap().children(words.into_iter().map(|w| div().h_0().overflow_hidden().child(w))).child(div().max_w_full().truncate().child(now))))
                .tooltip(move |window, cx| above(tip.clone(), window, cx))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| { this.focus.focus(window, cx); if e.click_count() < 2 { this.look(Some(looked.clone()), window, cx) } }))
                .on_drag(dragged, |d, _, _, cx| { cx.stop_propagation(); cx.new(|_| d.clone()) })
                .external_drag_payload(|d: &Dragged, _, _| Some(ExternalDragPayload::Files(FileDragPaths::new([(d.path.clone()?, false)]))))
                .test_support())
            .child(target(Button::new(id("save")).small(), matches!(down, Some(Down::Failed(_))), cx).size(px(26.)).flex_none().loading(matches!(down, Some(Down::Busy(_))))
                .icon(match &down { Some(Down::Done(_)) => Icon::new(IconName::Check), Some(Down::Failed(_)) => Icon::new(IconName::RefreshCw), _ => Icon::new(IconName::Download) })
                .tooltip_placement(Placement::Top).accessibility_label(label).when_some(hint, |b, t| b.tooltip(t))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| { cx.stop_propagation(); this.button_pressed(of.clone(), e.modifiers().alt, window, cx) })))
            .context_menu(file_menu(f, down, many, &me))
    }
}
/// A button that is seen to be one also where what is around it lights up as well: in the color of what can be pressed, or red after a failure.
fn target(b: Button, failed: bool, cx: &App) -> Button {
    let c = cx.theme().colors;
    let (rest, over, on, pressed) = if failed { (c.danger, c.danger, c.danger_foreground, c.danger_active) } else { (c.foreground, c.primary, c.primary_foreground, c.primary_active) };
    b.custom(ButtonCustomVariant::new(cx).foreground(rest).hover(over).hover_foreground(on).active(pressed)).active(move |s| s.text_color(on))
}
fn looks(name: &str) -> &'static str { if files::disguised(name) { t!(" Its name is made to look like a document.") } else { "" } }
fn downloads() -> PathBuf { test_folder().unwrap_or_else(system::downloads) }
fn test_folder() -> Option<PathBuf> { std::env::var_os("UGOT_TEST_SAVE").filter(|_| cfg!(feature = "driver")).map(PathBuf::from) }
/// The folder on the shelf that is only for this file.
fn place(key: &Key) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    match key { (Of::Here(m), n) => format!("{m}-{n}"), (Of::Far(id), n) => { let mut h = DefaultHasher::new(); id.hash(&mut h); format!("far-{:016x}-{n}", h.finish()) } }
}

fn all_menu(menu: PopupMenu, me: &Me) -> PopupMenu {
    menu.item(item(me, t!("Download all"), None, |this, window, cx| this.save_all(false, window, cx))).item(item(me, t!("Save all as…"), None, |this, window, cx| this.save_all(true, window, cx)))
}
fn file_menu(f: File, down: Option<Down>, many: bool, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, _, _| {
        let (safe, busy) = (files::risk(&f.a.filename).is_none(), matches!(down, Some(Down::Busy(_))));
        let [a, b, c, d, e] = std::array::from_fn(|_| f.clone());
        let menu = if safe && cfg!(target_os = "macos") { menu.item(item(&me, words::look(), Some(Cmd::Look), move |this, window, cx| this.look(Some(a.key.clone()), window, cx))) } else { menu };
        let menu = menu.item(item(&me, t!("Open"), (cfg!(not(target_os = "macos")) && safe).then_some(Cmd::Look), move |this, window, cx| this.open_file(b.clone(), window, cx)))
            .item(item(&me, t!("Download"), None, move |this, window, cx| this.download(c.clone(), false, window, cx)).disabled(busy))
            .item(item(&me, t!("Save as…"), None, move |this, window, cx| this.download(d.clone(), true, window, cx)).disabled(busy))
            .item(item(&me, t!("Copy"), None, move |this, window, cx| if !this.closed_in_spam(cx) { this.with(e.clone(), Want::Copy, window, cx) }));
        let menu = match &down { Some(Down::Done(p)) => { let p = p.clone(); menu.item(item(&me, words::reveal(), None, move |_, _, cx| cx.reveal_path(&p))) } _ => menu };
        if many { all_menu(menu.separator(), &me) } else { menu }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Services;
    use core::prelude::v1::test;

    fn file(id: i64, n: usize, name: &str) -> File { File { key: (Of::Here(id), n), a: Attachment { part: "2".into(), filename: name.into(), mime: "text/plain".into(), size: 1 }, row: None } }

    #[test]
    fn a_long_name_goes_over_two_lines() {
        let two = |n: &str| { let (a, b) = super::two_lines(n); (a, b.unwrap_or_default()) };
        assert_eq!(two("plan.pdf"), ("plan.pdf".into(), String::new()));
        assert_eq!(two("Minutes, second version.txt"), ("Minutes, second".into(), "version.txt".into()));
        assert_eq!(two("Kitchenplan2027.pdf"), ("Kitchenp".into(), "lan2027.pdf".into()));
        assert_eq!(two("会議の議事録です.pdf"), ("会議の議事".into(), "録です.pdf".into()));
        assert_eq!(two("no_ending_at_all_here"), ("no_ending_".into(), "at_all_here".into()));
    }
    #[gpui_kit::test]
    fn each_file_tells_what_became_of_it(cx: &mut TestAppContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); crate::theme::start(store.clone(), cx); crate::commands::bind(cx) });
        let (services, _) = Services::start(store, std::sync::Arc::new(ugot_core::MemorySecrets::default()), true);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view({ let slot = slot.clone(); move |window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); *slot.borrow_mut() = Some(v.clone()); gpui_kit::component::Root::new(v, window, cx) } });
        let v: Entity<Ugot> = slot.borrow_mut().take().unwrap();
        let dir = std::env::temp_dir().join(format!("ugot-saves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Two files of the name, fetched for the preview already. The second one was changed since by another app, and the demo has no server.
        let (a, b, c) = (file(90_001, 0, "a.txt"), file(90_002, 0, "a.txt"), file(90_002, 1, "c.txt"));
        for (f, what) in [(&a, "one"), (&b, "two"), (&c, "three")] {
            let p = dir.join(place(&f.key));
            std::fs::write(&p, what).unwrap();
            let at = if f.key == c.key { Some(SystemTime::UNIX_EPOCH) } else { written(&p) };
            v.update(cx, |this, _| this.daily.kept.insert(f.key.clone(), Kept::Ready(p, at)));
        }
        let to = dir.join("out");
        v.update_in(cx, |this, window, cx| {
            this.begin(a.clone(), To::Folder(to.clone()), window, cx);
            assert!(this.is_busy(&a.key) && !this.is_busy(&b.key));
            // One that runs already only counts.
            this.begin_all(vec![a.clone(), b.clone(), c.clone()], to.clone(), false, window, cx);
            assert_eq!((this.daily.saves.batches[0].total, this.daily.saves.batches[0].left.len(), this.daily.saves.queue.len()), (3, 3, 1));
        });
        cx.run_until_parked();
        // It is there before the button says so.
        v.update(cx, |this, _| assert!(to.join("a.txt").exists() && this.is_busy(&a.key)));
        cx.executor().advance_clock(SEEN);
        cx.run_until_parked();
        v.update_in(cx, |this, window, cx| {
            let got = |f: &File| std::fs::read_to_string(this.saved_at(&f.key).unwrap()).unwrap();
            assert_eq!((got(&a), got(&b)), ("one".into(), "two".into()));
            // What was changed is not passed off as what was sent.
            assert!(matches!(this.daily.saves.down.get(&c.key), Some(Down::Failed(_))) && !to.join("c.txt").exists());
            assert!(this.toast.as_ref().unwrap().text.starts_with("1 of 3") && this.daily.saves.batches.is_empty() && this.daily.saves.now.is_none());
            // Those that are there are left out the next time; what is gone is not.
            std::fs::remove_file(this.saved_at(&b.key).unwrap()).unwrap();
            this.begin_all(vec![a.clone(), b.clone()], to.clone(), false, window, cx);
            assert!(!this.is_busy(&a.key) && this.is_busy(&b.key));
            this.forget_failed();
            assert!(!this.daily.saves.down.contains_key(&c.key));
        });
        cx.run_until_parked();
        cx.executor().advance_clock(SEEN);
        cx.run_until_parked();
        // Nothing of this is open: a message says it.
        v.update(cx, |this, _| assert!(this.toast.as_ref().unwrap().show.is_some()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
