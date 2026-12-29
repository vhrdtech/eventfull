//! The items of a recording on their way into a sink, which may be slow.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::error::Error;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker, ready};

use eventfull_feed::{News, Pump, PumpError, ReadItems, WriteItems};

use crate::turns::Turns;
use crate::{OwnError, RunError};

/// The most bytes of items that wait for the sink before no more frames are taken. The news that passes it is kept.
const WAITING_BYTES_MAX: u64 = 4 << 20;

/// Nothing is left half done under any lock here, so a panic elsewhere spoils nothing.
fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What was received and is not written yet.
#[derive(Debug, Default)]
struct Waiting {
    news: VecDeque<(u64, News)>,
    /// The bytes of [news](Self::news)
    bytes: u64,
    /// Nothing follows
    is_whole: bool,
    /// Nobody wants the rest
    is_dropped: bool,
    host: Option<Waker>,
    writer: Option<Waker>,
}

/// The writer's end of what waits.
struct Rest {
    waiting: Arc<Mutex<Waiting>>,
    /// Those of the job, where the writer is on its thread
    turns: Turns,
}

impl ReadItems for Rest {
    type Error = Infallible;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        if self.turns.is_over() {
            // the host rests as soon as the writer lets go
            return Poll::Pending;
        }
        let (news, host) = {
            let mut waiting = lock(&self.waiting);
            let Some((size, news)) = waiting.news.pop_front() else {
                if waiting.is_whole {
                    return Poll::Ready(Ok(None));
                }
                waiting.writer = Some(cx.waker().clone());
                return Poll::Pending;
            };
            waiting.bytes = waiting.bytes.saturating_sub(size);
            (news, waiting.host.clone())
        };
        host.iter().for_each(Waker::wake_by_ref);
        self.turns.did();
        Poll::Ready(Ok(Some(news)))
    }
}

/// Writes what waits. The same code runs on a thread of its own and between two calls of the module.
struct Work<W> {
    rest: Rest,
    pump: Pump,
    writer: W,
}

/// How [Work] ended.
enum Over<W> {
    /// Everything is written, or nobody wants the rest.
    Written(W),
    /// The writer failed.
    Failed(W, OwnError),
    /// It panicked on its thread, and the writer is lost.
    Lost,
}

impl<W: WriteItems<Error: Error + Send + Sync + 'static>> Work<W> {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), OwnError>> {
        {
            let mut waiting = lock(&self.rest.waiting);
            if waiting.is_dropped {
                return Poll::Ready(Ok(()));
            }
            // also where the writer has no room and the rest is not read
            waiting.writer = Some(cx.waker().clone());
        }
        Poll::Ready(match ready!(self.pump.poll(cx, &mut self.rest, &mut self.writer)) {
            Ok(()) => Ok(()),
            Err(PumpError::Write(e)) => Err(Box::new(e)),
            Err(PumpError::Read(never)) => match never {},
        })
    }

    fn in_turns(mut self, turns: Turns) -> Self {
        self.rest.turns = turns;
        self
    }

    fn over(self, how: Result<(), OwnError>) -> Over<W> {
        match how {
            Ok(()) => Over::Written(self.writer),
            Err(e) => Over::Failed(self.writer, e),
        }
    }
}

/// Where [Work] is done.
enum Place<W> {
    /// Between two calls of the module.
    Here(Option<Work<W>>),
    #[cfg(not(target_family = "wasm"))]
    Beside(Arc<Mutex<Beside<W>>>),
}

/// What a thread leaves when it ends.
#[cfg(not(target_family = "wasm"))]
struct Beside<W> {
    over: Option<Over<W>>,
    host: Option<Waker>,
}

/// Tells the host that the thread is over, also after a panic.
#[cfg(not(target_family = "wasm"))]
struct Tells<W> {
    place: Arc<Mutex<Beside<W>>>,
    over: Option<Over<W>>,
}

#[cfg(not(target_family = "wasm"))]
impl<W> Drop for Tells<W> {
    fn drop(&mut self) {
        let host = {
            let mut place = lock(&self.place);
            place.over = Some(self.over.take().unwrap_or(Over::Lost));
            place.host.take()
        };
        host.into_iter().for_each(Waker::wake);
    }
}

#[cfg(not(target_family = "wasm"))]
impl<W: WriteItems<Error: Error + Send + Sync + 'static> + Send + 'static> Place<W> {
    /// A thread for `work`; where there is none to be had it is done here, in `turns`.
    fn beside(work: Work<W>, turns: Turns) -> Self {
        let place = Arc::new(Mutex::new(Beside { over: None, host: None }));
        let handed = Arc::new(Mutex::new(Some(work)));
        let (tells, taken) = (Arc::clone(&place), Arc::clone(&handed));
        let started = std::thread::Builder::new().name("recording".to_owned()).spawn(move || {
            let mut tells = Tells { place: tells, over: None };
            let work = lock(&taken).take();
            if let Some(mut work) = work {
                let how = futures_lite::future::block_on(std::future::poll_fn(|cx| work.poll(cx)));
                tells.over = Some(work.over(how));
            }
        });
        match started {
            Ok(_) => Self::Beside(place),
            Err(_) => Self::Here(lock(&handed).take().map(|work| work.in_turns(turns))),
        }
    }
}

/// The host's end: takes the news of one recording for the writer.
pub(crate) struct Storing<W> {
    waiting: Arc<Mutex<Waiting>>,
    place: Place<W>,
    over: Option<Over<W>>,
}

impl<W: WriteItems<Error: Error + Send + Sync + 'static> + Send + 'static> Storing<W> {
    /// Starts to write into `writer`: on a thread of its own unless it is to be done `here`,
    /// in the `turns` of the job.
    pub fn start(writer: W, here: bool, turns: Turns) -> Self {
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let work = Work {
            rest: Rest { waiting: Arc::clone(&waiting), turns: Turns::default() },
            pump: Pump::default(),
            writer,
        };
        #[cfg(not(target_family = "wasm"))]
        let place = if here {
            Place::Here(Some(work.in_turns(turns)))
        } else {
            Place::beside(work, turns)
        };
        #[cfg(target_family = "wasm")]
        let place = {
            let _ = here;
            Place::Here(Some(work.in_turns(turns)))
        };
        Self { waiting, place, over: None }
    }

    /// Lets the writer work where it has no thread. Ready once it is over.
    pub fn poll_over(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.over.is_some() {
            return Poll::Ready(());
        }
        let over = match &mut self.place {
            Place::Here(work) => match work.as_mut().map(|work| work.poll(cx)) {
                Some(Poll::Pending) => return Poll::Pending,
                Some(Poll::Ready(how)) => work.take().map_or(Over::Lost, |work| work.over(how)),
                None => Over::Lost,
            },
            #[cfg(not(target_family = "wasm"))]
            Place::Beside(place) => {
                let mut place = lock(place);
                let Some(over) = place.over.take() else {
                    place.host = Some(cx.waker().clone());
                    return Poll::Pending;
                };
                over
            }
        };
        self.over = Some(over);
        Poll::Ready(())
    }

    /// Ready when more news may wait.
    pub fn poll_room(&self, cx: &mut Context<'_>) -> Poll<()> {
        let mut waiting = lock(&self.waiting);
        if waiting.bytes < WAITING_BYTES_MAX {
            return Poll::Ready(());
        }
        waiting.host = Some(cx.waker().clone());
        Poll::Pending
    }

    /// Hands `news` to the writer, after [poll_room](Self::poll_room) was ready.
    pub fn give(&self, news: News) {
        let size = news.size().get();
        self.tell(|waiting| {
            waiting.bytes = waiting.bytes.saturating_add(size);
            waiting.news.push_back((size, news));
        });
    }

    /// Nothing follows.
    pub fn is_whole(&self) {
        self.tell(|waiting| waiting.is_whole = true);
    }

    /// Lets go of what waits: the writer ends as soon as it can.
    pub fn drop_rest(&self) {
        self.tell(|waiting| {
            waiting.is_dropped = true;
            waiting.news.clear();
            waiting.bytes = 0;
        });
    }

    fn tell(&self, change: impl FnOnce(&mut Waiting)) {
        let writer = {
            let mut waiting = lock(&self.waiting);
            change(&mut waiting);
            waiting.writer.take()
        };
        writer.into_iter().for_each(Waker::wake);
    }

    /// Why the writer is over, unless it wrote everything. Its writer stays for [writer](Self::writer).
    pub fn failure(&mut self) -> Option<RunError> {
        match self.over.take() {
            Some(Over::Failed(writer, e)) => {
                self.over = Some(Over::Written(writer));
                Some(RunError::Sink(e))
            }
            Some(Over::Lost) => Some(RunError::Sink("the thread that stores the recording panicked".into())),
            over => {
                self.over = over;
                None
            }
        }
    }

    /// The writer, once it is [over](Self::poll_over) and not lost.
    pub fn writer(&mut self) -> Option<W> {
        match self.over.take() {
            Some(Over::Written(writer) | Over::Failed(writer, _)) => Some(writer),
            Some(Over::Lost) | None => None,
        }
    }
}

/// A job that is dropped halfway leaves no thread that waits.
impl<W> Drop for Storing<W> {
    fn drop(&mut self) {
        let writer = {
            let mut waiting = lock(&self.waiting);
            waiting.is_dropped = true;
            waiting.news.clear();
            waiting.writer.take()
        };
        writer.into_iter().for_each(Waker::wake);
    }
}
