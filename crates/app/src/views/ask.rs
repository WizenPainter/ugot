//! Questions about the mailbox. Answers are shown as plain text, because they
//! can quote mail and mail is not to be trusted with formatting or links.

use ugot_ai::{Assistant, Chunk, Turn};
use ugot_core::Store;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

pub enum AskEvent { Close, Open(i64), Settings }

struct Exchange { question: String, answer: String, doing: Option<String>, sources: Vec<(i64, String)>, error: Option<String> }

pub struct Ask {
    store: Store,
    assistant: Assistant,
    input: Entity<InputState>,
    chat: Vec<Exchange>,
    running: Option<Task<()>>,
    scroll: ScrollHandle,
    _sub: Subscription,
}
impl EventEmitter<AskEvent> for Ask {}

impl Ask {
    pub fn new(store: Store, assistant: Assistant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Ask about your mail"));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| if matches!(e, InputEvent::PressEnter { .. }) { this.ask(window, cx) });
        Self { store, assistant, input, chat: vec![], running: None, scroll: ScrollHandle::new(), _sub: sub }
    }
    pub fn focus(&self, window: &mut Window, cx: &mut App) { self.input.update(cx, |s, cx| s.focus(window, cx)) }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.input.read(cx).value().trim().to_string();
        if question.is_empty() || self.running.is_some() { return }
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        let history = self.chat.iter().filter(|x| x.error.is_none()).map(|x| Turn { question: x.question.clone(), answer: x.answer.clone() }).collect();
        let mut reply = self.assistant.ask(question.clone(), history);
        self.chat.push(Exchange { question, answer: String::new(), doing: Some("Thinking".into()), sources: vec![], error: None });
        self.running = Some(cx.spawn(async move |this, cx| {
            while let Some(chunk) = reply.next().await {
                let more = this.update(cx, |this, cx| {
                    let Some(x) = this.chat.last_mut() else { return };
                    match chunk {
                        Ok(Chunk::Text(t)) => { x.doing = None; x.answer.push_str(&t) }
                        Ok(Chunk::Tool(t)) => x.doing = Some(t),
                        Ok(Chunk::Sources(ids)) => x.sources = ids.into_iter().filter_map(|id| Some((id, this.store.thread(id).ok()??.summary.subject))).collect(),
                        Err(e) => { if !matches!(e, ugot_ai::Error::Truncated) { x.answer.clear() } x.error = Some(e.to_string()) }
                    }
                    this.scroll.scroll_to_bottom();
                    cx.notify();
                });
                if more.is_err() { return }
            }
            let _ = this.update(cx, |this, cx| { this.stop(cx) });
        }));
        cx.notify();
    }
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.running = None;
        if let Some(x) = self.chat.last_mut() { x.doing = None }
        cx.notify();
    }
}

impl Render for Ask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let provider = self.assistant.config().ok().flatten();
        let name = provider.as_ref().and_then(|p| ugot_ai::presets().iter().find(|x| x.id == p.preset)).map(|p| p.name);
        let where_to = match (name, self.assistant.is_local().unwrap_or(false)) {
            (None, _) => "Choose a provider in Settings to start.".to_string(),
            (Some(n), true) => format!("{n} runs on this Mac. Your mail does not leave it."),
            (Some(n), false) => format!("The mail needed to answer is sent to {n}."),
        };
        v_flex().size_full()
            .child(h_flex().h(px(52.)).flex_none().px_6().gap_1().window_control_area(WindowControlArea::Drag)
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child("Ask your mail"))
                .when(!self.chat.is_empty(), |d| d.child(Button::new("clear").ghost().small().label("New chat").on_click(cx.listener(|this, _, _, cx| { this.chat.clear(); this.stop(cx) }))))
                .child(Button::new("close-ask").ghost().small().icon(IconName::X).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(AskEvent::Close)))))
            .child(v_flex().id("chat").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).px_6().gap_5()
                .when(self.chat.is_empty(), |d| d.child(div().pt_2().text_color(c.muted_foreground).child("For example: What did Marta decide about the windows? Which invoices came in this month?")))
                .children(self.chat.iter().enumerate().map(|(i, x)| v_flex().gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(x.question.clone()))
                    .when(!x.answer.is_empty(), |d| d.child(div().line_height(relative(1.55)).child(x.answer.trim().to_string())))
                    .children(x.doing.clone().map(|t| div().text_color(c.muted_foreground).child(format!("{t}…"))))
                    .children(x.error.clone().map(|e| div().text_color(c.danger).child(e)))
                    .when(!x.sources.is_empty(), |d| d.child(h_flex().gap_2().flex_wrap().children(x.sources.iter().map(|(id, subject)| {
                        let id = *id;
                        Button::new(("source", i * 1000 + id as usize)).xsmall().label(crate::format::shorten(subject, 44)).on_click(cx.listener(move |_, _, _, cx| cx.emit(AskEvent::Open(id))))
                    })))))))
            .child(v_flex().flex_none().px_6().py_3().gap_2().border_t_1().border_color(c.border)
                .child(h_flex().gap_2().child(div().flex_1().child(Input::new(&self.input).aria_label("Question")))
                    .child(if self.running.is_some() { Button::new("stop").label("Stop").on_click(cx.listener(|this, _, _, cx| this.stop(cx))) }
                        else { Button::new("ask").primary().label("Ask").on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))) }))
                .child(h_flex().text_xs().text_color(c.muted_foreground).child(div().flex_1().child(where_to))
                    .child(Button::new("ai-settings").link().xsmall().label("AI settings").on_click(cx.listener(|_, _, _, cx| cx.emit(AskEvent::Settings))))))
    }
}
