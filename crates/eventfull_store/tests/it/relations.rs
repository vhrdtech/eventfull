//! Relations between tracks (CORE-53): parent items found by span containment, children of an item, context
//! tracks read at a tick, against a naive model of the items written.

use eventfull_core::{Ends, EventsDef};
use eventfull_store::describe::track_def_id;
use eventfull_store::{EventItem, ItemTimes, ReadMode, RunOptions, RunReader, StoreError};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::UNib32;
use ww_tape::TrackDefOwned;
use ww_tape::open::DescribeError;

use crate::common;

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

/// Segments, the parent track: number 1.
fn seg_def() -> TrackDefOwned {
    common::track(1, 1, "seg", "s", SPANS)
}

/// Words under [seg_def], read with [common::state_track]: number 3.
fn word_def() -> TrackDefOwned {
    TrackDefOwned {
        parent: Some(UNib32(1)),
        context: vec![UNib32(2)],
        ..common::track(3, 1, "word", "w", SPANS)
    }
}

/// Items as (start, end), in order of start.
type Spans = Vec<(i64, i64)>;

/// A seeded generator of small numbers.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: u64) -> i64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n) as i64
    }
}

/// Segments that overlap, share starts and include instants; words inside them, across their edges and between
/// them, instants at their ends among them. Both as (start, end), in order of start.
fn workload(seed: u64) -> (Spans, Spans) {
    let mut r = Lcg(seed);
    let (mut segs, mut t) = (Vec::new(), -5000);
    for _ in 0..400 {
        t += r.below(20);
        let len = match r.below(10) {
            0 => 0,
            _ => r.below(200),
        };
        segs.push((t, t + len));
        if r.below(8) == 0 {
            segs.push((t, t + len / 2));
        }
        t += r.below(len as u64 + 20);
    }
    let end = segs.iter().map(|s| s.1).max().expect("segments") + 100;
    let (mut words, mut t) = (Vec::new(), -5100);
    while t < end {
        t += r.below(30);
        let len = match r.below(6) {
            0 => 0,
            _ => r.below(40),
        };
        words.push((t, t + len));
    }
    // instants at segment edges
    for s in segs.iter().step_by(17) {
        words.push((s.0, s.0));
        words.push((s.1, s.1));
    }
    words.sort();
    (segs, words)
}

/// What the parent of a word spanning `w` is: of the segments enclosing it, the newest start, the last written.
fn naive_parent(segs: &[(i64, i64)], w: (i64, i64)) -> Option<u64> {
    let encloses = |s: (i64, i64)| match s.0 == s.1 {
        true => w.0 == s.0 && w.1 == w.0,
        false => s.0 <= w.0 && w.1 <= s.1 && w.0 < s.1,
    };
    (0..segs.len())
        .rev()
        .filter(|&i| encloses(segs[i]))
        .max_by_key(|&i| (segs[i].0, i))
        .map(|i| i as u64)
}

/// The run of [workload]: segments, the state track, words; states at a few ticks.
fn write(root: &std::path::Path, seed: u64, chunk_items: u32) -> (eventfull_store::RunFinished, Spans, Spans) {
    let (segs, words) = workload(seed);
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk_items;
    let mut w = common::start(root, seed, o);
    w.add_events_track(&seg_def()).expect("segments");
    w.add_events_track(&common::state_track()).expect("state track");
    w.add_events_track(&word_def()).expect("words");
    for (i, t) in [-6000, -2000, 0, 3000].into_iter().enumerate() {
        w.push(2, Tick(t), Tick(t), 0, &[i as u8]).expect("state");
    }
    for s in &segs {
        w.push(1, Tick(s.0), Tick(s.1), 0, b"s").expect("segment");
    }
    for x in &words {
        w.push(3, Tick(x.0), Tick(x.1), 0, b"w").expect("word");
    }
    (w.finish().expect("finish"), segs, words)
}

fn span(s: (i64, i64)) -> TickSpan {
    TickSpan::new(Tick(s.0), Tick(s.1)).expect("start at or before end")
}

#[test]
fn parents_and_children_match_a_naive_model() {
    for (seed, chunk) in [(1, 64), (2, 4096), (3, 128)] {
        let root = tempfile::tempdir().expect("scratch");
        let (done, segs, words) = write(root.path(), seed, chunk);
        let r = common::read_dir(&done.dir.events());
        let (seg, word) = (track_def_id(&seg_def()), track_def_id(&word_def()));
        assert_eq!(r.parent_track(word).expect("parent"), Some(seg));
        assert_eq!(r.parent_track(seg).expect("parent"), None);
        assert_eq!(r.child_tracks(seg).expect("children"), vec![word]);
        assert_eq!(r.child_tracks(word).expect("children"), vec![]);

        let parents = r.event_reads(seg).expect("reads");
        let mut found = 0;
        for (o, w) in words.iter().enumerate() {
            let want = naive_parent(&segs, *w);
            assert_eq!(parents.enclosing(span(*w)).expect("enclosing"), want, "seed {seed}, word {o} {w:?}");
            found += usize::from(want.is_some());
            if o % 97 == 0 {
                assert_eq!(r.parent_item(word, o as u64).expect("parent item"), want, "word {o}");
            }
        }
        assert!(found > words.len() / 4 && found < words.len(), "{found} of {} words have a parent", words.len());
        assert_eq!(r.parent_item(seg, 0).expect("a top track"), None);
        assert_eq!(r.parent_item(word, words.len() as u64).expect("past the end"), None);

        let children = r.event_reads(word).expect("reads");
        for (p, s) in segs.iter().enumerate() {
            let want: Vec<u64> = (0..words.len() as u64).filter(|&o| naive_parent(&[*s], words[o as usize]).is_some()).collect();
            let got: Vec<u64> = children.within(span(*s)).expect("within").iter().map(|t| t.ordinal).collect();
            assert_eq!(got, want, "seed {seed}, segment {p} {s:?}");
            if p % 13 == 0 {
                let all = r.children(seg, p as u64).expect("children");
                let ids: Vec<_> = all.iter().map(|(t, _)| *t).collect();
                assert_eq!(ids, vec![word]);
                assert_eq!(all[0].1.iter().map(|t: &ItemTimes| t.ordinal).collect::<Vec<_>>(), want);
            }
        }
    }
}

#[test]
fn a_tracks_context_is_its_state_tracks_at_a_tick() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, _, _) = write(root.path(), 4, 64);
    let r = common::read_dir(&done.dir.events());
    let (word, seg) = (track_def_id(&word_def()), track_def_id(&seg_def()));
    let run = RunReader::open(&done.dir, ReadMode::Prefix).expect("run");
    for (t, want) in [
        (-7000, None),
        (-6000, Some(0u8)),
        (-1, Some(1)),
        (0, Some(2)),
        (2999, Some(2)),
        (9000, Some(3)),
    ] {
        let ctx = r.context_at(word, Tick(t)).expect("context");
        assert_eq!(ctx.len(), 1);
        assert_eq!(ctx[0].0, common::state_id());
        let item: Option<EventItem> = common::whole(ctx[0].1.clone());
        assert_eq!(item.map(|i| i.payload[0]), want, "tick {t}");
        assert_eq!(run.context_at(word, Tick(t)).expect("run context"), ctx);
    }
    assert_eq!(r.context_at(seg, Tick(0)).expect("no context"), vec![]);
}

#[test]
fn a_series_in_its_own_chain_reads_its_context_from_the_shared_one() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 5, RunOptions::deterministic());
    w.add_events_track(&common::state_track()).expect("state track");
    let def = TrackDefOwned { context: vec![UNib32(2)], ..crate::series::voltage() };
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::Element::I32))
        .expect("series");
    w.push(2, Tick(5), Tick(5), 0, b"g").expect("state");
    w.push_samples(10, &[1i32, 2, 3]).expect("samples");
    let done = w.finish().expect("finish");
    let run = RunReader::open(&done.dir, ReadMode::Prefix).expect("run");
    let ctx = run.context_at(crate::series::id(&def), Tick(7)).expect("context");
    assert_eq!(ctx.len(), 1);
    assert_eq!(common::whole(ctx[0].1.clone()).map(|i| i.payload), Some(b"g".to_vec()));
}

#[test]
fn a_track_naming_a_track_not_open_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 6, RunOptions::deterministic());
    let orphan = TrackDefOwned {
        parent: Some(UNib32(9)),
        ..common::track(3, 1, "word", "w", SPANS)
    };
    let refused = |track, related| StoreError::Describe(DescribeError::UnknownRelated { track, related });
    let e = w.add_events_track(&orphan).expect_err("a parent not open");
    assert_eq!(e.to_string(), refused(3, 9).to_string());
    w.add_events_track(&seg_def()).expect("segments");
    let stateless = TrackDefOwned {
        context: vec![UNib32(1)],
        ..common::track(4, 1, "word", "w", SPANS)
    };
    let e = w.add_events_track(&stateless).expect_err("a context track that is not a state track");
    assert_eq!(e.to_string(), refused(4, 1).to_string());
    let e = w.add_events_track(&word_def()).expect_err("its context track is not open");
    assert_eq!(e.to_string(), refused(3, 2).to_string());
    let e = common::read_dir(&w.finish().expect("finish").dir.events()).child_tracks(track_def_id(&crate::series::voltage()));
    assert!(matches!(e, Err(StoreError::Refused(_))), "{e:?}");
}
