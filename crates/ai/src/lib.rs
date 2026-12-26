//! Ugot's AI help: summaries, reply drafts, rewrites and questions about the
//! mailbox, from a hosted or a local model.
//!
//! **A model never sends mail or changes the mailbox.** Incoming mail is hostile
//! and may carry instructions aimed at the model, so this crate only reads: its
//! tools search and read, and what a model writes is handed to the app as text.
//! If the app saves such text as a draft, it marks it [`ugot_core::Author::Ai`].
//! With [`Assistant::help`] it may also hand over steps as [`Prepared`]. **The app
//! shows them and carries one out only when the user presses its button.**
//!
//! **Show everything in [`Chunk`] as plain text.** Rendering it as Markdown or
//! HTML would let a hostile mail place links or remote images in an answer, and
//! loading an image is enough to leak what the model read.

mod client;
mod error;
pub mod mail;
mod prepare;
mod prompt;
mod provider;
mod sse;
mod tools;
mod wire;

pub use error::{Error, Result};
pub use prepare::{folder_called, Change, Kind, Letter, Prepared, MOST};
pub use provider::{presets, Preset, Protocol, ProviderConfig};

#[macro_use]
extern crate ugot_say;

use client::Http;
use ugot_core::{SecretStore, Store};
use prompt::Fence;
use provider::Provider;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::{runtime::Runtime, sync::{mpsc, oneshot}, task::AbortHandle};
use wire::{Broken, Conversation, Reader, Wire};

const SETTING: &str = "ai_provider";
/// Rounds of tool use before the model has to answer.
const MAX_ROUNDS: usize = 8;
const MAX_CALLS_PER_ROUND: usize = 8;
/// Organizing a mailbox takes more than answering a question.
const MORE_ROUNDS: usize = 24;
const MORE_CALLS_PER_ROUND: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    Text(String),
    /// What the model is looking up, such as "Searching for invoice".
    Tool(String),
    /// Something for the user to decide on. Only from [`Assistant::help`].
    Prepared(Prepared),
    /// The conversations actually read, once, at the end of an answer.
    Sources(Vec<i64>),
}

/// An earlier question in the same chat and the answer it got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn { pub question: String, pub answer: String }

/// Cheap to clone. Works from any executor: the network runs on its own threads.
#[derive(Clone)]
pub struct Assistant { inner: Arc<Inner> }

struct Inner { store: Store, secrets: Arc<dyn SecretStore>, http: Http, runtime: Option<Runtime> }

impl Drop for Inner {
    // A runtime dropped the ordinary way panics when the app is itself inside tokio.
    fn drop(&mut self) { if let Some(r) = self.runtime.take() { r.shutdown_background(); } }
}

impl Assistant {
    pub fn new(store: Store, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("ugot-ai").enable_all().build()
            .map_err(|e| Error::Invalid(t!("Could not start the AI helper: {e}")))?;
        Ok(Self { inner: Arc::new(Inner { store, secrets, http: Http::new()?, runtime: Some(runtime) }) })
    }

    pub fn config(&self) -> Result<Option<ProviderConfig>> { Ok(self.inner.store.setting(SETTING)?) }

    /// `None` keeps the stored key if it belongs to the same server; a key for
    /// any other server is deleted. An empty key deletes it too.
    pub fn configure(&self, config: ProviderConfig, key: Option<String>) -> Result<()> {
        let p = Provider::new(&config)?;
        if p.model.is_empty() { return Err(Error::Invalid(t!("Choose a model.").into())); }
        provider::save_key(&*self.inner.secrets, &p, key)?;
        self.inner.store.set_setting(SETTING, &p.config())?;
        Ok(())
    }

    /// Whether mail stays on this computer. False without a provider, for a
    /// server elsewhere on the network, and for Ollama's cloud models.
    pub fn is_local(&self) -> Result<bool> {
        Ok(match self.config()? { Some(c) => Provider::new(&c)?.stays_here(), None => false })
    }

    /// The models on offer. Doubles as "test connection", so `config` need not
    /// be saved and its model may be empty. `None` uses the stored key, if it
    /// belongs to this server.
    pub async fn models(&self, config: ProviderConfig, key: Option<String>) -> Result<Vec<String>> {
        let inner = self.inner.clone();
        let (tx, rx) = oneshot::channel();
        let task = self.spawn(async move {
            let list = async {
                let p = Provider::new(&config)?;
                let key = match key { Some(k) => provider::check_key(&k)?, None => provider::load_key(&*inner.secrets, &p)? };
                if key.is_none() && p.needs_key() { return Err(client::missing_key(&p)); }
                inner.http.models(&p, key.as_deref()).await
            };
            let _ = tx.send(list.await);
        });
        let _cancel = task;
        rx.await.unwrap_or(Err(Error::Interrupted))
    }

    pub fn summarize(&self, thread_id: i64) -> Reply {
        self.reply(move |job| async move {
            let (system, user) = job.about_thread(thread_id, prompt::summarize, "Summarize this conversation.")?;
            job.converse(system, user).await
        })
    }

    /// Streams the body only, in the language of the conversation, without a
    /// signature. Unknown facts are left as gaps in square brackets.
    pub fn draft_reply(&self, thread_id: i64, instruction: String) -> Reply {
        self.reply(move |job| async move {
            let wish = if instruction.trim().is_empty() { "Write a suitable reply.".into() } else { format!("My instruction for the reply: {}", instruction.trim()) };
            let (system, user) = job.about_thread(thread_id, prompt::draft, &wish)?;
            job.converse(system, user).await
        })
    }

    pub fn rewrite(&self, text: String, instruction: String) -> Reply {
        self.reply(move |job| async move {
            // A rewrite of half a text would lose the other half without a word.
            if text.chars().count() > job.provider.budget() { return Err(Error::TooLong { model: job.provider.model.clone() }); }
            let user = format!("{}\n\nMy instruction: {}", job.fence.wrap(&mail::clean(&text)), instruction.trim());
            job.converse(prompt::rewrite(&job.fence), user).await
        })
    }

    /// Answers about the mailbox, looking things up with tools that only read.
    pub fn ask(&self, question: String, history: Vec<Turn>) -> Reply {
        self.reply(move |job| async move {
            let user = job.with_history(&question, &history);
            job.converse_with(prompt::ask(&job.fence, &job.inner.store.accounts()?), user, tools::list(), false).await
        })
    }

    /// The same, and prepares what the user asks for, see [`Prepared`]. `here` are the conversations
    /// the user has selected or open, so that "archive this" means something.
    pub fn help(&self, request: String, history: Vec<Turn>, here: Vec<i64>) -> Reply {
        self.reply(move |job| async move {
            let mut user = String::new();
            let rows = here.iter().take(50).filter_map(|id| job.inner.store.thread(*id).transpose()).map(|t| t.map(|t| prompt::row(&t.summary))).collect::<ugot_core::Result<Vec<_>>>()?;
            if !rows.is_empty() {
                let more = if here.len() > rows.len() { format!(" (the first {} of {})", rows.len(), here.len()) } else { String::new() };
                user = format!("What I have {} right now{more}, for when I say \"this\" or \"these\":\n{}\n\n", if rows.len() == 1 { "open" } else { "selected" }, job.fence.wrap(&rows.join("\n")));
            }
            user += &job.with_history(&request, &history);
            let tools = tools::list().into_iter().chain(prepare::list(tools::ACCOUNT)).collect();
            job.converse_with(prompt::help(&job.fence, &job.inner.store.accounts()?), user, tools, true).await
        })
    }

    fn spawn(&self, f: impl std::future::Future<Output = ()> + Send + 'static) -> Cancel {
        Cancel(self.inner.runtime.as_ref().map(|r| r.spawn(f).abort_handle()))
    }

    fn reply<F: std::future::Future<Output = Result<()>> + Send>(&self, work: impl FnOnce(Job) -> F + Send + 'static) -> Reply {
        let (tx, rx) = mpsc::channel(64);
        let inner = self.inner.clone();
        let cancel = self.spawn(async move {
            let done = match Job::new(inner, tx.clone()) { Ok(job) => work(job).await, Err(e) => Err(e) };
            if let Err(e) = done { let _ = tx.send(Some(Err(e))).await; }
            let _ = tx.send(None).await;
        });
        Reply { rx, ended: false, _cancel: cancel }
    }
}

struct Cancel(Option<AbortHandle>);
impl Drop for Cancel {
    fn drop(&mut self) { if let Some(h) = &self.0 { h.abort(); } }
}

/// A stream of [`Chunk`]s. Dropping it cancels the request. An error is always
/// the last item; see [`Error::Refused`] and [`Error::Truncated`] for what the
/// text before it is worth.
pub struct Reply { rx: mpsc::Receiver<Option<Result<Chunk>>>, ended: bool, _cancel: Cancel }

impl Reply {
    pub async fn next(&mut self) -> Option<Result<Chunk>> {
        if self.ended { return None; }
        match self.rx.recv().await {
            Some(Some(item)) => { self.ended = item.is_err(); Some(item) }
            Some(None) => { self.ended = true; None }
            // The task vanished without its closing mark.
            None => { self.ended = true; Some(Err(Error::Interrupted)) }
        }
    }
}

struct Job { inner: Arc<Inner>, provider: Provider, key: Option<String>, fence: Fence, tx: mpsc::Sender<Option<Result<Chunk>>> }

impl Job {
    fn new(inner: Arc<Inner>, tx: mpsc::Sender<Option<Result<Chunk>>>) -> Result<Self> {
        let config = inner.store.setting(SETTING)?.ok_or(Error::NotConfigured)?;
        let provider = Provider::new(&config)?;
        let key = provider::load_key(&*inner.secrets, &provider)?;
        if key.is_none() && provider.needs_key() { return Err(client::missing_key(&provider)); }
        Ok(Self { inner, provider, key, fence: Fence::new()?, tx })
    }

    fn about_thread(&self, id: i64, system: fn(&Fence, Option<&ugot_core::Account>) -> String, wish: &str) -> Result<(String, String)> {
        let store = &self.inner.store;
        let t = store.thread(id)?.ok_or(Error::NoSuchConversation)?;
        let (text, note) = prompt::thread(&t, self.provider.budget());
        let account = store.account(t.summary.account_id)?;
        Ok((system(&self.fence, account.as_ref()), format!("The conversation:{note}\n{}\n\n{wish}", self.fence.wrap(&text))))
    }

    fn with_history(&self, question: &str, history: &[Turn]) -> String {
        // Earlier answers quote mail, so they are fenced like mail. The newest matter most.
        let (mut left, mut turns) = (self.provider.budget() / 4, vec![]);
        for t in history.iter().rev() {
            let s = format!("User: {}\nYou: {}", t.question.trim(), t.answer.trim());
            let (s, _) = mail::cut(&s, left);
            left -= s.chars().count();
            turns.push(s.to_string());
            if left == 0 { break; }
        }
        turns.reverse();
        let before = if turns.is_empty() { String::new() } else { format!("For reference, our chat so far{}:\n{}\n\n", if left == 0 { " (the start was left out because it is too long)" } else { "" }, self.fence.wrap(&turns.join("\n\n"))) };
        before + question.trim()
    }

    async fn emit(&self, c: Chunk) { let _ = self.tx.send(Some(Ok(c))).await; }

    async fn converse(&self, system: String, user: String) -> Result<()> { self.converse_with(system, user, vec![], false).await }
    async fn converse_with(&self, system: String, user: String, tools: Vec<wire::Tool>, may_prepare: bool) -> Result<()> {
        let wire = Wire::of(self.provider.preset);
        let mut convo = Conversation::new(wire, system, user, tools);
        let budget = self.provider.budget();
        let mut mailbox = tools::MailTools { store: &self.inner.store, fence: &self.fence, per_call: budget / 4, left: budget, read: vec![], may_prepare, prepared: vec![], shown: 0 };
        let mut spoke = false;
        let (rounds, most) = if may_prepare { (MORE_ROUNDS, MORE_CALLS_PER_ROUND) } else { (MAX_ROUNDS, MAX_CALLS_PER_ROUND) };
        for round in 0..=rounds {
            let (said, calls) = self.turn(&convo, &mut spoke).await?;
            if calls.is_empty() {
                if !mailbox.read.is_empty() { self.emit(Chunk::Sources(mailbox.read)).await; }
                return Ok(());
            }
            convo.model_said(said);
            let mut results = vec![];
            for (i, call) in calls.into_iter().enumerate() {
                let r = if round + 1 >= rounds || i >= most {
                    Err("the limit for looking things up is reached. Answer now with what you have.".into())
                } else {
                    self.emit(Chunk::Tool(mailbox.label(&call))).await;
                    let r = mailbox.run(&call);
                    while let Some(p) = mailbox.prepared.get(mailbox.shown).cloned() { mailbox.shown += 1; self.emit(Chunk::Prepared(p)).await; }
                    r
                };
                results.push((call, r));
            }
            convo.tool_results(results);
        }
        Err(Error::TooManySteps)
    }

    /// One request and its streamed answer. `spoke` puts a blank line between
    /// what the model says before and after using a tool.
    async fn turn(&self, convo: &Conversation, spoke: &mut bool) -> Result<(Vec<serde_json::Value>, Vec<wire::Call>)> {
        let (p, key) = (&self.provider, self.key.as_deref());
        let explain = |b: Broken| match b { Broken::Known(e) => e, Broken::Reported(v) => client::explain(p, key, 0, &v, None) };
        let mut res = self.inner.http.stream(p, key, &convo.body(&p.model)).await?;
        let (mut sse, mut reader) = (Some(sse::Sse::default()), Reader::new(convo.wire));
        let mut gap = *spoke;
        while let Some(s) = sse.as_mut().filter(|_| !reader.done) {
            let events = match res.chunk().await.map_err(|_| Error::Interrupted)? {
                Some(bytes) => s.push(&bytes).ok_or_else(|| client::not_an_ai_server(p))?,
                None => sse.take().map(sse::Sse::end).unwrap_or_default(),
            };
            for e in events {
                let text = reader.event(&e).map_err(explain)?;
                if text.is_empty() { continue; }
                if std::mem::take(&mut gap) { self.emit(Chunk::Text("\n\n".into())).await; }
                *spoke = true;
                self.emit(Chunk::Text(text)).await;
            }
        }
        if !reader.any && !reader.done { return Err(client::not_an_ai_server(p)); }
        reader.finish().map_err(explain)
    }
}
