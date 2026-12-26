//! What a run holds.

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_feed::{News, ReadItems, SampleValues};
use eventfull_feed_api::GapCause;
use eventfull_feed_store::{StoreReader, StoreTrack};
use eventfull_pipeline::Item;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Pressure, Store};
use futures_lite::future::block_on;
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
        .map(|(number, def)| StoreTrack { number, run, id: track_def_id(def), first_item: ItemNum::ZERO })
        .collect();
    let mut all: BTreeMap<TrackNum, Held> = numbers()
        .zip(defs)
        .map(|(number, def)| {
            let clock = ww_tape::ClockNum::new(1);
            let def = TrackDefOwned { number: TrackNum::new(1), clock, owner: [0; 32], ..def };
            (number, Held { def, items: vec![], samples: vec![], gaps: vec![] })
        })
        .collect();
    let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).expect("the run reads");
    while let Some(news) = block_on(poll_fn(|cx| reader.poll_next(cx))).expect("the run reads to its end") {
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
            News::Gap(gap) => held.gaps.push((gap.first_item, gap.items, gap.cause)),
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
