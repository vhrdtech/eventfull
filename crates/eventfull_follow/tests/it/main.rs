//! One channel of a stored series of any numeric element, read at full scale 1; what a producer's record says.

#[path = "../../build/commit.rs"]
mod commit;
mod record;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_follow::{InputError, SeriesInput, ValueBufs};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc, Sample, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "adc".into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A series of two channels of `element`, a sample a microsecond, on clock `clock`.
fn stereo(clock: u32, element: ElementDesc) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xadc),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label: "adc".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(2),
            period: Ratio64::int(1_000).expect("positive"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The second channel of a stored series of `values`, two channels of `element`, as a producer reads it.
fn second_channel<T: Sample + Send + Sync + 'static>(element: ElementDesc, values: &[T]) -> Result<Vec<f32>, InputError> {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut w = store.begin_run(&record(), RunOptions::deterministic()).expect("a run");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    let def = stereo(w.add_clock(&clock.expect("a clock")).expect("added"), element);
    let track = eventfull_store::describe::track_def_id(&def);
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("series");
    s.push_samples(values).expect("samples");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("store closed");

    let reader = RunReader::open(&path, run, ReadMode::Prefix).expect("read");
    let input = SeriesInput::of(reader.chain_of(track), track, 1)?;
    let samples = values.len() / (2 * input.parts());
    let mut read = Vec::new();
    let mut bufs = ValueBufs::default();
    let whole = 0..u64::try_from(samples).expect("a few");
    input
        .visit(reader.chain_of(track), whole, &mut bufs, |_, values| read.extend_from_slice(values))
        .expect("visited");
    Ok(read)
}

#[test]
fn a_channel_of_every_numeric_element_reads_at_full_scale() {
    let of = ElementDesc::of;
    let half = Ok(vec![0.5, -0.5]);
    assert_eq!(second_channel::<i8>(of(Element::I8), &[1, 64, 2, -64]), half);
    assert_eq!(second_channel::<i16>(of(Element::I16), &[1, 1 << 14, 2, -(1 << 14)]), half);
    assert_eq!(second_channel::<i32>(of(Element::I32), &[1, 1 << 30, 2, -(1 << 30)]), half);
    assert_eq!(second_channel::<i64>(of(Element::I64), &[1, 1 << 62, 2, -(1 << 62)]), half);
    assert_eq!(second_channel::<f32>(of(Element::F32), &[1.0, 0.5, 2.0, -0.5]), half);
    assert_eq!(second_channel::<f64>(of(Element::F64), &[1.0, 0.5, 2.0, -0.5]), half);

    let unsigned = Ok(vec![0.5, 0.25]);
    assert_eq!(second_channel::<u8>(of(Element::U8), &[1, 1 << 7, 2, 1 << 6]), unsigned);
    assert_eq!(second_channel::<u16>(of(Element::U16), &[1, 1 << 15, 2, 1 << 14]), unsigned);
    assert_eq!(second_channel::<u32>(of(Element::U32), &[1, 1 << 31, 2, 1 << 30]), unsigned);
    assert_eq!(second_channel::<u64>(of(Element::U64), &[1, 1 << 63, 2, 1 << 62]), unsigned);

    let complex = second_channel::<f32>(of(Element::ComplexF32), &[1.0, 2.0, 0.5, -0.5]);
    assert_eq!(complex, Ok(vec![0.5, -0.5]), "one sample, I then Q");
}

#[test]
fn bits_are_no_input() {
    let bit = ElementDesc { bits: 1, signed: false, ..ElementDesc::of(Element::U8) };
    assert_eq!(second_channel::<bool>(bit, &[true, false]), Err(InputError::SampleType));
}
