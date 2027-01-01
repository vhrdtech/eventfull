//! Items of several tracks in order of time.

mod clocks;
mod moment;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{ClockNum, DescribeOwned, ItemNum, Ratio64, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::batch::{EventBatch, News, SampleBatch};
use crate::levels::LevelsParts;
use crate::read::{NEWS_MAX, ReadItems};
use clocks::Clocks;
use moment::Moment;

/// Reads the items of the tracks of `R` in order of time, by the marks of the tracks.
///
/// - An item is given once no other track can bring an earlier one: each has an item, a mark or an end at or after it. Of
///   items at equal times the one of the track with the lower number comes first. Times of several clocks are compared
///   exactly, not in whole ticks.
/// - What is said of a track (gaps, marks, late counts, its end) keeps its place among the items of the track.
///   Definitions come at once.
/// - Tracks on clocks with a map between them, over other clocks too, are ordered together. Tracks on clocks without one
///   have no common order and do not wait for each other.
/// - It reads no more while it holds more than a limit. It then gives the oldest item it has and counts it as out of
///   order, so a track that says nothing never stops the others for ever. A single batch may take it past the limit.
/// - A caller with a clock sets the time before each poll ([set_now](Self::set_now)). It then knows since when items wait
///   for a track that says nothing ([waits_since](Self::waits_since)), and may take them
///   ([give_waited](Self::give_waited)).
/// - A feed goes on over a new link through [reader_mut](Self::reader_mut): what is held stays.
#[derive(Debug)]
pub struct ByTime<R> {
    reader: R,
    held_max: Bytes<u64>,
    /// The bytes of all that waits in the tracks
    held: u64,
    out_of_order: u64,
    clocks: Clocks,
    tracks: BTreeMap<TrackNum, Track>,
    /// For each group of clocks, by time: the first item of each track that has one, else the earliest its next may be
    order: BTreeMap<ClockNum, BTreeSet<(Moment, TrackNum)>>,
    /// To give before all else
    out: VecDeque<News>,
    finished: bool,
    /// The time as the caller said it last
    now: Duration,
    /// The last poll ended for others to get their turn, so the reader may have more at once
    has_more: bool,
    /// For each group of clocks the latest item given: its time there, its clock and its tick
    newest: BTreeMap<ClockNum, (Moment, ClockNum, i64)>,
    late: u64,
}

#[derive(Debug)]
struct Track {
    definition: TrackDefOwned,
    /// The first is items: what stands before any is given at once
    waiting: VecDeque<Waiting>,
    /// The next item to read starts here or later, in ticks of the track; None while nothing says so
    from: Option<i64>,
    /// The bytes of what waits
    held: u64,
    ended: bool,
    /// When it said something last, its definition too
    said: Duration,
    /// Its entry in the order
    place: Option<(ClockNum, Moment)>,
}

#[derive(Debug)]
struct Waiting {
    news: News,
    /// When it came
    since: Duration,
    /// Its items, those given among them. 0 for what is said of the track, and for a batch that contradicts itself: that
    /// cannot be taken apart, so it passes as it came, for the writer to refuse
    count: usize,
    /// How many of its items were given
    given: usize,
    /// The bytes of their payloads
    given_payload: usize,
    /// Of a bank: what is left of it, and the ticks where it can be taken apart. Its "items" are the parts between those
    levels: Option<(LevelsParts, Vec<i64>)>,
}

impl<R> ByTime<R> {
    /// Orders what `reader` gives, holding at most `held_max` of it.
    pub fn new(reader: R, held_max: Bytes<u64>) -> Self {
        Self {
            reader,
            held_max,
            held: 0,
            out_of_order: 0,
            clocks: Clocks::default(),
            tracks: BTreeMap::new(),
            order: BTreeMap::new(),
            out: VecDeque::new(),
            finished: false,
            now: Duration::ZERO,
            has_more: false,
            newest: BTreeMap::new(),
            late: 0,
        }
    }

    /// The reader, to go on over another link.
    pub fn reader_mut(&mut self) -> &mut R {
        self.finished = false;
        &mut self.reader
    }

    /// The most it holds.
    pub fn held_max(&self) -> Bytes<u64> {
        self.held_max
    }

    /// How many items it gave before it knew that none earlier comes.
    pub fn out_of_order(&self) -> u64 {
        self.out_of_order
    }

    /// How many items came too late: a later one, on clocks that can be compared with theirs, was given before them. None
    /// of them is in [out_of_order](Self::out_of_order).
    pub fn late(&self) -> u64 {
        self.late
    }

    /// Says what time it is, for what is read from now on: the time since any fixed moment, which never goes back.
    pub fn set_now(&mut self, now: Duration) {
        self.now = self.now.max(now);
    }

    /// Since when the items that waited longest are held back by nothing but silence: since they came, or since a track
    /// that may still bring earlier ones said something last, whichever was later. Asked after a poll that was pending.
    ///
    /// None where no item waits, and while the reader may have more to give at once.
    pub fn waits_since(&self) -> Option<Duration> {
        if self.has_more {
            return None;
        }
        self.order.values().filter_map(|order| self.silent_since(order)).min()
    }

    /// Gives next the items that [waits_since](Self::waits_since) is about, and counts them as out of order. False when it
    /// holds none.
    pub fn give_waited(&mut self) -> bool {
        let waits = self.order.iter().filter_map(|(group, order)| Some((self.silent_since(order)?, *group)));
        let Some((_, group)) = waits.min() else { return false };
        self.give_next(|by| by.oldest_of(group))
    }

    /// Whether items wait for a track that may still bring an earlier one.
    pub fn is_waiting(&self) -> bool {
        self.tracks.values().any(|t| !t.waiting.is_empty())
    }

    /// Gives the oldest items it holds next, whatever may still come before them, and counts them as out of order: for a
    /// track that has said nothing for too long. False when it holds none.
    pub fn give_oldest(&mut self) -> bool {
        self.give_next(Self::oldest)
    }

    /// Puts what `give` gives behind what goes out already. False when it gives nothing.
    fn give_next(&mut self, give: impl FnOnce(&mut Self) -> Option<News>) -> bool {
        // what is said of the track after those items goes out after them
        let mut out = std::mem::take(&mut self.out);
        let given = give(self);
        let gave = given.is_some();
        out.extend(given);
        out.append(&mut self.out);
        self.out = out;
        gave
    }

    /// Since when the first items of `order` wait for tracks that say nothing. None where it holds no items.
    fn silent_since(&self, order: &BTreeSet<(Moment, TrackNum)>) -> Option<Duration> {
        let mut said = Duration::ZERO;
        for t in order.iter().filter_map(|(_, number)| self.tracks.get(number)) {
            if let Some(first) = t.waiting.front() {
                return Some(first.since.max(said));
            }
            // it may bring an item before those of the tracks after it
            said = said.max(t.said);
        }
        None
    }

    /// Takes what the reader gave.
    fn take(&mut self, news: News) {
        if let News::Restart(track) = news {
            self.restart(track);
            return;
        }
        if let News::Define(definition) = &news {
            match definition.as_ref() {
                DescribeOwned::Track(def) => self.define(def),
                DescribeOwned::Map(map) if self.clocks.define(map) => self.place_all(),
                _ => {}
            }
            self.out.push_back(news);
            return;
        }
        let now = self.now;
        let Some((number, t)) = news.track().and_then(|n| self.tracks.get_mut(&n).map(|t| (n, t))) else {
            // of a track that no definition named: there is no time to order it by
            self.out.push_back(news);
            return;
        };
        let next = match &news {
            News::Events(batch) => batch.items.starts.last().copied(),
            News::Samples(batch) => last_tick(batch, t.period()).map(|tick| {
                // with a period below one tick the next sample may share this one
                let apart = t.period().map(Ratio64::parts).is_some_and(|(ticks, samples)| ticks >= samples);
                tick.saturating_add(i64::from(apart))
            }),
            News::Levels(batch) => Some(batch.to.0),
            News::Mark(mark) => Some(mark.until.0),
            News::End(_) if t.ended => return, // said again after a resume
            News::End(_) => {
                t.ended = true;
                None
            }
            News::Gap(_) | News::Late(_) | News::Define(_) | News::Restart(_) => None,
        };
        t.from = t.from.max(next);
        t.said = now;
        let waiting = Waiting::new(news, t.period(), now);
        t.held = t.held.saturating_add(waiting.size());
        self.held = self.held.saturating_add(waiting.size());
        t.waiting.push_back(waiting);
        self.settle(number);
    }

    /// Forgets a track whose run is over: what is held of it goes first. Without a track no clock is known either.
    fn restart(&mut self, number: TrackNum) {
        self.give_all(number);
        if let Some(t) = self.tracks.get_mut(&number) {
            t.ended = true;
            // out of the order
            self.place(number);
            self.tracks.remove(&number);
        }
        if self.tracks.is_empty() {
            self.clocks = Clocks::default();
            self.newest.clear();
        }
        self.out.push_back(News::Restart(number));
    }

    /// Takes the definition of a track, known or new. A track defined otherwise than before is another one: what is held
    /// of the old one goes first.
    fn define(&mut self, definition: &TrackDefOwned) {
        let number = definition.number;
        if self.tracks.get(&number).is_some_and(|t| t.definition == *definition) {
            return;
        }
        self.give_all(number);
        let track = Track {
            definition: definition.clone(),
            waiting: VecDeque::new(),
            from: None,
            held: 0,
            ended: false,
            said: self.now,
            place: self.tracks.get(&number).and_then(|t| t.place),
        };
        self.tracks.insert(number, track);
        self.place(number);
    }

    /// Gives all that is held of `track`, whatever may still come before it.
    fn give_all(&mut self, number: TrackNum) {
        while self.tracks.get(&number).is_some_and(|t| !t.waiting.is_empty()) {
            let given = self.give_early(number, None);
            self.out_of_order = self.out_of_order.saturating_add(given.as_ref().map_or(0, News::items_len));
            self.out.extend(given);
            self.settle(number);
        }
    }

    /// Gives what `track` says before its first item, and finds its place in the order.
    fn settle(&mut self, number: TrackNum) {
        let Some(t) = self.tracks.get_mut(&number) else { return };
        while let Some(said) = t.waiting.pop_front_if(|w| w.count == 0) {
            t.held = t.held.saturating_sub(said.size());
            self.held = self.held.saturating_sub(said.size());
            self.out.push_back(said.news);
        }
        self.place(number);
    }

    /// Finds every place anew: the maps between the clocks changed, or no track brings more.
    fn place_all(&mut self) {
        for (_, clock, tick) in std::mem::take(&mut self.newest).into_values() {
            self.note_given(clock, tick);
        }
        let tracks: Vec<TrackNum> = self.tracks.keys().copied().collect();
        for track in tracks {
            self.place(track);
        }
    }

    /// Puts `track` where it stands in the order now; nowhere once it brings no more items.
    fn place(&mut self, number: TrackNum) {
        let Some(t) = self.tracks.get_mut(&number) else { return };
        if let Some((group, at)) = t.place.take()
            && let Some(order) = self.order.get_mut(&group)
        {
            order.remove(&(at, number));
            if order.is_empty() {
                self.order.remove(&group);
            }
        }
        let tick = match t.waiting.front() {
            Some(first) => first.tick(first.given, t.period()).or(Some(i64::MAX)),
            None if t.ended => return,
            None => t.from,
        };
        let clock = t.definition.clock;
        let (group, at) = match tick {
            Some(tick) => self.clocks.place(clock, tick),
            None => (self.clocks.place(clock, 0).0, Moment::at(i64::MIN)),
        };
        t.place = Some((group, at));
        self.order.entry(group).or_default().insert((at, number));
    }

    /// The next items that no other track can bring an earlier one to.
    fn in_order(&mut self) -> Option<News> {
        let (number, before) = self.order.values().find_map(|order| {
            let mut places = order.iter();
            let (_, first) = places.next()?;
            let waits = self.tracks.get(first).is_some_and(|t| !t.waiting.is_empty());
            waits.then(|| (*first, places.next().copied()))
        })?;
        let news = self.give(number, before);
        self.settle(number);
        news
    }

    /// Notes that an item at `tick` of `clock` was given.
    fn note_given(&mut self, clock: ClockNum, tick: i64) {
        let (group, at) = self.clocks.place(clock, tick);
        if self.newest.get(&group).is_none_or(|(newest, ..)| *newest < at) {
            self.newest.insert(group, (at, clock, tick));
        }
    }

    /// The oldest items held, of the clocks that hold the most, whatever may still come before them.
    fn oldest(&mut self) -> Option<News> {
        let held = |order: &BTreeSet<(Moment, TrackNum)>| -> u64 {
            order.iter().filter_map(|(_, n)| self.tracks.get(n)).map(|t| t.held).fold(0, u64::saturating_add)
        };
        let group = *self.order.iter().max_by_key(|(_, order)| held(order))?.0;
        self.oldest_of(group)
    }

    /// The oldest items held of the clocks of `group`, whatever may still come before them.
    fn oldest_of(&mut self, group: ClockNum) -> Option<News> {
        let has_items = |(_, n): &&(Moment, TrackNum)| self.tracks.get(n).is_some_and(|t| !t.waiting.is_empty());
        let mut places = self.order.get(&group)?.iter().filter(has_items);
        let (_, number) = *places.next()?;
        let before = places.next().copied();
        let news = self.give_early(number, before);
        self.settle(number);
        let news = news?;
        self.out_of_order = self.out_of_order.saturating_add(news.items_len());
        Some(news)
    }

    /// [Self::give] of items that count as out of order: those of them that are late too count once.
    fn give_early(&mut self, number: TrackNum, before: Option<(Moment, TrackNum)>) -> Option<News> {
        let late = self.late;
        let news = self.give(number, before);
        self.late = late;
        news
    }

    /// The first items of `track`: those of its first batch that come before the place `before`. [Self::settle] follows.
    fn give(&mut self, number: TrackNum, before: Option<(Moment, TrackNum)>) -> Option<News> {
        let t = self.tracks.get_mut(&number)?;
        let (period, clock) = (t.period(), t.definition.clock);
        let first = t.waiting.front_mut()?;
        let count = first.count;
        let until = before.map_or(count, |before| {
            let clocks = &self.clocks;
            let place = |tick: Option<i64>| (clocks.place(clock, tick.unwrap_or(i64::MAX)).1, number);
            // the first is before it: its track is the first in the order
            partition_point(first.given.saturating_add(1)..count, |i| place(first.tick(i, period)) < before)
        });
        let newest = self.newest.get(&self.clocks.place(clock, 0).0).map(|(at, ..)| *at);
        let late = newest.map_or(0, |newest| {
            let is_late = |i: usize| first.tick(i, period).is_some_and(|tick| self.clocks.place(clock, tick).1 < newest);
            // most often the first is not late, and then none is
            if is_late(first.given) {
                partition_point(first.given..until, is_late).saturating_sub(first.given)
            } else {
                0
            }
        });
        self.late = self.late.saturating_add(u64::try_from(late).unwrap_or(u64::MAX));
        let last_tick = until.checked_sub(1).and_then(|last| first.tick(last, period));
        let news = if until < count {
            first.part(until, period)
        } else {
            let last = t.waiting.pop_front()?;
            t.held = t.held.saturating_sub(last.size());
            self.held = self.held.saturating_sub(last.size());
            last.rest(period)
        };
        if let Some(tick) = last_tick {
            self.note_given(clock, tick);
        }
        news
    }
}

impl<R: ReadItems> ReadItems for ByTime<R> {
    type Error = R::Error;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, R::Error>> {
        self.has_more = false;
        for _ in 0..NEWS_MAX {
            if let Some(news) = self.out.pop_front().or_else(|| self.in_order()) {
                return Poll::Ready(Ok(Some(news)));
            }
            if self.held > self.held_max.get()
                && let Some(news) = self.oldest()
            {
                return Poll::Ready(Ok(Some(news)));
            }
            if self.finished {
                return Poll::Ready(Ok(None));
            }
            if let Some(news) = ready!(self.reader.poll_next(cx))? {
                self.take(news);
                continue;
            }
            // no track brings more, whether it said its end or not
            self.finished = true;
            self.tracks.values_mut().for_each(|t| t.ended = true);
            self.place_all();
        }
        self.has_more = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

impl Track {
    /// Ticks between two samples; None for events.
    fn period(&self) -> Option<Ratio64> {
        match &self.definition.kind {
            TrackKindOwned::Series(grid) => Some(grid.period),
            _ => None,
        }
    }
}

impl Waiting {
    fn new(news: News, period: Option<Ratio64>, since: Duration) -> Self {
        let last = |first: ItemNum, count: usize| number(first, count.checked_sub(1)?);
        let count = match &news {
            News::Events(b) if b.items.is_even() && last(b.first_item, b.items.len()).is_some() => b.items.len(),
            News::Samples(b) if b.is_even() && last_tick(b, period).is_some() => b.len(),
            News::Levels(b) => {
                let cuts = std::iter::once(b.from.0);
                let parts = LevelsParts::new(b.clone());
                let cuts: Vec<i64> = cuts.chain(parts.cuts().into_iter().filter(|t| *t < b.to.0)).collect();
                let count = cuts.len();
                return Self {
                    news,
                    since,
                    count,
                    given: 0,
                    given_payload: 0,
                    levels: Some((parts, cuts)),
                };
            }
            _ => 0,
        };
        Self { news, since, count, given: 0, given_payload: 0, levels: None }
    }

    /// The bytes it takes, until its last item is given.
    fn size(&self) -> u64 {
        let content = match &self.news {
            News::Events(batch) => batch.items.size(),
            News::Samples(batch) => batch.values.size().saturating_add(batch.flags.size()),
            // once to give it whole, once in the order of time
            News::Levels(batch) => batch.size().saturating_mul(2),
            _ => 0,
        };
        u64::try_from(content.saturating_add(size_of::<Self>())).unwrap_or(u64::MAX)
    }

    /// The start of item `i` of it, in ticks of its track.
    fn tick(&self, i: usize, period: Option<Ratio64>) -> Option<i64> {
        match &self.news {
            News::Events(batch) => batch.items.starts.get(i).copied(),
            News::Samples(batch) if i == 0 => Some(batch.first_tick),
            News::Samples(batch) => batch.grid.tick(period?, number(batch.first_item, i)?),
            News::Levels(_) => self.levels.as_ref()?.1.get(i).copied(),
            _ => None,
        }
    }

    /// Its items not given yet, before item `until`.
    fn part(&mut self, until: usize, period: Option<Ratio64>) -> Option<News> {
        let range = self.given..until;
        let news = match &self.news {
            News::Events(batch) => {
                let items = batch.items.part_from(range, self.given_payload)?;
                self.given_payload = self.given_payload.saturating_add(items.payload.len());
                News::Events(EventBatch {
                    track: batch.track,
                    first_item: number(batch.first_item, self.given)?,
                    items,
                })
            }
            News::Samples(batch) => News::Samples(batch.part(range, self.tick(self.given, period)?)?),
            News::Levels(batch) => {
                let (parts, cuts) = self.levels.as_mut()?;
                let to = cuts.get(until).map_or(batch.to, |t| Tick(*t));
                News::Levels(parts.part(Tick(*cuts.get(self.given)?), to))
            }
            _ => return None,
        };
        self.given = until;
        Some(news)
    }

    /// All its items not given yet.
    fn rest(mut self, period: Option<Ratio64>) -> Option<News> {
        if self.given == 0 {
            Some(self.news)
        } else {
            self.part(self.count, period)
        }
    }
}

/// The tick of the last sample of `batch`.
fn last_tick(batch: &SampleBatch, period: Option<Ratio64>) -> Option<i64> {
    batch.grid.tick(period?, number(batch.first_item, batch.len().checked_sub(1)?)?)
}

/// The number of the item `i` after `first`.
fn number(first: ItemNum, i: usize) -> Option<ItemNum> {
    first.checked_add(u64::try_from(i).ok()?)
}

/// The first of `range` that `before` does not hold for, where it holds up to some place and not after it.
fn partition_point(range: Range<usize>, before: impl Fn(usize) -> bool) -> usize {
    let Range { mut start, mut end } = range;
    while start < end {
        let mid = start.midpoint(end);
        if before(mid) {
            start = mid.saturating_add(1);
        } else {
            end = mid;
        }
    }
    start
}
