//! What the user asked to be checked, and how that very check goes. Only an attempt that began after the question answers it.

use crate::{lock, one_line, Error, Shared};
use ugot_core::{health::State, now_ms, Role};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The account has not come to it yet.
    Waiting,
    /// With the folder and its name, where one is read at a time.
    Checking(Option<(Role, String)>),
    /// In step with its server. `but` tells what could not be brought in step.
    Done { but: Option<String> },
    Failed { state: State, detail: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check { pub step: Step, /// Messages that came to the inbox since the question.
    pub new: usize, /// When the server last got us further.
    pub moved: i64 }
impl Check { pub fn over(&self) -> bool { matches!(self.step, Step::Done { .. } | Step::Failed { .. }) } }

impl Shared {
    /// Before the account is woken, so that no attempt can slip in between.
    pub(crate) fn check_asked(&self, id: i64) {
        let mut all = lock(&self.checks);
        let new = all.get(&id).filter(|c| !c.over()).map_or(0, |c| c.new);
        all.insert(id, Check { step: Step::Waiting, new, moved: now_ms() });
    }
    /// The answer without a try, for what is left alone until the user acts.
    pub(crate) fn check_refused(&self, id: i64, state: State, detail: String) { lock(&self.checks).insert(id, Check { step: Step::Failed { state, detail }, new: 0, moved: now_ms() }); }
    fn checking(&self, id: i64, f: impl FnOnce(&mut Check)) { if let Some(c) = lock(&self.checks).get_mut(&id).filter(|c| !c.over()) { f(c) } }

    /// An attempt begins, or the next round of one. A new line to a silent server is no progress.
    pub(crate) fn check_begins(&self, id: i64) { self.checking(id, |c| { if c.step == Step::Waiting { c.moved = now_ms(); } c.step = Step::Checking(None); }); }
    pub(crate) fn check_at(&self, id: i64, role: Role, name: &str) { self.checking(id, |c| if let Step::Checking(at) = &mut c.step { *at = Some((role, name.into())); c.moved = now_ms(); }); }
    pub(crate) fn check_moves(&self, id: i64) { self.checking(id, |c| if c.step != Step::Waiting { c.moved = now_ms(); }); }
    pub(crate) fn check_brings(&self, id: i64) { self.checking(id, |c| c.new += 1); }
    pub(crate) fn check_done(&self, id: i64, but: Option<String>) { self.checking(id, |c| if c.step != Step::Waiting { (c.step, c.moved) = (Step::Done { but }, now_ms()); }); }
    pub(crate) fn check_failed(&self, id: i64, e: &Error) { self.check_ends(id, e, false) }
    /// No attempt follows until the user acts, so this one also answers what was asked after it began.
    pub(crate) fn check_stops(&self, id: i64, e: &Error) { self.check_ends(id, e, true) }
    fn check_ends(&self, id: i64, e: &Error, all: bool) {
        let state = self.state_of(e);
        self.checking(id, |c| if all || c.step != Step::Waiting { (c.step, c.moved) = (Step::Failed { state, detail: one_line(&e.to_string(), 400) }, now_ms()); });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Engine};
    use ugot_core::{MemorySecrets, Store};

    #[test]
    fn only_what_began_after_the_question_answers_it() {
        let e = Engine::start(Store::open_in_memory().unwrap(), std::sync::Arc::new(MemorySecrets::default()), Config::default()).unwrap();
        let s = &e.inner.shared;
        let now = || e.checks()[&1].clone();
        s.check_begins(1); s.check_done(1, None);
        assert!(e.checks().is_empty(), "nobody asked");
        s.check_asked(1);
        // The rest of an attempt that ran already, with news that count all the same.
        s.check_at(1, Role::Inbox, ""); s.check_brings(1); s.check_done(1, None); s.check_failed(1, &Error::Closed);
        assert_eq!((now().step, now().new), (Step::Waiting, 1));
        s.check_begins(1); s.check_at(1, Role::Folder, "Travel");
        assert_eq!(now().step, Step::Checking(Some((Role::Folder, "Travel".into()))));
        // A new line to a server that says nothing.
        let moved = now().moved;
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.check_begins(1);
        assert_eq!((now().step, now().moved), (Step::Checking(None), moved));
        s.check_failed(1, &Error::Busy("later".into()));
        assert_eq!(now().step, Step::Failed { state: State::Busy, detail: "later".into() });
        // The next attempts go on by themselves, but this question is answered.
        s.check_begins(1); s.check_brings(1); s.check_done(1, None);
        assert_eq!((now().step, now().new), (Step::Failed { state: State::Busy, detail: "later".into() }, 1));
        s.check_asked(1);
        assert_eq!((now().step, now().new), (Step::Waiting, 0));
        // Refused while the question came: nothing is tried again by itself, so waiting for it would never end.
        s.check_stops(1, &Error::SignIn("wrong password".into()));
        assert!(matches!(now().step, Step::Failed { state: State::SignIn, .. }));
        e.shutdown();
    }
}
