//! What an author of a source writes: tracks out of nothing that goes in.

use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_module_kit::Group;
use eventfull_pipeline_api::{OpenedOwned, OpenedPartOwned};
use eventfull_time::Tick;

use crate::{Error, Info, Outputs, Planning, Result, failed};

/// How long a source that was stopped waits for the rest of what was opened for it. The app ends a program by force 5 s
/// after the stop, so this is less.
pub const STOP_WAIT: Duration = Duration::from_secs(4);

/// A source: a pipeline without inputs, whose items come from outside.
///
/// The app and a program run the same value the same way. What it reads comes once and cannot be read again, so the same
/// start gives another result each time.
///
/// - The app opens what [Info::opens] names, after the person agreed, and hands over its bytes ([opened](Self::opened)). A
///   source never opens it itself, also not in [plan](Self::plan) or [info](Self::info).
/// - While the outputs have no room the source is not called, and the app takes nothing more of what it opened. What is lost
///   there is told by [Opened::Lost]; a source that loses something itself says so with [Outputs::lost].
/// - A stop ends first what was opened. The source gets the rest of its bytes and the end, then [finish](Self::finish).
/// - The clocks are planned with [Planning::clock]. An item that starts before the one before it, as after a step of the time
///   of day, is left out and counted as late.
pub trait Source: Sized + Send + 'static {
    /// Its settings; [NoSettings](crate::NoSettings) for none.
    type Settings: Group;

    /// Its name, what the app opens for it and what it gives.
    fn info() -> Info;

    /// Checks the settings before anything runs, and says which clocks and tracks come out. A source without a clock of its
    /// own gets one of the PC: UTC in nanoseconds as it was at the start, going on steadily also where the PC sets its clock
    /// ([Turn::tick]).
    ///
    /// # Errors
    ///
    /// A setting it cannot work with.
    fn plan(settings: &Self::Settings, plan: &mut Planning) -> Result<()> {
        let _ = (settings, plan);
        Ok(())
    }

    /// Makes the source ready. Nothing is opened yet.
    ///
    /// # Errors
    ///
    /// As [plan](Self::plan).
    fn start(settings: Self::Settings) -> Result<Self>;

    /// Takes news of what the app opened: the place of it in [Info::opens], and what happened.
    ///
    /// # Errors
    ///
    /// Anything that ends the work. What was put out before is kept.
    fn opened(&mut self, place: u16, news: Opened<'_>, out: &mut Outputs) -> Result<()> {
        let _ = (place, news, out);
        Ok(())
    }

    /// Goes on by itself: at the start, after each news and at the time that it asked for with [Turn::wake_at]. A source of
    /// quiet times says here up to where its outputs are complete, with [Outputs::reached]; else what waits for it waits on.
    ///
    /// # Errors
    ///
    /// As [opened](Self::opened).
    fn poll(&mut self, turn: &mut Turn<'_>, out: &mut Outputs) -> Result<Going>;

    /// It is over or was stopped: puts out what is still open.
    ///
    /// # Errors
    ///
    /// As [opened](Self::opened).
    fn finish(self, out: &mut Outputs) -> Result<()> {
        let _ = out;
        Ok(())
    }
}

/// What happened to something that the app opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened<'a> {
    /// It is open.
    Open,
    /// Its next bytes, cut anywhere.
    Bytes(&'a [u8]),
    /// So many items were lost before the next byte. None where nobody counted them.
    Lost(Option<u64>),
    /// It is over: with an error where it did not end by itself, or was refused.
    End(Option<&'a str>),
}

/// Whether a source goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Going {
    /// More may come.
    On,
    /// It is over. [Source::finish] follows.
    Over,
}

/// One call of [Source::poll].
#[derive(Debug)]
pub struct Turn<'a> {
    now: Duration,
    utc: Option<Duration>,
    /// The time and the time of day at the first turn
    begun: (Duration, Option<Duration>),
    waker: &'a Waker,
    wake_at: Option<Duration>,
}

impl<'a> Turn<'a> {
    pub(crate) fn new(now: Duration, utc: Option<Duration>, begun: (Duration, Option<Duration>), waker: &'a Waker) -> Self {
        Self { now, utc, begun, waker, wake_at: None }
    }

    /// The time since the start of the job or before. It never goes back.
    pub fn now(&self) -> Duration {
        self.now
    }

    /// The time of day since 1970 (UTC). It may step back, as when the PC sets its clock. None where the app has none.
    pub fn utc(&self) -> Option<Duration> {
        self.utc
    }

    /// The time now on the clock of a source that planned none.
    ///
    /// # Errors
    ///
    /// The app has no time of day.
    pub fn tick(&self) -> Result<Tick> {
        let (start, utc) = self.begun;
        let utc = utc.ok_or_else(|| failed("The app does not say what time it is."))?;
        let at = utc.saturating_add(self.now.saturating_sub(start));
        i64::try_from(at.as_nanos()).map(Tick).map_err(failed)
    }

    /// Polls it again at this time of [now](Self::now), also when nothing woke it. The earliest of several counts.
    pub fn wake_at(&mut self, at: Duration) {
        self.wake_at = Some(self.wake_at.map_or(at, |before| before.min(at)));
    }

    /// For a source that waits for something itself, such as a socket: a wake polls it again.
    pub fn context(&self) -> Context<'a> {
        Context::from_waker(self.waker)
    }
}

/// What the app opened for a source, whoever hands it over: the app itself, or the link of a program.
pub trait Opens: Send {
    /// The next news. None once nothing follows; what had no end until then broke off.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<OpenedPartOwned>>;

    /// Ends all of it. What was read by then still comes, then its end.
    fn stop(&mut self);
}

/// Nothing was opened.
impl Opens for () {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<OpenedPartOwned>> {
        Poll::Ready(None)
    }

    fn stop(&mut self) {}
}

/// A source at work, whatever its type. One made while the app runs, such as a script, implements it itself.
///
/// Its methods are those of [Source].
pub trait SourceWork: Send {
    /// Takes news of what the app opened.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn opened(&mut self, place: u16, news: Opened<'_>, out: &mut Outputs) -> Result<()>;

    /// Goes on by itself.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn poll(&mut self, turn: &mut Turn<'_>, out: &mut Outputs) -> Result<Going>;

    /// It is over or was stopped.
    ///
    /// # Errors
    ///
    /// Anything that went wrong.
    fn finish(self: Box<Self>, out: &mut Outputs) -> Result<()>;
}

impl<S: Source> SourceWork for S {
    fn opened(&mut self, place: u16, news: Opened<'_>, out: &mut Outputs) -> Result<()> {
        Source::opened(self, place, news, out)
    }

    fn poll(&mut self, turn: &mut Turn<'_>, out: &mut Outputs) -> Result<Going> {
        Source::poll(self, turn, out)
    }

    fn finish(self: Box<Self>, out: &mut Outputs) -> Result<()> {
        Source::finish(*self, out)
    }
}

/// How far each of the things is that the app opened for a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Awaited,
    Open,
    Over,
}

/// A source in its engine.
pub(crate) struct Live {
    work: Box<dyn SourceWork>,
    opens: Box<dyn Opens>,
    stages: Vec<Stage>,
    /// Until when what was opened may still come after a stop
    stops_at: Option<Duration>,
    /// The time and the time of day at its first turn
    begun: Option<(Duration, Option<Duration>)>,
    /// Its own turn is next, not the news
    is_own_turn: bool,
}

impl Live {
    /// `work`, for which the app opens `places` things.
    pub(crate) fn new(work: Box<dyn SourceWork>, places: usize) -> Self {
        Self {
            work,
            opens: Box::new(()),
            stages: vec![Stage::Awaited; places],
            stops_at: None,
            begun: None,
            is_own_turn: true,
        }
    }

    pub(crate) fn set_opens(&mut self, opens: Box<dyn Opens>) {
        self.opens = opens;
    }

    /// It was stopped, at `now`: when it is over at the latest.
    pub(crate) fn stop(&mut self, now: Duration) -> Duration {
        if self.stops_at.is_none() {
            self.opens.stop();
        }
        *self.stops_at.get_or_insert_with(|| now.saturating_add(STOP_WAIT))
    }

    /// Whether everything that was opened is over.
    pub(crate) fn is_drained(&self) -> bool {
        self.stages.iter().all(|stage| *stage == Stage::Over)
    }

    /// Whether the source has its turn before more news. News and turns go by turns, so neither holds the other up.
    pub(crate) fn takes_turn(&mut self) -> bool {
        std::mem::replace(&mut self.is_own_turn, false)
    }

    /// The next news, checked.
    ///
    /// # Errors
    ///
    /// News that cannot be, such as bytes of something that is not open.
    pub(crate) fn poll_news(&mut self, cx: &mut Context<'_>) -> Poll<Result<OpenedPartOwned>> {
        if self.is_drained() {
            return Poll::Pending;
        }
        match self.opens.poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(part)) => Poll::Ready(self.admit(part)),
            Poll::Ready(None) => {
                let left = self.stages.iter().position(|stage| *stage != Stage::Over).and_then(|n| u16::try_from(n).ok());
                let broke = OpenedOwned::End { error: Some("It broke off.".to_owned()) };
                Poll::Ready(self.admit(OpenedPartOwned { opens: left.unwrap_or(0), news: broke }))
            }
        }
    }

    fn admit(&mut self, part: OpenedPartOwned) -> Result<OpenedPartOwned> {
        let bad = |reason: &str| Error::BadCall { reason: reason.to_owned() };
        let stage = self.stages.get_mut(usize::from(part.opens));
        let stage = stage.ok_or_else(|| bad("The app opened what the source did not name."))?;
        *stage = match (*stage, &part.news) {
            (Stage::Over, _) => return Err(bad("The app has news of what is over.")),
            (_, OpenedOwned::End { .. }) => Stage::Over,
            (Stage::Awaited, OpenedOwned::Open) | (Stage::Open, OpenedOwned::Bytes(_) | OpenedOwned::Lost { .. }) => Stage::Open,
            _ => return Err(bad("The app has bytes of what is not open, or opens it twice.")),
        };
        self.is_own_turn = true;
        Ok(part)
    }

    /// Hands `part` to the source.
    pub(crate) fn opened(&mut self, part: &OpenedPartOwned, out: &mut Outputs) -> Result<()> {
        let news = match &part.news {
            OpenedOwned::Open => Opened::Open,
            OpenedOwned::Bytes(bytes) => Opened::Bytes(bytes),
            OpenedOwned::Lost { items } => Opened::Lost(*items),
            OpenedOwned::End { error } => Opened::End(error.as_deref()),
            OpenedOwned::Unknown(_) => return Err(failed("The app has news of a kind that this module does not know.")),
        };
        self.work.opened(part.opens, news, out)
    }

    /// The source's own turn: whether it goes on, and when it wants the next one.
    pub(crate) fn poll(
        &mut self,
        (now, utc): (Duration, Option<Duration>),
        waker: &Waker,
        out: &mut Outputs,
    ) -> (Result<Going>, Option<Duration>) {
        let begun = *self.begun.get_or_insert((now, utc));
        let mut turn = Turn::new(now, utc, begun, waker);
        let going = self.work.poll(&mut turn, out);
        (going, turn.wake_at)
    }

    pub(crate) fn finish(self, out: &mut Outputs) -> Result<()> {
        self.work.finish(out)
    }
}
