//! A tile whose picture a module draws.

use core::ops::ControlFlow;
use core::time::Duration;
use std::sync::{Arc, Mutex};

use eventfull_chart_api::{Card, ChartInfoOwned, ChartKind, Deed, Offered, What, Why};
use eventfull_chart_draw::Origin;
use exact_units::Ppm;
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::source::{Turn, caught, lock};
use crate::{Ask, Drafter, Failure, Picture, Rights, Source};

/// How long an ask waits before the picture that is there is marked as old.
pub const LATE: Duration = Duration::from_secs(1);
/// The longest a picture may take.
pub const WORK_MAX: Duration = Duration::from_secs(30);

/// The state of a tile's picture.
#[derive(Debug, Clone)]
pub enum State {
    /// Nothing was asked.
    Idle,
    /// The picture is that of the last ask.
    Current,
    /// A newer one is on its way. Clicks still go by the picture that is there.
    Waiting,
    /// It is on its way for longer than [LATE]. The picture is old.
    ///
    /// Nothing wakes the app for it. While a tile is [Waiting](Self::Waiting), look again after [LATE].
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
/// [Self::ask] and [Self::show] return at once, whatever the module does. The [Source] draws one picture at a time, for this
/// tile or another. Of the asks that come meanwhile only the newest is kept.
///
/// A tile is for one chart: another chart is another tile, so that an old picture is never one of another chart.
pub struct Tile {
    source: Arc<Source>,
    rights: Rights,
    shared: Arc<Shared>,
}

/// What a tile and the thread of its source share.
struct Shared {
    info: ChartInfoOwned,
    work: Mutex<Work>,
}

#[derive(Default)]
struct Work {
    /// The newest ask, and since when one waits here.
    waiting: Option<(Duration, Box<Ask>)>,
    /// Since when the ask that is drawn was waiting.
    running: Option<Duration>,
    /// It waits for its turn at the source.
    is_queued: bool,
    /// The tile is gone.
    is_closed: bool,
    picture: Option<Arc<Picture>>,
    /// Why the last ask gave no picture.
    failure: Option<Arc<Failure>>,
    done: Option<Ppm<u32>>,
}

impl Tile {
    /// A tile that shows the chart `info` of the module `source`. No click sets anything until [Self::allow] says so.
    pub fn new(source: Arc<Source>, info: ChartInfoOwned) -> Self {
        let shared = Arc::new(Shared { info, work: Mutex::default() });
        Self { source, rights: Rights::default(), shared }
    }

    /// Its module, whose name the app writes above the picture.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Its chart.
    pub fn info(&self) -> &ChartInfoOwned {
        &self.shared.info
    }

    /// Says what clicks may do from now on, also those on the picture that is there. A module hears of it with the next
    /// ask.
    pub const fn allow(&mut self, rights: Rights) {
        self.rights = rights;
    }

    /// Asks for a picture. It takes the place of an ask that still waits.
    pub fn ask(&self, ask: Ask) {
        let ask = ask.allow(self.rights);
        let now = (self.source.port.now)();
        let mut work = lock(&self.shared.work);
        let since = work.waiting.take().map_or(now, |(since, _)| since);
        work.waiting = Some((since, Box::new(ask)));
        if std::mem::replace(&mut work.is_queued, true) {
            return;
        }
        drop(work);
        let turn: Arc<dyn Turn> = Arc::<Shared>::clone(&self.shared);
        self.source.push(turn);
    }

    /// What there is to show now.
    pub fn show(&self) -> Shown {
        let now = (self.source.port.now)();
        let work = lock(&self.shared.work);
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

    /// What a click on the mark `origin` of `picture` does now, when that is what the person saw.
    ///
    /// `seen` is what the [card](Self::card) said a click does, as it was on the screen at the click. A click before the card
    /// was there does nothing. So neither a new picture under the pointer nor a mark that is hard to see does another thing
    /// than the card says. A click that sets a property is also refused when another picture is there by now, or this one is
    /// old.
    ///
    /// Nothing is done here: the app does it. Before it sets a property it says in its own words which device, which
    /// property and which value. Where it asks for a yes, it calls [Self::still_may] after that.
    ///
    /// # Errors
    ///
    /// What the click names is no longer there, not allowed, or not what the card said.
    pub fn deed(&self, picture: &Arc<Picture>, origin: Origin, seen: &Deed, offered: &Offered<'_>) -> Result<Deed, Why> {
        let deed = picture.deed(origin, &self.now(picture, offered))?;
        deed.filter(|deed| deed == seen).ok_or(Why::Unfit(What::Click))
    }

    /// Whether `deed` may still be done, after a person took time to say yes: the rights hold, and the property is there and
    /// takes the value. The picture may be another by then, as the person said yes to this value.
    ///
    /// # Errors
    ///
    /// It may not.
    pub fn still_may(&self, deed: &Deed, offered: &Offered<'_>) -> Result<(), Why> {
        let Deed::Set { property, value } = deed else {
            return Ok(());
        };
        if !self.rights.may_set() {
            return Err(Why::NotAllowed(What::Click));
        }
        let of = offered.properties.iter().find(|of| of.key == *property).ok_or(Why::NoPlace(What::Property))?;
        if of.min <= *value && *value <= of.max {
            Ok(())
        } else {
            Err(Why::Number(What::Property))
        }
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

/// The drawing ends before its next call. Nobody waits for it.
impl Drop for Tile {
    fn drop(&mut self) {
        let mut work = lock(&self.shared.work);
        work.is_closed = true;
        work.waiting = None;
    }
}

impl Turn for Shared {
    fn draw(&self, source: &Source) {
        let mut work = lock(&self.work);
        work.is_queued = false;
        let Some((since, ask)) = work.waiting.take() else {
            return;
        };
        work.running = Some(since);
        drop(work);
        // a panic of the module's code ends only this picture
        let made = caught(|| self.picture(source, &ask)).unwrap_or(Err(Failure::Panicked));
        let mut work = lock(&self.work);
        work.running = None;
        work.done = None;
        match made {
            Ok(picture) => {
                work.picture = Some(Arc::new(picture));
                work.failure = None;
            }
            Err(failure) => work.failure = Some(Arc::new(failure)),
        }
    }

    fn fail(&self, cause: &Arc<std::io::Error>) {
        let mut work = lock(&self.work);
        work.is_queued = false;
        work.waiting = None;
        work.failure = Some(Arc::new(Failure::Thread(Arc::clone(cause))));
    }
}

impl Shared {
    fn picture(&self, source: &Source, ask: &Ask) -> Result<Picture, Failure> {
        let now = &source.port.now;
        let begun = now();
        let is_too_long = || now().saturating_sub(begun) > WORK_MAX;
        let pace = |done| {
            let is_closed = {
                let mut work = lock(&self.work);
                work.done = done;
                work.is_closed
            };
            if is_closed || is_too_long() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let cx = CallContext::local();
        let drawn = block_on(Drafter::new(&*source.module, &cx, &self.info).draw(ask, &pace));
        let drawn = drawn.map_err(|failure| {
            if is_too_long() {
                Failure::TooLong { max: WORK_MAX }
            } else {
                failure
            }
        })?;
        Picture::new(drawn, ask)
    }
}
