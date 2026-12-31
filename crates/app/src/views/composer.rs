//! Writing a message. Whatever is typed is saved as a draft along the way; only
//! the Send button or its shortcut puts anything in the outbox.

use crate::format;
use ugot_ai::{Assistant, Chunk};
use ugot_core::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use super::clock::{self, Theirs};
use super::recipients::Recipients;
use super::snippets::Offer;
use crate::commands::{key_label, Cmd};
use crate::when;
use crate::zones::Zone;
use crate::marks::{self, Edit};
use ugot_mail::rich::{self, Line, Look};
use gpui_kit::component::input::{Input, InputEvent, InputState, TextDecoration, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::Duration;

/// Mail servers commonly refuse more, counting the third that encoding adds.
const MAX_ATTACHED: usize = 18 * 1_048_576;

/// Name and address, for choosing whom a message is from.
fn caption(a: &Account) -> String { if a.label.is_empty() { a.email.clone() } else { format!("{}  ·  {}", a.label, a.email) } }

actions!(composer, [SendNow, SendArchive, Leave, Bold, Italic, MakeLink, Bullets, Numbers, QuoteLines, NewLine]);

/// What it does, its keys, where they work, and how to bind others.
pub type Key = (&'static str, &'static str, &'static str, fn(&'static str, &'static str) -> KeyBinding);
macro_rules! key { ($what:literal, $keys:literal, $place:literal, $action:expr) => { ($what, $keys, $place, |k, c| KeyBinding::new(k, $action, Some(c))) } }
/// Every key of the composer. cmd-k alone is the palette, everywhere.
pub const KEYS: &[Key] = &[
    key!("Send", "cmd-enter", "Composer", SendNow), key!("Send and archive", "cmd-shift-enter", "Composer", SendArchive), key!("Save and close", "escape", "Composer", Leave),
    key!("Bold", "cmd-b", "Composer > Input", Bold), key!("Italic", "cmd-i", "Composer > Input", Italic), key!("Link", "cmd-shift-k", "Composer > Input", MakeLink),
    key!("Bullets", "cmd-shift-8", "Composer > Input", Bullets), key!("Numbers", "cmd-shift-7", "Composer > Input", Numbers), key!("Quote", "cmd-shift-9", "Composer > Input", QuoteLines),
    key!("Continue a list, or insert the snippet", "enter", "ComposerBody > Input", NewLine),
    // Only while snippets are offered; otherwise these do what they always do.
    key!("Insert the snippet", "tab", "ComposerBody > Input", super::snippets::Take), key!("Previous snippet", "up", "ComposerBody > Input", super::snippets::Up), key!("Next snippet", "down", "ComposerBody > Input", super::snippets::Down),
];
pub fn bind(cx: &mut App) { cx.bind_keys(KEYS.iter().map(|k| k.3(k.1, k.2))) }

fn send_tip() -> String {
    let (now, archive) = (crate::keys::label("composer::SendNow"), crate::keys::label("composer::SendArchive"));
    [now, if archive.is_empty() { archive } else { t!("{archive} also archives the conversation") }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

pub enum ComposerEvent { Queued { id: i64, send_at: i64, later: bool,
    /// The conversation that is done with this answer.
    archive: Option<i64> }, Closed { saved: bool }, /// Needs a list to choose from, which the window has.
    Ask(Cmd) }

pub struct Composer {
    store: Store,
    accounts: Vec<Account>,
    draft: Draft,
    to: Entity<Recipients>,
    cc: Entity<Recipients>,
    bcc: Entity<Recipients>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    copies: bool,
    /// The message answered or forwarded.
    source: Option<Message>,
    quote_open: bool,
    /// The original while the user changes it.
    quote: Option<(Entity<TextareaState>, Subscription)>,
    /// Asked before sending, with how it was to be sent.
    doubt: Option<(SharedString, Option<i64>, bool)>,
    error: Option<SharedString>,
    edited: bool,
    autosave: Option<Task<()>>,
    assistant: Option<Assistant>,
    wish: Entity<InputState>,
    /// What the text was before the model wrote, to go back to.
    before: Option<SharedString>,
    /// As typed, to count from when it is sent later, and what it is now.
    remind: Option<String>,
    theirs: Vec<Theirs>,
    pub(super) offer: Offer,
    _tick: Task<()>,
    writing: Option<Task<()>>,
    _subs: Vec<Subscription>,
}
impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(draft: Draft, store: Store, accounts: Vec<Account>, assistant: Option<Assistant>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut line = |value: String, hint: &'static str, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value));
        let subject = line(draft.subject.clone(), t!("Subject"), cx);
        let wish = line(String::new(), if draft.mode == ReplyMode::Reply { t!("Tell AI what to reply, or how to change your text") } else { t!("Tell AI what to write, or how to change your text") }, cx);
        let body = cx.new(|cx| TextareaState::new(window, cx).placeholder(t!("Write your message")).default_value(draft.body.clone()));
        let mut subs = vec![];
        let [to, cc, bcc] = [(t!("To"), &draft.to), (t!("Cc"), &draft.cc), (t!("Bcc"), &draft.bcc)].map(|(label, v)| cx.new(|cx| Recipients::new(label, v, store.clone(), window, cx)));
        for f in [&to, &cc, &bcc] { subs.push(cx.subscribe(f, |this, _, _: &super::recipients::Changed, cx| { this.look_up_clocks(cx); this.changed(cx) })) }
        subs.push(cx.subscribe(&subject, |this, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { this.changed(cx) }));
        subs.push(cx.subscribe(&body, |this, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { this.dress(cx); this.offer_snippets(cx); this.changed(cx) }));
        subs.push(cx.subscribe_in(&wish, window, |this, _, e: &InputEvent, window, cx| if matches!(e, InputEvent::PressEnter { .. }) { this.write(window, cx) }));
        if draft.to.is_empty() { to.update(cx, |s, cx| s.focus(window, cx)) } else { body.update(cx, |s, cx| s.focus(window, cx)) }
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            if this.update(cx, |this: &mut Self, cx| if !this.theirs.is_empty() { this.look_up_clocks(cx); cx.notify() }).is_err() { break }
        });
        let copies = !draft.cc.is_empty() || !draft.bcc.is_empty();
        let source = draft.source_id.and_then(|id| store.message(id).ok().flatten());
        let mut this = Self { store, accounts, draft, to, cc, bcc, subject, body, copies, source, quote_open: false, quote: None, doubt: None, error: None, edited: false, autosave: None, assistant, wish, before: None, writing: None, remind: None, theirs: vec![], offer: Offer::default(), _tick: tick, _subs: subs };
        this.dress(cx);
        this.look_up_clocks(cx);
        this
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        (self.edited, self.error, self.doubt) = (true, None, None);
        // Edited by the user it is theirs, and an AI app may no longer overwrite it.
        if self.draft.author == Author::Mcp { self.draft.author = Author::You }
        self.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        }));
        cx.notify();
    }

    /// Shows the marks in the text as what they will be.
    fn dress(&mut self, cx: &mut Context<Self>) {
        let c = cx.theme().colors;
        self.body.update(cx, |s, cx| {
            let looks = rich::looks(&s.value()).into_iter().map(|(r, l)| TextDecoration::new(r, match l {
                Look::Bold => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
                Look::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
                Look::Link => HighlightStyle { color: Some(c.link), underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }), ..Default::default() },
                Look::Quote => HighlightStyle { color: Some(c.muted_foreground), ..Default::default() },
                Look::Mark => HighlightStyle { color: Some(c.muted_foreground.opacity(0.6)), ..Default::default() },
            })).collect();
            s.set_decorations(looks, cx)
        });
    }
    /// `make` gets the text and the selection.
    fn format(&mut self, make: impl FnOnce(&str, std::ops::Range<usize>, Option<String>) -> Option<Edit>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let clip = cx.read_from_clipboard().and_then(|c| c.text());
        let (text, sel) = { let b = self.body.read(cx); (b.value(), b.selected_range()) };
        let Some(e) = make(&text, sel, clip) else { return false };
        self.body.update(cx, |s, cx| {
            s.set_selected_range(e.range, cx);
            s.replace(e.with, window, cx);
            s.set_selected_range(e.select, cx);
            s.focus(window, cx);
        });
        self.dress(cx);
        self.changed(cx);
        true
    }
    /// Formatting is for the text only, not for a subject being typed.
    fn key(&mut self, make: impl FnOnce(&str, std::ops::Range<usize>, Option<String>) -> Option<Edit>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.body.read(cx).focus_handle(cx).is_focused(window) || !self.format(make, window, cx) { cx.propagate() }
    }

    fn doubts(&self) -> Option<String> {
        if let Some(p) = crate::snippets::unfilled(&self.draft.body).or_else(|| crate::snippets::unfilled(&self.draft.subject)) { return Some(t!("{{{p}}} is not filled in yet.")) }
        self.other_doubts().map(Into::into)
    }
    fn other_doubts(&self) -> Option<&'static str> {
        let files = !self.draft.attachments.is_empty() || self.draft.mode == ReplyMode::Forward && self.source.as_ref().is_some_and(|m| !m.attachments.is_empty());
        match (self.draft.subject.trim().is_empty(), !files && marks::promises_file(&self.draft.body)) {
            (true, true) => Some(t!("There is no subject, and the text mentions an attachment but there is none.")),
            (true, _) => Some(t!("There is no subject.")),
            (_, true) => Some(t!("The text mentions an attachment, but there is none.")),
            _ => None,
        }
    }

    fn edit_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.source else { return };
        let text = self.draft.quote.clone().filter(|q| !q.is_empty()).unwrap_or_else(|| m.text.trim().to_string());
        let input = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe(&input, |this, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { this.changed(cx) });
        (self.quote, self.quote_open) = (Some((input, sub)), true);
        self.changed(cx);
    }
    fn set_quote(&mut self, q: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        (self.quote, self.quote_open, self.draft.quote) = (None, false, q);
        // The field that had the keyboard may be gone.
        self.body.update(cx, |s, cx| s.focus(window, cx));
        self.changed(cx);
    }

    /// The original below the answer, folded until asked for.
    fn original(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (m, c, forward) = (self.source.as_ref()?, cx.theme().colors, self.draft.mode == ReplyMode::Forward);
        let row = || h_flex().flex_none().gap_1().text_xs().text_color(c.muted_foreground);
        // Sent from another account nothing of it is there to add.
        if m.account_id != self.draft.account_id {
            let from = self.accounts.iter().find(|a| a.id == m.account_id).map_or(t!("the account it is in"), |a| a.title());
            return Some(row().py_1().child(if forward { t!("Can only be forwarded from {from}.") } else { t!("The original is not added, because it is in {from}.") }));
        }
        if !forward && self.quote.is_none() && self.draft.quote.as_deref() == Some("") {
            return Some(row().child(t!("The original is left out.")).child(Button::new("quote-back").ghost().xsmall().label(t!("Put back")).on_click(cx.listener(|this, _, window, cx| this.set_quote(None, window, cx)))));
        }
        let changed = self.quote.is_some() || self.draft.quote.is_some();
        let head = ugot_mail::quote_head(m, self.draft.mode);
        let first = if forward { t!("Forwarded message from {}", crate::who::clean(m.from.display())) } else { crate::who::clean(&head) };
        let text = self.draft.quote.clone().unwrap_or_else(|| m.text.trim().to_string());
        // Open, it gives way in a low window, as the text above it does.
        Some(v_flex().map(|d| if self.quote_open { d.flex_initial().min_h(px(76.)) } else { d.flex_none() })
            .child(row().child(h_flex().id("quote").flex_1().min_w_0().gap_1().cursor_pointer().role(gpui_kit::Role::Button).aria_label(t!("Original message"))
                    .child(Icon::new(if self.quote_open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall()).child(div().min_w_0().truncate().child(first))
                    .on_click(cx.listener(|this, _, _, cx| { this.quote_open = !this.quote_open; cx.notify() })))
                .when(self.quote.is_none(), |d| d.child(Button::new("quote-edit").ghost().xsmall().label(t!("Edit")).tooltip(t!("As plain text: its formatting and pictures are lost")).on_click(cx.listener(|this, _, window, cx| this.edit_quote(window, cx)))))
                .when(changed, |d| d.child(Button::new("quote-reset").ghost().xsmall().label(t!("As it came")).on_click(cx.listener(|this, _, window, cx| this.set_quote(None, window, cx)))))
                .when(!forward, |d| d.child(Button::new("quote-remove").ghost().xsmall().label(t!("Remove")).tooltip(t!("Send without the original")).on_click(cx.listener(|this, _, window, cx| this.set_quote(Some(String::new()), window, cx))))))
            .when(self.quote_open, |d| d.child(div().id("quote-text").mt_1().pl_3().border_l_2().border_color(c.border).min_h_0().max_h(px(150.)).text_color(c.muted_foreground).map(|d| match &self.quote {
                Some((q, _)) => d.h(px(150.)).child(Textarea::new(q).appearance(false).h(relative(1.)).aria_label(t!("Original message text"))),
                None => d.overflow_y_scroll().when(forward, |d| d.child(head).child(div().h_2())).child(text),
            }))))
    }

    fn read(&mut self, cx: &App) {
        self.draft.to = self.to.read(cx).emails(cx);
        self.draft.cc = self.cc.read(cx).emails(cx);
        self.draft.bcc = self.bcc.read(cx).emails(cx);
        if let Some((q, _)) = &self.quote { self.draft.quote = Some(q.read(cx).value().to_string()) }
        self.draft.subject = self.subject.read(cx).value().to_string();
        self.draft.body = self.body.read(cx).value().to_string();
    }

    /// Saved when it is closed, although nobody has typed.
    pub fn keep(&mut self) { self.edited = true }
    /// Keep what was typed. Something merely opened leaves no draft behind.
    pub fn save(&mut self, cx: &mut Context<Self>) -> bool {
        self.autosave = None;
        self.read(cx);
        // Closed while the model still writes, half of its text must not replace what the user had.
        if let Some(b) = self.before.as_ref().filter(|b| self.writing.is_some() && !b.trim().is_empty()) { self.draft.body = b.to_string() }
        let d = &self.draft;
        let blank = d.body.trim().is_empty() && d.attachments.is_empty() && d.source_id.is_none() && d.to.is_empty() && d.subject.trim().is_empty();
        if !self.edited || blank { return false }
        match self.store.save_draft(&self.draft) {
            Ok(id) => { self.draft.id = id; true }
            Err(e) => { self.error = Some(e.to_string().into()); cx.notify(); false }
        }
    }

    fn send(&mut self, at: Option<i64>, archive: bool, cx: &mut Context<Self>) {
        // Half a sentence from a model is not something to send by accident.
        if self.writing.is_some() { self.error = Some(t!("Wait until the text is finished, or stop it").into()); return cx.notify() }
        self.autosave = None;
        self.read(cx);
        // Asked once: sending again means it.
        if let Some(why) = self.doubts().filter(|_| self.doubt.take().is_none()) { self.doubt = Some((why.into(), at, archive)); return cx.notify() }
        let send_at = at.unwrap_or_else(|| now_ms() + super::later::undo_seconds(&self.store) as i64 * 1000);
        // "In 3 days" counts from when it leaves.
        if let (Some(at), Some(typed)) = (at, &self.remind) { if let Some(w) = when::find(typed, at, None, when::EARLY).first() { self.draft.remind_at = Some(w.at) } }
        if self.draft.remind_at.is_some_and(|r| r <= send_at) { self.error = Some(t!("The reminder is before the message is sent. Choose a later one, or take it off").into()); return cx.notify() }
        match if at.is_some() { self.store.schedule(&self.draft, send_at) } else { self.store.enqueue(&self.draft, send_at) } {
            Ok(id) => {
                let archive = self.draft.source_id.filter(|_| archive).and_then(|m| self.store.message(m).ok().flatten()).map(|m| m.thread_id);
                cx.emit(ComposerEvent::Queued { id, send_at, later: at.is_some(), archive })
            }
            Err(e) => { self.error = Some(e.to_string().into()); cx.notify() }
        }
    }

    #[cfg(test)]
    pub fn send_for_test(&mut self, cx: &mut Context<Self>) { self.send(None, false, cx) }
    #[cfg(test)]
    pub fn draft_for_test(&self) -> &Draft { &self.draft }
    pub fn send_at(&mut self, at: i64, cx: &mut Context<Self>) { self.send(Some(at), false, cx) }
    pub fn remind_at(&mut self, at: Option<i64>, typed: &str, cx: &mut Context<Self>) {
        self.draft.remind_at = at;
        self.remind = at.map(|_| typed.to_string());
        self.changed(cx)
    }
    /// The first recipient whose clock is known.
    pub fn their_zone(&self) -> Option<(String, Zone)> { self.theirs.first().map(|t| (t.names[0].clone(), t.zone.clone())) }
    fn look_up_clocks(&mut self, cx: &mut Context<Self>) {
        let all: Vec<Address> = [&self.to, &self.cc].into_iter().flat_map(|f| f.read(cx).emails(cx)).take(50).map(|e| Address::new("", e)).collect();
        let named = self.store.names_of(&all.into_iter().map(|a| a.email).collect::<Vec<_>>()).unwrap_or_default();
        self.theirs = clock::theirs(&self.store, &named, now_ms());
    }
    fn reminder_line(&self, now: i64, cx: &mut Context<Self>) -> Option<Div> {
        let at = self.draft.remind_at?;
        let c = cx.theme().colors;
        let text = match &self.remind { Some(t) if t.starts_with("in ") && ugot_core::lang::is_english() => t!("You will be reminded {} if nobody replies", t), _ => t!("You will be reminded {} if nobody replies", format::future_date(at, now)) };
        Some(h_flex().mx_6().mb_2().gap_2().text_xs().text_color(c.muted_foreground).child(Icon::new(IconName::Bell).xsmall().flex_none()).child(div().min_w_0().child(text))
            .child(Button::new("no-reminder").ghost().xsmall().icon(IconName::X).tooltip(t!("No reminder")).on_click(cx.listener(|this, _, _, cx| this.remind_at(None, "", cx)))))
    }
    /// Puts a snippet where the cursor is, or in place of what called for it.
    pub fn insert_snippet(&mut self, s: &crate::snippets::Snippet, instead: Option<std::ops::Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        self.read(cx);
        let to = self.draft.to.first().and_then(|e| self.store.names_of(std::slice::from_ref(e)).ok()?.pop());
        let mine = self.accounts.iter().find(|a| a.id == self.draft.account_id).map(|a| a.name.clone()).unwrap_or_default();
        let filled = s.fill(to.as_ref().map_or("", |a| &a.name), &mine);
        if !filled.subject.is_empty() && self.draft.subject.trim().is_empty() { self.subject.update(cx, |f, cx| f.set_value(filled.subject.clone(), window, cx)) }
        if !s.cc.is_empty() { self.cc.update(cx, |f, cx| f.add_all(&s.cc, cx)); self.copies = true }
        self.format(move |_, sel, _| { let r = instead.unwrap_or(sel); let at = r.start; Some(Edit { range: r, with: filled.body, select: at + filled.select.start..at + filled.select.end }) }, window, cx);
    }
    /// Lines of their own where the cursor is, which stands behind them then.
    pub(super) fn put(&mut self, lines: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.format(|t, sel, _| {
            let gap = |full: bool, at: bool| if !full || at { "" } else { "\n" };
            let (before, after) = (&t[..sel.start], &t[sel.end..]);
            let with = format!("{}{lines}{}", gap(!before.is_empty(), before.ends_with('\n')), gap(true, after.starts_with('\n') && after.len() > 1));
            let end = sel.start + with.len();
            Some(Edit { range: sel, with, select: end..end })
        }, window, cx);
        self.back_to_text(window, cx)
    }
    pub(super) fn back_to_text(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.body.update(cx, |b, cx| b.focus(window, cx)) }
    /// Those with another clock than the user, by name.
    pub(super) fn far(&self) -> Vec<(String, Zone)> { self.theirs.iter().map(|t| (t.names.join(", "), t.zone.clone())).collect() }
    pub(super) fn body_and_cursor(&self, cx: &App) -> (SharedString, std::ops::Range<usize>) { let b = self.body.read(cx); (b.value(), b.selected_range()) }
    pub(super) fn store(&self) -> &Store { &self.store }
    pub fn focus_body(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.body.update(cx, |s, cx| s.focus(window, cx)) }
    /// Typing replaces it, any other key keeps it.
    pub fn select_body(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.body.update(cx, |s, cx| { let n = s.value().len(); s.set_selected_range(0..n, cx); s.focus(window, cx) }) }

    /// The model fills the text box and nothing else: recipients, subject and
    /// sending stay with the user.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ai) = self.assistant.clone() else { return };
        let (wish, text) = (self.wish.read(cx).value().trim().to_string(), self.body.read(cx).value());
        let thread = self.draft.source_id.filter(|_| self.draft.mode == ReplyMode::Reply).and_then(|id| self.store.message(id).ok().flatten()).map(|m| m.thread_id);
        let mut reply = match thread {
            Some(t) if text.trim().is_empty() => ai.draft_reply(t, wish),
            _ if wish.is_empty() => { self.error = Some(t!("Say what to write or change").into()); return cx.notify() }
            _ if text.trim().is_empty() => ai.rewrite(String::new(), format!("There is no text yet. Write the body of an email: {wish}")),
            _ => ai.rewrite(text.to_string(), wish),
        };
        (self.before, self.error) = (Some(text), None);
        self.writing = Some(cx.spawn_in(window, async move |this, cx| {
            let mut out = String::new();
            while let Some(chunk) = reply.next().await {
                let ok = this.update_in(cx, |this, window, cx| match chunk {
                    Ok(Chunk::Text(t)) => { out.push_str(&t); this.edited = true; this.set_body(out.trim_start().to_string(), window, cx); true }
                    Ok(_) => true,
                    // Cut short, but what is there is worth keeping; Undo still takes it back.
                    Err(e @ ugot_ai::Error::Truncated) => { this.writing = None; this.changed(cx); this.error = Some(e.to_string().into()); cx.notify(); false }
                    Err(e) => { this.restore(window, cx); this.error = Some(e.to_string().into()); cx.notify(); false }
                });
                if !ok.unwrap_or(false) { return }
            }
            let _ = this.update_in(cx, |this, window, cx| { this.writing = None; this.wish.update(cx, |s, cx| s.set_value("", window, cx)); this.changed(cx) });
        }));
        cx.notify();
    }
    fn set_body(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) { self.body.update(cx, |s, cx| s.set_value(text, window, cx)); self.dress(cx) }
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = None;
        if let Some(t) = self.before.take() { self.set_body(t.to_string(), window, cx) }
        self.changed(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.offer.close() { return cx.notify() }
        // An older error must not hold the window open; only failing to save may.
        self.error = None;
        let saved = self.save(cx);
        if self.error.is_none() { cx.emit(ComposerEvent::Closed { saved }) }
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.autosave = None;
        if self.draft.id != 0 { let _ = self.store.delete_draft(self.draft.id); }
        cx.emit(ComposerEvent::Closed { saved: false });
    }

    fn attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let room = MAX_ATTACHED.saturating_sub(self.draft.attachments.iter().map(|a| a.data.len()).sum());
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move {
                let (mut files, mut left) = (vec![], room as u64);
                for p in paths {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                    let meta = std::fs::metadata(&p).map_err(|e| format!("{name}: {e}"))?;
                    if meta.is_dir() { return Err(t!("{name} is a folder. Compress it first.")) }
                    if meta.len() > left { return Err(t!("{name} is too big. Most mail servers refuse messages over 25 MB.")) }
                    let data = std::fs::read(&p).map_err(|e| format!("{name}: {e}"))?;
                    left = left.saturating_sub(data.len() as u64);
                    files.push(OutgoingFile { mime: mime(&name).into(), filename: name, data });
                }
                Ok(files)
            }).await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(f) => { this.draft.attachments.extend(f); this.changed(cx) }
                Err(e) => { this.error = Some(e.into()); cx.notify() }
            });
        }).detach();
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| if let Ok(Ok(Some(paths))) = chosen.await { let _ = this.update(cx, |this, cx| this.attach(paths, cx)); }).detach();
    }
}

fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "heic" => "image/heic",
        "txt" | "md" | "log" => "text/plain", "csv" => "text/csv", "html" => "text/html", "zip" => "application/zip", "json" => "application/json",
        "doc" => "application/msword", "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel", "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint", "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "mp3" => "audio/mpeg", "mp4" => "video/mp4", "mov" => "video/quicktime", "ics" => "text/calendar",
        _ => "application/octet-stream",
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let title = match self.draft.mode { ReplyMode::New => t!("New message"), ReplyMode::Reply => t!("Reply"), ReplyMode::Forward => t!("Forward") };
        let from = self.accounts.iter().find(|a| a.id == self.draft.account_id).map_or(t!("Choose an account").to_string(), caption);
        let line = |label: &'static str, el: AnyElement| h_flex().flex_none().min_h(px(38.)).gap_2().border_b_1().border_color(c.border)
            .child(div().w(px(52.)).flex_none().text_color(c.muted_foreground).child(label)).child(div().flex_1().min_w_0().child(el));
        let (senders, accounts, now) = (cx.weak_entity(), self.accounts.clone(), now_ms());
        let (original, clocks, offered, reminder) = (self.original(cx), clock::line(&self.theirs, now, cx), self.offered(cx), self.reminder_line(now, cx));
        let root = super::snippets::keys(v_flex(), cx);
        let shape = |id: &'static str, icon: IconName, tip: &'static str, key: &str, make: fn(&str, std::ops::Range<usize>, Option<String>) -> Option<Edit>| Button::new(id).ghost().xsmall().icon(icon).tooltip(crate::keys::tip(tip, key)).accessibility_label(tip)
            .on_click(cx.listener(move |this, _, window, cx| { this.format(make, window, cx); }));

        root.size_full().key_context("Composer")
            .on_action(cx.listener(|this, _: &SendNow, _, cx| this.send(None, false, cx)))
            .on_action(cx.listener(|this, _: &SendArchive, _, cx| this.send(None, true, cx)))
            .on_action(cx.listener(|this, _: &Leave, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &Bold, window, cx| this.key(|t, s, _| Some(marks::wrap(t, s, "**")), window, cx)))
            .on_action(cx.listener(|this, _: &Italic, window, cx| this.key(|t, s, _| Some(marks::wrap(t, s, "_")), window, cx)))
            .on_action(cx.listener(|this, _: &MakeLink, window, cx| this.key(|t, s, c| Some(marks::link(t, s, c.as_deref())), window, cx)))
            .on_action(cx.listener(|this, _: &Bullets, window, cx| this.key(|t, s, _| Some(marks::lines(t, s, Line::Bullet)), window, cx)))
            .on_action(cx.listener(|this, _: &Numbers, window, cx| this.key(|t, s, _| Some(marks::lines(t, s, Line::Number(1))), window, cx)))
            .on_action(cx.listener(|this, _: &QuoteLines, window, cx| this.key(|t, s, _| Some(marks::lines(t, s, Line::Quote)), window, cx)))
            .on_action(cx.listener(|this, _: &NewLine, window, cx| if !this.take_offer(false, window, cx) { this.key(|t, s, _| if s.is_empty() { marks::enter(t, s.start) } else { None }, window, cx) }))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| this.attach(p.paths().to_vec(), cx)))
            .child(h_flex().h(px(52.)).flex_none().px_6().map(crate::window::strip)
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(Button::new("close").ghost().small().icon(IconName::X).tooltip(crate::keys::tip(t!("Save and close"), "composer::Leave")).on_click(cx.listener(|this, _, _, cx| this.close(cx)))))
            .when(self.draft.author != Author::You, |d| d.child(div().mx_6().mb_2().px_3().py_2().rounded_md().bg(c.primary.opacity(0.13))
                .child(t!("Written by AI. Check the recipients and the text before you send it."))))
            .child(v_flex().px_6().flex_1().min_h_0()
                .child(line(t!("From"), Button::new("from").ghost().small().label(from).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
                    for a in &accounts {
                        let (this, id) = (senders.clone(), a.id);
                        menu = menu.item(PopupMenuItem::new(caption(a)).on_click(move |_, _, cx| { let _ = this.update(cx, |this, cx| { this.draft.account_id = id; this.changed(cx) }); }));
                    }
                    menu
                }).into_any_element()))
                .child(line(t!("To"), self.to.clone().into_any_element()).when(!self.copies, |d| d.child(Button::new("copies").ghost().xsmall().label(t!("Cc Bcc")).tab_stop(false)
                    .on_click(cx.listener(|this, _, _, cx| { this.copies = true; cx.notify() })))))
                .children(clocks)
                .when(self.copies, |d| d.child(line(t!("Cc"), self.cc.clone().into_any_element())).child(line(t!("Bcc"), self.bcc.clone().into_any_element())))
                .child(line(t!("Subject"), Input::new(&self.subject).appearance(false).aria_label(t!("Subject")).into_any_element()))
                .child(div().key_context("ComposerBody").flex_1().min_h(px(60.)).pt_2().child(Textarea::new(&self.body).appearance(false).h(relative(1.)).aria_label(t!("Message"))))
                .children(self.accounts.iter().find(|a| a.id == self.draft.account_id).map(|a| a.signature.trim().to_string()).filter(|s| !s.is_empty()).map(|s| div().id("signature").flex_none().max_h(px(56.)).overflow_y_scroll().py_1().text_color(c.muted_foreground)
                    .tooltip(|window, cx| Tooltip::new(t!("Your signature, added when it is sent. Change it in Settings, Accounts.")).build(window, cx)).child(s)))
                .children(original).child(div().flex_none().h_2()))
            .when(!self.draft.attachments.is_empty(), |d| d.child(h_flex().px_6().pb_2().gap_2().flex_wrap().children(self.draft.attachments.iter().enumerate().map(|(i, a)| {
                h_flex().min_w_0().max_w_full().px_2().gap_1().rounded_md().bg(c.muted).child(div().min_w_0().truncate().child(a.filename.clone())).child(div().flex_none().text_xs().text_color(c.muted_foreground).child(format::size(a.data.len() as u64)))
                    .child(Button::new(("unattach", i)).ghost().xsmall().icon(IconName::X).tooltip(t!("Remove")).on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.draft.attachments.len() { this.draft.attachments.remove(i); this.changed(cx) }
                    })))
            }))))
            .children(offered)
            .children(reminder)
            .children(self.doubt.clone().map(|(why, at, archive)| h_flex().flex_wrap().mx_6().mb_2().px_3().py_2().gap_2().rounded_md().bg(c.warning.opacity(0.15)).border_1().border_color(c.warning.opacity(0.5))
                .child(div().flex_1().min_w(px(160.)).child(why))
                .child(h_flex().flex_none().gap_1().child(Button::new("send-anyway").small().label(t!("Send anyway")).on_click(cx.listener(move |this, _, _, cx| this.send(at, archive, cx))))
                .child(Button::new("not-yet").small().ghost().label(t!("Not yet")).on_click(cx.listener(|this, _, _, cx| { this.doubt = None; cx.notify() }))))))
            .children(self.error.clone().map(|e| div().mx_6().mb_2().text_color(c.danger).child(e)))
            .when(self.assistant.is_some(), |d| d.child(h_flex().px_6().pb_2().gap_2()
                .child(div().flex_1().child(Input::new(&self.wish).small().prefix(Icon::new(IconName::Sparkles).small()).aria_label(t!("Instruction for AI"))))
                .child(if self.writing.is_some() { Button::new("stop-ai").small().label(t!("Stop")).on_click(cx.listener(|this, _, window, cx| this.restore(window, cx))) }
                    else { Button::new("write-ai").small().label(t!("Write")).on_click(cx.listener(|this, _, window, cx| this.write(window, cx))) })
                .when(self.writing.is_none() && self.before.is_some(), |d| d.child(Button::new("undo-ai").small().ghost().label(t!("Undo")).on_click(cx.listener(|this, _, window, cx| this.restore(window, cx)))))))
            .child(h_flex().flex_none().px(px(18.)).pt_1().gap_1().border_t_1().border_color(c.border)
                .child(shape("bold", IconName::Bold, t!("Bold"), "composer::Bold", |t, s, _| Some(marks::wrap(t, s, "**"))))
                .child(shape("italic", IconName::Italic, t!("Italic"), "composer::Italic", |t, s, _| Some(marks::wrap(t, s, "_"))))
                .child(shape("link", IconName::Link, t!("Link"), "composer::MakeLink", |t, s, c| Some(marks::link(t, s, c.as_deref()))))
                .child(shape("bullets", IconName::List, t!("List"), "composer::Bullets", |t, s, _| Some(marks::lines(t, s, Line::Bullet))))
                .child(shape("numbers", IconName::ListOrdered, t!("Numbered list"), "composer::Numbers", |t, s, _| Some(marks::lines(t, s, Line::Number(1)))))
                .child(shape("quote-lines", IconName::TextQuote, t!("Quote"), "composer::QuoteLines", |t, s, _| Some(marks::lines(t, s, Line::Quote)))))
            .child(h_flex().flex_none().flex_wrap().px_6().pt_1().pb_3().gap_2()
                .child(Button::new("send").primary().small().icon(IconName::Send).label(t!("Send")).tooltip(send_tip()).disabled(self.accounts.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.send(None, false, cx))))
                .child(Button::new("later").small().icon(IconName::Clock).label(t!("Send later")).tooltip(key_label(Cmd::SendLater)).on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Ask(Cmd::SendLater)))))
                .child(Button::new("remind").ghost().small().icon(IconName::Bell).tooltip(t!("Remind me if nobody replies  {}", key_label(Cmd::Remind))).accessibility_label(t!("Remind me if nobody replies")).on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Ask(Cmd::Remind)))))
                .child(Button::new("free-times").ghost().small().icon(IconName::CalendarDays).tooltip(format!("{}  {}", t!("Offer free times"), key_label(Cmd::FreeTimes))).accessibility_label(t!("Offer free times")).on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Ask(Cmd::FreeTimes)))))
                .child(Button::new("attach").ghost().small().icon(IconName::Paperclip).tooltip(t!("Attach files")).on_click(cx.listener(|this, _, _, cx| this.choose_files(cx))))
                .child(Button::new("discard").ml_auto().ghost().small().icon(IconName::Trash).tooltip(t!("Discard")).on_click(cx.listener(|this, _, _, cx| this.discard(cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// Closed while the model writes.
    #[gpui_kit::test]
    fn half_an_answer_does_not_replace_the_text(cx: &mut TestAppContext) {
        let store = crate::demo::store().unwrap();
        cx.update(|cx| { gpui_kit::init(cx); crate::theme::start(store.clone(), cx) });
        let accounts = store.accounts().unwrap();
        for (mine, kept) in [("Mine, all of it", "Mine, all of it"), ("", "Half of")] {
            let d = Draft { account_id: accounts[0].id, to: vec!["marta@studio.example".into()], subject: format!("Test {mine}"), body: mine.into(), ..Default::default() };
            let (c, cx) = cx.add_window_view(|window, cx| Composer::new(d.clone(), store.clone(), accounts.clone(), None, window, cx));
            c.update_in(cx, |c, window, cx| {
                (c.before, c.writing, c.edited) = (Some(mine.into()), Some(Task::ready(())), true);
                c.set_body("Half of".into(), window, cx);
                assert!(c.save(cx));
                assert_eq!(store.drafts().unwrap().iter().find(|x| x.subject == d.subject).unwrap().body, kept);
            });
        }
    }
}
