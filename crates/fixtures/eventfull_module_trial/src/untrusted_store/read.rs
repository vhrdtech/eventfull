//! What a feed said, piece by piece, and those who read a store.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{Begin, News, ReadItems as _, Receiver, Sender, go_on};
use eventfull_feed_api::{AttachedOwned, GapCause, Input, Limits};
use eventfull_feed_store::{StoreReader, StoreSource, StoreTrack};
use eventfull_signal::Levels;
use eventfull_store::{Pressure, Store};
use ww_tape::levels::LevelBuf;
use ww_tape::{ItemNum, Ratio64};

/// How long a live item may wait for others.
const DELAY_MAX: Duration = Duration::from_millis(20);

/// The time from one read to the next: no item waits that long.
const BETWEEN_READS: Duration = Duration::from_secs(1);

/// One thing that came of a track, by the numbers of the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Piece {
    Event {
        item: u64,
        start: i64,
        end: i64,
        flags: u32,
        /// How long the payload is, and the byte that all of it is
        payload: (usize, u8),
    },
    Sample {
        item: u64,
        /// None past the last tick
        tick: Option<i64>,
        value: i16,
    },
    /// What the signal of a bank is from a tick on; None where it is not known
    Level { tick: i64, level: Option<u64> },
    /// Items that did not come. Two that follow each other for one reason are one
    Gap { first_item: u64, items: u64, cause: GapCause },
}

/// What came of each track.
#[derive(Debug, Clone, Default)]
pub(super) struct Took {
    pub tracks: BTreeMap<u32, Vec<Piece>>,
    /// Up to where each track was said to be complete
    marks: BTreeMap<u32, i64>,
}

impl Took {
    /// Takes `news` in.
    ///
    /// Panics where an item is earlier than a mark of its track.
    pub fn take(&mut self, news: &News) {
        if let News::Mark(mark) = news {
            let until = self.marks.entry(mark.track.get()).or_insert(i64::MIN);
            *until = mark.until.0.max(*until);
        }
        let Some(track) = news.track().map(|t| t.get()) else {
            return;
        };
        let mut pieces = pieces(news);
        match news {
            // a gap of a bank is one of time: nothing is known from where it came
            News::Gap(gap) if gap.items == 0 => {
                let tick = self.marks.get(&track).copied().unwrap_or(i64::MIN);
                pieces = vec![Piece::Level { tick, level: None }];
            }
            _ => {}
        }
        if let Some(until) = self.marks.get(&track) {
            for piece in &pieces {
                let at = match piece {
                    Piece::Event { start, .. } => Some(*start),
                    Piece::Sample { tick, .. } => *tick,
                    Piece::Level { tick, .. } => Some(*tick),
                    Piece::Gap { .. } => None,
                };
                assert!(at.is_none_or(|at| at >= *until), "track {track} was complete up to {until}, then came {piece:?}");
            }
        }
        // before its first levels a bank is not known, also where a mark came first
        if matches!(news, News::Levels(_)) && !self.tracks.contains_key(&track) {
            pieces.insert(0, Piece::Level { tick: i64::MIN, level: None });
        }
        if pieces.is_empty() {
            return;
        }
        let held = self.tracks.entry(track).or_default();
        for piece in pieces {
            add(held, piece);
        }
        if let News::Levels(batch) = news {
            self.marks.insert(track, batch.to.0);
        }
    }

    /// How many items of `track` did not come.
    pub fn left_out(&self, track: u32) -> u64 {
        let pieces = self.tracks.get(&track).into_iter().flatten();
        pieces.map(|p| if let Piece::Gap { items, .. } = p { *items } else { 0 }).sum()
    }
}

/// What `news` brings of its track.
pub(super) fn pieces(news: &News) -> Vec<Piece> {
    match news {
        News::Events(batch) => {
            let times = batch.items.starts.iter().zip(&batch.items.ends).zip(&batch.items.flags);
            let items = (batch.first_item.get()..).zip(times).zip(batch.items.payloads());
            let events = items.map(|((item, ((start, end), flags)), payload)| {
                let fill = payload.first().copied().unwrap_or_default();
                assert!(payload.iter().all(|b| *b == fill), "the payload of item {item} is not the one that was given");
                Piece::Event {
                    item,
                    start: *start,
                    end: *end,
                    flags: *flags,
                    payload: (payload.len(), fill),
                }
            });
            events.collect()
        }
        News::Samples(batch) => {
            let eventfull_feed::SampleValues::I16(values) = &batch.values else {
                panic!("the samples have another type than their track: {:?}", batch.shape);
            };
            let samples = (batch.first_item.get()..).zip(values).map(|(item, value)| Piece::Sample {
                item,
                tick: batch.grid.tick(Ratio64::ONE, ItemNum::new(item)),
                value: *value,
            });
            samples.collect()
        }
        News::Levels(batch) => {
            let word = |level: Levels<'_>| level.value.first().copied();
            let mut room = LevelBuf::default();
            let start = batch.start.level(0, &mut room).and_then(word);
            let mut all = vec![Piece::Level { tick: batch.from.0, level: start }];
            for run in &batch.runs {
                assert_eq!(run.signal, 0, "a signal that no step says anything of");
                let changes = run.changes.changes();
                all.extend(changes.iter().map(|(tick, level)| Piece::Level { tick, level: word(level) }));
                all.extend(run.gap.map(|(at, _)| Piece::Level { tick: at.0, level: None }));
            }
            all
        }
        News::Gap(gap) => vec![Piece::Gap {
            first_item: gap.first_item.get(),
            items: gap.items,
            cause: gap.cause,
        }],
        _ => vec![],
    }
}

fn add(held: &mut Vec<Piece>, piece: Piece) {
    if let Piece::Level { level, .. } = &piece
        && let Some(Piece::Level { level: before, .. }) = held.last()
        && level == before
    {
        return;
    }
    if let Piece::Gap { first_item, items, cause } = &piece
        && let Some(Piece::Gap { first_item: first, items: before, cause: same }) = held.last_mut()
        && same == cause
        && first.checked_add(*before) == Some(*first_item)
    {
        *before += items;
        return;
    }
    held.push(piece);
}

/// What a sink that refused some news may have taken of it: the first pieces of it.
#[derive(Debug, Clone, Default)]
pub(super) struct Maybe {
    pub track: u32,
    pub pieces: Vec<Piece>,
}

/// Whether what a run says is final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Written {
    /// Items left out are written with the item after them, so the last ones, of any causes, can still be missing
    Open,
    Closed,
}

/// Panics unless `got` is what the sink `took`, with a part of what it may have taken.
pub(super) fn check(who: &str, got: &Took, took: &Took, maybe: &Maybe, written: Written) {
    let empty = Vec::new();
    for (track, want) in &took.tracks {
        let got = got.tracks.get(track).unwrap_or(&empty);
        let refused: &[Piece] = if maybe.track == *track { &maybe.pieces } else { &[] };
        let mut full = want.clone();
        let mut same = is(got, &full, written);
        for piece in refused {
            if same {
                break;
            }
            add(&mut full, piece.clone());
            same = is(got, &full, written);
        }
        let at = got.iter().zip(&full).position(|(g, w)| g != w).unwrap_or(got.len().min(full.len()));
        assert!(
            same,
            "{who}: track {track} differs from what the sink took, first at {at} of {} and {}: {:?} and not {:?}",
            got.len(),
            full.len(),
            got.get(at),
            full.get(at)
        );
    }
    for (track, got) in &got.tracks {
        let known = took.tracks.contains_key(track) || maybe.track == *track;
        assert!(known, "{who}: nothing was taken of track {track}, and {} pieces came", got.len());
    }
}

fn is(got: &[Piece], full: &[Piece], written: Written) -> bool {
    match full.strip_prefix(got) {
        // a bank that ends says nothing of the time after its last levels: that they are not known there need not be told
        Some([] | [Piece::Level { level: None, .. }]) => true,
        Some(missing) => {
            let waits = |p: &Piece| matches!(p, Piece::Gap { .. } | Piece::Level { level: None, .. });
            written == Written::Open && missing.iter().all(waits)
        }
        None => false,
    }
}

/// Reads all that `tracks` hold now, in the same program.
pub(super) fn read_now(store: &Arc<Store>, tracks: &[StoreTrack]) -> Took {
    let mut reader = StoreReader::new(store, tracks, Pressure::Everything).expect("the store reads its own tracks");
    let mut took = Took::default();
    let mut cx = Context::from_waker(Waker::noop());
    while let Poll::Ready(news) = reader.poll_next(&mut cx) {
        match news.expect("the store reads its own tracks") {
            Some(news) => took.take(&news),
            None => break,
        }
    }
    took
}

/// A reader on the other side of a feed: a source of the store, a sender, and a receiver that checks everything.
pub(super) struct Reader {
    sender: Sender<StoreSource>,
    receiver: Receiver,
    pub inputs: Vec<Input>,
    pub took: Took,
    /// Whether every track ended
    pub finished: bool,
    now: Duration,
}

impl Reader {
    pub fn attach(store: &Arc<Store>, tracks: Vec<StoreTrack>) -> Self {
        Self::go_on(store, tracks, Receiver::new(Limits::DEFAULT), (Took::default(), Duration::ZERO))
    }

    /// Goes on where it is with a new source of `tracks`: those it read, and new ones.
    pub fn attach_again(self, store: &Arc<Store>, tracks: Vec<StoreTrack>) -> Self {
        Self::go_on(store, tracks, self.receiver, (self.took, self.now))
    }

    fn go_on(store: &Arc<Store>, tracks: Vec<StoreTrack>, mut receiver: Receiver, (took, now): (Took, Duration)) -> Self {
        let mut source = StoreSource::new(Arc::clone(store), tracks, Pressure::Everything);
        let inputs = source.inputs().expect("the store has the tracks");
        let positions = receiver.begin_inputs(&inputs);
        let answer = AttachedOwned { go_on: positions, limits: Limits::DEFAULT, wanted: vec![] };
        let begin = Begin {
            go_on: go_on(&inputs, &answer).expect("the receiver answers its attach"),
            limits: Limits::DEFAULT,
            delay_max: DELAY_MAX,
            wanted: vec![],
        };
        let restarted = receiver.restarted();
        assert!(restarted.is_none(), "the tracks are of the run they were of: {restarted:?}");
        let mut sender = Sender::new(source);
        sender.begin(&begin).expect("the source goes on where the reader is");
        Self { sender, receiver, inputs, took, finished: false, now }
    }

    /// Reads what there is, the items that are still open included.
    pub fn read(&mut self) -> Vec<News> {
        self.now += BETWEEN_READS;
        let mut cx = Context::from_waker(Waker::noop());
        let mut all = Vec::new();
        while let Poll::Ready(frame) = self.sender.poll_frame(&mut cx, self.now) {
            let Some(frame) = frame.expect("the store sends its own tracks") else {
                self.finished = true;
                break;
            };
            for news in self.receiver.take(frame).expect("the store breaks no rule of the feed") {
                self.took.take(&news);
                all.push(news);
            }
        }
        all
    }
}
