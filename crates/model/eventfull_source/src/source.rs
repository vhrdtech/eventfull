//! What a window asks, whoever answers.

use std::fmt;
use std::sync::Arc;

use eventfull_marks_api::limits::ASKS_MAX;
use eventfull_marks_api::{AskOwned, At, Bye, CallId, May, NewsOwned, QuestionEnd, QuestionId, ViewId};
use exact_units::Count;
use exact_units::units::Item;

use crate::answer::Answer;
use crate::news::Seen;

/// A project, here or on another PC.
///
/// Each view says what it shows by [want](Self::want), then takes the answers by [get](Self::get) in each of its
/// frames. Calls are short: one over a link only looks at what came. One over a store of this program may read files.
pub trait ViewSource: Send + Sync {
    /// What view `view` shows now, the most important first. It takes the place of what the view wanted before; an
    /// empty list ends the view. A view past [VIEWS_MAX](eventfull_marks_api::limits::VIEWS_MAX), and an ask past
    /// [ASKS_MAX], is not taken.
    fn want(&self, view: ViewId, asks: &[Arc<AskOwned>]);

    /// The newest answer to `ask`, which some view wants.
    fn get(&self, ask: &AskOwned) -> Got;

    /// What changed since `seen`. An answer that a view wants renews itself.
    fn news(&self, seen: &mut Seen) -> Option<NewsOwned>;

    /// Calls `wake` from any thread when there is something new to look at: an answer, news, the state of the link.
    /// It takes the place of the one before.
    fn on_news(&self, wake: Arc<dyn Fn() + Send + Sync>);

    /// What the window may do besides asking.
    fn may(&self) -> May;

    /// Where the project is.
    fn link(&self) -> LinkState;

    /// Asks a question. Its answer comes by [answered](Self::answered).
    ///
    /// # Errors
    ///
    /// It can not be asked now.
    fn question(&self, question: &Question) -> Result<QuestionId, NotTaken>;

    /// The answer to a question. Once it is [QuestionGot::Whole] or [QuestionGot::Ended], it is given and forgotten.
    fn answered(&self, id: QuestionId) -> QuestionGot;

    /// The answer to a question is no longer wanted.
    fn stop(&self, id: QuestionId);

    /// Sends `bytes` to the application beside the project. What they mean is the application's own.
    ///
    /// # Errors
    ///
    /// It can not be sent now. Nothing is kept to be sent later.
    fn call(&self, bytes: &[u8]) -> Result<CallId, NotTaken>;

    /// How a call ended. Once it is another than [CallGot::Waiting], it is given and forgotten.
    fn called(&self, id: CallId) -> CallGot;
}

impl<S: ViewSource + ?Sized> ViewSource for Arc<S> {
    fn want(&self, view: ViewId, asks: &[Arc<AskOwned>]) {
        (**self).want(view, asks);
    }

    fn get(&self, ask: &AskOwned) -> Got {
        (**self).get(ask)
    }

    fn news(&self, seen: &mut Seen) -> Option<NewsOwned> {
        (**self).news(seen)
    }

    fn on_news(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        (**self).on_news(wake);
    }

    fn may(&self) -> May {
        (**self).may()
    }

    fn link(&self) -> LinkState {
        (**self).link()
    }

    fn question(&self, question: &Question) -> Result<QuestionId, NotTaken> {
        (**self).question(question)
    }

    fn answered(&self, id: QuestionId) -> QuestionGot {
        (**self).answered(id)
    }

    fn stop(&self, id: QuestionId) {
        (**self).stop(id);
    }

    fn call(&self, bytes: &[u8]) -> Result<CallId, NotTaken> {
        (**self).call(bytes)
    }

    fn called(&self, id: CallId) -> CallGot {
        (**self).called(id)
    }
}

/// The asks of a view that a source takes: each once, and no more than one view may have.
pub fn asks_of(asks: &[Arc<AskOwned>]) -> Vec<Arc<AskOwned>> {
    let mut out: Vec<Arc<AskOwned>> = Vec::new();
    for ask in asks {
        if out.len() < ASKS_MAX && !out.contains(ask) {
            out.push(Arc::clone(ask));
        }
    }
    out
}

/// An answer, and how fresh it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Got {
    /// How it stands.
    pub here: Here,
    /// The version that the answer is known to be of.
    pub at: Option<At>,
    /// The answer: while nothing of it changes, the same [Arc].
    pub answer: Option<Arc<Answer>>,
}

/// How an answer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Here {
    /// Nothing newer is known.
    Whole,
    /// Something changed, and the answer is on its way: this one is what was there before.
    Old,
    /// It is on its way for the first time.
    Loading,
    /// The other PC is not reached: what there is was true when it last was.
    Away,
    /// No view wants it: call [want](ViewSource::want) first.
    NotWanted,
}

/// Where the project is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LinkState {
    /// In this program.
    Here,
    /// On another PC, which has not answered yet.
    Connecting,
    /// On another PC, connected.
    Connected,
    /// On another PC, the link lost.
    Away,
    /// The other side ended it: connecting again the same way ends alike.
    Ended(Bye),
}

/// A question about the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// A question of `eventfull_query`, as JSON.
    pub text: String,
    /// The most items to read for it.
    pub items: Count<Item, u64>,
    /// The most values to read for it.
    pub values: Count<Item, u64>,
}

/// How a question stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionGot {
    /// No answer yet.
    Waiting,
    /// The answer, as JSON.
    Whole(String),
    /// There is none.
    Ended(QuestionEnd),
    /// The link was lost before the answer came.
    Lost,
    /// No such question is open.
    NotOpen,
}

/// How a call stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallGot {
    /// It has not ended yet.
    Waiting,
    /// It was done: answers from `at` on show it.
    Done {
        /// The version.
        at: At,
        /// What the application answers.
        bytes: Vec<u8>,
    },
    /// The application refused it, and says why.
    Refused(Vec<u8>),
    /// It was not allowed, or too many were open.
    NotTaken(NotTaken),
    /// The link was lost before it ended: it may have been done or not.
    Unknown,
    /// No such call is open.
    NotOpen,
}

/// Why a question or a call is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotTaken {
    /// The window may not.
    NotAllowed,
    /// As many as may be are open.
    Busy,
    /// It is too large.
    TooLarge,
    /// The other PC is not reached.
    Away,
}

impl fmt::Display for NotTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAllowed => "it is not allowed",
            Self::Busy => "as many as may be are open",
            Self::TooLarge => "it is too large",
            Self::Away => "the other PC is not reached",
        })
    }
}

impl std::error::Error for NotTaken {}
