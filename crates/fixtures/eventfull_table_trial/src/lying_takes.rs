//! A module that gives recordings against the contract: what a host has to catch by itself.
//!
//! It works as [takes](eventfull_takes_trial::takes) does. What it says of its work is made wrong, or what it sends.

use core::task::{Context, Poll};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eventfull_feed::{Broken, Carrier};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, FrameOwned, Position};
use eventfull_reader_module::api::{
    Amount, FileHeadOwned, FoundOwned, LeftOutOwned, NextOwned, ReaderModule, RecognisedOwned, RequestOwned, Short, StepOwned, WantedOwned,
};
use eventfull_reader_module::tables::{BlockOwned, JobErrorOwned, JobId};
use eventfull_reader_module::{Item as _, Module};
use eventfull_takes_trial::{BITS, Note, SOUND};

use crate::faulty_takes::Mark;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};
use ww_tape::{ItemNum, TrackKindOwned, TypedItemOwned};

/// How a recording is made wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeLie {
    /// Its track is another than was said.
    OtherTrack,
    /// Its clock is another than was said.
    OtherClock,
    /// The file is said to state one sample less than come.
    FewerStated,
    /// The file is said to state one sample more, and nothing says that the track is short.
    MoreStated,
    /// A gap runs over the last number there is.
    EndlessGap,
    /// A track is called short that is whole.
    WholeIsShort,
    /// A track is called short of a recording that is not there.
    NobodyIsShort,
    /// What is said about a recording is of a type that no bundle defines.
    AboutUnknown,
    /// What is said about a recording does not read as its type.
    AboutUnreadable,
    /// It has no room and sends nothing.
    NoFrame,
    /// It has no room until more frames are taken than it can have sent.
    RoomTooHigh,
    /// The job is done once the feed runs.
    DoneInFeed,
    /// The feed of a recording has no last frame.
    NoFinish,
    /// It opens the first recording twice.
    OpenTwice,
    /// It opens the second recording first.
    OpenOther,
    /// It sends the last frame as the feed is attached, before any call.
    FinishFirst,
    /// It sends a frame out of turn and works for ever.
    WorksForEver,
    /// Rows of a table come while the feed runs.
    RowsInFeed,
    /// It refuses the feed that it asked for.
    NoAttach,
    /// Its feed goes on where none was before.
    GoesOn,
    /// Its blocks are not what they were.
    BadBlock,
    /// It sends the first part of a block, and nothing after it.
    HalfBlock,
    /// It reads recordings for two jobs at once.
    TwoJobs,
    /// A signal of its bank is another than was said.
    OtherSignals,
    /// Its bank is said to have no signals.
    NoSignals,
    /// A gap of its bank counts changes.
    CountedGap,
    /// A gap of its bank is not where the last change was.
    GapAhead,
    /// Its bank ends with more changes than came.
    MoreChanges,
    /// It sends the levels of its bank for the track of samples.
    LevelsForSamples,
}

impl TakeLie {
    /// Those about any recording, each with words of what a host says of it. [TwoJobs](Self::TwoJobs) is not among them, as it needs
    /// a second job.
    pub const ALL: [(Self, &str); 22] = [
        (Self::OtherTrack, "its definition is not the one that was said"),
        (Self::OtherClock, "not as it was said"),
        (Self::FewerStated, "items that the file states"),
        (Self::MoreStated, "nothing says why"),
        (Self::EndlessGap, "bad frame"),
        (Self::WholeIsShort, "said to be short without a reason"),
        (Self::NobodyIsShort, "said to be short without a reason"),
        (Self::AboutUnknown, "tell of a recording is named and not there"),
        (Self::AboutUnreadable, "tell of a recording does not go with the rest"),
        (Self::NoFrame, "no frame came for too long"),
        (Self::RoomTooHigh, "it waits for frame"),
        (Self::DoneInFeed, "did not come whole"),
        (Self::NoFinish, "no frame came for too long"),
        (Self::OpenTwice, "did not come whole"),
        (Self::OpenOther, "due"),
        (Self::FinishFirst, "did not come whole"),
        (Self::WorksForEver, "answers in a row gave nothing"),
        (Self::RowsInFeed, "was not due"),
        (Self::NoAttach, "refuses the feed"),
        (Self::GoesOn, "named in the answer and was not attached"),
        (Self::BadBlock, "a bad block"),
        (Self::HalfBlock, "no frame came for too long"),
    ];

    /// Those about the digital signals of a recording, which has to begin with them.
    pub const SIGNALS: [(Self, &str); 6] = [
        (Self::OtherSignals, "its definition is not the one that was said"),
        (Self::NoSignals, "one of the tracks does not go with the rest"),
        (Self::CountedGap, "a gap of a bank, which counts no items"),
        (Self::GapAhead, "was next"),
        (Self::MoreChanges, "was next"),
        (Self::LevelsForSamples, "the track of its frame"),
    ];
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

/// The honest reader of takes, made wrong in one way.
pub struct LyingTakes {
    honest: Module,
    lie: TakeLie,
    /// A feed was attached
    attached: AtomicBool,
    cancelled: AtomicUsize,
}

impl LyingTakes {
    /// The one that lies by `lie`.
    pub fn new(lie: TakeLie) -> Self {
        Self {
            honest: eventfull_takes_trial::takes(),
            lie,
            attached: AtomicBool::new(false),
            cancelled: AtomicUsize::new(0),
        }
    }

    /// How many jobs the host cancelled.
    pub fn cancelled(&self) -> usize {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Attaches a feed as [Module::attach] does.
    ///
    /// # Errors
    ///
    /// As there, and where refusing is the lie.
    pub fn attach(&self, request: &AttachOwned, mut carrier: Box<dyn Carrier>) -> Result<AttachedOwned, FeedErrorOwned> {
        match self.lie {
            TakeLie::NoAttach => return Err(FeedErrorOwned::Refused("it changed its mind".to_owned())),
            TakeLie::FinishFirst => drop(carrier.send(FrameOwned::Finish)),
            _ => {}
        }
        let mut answer = self.honest.attach(request, Box::new(Bent { inner: carrier, lie: self.lie, is_mute: false }))?;
        if self.lie == TakeLie::GoesOn {
            answer.go_on = vec![Position {
                track: SOUND,
                run: request.output,
                next_item: ItemNum::new(3),
                known_to: None,
            }];
        }
        self.attached.store(true, Ordering::Relaxed);
        Ok(answer)
    }

    /// What is said of the file.
    fn found(&self, found: &mut FoundOwned) {
        let Some(take) = found.recordings.first_mut() else { return };
        let bank = take.tracks.iter_mut().find(|track| track.def.number == BITS);
        if let Some(TrackKindOwned::Levels(bank)) = bank.map(|track| &mut track.def.kind) {
            match self.lie {
                TakeLie::OtherSignals => bank.names.iter_mut().take(1).for_each(|name| name.name.push('2')),
                TakeLie::NoSignals => bank.signals.clear(),
                _ => {}
            }
        }
        let (Some(track), Some(clock)) = (take.tracks.first_mut(), take.clocks.first_mut()) else {
            return;
        };
        let more = |amount: Option<Amount>, by: i64| match amount {
            Some(Amount::Stated(samples)) => Some(Amount::Stated(samples.saturating_add_signed(by))),
            other => other,
        };
        let about = |value| TypedItemOwned { ty: Mark::ty().reference(), value };
        match self.lie {
            TakeLie::OtherTrack => track.def.label = "Noise".to_owned(),
            TakeLie::OtherClock => clock.clock.label = "dream".to_owned(),
            TakeLie::FewerStated => track.amount = more(track.amount, -1),
            TakeLie::MoreStated => track.amount = more(track.amount, 1),
            TakeLie::AboutUnknown => take.about = Some(about(vec![1])),
            TakeLie::AboutUnreadable => take.about = Some(TypedItemOwned { ty: Note::ty().reference(), value: vec![1] }),
            _ => {}
        }
    }

    fn lie(&self, answer: StepOwned) -> StepOwned {
        let StepOwned { mut block, mut next } = answer;
        let runs = self.attached.load(Ordering::Relaxed);
        match (&mut next, self.lie) {
            (NextOwned::Choose(found), _) => self.found(found),
            (NextOwned::Done(rest), TakeLie::WholeIsShort | TakeLie::NobodyIsShort) => {
                let recording = if self.lie == TakeLie::WholeIsShort { 0 } else { 5 };
                rest.left_out = vec![LeftOutOwned { text: "A page is torn.".to_owned(), at: None }];
                rest.short = vec![Short { recording, track: SOUND, left_out: 0 }];
            }
            (NextOwned::Open { recording }, TakeLie::OpenOther) => *recording = 1,
            (next, TakeLie::RoomTooHigh) if runs => *next = NextOwned::Room { until: u64::MAX, done: None },
            (next, TakeLie::DoneInFeed) if runs => *next = NextOwned::Done(eventfull_reader_module::api::RestOwned::default()),
            (next, TakeLie::OpenTwice) if runs => *next = NextOwned::Open { recording: 0 },
            (_, TakeLie::RowsInFeed) if runs => block = Some(BlockOwned { table: 0, columns: vec![] }),
            _ => {}
        }
        StepOwned { block, next }
    }
}

/// Changes what the honest module sends.
struct Bent {
    inner: Box<dyn Carrier>,
    lie: TakeLie,
    /// It sends nothing any more
    is_mute: bool,
}

/// The number of the next item.
fn after(item: ItemNum) -> ItemNum {
    ItemNum::new(item.get().saturating_add(1))
}

impl Carrier for Bent {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.inner.poll_ready(cx)
    }

    fn send(&mut self, mut frame: FrameOwned) -> Result<(), Broken> {
        if self.is_mute {
            return Ok(());
        }
        match (&mut frame, self.lie) {
            (FrameOwned::Block(part), TakeLie::HalfBlock) => {
                part.bytes.truncate(part.bytes.len() / 2);
                self.is_mute = true;
            }
            (FrameOwned::Gap(gap), TakeLie::EndlessGap) => gap.items = u64::MAX,
            (FrameOwned::Gap(gap), TakeLie::CountedGap) if gap.track == BITS => gap.items = 1,
            (FrameOwned::Gap(gap), TakeLie::GapAhead) if gap.track == BITS => gap.first_item = after(gap.first_item),
            (FrameOwned::End(end), TakeLie::MoreChanges) if end.track == BITS => end.items = after(end.items),
            (FrameOwned::Block(part), TakeLie::LevelsForSamples) if part.track == BITS => part.track = SOUND,
            (FrameOwned::Finish, TakeLie::NoFinish) => return Ok(()),
            (FrameOwned::Block(part), TakeLie::BadBlock) => part.bytes.iter_mut().for_each(|byte| *byte = !*byte),
            _ => {}
        }
        self.inner.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.inner.poll_receive(cx)
    }

    fn taken(&self) -> u64 {
        self.inner.taken()
    }
}

impl ReaderModule for LyingTakes {
    type Module<'a> = <Module as ReaderModule>::Module<'a>;
    type Feed<'a> = <Module as ReaderModule>::Feed<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }

    fn feed(&self) -> Self::Feed<'_> {
        self.honest.feed()
    }

    async fn recognise(&self, cx: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        ReaderModule::recognise(&self.honest, cx, head).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        ReaderModule::begin(&self.honest, cx, request).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        // these need no work of the job
        let next = match self.lie {
            TakeLie::NoFrame => NextOwned::Room { until: 1, done: None },
            TakeLie::WorksForEver => NextOwned::Take { done: None },
            _ => return Ok(self.lie(ReaderModule::take(&self.honest, cx, job).await?)),
        };
        if self.attached.load(Ordering::Relaxed) {
            return Ok(StepOwned { block: None, next });
        }
        Ok(self.lie(ReaderModule::take(&self.honest, cx, job).await?))
    }

    async fn give(&self, cx: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        Ok(self.lie(ReaderModule::give(&self.honest, cx, job, bytes).await?))
    }

    async fn read(&self, cx: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        match ReaderModule::read(&self.honest, cx, job, wanted).await {
            Err(CallError::Api(JobErrorOwned::Busy { .. })) if self.lie == TakeLie::TwoJobs => {
                Ok(StepOwned { block: None, next: NextOwned::Open { recording: 0 } })
            }
            answer => Ok(self.lie(answer?)),
        }
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.cancelled.fetch_add(1, Ordering::Relaxed);
        ReaderModule::cancel(&self.honest, cx, job).await
    }
}
