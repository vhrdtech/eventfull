//! Questions whose answers take longer than a turn: each is a piece of work that the application runs.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_marks_api::limits::{ANSWER_MAX, QUESTION_MAX, QUESTIONS_MAX};
use eventfull_marks_api::{QuestionEnd, QuestionId};
use eventfull_query::{Budget, QueryError, Source};
use eventfull_source::{NotTaken, Question};

/// What is called when an answer is there.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// The open questions of one window.
#[derive(Debug, Default)]
pub struct Questions {
    open: BTreeMap<QuestionId, Arc<Open>>,
    waiting: VecDeque<(QuestionId, Question)>,
}

#[derive(Debug, Default)]
struct Open {
    stop: Arc<AtomicBool>,
    answer: Mutex<Option<Result<String, QuestionEnd>>>,
}

impl Open {
    fn lock(&self) -> MutexGuard<'_, Option<Result<String, QuestionEnd>>> {
        self.answer.lock().expect("no panic while it is held")
    }
}

impl Questions {
    /// Takes `question` as `id`.
    ///
    /// # Errors
    ///
    /// Two are open, or its text is too long.
    pub fn ask(&mut self, id: QuestionId, question: Question) -> Result<(), NotTaken> {
        if question.text.len() > QUESTION_MAX {
            return Err(NotTaken::TooLarge);
        }
        if self.open.len() >= QUESTIONS_MAX || self.open.contains_key(&id) {
            return Err(NotTaken::Busy);
        }
        self.open.insert(id, Arc::default());
        self.waiting.push_back((id, question));
        Ok(())
    }

    /// The next one to work on. `wake` is called when its answer is there.
    pub fn work(&mut self, source: &Arc<Source>, wake: Option<Wake>) -> Option<QuestionWork> {
        loop {
            let (id, question) = self.waiting.pop_front()?;
            // one stopped before its work began is open no more
            if let Some(open) = self.open.get(&id) {
                return Some(QuestionWork {
                    id,
                    source: Arc::clone(source),
                    question,
                    open: Arc::clone(open),
                    wake,
                });
            }
        }
    }

    /// Whether `id` is open.
    pub fn is_open(&self, id: QuestionId) -> bool {
        self.open.contains_key(&id)
    }

    /// Those open, in order of number.
    pub fn open(&self) -> impl Iterator<Item = QuestionId> + '_ {
        self.open.keys().copied()
    }

    /// The answer to `id`, which is then open no more; None while there is none.
    pub fn take(&mut self, id: QuestionId) -> Option<Result<String, QuestionEnd>> {
        let answer = self.open.get(&id)?.lock().take()?;
        self.open.remove(&id);
        Some(answer)
    }

    /// Stops `id`: its work ends soon, and its answer goes nowhere.
    pub fn stop(&mut self, id: QuestionId) {
        // it waits no more: one who asks and stops again and again keeps nothing here
        self.waiting.retain(|(waiting, _)| *waiting != id);
        if let Some(open) = self.open.remove(&id) {
            open.stop.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Questions {
    fn drop(&mut self) {
        self.open.values().for_each(|o| o.stop.store(true, Ordering::Relaxed));
    }
}

/// The work on one question, to be run on any thread but one that draws.
pub struct QuestionWork {
    id: QuestionId,
    source: Arc<Source>,
    question: Question,
    open: Arc<Open>,
    wake: Option<Wake>,
}

impl std::fmt::Debug for QuestionWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuestionWork").field("question", &self.question).finish_non_exhaustive()
    }
}

impl QuestionWork {
    /// Its number, which only its window knows it by.
    pub(crate) fn id(&self) -> QuestionId {
        self.id
    }

    /// Stops it, from another thread, when it is set.
    pub fn stopper(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.open.stop)
    }

    /// Finds the answer. It may read many files.
    pub fn run(self) {
        let answer = self.answer();
        *self.open.lock() = Some(answer);
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    fn answer(&self) -> Result<String, QuestionEnd> {
        let question: eventfull_query::Question = serde_json::from_str(&self.question.text).map_err(|_json| QuestionEnd::NotFound)?;
        let budget = Budget {
            items_max: self.question.items.get(),
            values_max: self.question.values.get(),
            cancel: Some(Arc::clone(&self.open.stop)),
        };
        // no text of an error goes out: it may name a file, or what may not be seen
        let answer = self.source.ask_within(&question, &budget).map_err(|e| match e {
            QueryError::Cancelled => QuestionEnd::Stopped,
            QueryError::Open { .. } | QueryError::Store(_) => QuestionEnd::Failed,
            _ => QuestionEnd::NotFound,
        })?;
        let text = serde_json::to_string(&answer).map_err(|_json| QuestionEnd::Failed)?;
        within(text)
    }
}

/// The answer `text`, unless it is larger than one may be.
fn within(text: String) -> Result<String, QuestionEnd> {
    if text.len() > ANSWER_MAX {
        Err(QuestionEnd::TooLarge)
    } else {
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_has_its_size_at_most() {
        assert_eq!(within("x".repeat(ANSWER_MAX)).map(|t| t.len()), Ok(ANSWER_MAX));
        assert_eq!(within("x".repeat(ANSWER_MAX + 1)), Err(QuestionEnd::TooLarge));
    }
}
