//! The source of a window in the program that has the project open.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_marks_api::limits::VIEWS_MAX;
use eventfull_marks_api::{AskId, AskOwned, At, CallId, May, MovedOwned, NewsOwned, QuestionId, Refusal, RunMovedOwned, SessionId, ViewId};
use eventfull_query::Source;
use eventfull_source::{Answer, CallGot, Collect, Got, Held, Here, LinkState, NewsLog, NotTaken, Question, QuestionGot, Seen, ViewSource};
use eventfull_store::Store;
use exact_units::{Bytes, Nanos};

use crate::answerer::Answerer;
use crate::calls::{CallCame, Calls};
use crate::questions::{QuestionWork, Questions};

/// A [ViewSource] over a store of this program.
///
/// Its answers are those of an [Answerer], page by page, so a window here and one on another PC see the same. An answer
/// is read when a view gets it, and read again only when something it may hold moved.
pub struct LocalSource {
    answerer: Answerer,
    asked: Arc<Source>,
    may: May,
    state: Mutex<State>,
    wake: Arc<Wakes>,
}

/// Who is told of something new.
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Wakes(Mutex<Option<Wake>>);

impl Wakes {
    fn wake(&self) {
        // called without the lock, as it may set another
        let wake = self.0.lock().expect("no panic while it is held").clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[derive(Default)]
struct State {
    views: BTreeMap<ViewId, Vec<Arc<AskOwned>>>,
    answers: Vec<Kept>,
    log: NewsLog,
    asks: u64,
    numbers: u64,
    questions: Questions,
    calls: Calls,
}

/// The answer to an ask that a view wants.
struct Kept {
    ask: Arc<AskOwned>,
    at: Option<At>,
    answer: Option<Arc<Answer>>,
    /// Something it may hold moved since
    is_old: bool,
}

impl std::fmt::Debug for LocalSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalSource")
            .field("answerer", &self.answerer)
            .field("may", &self.may)
            .finish_non_exhaustive()
    }
}

impl LocalSource {
    /// Over `store`, opened as `session`: a number that no other opening of the project ever had. The window may do what
    /// `may` says: the application takes its calls by [call_came](Self::call_came), and runs its questions by
    /// [work](Self::work).
    pub fn new(store: Arc<Store>, session: SessionId, may: May) -> Self {
        let asked = Arc::new(Source::of(Arc::clone(&store)));
        // an answer is read whole at once: none stays open
        let answerer = Answerer::new(store, session, 1, Nanos::new(0));
        let wake = Arc::new(Wakes::default());
        let to = Arc::clone(&wake);
        answerer.on_change(Arc::new(move || to.wake()));
        Self { answerer, asked, may, state: Mutex::default(), wake }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no panic while it is held")
    }

    /// The version now: answers of it have every edit made so far.
    pub fn at(&self) -> At {
        self.answerer.at()
    }

    /// The next question to work on, on a thread of the application.
    pub fn work(&self) -> Option<QuestionWork> {
        let wake = Arc::clone(&self.wake);
        self.lock().questions.work(&self.asked, Some(Arc::new(move || wake.wake())))
    }

    /// The next call of the window.
    pub fn call_came(&self) -> Option<CallCame> {
        self.lock().calls.came()
    }

    /// Ends call `id`. False when it is not open.
    pub fn end_call(&self, id: CallId, end: CallGot) -> bool {
        let is_open = self.lock().calls.end(id, end);
        self.wake.wake();
        is_open
    }

    /// Takes in what moved.
    fn catch_up(&self, state: &mut State) {
        let (at, moves) = self.answerer.moves();
        if moves.is_none() {
            return;
        }
        let news = moves.news(at);
        for kept in &mut state.answers {
            if concerns(&news, &kept.ask) {
                kept.is_old = true;
            } else if !kept.is_old {
                kept.at = Some(at);
            }
        }
        state.log.add(&news);
    }

    /// The answer to `ask` now; None when it can't be read whole now.
    fn read(&self, id: AskId, ask: &Arc<AskOwned>, before: Option<&Arc<Answer>>) -> Option<(At, Arc<Answer>)> {
        let now = Nanos::new(0);
        let stamps = before.map(|b| b.stamps()).unwrap_or_default();
        let mut giving = self.answerer.begin(id, ask, &stamps, now);
        let mut collect = Collect::new(Arc::clone(ask), before.cloned());
        while let Some(page) = self.answerer.next(&mut giving, now) {
            match collect.take(page, Bytes::new(0)) {
                Ok(None) => {}
                Ok(whole) => return whole,
                Err(wrong) => {
                    debug_assert!(false, "a page of this program is not what was asked for: {wrong}");
                    return None;
                }
            }
        }
        None
    }
}

/// Whether the answer to `ask` may be another one after `news`.
pub(crate) fn concerns(news: &NewsOwned, ask: &AskOwned) -> bool {
    let has_runs = !matches!(&news.runs, RunMovedOwned::Of(runs) if runs.is_empty());
    match ask {
        AskOwned::Clocks(_) | AskOwned::Tracks(_) | AskOwned::Types(_) => news.lanes,
        AskOwned::Project | AskOwned::Runs(_) => news.project || news.lanes || has_runs,
        AskOwned::User(_) => news.project || news.lanes,
        AskOwned::Items(ask) => match &news.tracks {
            MovedOwned::Of(tracks) => {
                let moved: BTreeSet<_> = tracks.iter().collect();
                news.lanes || ask.lanes.iter().any(|l| moved.contains(&l.track))
            }
            _ => true,
        },
        AskOwned::Unknown(_) => false,
    }
}

impl ViewSource for LocalSource {
    fn want(&self, view: ViewId, asks: &[Arc<AskOwned>]) {
        let mut state = self.lock();
        self.catch_up(&mut state);
        let State { views, answers, .. } = &mut *state;
        if asks.is_empty() {
            views.remove(&view);
        } else if views.contains_key(&view) || views.len() < VIEWS_MAX {
            views.insert(view, asks.to_vec());
        }
        let wanted: Vec<&Arc<AskOwned>> = views.values().flatten().collect();
        answers.retain(|k| wanted.contains(&&k.ask));
        for ask in wanted {
            if answers.iter().all(|k| k.ask != *ask) {
                answers.push(Kept { ask: Arc::clone(ask), at: None, answer: None, is_old: true });
            }
        }
    }

    fn get(&self, ask: &AskOwned) -> Got {
        let mut state = self.lock();
        self.catch_up(&mut state);
        let State { answers, asks, .. } = &mut *state;
        let Some(kept) = answers.iter_mut().find(|k| *k.ask == *ask) else {
            return Got { here: Here::NotWanted, at: None, answer: None };
        };
        if kept.is_old {
            *asks += 1;
            let read = match ask.check() {
                Ok(()) => self.read(AskId(*asks), &kept.ask, kept.answer.as_ref()),
                Err(bad) => Some((self.at(), Arc::new(Answer { stamp: None, cut: false, held: Held::Refused(bad.refusal()) }))),
            };
            // while the project moves on, the answer before is the better one
            let passes = |a: &Answer| matches!(a.refused(), Some(Refusal::Moving | Refusal::VersionGone));
            if let Some((at, answer)) = read.filter(|(_, a)| !passes(a)) {
                (kept.at, kept.answer, kept.is_old) = (Some(at), Some(answer), false);
            }
        }
        let here = match (&kept.answer, kept.is_old) {
            (Some(_), false) => Here::Whole,
            (Some(_), true) => Here::Old,
            (None, _) => Here::Loading,
        };
        Got { here, at: kept.at, answer: kept.answer.clone() }
    }

    fn news(&self, seen: &mut Seen) -> Option<NewsOwned> {
        let mut state = self.lock();
        self.catch_up(&mut state);
        state.log.since(seen)
    }

    fn on_news(&self, wake: Wake) {
        *self.wake.0.lock().expect("no panic while it is held") = Some(wake);
    }

    fn may(&self) -> May {
        self.may
    }

    fn link(&self) -> LinkState {
        LinkState::Here
    }

    fn question(&self, question: &Question) -> Result<QuestionId, NotTaken> {
        if !self.may.question {
            return Err(NotTaken::NotAllowed);
        }
        let mut state = self.lock();
        let id = QuestionId(state.numbers + 1);
        state.questions.ask(id, question.clone())?;
        state.numbers += 1;
        drop(state);
        self.wake.wake();
        Ok(id)
    }

    fn answered(&self, id: QuestionId) -> QuestionGot {
        let mut state = self.lock();
        if !state.questions.is_open(id) {
            return QuestionGot::NotOpen;
        }
        match state.questions.take(id) {
            None => QuestionGot::Waiting,
            Some(Ok(answer)) => QuestionGot::Whole(answer),
            Some(Err(end)) => QuestionGot::Ended(end),
        }
    }

    fn stop(&self, id: QuestionId) {
        self.lock().questions.stop(id);
    }

    fn call(&self, bytes: &[u8]) -> Result<CallId, NotTaken> {
        if !self.may.call {
            return Err(NotTaken::NotAllowed);
        }
        let mut state = self.lock();
        let id = CallId(state.numbers + 1);
        state.calls.call(id, bytes)?;
        state.numbers += 1;
        drop(state);
        self.wake.wake();
        Ok(id)
    }

    fn called(&self, id: CallId) -> CallGot {
        self.lock().calls.take(id)
    }
}
