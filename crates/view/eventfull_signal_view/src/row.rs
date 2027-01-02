//! A signal as a row of a lane, with what was read of it: [LogicRow].

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use eventfull_signal::{LevelsBuf, ReadError, SignalRead};
use eventfull_time::{Moment, Tick};

use crate::route::Ground;
use crate::tile::{self, Place, Room, Source, Tile};
use crate::{SignalRoute, Told, ValueStyle, at_tick};

/// Tiles a row keeps besides those the last layout used: a pan back reads nothing.
const SPARE_TILES_MAX: usize = 8;

/// Room that rows share while they read.
#[derive(Debug, Default)]
pub struct LogicScratch {
    pub(crate) room: Room,
    /// Where the ticks of the last row on another clock lie, each with the piece of the axis it is over
    pub(crate) grounds: Vec<(usize, Ground)>,
    /// That row's clock, while the grounds are those of this layout
    pub(crate) ground_of: Option<Arc<SignalRoute>>,
}

/// A signal as a row of a [LogicLane](crate::LogicLane), with what was read of it.
///
/// Its ticks count the clock of the axis it is laid out on, or a clock of its own that a [SignalRoute] joins to it
/// ([Self::set_route]): each edge then stands at its exact place, between two ticks of the axis' clock too.
pub struct LogicRow {
    signal: Arc<dyn SignalRead>,
    /// The signal's clock where it is not the axis'
    route: Option<Arc<SignalRoute>>,
    name: String,
    style: ValueStyle,
    tiles: Vec<Tile>,
    /// Where the signal begins, once asked
    begins: Option<i64>,
    /// How far it was told when a read failed: it is not read again before more is
    failed: Option<(Tick, ReadError)>,
    /// Its state at the cursor's tick, as it was told up to the second one
    state: State,
}

/// What a row is at a tick, as text.
#[derive(Default)]
struct State {
    at: Option<(Tick, Tick)>,
    /// The place asked for last and the signal's tick there, of a signal on another clock
    place: Option<(Moment, Option<Tick>)>,
    text: String,
    levels: LevelsBuf,
}

impl fmt::Debug for LogicRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, tiles, failed, .. } = self;
        f.debug_struct("LogicRow")
            .field("name", name)
            .field("tiles", &tiles.len())
            .field("failed", failed)
            .finish_non_exhaustive()
    }
}

impl LogicRow {
    /// A row of `signal` named `name`, nothing read yet.
    pub fn new(signal: Arc<dyn SignalRead>, name: impl Into<String>, style: ValueStyle) -> Self {
        Self {
            signal,
            route: None,
            name: name.into(),
            style,
            tiles: Vec::new(),
            begins: None,
            failed: None,
            state: State::default(),
        }
    }

    /// The signal.
    pub fn signal(&self) -> &Arc<dyn SignalRead> {
        &self.signal
    }

    /// The signal's clock with its map to the axis', where it counts another.
    pub fn route(&self) -> Option<&Arc<SignalRoute>> {
        self.route.as_ref()
    }

    /// Takes the signal's ticks through `route` from now on; None where they count the axis' clock. What was read stays: it
    /// is kept by the signal's own ticks.
    pub fn set_route(&mut self, route: Option<Arc<SignalRoute>>) {
        self.route = route;
        self.state.place = None;
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How its values are written.
    pub fn style(&self) -> &ValueStyle {
        &self.style
    }

    /// Whether it is a bus: a band with a value.
    pub fn is_bus(&self) -> bool {
        self.signal.info().width.get() > 1
    }

    /// Writes its values as `style` from now on.
    pub fn set_style(&mut self, style: ValueStyle) {
        if self.style != style {
            self.style = style;
            self.forget();
        }
    }

    /// The same signal opened again, told further: what it told before is kept.
    pub fn follow(&mut self, signal: Arc<dyn SignalRead>) {
        if signal.info() != self.signal.info() || signal.known_to() < self.signal.known_to() {
            self.forget();
        }
        // a signal may begin after it was first looked at
        if self.begins.is_some_and(|begins| begins >= self.signal.known_to().0) {
            self.begins = None;
        }
        self.signal = signal;
        self.failed = None;
    }

    /// Lets go of everything read: the next layout reads anew, as where data was dropped or found damaged.
    pub fn forget(&mut self) {
        self.tiles.clear();
        self.begins = None;
        self.failed = None;
        self.state.at = None;
    }

    /// What it is settled at on `tick`, as text; empty where it is not known or does not read. A tick asked again is not
    /// read again.
    pub fn state_at(&mut self, tick: Tick) -> &str {
        let asked = Some((tick, self.signal.known_to()));
        let Self { signal, style, state, .. } = self;
        if state.at != asked {
            state.text.clear();
            let told = at_tick(&**signal, tick, &mut state.levels);
            // what is still on its way is asked again
            state.at = asked.filter(|_| !told.as_ref().is_err_and(ReadError::is_away));
            if let Ok(Told::Level { .. }) = told
                && style.write(&mut state.text, state.levels.levels(), signal.info().width.get()).is_err()
            {
                state.text.clear();
            }
        }
        &state.text
    }

    /// As [Self::state_at], at the place `m` of the axis' clock: the signal's state in force there. Empty also where the
    /// signal's clock has no tick for it.
    pub fn state_at_moment(&mut self, m: Moment) -> &str {
        match self.tick_at(m) {
            Some(tick) => self.state_at(tick),
            None => "",
        }
    }

    /// The signal's tick in force at the place `m` of the axis' clock; None where its map has none.
    fn tick_at(&mut self, m: Moment) -> Option<Tick> {
        let Some(route) = &self.route else { return Some(m.floor()) };
        if let Some((_, tick)) = self.state.place.filter(|(at, _)| *at == m) {
            return tick;
        }
        let tick = route.tick_at(m);
        self.state.place = Some((m, tick));
        tick
    }

    /// The ticks the signal is told over; None where that does not read.
    pub(crate) fn told(&mut self) -> Option<Range<i64>> {
        Some(self.begins().ok()?..self.signal.known_to().0)
    }

    fn begins(&mut self) -> Result<i64, ReadError> {
        match self.begins {
            Some(begins) => Ok(begins),
            None => Ok(*self.begins.insert(tile::begins(&*self.signal)?)),
        }
    }

    /// Why the last read gave nothing; None where it did.
    pub fn failed(&self) -> Option<&ReadError> {
        self.failed.as_ref().map(|(_, e)| e)
    }

    /// The tile at `place`, read where it is not kept; None where it does not read.
    pub(crate) fn tile(&mut self, place: Place, used: u64, room: &mut Room) -> Option<&Tile> {
        let known_to = self.signal.known_to();
        let kept = self.tiles.iter().position(|t| t.place == place);
        let is_ready = kept.and_then(|i| self.tiles.get(i)).is_some_and(|t| t.is_up_to_date(known_to));
        if !is_ready && !self.failed.as_ref().is_some_and(|(at, e)| *at >= known_to && !e.is_away()) {
            let mut tile = match kept {
                Some(i) => self.tiles.swap_remove(i),
                None => self.spare(place, used),
            };
            match self.read(&mut tile, place, room) {
                Ok(()) => {
                    self.failed = None;
                    self.tiles.push(tile);
                }
                Err(e) => self.failed = Some((known_to, e)),
            }
        }
        let tile = self.tiles.iter_mut().find(|t| t.place == place)?;
        tile.used = used;
        Some(tile)
    }

    /// The tile at `place`, where it is kept.
    pub(crate) fn kept(&self, place: Place) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.place == place)
    }

    fn read(&mut self, tile: &mut Tile, place: Place, room: &mut Room) -> Result<(), ReadError> {
        let begins = self.begins()?;
        let of = Source { signal: &*self.signal, style: &self.style, begins };
        tile.read(place, &of, room)
    }

    /// A tile to read into: the one used longest ago where enough are kept, for its room.
    fn spare(&mut self, place: Place, used: u64) -> Tile {
        let is_unused = |t: &&Tile| t.used + 1 < used;
        if self.tiles.iter().filter(is_unused).count() <= SPARE_TILES_MAX {
            return Tile::new(place);
        }
        let oldest = self.tiles.iter().enumerate().min_by_key(|(_, t)| t.used).map(|(i, _)| i);
        oldest.map_or_else(|| Tile::new(place), |i| self.tiles.swap_remove(i))
    }
}
