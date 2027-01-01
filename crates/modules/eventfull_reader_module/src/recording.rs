//! The author's end of a recording that is being written.

use std::collections::BTreeMap;

use eventfull_feed::{BankOut, EventItems, FeedSample};
use eventfull_feed_api::BundleOwned;
use eventfull_module_kit::{Item, Result, When, failed};
use eventfull_signal::{GapCause, Levels};
use eventfull_table_api::JobErrorOwned;
use eventfull_time::Tick;
use exact_units::Ppm;
use ww_tape::TrackNum;

use crate::Desk;
use crate::bank::{Bank, Put};
use crate::desk::Question;
use crate::feed::{Holds, Written, faulty};

/// The most bytes that go to the kit at once. A sample or an item that is larger goes alone.
const PIECE_MAX: usize = 256 << 10;
/// The most bytes of changes that wait in the banks of a recording together, until the author says that they are complete.
const WAITING_MAX: usize = 64 << 20;
/// What may be left of them once all that is complete went out. It is less than [WAITING_MAX], so that not each further change
/// has to look for some that are complete.
const LEFT_MAX: usize = 56 << 20;

/// A recording that is being written, from [Desk::open] to [finish](Self::finish).
///
/// - The items and samples of a track follow each other from number 0 on. The kit counts them.
/// - They are written in pieces of any size: the size changes nothing in what the app gets.
/// - Tracks may be written in turns, as they lie in the file.
/// - What is written for a track that nobody wants is dropped. [wants](Self::wants) saves the work for it.
/// - A bank of digital signals has changes of its signals: [change](Self::change), [lose](Self::lose), and
///   [advance](Self::advance), which says up to where they are complete.
/// - It rests by itself while the app has no room. Work that computes for long and writes little [rests](Self::rest).
///
/// A write that is wrong ends the work, with a sentence for the person: the methods give no error to look at for it.
#[derive(Debug)]
pub struct Recording<'a> {
    desk: &'a mut Desk,
    /// What is written for each track that is wanted.
    tracks: BTreeMap<TrackNum, Option<Out>>,
    /// The bytes that wait in its banks together.
    waiting: usize,
}

/// What is written for a track.
#[derive(Debug)]
enum Out {
    /// Items, or samples of so many numbers.
    Numbers(usize),
    Bank(Box<Bank>),
}

/// What became of something that was put into a bank.
#[derive(Debug)]
enum Went {
    /// It is in, or nobody wants the track.
    Well,
    /// It is in, and too much waits.
    Full,
    /// The track is no bank, or not there.
    NoBank,
    Wrong(JobErrorOwned),
}

impl<'a> Recording<'a> {
    pub(crate) fn new(desk: &'a mut Desk, tracks: BTreeMap<TrackNum, Option<Holds>>) -> Self {
        let out = |number, holds| match holds {
            Holds::Numbers(lanes) => Out::Numbers(lanes),
            Holds::Bank(shape) => Out::Bank(Box::new(Bank::new(number, shape))),
        };
        let tracks = tracks.into_iter().map(|(number, holds)| (number, holds.map(|holds| out(number, holds))));
        Self { desk, tracks: tracks.collect(), waiting: 0 }
    }

    /// Whether the app wants `track`.
    pub fn wants(&self, track: TrackNum) -> bool {
        self.tracks.get(&track).is_some_and(Option::is_some)
    }

    /// The numbers of a sample of `track`, for one to be written. None where it is dropped. A track the recording does not
    /// have gets an answer too: the kit says that it is not there.
    fn lanes(&self, track: TrackNum) -> Option<usize> {
        match self.tracks.get(&track) {
            Some(None) => None,
            Some(Some(Out::Numbers(lanes))) => Some(*lanes),
            Some(Some(Out::Bank(_))) | None => Some(1),
        }
    }

    /// The `len` bytes of the file at `at`, as [Desk::bytes].
    ///
    /// # Errors
    ///
    /// They do not lie within the file.
    pub async fn bytes(&mut self, at: u64, len: u64) -> Result<Vec<u8>> {
        self.desk.bytes(at, len).await
    }

    /// Rests, as [Desk::rest]. The app is told the last `done` also where the recording rests by itself.
    pub async fn rest(&mut self, done: Option<Ppm<u32>>) {
        self.desk.rest(done).await;
    }

    /// Writes whole samples, the channels interleaved, in the type that the track was found with.
    ///
    /// The first sample is at tick 0 of the track's clock, unless [start_samples](Self::start_samples) says otherwise.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<()> {
        let Some(lanes) = self.lanes(track) else { return Ok(()) };
        let lanes = lanes.max(1);
        let sample = lanes.saturating_mul(size_of::<T>()).max(1);
        let piece = PIECE_MAX.checked_div(sample).unwrap_or(1).max(1).saturating_mul(lanes);
        for values in values.chunks(piece) {
            let values = Written::Samples(T::wrap(values.to_vec()));
            self.desk.ask(Question::Write(track, values)).await?;
        }
        Ok(())
    }

    /// Says that the next sample of `track` is at `at`: for a track that does not start at tick 0, or a pause that the file
    /// tells the length of. It is more than a period after the last sample.
    ///
    /// Samples that are lost are a [gap](Self::gap), which needs no time.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn start_samples(&mut self, track: TrackNum, at: Tick) -> Result<()> {
        self.write(track, Written::Start(at)).await
    }

    /// Writes items of the author's type, each at a tick or over `start..end`, in order of start.
    ///
    /// # Errors
    ///
    /// An item cannot be written as bytes.
    pub async fn items<T: Item + Sync, W: Into<When> + Copy + Sync>(&mut self, track: TrackNum, items: &[(W, T)]) -> Result<()> {
        if self.lanes(track).is_none() {
            return Ok(());
        }
        let ty = T::ty();
        let mut piece = EventItems::default();
        for (when, item) in items {
            let payload = item.to_ww_bytes_owned().map_err(|e| failed(format!("A {} cannot be written: {e:?}.", ty.name)))?;
            let When { start, end } = (*when).into();
            piece.starts.push(start.0);
            piece.ends.push(end.0);
            piece.flags.push(0);
            piece.lengths.push(u32::try_from(payload.len()).map_err(failed)?);
            piece.payload.extend_from_slice(&payload);
            if size(&piece) >= PIECE_MAX {
                let full = core::mem::take(&mut piece);
                self.write(track, Written::Items(Box::new(full), Some(Box::new(ty)))).await?;
            }
        }
        self.write(track, Written::Items(Box::new(piece), Some(Box::new(ty)))).await
    }

    /// Writes items as columns: for items of bytes or of a type known only from the file, and for flags and relations.
    /// They are in order of start. The bytes of an item are not checked.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn item_columns(&mut self, track: TrackNum, items: EventItems) -> Result<()> {
        self.write(track, Written::Items(Box::new(items), None)).await
    }

    /// Says that the next `items` samples or items of `track` are lost, because the file is damaged there. The samples after
    /// them keep their time. A gap may be at the start, between, at the end, or all there is of a track.
    ///
    /// Items of an unknown number are no gap: they are named as left out.
    ///
    /// Of a bank, no signal is known from its last change on, or from where it [advanced](Self::advance) to if that is later,
    /// until the next [change](Self::change) of each. How many changes are lost is not kept: any number but 0 says the same.
    /// Where only some signals are lost, [lose](Self::lose) says it.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn gap(&mut self, track: TrackNum, items: u64) -> Result<()> {
        if items > 0 {
            self.flush(track, Bank::take_all).await?;
        }
        if let Some(Some(Out::Bank(bank))) = self.tracks.get_mut(&track)
            && (items == 0 || !bank.lose())
        {
            return Ok(());
        }
        self.write(track, Written::Gap(items)).await
    }

    /// Writes that the signal number `signal` of the bank `track` is at `level` from `at` on, and is known from then on.
    ///
    /// - The changes of one signal follow each other in time. Those of other signals may be written before or after them.
    /// - None is before the tick that the bank [advanced](Self::advance) to.
    /// - A level that the signal has already is no change, and is not counted.
    /// - A signal is not known before its first change.
    ///
    /// ```
    /// use eventfull_reader_module::signal::Levels;
    /// use eventfull_reader_module::{Recording, Result};
    /// use eventfull_time::Tick;
    /// use ww_tape::TrackNum;
    ///
    /// async fn pulse(recording: &mut Recording<'_>, bank: TrackNum) -> Result<()> {
    ///     let level = |value| Levels { value, other: None, strength: None };
    ///     recording.change(bank, 0, Tick(0), level(&[0])).await?;
    ///     recording.change(bank, 0, Tick(20), level(&[1])).await?;
    ///     recording.change(bank, 0, Tick(30), level(&[0])).await?;
    ///     // the file goes on to here, and nothing more happens before it
    ///     recording.advance(bank, Tick(100)).await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn change(&mut self, track: TrackNum, signal: u32, at: Tick, level: Levels<'_>) -> Result<()> {
        let went = self.put(track, (signal, at), |bank| bank.change(signal, at, level));
        self.went(track, at, went).await
    }

    /// Writes that the signal number `signal` of the bank `track` is not known from `at` on, until its next
    /// [change](Self::change): the file says so, or is damaged there. It is in order as a change is.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn lose(&mut self, track: TrackNum, signal: u32, at: Tick, cause: GapCause) -> Result<()> {
        let went = self.put(track, (signal, at), |bank| bank.lose(signal, at, cause));
        self.went(track, at, went).await
    }

    /// Says that every change of the bank `track` before `until` is written, and that its signals hold up to there.
    ///
    /// What is not said to be complete waits in the module, as another signal may still change before it: 64 MiB of it end the
    /// work. So a bank advances with the time of the file, as often as the author likes. An earlier tick than before says nothing.
    ///
    /// After the last change it says how long the recording is.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn advance(&mut self, track: TrackNum, until: Tick) -> Result<()> {
        let is_due = match self.tracks.get_mut(&track) {
            Some(None) => false,
            Some(Some(Out::Bank(bank))) => bank.advance(until),
            Some(Some(Out::Numbers(_))) | None => return self.went(track, until, Went::NoBank).await,
        };
        if is_due { self.flush(track, Bank::take).await } else { Ok(()) }
    }

    /// Lets `put` write something of a signal into the bank `track`.
    fn put(&mut self, track: TrackNum, (signal, at): (u32, Tick), put: impl FnOnce(&mut BankOut) -> Put) -> Went {
        let bank = match self.tracks.get_mut(&track) {
            Some(None) => return Went::Well,
            Some(Some(Out::Bank(bank))) => bank,
            Some(Some(Out::Numbers(_))) | None => return Went::NoBank,
        };
        let before = bank.size();
        if let Err(error) = bank.put(signal, at, put) {
            return Went::Wrong(error);
        }
        self.waiting = self.waiting.saturating_sub(before).saturating_add(bank.size());
        if self.waiting > WAITING_MAX { Went::Full } else { Went::Well }
    }

    async fn went(&mut self, track: TrackNum, at: Tick, went: Went) -> Result<()> {
        match went {
            Went::Well => Ok(()),
            Went::Full => self.make_room().await,
            // the kit knows why not
            Went::NoBank => self.desk.ask(Question::Write(track, Written::Mark(at))).await,
            Went::Wrong(error) => self.desk.ask(Question::Wrong(error)).await,
        }
    }

    /// Writes what `take` gives of the bank `track`. Nothing for a track that is none.
    async fn flush(&mut self, track: TrackNum, take: fn(&mut Bank) -> Option<Written>) -> Result<()> {
        let Some(Some(Out::Bank(bank))) = self.tracks.get_mut(&track) else {
            return Ok(());
        };
        let before = bank.size();
        let taken = take(bank);
        self.waiting = self.waiting.saturating_sub(before).saturating_add(bank.size());
        match taken {
            Some(taken) => self.desk.ask(Question::Write(track, taken)).await,
            None => Ok(()),
        }
    }

    /// Writes what `take` gives of every bank.
    async fn flush_all(&mut self, take: fn(&mut Bank) -> Option<Written>) -> Result<()> {
        let banks = self.tracks.iter().filter(|(_, out)| matches!(out, Some(Out::Bank(_)))).map(|(track, _)| *track);
        for track in banks.collect::<Vec<_>>() {
            self.flush(track, take).await?;
        }
        Ok(())
    }

    /// Writes what is complete of every bank, as too much waits. Ends the work where that does not help.
    async fn make_room(&mut self) -> Result<()> {
        self.flush_all(Bank::take).await?;
        if self.waiting <= LEFT_MAX {
            return Ok(());
        }
        let most = WAITING_MAX >> 20;
        let why = format!("over {most} MiB of changes wait for `Recording::advance`, which says up to where they are complete");
        self.desk.ask(Question::Wrong(faulty(&why))).await
    }

    async fn write(&mut self, track: TrackNum, what: Written) -> Result<()> {
        if self.lanes(track).is_none() {
            return Ok(());
        }
        self.desk.ask(Question::Write(track, what)).await
    }

    /// Ends each track and the recording, and waits until the app has taken all of it. A work that forgets it fails.
    ///
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn finish(mut self) -> Result<()> {
        self.flush_all(Bank::take_all).await?;
        self.desk.ask(Question::Finish).await
    }
}

/// The definition of the item type `T`, for the bundles of a recording. A track of it names it by `T::ty().reference()`.
pub fn definition<T: Item>() -> BundleOwned {
    let ty = T::ty();
    BundleOwned { hash: ty.hash.to_vec(), bytes: ty.bundle.to_vec() }
}

/// About the bytes that `items` take.
fn size(items: &EventItems) -> usize {
    items.payload.len().saturating_add(items.len().saturating_mul(size_of::<(Tick, Tick, u32, u32)>()))
}
