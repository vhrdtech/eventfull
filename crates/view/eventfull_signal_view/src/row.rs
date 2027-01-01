//! A signal as a row of a lane, with what was read of it: [LogicRow].

use std::fmt;
use std::sync::Arc;

use eventfull_signal::{LevelsBuf, ReadError, SignalRead};
use eventfull_time::Tick;

use crate::tile::{self, Place, Room, Source, Tile};
use crate::{Told, ValueStyle, at_tick};

/// Tiles a row keeps besides those the last layout used: a pan back reads nothing.
const SPARE_TILES_MAX: usize = 8;

/// Room that rows share while they read.
#[derive(Debug, Default)]
pub struct LogicScratch {
    pub(crate) room: Room,
}

/// A signal as a row of a [LogicLane](crate::LogicLane), with what was read of it.
///
/// Its ticks count the clock of the axis it is laid out on: a signal of another clock is mapped first
/// ([eventfull_signal::joined_mapped]).
pub struct LogicRow {
    signal: Arc<dyn SignalRead>,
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

    /// Why the last read gave nothing; None where it did.
    pub fn failed(&self) -> Option<&ReadError> {
        self.failed.as_ref().map(|(_, e)| e)
    }

    /// The tile at `place`, read where it is not kept; None where it does not read.
    pub(crate) fn tile(&mut self, place: Place, used: u64, scratch: &mut LogicScratch) -> Option<&Tile> {
        let known_to = self.signal.known_to();
        let kept = self.tiles.iter().position(|t| t.place == place);
        let is_ready = kept.and_then(|i| self.tiles.get(i)).is_some_and(|t| t.is_up_to_date(known_to));
        if !is_ready && !self.failed.as_ref().is_some_and(|(at, e)| *at >= known_to && !e.is_away()) {
            let mut tile = match kept {
                Some(i) => self.tiles.swap_remove(i),
                None => self.spare(place, used),
            };
            match self.read(&mut tile, place, scratch) {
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

    fn read(&mut self, tile: &mut Tile, place: Place, scratch: &mut LogicScratch) -> Result<(), ReadError> {
        let begins = match self.begins {
            Some(begins) => begins,
            None => *self.begins.insert(tile::begins(&*self.signal)?),
        };
        let of = Source { signal: &*self.signal, style: &self.style, begins };
        tile.read(place, &of, &mut scratch.room)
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
