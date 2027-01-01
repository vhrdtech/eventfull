//! What a run holds.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eventfull_core::RunId;
use eventfull_feed::{LevelsBatch, News, ReadItems, SampleValues};
use eventfull_feed_api::GapCause;
use eventfull_feed_store::{StoreReader, StoreTrack};
use eventfull_pipeline::Item;
use eventfull_signal::{Levels, LevelsBuf};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Pressure, Store};
use ww_tape::levels::LevelBuf;
use ww_tape::{ItemNum, Ratio64, TrackDefOwned, TrackKindOwned, TrackNum};

/// Everything one track holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// Its definition, without the numbers and the owner that each run gives anew.
    pub def: TrackDefOwned,
    /// Its items.
    pub items: Vec<HeldItem>,
    /// Its samples.
    pub samples: Vec<HeldSample>,
    /// Of a bank: what each signal is, by its number.
    pub signals: BTreeMap<u32, Vec<HeldLevel>>,
    /// Of a bank: up to where it is known.
    pub known_to: Option<i64>,
    /// The items it says it lacks: the number of the first one, how many, and why.
    pub gaps: Vec<(ItemNum, u64, GapCause)>,
}

/// One item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldItem {
    /// Its start and its end, in ticks.
    pub span: (i64, i64),
    /// Its flags: those of an error and of a warning, by the look of its output.
    pub flags: u32,
    /// Its bytes.
    pub payload: Vec<u8>,
}

/// What a signal is from a tick on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLevel {
    /// The tick.
    pub tick: i64,
    /// Its levels; None where nobody knows them.
    pub level: Option<LevelsBuf>,
}

/// One number of a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldSample {
    /// The tick of its sample.
    pub tick: i64,
    /// Its bits, a signed number extended.
    pub bits: u64,
}

impl Held {
    /// The items as `T`, with their times.
    ///
    /// # Panics
    ///
    /// When one is no `T`.
    pub fn read<T: Item>(&self) -> Vec<((i64, i64), T)> {
        let item = |item: &HeldItem| (item.span, T::from_ww_bytes_owned(&item.payload).expect("an item of the type"));
        self.items.iter().map(item).collect()
    }

    /// Takes what a bank does next.
    fn follow(&mut self, batch: &LevelsBatch) {
        let mut room = LevelBuf::default();
        for signal in (0..).take(batch.start.shape().signals().len()) {
            self.level(signal, batch.from.0, batch.start.level(signal, &mut room));
        }
        for run in &batch.runs {
            run.changes.changes().iter().for_each(|(tick, level)| self.level(run.signal, tick, Some(level)));
            if let Some((at, _)) = run.gap {
                self.level(run.signal, at.0, None);
            }
        }
        self.known_to = Some(batch.to.0);
    }

    /// `signal` is `level` from `tick` on. What it was already is not said again.
    fn level(&mut self, signal: u32, tick: i64, level: Option<Levels<'_>>) {
        let held = self.signals.entry(signal).or_default();
        let level = level.map(|level| {
            let mut buf = LevelsBuf::default();
            buf.set(level);
            buf
        });
        if held.last().and_then(|last| last.level.as_ref()) != level.as_ref() {
            held.push(HeldLevel { tick, level });
        }
    }

    /// The samples as `f32`, with their ticks.
    ///
    /// # Panics
    ///
    /// When they are wider.
    pub fn floats(&self) -> Vec<(i64, f32)> {
        let float = |bits: u64| f32::from_bits(u32::try_from(bits).expect("32 bits"));
        self.samples.iter().map(|sample| (sample.tick, float(sample.bits))).collect()
    }
}

/// Every track of `run`, by the order of the definitions' labels.
///
/// # Panics
///
/// When the run does not read.
pub fn held(store: &Arc<Store>, run: RunId) -> Vec<Held> {
    let described = store.described(run).expect("the definitions of the run");
    // the store's own lists of a run are no output
    let own = store.own_tracks(run).expect("the store's own tracks");
    let given = described.tracks.values().filter(|def| !own.contains(&track_def_id(def)));
    let mut defs: Vec<TrackDefOwned> = given.cloned().collect();
    defs.sort_by(|a, b| (&a.label, a.key).cmp(&(&b.label, b.key)));
    let numbers = || (1..).map(TrackNum::new);
    let tracks: Vec<StoreTrack> = numbers()
        .zip(&defs)
        .map(|(number, def)| StoreTrack {
            number,
            run,
            id: track_def_id(def),
            first_item: ItemNum::ZERO,
            known_to: None,
        })
        .collect();
    let mut all: BTreeMap<TrackNum, Held> = numbers()
        .zip(defs)
        .map(|(number, def)| {
            let clock = ww_tape::ClockNum::new(1);
            let def = TrackDefOwned { number: TrackNum::new(1), clock, owner: [0; 32], ..def };
            (
                number,
                Held {
                    def,
                    items: vec![],
                    samples: vec![],
                    signals: BTreeMap::new(),
                    known_to: None,
                    gaps: vec![],
                },
            )
        })
        .collect();
    let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).expect("the run reads");
    let mut cx = Context::from_waker(Waker::noop());
    // a run that is still written ends where nothing more is ready
    while let Poll::Ready(Some(news)) = reader.poll_next(&mut cx).map(|news| news.expect("the run reads to its end")) {
        let Some(held) = news.track().and_then(|track| all.get_mut(&track)) else {
            continue;
        };
        match news {
            News::Events(batch) => {
                let times = batch.items.starts.iter().zip(&batch.items.ends).zip(&batch.items.flags);
                held.items
                    .extend(times.zip(batch.items.payloads()).map(|(((start, end), flags), payload)| HeldItem {
                        span: (*start, *end),
                        flags: *flags,
                        payload: payload.to_vec(),
                    }));
            }
            News::Samples(batch) => {
                let period = period(&held.def);
                let bits = bits(&batch.values);
                let lanes = bits.len() / batch.len();
                held.samples.extend(bits.into_iter().enumerate().map(|(n, bits)| {
                    let number = batch.first_item.get() + u64::try_from(n / lanes).expect("small");
                    let tick = batch.grid.tick(period, ItemNum::new(number)).expect("a tick");
                    HeldSample { tick, bits }
                }));
            }
            News::Levels(batch) => held.follow(&batch),
            News::Mark(mark) if matches!(held.def.kind, TrackKindOwned::Levels(_)) => held.known_to = Some(mark.until.0),
            News::Gap(gap) => {
                let signals: Vec<u32> = held.signals.keys().copied().collect();
                let at = held.known_to.unwrap_or(i64::MIN);
                for signal in signals {
                    held.level(signal, at, None);
                }
                // the number of a change is none of a bank's own
                let first_item = if gap.items == 0 { ItemNum::ZERO } else { gap.first_item };
                held.gaps.push((first_item, gap.items, gap.cause));
            }
            _ => {}
        }
    }
    all.into_values().collect()
}

fn period(def: &TrackDefOwned) -> Ratio64 {
    match &def.kind {
        TrackKindOwned::Series(grid) => grid.period,
        other => panic!("samples of a track that is {other:?}"),
    }
}

fn bits(values: &SampleValues) -> Vec<u64> {
    let signed = |value: i64| u64::from_le_bytes(value.to_le_bytes());
    match values {
        SampleValues::I8(v) => v.iter().map(|v| signed((*v).into())).collect(),
        SampleValues::I16(v) => v.iter().map(|v| signed((*v).into())).collect(),
        SampleValues::I32(v) => v.iter().map(|v| signed((*v).into())).collect(),
        SampleValues::I64(v) => v.iter().map(|v| signed(*v)).collect(),
        SampleValues::U8(v) => v.iter().map(|v| (*v).into()).collect(),
        SampleValues::U16(v) => v.iter().map(|v| (*v).into()).collect(),
        SampleValues::U32(v) => v.iter().map(|v| (*v).into()).collect(),
        SampleValues::U64(v) => v.clone(),
        SampleValues::F32(v) => v.iter().map(|v| v.to_bits().into()).collect(),
        SampleValues::F64(v) => v.iter().map(|v| v.to_bits()).collect(),
        SampleValues::Bool(v) => v.iter().map(|v| (*v).into()).collect(),
    }
}
