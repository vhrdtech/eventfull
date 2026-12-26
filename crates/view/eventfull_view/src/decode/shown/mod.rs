//! Items of a track shown by whatever a host asks: a script, a module, a decoder built in (TL-375). All of them speak one
//! contract, `eventfull_show_api`: a batch of items goes in, their labels, colours, rows, values and cards come out.
//!
//! A [ShownBy] is what shows the items of one track. An app gives it a [ShowHost] and hands it to
//! [Decoders::show_track](super::Decoders::show_track). While a lane is laid out, the items it wants to draw are gathered,
//! and the host is asked for them together: one batch at a time, the next one with all that was wanted meanwhile. Drawing
//! never waits. An item without an answer yet is shown by its plain fields, those of the decoder the track has otherwise,
//! and the lane is laid out again once the answer is there ([Decoders::answered](super::Decoders::answered)).
//!
//! How an item is shown hangs on its bytes and flags alone. So answers are kept by them, and serve every timeline and
//! every set of [Decoders](super::Decoders) that is given the same [ShownBy].
//!
//! The first failure ends it: every item is shown by its plain fields from then on, and the lane says why
//! ([Decoder::fault](super::Decoder::fault)). An app that has a new text or a new module makes a new [ShownBy].

mod built_in;
mod decoder;
mod kept;
#[cfg(test)]
mod tests;

use std::hash::{BuildHasher as _, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_show_api::{BatchOwned, GroupBatchOwned, ShownBatchOwned, SummaryOwned, reason};
use ww_self::ApiBundleOwned;
use ww_tape::TypeRefOwned;

use super::{Decoder, TrackDecoder};
use crate::series::Digits;

pub use built_in::{BuiltIn, show_items};
pub use decoder::SUMMARY_KEPT_MAX;
use decoder::ShownDecoder;
use kept::{Kept, Under, Wanted};
pub use kept::{SHOWN_KEPT_MAX, WANTED_BYTES_MAX, WANTED_MAX};

/// Says of a reply that never came.
const NO_ANSWER: &str = "it ended without an answer";
/// Says of an answer to another question.
const OTHER_ANSWER: &str = "it answered something else than it was asked";

/// Answers how items are shown.
pub trait ShowHost: Send + Sync {
    /// Answers `ask` by `reply`, now or later and on any thread.
    ///
    /// Called while a lane is laid out, so it hands the work over and returns at once. The next batch comes after the reply.
    /// A reply that is dropped counts as a failure.
    fn ask(&self, ask: ShowAsk, reply: ShowReply);
}

/// What a host is asked.
#[derive(Debug, Clone)]
pub struct ShowAsk {
    /// The type of the items, and how they are shown otherwise.
    pub of: Arc<ShownType>,
    /// The question.
    pub what: ShowWhat,
}

/// The question of a [ShowAsk].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShowWhat {
    /// How each of these items is shown: [ShowReply::items].
    Items(BatchOwned),
    /// What the card of a group says of its items together: [ShowReply::summary].
    Summary(GroupBatchOwned),
}

/// The type of the items of a [ShowAsk].
#[derive(Debug, Clone)]
pub struct ShownType {
    /// The type, as the track names it. None for a track that names none.
    pub ty: Option<TypeRefOwned>,
    /// The definitions that the type is in, where they are known.
    pub bundle: Option<Arc<ApiBundleOwned>>,
    /// What shows the items otherwise. It reads an item's fields for a host that takes them by name
    /// ([TrackDecoder::cells]).
    pub plain: TrackDecoder,
}

/// The way back for the answer to one [ShowAsk].
#[derive(Debug)]
pub struct ShowReply {
    /// Taken by the answer.
    to: Option<Arc<Shared>>,
}

impl ShowReply {
    /// Answers how each item of the batch is shown, in its order.
    pub fn items(self, shown: ShownBatchOwned) {
        self.answer(Ok(Answer::Items(shown)));
    }

    /// Answers what a group's card says of its items together.
    pub fn summary(self, summary: SummaryOwned) {
        self.answer(Ok(Answer::Summary(summary)));
    }

    /// Says that the items cannot be shown, and why: a sentence for a person.
    pub fn failed(self, why: impl Into<String>) {
        self.answer(Err(why.into()));
    }

    fn answer(mut self, answer: Result<Answer, String>) {
        if let Some(to) = self.to.take() {
            to.answered(answer);
        }
    }
}

impl Drop for ShowReply {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            to.answered(Err(NO_ANSWER.to_owned()));
        }
    }
}

enum Answer {
    Items(ShownBatchOwned),
    Summary(SummaryOwned),
}

/// What shows the items of a track, with the answers so far. See the docs of `decode/shown/mod.rs`.
#[derive(Debug, Clone)]
pub struct ShownBy(Arc<Shared>);

impl ShownBy {
    /// Items shown as `host` answers. `wake` runs on the thread of each answer: an app draws its windows again then.
    pub fn new(host: Arc<dyn ShowHost>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            host,
            wake: Box::new(wake),
            answered: AtomicU64::new(0),
            hasher: RandomState::new(),
            kept: Mutex::default(),
        }))
    }

    /// Items shown by their plain fields, whose lane says `why`: a script that waits for a person's yes.
    pub fn unready(why: &str) -> Self {
        let by = Self::new(Arc::new(Nobody), || {});
        by.0.kept().fail(&reason(why.to_owned()));
        by
    }

    /// Why the items are shown by their plain fields; none where they are not.
    pub fn fault(&self) -> Option<Arc<str>> {
        self.0.kept().fault()
    }

    /// How many answers came so far. A lane laid out at another number is laid out again.
    pub fn answered(&self) -> u64 {
        self.0.answered.load(Ordering::Acquire)
    }

    /// Whether the host was asked and did not answer yet: a picture of the lane waits for it.
    pub fn is_asking(&self) -> bool {
        self.0.kept().is_asking()
    }

    /// The decoder of items of type `ty`, defined in `bundle`, that `plain` shows otherwise.
    pub(super) fn decoder(&self, ty: Option<TypeRefOwned>, bundle: Option<Arc<ApiBundleOwned>>, plain: TrackDecoder) -> Arc<dyn Decoder> {
        let id = self.0.hasher.hash_one(&ty);
        let of = Arc::new(ShownType { ty, bundle, plain });
        Arc::new(ShownDecoder::new(Arc::clone(&self.0), (of, id), Digits::DEFAULT))
    }
}

/// The host of items that nobody shows.
struct Nobody;

impl ShowHost for Nobody {
    fn ask(&self, _ask: ShowAsk, _reply: ShowReply) {}
}

/// What the decoders of a track and the replies under way share.
struct Shared {
    host: Arc<dyn ShowHost>,
    wake: Box<dyn Fn() + Send + Sync>,
    answered: AtomicU64,
    /// Of the keys the answers are kept by. Its seed is this process' own: nobody writes items that collide.
    hasher: RandomState,
    kept: Mutex<Kept>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared").field("answered", &self.answered).finish_non_exhaustive()
    }
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().expect("nothing panics while it holds the answers")
    }

    /// Asks the host for what is wanted, unless it is asked already. The lock is let go first: the host may answer within
    /// the call.
    fn go_on(self: &Arc<Self>) {
        let ask = self.kept().next();
        if let Some(ask) = ask {
            self.host.ask(ask, ShowReply { to: Some(Arc::clone(self)) });
        }
    }

    /// Takes the answer to what the host was asked last, and asks for the next.
    fn answered(self: &Arc<Self>, answer: Result<Answer, String>) {
        {
            let mut kept = self.kept();
            let taken = match (kept.take_under(), answer) {
                (Some(Under::Items(keys)), Ok(Answer::Items(shown))) => match shown.cleaned(keys.len()) {
                    Ok(shown) => {
                        kept.keep(keys, shown.items);
                        Ok(())
                    }
                    Err(fault) => Err(fault.to_string()),
                },
                (Some(Under::Summary(key)), Ok(Answer::Summary(summary))) => match summary.cleaned() {
                    Ok(summary) => {
                        kept.keep_summary(key, summary);
                        Ok(())
                    }
                    Err(fault) => Err(fault.to_string()),
                },
                (_, Ok(_)) => Err(OTHER_ANSWER.to_owned()),
                (_, Err(why)) => Err(why),
            };
            if let Err(why) = taken {
                kept.fail(&reason(why));
            }
        }
        self.answered.fetch_add(1, Ordering::Release);
        self.go_on();
        (self.wake)();
    }
}
