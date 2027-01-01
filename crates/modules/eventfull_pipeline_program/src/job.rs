//! The one job of the program: ready, attached, over.

use std::future::ready as now;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker, ready};
use std::thread::{self, Thread};
use std::time::{Duration, Instant, SystemTime};

use eventfull_feed::{Broken, Carrier, CarrierHalf, FeedReader, FeedWriter, Receiver, WriteItems as _, halves};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, FrameOwned, Input, Limits, Position, WantedOwned};
use eventfull_module::feed::{FeedModule, ModuleCarrier};
use eventfull_pipeline::private::said;
use eventfull_pipeline::{Control, Engine, Error, Job, Now, Opens, Step};
use eventfull_pipeline_api::{At, OpenedPartOwned, StatusOwned};
use tokio::sync::{mpsc, watch};

use crate::log;

/// The job of a program, from its start to its end.
#[derive(Default)]
pub struct Work {
    state: Mutex<State>,
    /// Counts the changes of the state, so who waits for a job hears of it
    changed: watch::Sender<u64>,
    /// Where what the app opened goes in, for its one stream
    way_in: Mutex<Option<mpsc::Sender<OpenedPartOwned>>>,
}

/// What the app hands over. The app itself ends it after a stop.
struct FromApp(Option<mpsc::Receiver<OpenedPartOwned>>);

impl Opens for FromApp {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<OpenedPartOwned>> {
        self.0.as_mut().map_or(Poll::Ready(None), |parts| parts.poll_recv(cx))
    }

    fn stop(&mut self) {}
}

/// The clocks of the PC. The time since the start is that of the job.
struct Clocks(Instant);

impl Now for Clocks {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn utc(&self) -> Option<Duration> {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()
    }
}

#[derive(Default)]
enum State {
    /// No job was started.
    #[default]
    Idle,
    /// Started, and no feed is attached. Where the app opens something, its news come by the second.
    Ready(Box<Job>, Option<mpsc::Receiver<OpenedPartOwned>>),
    /// It ran or runs: a program runs one job in its life.
    Begun(Control, Arc<Progress<ModuleCarrier>>),
}

type Half = CarrierHalf<Counted<ModuleCarrier>>;

impl Work {
    /// Takes the job in.
    pub fn start(&self, job: impl FnOnce() -> Result<Job, Error>) -> Result<(), Error> {
        let mut state = self.lock();
        if !matches!(*state, State::Idle) {
            return Err(Error::Busy);
        }
        let job = job()?;
        let opens = job.info().source.as_ref().is_some_and(|source| !source.opens.is_empty());
        // one part waits here at most, so that the app takes nothing more while the job has no room
        let (way_in, way_out) = opens.then(|| mpsc::channel(1)).unzip();
        *state = State::Ready(Box::new(job), way_out);
        drop(state);
        *lock(&self.way_in) = way_in;
        Ok(())
    }

    /// Where the news go of what the app opened: once, for a source that is started and names something.
    pub fn way_in(&self) -> Option<mpsc::Sender<OpenedPartOwned>> {
        lock(&self.way_in).take()
    }

    /// The handle on the job that runs or ran.
    pub fn control(&self) -> Option<Control> {
        match &*self.lock() {
            State::Begun(control, _) => Some(control.clone()),
            _ => None,
        }
    }

    /// Ends the job at the next batch, also one that waits for its input. Without a job it does nothing.
    pub fn stop(&self) {
        if let Some((control, progress)) = self.begun() {
            control.stop();
            let thread = progress.lock().thread.clone();
            thread.into_iter().for_each(Waker::wake);
        }
    }

    /// How the job goes; None before it began. What it says is done has reached the app, with all that came of it.
    pub fn status(&self) -> Option<StatusOwned> {
        let (control, progress) = self.begun()?;
        // in this order: what the thread sent by now covers what the status said before
        let status = control.status();
        Some(progress.status(status))
    }

    /// Whether the job is over and the app did not take all of its output yet.
    pub fn is_on_its_way(&self) -> bool {
        self.begun().is_some_and(|(_, progress)| progress.is_on_its_way())
    }

    fn begun(&self) -> Option<(Control, Arc<Progress<ModuleCarrier>>)> {
        match &*self.lock() {
            State::Begun(control, progress) => Some((control.clone(), Arc::clone(progress))),
            _ => None,
        }
    }

    /// Tells when a job began.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // the state is replaced as a whole, so it is one or the other also after a panic
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self, request: &AttachOwned, carrier: ModuleCarrier) -> Result<(Running, Vec<WantedOwned>), FeedErrorOwned> {
        let mut state = self.lock();
        let (job, way_out) = match std::mem::take(&mut *state) {
            State::Ready(job, way_out) => (*job, way_out),
            other => {
                *state = other;
                return Err(FeedErrorOwned::UnknownRun);
            }
        };
        let wanted = job.wanted().to_vec();
        let carrier = Counted::new(carrier);
        let progress = Arc::new(Progress::new(&carrier));
        let (near, far) = halves(carrier);
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&request.inputs);
        let started = Instant::now();
        let engine = Engine::new(
            job,
            &request.inputs,
            FeedReader::new(near, receiver),
            FeedWriter::new(far, &request.limits),
            Clocks(started),
        )
        .with_opens(FromApp(way_out));
        *state = State::Begun(engine.control().clone(), Arc::clone(&progress));
        drop(state);
        self.changed.send_modify(|changes| *changes = changes.wrapping_add(1));
        Ok((Running { engine, progress, started, inputs: request.inputs.clone() }, wanted))
    }
}

/// The feed of the job.
pub struct JobFeed(pub Arc<Work>);

impl FeedModule for JobFeed {
    /// The feed begins with the job. One that lost its link is over: the app starts a new program, which does it again.
    fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> impl Future<Output = Result<AttachedOwned, FeedErrorOwned>> + Send {
        now(self.start(&request, carrier))
    }

    fn detach(&self) -> impl Future<Output = ()> + Send {
        self.0.stop();
        now(())
    }
}

impl JobFeed {
    /// Starts the thread of the job.
    fn start(&self, request: &AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let (running, wanted) = self.0.begin(request, carrier)?;
        let thread = thread::Builder::new().name("pipeline".to_owned());
        let spawned = thread.spawn(move || {
            if let Err(error) = running.run() {
                log(&format!("the feed of the job stopped: {error}"));
            }
        });
        spawned.map_err(|e| FeedErrorOwned::Refused(format!("no thread for the job: {e}")))?;
        Ok(AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted })
    }
}

/// The job on its thread.
struct Running {
    engine: Engine<FeedReader<Half>, FeedWriter<Half>>,
    progress: Arc<Progress<ModuleCarrier>>,
    /// The clock of the engine begins here
    started: Instant,
    inputs: Vec<Input>,
}

/// Wakes the thread of the job.
struct Awake {
    thread: Thread,
    /// Kept beside the thread's own token, which the author's code may take
    woken: AtomicBool,
}

impl Wake for Awake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

impl Running {
    /// Runs the job to its end on this thread: until the app took all of the output.
    ///
    /// A pipeline that panics has no state to go on with. The app gets what came out before, and where it stopped, then the
    /// feed breaks: for the app the program died.
    fn run(mut self) -> Result<(), String> {
        let awake = Arc::new(Awake { thread: thread::current(), woken: AtomicBool::new(false) });
        let waker = Waker::from(Arc::clone(&awake));
        let mut cx = Context::from_waker(&waker);
        // before the first poll, which sees a stop from before
        self.progress.lock().thread = Some(waker.clone());
        let mut woken_at = None;
        loop {
            match catch_unwind(AssertUnwindSafe(|| self.poll(&mut cx))) {
                Ok(Poll::Ready(over)) => return over,
                Ok(Poll::Pending) => {
                    // a time that brought nothing: the engine waits for the app too
                    let at = self.engine.wake_at().filter(|at| Some(*at) != woken_at);
                    if self.sleep(&awake, at) {
                        woken_at = at;
                    }
                }
                Err(panic) => {
                    while self.poll_rest(&mut cx).is_pending() {
                        self.sleep(&awake, None);
                    }
                    self.progress.stepped();
                    let said = format!("The pipeline panicked: {}", said(panic.as_ref()));
                    self.progress.lock().fault = Some(self.fault(&said));
                    let Self { engine, .. } = self;
                    // the author's code runs here too
                    if catch_unwind(AssertUnwindSafe(move || drop(engine))).is_err() {
                        log("the pipeline panicked again as it was given up");
                    }
                    return Err(said);
                }
            }
        }
    }

    /// Until the thread is woken, or it is `at` on the clock of the engine: whether that came first.
    fn sleep(&self, awake: &Awake, at: Option<Duration>) -> bool {
        while !awake.woken.swap(false, Ordering::Acquire) {
            let Some(at) = at else {
                thread::park();
                continue;
            };
            let left = at.saturating_sub(self.started.elapsed());
            if left.is_zero() {
                return true;
            }
            thread::park_timeout(left);
        }
        false
    }

    /// Ready once the job is over and the app took all of it.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), String>> {
        loop {
            // all that the batches before put out goes first: the next one may take long, or never end
            if self.progress.waits_for_room() {
                if let Poll::Ready(sent) = self.engine.writer_mut().poll_room(cx) {
                    sent.map_err(|e| e.to_string())?;
                }
                self.progress.stepped();
                if self.progress.waits_for_room() {
                    return Poll::Pending;
                }
            }
            self.progress.lock().steps = true;
            let step = self.engine.poll_step(cx).map_err(|e| e.to_string())?;
            if step.is_ready()
                && let Poll::Ready(sent) = self.engine.writer_mut().poll_room(cx)
            {
                sent.map_err(|e| e.to_string())?;
            }
            self.progress.stepped();
            if let Step::Over(_) = ready!(step) {
                self.progress.lock().over = true;
                let finished = self.engine.writer_mut().poll_finish(cx).map_err(|e| e.to_string());
                self.progress.stepped();
                return finished;
            }
        }
    }

    /// Ready once the app took what the batches before a panic put out, or the link broke.
    fn poll_rest(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if let Poll::Ready(Err(_)) = self.engine.writer_mut().poll_room(cx) {
            return Poll::Ready(());
        }
        if self.progress.has_arrived() {
            return Poll::Ready(());
        }
        // asked for room, the carrier wakes the thread also when more is taken
        let carrier = self.engine.writer_mut().carrier_mut();
        carrier.taken();
        match carrier.poll_ready(cx) {
            Poll::Ready(Err(_)) => Poll::Ready(()),
            _ => Poll::Pending,
        }
    }

    /// What the status says after a panic.
    fn fault(&self, said: &str) -> Error {
        let error = Error::failed(said).shown();
        // with several inputs only the positions tell where it was
        let [input] = self.inputs.as_slice() else { return error };
        let done = self.engine.control().status().done;
        let next = done.iter().find(|done| done.track == input.track).map_or(input.first_item, |done| done.next_item);
        error.at(At { track: input.track, item: next })
    }
}

/// The carrier of the feed, which counts what goes out.
struct Counted<C: Carrier>(Arc<Mutex<Link<C>>>);

struct Link<C> {
    /// None once the feed is over
    carrier: Option<C>,
    /// The frames sent
    sent: u64,
    /// It had no room when it was asked last, so more may wait
    full: bool,
    /// The count that the sender saw last
    seen: u64,
    /// The count at the end
    taken: u64,
}

impl<C: Carrier> Link<C> {
    fn taken(&mut self) -> u64 {
        if let Some(carrier) = &self.carrier {
            self.taken = carrier.taken();
        }
        self.taken
    }
}

/// Nothing panics between two changes that belong together.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<C: Carrier> Counted<C> {
    fn new(carrier: C) -> Self {
        Self(Arc::new(Mutex::new(Link { carrier: Some(carrier), sent: 0, full: false, seen: 0, taken: 0 })))
    }
}

impl<C: Carrier> Carrier for Counted<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        let mut link = lock(&self.0);
        let Some(carrier) = &mut link.carrier else {
            return Poll::Ready(Err(Broken::default()));
        };
        let ready = carrier.poll_ready(cx);
        link.full = ready.is_pending();
        if let Poll::Ready(Err(_)) = &ready
            && link.taken() > link.seen
        {
            // the count was read for a status, and the sender does not know it: with it, the feed may be complete
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        ready
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        let mut link = lock(&self.0);
        let Some(carrier) = &mut link.carrier else {
            return Err(Broken::default());
        };
        carrier.send(frame)?;
        link.sent = link.sent.saturating_add(1);
        Ok(())
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        match &mut lock(&self.0).carrier {
            Some(carrier) => carrier.poll_receive(cx),
            None => Poll::Ready(Err(Broken::default())),
        }
    }

    fn taken(&self) -> u64 {
        let mut link = lock(&self.0);
        link.seen = link.taken();
        link.seen
    }
}

impl<C: Carrier> Drop for Counted<C> {
    /// The feed is over with the carrier, though a status still asks for its count.
    fn drop(&mut self) {
        let mut link = lock(&self.0);
        link.taken();
        let carrier = link.carrier.take();
        drop(link);
        drop(carrier);
    }
}

/// What of the work the app has, with its output.
///
/// An app that starts the job again goes on from there. So an input counts as done only when all that came of it was taken
/// at the other end, not when the pipeline was through with it.
struct Progress<C> {
    link: Arc<Mutex<Link<C>>>,
    marks: Mutex<Marks>,
}

#[derive(Default)]
struct Marks {
    /// A step is at work: what it did may not be sent
    steps: bool,
    /// So many frames hold all that the steps before put out. None while a part of it waits for room.
    sent: Option<u64>,
    /// Positions that hold once so many frames are taken
    next: Option<(u64, Vec<Position>)>,
    /// Positions that hold
    done: Vec<Position>,
    over: bool,
    /// Wakes the thread of the job
    thread: Option<Waker>,
    /// How the pipeline panicked
    fault: Option<Error>,
}

impl<C: Carrier> Progress<C> {
    fn new(carrier: &Counted<C>) -> Self {
        Self { link: Arc::clone(&carrier.0), marks: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Marks> {
        lock(&self.marks)
    }

    /// A step is over, and what it put out was sent as far as there is room.
    fn stepped(&self) {
        let link = lock(&self.link);
        let sent = (!link.full).then_some(link.sent);
        drop(link);
        let mut marks = self.lock();
        marks.sent = sent;
        marks.steps = false;
    }

    /// `status`, as the engine said it just now, with the positions that hold.
    fn status(&self, status: StatusOwned) -> StatusOwned {
        let taken = lock(&self.link).taken();
        let mut marks = self.lock();
        marks.settle(taken);
        // during a batch the engine says what the steps before did
        let sent = marks.sent.filter(|_| status.working.is_some() || !marks.steps);
        if let Some(sent) = sent
            && marks.next.is_none()
            && marks.done != status.done
        {
            marks.next = Some((sent, status.done.clone()));
            marks.settle(taken);
        }
        let done = marks.done.clone();
        match &marks.fault {
            Some(fault) => StatusOwned { done, working: None, error: Some(fault.clone()), ..status },
            None => StatusOwned { done, ..status },
        }
    }

    /// Whether the job is over and the app did not take all of it.
    fn is_on_its_way(&self) -> bool {
        let (sent, taken, is_open) = {
            let mut link = lock(&self.link);
            (link.sent, link.taken(), link.carrier.is_some())
        };
        is_open && taken < sent && self.lock().over
    }

    /// Whether output of a job that goes on waits for room in the link.
    fn waits_for_room(&self) -> bool {
        // one lock after the other, never both
        let is_full = lock(&self.link).full;
        is_full && !self.lock().over
    }

    /// Whether all of the output was sent and taken.
    fn has_arrived(&self) -> bool {
        let mut link = lock(&self.link);
        !link.full && link.taken() >= link.sent
    }
}

impl Marks {
    /// So many frames are taken.
    fn settle(&mut self, taken: u64) {
        if let Some((_, done)) = self.next.take_if(|(sent, _)| *sent <= taken) {
            self.done = done;
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_feed_api::RunId;
    use exact_units::Micros;
    use ww_tape::{ItemNum, TrackNum};

    use super::*;

    /// A link whose other end takes frames as the test says.
    struct Hand {
        taken: Arc<Mutex<u64>>,
        broken: bool,
    }

    impl Carrier for Hand {
        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Broken>> {
            Poll::Ready(if self.broken { Err(Broken::default()) } else { Ok(()) })
        }
        fn send(&mut self, _: FrameOwned) -> Result<(), Broken> {
            Ok(())
        }
        fn poll_receive(&mut self, _: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
            Poll::Pending
        }
        fn taken(&self) -> u64 {
            *lock(&self.taken)
        }
    }

    fn at(item: u64, working: Option<u64>) -> StatusOwned {
        let done = Position {
            track: TrackNum::new(11),
            run: RunId { record: [1; 16], nonce: 1 },
            next_item: ItemNum::new(item),
            known_to: None,
        };
        StatusOwned {
            done: vec![done],
            working: working.map(Micros::new),
            ..StatusOwned::idle()
        }
    }

    #[test]
    fn an_item_is_done_once_the_app_has_what_came_of_it() {
        let taken = Arc::new(Mutex::new(0));
        let mut carrier = Counted::new(Hand { taken: Arc::clone(&taken), broken: false });
        let progress = Progress::new(&carrier);
        progress.lock().steps = true;
        assert!(progress.status(at(64, None)).done.is_empty(), "the step has not sent anything");

        carrier.send(FrameOwned::Finish).expect("it is sent");
        progress.stepped();
        progress.lock().steps = true;
        // the next batch hangs: what the one before did still arrives
        assert!(progress.status(at(64, Some(5))).done.is_empty(), "it is on its way");
        *lock(&taken) = 1;
        assert_eq!(progress.status(at(64, Some(6))).done, at(64, None).done);
        assert_eq!(progress.status(at(128, None)).done, at(64, None).done, "the step is at work");
    }

    #[test]
    fn a_count_read_for_a_status_is_not_lost_for_the_sender() {
        let mut carrier = Counted::new(Hand { taken: Arc::new(Mutex::new(1)), broken: true });
        let progress = Progress::new(&carrier);
        progress.status(at(1, None));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(carrier.poll_ready(&mut cx).is_pending(), "the sender looks at the count first");
        assert_eq!(carrier.taken(), 1);
        assert!(matches!(carrier.poll_ready(&mut cx), Poll::Ready(Err(_))));
    }
}
