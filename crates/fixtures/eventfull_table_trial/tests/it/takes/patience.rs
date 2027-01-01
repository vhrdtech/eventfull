//! How long a host waits: for the frames of a module at most so long, for its own disk as long as that takes. No test
//! waits by itself: a clock goes on only when somebody sleeps by it or works.

use core::ops::ControlFlow;
use core::task::{Context, Poll};
use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_feed::{Broken, Carrier, EventRef, FeedSample, LevelsBatch, RunsError, Sleeping, Timer, WriteItems, queue};
use eventfull_feed_api::{FrameOwned, Gap, HowOwned, Late, OUTPUT_WINDOW, RunId};
use eventfull_reader_module::api::{FRAME_WAIT_MAX, RecordingOwned};
use eventfull_table_host::{BeginError, FeedLink, JobEnd, Progress, RecordingSink, RunError};
use eventfull_table_trial::{LyingTakes, Piece, Take, TakeLie, takes, takes_file};
use eventfull_time::Tick;
use exact_units::Micros;
use futures_lite::future::block_on;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use super::host::{List, Way, through};
use super::{job, made, samples};

/// A clock that jumps to the moment that somebody sleeps for.
#[derive(Default)]
struct Jumps(AtomicU64);

impl Jumps {
    fn at(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::SeqCst))
    }

    fn go_on(&self, time: Duration) {
        self.0.fetch_add(time.as_millis() as u64, Ordering::SeqCst);
    }
}

struct Clock(Arc<Jumps>);

impl Timer for Clock {
    fn now(&self) -> Duration {
        self.0.at()
    }

    fn sleep_until(&self, at: Duration) -> Sleeping {
        let clock = Arc::clone(&self.0);
        Box::pin(async move {
            // others get their turn first
            futures_lite::future::yield_now().await;
            clock.0.fetch_max(at.as_millis() as u64, Ordering::SeqCst);
        })
    }
}

/// A disk that needs a while before it takes anything more.
struct Slow {
    list: List,
    clock: Arc<Jumps>,
    /// How often it still says no before the next thing.
    left: u32,
    /// How long each no takes it on the thread of the host; None where it works beside.
    works: Option<Duration>,
    /// Until when it takes nothing at all.
    until: Duration,
    /// It takes nothing ever, and wakes nobody.
    is_stuck: bool,
}

/// How often the disk says no before each thing that it takes.
const NOES: u32 = 3;

impl WriteItems for Slow {
    type Error = core::convert::Infallible;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if self.is_stuck {
            return Poll::Pending;
        }
        if self.clock.at() < self.until {
            cx.waker().wake_by_ref();
            std::thread::yield_now();
            return Poll::Pending;
        }
        if let (Some(works), 1..) = (self.works, self.left) {
            self.left -= 1;
            self.clock.go_on(works);
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.left = NOES;
        self.list.poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Self::Error> {
        self.list.define(definition)
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), Self::Error> {
        self.list.restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error> {
        self.list.begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error> {
        self.list.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Self::Error> {
        self.list.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Self::Error> {
        self.list.push_flagged(track, values, flags)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Self::Error> {
        self.list.push_levels(batch)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error> {
        self.list.gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Self::Error> {
        self.list.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), Self::Error> {
        self.list.late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Self::Error> {
        self.list.end(track, how)
    }
}

/// Disks that are slow in one way.
struct Disk {
    clock: Arc<Jumps>,
    works: Option<Duration>,
    /// How long each takes nothing at first.
    sleeps: Duration,
    is_stuck: bool,
    samples: Vec<usize>,
    closed: Vec<bool>,
}

impl RecordingSink for Disk {
    type Writer = Slow;

    fn begin(&mut self, _: &RecordingOwned, _: &[TrackNum]) -> Result<(RunId, Slow), BeginError> {
        let slow = Slow {
            list: List::default(),
            clock: Arc::clone(&self.clock),
            left: NOES,
            works: self.works,
            until: self.clock.at() + self.sleeps,
            is_stuck: self.is_stuck,
        };
        Ok((RunId { record: [1; 16], nonce: 1 }, slow))
    }

    fn end(&mut self, writer: Slow, _: &HowOwned) -> Result<(), RunsError> {
        self.samples.push(writer.list.tracks.values().map(|track| track.samples.len()).sum());
        Ok(())
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.closed.push(over.is_done());
        Ok(())
    }
}

/// The host's end of a queue whose frames each come a while after the one before.
struct Lazy<C> {
    inner: C,
    clock: Arc<Jumps>,
    pause: Duration,
    next: Duration,
}

impl<C: Carrier> Carrier for Lazy<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.inner.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.inner.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        // the host looks again by its own clock
        if self.clock.at() < self.next {
            return Poll::Pending;
        }
        let polled = self.inner.poll_receive(cx);
        if polled.is_ready() {
            self.next = self.clock.at() + self.pause;
        }
        polled
    }

    fn taken(&self) -> u64 {
        self.inner.taken()
    }
}

/// Reads the made file with frames that come `pause` apart onto a disk; how long it took by the clock.
fn read_slowly(pause: Duration, works: Option<Duration>, sleeps: Duration, here: bool) -> (Duration, Result<(), RunError>, Disk) {
    let clock = Arc::new(Jumps::default());
    let module = takes();
    let link = FeedLink::new(Arc::new(Clock(Arc::clone(&clock))), |request| {
        let (theirs, inner) = queue(OUTPUT_WINDOW);
        let answer = module.attach(&request, Box::new(theirs)).map_err(|e| format!("{e:?}"));
        let lazy = Lazy { inner, clock: Arc::clone(&clock), pause, next: Duration::ZERO };
        core::future::ready(answer.map(|answer| (answer, lazy)))
    });
    let mut disk = Disk {
        clock: Arc::clone(&clock),
        works,
        sleeps,
        is_stuck: false,
        samples: vec![],
        closed: vec![],
    };
    let file = takes_file(&[], &made());
    let ended = block_on(through(&module, &link, &job(&file, 50_000, 64 << 10), &mut disk, &Way { here, ..Way::default() }));
    (clock.at(), ended.map(drop).map_err(|(error, _)| error), disk)
}

#[test]
fn a_slow_disk_counts_against_no_module() {
    let (long, second) = (FRAME_WAIT_MAX * 30, Duration::from_secs(1));
    // the disk takes nothing for minutes, beside the module and on its thread
    for here in [false, true] {
        let (took, ended, disk) = read_slowly(Duration::ZERO, None, long, here);
        ended.unwrap();
        assert!(took >= long * 2, "{here}: {took:?}");
        assert_eq!((disk.samples, disk.closed), (vec![500_000, 1300], vec![true]), "{here}");
    }
    // while the host waits for a frame, the disk works on its thread for longer than a module may be silent
    let (_, ended, disk) = read_slowly(second * 6, Some(second * 4), Duration::ZERO, true);
    ended.unwrap();
    assert_eq!((disk.samples, disk.closed), (vec![500_000, 1300], vec![true]));
}

#[test]
fn a_frame_that_comes_too_late_is_the_fault_of_the_module() {
    for here in [false, true] {
        let (_, ended, disk) = read_slowly(FRAME_WAIT_MAX * 2, None, Duration::ZERO, here);
        let error = ended.unwrap_err();
        assert!(
            format!("{error:?}").contains("no frame came for too long") && error.is_fault_of_module(),
            "{error:?}"
        );
        assert_eq!(disk.closed, [false]);
    }
}

/// A module that promises a frame and sends none or a part, over a link whose frames may come at any time or, `in_app`,
/// only while it is called.
fn silent(lie: TakeLie, in_app: bool, pace: &dyn Fn(&Jumps) -> bool) -> (Duration, RunError) {
    let clock = Arc::new(Jumps::default());
    let module = LyingTakes::new(lie);
    let timer = Arc::new(Clock(Arc::clone(&clock)));
    let link = if in_app {
        FeedLink::in_app(|request, carrier| module.attach(request, carrier)).with_timer(timer)
    } else {
        FeedLink::new(timer, |request| {
            let (theirs, ours) = queue(OUTPUT_WINDOW);
            let answer = module.attach(&request, Box::new(theirs)).map_err(|e| format!("{e:?}"));
            core::future::ready(answer.map(|answer| (answer, ours)))
        })
    };
    let mut disk = Disk {
        clock: Arc::clone(&clock),
        works: None,
        sleeps: Duration::ZERO,
        is_stuck: false,
        samples: vec![],
        closed: vec![],
    };
    let stops = |_: Progress| {
        if pace(&clock) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let file = takes_file(&[], &made());
    let way = Way { pace: &stops, here: false, ..Way::default() };
    let ended = block_on(through(&module, &link, &job(&file, 4096, 64 << 10), &mut disk, &way));
    assert_eq!((disk.closed, module.cancelled()), (vec![false], 1));
    (clock.at(), ended.map(drop).unwrap_err().0)
}

#[test]
fn a_silent_module_is_given_up_at_the_limit_or_when_the_person_stops() {
    for lie in [TakeLie::NoFrame, TakeLie::HalfBlock] {
        // a clock in the app gives no module more time: what is not there after its call never comes
        for (in_app, limit) in [(false, FRAME_WAIT_MAX), (true, Duration::ZERO)] {
            let (at, error) = silent(lie, in_app, &|_| false);
            assert!(format!("{error:?}").contains("no frame came for too long"), "{lie:?}: {error:?}");
            assert_eq!(at, limit, "{lie:?}, in the app: {in_app}");
        }
    }
    let (at, error) = silent(TakeLie::NoFrame, false, &|clock| clock.at() >= Duration::from_secs(1));
    assert!(matches!(error, RunError::Stopped), "{error:?}");
    assert_eq!(at, Duration::from_secs(1));
}

/// The host waits for room where more comes than may wait, and for the end of the writer where all of it has come.
#[test]
fn a_person_stops_a_job_whose_disk_is_stuck() {
    let long = Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![Piece::Samples(samples(4 << 20, 1))],
    };
    for (takes_of_file, here) in [(vec![long.clone()], false), (vec![long], true), (made(), false), (made(), true)] {
        let clock = Arc::new(Jumps::default());
        let module = takes();
        let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier)).with_timer(Arc::new(Clock(Arc::clone(&clock))));
        let mut disk = Disk {
            clock: Arc::clone(&clock),
            works: None,
            sleeps: Duration::ZERO,
            is_stuck: true,
            samples: vec![],
            closed: vec![],
        };
        let stops = |_: Progress| {
            if clock.at() >= Duration::from_secs(1) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let file = takes_file(&[], &takes_of_file);
        let ended = block_on(through(
            &module,
            &link,
            &job(&file, 50_000, 64 << 10),
            &mut disk,
            &Way { pace: &stops, here, ..Way::default() },
        ));
        let error = ended.map(drop).unwrap_err().0;
        assert!(matches!(error, RunError::Stopped), "{here}: {error:?}");
        assert_eq!((clock.at(), disk.samples, disk.closed), (Duration::from_secs(1), vec![0], vec![false]), "{here}");
    }
}
