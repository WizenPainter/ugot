//! Questions about the mailbox, and things to do in it. Answers are shown as plain text, because they
//! can quote mail and mail is not to be trusted with formatting or links.
//!
//! What the model wants to change comes as a card with all the mail it touches. Nothing happens
//! before the user presses its button; `asked.rs` then carries it out.

use crate::format::{future_date, shorten};
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ugot_ai::{Assistant, Change, Chunk, Kind, Prepared, Turn};
use ugot_core::{now_ms, Role as Place, Store};

pub enum AskEvent { Close, Open(i64), Settings, /// The user pressed the button of these.
    Do(Vec<(u64, Step)>), Undo(u64) }

/// A conversation a step touches.
#[derive(Clone)]
struct Line { id: i64, who: String, subject: String, date: i64 }

#[derive(Clone, PartialEq)]
enum State { Waiting, Done { undo: bool }, Failed(String), Left }

#[derive(Clone)]
pub struct Step { pub what: Prepared, pub title: String }

struct Card { id: u64, step: Step, lines: Vec<Line>, all: bool, state: State }

struct Exchange { question: String, answer: String, doing: Option<String>, cards: Vec<Card>, sources: Vec<(i64, String)>, error: Option<String> }

/// Lines shown before "Show all".
const FEW: usize = 5;
/// Questions the up arrow remembers.
const REMEMBERED: usize = 100;
/// A list longer than this is slow to draw.
const DRAWN: usize = 200;

pub struct Ask {
    store: Store,
    assistant: Assistant,
    input: Entity<InputState>,
    chat: Vec<Exchange>,
    asked: Vec<String>,
    /// How far back the up arrow has gone.
    back: usize,
    here: Vec<i64>,
    subject: Option<String>,
    /// The user does not want what is open to be part of this.
    alone: Option<Vec<i64>>,
    next: u64,
    /// The button that has just copied something.
    copied: Option<(&'static str, usize)>,
    clearing: Option<Task<()>>,
    running: Option<Task<()>>,
    scroll: ScrollHandle,
    _sub: Subscription,
}
impl EventEmitter<AskEvent> for Ask {}

fn conversations(n: usize) -> String { format!("{n} conversation{}", if n == 1 { "" } else { "s" }) }

/// What the button does, and what the card is called.
fn words(p: &Prepared, store: &Store) -> (String, &'static str) {
    let account = |id: i64| store.account(id).ok().flatten().map(|a| a.title().to_string()).unwrap_or_default();
    match p {
        Prepared::Mail { change, threads } => {
            let n = conversations(threads.len());
            match change {
                Change::Archive => (format!("Archive {n}"), "Archive"), Change::Inbox => (format!("Move {n} to the inbox"), "Move"), Change::Trash => (format!("Delete {n}"), "Delete"),
                Change::Read => (format!("Mark {n} as read"), "Mark as read"), Change::Unread => (format!("Mark {n} as unread"), "Mark as unread"),
                Change::Star => (format!("Star {n}"), "Star"), Change::Unstar => (format!("Remove the star from {n}"), "Remove star"),
                Change::Snooze(at) => (format!("Snooze {n} until {}", future_date(*at, now_ms())), "Snooze"),
                Change::Spam => (format!("Report {n} as spam"), "Report spam"), Change::NotSpam => (format!("Take {n} out of Spam"), "Not spam"),
                Change::Mute => (format!("Mute {n}"), "Mute"), Change::Unmute => (format!("Unmute {n}"), "Unmute"),
                Change::File(f) => (format!("Move {n} to {f}"), "Move"), Change::Label(f) => (format!("Label {n} {f}"), "Label"), Change::Unlabel(f) => (format!("Take the label {f} off {n}"), "Remove label"),
            }
        }
        Prepared::Folder { account: a, name } => (format!("Make the folder {name} in {}", account(*a)), "Make folder"),
        Prepared::Write(l) => (match l.kind { Kind::New => "New message", Kind::Reply => "Reply", Kind::ReplyAll => "Reply to all", Kind::Forward => "Forward" }.into(), "Open to review"),
        Prepared::Remind { at, .. } => (format!("Remind you {} if nobody replies", future_date(*at, now_ms())), "Set reminder"),
        Prepared::Sort { email, category: Some(c) } => (format!("Always put mail from {email} in {}", c.title()), "Always do this"),
        Prepared::Sort { email, category: None } => (format!("Sort mail from {email} automatically"), "Do this"),
        Prepared::Block { email, to: Some(r) } => (format!("Block {email}. New mail goes to {}", if *r == Place::Spam { "Spam" } else { "Trash" }), "Block"),
        Prepared::Block { email, to: None } => (format!("Unblock {email}"), "Unblock"),
        Prepared::Unsubscribe { threads } => {
            let who = store.newsletters(None, Some(threads), 1000).unwrap_or_default();
            let names: Vec<String> = who.iter().take(6).map(|n| shorten(if n.name.trim().is_empty() { &n.email } else { n.name.trim() }, 40)).collect();
            (format!("Unsubscribe from {}{}", names.join(", "), if who.len() > names.len() { format!(" and {} more", who.len() - names.len()) } else { String::new() }), "Unsubscribe")
        }
        Prepared::Account { id, name, group } => {
            let a = store.account(*id).ok().flatten();
            let (old, was) = a.map(|a| (a.label.clone(), a.group.clone())).unwrap_or_default();
            let mut parts = vec![];
            if *name != old { parts.push(if name.is_empty() { "take its name away".into() } else { format!("call it {name}") }) }
            if *group != was { parts.push(if group.is_empty() { "take it out of its group".into() } else { format!("put it in the group {group}") }) }
            (format!("{}: {}", account(*id), parts.join(" and ")), "Change account")
        }
        Prepared::Show { query } => (format!("Show “{query}” in the list"), "Show"),
    }
}
/// Opens something instead of changing it, so it is not part of "Do all".
fn opens(p: &Prepared) -> bool { matches!(p, Prepared::Write(_) | Prepared::Show { .. }) }

impl Card {
    fn new(id: u64, what: Prepared, store: &Store) -> Self {
        let threads: Vec<i64> = match &what { Prepared::Mail { threads, .. } | Prepared::Unsubscribe { threads } => threads.clone(), Prepared::Remind { thread, .. } => vec![*thread], Prepared::Write(l) => l.thread.into_iter().collect(), _ => vec![] };
        // Live mail in one go; what is in Trash or Spam one by one.
        let mut found: std::collections::HashMap<i64, _> = store.summaries(&threads, ugot_core::View::Archive).unwrap_or_default().into_iter().map(|t| (t.id, t)).collect();
        let lines = threads.iter().filter_map(|id| found.remove(id).or_else(|| store.thread(*id).ok()?.map(|t| t.summary))).map(|t| Line { id: t.id, who: t.senders.join(", "), subject: t.subject, date: t.date }).collect();
        let title = words(&what, store).0;
        Self { id, step: Step { what, title }, lines, all: false, state: State::Waiting }
    }
    /// For the clipboard and for what the model hears about earlier steps.
    fn told(&self) -> String {
        let state = match &self.state { State::Waiting => "not done", State::Done { .. } => "done by the user", State::Failed(_) => "did not work", State::Left => "the user does not want it" };
        format!("[{} ({state})]", self.step.title)
    }
}
impl Exchange {
    /// The answer as text, with what was prepared.
    fn text(&self) -> String {
        let mut parts = vec![self.answer.trim().to_string()];
        for c in &self.cards { parts.push(if let Prepared::Write(l) = &c.step.what { format!("{}\n{}", c.told(), l.body) } else { c.told() }) }
        parts.retain(|p| !p.is_empty());
        parts.join("\n\n")
    }
}

impl Ask {
    pub fn new(store: Store, assistant: Assistant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Ask, or say what to do"));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { secondary, .. } = e { if *secondary { this.do_all(cx) } else { this.ask(window, cx) } });
        Self { store, assistant, input, chat: vec![], asked: vec![], back: 0, here: vec![], subject: None, alone: None, next: 0, copied: None, clearing: None, running: None, scroll: ScrollHandle::new(), _sub: sub }
    }
    pub fn focus(&self, window: &mut Window, cx: &mut App) { self.input.update(cx, |s, cx| s.focus(window, cx)) }

    /// The conversations selected or open beside this.
    pub fn look_at(&mut self, here: Vec<i64>, subject: Option<String>) {
        if self.alone.as_ref().is_some_and(|a| *a != here) { self.alone = None }
        (self.here, self.subject) = (here, subject);
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.input.read(cx).value().trim().to_string();
        if question.is_empty() || self.running.is_some() { return }
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.asked.retain(|q| *q != question);
        self.asked.push(question.clone());
        if self.asked.len() > REMEMBERED { self.asked.remove(0); }
        self.back = 0;
        let history = self.chat.iter().filter(|x| x.error.is_none()).map(|x| Turn { question: x.question.clone(), answer: x.text() }).collect();
        let here = if self.alone.is_some() { vec![] } else { self.here.clone() };
        let mut reply = self.assistant.help(question.clone(), history, here);
        self.chat.push(Exchange { question, answer: String::new(), doing: Some("Thinking".into()), cards: vec![], sources: vec![], error: None });
        self.scroll.scroll_to_bottom();
        self.running = Some(cx.spawn(async move |this, cx| {
            while let Some(chunk) = reply.next().await {
                let more = this.update(cx, |this, cx| {
                    this.hear(chunk);
                    this.scroll.scroll_to_bottom();
                    cx.notify();
                });
                if more.is_err() { return }
            }
            let _ = this.update(cx, |this, cx| { this.stop(cx) });
        }));
        cx.notify();
    }
    fn hear(&mut self, chunk: ugot_ai::Result<Chunk>) {
        let Some(x) = self.chat.last_mut() else { return };
        match chunk {
            Ok(Chunk::Text(t)) => { x.doing = None; x.answer.push_str(&t) }
            Ok(Chunk::Tool(t)) => x.doing = Some(t),
            Ok(Chunk::Prepared(p)) => { self.next += 1; x.cards.push(Card::new(self.next, p, &self.store)) }
            Ok(Chunk::Sources(ids)) => x.sources = ids.into_iter().filter_map(|id| Some((id, self.store.thread(id).ok()??.summary.subject))).collect(),
            Err(e) => { if !matches!(e, ugot_ai::Error::Truncated) { x.answer.clear() } x.error = Some(e.to_string()) }
        }
    }
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.running = None;
        if let Some(x) = self.chat.last_mut() { x.doing = None }
        cx.notify();
    }

    // -------------------------------------------------------------- steps

    fn card(&mut self, id: u64) -> Option<&mut Card> { self.chat.iter_mut().flat_map(|x| &mut x.cards).find(|c| c.id == id) }
    pub fn finished(&mut self, id: u64, r: Result<bool, String>, cx: &mut Context<Self>) {
        if let Some(c) = self.card(id) { c.state = match r { Ok(undo) => State::Done { undo }, Err(e) => State::Failed(e) } }
        cx.notify();
    }
    pub fn undone(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(c) = self.card(id) { c.state = State::Waiting }
        cx.notify();
    }
    fn press(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(c) = self.card(id).filter(|c| !matches!(c.state, State::Done { undo: true })) else { return };
        let step = c.step.clone();
        cx.emit(AskEvent::Do(vec![(id, step)]));
    }
    /// What waits in the newest answer. Not while more may come.
    fn waiting(&self) -> Vec<(u64, Step)> {
        if self.running.is_some() { return vec![] }
        self.chat.last().map(|x| x.cards.iter().filter(|c| c.state == State::Waiting && !opens(&c.step.what)).map(|c| (c.id, c.step.clone())).collect()).unwrap_or_default()
    }
    fn do_all(&mut self, cx: &mut Context<Self>) {
        let all = self.waiting();
        if !all.is_empty() { cx.emit(AskEvent::Do(all)) }
    }
    /// This one conversation stays as it is.
    fn leave_out(&mut self, card: u64, thread: i64, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let Some(c) = self.card(card) else { return };
        if let Prepared::Mail { threads, .. } | Prepared::Unsubscribe { threads } = &mut c.step.what { threads.retain(|t| *t != thread); if threads.is_empty() { c.state = State::Left } }
        c.lines.retain(|l| l.id != thread);
        if c.state == State::Waiting { c.step.title = words(&c.step.what, &store).0 }
        cx.notify();
    }

    // --------------------------------------------------- copying and again

    fn copy(&mut self, text: String, button: (&'static str, usize), cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(button);
        self.clearing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| { this.copied = None; cx.notify() });
        }));
        cx.notify();
    }
    /// Says on itself that it worked, because a message at the bottom would cover the newest answer.
    fn copier(&self, id: (&'static str, usize), tip: &'static str, text: impl Fn(&Self) -> Option<String> + 'static, cx: &mut Context<Self>) -> Button {
        let done = self.copied == Some(id);
        Button::new(id).ghost().xsmall().icon(if done { IconName::Check } else { IconName::Copy }).tooltip(tip).accessibility_label(if done { "Copied" } else { tip })
            .on_click(cx.listener(move |this, _, _, cx| if let Some(t) = text(this) { this.copy(t, id, cx) }))
    }
    fn whole(&self) -> String {
        self.chat.iter().map(|x| format!("You: {}\n\n{}", x.question, x.error.clone().map_or_else(|| x.text(), |e| format!("({e})")))).collect::<Vec<_>>().join("\n\n---\n\n")
    }
    fn put(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| { let end = text.len(); s.set_value(text, window, cx); s.set_selected_range(end..end, cx); s.focus(window, cx) });
    }
    /// The arrows go through earlier questions, unless something else is typed.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let up = match e.keystroke.key.as_str() { "up" => true, "down" => false, _ => return };
        if e.keystroke.modifiers.modified() { return }
        let now = self.input.read(cx).value().to_string();
        let shown = self.back.checked_sub(1).and_then(|b| self.asked.iter().rev().nth(b));
        if !now.is_empty() && shown.is_none_or(|q| *q != now) { return }
        let to = if up { (self.back + 1).min(self.asked.len()) } else { self.back.saturating_sub(1) };
        cx.stop_propagation();
        if now.is_empty() && !up { return }
        self.back = to;
        let text = to.checked_sub(1).and_then(|b| self.asked.iter().rev().nth(b)).cloned().unwrap_or_default();
        self.put(text, window, cx);
    }

    // ------------------------------------------------------------ drawing

    fn draw_card(&self, card: &Card, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (id, verb) = (card.id, words(&card.step.what, &self.store).1);
        let waiting = card.state == State::Waiting;
        let changes = matches!(card.step.what, Prepared::Mail { .. } | Prepared::Unsubscribe { .. });
        let danger = matches!(card.step.what, Prepared::Mail { change: Change::Trash | Change::Spam, .. } | Prepared::Block { to: Some(_), .. });
        let most = if card.all { DRAWN } else { FEW };
        let hidden = card.lines.len().saturating_sub(most);
        let now = now_ms();
        v_flex().w_full().rounded_lg().border_1().border_color(c.border).overflow_hidden().when(matches!(card.state, State::Left), |d| d.opacity(0.6))
            .child(div().px_3().pt_2().pb_1().font_weight(FontWeight::MEDIUM).child(card.step.title.clone()))
            .when(!card.lines.is_empty(), |d| d.child(v_flex().id(("lines", id as usize)).px_2().when(card.all, |d| d.max_h(px(320.)).overflow_y_scroll())
                .children(card.lines.iter().take(most).map(|l| {
                    let thread = l.id;
                    h_flex().id(("line", thread as usize)).flex_none().h(px(26.)).px_1().gap_2().rounded_md().hover(|s| s.bg(c.muted))
                        .child(h_flex().id(("open", thread as usize)).role(gpui_kit::Role::Button).aria_label(format!("Open {}", l.subject)).flex_1().min_w_0().gap_2().cursor_pointer()
                            .child(div().w(px(120.)).flex_none().truncate().text_color(c.muted_foreground).child(l.who.clone()))
                            .child(div().flex_1().min_w_0().truncate().child(if l.subject.is_empty() { "(no subject)".to_string() } else { l.subject.clone() }))
                            .child(div().flex_none().text_xs().text_color(c.muted_foreground).child(crate::format::short_date(l.date, now)))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(AskEvent::Open(thread)))))
                        .when(waiting && changes, |d| d.child(Button::new(("without", thread as usize)).ghost().xsmall().icon(IconName::X).tooltip("Leave this one out").accessibility_label(format!("Leave out {}", l.subject)).on_click(cx.listener(move |this, _, _, cx| this.leave_out(id, thread, cx)))))
                }))))
            .when(hidden > 0 || card.all && card.lines.len() > FEW, |d| d.child(h_flex().px_2().child(Button::new(("more", id as usize)).link().xsmall()
                .label(if !card.all { format!("Show all {}", card.lines.len()) } else if hidden > 0 { format!("Show less. {hidden} more are not listed here") } else { "Show less".into() })
                .on_click(cx.listener(move |this, _, _, cx| { if let Some(c) = this.card(id) { c.all = !c.all } cx.notify() })))))
            .map(|d| match &card.step.what {
                Prepared::Write(l) => d.child(v_flex().px_3().py_1().gap_1()
                    .when(!l.to.is_empty(), |d| d.child(div().text_color(c.muted_foreground).child(format!("To {}", l.to.join(", ")))))
                    .when(!l.cc.is_empty(), |d| d.child(div().text_color(c.muted_foreground).child(format!("Cc {}", l.cc.join(", ")))))
                    .when(!l.subject.is_empty(), |d| d.child(div().child(l.subject.clone())))
                    .child(div().id(("letter", id as usize)).line_height(relative(1.5)).child(Label::new(l.body.clone()).id("text").selectable(true)))),
                Prepared::Unsubscribe { .. } => d.child(div().px_3().text_xs().text_color(c.muted_foreground).child("This tells the senders, so it cannot be undone.")),
                _ => d,
            })
            .child(h_flex().px_3().py_2().gap_2().map(|d| match &card.state {
                State::Waiting | State::Failed(_) => d
                    .child(Button::new(("do", id as usize)).small().label(verb).map(|b| if danger { b.danger() } else { b.primary() }).on_click(cx.listener(move |this, _, _, cx| this.press(id, cx))))
                    .when(waiting, |d| d.child(Button::new(("not", id as usize)).small().ghost().label("No thanks").on_click(cx.listener(move |this, _, _, cx| { if let Some(c) = this.card(id) { c.state = State::Left } cx.notify() }))))
                    .when_some(if let State::Failed(e) = &card.state { Some(e.clone()) } else { None }, |d, e| d.child(div().flex_1().min_w_0().text_color(c.danger).child(e))),
                State::Done { undo } => d.child(Icon::new(IconName::Check).small().text_color(c.success)).child(div().flex_1().text_color(c.muted_foreground).child(if matches!(card.step.what, Prepared::Write(_)) { "Opened. It is among your drafts" } else if matches!(card.step.what, Prepared::Unsubscribe { .. }) { "Started" } else { "Done" }))
                    .when(*undo, |d| d.child(Button::new(("undo", id as usize)).small().ghost().label("Undo").on_click(cx.listener(move |_, _, _, cx| cx.emit(AskEvent::Undo(id))))))
                    .when(opens(&card.step.what) && !matches!(card.step.what, Prepared::Write(_)), |d| d.child(Button::new(("again", id as usize)).small().ghost().label("Show again").on_click(cx.listener(move |this, _, _, cx| this.press(id, cx))))),
                State::Left => d.child(div().flex_1().text_color(c.muted_foreground).child("Left as it is")).child(Button::new(("still", id as usize)).small().ghost().label("Bring back").on_click(cx.listener(move |this, _, _, cx| { if let Some(c) = this.card(id).filter(|c| !c.lines.is_empty() || !matches!(c.step.what, Prepared::Mail { .. } | Prepared::Unsubscribe { .. })) { c.state = State::Waiting } cx.notify() }))),
            }).when(matches!(card.step.what, Prepared::Write(_)), |d| d.child(div().flex_1()).child(self.copier(("copy-letter", id as usize), "Copy the text", move |this| this.chat.iter().flat_map(|x| &x.cards).find(|c| c.id == id).and_then(|c| if let Prepared::Write(l) = &c.step.what { Some(l.body.clone()) } else { None }), cx))))
    }
}

impl Render for Ask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let provider = self.assistant.config().ok().flatten();
        let name = provider.as_ref().and_then(|p| ugot_ai::presets().iter().find(|x| x.id == p.preset)).map(|p| p.name);
        let where_to = match (name, self.assistant.is_local().unwrap_or(false)) {
            (None, _) => "Choose a provider in Settings to start.".to_string(),
            (Some(n), true) => format!("{n} runs on {}. Your mail does not leave it.", crate::words::HERE),
            (Some(n), false) => format!("The mail needed to answer is sent to {n}."),
        };
        let here = match (&self.alone, &self.here[..]) { (Some(_), _) | (_, []) => None, (_, [_]) => Some(format!("About: {}", shorten(self.subject.as_deref().filter(|s| !s.is_empty()).unwrap_or("the open conversation"), 60))), (_, many) => Some(format!("About: {} selected", conversations(many.len()))) };
        let several = Some(self.waiting().len()).filter(|n| *n > 1);
        let last = self.chat.len().saturating_sub(1);
        v_flex().size_full()
            .child(h_flex().h(px(52.)).flex_none().px_6().gap_1().map(crate::window::strip)
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child("Ask your mail"))
                .when(!self.chat.is_empty(), |d| d
                    .child(Button::new("copy-chat").ghost().small().label(if self.copied == Some(("chat", 0)) { "Copied" } else { "Copy chat" }).on_click(cx.listener(|this, _, _, cx| { let t = this.whole(); this.copy(t, ("chat", 0), cx) })))
                    .child(Button::new("clear").ghost().small().label("New chat").on_click(cx.listener(|this, _, window, cx| { this.chat.clear(); this.stop(cx); this.focus(window, cx) }))))
                .child(Button::new("close-ask").ghost().small().icon(IconName::X).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(AskEvent::Close)))))
            .child(v_flex().id("chat").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).px_6().gap_5()
                .when(self.chat.is_empty(), |d| d.child(v_flex().pt_2().gap_2().text_color(c.muted_foreground)
                    .child("Ask something, or say what to do. You see every change before it happens.")
                    .children(["What did Marta decide about the windows?", "Archive all newsletters older than a week", "File everything from my bank in Money", "Answer this: Thursday at 10 works for me"].iter().enumerate().map(|(i, t)| h_flex().child(Button::new(("example", i)).ghost().small().label(*t).on_click(cx.listener(move |this, _, window, cx| this.put(t.to_string(), window, cx))))))))
                .children(self.chat.iter().enumerate().map(|(i, x)| v_flex().id(("exchange", i)).flex_none().gap_2()
                    .child(h_flex().items_start().gap_1()
                        .child(div().id(("question", i)).flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(Label::new(x.question.clone()).id("text").selectable(true)))
                        .child(self.copier(("copy-question", i), "Copy the question", move |this| Some(this.chat.get(i)?.question.clone()), cx))
                        .child(Button::new(("edit-question", i)).ghost().xsmall().icon(IconName::Pencil).tooltip("Change it and ask again").accessibility_label("Change it and ask again").on_click(cx.listener(move |this, _, window, cx| if let Some(t) = this.chat.get(i).map(|x| x.question.clone()) { this.put(t, window, cx) }))))
                    .when(!x.answer.trim().is_empty(), |d| d.child(div().id(("answer", i)).role(gpui_kit::Role::Group).aria_label("Answer").line_height(relative(1.55)).child(Label::new(x.answer.trim().to_string()).id("text").selectable(true))))
                    .children(x.cards.iter().map(|card| self.draw_card(card, cx)))
                    .when_some(several.filter(|_| i == last), |d, n| d.child(h_flex().child(Button::new("do-all").small().primary().label(format!("Do all {n}")).tooltip(if cfg!(target_os = "macos") { "⌘↩" } else { "Ctrl+Enter" }).on_click(cx.listener(|this, _, _, cx| this.do_all(cx))))))
                    .children(x.doing.clone().map(|t| div().text_color(c.muted_foreground).child(format!("{t}…"))))
                    .children(x.error.clone().map(|e| div().text_color(c.danger).child(e)))
                    .when(!x.answer.trim().is_empty() && x.doing.is_none(), |d| d.child(h_flex().gap_2().flex_wrap()
                        .child(self.copier(("copy-answer", i), "Copy the answer", move |this| Some(this.chat.get(i)?.answer.trim().to_string()), cx).label(if self.copied == Some(("copy-answer", i)) { "Copied" } else { "Copy" }))
                        .children(x.sources.iter().map(|(id, subject)| {
                            let id = *id;
                            Button::new(("source", id as usize)).xsmall().label(shorten(subject, 44)).on_click(cx.listener(move |_, _, _, cx| cx.emit(AskEvent::Open(id))))
                        })))))))
            .child(v_flex().flex_none().px_6().py_3().gap_2().border_t_1().border_color(c.border)
                .children(here.map(|t| h_flex().gap_1().text_xs().text_color(c.muted_foreground).child(div().min_w_0().truncate().child(t))
                    .child(Button::new("alone").ghost().xsmall().icon(IconName::X).tooltip("Do not send it along").on_click(cx.listener(|this, _, _, cx| { this.alone = Some(this.here.clone()); cx.notify() })))))
                .child(h_flex().gap_2().child(div().flex_1().capture_key_down(cx.listener(Self::key)).child(Input::new(&self.input).aria_label("Question")))
                    .child(if self.running.is_some() { Button::new("stop").label("Stop").on_click(cx.listener(|this, _, _, cx| this.stop(cx))) }
                        else { Button::new("ask").primary().label("Ask").on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))) }))
                .child(h_flex().text_xs().text_color(c.muted_foreground).child(div().flex_1().child(where_to))
                    .child(Button::new("ai-settings").link().xsmall().label("AI settings").on_click(cx.listener(|_, _, _, cx| cx.emit(AskEvent::Settings))))))
    }
}
