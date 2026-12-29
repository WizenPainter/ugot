//! The row of attached files under a conversation. Nothing is fetched before the
//! user points at it, and nothing is opened that could be a program without asking.

use super::menu::{item, Me};
use crate::app::Ugot;
use crate::commands::Cmd;
use crate::files::{self, Kind};
use crate::theme::px;
use crate::{format, system, words};
use ugot_core::Attachment;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::{future::Future, path::PathBuf};

/// Message, and which of its files.
pub type Key = (i64, usize);
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want { Look, Open, Copy }
pub enum Kept { /// On its way, and what to do then.
    Busy(Vec<Want>), Ready(PathBuf) }

/// Fetched when the pointer rests on them, so that they can be dragged out.
const SMALL: u64 = 10 << 20;

#[derive(Clone)]
struct Dragged { name: SharedString, path: Option<PathBuf> }
impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement { let c = cx.theme().colors; div().px_2().py_1().rounded_md().bg(c.foreground).text_color(c.background).text_size(px(12.)).child(self.name.clone()) }
}

/// Names come from strangers: no line breaks and nothing that turns the text around.
fn shown(name: &str) -> String { format::shorten(&format::safe_filename(name), 120) }

impl Ugot {
    fn attached(&self) -> Vec<(Key, Attachment)> {
        self.open.iter().flat_map(|t| &t.messages).flat_map(|m| m.attachments.iter().enumerate().map(|(n, a)| ((m.id, n), a.clone()))).collect()
    }
    pub(super) fn has_files(&self) -> bool { self.open.as_ref().is_some_and(|t| t.messages.iter().any(|m| !m.attachments.is_empty())) }

    pub(super) fn closed_in_spam(&mut self, cx: &mut Context<Self>) -> bool {
        let spam = self.in_spam();
        if spam { self.say(t!("Files stay closed in Spam. If you trust this message, choose Not spam first"), None, false, cx) }
        spam
    }

    /// Preview of this file, or of the one chosen last, or the first.
    pub(crate) fn look(&mut self, key: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.attached();
        let Some((key, a)) = all.iter().find(|x| key.or(self.daily.chosen).is_none_or(|k| k == x.0)).cloned() else { return self.say(t!("Nothing is attached here"), None, false, cx) };
        self.daily.chosen = Some(key);
        cx.notify();
        if self.closed_in_spam(cx) { return }
        if let Some(why) = files::risk(&a.filename) { return self.say(t!("No preview of {}. {why} Right-click it to save or open it", shown(&a.filename)), None, false, cx) }
        self.with(key, Want::Look, window, cx)
    }
    fn open_file(&mut self, key: Key, a: &Attachment, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_in_spam(cx) { return }
        let Some(why) = files::risk(&a.filename) else { return self.with(key, Want::Open, window, cx) };
        let text = t!("{why}{} Open it only if you expected it from this sender.", if files::disguised(&a.filename) { t!(" Its name is made to look like a document.") } else { "" });
        self.confirm(t!("Open {}?", format::shorten(&shown(&a.filename), 60)), text, t!("Open anyway"), move |this, window, cx| this.with(key, Want::Open, window, cx), window, cx)
    }

    fn with(&mut self, key: Key, want: Want, window: &mut Window, cx: &mut Context<Self>) {
        match self.daily.kept.get_mut(&key) {
            Some(Kept::Ready(p)) if p.exists() => { let p = p.clone(); self.use_file(want, p, window, cx) }
            Some(Kept::Busy(v)) => { if !v.contains(&want) { v.push(want) } }
            _ => self.fetch(key, vec![want], window, cx),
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
        }
    }
    fn fetch(&mut self, key: Key, wants: Vec<Want>, window: &mut Window, cx: &mut Context<Self>) {
        let quiet = wants.is_empty();
        let Some(engine) = self.services.engine.clone() else { if !quiet { self.say(t!("The demo mailbox has no files to open"), None, true, cx) } return };
        let Some((_, a)) = self.attached().into_iter().find(|x| x.0 == key) else { return };
        self.daily.kept.insert(key, Kept::Busy(wants));
        let shelf = self.daily.shelf.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = engine.attachment(key.0, a.part).await.map_err(|e| e.to_string());
            let _ = this.update_in(cx, |this, window, cx| {
                let wants = match this.daily.kept.remove(&key) { Some(Kept::Busy(w)) => w, _ => vec![] };
                match r.and_then(|data| shelf.keep(key.0, key.1, &a.filename, &data)) {
                    Ok(p) => {
                        this.daily.kept.insert(key, Kept::Ready(p.clone()));
                        // Not over another conversation that was opened meanwhile.
                        if this.attached().iter().any(|x| x.0 == key) { for w in wants { this.use_file(w, p.clone(), window, cx) } }
                    }
                    Err(e) => if !wants.is_empty() { this.say(t!("{} could not be fetched: {e}", shown(&a.filename)), None, true, cx) },
                }
                cx.notify();
            });
        }).detach();
    }

    // -------------------------------------------------------------- saving

    /// Where to save it. Tests name a folder instead of using the panel of macOS.
    pub(super) fn ask_path(&self, name: &str, cx: &mut Context<Self>) -> impl Future<Output = Option<PathBuf>> + 'static {
        let name = format::safe_filename(name);
        let fixed = std::env::var_os("UGOT_TEST_SAVE").filter(|_| cfg!(feature = "driver")).map(|d| PathBuf::from(d).join(&name));
        let asked = fixed.is_none().then(|| cx.prompt_for_new_path(&downloads(), Some(&name)));
        async move { match asked { Some(a) => a.await.ok()?.ok()?, None => fixed } }
    }
    pub(crate) fn save_file(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed_in_spam(cx) { return }
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox has no files to save"), None, true, cx) };
        let Some((_, a)) = self.attached().into_iter().find(|x| x.0 == key) else { return };
        let chosen = self.ask_path(&a.filename, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let name = shown(&a.filename);
            let _ = this.update(cx, |this, cx| this.say(t!("Downloading {name}"), None, false, cx));
            let r = match engine.attachment(key.0, a.part).await { Ok(d) => { let p = path.clone(); cx.background_executor().spawn(async move { files::write(&p, &d, true) }).await } Err(e) => Err(e.to_string()) };
            let _ = this.update(cx, |this, cx| match r { Ok(()) => this.saved(t!("Saved {name}"), path, cx), Err(e) => this.say(t!("{name} could not be saved: {e}"), None, true, cx) });
        }).detach();
    }
    pub(crate) fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.attached();
        if all.is_empty() { return self.say(t!("Nothing is attached here"), None, false, cx) }
        if self.closed_in_spam(cx) { return }
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox has no files to save"), None, true, cx) };
        let fixed = std::env::var_os("UGOT_TEST_SAVE").filter(|_| cfg!(feature = "driver")).map(PathBuf::from);
        let asked = fixed.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t!("Save here").into()) }));
        cx.spawn_in(window, async move |this, cx| {
            let dir = match asked { Some(a) => match a.await { Ok(Ok(Some(v))) => v.into_iter().next(), _ => None }, None => fixed };
            let Some(dir) = dir else { return };
            let (total, mut bad, mut last) = (all.len(), vec![], None);
            for (i, (key, a)) in all.into_iter().enumerate() {
                let _ = this.update(cx, |this, cx| this.say(t!("Saving {} of {total}", i + 1), None, false, cx));
                let (d, name) = (dir.clone(), format::safe_filename(&a.filename));
                let r = match engine.attachment(key.0, a.part).await { Ok(data) => cx.background_executor().spawn(async move { let p = files::free_name(&d, &name); files::write(&p, &data, false).map(|_| p) }).await, Err(e) => Err(e.to_string()) };
                match r { Ok(p) => last = Some(p), Err(e) => bad.push(format!("{}: {e}", shown(&a.filename))) }
            }
            let _ = this.update(cx, |this, cx| match (bad.first(), last) {
                (None, Some(p)) => this.saved(n!(total, "Saved {n} file", "Saved {n} files"), p, cx),
                (Some(e), _) => this.say(t!("{} of {total} could not be saved. {e}", bad.len()), None, true, cx),
                _ => {}
            });
        }).detach();
    }

    // ------------------------------------------------------------- drawing

    pub(super) fn files_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let all = self.attached();
        if all.is_empty() { return None }
        let (c, many) = (cx.theme().colors, all.len() > 1);
        Some(h_flex().flex_none().flex_wrap().items_start().px_6().py_2().gap_2().border_t_1().border_color(c.border)
            .child(h_flex().id("files").flex_1().min_w(px(200.)).flex_wrap().gap_2().max_h(px(96.)).overflow_y_scroll().children(all.into_iter().map(|(key, a)| self.file_chip(key, a, cx))))
            .when(many, |d| d.child(Button::new("save-all").ghost().small().mt(px(4.)).icon(IconName::Download).label(t!("Save all")).on_click(cx.listener(|this, _, window, cx| this.run(Cmd::SaveFiles, window, cx))))))
    }
    fn file_chip(&self, key: Key, a: Attachment, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let (name, risky, on) = (shown(&a.filename), files::risk(&a.filename), self.daily.chosen == Some(key));
        let kept = self.daily.kept.get(&key);
        let busy = matches!(kept, Some(Kept::Busy(w)) if !w.is_empty());
        let path = if let Some(Kept::Ready(p)) = kept { Some(p.clone()) } else { None };
        let icon = if risky.is_some() { IconName::ShieldAlert } else { match files::kind(&a.filename) { Kind::Image => IconName::Image, Kind::Pdf | Kind::Text => IconName::FileText, Kind::Sheet => IconName::Sheet, Kind::Archive => IconName::FileArchive, Kind::Sound => IconName::Music, Kind::Film => IconName::Film, Kind::Mail => IconName::Mail, Kind::Other => IconName::File } };
        let tip = match risky { Some(why) => format!("{name}\n{why}"), None => name.clone() };
        let (small, me, dragged) = (a.size <= SMALL as _ && path.is_none() && !busy && risky.is_none() && !self.in_spam(), cx.weak_entity(), Dragged { name: name.clone().into(), path: path.filter(|_| risky.is_none()) });
        h_flex().id(ElementId::Name(format!("file-{}-{}", key.0, key.1).into())).role(Role::Button).aria_label(t!("Attachment {name}")).min_w_0().h(px(34.)).max_w(px(260.)).pl_2().pr_1().gap_2().rounded_md().border_1().cursor_pointer()
            .border_color(if on { c.primary } else { c.border }).hover(|s| s.bg(c.muted))
            .child(Icon::new(icon).small().text_color(if risky.is_some() { c.danger } else { c.muted_foreground }))
            .child(div().min_w_0().truncate().child(name))
            .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(if busy { t!("Fetching…").into() } else { format::size(a.size) }))
            .child(Button::new(ElementId::Name(format!("save-{}-{}", key.0, key.1).into())).ghost().xsmall().icon(IconName::Download).tooltip(t!("Save as…")).accessibility_label(t!("Save attachment")).on_click(cx.listener(move |this, _, window, cx| { cx.stop_propagation(); this.save_file(key, window, cx) })))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hover(cx.listener(move |this, over: &bool, window, cx| if *over && small && !this.daily.kept.contains_key(&key) { this.fetch(key, vec![], window, cx) }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| { this.focus.focus(window, cx); if e.click_count() < 2 { this.look(Some(key), window, cx) } }))
            .on_drag(dragged, |d, _, _, cx| { cx.stop_propagation(); cx.new(|_| d.clone()) })
            .external_drag_payload(|d: &Dragged, _, _| Some(ExternalDragPayload::Files(FileDragPaths::new([(d.path.clone()?, false)]))))
            .test_support()
            .context_menu(file_menu(key, a, many_of(self), &me))
    }
}
fn many_of(this: &Ugot) -> bool { this.attached().len() > 1 }
fn downloads() -> PathBuf { system::downloads() }

fn file_menu(key: Key, a: Attachment, many: bool, me: &Me) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let me = me.clone();
    move |menu, _, _| {
        let of = a.clone();
        let menu = if files::risk(&a.filename).is_none() && cfg!(target_os = "macos") { menu.item(item(&me, words::look(), Some(Cmd::Look), move |this, window, cx| this.look(Some(key), window, cx))) } else { menu };
        let menu = menu.item(item(&me, t!("Open"), (cfg!(not(target_os = "macos")) && files::risk(&a.filename).is_none()).then_some(Cmd::Look), move |this, window, cx| this.open_file(key, &of, window, cx)))
            .item(item(&me, t!("Save as…"), None, move |this, window, cx| this.save_file(key, window, cx)))
            .item(item(&me, t!("Copy"), None, move |this, window, cx| if !this.closed_in_spam(cx) { this.with(key, Want::Copy, window, cx) }));
        if many { menu.separator().item(item(&me, t!("Save all…"), None, |this, window, cx| this.save_all(window, cx))) } else { menu }
    }
}
