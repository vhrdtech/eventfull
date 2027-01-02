//! The messages of a link.

use eventfull_core::{RunId, TrackId};
use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_version::WireVersion;

use crate::ask::Ask;
#[cfg(feature = "std")]
use crate::ask::AskOwned;
#[cfg(feature = "std")]
use crate::page::PageOwned;
use crate::page::{At, Page, SessionId, Stamp};

/// An ask of one link, numbered by the window; never used again.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct AskId(pub u64);

/// A view of a window: a timeline, a table, a player.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ViewId(pub u32);

/// A question of one link, numbered by the window; never used again.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct QuestionId(pub u64);

/// A call of one link, numbered by the window; never used again.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CallId(pub u64);

/// A message of the window.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Up<'i> {
    /// Its number, from 1, each one more than that before.
    pub number: u64,
    /// The number of the last message taken from the other side, none left out before it.
    pub taken: u64,
    /// What it says.
    pub body: UpBody<'i>,
}

/// What a window says.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum UpBody<'i> {
    /// Nothing but [Up::taken].
    Taken,
    /// The first message.
    Hello(Hello<'i>),
    /// What a view shows now.
    Want(Want<'i>),
    /// A question about the project.
    Question(QuestionAsk<'i>),
    /// The answer to a question is no longer wanted.
    Stop(QuestionId),
    /// A request to the application.
    Call(CallAsk<'i>),
}

/// A message of the home.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Down<'i> {
    /// Its number, from 1, each one more than that before.
    pub number: u64,
    /// The number of the last message taken from the other side, none left out before it.
    pub taken: u64,
    /// What it says.
    pub body: DownBody<'i>,
}

/// What a home says.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum DownBody<'i> {
    /// Nothing but [Down::taken].
    Taken,
    /// The first message.
    Hello(Hello<'i>),
    /// What the window may do besides asking, when it changed.
    May(May),
    /// A part of an answer.
    Page(Page<'i>),
    /// Something changed.
    News(News<'i>),
    /// A part of the answer to a question.
    Question(QuestionPart<'i>),
    /// A call ended.
    Called(Called<'i>),
    /// The last message, and why.
    Bye(Bye),
}

/// How a side begins. A side whose contract of the marks has another line goes no further.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Hello<'i> {
    /// The contracts that the side speaks, each once.
    pub contracts: RefVec<'i, Contract<'i>>,
    /// The largest message that it takes.
    pub message: Fixed<Byte, One, u32>,
    /// The most bytes sent to it that it has not taken yet.
    pub on_the_way: Fixed<Byte, One, u32>,
    /// The opening of the project, from a home.
    pub session: Option<SessionId>,
    /// What the window may do besides asking, from a home.
    pub may: May,
}

/// A contract of a side.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Contract<'i> {
    /// Its crate.
    pub name: &'i str,
    /// Its wire version. Within a stable line the lower revision of both sides is spoken.
    pub wire: WireVersion,
    /// The hash of its definition. On line 0, whose design is open, both sides need the same one.
    pub hash: Option<[u8; 8]>,
}

/// What a window may do besides asking.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct May {
    /// Ask questions.
    pub question: bool,
    /// Make calls.
    pub call: bool,
}

/// What a view shows now: it takes the place of what the view wanted before. An ask in neither list is dropped.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Want<'i> {
    /// The view.
    pub view: ViewId,
    /// Asks of this view made before whose answers are not whole yet and still wanted.
    pub keep: RefVec<'i, AskId>,
    /// New ones, answered in this order.
    pub asks: RefVec<'i, NewAsk<'i>>,
}

/// A new ask.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct NewAsk<'i> {
    /// Its number.
    pub id: AskId,
    /// What the asker holds: one for the answer, or for items one per lane in the order of the lanes. Empty: nothing.
    pub held: RefVec<'i, Option<Stamp>>,
    /// The ask.
    pub ask: Ask<'i>,
}

/// What changed since the last news. It has no data: what is shown is asked for again.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct News<'i> {
    /// The version now.
    pub at: At,
    /// Tracks whose data or layers moved.
    pub tracks: Moved<'i>,
    /// Runs that began, ended or went.
    pub runs: RunMoved<'i>,
    /// A lane, a clock or a map came, went or changed.
    pub lanes: bool,
    /// An entry was made in the project: user items, and what it counts, may have moved.
    pub project: bool,
}

/// Tracks that moved.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum Moved<'i> {
    /// Any may have.
    Any,
    /// These.
    Of(RefVec<'i, TrackId>),
}

/// Runs that moved.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum RunMoved<'i> {
    /// Any may have.
    Any,
    /// These.
    Of(RefVec<'i, RunId>),
}

/// A question: of `eventfull_query`, as JSON.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct QuestionAsk<'i> {
    /// Its number.
    pub id: QuestionId,
    /// The question.
    pub question: &'i str,
    /// The most items to read for it.
    pub items: Count<Item, u64>,
    /// The most values to read for it.
    pub values: Count<Item, u64>,
}

/// A part of the answer to a question.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct QuestionPart<'i> {
    /// The question.
    pub id: QuestionId,
    /// Whether another part follows.
    pub end: QuestionEnd,
    /// The next bytes of the answer, which is JSON.
    pub bytes: RefVec<'i, u8>,
}

/// What follows a part of an answer to a question.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum QuestionEnd {
    /// Another part.
    More,
    /// Nothing: the answer is whole.
    Whole,
    /// The window may not ask it.
    NotAllowed,
    /// It is no question, or finds nothing.
    NotFound,
    /// Its answer is larger than one may be.
    TooLarge,
    /// It took longer than it may, or the window stopped it.
    Stopped,
    /// As many questions as may be are open.
    Busy,
    /// The project did not read.
    Failed,
}

/// A request to the application: an edit, a device. What the bytes mean is the application's.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct CallAsk<'i> {
    /// Its number.
    pub id: CallId,
    /// The request.
    pub bytes: RefVec<'i, u8>,
}

/// The end of a call.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Called<'i> {
    /// The call.
    pub id: CallId,
    /// How it ended.
    pub end: CallEnd<'i>,
}

/// How a call ended.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum CallEnd<'i> {
    /// It was done, and answers from this version on show it.
    Done {
        /// The version, as the window counts.
        at: At,
        /// What the application answers.
        bytes: RefVec<'i, u8>,
    },
    /// The application refused it, and says why in bytes of its own.
    Refused(RefVec<'i, u8>),
    /// The window may not call.
    NotAllowed,
    /// As many calls as may be are open.
    Busy,
}

/// Why a link ends.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Bye {
    /// The project was closed, or the right to see it was taken back.
    Closed,
    /// The two sides speak no common line of the contract.
    OtherLine,
    /// The other side broke the contract.
    Broken,
    /// As many windows as may be are connected.
    Full,
}
