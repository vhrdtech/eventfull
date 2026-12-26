//! A tile whose picture a module draws.

use core::ops::ControlFlow;
use core::time::Duration;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_chart_api::{Card, ChartInfoOwned, ChartKind, ChartModuleDyn, Deed, Offered, Why};
use eventfull_chart_draw::Origin;
use exact_units::Ppm;
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::{Ask, Drafter, Failure, Picture, Rights};

/// How long an ask waits before the picture that is there is marked as old.
pub const LATE: Duration = Duration::from_secs(1);
/// The longest a picture may take.
pub const WORK_MAX: Duration = Duration::from_secs(30);

/// A chart of a module, as a tile has it.
pub struct Maker {
    /// The module, in the app or a program of its own.
    pub module: Arc<dyn ChartModuleDyn>,
    /// Its chart.
    pub info: ChartInfoOwned,
    /// The module's name from its checked shape. The head of the tile always says it: "drawn by the module NAME".
    pub name: String,
}

/// What a tile needs of the app.
#[derive(Clone)]
pub struct Port {
    /// The time since some moment, which never goes back.
    pub now: Arc<dyn Fn() -> Duration + Send + Sync>,
    /// Called on a thread of the tile when there is something new to show, such as to ask for a frame.
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

/// The state of a tile's picture.
#[derive(Debug, Clone)]
pub enum State {
    /// Nothing was asked.
    Idle,
    /// The picture is that of the last ask.
    Current,
    /// A newer one is on its way.
    Waiting,
    /// It is on its way for longer than [LATE]. The picture is old.
    Late {
        /// For how long.
        since: Duration,
    },
    /// The last ask gave no picture. The one there is old.
    Failed(Arc<Failure>),
}

impl State {
    /// Whether the picture is old. Then the tile says so, with the reason, and no click sets anything.
    pub const fn is_old(&self) -> bool {
        matches!(self, Self::Late { .. } | Self::Failed(_))
    }
}

/// What a tile shows now.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The last good picture.
    pub picture: Option<Arc<Picture>>,
    /// Whether that is the newest.
    pub state: State,
    /// How much of the next one is done, where the module says it.
    pub done: Option<Ppm<u32>>,
}

/// One chart of a module in a tile, or over a chart of the app.
///
/// [Self::ask] and [Self::show] return at once, whatever the module does. One picture is drawn at a time, on a thread that
/// lives only as long as there is something to draw. Of the asks that come meanwhile only the newest is kept. A module
/// that never answers keeps its one thread. One that is a program of its own is ended at the contract's limit of a call.
///
/// A tile is for one chart: another chart is another tile, so that an old picture is never one of another chart.
pub struct Tile {
    maker: Arc<Maker>,
    port: Port,
    rights: Rights,
    shared: Arc<Mutex<Work>>,
}

/// What the tile and its thread share.
#[derive(Default)]
struct Work {
    /// The newest ask, and since when one waits here.
    waiting: Option<(Duration, Box<Ask>)>,
    /// Since when the ask that is drawn was waiting.
    running: Option<Duration>,
    /// There is a thread.
    has_thread: bool,
    /// The tile is gone.
    is_closed: bool,
    picture: Option<Arc<Picture>>,
    /// Why the last ask gave no picture.
    failure: Option<Arc<Failure>>,
    done: Option<Ppm<u32>>,
}

impl Tile {
    /// A tile that shows the chart of `maker`. No click sets anything until [Self::allow] says so.
    pub fn new(maker: Maker, port: Port) -> Self {
        Self {
            maker: Arc::new(maker),
            port,
            rights: Rights::default(),
            shared: Arc::default(),
        }
    }

    /// The chart, and the name of its module for the head of the tile.
    pub fn maker(&self) -> &Maker {
        &self.maker
    }

    /// Says what clicks may do from now on, also those on the picture that is there. A module hears of it with the next
    /// ask.
    pub const fn allow(&mut self, rights: Rights) {
        self.rights = rights;
    }

    /// Asks for a picture. It takes the place of an ask that still waits.
    pub fn ask(&self, ask: Ask) {
        let ask = ask.allow(self.rights);
        let now = (self.port.now)();
        let mut work = lock(&self.shared);
        let since = work.waiting.take().map_or(now, |(since, _)| since);
        work.waiting = Some((since, Box::new(ask)));
        if work.has_thread {
            return;
        }
        work.has_thread = true;
        drop(work);
        let (maker, port, shared) = (Arc::clone(&self.maker), self.port.clone(), Arc::clone(&self.shared));
        let thread = std::thread::Builder::new().name("module chart".to_owned());
        if let Err(cause) = thread.spawn(move || draw_all(&maker, &port, &shared)) {
            let mut work = lock(&self.shared);
            work.has_thread = false;
            work.waiting = None;
            work.failure = Some(Arc::new(Failure::Thread(cause)));
        }
    }

    /// What there is to show now.
    pub fn show(&self) -> Shown {
        let now = (self.port.now)();
        let work = lock(&self.shared);
        let since = work.running.or_else(|| work.waiting.as_ref().map(|(since, _)| *since));
        let since = since.map(|since| now.saturating_sub(since));
        let state = match (&work.failure, since) {
            (_, Some(since)) if since > LATE => State::Late { since },
            // it holds until there is a picture again
            (Some(failure), _) => State::Failed(Arc::clone(failure)),
            (None, Some(_)) => State::Waiting,
            (None, None) if work.picture.is_some() => State::Current,
            (None, None) => State::Idle,
        };
        Shown { picture: work.picture.clone(), state, done: work.done }
    }

    /// The card at the mark `origin` of `picture`: the module's lines, and what a click does, in the app's own terms. `None`:
    /// it is no mark of the module.
    ///
    /// `offered` is what the app has now. Its `may_set` is not taken: the [Rights] decide.
    pub fn card<'p>(&self, picture: &'p Arc<Picture>, origin: Origin, offered: &Offered<'_>) -> Option<Card<'p>> {
        picture.card(origin, &self.now(picture, offered))
    }

    /// What a click on the mark `origin` of `picture` does now. `picture` is the one whose card the person saw, never the
    /// newest one: a click that sets a property is refused when another picture is there by now, or this one is old.
    ///
    /// Nothing is done here: the app does it. Before it sets a property it says in its own words which device, which
    /// property and which value.
    ///
    /// # Errors
    ///
    /// What the click names is no longer there, or not allowed.
    pub fn deed(&self, picture: &Arc<Picture>, origin: Origin, offered: &Offered<'_>) -> Result<Option<Deed>, Why> {
        picture.deed(origin, &self.now(picture, offered))
    }

    /// `offered` with the right that clicks on `picture` have now.
    fn now<'o>(&self, picture: &Arc<Picture>, offered: &Offered<'o>) -> Offered<'o> {
        let shown = self.show();
        let is_shown = shown.picture.is_some_and(|shown| Arc::ptr_eq(&shown, picture));
        let is_tile = picture.kind() == ChartKind::Tile;
        let may_set = self.rights.may_set() && is_shown && is_tile && !shown.state.is_old();
        Offered { may_set, ..*offered }
    }
}

/// The thread ends at its next call. Nobody waits for it.
impl Drop for Tile {
    fn drop(&mut self) {
        let mut work = lock(&self.shared);
        work.is_closed = true;
        work.waiting = None;
    }
}

fn lock(work: &Mutex<Work>) -> MutexGuard<'_, Work> {
    // no code of a module or the app runs under this lock, so what it holds is whole
    work.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Draws what is asked until nothing waits.
fn draw_all(maker: &Maker, port: &Port, shared: &Mutex<Work>) {
    while let Some(ask) = next(shared) {
        // a panic of the module's code ends only this picture
        let made = catch_unwind(AssertUnwindSafe(|| draw(maker, port, shared, &ask))).unwrap_or(Err(Failure::Panicked));
        let mut work = lock(shared);
        work.running = None;
        work.done = None;
        match made {
            Ok(picture) => {
                work.picture = Some(Arc::new(picture));
                work.failure = None;
            }
            Err(failure) => work.failure = Some(Arc::new(failure)),
        }
        drop(work);
        // the panic was told where it happened; the next picture is drawn all the same
        drop(catch_unwind(AssertUnwindSafe(|| (port.wake)())));
    }
}

/// The next ask; without one the thread is done.
fn next(shared: &Mutex<Work>) -> Option<Box<Ask>> {
    let mut work = lock(shared);
    let Some((since, ask)) = work.waiting.take() else {
        work.has_thread = false;
        return None;
    };
    work.running = Some(since);
    Some(ask)
}

fn draw(maker: &Maker, port: &Port, shared: &Mutex<Work>, ask: &Ask) -> Result<Picture, Failure> {
    let begun = (port.now)();
    let is_too_long = || (port.now)().saturating_sub(begun) > WORK_MAX;
    let pace = |done| {
        let mut work = lock(shared);
        work.done = done;
        if work.is_closed || is_too_long() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let cx = CallContext::local();
    let drawn = block_on(Drafter::new(&*maker.module, &cx, &maker.info).draw(ask, &pace));
    let drawn = drawn.map_err(|failure| {
        if is_too_long() {
            Failure::TooLong { max: WORK_MAX }
        } else {
            failure
        }
    })?;
    Picture::new(drawn, ask)
}
