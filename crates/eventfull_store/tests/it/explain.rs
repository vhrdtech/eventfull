//! Explains (P2555#19nov-1515b): the chunks of a range, their state and codec, the unread and damaged stretches, from
//! what reads found, reading nothing and counting nothing.

use eventfull_store::{Answered, ReadMode, Residency, RunReader, StretchKind};
use eventfull_time::{Tick, TickSpan};

use crate::live::{options, track_id, writer};

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

/// Ten chunks of 100 items 10 ticks apart, chunk 7 rotten: the explain lists them unread until a read checks them,
/// held with their codec once read, damaged once found bad; it moves no counter, and the counters count each fetch
/// checked, a failed one too.
#[test]
fn an_explain_reads_nothing_and_says_what_reads_found() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 1, options(100, 0));
    for i in 0..1000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[i as u8; 16]).expect("push");
    }
    let done = w.finish().expect("finish");
    crate::residency::rot(&done, 7);
    let r = RunReader::open(&done.dir, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = span(0, 10_000);
    let before = reads.counters();
    let e = reads.explain(all);
    assert_eq!(reads.counters(), before, "an explain reads nothing");
    assert_eq!((e.total, e.items, e.chunks.len(), e.lost), (10, 1000, 10, 0));
    assert!(e.chunks.iter().all(|c| c.state == Residency::Unread && c.codec.is_none() && c.items() == 100));
    assert_eq!(e.unread, 10);
    assert_eq!(e.stretches.len(), 1, "one run of unread chunks: {:?}", e.stretches);
    assert_eq!((e.stretches[0].kind, e.stretches[0].ordinals.clone()), (StretchKind::Unread, 0..1000));
    assert!(e.bytes_listed > 0 && e.chunks[0].ratio() > 0.0);

    reads.get(250).expect("chunk 2 reads");
    assert!(reads.get(750).is_err(), "chunk 7 is bad");
    let read = reads.counters().since(&before);
    // the bad chunk is fetched twice: any copy, then a fresh one
    assert_eq!(read.parses, 3, "{read:?}");
    assert_eq!(read.bytes_read, e.chunks[2].bytes + 2 * e.chunks[7].bytes);
    assert!(!read.warm());
    let e = reads.explain(all);
    assert_eq!(e.chunks[2].state, Residency::Ram);
    assert!(e.chunks[2].codec.is_some_and(|c| c.held_bytes >= e.chunks[2].bytes));
    assert_eq!(e.chunks[7].state, Residency::Damaged);
    assert_eq!((e.unread, e.damaged), (8, 1));
    let kinds: Vec<_> = e.stretches.iter().map(|s| (s.kind, s.ordinals.clone())).collect();
    assert_eq!(
        kinds,
        vec![
            (StretchKind::Unread, 0..200),
            (StretchKind::Unread, 300..700),
            (StretchKind::Damaged, 700..800),
            (StretchKind::Unread, 800..1000),
        ]
    );
    assert!(e.stretches[2].place.is_some(), "a damaged chunk names its place");
    // a second read of a held chunk is warm
    let at = reads.counters();
    reads.get(260).expect("held");
    assert!(reads.counters().since(&at).warm());
    // a narrow range lists its chunks only
    assert_eq!(reads.explain(span(2000, 2999)).total, 1);
}

/// A segment says the level that answered it, from its block's size.
#[test]
fn segments_say_which_level_answered() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 2, options(4096, 0));
    for i in 0..20_000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[]).expect("push");
    }
    let done = w.finish().expect("finish");
    let r = RunReader::open(&done.dir, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let levels = |window: u64| -> Vec<Answered> {
        let mut v: Vec<Answered> = reads
            .segments(span(0, 20_000), window)
            .expect("segments")
            .map(|s| Answered::of_segment(&s.expect("segment")))
            .collect();
        v.dedup();
        v
    };
    assert!(levels(100_000).iter().all(|a| *a == Answered::Tree), "{:?}", levels(100_000));
    assert!(levels(200).contains(&Answered::Sums128), "{:?}", levels(200));
    assert!(levels(20).contains(&Answered::Sums16), "{:?}", levels(20));
    assert_eq!(levels(0), vec![Answered::Items]);
}
