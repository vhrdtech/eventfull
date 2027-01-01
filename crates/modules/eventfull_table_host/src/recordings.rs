//! The recordings of a job, one after the other: frames from the module, items into the app's sink.

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{Alarm, Broken, Carrier, FeedReader, News, ReadError, ReadItems as _, Receiver, go_on as goes_on};
use eventfull_feed_api::{FrameOwned, HowOwned, RunId};
use eventfull_reader_api::{
    BeginError, FRAME_WAIT_MAX, FeedBreach, JobCheck, JobEnd, ReadBreach, RecordingOwned, RecordingSink, RestOwned, TrackBreach,
    WantedRecordingOwned, defined_clock,
};
use eventfull_table_api::sentence;
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, TrackKindOwned, TrackNum};

use crate::link::Attach;
use crate::run::go_on;
use crate::storing::Storing;
use crate::turns::Turns;
use crate::{Pace, Progress, RunError};

/// How often a person who waits for a frame or for the disk is asked whether to go on.
const PACE_EVERY: Duration = Duration::from_millis(100);
/// How many news are taken before the thread is let go for others.
const NEWS_AT_ONCE: usize = 64;

/// Counts the frames that the host took.
struct Counted {
    inner: Box<dyn Carrier>,
    frames: u64,
}

impl Carrier for Counted {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.inner.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.inner.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let polled = self.inner.poll_receive(cx);
        self.frames = self.frames.saturating_add(u64::from(matches!(polled, Poll::Ready(Ok(_)))));
        polled
    }

    fn taken(&self) -> u64 {
        self.inner.taken()
    }
}

/// What a job goes by while it takes frames.
pub(crate) struct Desk<'j> {
    pub check: &'j mut JobCheck,
    pub progress: &'j mut Progress,
    pub pace: Pace<'j>,
}

impl Desk<'_> {
    fn go_on(&self) -> Result<(), RunError> {
        go_on(self.pace, *self.progress)
    }
}

/// Everything of a job that has to do with recordings.
pub(crate) struct Recordings<'s, 'l, S: RecordingSink> {
    sink: &'s mut S,
    link: Option<&'l dyn Attach>,
    /// Those asked for
    wanted: Vec<WantedRecordingOwned>,
    /// The writers work on this thread
    here: bool,
    turns: Turns,
    taking: Option<Taking<S::Writer>>,
}

/// One recording, from its begin until the next.
struct Taking<W> {
    place: u16,
    said: RecordingOwned,
    /// The time between two samples of each series track
    periods: BTreeMap<TrackNum, Ratio64>,
    feed: Option<FeedReader<Counted>>,
    /// None once the sink has its writer back
    storing: Option<Storing<W>>,
    alarm: Option<Alarm>,
    /// A frame may come between two calls of the module
    comes_late: bool,
    /// Since when nothing came while nothing was left to take
    quiet: Option<Duration>,
    turns: Turns,
}

impl<'s, 'l, S: RecordingSink> Recordings<'s, 'l, S> {
    pub fn new(sink: &'s mut S, link: Option<&'l dyn Attach>, wanted: Vec<WantedRecordingOwned>, (here, turns): (bool, Turns)) -> Self {
        Self { sink, link, wanted, here, turns, taking: None }
    }

    /// Begins a run for the recording at `place` and attaches its feed.
    pub async fn open(&mut self, place: u16, desk: Desk<'_>) -> Result<(), RunError> {
        // an attach waits for the end of the one before
        self.taking = None;
        let link = self.link.ok_or(RunError::NoFeedLink)?;
        let found = desk.check.found().and_then(|found| found.recordings.get(usize::from(place)));
        let wanted = self.wanted.iter().find(|wanted| wanted.recording == place);
        let (Some(said), Some(wanted)) = (found, wanted) else {
            return Err(RunError::answer(FeedBreach::NotDue { recording: place }));
        };
        self.turns.step().await;
        let begun = self.sink.begin(said, &wanted.tracks);
        let (run, writer) = begun.map_err(|error| match error {
            BeginError::Refused { reason } => RunError::Refused { reason },
            BeginError::Failed(e) => RunError::Sink(e.into()),
        })?;
        let periods = said.tracks.iter().filter_map(|track| match &track.def.kind {
            TrackKindOwned::Series(grid) => Some((track.def.number, grid.period)),
            _ => None,
        });
        let taking = self.taking.insert(Taking {
            place,
            periods: periods.collect(),
            said: said.clone(),
            feed: None,
            storing: Some(Storing::start(writer, self.here, self.turns.clone())),
            alarm: link.alarm(),
            comes_late: link.comes_late(),
            quiet: None,
            turns: self.turns.clone(),
        });
        self.turns.step().await;
        taking.attach(link, run, desk.check).await
    }

    /// Lets the feed work while a call of the module runs: the module may wait in it for the count of the frames taken
    /// here, and a carrier sends that only when it is polled.
    pub fn poll_beside(&mut self, cx: &mut Context<'_>) {
        if let Some(feed) = self.taking.as_mut().and_then(|taking| taking.feed.as_mut()) {
            // a broken link ends the call by itself
            drop(feed.carrier_mut().poll_ready(cx));
        }
    }

    /// Takes frames until `until` of them are taken. The last one ends the recording.
    pub async fn take(&mut self, until: u64, mut desk: Desk<'_>) -> Result<(), RunError> {
        let taking = self.taking.as_mut().ok_or_else(|| RunError::answer(FeedBreach::NoFeed))?;
        taking.quiet = None;
        let is_whole = poll_fn(|cx| taking.poll_take(cx, until, &mut desk)).await?;
        desk.check.frames(taking.frames()).map_err(RunError::answer)?;
        if is_whole {
            desk.check.ended(taking.place, true).map_err(RunError::answer)?;
            poll_fn(|cx| taking.poll_stored(cx, &desk)).await?;
            if let Some(writer) = taking.storing.take().and_then(|mut storing| storing.writer()) {
                self.turns.step().await;
                self.sink.end(writer, &HowOwned::Finished).map_err(|e| RunError::Sink(e.into()))?;
            }
        }
        Ok(())
    }

    /// Tells the sink how the job ended, and gives that on. The job is over in the module by now.
    pub async fn close(mut self, ended: Result<RestOwned, RunError>) -> Result<RestOwned, RunError> {
        if let Err(error) = &ended
            && let Some(mut taking) = self.taking.take()
            && let Some(mut storing) = taking.storing.take()
        {
            taking.feed = None;
            storing.drop_rest();
            poll_fn(|cx| storing.poll_over(cx)).await;
            let how = match error {
                RunError::Stopped => HowOwned::Cancelled,
                other => HowOwned::Failed(sentence(&other.to_string())),
            };
            if let Some(writer) = storing.writer() {
                self.turns.step().await;
                // what ended the job is what the person has to know
                drop(self.sink.end(writer, &how));
            }
        }
        self.turns.step().await;
        let told = self.sink.close(match &ended {
            Ok(rest) => JobEnd::Done(rest),
            Err(RunError::Stopped) => JobEnd::Cancelled,
            Err(RunError::Refused { reason }) => JobEnd::Refused(reason),
            Err(error) if error.is_fault_of_module() => JobEnd::Faulty(error),
            Err(error) => JobEnd::Failed(error),
        });
        let rest = ended?;
        told.map_err(|e| RunError::Sink(e.into()))?;
        Ok(rest)
    }
}

impl<W> Taking<W> {
    fn frames(&mut self) -> u64 {
        self.feed.as_mut().map_or(0, |feed| feed.carrier_mut().frames)
    }

    async fn attach(&mut self, link: &dyn Attach, run: RunId, check: &mut JobCheck) -> Result<(), RunError> {
        let (number, (answer, inner)) = link.attach(run).await?;
        // it has no inputs to go on with
        goes_on(&[], &answer).map_err(RunError::answer)?;
        check.attached(number).map_err(RunError::request)?;
        let mut feed = FeedReader::new(Counted { inner, frames: 0 }, Receiver::new(link.limits()));
        feed.begin_output(run, &[]);
        self.feed = Some(feed);
        Ok(())
    }

    fn now(&self) -> Option<Duration> {
        self.alarm.as_ref().map(Alarm::now)
    }

    /// Asks again in a moment, or at `at` if that is earlier.
    fn poll_again(&mut self, cx: &mut Context<'_>, at: Option<Duration>) {
        if let Some(alarm) = &mut self.alarm {
            let soon = alarm.now().saturating_add(PACE_EVERY);
            if alarm.poll_at(cx, Some(at.map_or(soon, |at| at.min(soon)))).is_ready() {
                cx.waker().wake_by_ref();
            }
        }
    }

    /// Whether `news` is what was said of the recording. The items are counted.
    fn tell(&self, news: &News, check: &mut JobCheck, progress: &mut Progress) -> Result<(), RunError> {
        let told = match news {
            News::Define(definition) => return self.defined(definition, check),
            News::Events(batch) => {
                let last = batch.items.starts.last().copied().ok_or(TrackBreach::Empty);
                last.map_err(|how| breach(batch.track, how))
                    .and_then(|last| check.items(batch.track, batch.first_item, news.items_len(), Tick(last)))
            }
            News::Samples(batch) => {
                let last = batch.first_item.checked_add(news.items_len().saturating_sub(1));
                let period = self.periods.get(&batch.track);
                let last = last.zip(period).and_then(|(last, period)| batch.grid.tick(*period, ItemNum::new(last.get())));
                last.ok_or_else(|| breach(batch.track, TrackBreach::Range))
                    .and_then(|last| check.items(batch.track, batch.first_item, news.items_len(), Tick(last)))
            }
            News::Levels(_) => return Err(RunError::answer("its feed brings digital signals, which no recording has yet")),
            News::Gap(gap) => check.gap(gap),
            News::End(end) => check.track_ended(end),
            // how far a track is complete: the receiver holds what follows to it
            News::Mark(_) => Ok(()),
            News::Restart(_) | News::Late(_) => return Err(RunError::answer("its feed goes on as no feed of a file does")),
        };
        told.map_err(RunError::answer)?;
        progress.items_out = progress.items_out.saturating_add(news.items_len());
        Ok(())
    }

    fn defined(&self, definition: &DescribeOwned, check: &mut JobCheck) -> Result<(), RunError> {
        match definition {
            DescribeOwned::Clock(def) => {
                let same = self.said.clocks.iter().any(|found| found.number == def.number && found.definition() == *def);
                let clock = defined_clock(def).filter(|_| same);
                let clock = clock.ok_or_else(|| RunError::answer(FeedBreach::Clock { clock: def.number }))?;
                check.clock_defined(def.number, &clock).map_err(RunError::answer)
            }
            DescribeOwned::Track(def) => check.track_defined(def).map_err(RunError::answer),
            DescribeOwned::Bundle { hash, bytes } if self.said.bundles.iter().any(|b| b.hash == *hash && b.bytes == *bytes) => Ok(()),
            DescribeOwned::Bundle { .. } => Err(RunError::answer("its feed defines a type that was not said of the recording")),
            _ => Err(RunError::answer("its feed defines what no recording has")),
        }
    }
}

impl<W> Taking<W>
where
    W: eventfull_feed::WriteItems<Error: std::error::Error + Send + Sync + 'static> + Send + 'static,
{
    /// Lets the writer go on. An error once it is over before everything came.
    fn poll_writer(&mut self, cx: &mut Context<'_>) -> Result<(), RunError> {
        let before = self.now();
        let Some(storing) = &mut self.storing else {
            return Err(RunError::answer(FeedBreach::NoFeed));
        };
        if storing.poll_over(cx).is_ready() {
            let failure = storing.failure();
            return Err(failure.unwrap_or_else(|| RunError::Sink("the writer of the recording ended too early".into())));
        }
        // what the writer took on this thread is no silence of the module
        if let (Some(quiet), Some(before), Some(now)) = (self.quiet, before, self.now()) {
            self.quiet = Some(quiet.saturating_add(now.saturating_sub(before)));
        }
        Ok(())
    }

    /// Takes frames. Ready once `until` are taken, or once the last one is: then it is true.
    ///
    /// The count of frames decides, not the news: a block may need frames that the module sends only in its next call.
    fn poll_take(&mut self, cx: &mut Context<'_>, until: u64, desk: &mut Desk<'_>) -> Poll<Result<bool, RunError>> {
        for _ in 0..NEWS_AT_ONCE {
            ready!(self.turns.poll_rest(cx));
            desk.go_on()?;
            self.poll_writer(cx)?;
            ready!(self.turns.poll_rest(cx));
            let (Some(feed), Some(storing)) = (&mut self.feed, &self.storing) else {
                return Poll::Ready(Err(RunError::answer(FeedBreach::NoFeed)));
            };
            // the counts go out also while the disk is waited for
            drop(feed.carrier_mut().poll_ready(cx));
            if feed.carrier_mut().frames >= until {
                return Poll::Ready(Ok(false));
            }
            if storing.poll_room(cx).is_pending() {
                self.quiet = None;
                self.poll_again(cx, None);
                return Poll::Pending;
            }
            let before = feed.carrier_mut().frames;
            match feed.poll_next(cx) {
                Poll::Ready(Ok(Some(news))) => {
                    self.turns.did();
                    self.quiet = None;
                    self.tell(&news, desk.check, desk.progress)?;
                    if let Some(storing) = &self.storing {
                        storing.give(news);
                    }
                }
                Poll::Ready(Ok(None)) => return Poll::Ready(Ok(true)),
                Poll::Ready(Err(ReadError::Broken(broken))) => return Poll::Ready(Err(RunError::Feed(broken.into()))),
                Poll::Ready(Err(ReadError::Fault(fault))) => return Poll::Ready(Err(RunError::answer(fault))),
                Poll::Pending => {
                    let frames = feed.carrier_mut().frames;
                    if frames >= until {
                        return Poll::Ready(Ok(false));
                    }
                    return self.wait(cx, frames > before, frames, desk.check).map_or(Poll::Pending, |e| Poll::Ready(Err(e)));
                }
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    /// Nothing is left to take. An error once that lasts for too long.
    fn wait(&mut self, cx: &mut Context<'_>, came: bool, frames: u64, check: &mut JobCheck) -> Option<RunError> {
        if let Err(e) = check.frames(frames) {
            return Some(RunError::answer(e));
        }
        if came {
            self.quiet = None;
        }
        let Some(now) = self.now().filter(|_| self.comes_late) else {
            if came {
                // what came was no news, and nobody else wakes the host: it looks once more, and then nothing has come
                cx.waker().wake_by_ref();
                return None;
            }
            return check.waited(FRAME_WAIT_MAX).err().map(RunError::answer);
        };
        let since = *self.quiet.get_or_insert(now);
        if let Err(e) = check.waited(now.saturating_sub(since)) {
            return Some(RunError::answer(e));
        }
        self.poll_again(cx, Some(since.saturating_add(FRAME_WAIT_MAX)));
        None
    }

    /// Ready once everything that came is written.
    fn poll_stored(&mut self, cx: &mut Context<'_>, desk: &Desk<'_>) -> Poll<Result<(), RunError>> {
        ready!(self.turns.poll_rest(cx));
        desk.go_on()?;
        let Some(storing) = &mut self.storing else {
            return Poll::Ready(Err(RunError::answer(FeedBreach::NoFeed)));
        };
        storing.is_whole();
        if storing.poll_over(cx).is_ready() {
            return Poll::Ready(storing.failure().map_or(Ok(()), Err));
        }
        ready!(self.turns.poll_rest(cx));
        if let Some(feed) = &mut self.feed {
            drop(feed.carrier_mut().poll_ready(cx));
        }
        self.poll_again(cx, None);
        Poll::Pending
    }
}

/// What is wrong with `track`.
fn breach(track: TrackNum, how: TrackBreach) -> ReadBreach {
    FeedBreach::Track { track, how }.into()
}
