//! Settings, Shortcuts: every command with its keys, and how they are changed.

use super::entries;
use super::settings::{Settings, SettingsEvent};
use crate::keys::{self, Row, Saved, Verdict, SETS};
use crate::theme::px;
use ugot_core::now_ms;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Selectable, Sizable};
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

/// A second key may follow within this time.
const PAUSE: Duration = Duration::from_millis(900);

/// Keys being pressed for a command, or without one to find who has them.
struct Recording { row: Option<Row>, instead_of: Option<String>, strokes: Vec<String>, _listen: Subscription, _wait: Option<Task<()>> }

/// Something to be agreed to first.
enum Question {
    /// These lose the key; and what else to know.
    Taken { row: Row, keys: Vec<String>, new: String, from: Vec<(String, String)>, warn: Option<&'static str> },
    All { title: SharedString, yes: SharedString, to: Saved, /// The same, without the user's own changes.
        bare: Option<Saved>, changes: Vec<(String, Vec<String>, Vec<String>)> },
    /// Not possible, and why.
    No(SharedString),
}

pub struct Keying { more: Vec<Row>, search: Entity<InputState>, by_key: Option<String>, recording: Option<Recording>, question: Option<Question>, _sub: Subscription }

/// What an id stands for, also when the script or folder is gone.
pub fn name(id: &str, cx: &App) -> SharedString {
    if let Some(r) = keys::rows().into_iter().find(|r| r.id == id) { return r.shown() }
    if let Some(s) = id.strip_prefix("script ") { return s.to_string().into() }
    if let Some(w) = id.strip_prefix("snooze ") { return entries::snooze_row(w).label }
    let _ = cx;
    if id.starts_with("folder ") { t!("Go to a folder").into() } else if id.starts_with("scope ") { t!("Go to an account or group").into() } else { id.to_string().into() }
}

impl Settings {
    fn begin_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keying.is_some() { return }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Search shortcuts, or a time such as “friday 9” to snooze to")));
        let sub = cx.subscribe(&search, |this, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { if let Some(k) = &mut this.keying { k.by_key = None; cx.notify() } });
        self.keying = Some(Keying { more: entries::with_keys(&self.services.store, cx), search, by_key: None, recording: None, question: None, _sub: sub });
    }
    /// Escape, before it closes Settings.
    pub(super) fn stop_asking(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(k) = &mut self.keying else { return false };
        let open = k.question.take().is_some() | k.recording.take().is_some() | k.by_key.take().is_some();
        if open { cx.notify() }
        open
    }

    /// Listens to the keyboard before anything else does, so that no key pressed now does what it usually does.
    fn record(&mut self, row: Option<Row>, instead_of: Option<String>, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let listen = cx.intercept_keystrokes(move |e, _, cx| {
            let Some(me) = me.upgrade() else { return };
            if me.update(cx, |this, cx| this.pressed(&e.keystroke, cx)) { cx.stop_propagation() }
        });
        let Some(k) = &mut self.keying else { return };
        (k.question, k.by_key) = (None, None);
        k.recording = Some(Recording { row, instead_of, strokes: vec![], _listen: listen, _wait: None });
        cx.notify();
    }
    fn pressed(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.keying.as_mut().and_then(|k| k.recording.as_mut()) else { return false };
        let Some(s) = keys::stroke(stroke) else { return true };
        // Escape can only be recorded where it is a usual key, or there would be no way out.
        if s == "escape" && !(r.strokes.is_empty() && r.row.as_ref().is_none_or(|r| keys::usual(r).contains(&s))) { self.stop_asking(cx); return true }
        r.strokes.push(s);
        let wait = if r.strokes.len() < keys::LONGEST { PAUSE } else { Duration::ZERO };
        r._wait = Some(cx.spawn(async move |this, cx| { cx.background_executor().timer(wait).await; let _ = this.update(cx, |this, cx| this.recorded(cx)); }));
        cx.notify();
        true
    }
    fn recorded(&mut self, cx: &mut Context<Self>) {
        let Some(k) = &mut self.keying else { return };
        let Some(r) = k.recording.take() else { return };
        cx.notify();
        let new = r.strokes.join(" ");
        let Some(row) = r.row else { k.by_key = Some(new); return };
        let mut all = keys::of(&row.id);
        if all.contains(&new) { return }
        let warn = match keys::judge(&row, &new) {
            Verdict::No(why) => { k.question = Some(Question::No(t!("{} cannot be used for “{}”. {why}", keys::pretty(&new), row.shown()).into())); return }
            Verdict::Warn(w) => Some(w),
            Verdict::Fine => None,
        };
        // A key of its own that is the beginning of the new one could never be told from it.
        match r.instead_of.and_then(|old| all.iter().position(|a| *a == old)) { Some(i) => all[i] = new.clone(), None => all.push(new.clone()) }
        all.retain(|a| *a == new || !keys::overlap(a, &new));
        let from = keys::others(&row, &new);
        if from.is_empty() && warn.is_none() { self.use_keys(keys::give(&row, all), cx) } else { k.question = Some(Question::Taken { row, keys: all, new, from, warn }) }
    }
    fn use_keys(&mut self, to: Saved, cx: &mut Context<Self>) {
        if let Some(k) = &mut self.keying { k.question = None }
        if let Err(e) = keys::change(to, cx) { self.key_fail(e, cx) }
        cx.notify();
    }
    fn key_fail(&mut self, e: impl ToString, cx: &mut Context<Self>) { if let Some(k) = &mut self.keying { k.question = Some(Question::No(e.to_string().into())) } cx.notify() }
    fn reset_keys(&mut self, row: &Row, cx: &mut Context<Self>) {
        let usual = keys::usual(row);
        let from: Vec<_> = usual.iter().flat_map(|u| keys::others(row, u)).collect();
        if from.is_empty() { return self.use_keys(keys::give(row, usual), cx) }
        let new = from[0].1.clone();
        if let Some(k) = &mut self.keying { k.question = Some(Question::Taken { row: row.clone(), keys: usual, new, from, warn: None }) }
        cx.notify();
    }
    fn ask_all(&mut self, title: String, yes: String, to: Saved, bare: Option<Saved>, cx: &mut Context<Self>) {
        let changes = keys::differences(&to);
        if let Some(k) = &mut self.keying { (k.recording, k.question) = (None, Some(Question::All { title: title.into(), yes: yes.into(), to, bare, changes })) }
        cx.notify();
    }

    fn export_keys(&mut self, cx: &mut Context<Self>) {
        const NAME: &str = "Ugot shortcuts.json";
        let fixed = test_folder().map(|d| d.join(NAME));
        let asked = fixed.is_none().then(|| cx.prompt_for_new_path(&std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Documents"), Some(NAME)));
        cx.spawn(async move |this, cx| {
            let path = match asked { Some(a) => a.await.ok().and_then(|r| r.ok()).flatten(), None => fixed };
            let Some(path) = path else { return };
            let r = crate::files::write(&path, keys::export().as_bytes(), true);
            let _ = this.update(cx, |this, cx| match r { Ok(()) => cx.emit(SettingsEvent::Say(t!("Shortcuts saved").into())), Err(e) => this.key_fail(e, cx) });
        }).detach();
    }
    fn import_keys(&mut self, cx: &mut Context<Self>) {
        let fixed = test_folder().map(|d| d.join("Ugot shortcuts.json"));
        let asked = fixed.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(t!("Read shortcuts").into()) }));
        cx.spawn(async move |this, cx| {
            let path = match asked { Some(a) => a.await.ok().and_then(|r| r.ok()).flatten().and_then(|v| v.into_iter().next()), None => fixed };
            let Some(path) = path else { return };
            let text = match std::fs::metadata(&path) { Ok(m) if m.len() > 1 << 20 => Err(t!("This file is too large to hold shortcuts.").to_string()), _ => std::fs::read_to_string(&path).map_err(|e| e.to_string()) };
            let _ = this.update(cx, |this, cx| match text.and_then(|t| keys::import(&t)) {
                Ok((to, bad)) => this.ask_all(if bad == 0 { t!("The shortcuts in this file").into() } else { t!("The shortcuts in this file. {bad} of its keys cannot be used here and are left out") }, t!("Use these").into(), to, None, cx),
                Err(e) => this.key_fail(e, cx),
            });
        }).detach();
    }

    pub(super) fn keys_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.begin_keys(window, cx);
        let c = cx.theme().colors;
        let now = keys::saved();
        let Some(k) = &self.keying else { return div() };
        let shown = |keys: &[String]| if keys.is_empty() { t!("none||no keys").to_string() } else { keys.iter().map(|k| keys::pretty(k)).collect::<Vec<_>>().join(", ") };
        let muted = |t: String| div().text_color(c.muted_foreground).child(t);
        let boxed = || v_flex().px_3().py_2().gap_2().rounded_md().border_1().border_color(c.warning.opacity(0.5)).bg(c.warning.opacity(0.12));
        let cancel = |cx: &mut Context<Self>| Button::new("keys-cancel").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| { this.stop_asking(cx); }));

        // ---- the sets
        let own = now.own.len();
        let sets = h_flex().flex_wrap().gap_2().children(SETS.iter().map(|s| {
            let to = Saved { set: s.name.into(), own: now.own.clone() };
            Button::new(SharedString::from(format!("set-{}", s.label))).small().label(s.label).selected(now.set == s.name).on_click(cx.listener(move |this, _, _, cx| if keys::saved().set != s.name {
                this.ask_all(t!("With the keys of {}", s.label), t!("Use {}", s.label), to.clone(), (own > 0).then(|| Saved { set: s.name.into(), ..Default::default() }), cx)
            }))
        }));
        let files = h_flex().gap_1().child(muted(keys::set(&now.set).about.into()).flex_1().min_w_0())
            .child(Button::new("keys-import").small().ghost().label(t!("Import…")).on_click(cx.listener(|this, _, _, cx| this.import_keys(cx))))
            .child(Button::new("keys-export").small().ghost().label(t!("Export…")).on_click(cx.listener(|this, _, _, cx| this.export_keys(cx))));
        let whole = if let Some(Question::All { title, yes, to, bare, changes }) = &k.question {
            let (to, bare) = (to.clone(), bare.clone());
            Some(boxed().child(div().font_weight(FontWeight::MEDIUM).child(format!("{title}{}{}", t!(", "), if changes.is_empty() { t!("nothing changes").to_string() } else { n!(changes.len(), "one command changes:", "{n} commands change:") })))
                .when(bare.is_some(), |d| d.child(muted(n!(own, "The key you changed yourself stays as it is.", "The {n} commands you changed yourself stay as they are."))))
                .child(h_flex().flex_wrap().gap_2().child(Button::new("keys-use").small().primary().label(yes.clone()).on_click(cx.listener(move |this, _, _, cx| this.use_keys(to.clone(), cx))))
                    .when_some(bare, |d, b| d.child(Button::new("keys-use-bare").small().label(t!("Drop my changes too")).on_click(cx.listener(move |this, _, _, cx| this.use_keys(b.clone(), cx))))).child(cancel(cx)))
                .child(v_flex().id("key-changes").max_h(px(240.)).overflow_y_scroll().children(changes.iter().map(|(id, from, then)| h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(self.key_name(id, cx))).child(muted(shown(from))).child(Icon::new(IconName::ChevronRight).xsmall()).child(shown(then))))))
        } else { None };

        // ---- what to show
        let typed = k.search.read(cx).value().trim().to_lowercase();
        let mut rows = keys::rows();
        rows.extend(k.more.iter().cloned());
        // With a key, but gone, or a time the user chose.
        for id in now.own.keys() { if !rows.iter().any(|r| r.id == *id) { rows.push(if let Some(w) = id.strip_prefix("snooze ") { entries::snooze_row(w) } else { Row::entry(id.clone(), t!("No longer there"), name(id, cx)) }) } }
        if crate::when::parse(&typed, now_ms()).is_some() && !rows.iter().any(|r| r.id == format!("snooze {typed}")) { rows.push(entries::snooze_row(&typed)) }
        if let Some(b) = &k.by_key { rows.retain(|r| keys::of(&r.id).iter().any(|k| keys::overlap(k, b))) }
        else if !typed.is_empty() { rows.retain(|r| { let all = format!("{} {} {} {}", r.shown(), r.words, r.group, keys::of(&r.id).iter().map(|k| keys::pretty(k)).collect::<Vec<_>>().join(" ")).to_lowercase(); typed.split_whitespace().all(|w| all.contains(w)) }) }
        // One heading for each group, where it first appears.
        let mut groups: Vec<SharedString> = vec![];
        for r in &rows { if !groups.contains(&r.group) { groups.push(r.group.clone()) } }

        let finding = k.recording.as_ref().is_some_and(|r| r.row.is_none());
        let by = if finding { t!("Press a key…").to_string() } else if let Some(b) = &k.by_key { t!("With {}", keys::pretty(b)) } else { t!("Find by key").into() };
        let find = h_flex().flex_wrap().gap_2().child(div().flex_1().min_w(px(140.)).child(Input::new(&k.search).small().cleanable(true).aria_label(t!("Search shortcuts"))))
            .child(Button::new("find-by-key").small().label(by).selected(finding || k.by_key.is_some()).on_click(cx.listener(|this, _, _, cx| if !this.stop_asking(cx) { this.record(None, None, cx) })))
            .when(own > 0, |d| d.child(Button::new("reset-keys").small().ghost().label(t!("Reset all")).on_click(cx.listener(|this, _, _, cx| { let set = keys::saved().set; this.ask_all(t!("Without your own changes").into(), t!("Reset them").into(), Saved { set, ..Default::default() }, None, cx) }))));

        let mut list = v_flex().gap(px(1.));
        if rows.is_empty() { list = list.child(muted(t!("Nothing has this key or name.").into())) }
        for g in groups {
            list = list.child(div().pt_3().pb_1().font_weight(FontWeight::MEDIUM).child(ugot_core::lang::any(&g)));
            for r in rows.iter().filter(|r| r.group == g) { list = list.child(self.key_line(r, now.own.contains_key(&r.id), cx)) }
        }
        v_flex().gap_4()
            .child(v_flex().gap_2().child(sets).child(files).children(whole))
            .child(v_flex().gap_1().child(find).child(muted(if cfg!(target_os = "macos") { t!("Click a key to change it, + to add one. Without ⌘ or ⌃ they work in the list and the open mail only.") } else { t!("Click a key to change it, + to add one. Without Ctrl they work in the list and the open mail only.") }.into()).text_xs()))
            .child(list)
    }

    /// Below the list and not in it, so that it is seen wherever the list was scrolled to.
    pub(super) fn key_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        let c = cx.theme().colors;
        let frame = |color: Hsla| v_flex().flex_none().px_6().py_3().gap_2().border_t_1().border_color(color.opacity(0.5)).bg(color.opacity(0.12));
        let cancel = |label: &'static str, cx: &mut Context<Self>| Button::new("keys-cancel").small().ghost().label(label).on_click(cx.listener(|this, _, _, cx| { this.stop_asking(cx); }));
        match self.keying.as_ref()?.question.as_ref()? {
            Question::No(why) => Some(frame(c.danger).child(why.clone()).child(h_flex().child(cancel("OK", cx)))),
            Question::Taken { row, keys, new, from, warn } => {
                let mut says: Vec<String> = from.iter().map(|(id, k)| { let (k, name) = (keys::pretty(k), self.key_name(id, cx)); if k.len() > keys::pretty(new).len() { t!("{k} begins with it and does “{name}”.") } else { t!("{k} already does “{name}”.") } }).collect();
                if says.len() > 3 { let more = says.len() - 2; says.truncate(2); says.push(t!("So do {more} more.")) }
                says.extend(warn.map(|w| w.to_string()));
                let (row, keys) = (row.clone(), keys.clone());
                Some(frame(c.warning).child(div().font_weight(FontWeight::MEDIUM).child(t!("{} for “{}”", keys::pretty(new), row.shown()))).children(says)
                    .child(h_flex().gap_2().child(Button::new("keys-replace").small().primary().label(if from.is_empty() { t!("Use it anyway") } else { t!("Replace") }).on_click(cx.listener(move |this, _, _, cx| this.use_keys(keys::give(&row, keys.clone()), cx)))).child(cancel(t!("Cancel"), cx))))
            }
            _ => None,
        }
    }

    fn key_name(&self, id: &str, cx: &App) -> SharedString { self.keying.as_ref().and_then(|k| k.more.iter().find(|r| r.id == id)).map_or_else(|| name(id, cx), |r| r.shown()) }

    fn key_line(&self, r: &Row, changed: bool, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let Some(k) = &self.keying else { return div() };
        let id = |what: &str| SharedString::from(format!("{what}-{}", r.id));
        let recording = k.recording.as_ref().filter(|x| x.row.as_ref().is_some_and(|x| x.id == r.id));
        let pressing = |x: &Recording| div().flex_none().px_2().rounded_md().border_1().border_color(c.primary).text_xs().line_height(px(20.)).child(if x.strokes.is_empty() { t!("Press keys, esc to cancel").to_string() } else { format!("{} …", keys::pretty(&x.strokes.join(" "))) });
        // Backspace, Del, # and Ctrl+Backspace leave no room for a name beside them.
        let mut line = h_flex().min_h(px(30.)).py(px(3.)).flex_wrap().justify_end().gap_1().child(div().flex_1().min_w(px(80.)).truncate().child(r.shown()));
        for key in keys::of(&r.id) {
            if let Some(x) = recording.filter(|x| x.instead_of.as_ref() == Some(&key)) { line = line.child(pressing(x)); continue }
            let (row, old, shown) = (r.clone(), key.clone(), keys::pretty(&key));
            let (gone, rest) = (r.clone(), key.clone());
            line = line.child(h_flex().flex_none().h(px(22.)).rounded_md().border_1().border_color(c.border).bg(c.muted).text_xs()
                .child(div().id(id(&format!("key-{key}"))).role(gpui_kit::Role::Button).aria_label(t!("Change {shown} for {}", r.shown())).px_2().cursor_pointer().hover(|s| s.text_color(c.primary)).child(shown.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.record(Some(row.clone()), Some(old.clone()), cx))).test_support())
                .child(div().id(id(&format!("off-{key}"))).role(gpui_kit::Role::Button).aria_label(t!("Remove {shown} from {}", r.shown())).pr_1().cursor_pointer().text_color(c.muted_foreground).hover(|s| s.text_color(c.danger)).child(Icon::new(IconName::X).size(px(11.)))
                    .on_click(cx.listener(move |this, _, _, cx| { let keys = keys::of(&gone.id).into_iter().filter(|k| *k != rest).collect(); this.use_keys(keys::give(&gone, keys), cx) })).test_support()));
        }
        if let Some(x) = recording.filter(|x| x.instead_of.is_none()) { line = line.child(pressing(x)) }
        let (add, back) = (r.clone(), r.clone());
        line = line.child(Button::new(id("add")).xsmall().ghost().icon(IconName::Plus).accessibility_label(t!("Add a key for {}", r.shown())).tooltip(t!("Add a key")).on_click(cx.listener(move |this, _, _, cx| this.record(Some(add.clone()), None, cx))))
            .when(changed, |d| d.child(Button::new(id("reset")).xsmall().ghost().label(t!("Reset")).accessibility_label(t!("Reset {}", r.shown())).on_click(cx.listener(move |this, _, _, cx| this.reset_keys(&back, cx)))));
        v_flex().border_b_1().border_color(c.border.opacity(0.5)).child(line)
    }
}

/// Tests have no one to answer a file dialog.
fn test_folder() -> Option<std::path::PathBuf> { std::env::var_os("UGOT_TEST_SAVE").filter(|_| cfg!(feature = "driver")).map(Into::into) }
