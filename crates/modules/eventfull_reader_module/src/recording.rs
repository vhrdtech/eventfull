//! The author's end of a recording that is being written.

use std::collections::BTreeMap;

use eventfull_feed::{EventItems, FeedSample};
use eventfull_feed_api::BundleOwned;
use eventfull_module_kit::{Item, Result, When, failed};
use eventfull_time::Tick;
use exact_units::Ppm;
use ww_tape::TrackNum;

use crate::Desk;
use crate::desk::Question;
use crate::feed::Written;

/// The most bytes that go to the kit at once. A sample or an item that is larger goes alone.
const PIECE_MAX: usize = 256 << 10;

/// A recording that is being written, from [Desk::open] to [finish](Self::finish).
///
/// - The items and samples of a track follow each other from number 0 on. The kit counts them.
/// - They are written in pieces of any size: the size changes nothing in what the app gets.
/// - Tracks may be written in turns, as they lie in the file.
/// - What is written for a track that nobody wants is dropped. [wants](Self::wants) saves the work for it.
/// - It rests by itself while the app has no room. Work that computes for long and writes little [rests](Self::rest).
///
/// A write that is wrong ends the work, with a sentence for the person: the methods give no error to look at for it.
#[derive(Debug)]
pub struct Recording<'a> {
    desk: &'a mut Desk,
    /// Of each track that is wanted, how many numbers a sample has.
    tracks: BTreeMap<TrackNum, Option<usize>>,
}

impl<'a> Recording<'a> {
    pub(crate) const fn new(desk: &'a mut Desk, tracks: BTreeMap<TrackNum, Option<usize>>) -> Self {
        Self { desk, tracks }
    }

    /// Whether the app wants `track`.
    pub fn wants(&self, track: TrackNum) -> bool {
        self.tracks.get(&track).is_some_and(Option::is_some)
    }

    /// The numbers of a sample of `track`, for one to be written. None where it is dropped. A track the recording does not
    /// have gets an answer too: the kit says that it is not there.
    fn lanes(&self, track: TrackNum) -> Option<usize> {
        self.tracks.get(&track).copied().unwrap_or(Some(1))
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
    /// # Errors
    ///
    /// None that the author can mend.
    pub async fn gap(&mut self, track: TrackNum, items: u64) -> Result<()> {
        self.write(track, Written::Gap(items)).await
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
    pub async fn finish(self) -> Result<()> {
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
