//! A series' timeline from its index entries' grid start marks (TL-98) against the one built from every chunk's head:
//! equal for any mix of pushes, seals, gaps, restarts and rescales, across pieces.

use eventfull_store::{CloseAs, ReadMode, RunOptions};
use eventfull_time::Tick;
use exact_units::Magnitude;
use proptest::prelude::*;
use ww_tape::{Element, SeriesTimeline};

use crate::common;
use crate::series::{id, voltage};

/// One step of a series writer.
#[derive(Debug, Clone)]
enum Step {
    /// Samples pushed, a slope from where the last push ended.
    Push(u16),
    /// The open chunk sealed.
    Seal,
    /// A gap of this many periods past the last sample.
    Gap(u8),
    /// A restart this many periods past the last sample, at 10 to this power.
    Restart(u8, i8),
    /// The scale set to 10 to this power.
    Rescale(i8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => (1u16..1500).prop_map(Step::Push),
        2 => Just(Step::Seal),
        1 => (2u8..50).prop_map(Step::Gap),
        1 => (2u8..50, -9i8..0).prop_map(|(g, p)| Step::Restart(g, p)),
        1 => (-9i8..0).prop_map(Step::Rescale),
    ]
}

/// The ticks per sample of [voltage] rounded up (48 kHz on a 1 ns clock): the next sample's tick from it is never early.
const PERIOD: i64 = 20_834;

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// The timeline a reader builds from the entries' marks, reading heads only where they say, is the one every
    /// chunk's head gives, with no damage; a samples read of all of it finds no head that says otherwise. Fails with
    /// a chunk going on from a grid its mark says it left.
    #[test]
    fn the_timeline_from_marks_is_the_one_from_every_head(
        steps in prop::collection::vec(step(), 1..60),
        cut in 2u64..12,
        layout in proptest::sample::select(&common::LAYOUTS[..]),
    ) {
        common::lay_out(layout);
        let root = tempfile::tempdir().expect("scratch");
        let mut o = RunOptions::deterministic();
        o.chunk_bytes = 1024;
        o.cut.chunks = exact_units::Count::new(cut);
        let mut w = common::start(root.path(), 60, o);
        w.chain = crate::common::own_series();
        let def = voltage();
        w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("track");
        // the tick of the next sample, and the value
        let (mut next, mut value) = (0i64, 0i32);
        for s in &steps {
            match s {
                Step::Push(n) => {
                    let values: Vec<i32> = (0..i32::from(*n)).map(|k| value.wrapping_add(k)).collect();
                    w.push_samples(10, &values).expect("samples");
                    value = value.wrapping_add(i32::from(*n));
                    next += i64::from(*n) * PERIOD;
                }
                Step::Seal => w.seal_all().expect("seal"),
                // a gap or rescale a writer refuses (none of the samples since the last) changes nothing
                Step::Gap(g) => {
                    let at = next + i64::from(*g) * PERIOD;
                    if w.series_gap(10, Tick(at)).is_ok() {
                        next = at;
                    }
                }
                Step::Restart(g, p) => {
                    let at = next + i64::from(*g) * PERIOD;
                    if w.series_restart(10, Tick(at), Magnitude::pow10(*p)).is_ok() {
                        next = at;
                    }
                }
                Step::Rescale(p) => drop(w.series_rescale(10, Magnitude::pow10(*p))),
            }
        }
        let done = w.close(CloseAs::Closed).expect("close");
        let r = common::open_stream(root.path(), done.id, id(&def), ReadMode::Prefix).expect("open");
        let files = common::stream_paths(root.path(), done.id, id(&def));
        let files: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).expect("stream file")).collect();
        let mut heads = Vec::new();
        for c in r.chunks(id(&def)).unwrap() {
            let bytes = &files[if common::in_folders() { c.piece } else { 0 }];
            let at = usize::try_from(c.offset).expect("small");
            let block = ww_tape::Block::read(&bytes[at..at + c.len as usize]).expect("a good block");
            heads.push(block.chunk().expect("a chunk").head());
        }
        let (got, damage) = r.series_timeline(id(&def)).expect("timeline");
        let (want, refused) = SeriesTimeline::from_chunks(got.period(), heads.iter());
        prop_assert!(refused.is_empty(), "{:?}", refused);
        prop_assert!(damage.is_empty(), "{:?}", damage);
        prop_assert_eq!(got, want);
        let read = r.samples::<i32>(id(&def), None).expect("samples");
        prop_assert_eq!(read.stopped, None);
    }
}
