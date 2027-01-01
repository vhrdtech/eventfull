//! The overview of a track (TL-328): three numbers and a line per section for each kind, from the samples' own
//! definitions, and each state its header names.

use core::slice;
use std::sync::Arc;

use eventfull_samples::store::SampleStore;
use eventfull_store::{Catalogue, Damage, Described, GridCells, GridValues, Hole, HoleWhy, TrackBytes, TrackFacts};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};
use eventfull_view::events::LayerReads;
use eventfull_view::inspect::overview::{
    GridMean, MEAN_ITEMS_MAX, MeanLength, Measured, NAMES_MAX, Overview, OverviewInput, PICTURE_TICK_PX, Picture, RunFigures, TrackState,
    UNKNOWN, grid_mean, overview,
};
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::type_tree::{SavedType, TypeTree};
use eventfull_view::status::{StaleCause, StaleWhy, StoreFacts};
use ww_tape::{ItemsOwned, TrackDefOwned};

/// A second of the samples' clock, in ticks.
const SECOND: i64 = 1_000_000_000;

/// A sample track with what its overview is written from.
struct Track {
    facts: TrackFacts,
    described: Arc<Described>,
    runs: Vec<RunFigures>,
    status: StoreFacts,
    holes: Vec<Hole>,
    tree: Option<TypeTree>,
    sources: Vec<String>,
    readers: Vec<String>,
    measured: Measured,
}

impl Track {
    /// Track `label` of `s`, `items` items over its first `secs` seconds in 3 chunks, a quarter of its run's bytes.
    fn new(s: &SampleStore, label: &str, items: u64, secs: i64) -> Self {
        let mut catalogue = Catalogue::new();
        catalogue.refresh(&s.store, &[]).expect("refresh");
        let facts = catalogue.tracks().facts().find(|f| f.label == label).expect("the track").clone();
        let described = s.store.described(facts.run).expect("described");
        let def = described.track_by_id(facts.id).expect("a definition");
        let tree = match &def.items {
            ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => {
                // the CAN samples name a type no bundle defines
                let saved = SavedType::read(t, &described.bundles, &eventfull_view::known_types::KnownTypes::default()).ok();
                saved.map(|s| s.structure(&ww_self::signature::no_resolve).expect("a tree"))
            }
            _ => None,
        };
        let disk = |disk| TrackBytes { disk: Some(disk), ..TrackBytes::default() };
        let runs = vec![RunFigures {
            run: facts.run,
            live: false,
            items,
            first: Some(Tick(0)),
            end: Some(Tick(secs * SECOND)),
            chunks: Some(3),
            bytes: disk(1_000),
            run_bytes: Some(disk(4_000)),
        }];
        Self {
            facts,
            described,
            runs,
            status: StoreFacts::default(),
            holes: Vec::new(),
            tree,
            sources: Vec::new(),
            readers: Vec::new(),
            measured: Measured::default(),
        }
    }

    fn def(&self) -> &TrackDefOwned {
        self.described.track_by_id(self.facts.id).expect("a definition")
    }

    fn clock(&self) -> &Clock {
        self.described.clocks.values().find(|c| c.key() == self.facts.clock).expect("its clock")
    }

    fn run(&mut self) -> &mut RunFigures {
        self.runs.first_mut().expect("one run")
    }

    fn hole(&mut self, why: HoleWhy) {
        let (layer, run) = (self.facts.run, self.facts.run);
        let span = TickSpan::new(Tick(0), Tick(10)).expect("a span");
        self.holes.push(Hole { layer, run, span, why });
    }

    fn overview(&self) -> Overview {
        overview(&OverviewInput {
            facts: &self.facts,
            def: self.def(),
            clock: self.clock(),
            record: self.described.run.as_ref(),
            runs: &self.runs,
            covers: None,
            status: &self.status,
            holes: &self.holes,
            tree: self.tree.as_ref(),
            sources: &self.sources,
            readers: &self.readers,
            measured: self.measured,
        })
    }
}

/// The three numbers of `o`: value, unit and caption.
fn numbers(o: &Overview) -> [(&str, &str, &str); 3] {
    o.numbers.each_ref().map(|n| (n.value.as_str(), n.unit.as_str(), n.caption.as_str()))
}

fn bursts() -> Track {
    let s = SampleStore::with_bursts(2).expect("a store");
    Track::new(&s, "mic0.bursts", 100, 10)
}

#[test]
fn events_show_items_rate_and_mean_length() {
    let mut t = bursts();
    t.measured.mean_length = Some(FloatSecs::of(0.004_25));
    let o = t.overview();
    assert_eq!(o.title, t.facts.display);
    assert!(o.line.starts_with("events") && o.line.ends_with("· Burst"), "{}", o.line);
    assert_eq!(numbers(&o), [("100", "", "items"), ("10.0", "/s", "on average"), ("4.25", "ms", "mean length")]);
    let badges = &o.named("Type").expect("a type line").badges;
    assert_eq!(badges, &["peak", "rise", "energy", "centroid", "ratio", "cut"], "the type's own fields");
    assert_eq!(o.fact(Section::Contents), "6 fields");
    assert_eq!(o.fact(Section::Overview), "100 items");
    assert!(o.fact(Section::Type).starts_with("Burst, wire w"), "{}", o.fact(Section::Type));
}

/// Items without a length, though their track may hold spans: the third number counts their fields, or the chunks
/// where the type has none.
#[test]
fn events_without_a_length_show_what_is_known() {
    let s = SampleStore::new(2).expect("a store");
    let facts = {
        let mut c = Catalogue::new();
        c.refresh(&s.store, &[]).expect("refresh");
        c.tracks().get(s.tracks[1]).expect("the errors").clone()
    };
    let mut t = Track::new(&s, &facts.label, 1, 0);
    assert!(t.tree.is_none(), "its type has no definition");
    t.measured.mean_length = Some(FloatSecs::of(0.0));
    let o = t.overview();
    let [items, rate, third] = numbers(&o);
    assert_eq!(items, ("1", "", "item"));
    assert_eq!(rate.0, UNKNOWN, "one item has no rate");
    assert_eq!(third, ("3", "", "chunks"));

    let mut t = bursts();
    t.measured.mean_length = Some(FloatSecs::of(0.0));
    assert_eq!(numbers(&t.overview())[2], ("6", "", "fields"));
}

#[test]
fn a_series_shows_rate_magnitude_and_channels() {
    let s = SampleStore::new(2).expect("a store");
    let mut c = Catalogue::new();
    c.refresh(&s.store, &[]).expect("refresh");
    let label = c.tracks().get(s.tracks[2]).expect("the phase current").label.clone();
    let mut t = Track::new(&s, &label, 5_000, 10);
    assert_eq!(t.overview().numbers[1].value, UNKNOWN, "no summary read yet");
    t.measured.extents = Some((-12.5, 3.0));
    let o = t.overview();
    let [rate, largest, channels] = numbers(&o);
    assert!(rate.1.ends_with("S/s") && rate.2 == "5\u{2009}000 samples", "{rate:?}");
    assert_eq!((largest.0, largest.2), ("12.5", "largest magnitude"));
    assert_eq!(channels, ("1", "", "channel"));
    assert_eq!(o.fact(Section::Contents), "5\u{2009}000 samples");
    assert!(o.fact(Section::Type).ends_with(", 1 channel"), "{}", o.fact(Section::Type));
}

#[test]
fn a_grid_shows_steps_cells_and_mean() {
    let s = SampleStore::with_spectrogram(2).expect("a store");
    let mut t = Track::new(&s, "mic0 spectrogram", 375, 1);
    t.measured.mean = Some(GridMean { value: 0.25, whole: true });
    let o = t.overview();
    assert!(o.line.contains("frequency × time"), "{}", o.line);
    let [steps, cells, mean] = numbers(&o);
    assert_eq!((steps.0, steps.1, steps.2), ("375", "S/s", "375 time steps"));
    assert_eq!((cells.0, cells.2), ("513", "frequency, 0 to 96 kHz"));
    assert_eq!((mean.0, mean.2), ("0.250", "mean of all cells"));
    t.measured.mean = Some(GridMean { value: 0.25, whole: false });
    assert_eq!(t.overview().numbers[2].caption, "mean of the cells in summaries", "a part is not called the whole");
}

/// The mean from the summaries is the mean of the cells themselves.
#[test]
fn a_grid_mean_is_the_mean_of_its_cells() {
    let run = eventfull_samples::grid::chirp_run(2).expect("a run");
    let index = run.chain().grid_index(run.track()).expect("its index");
    let mean = grid_mean(run.chain(), &index).expect("reads").mean.expect("summaries");
    let range = index.items();
    let last = index.tick_of(range.end - 1).expect("the last step");
    let extent = index.shape().axes.first().expect("an axis").extent.0;
    let (mut sum, mut n) = (0.0, 0u64);
    let visit = |c: &GridCells<'_, f32>| {
        let GridValues::Cells(values) = c.values else {
            panic!("the cells as written")
        };
        sum += values.iter().map(|v| f64::from(*v)).sum::<f64>();
        n += values.len() as u64;
    };
    run.chain()
        .grid_cells::<f32>(&index, 0..last + 1, slice::from_ref(&(0..extent)), 0, visit)
        .expect("reads");
    assert_eq!(n, u64::from(extent) * (range.end - range.start), "every cell once");
    let exact = sum / n as f64;
    assert!(mean.whole, "a closed run's summaries hold every step");
    assert!((mean.value - exact).abs() <= exact.abs() * 1e-5, "{} is not {exact}", mean.value);
}

#[test]
fn each_state_is_named_worst_first() {
    let mut t = bursts();
    assert_eq!(t.overview().state, TrackState::Closed);
    t.run().live = true;
    assert_eq!(t.overview().state, TrackState::Live);
    t.status.stale = vec![StaleCause { name: "sound".into(), why: StaleWhy::Grew }];
    let o = t.overview();
    assert_eq!(o.state, TrackState::Stale);
    assert_eq!(o.named("Made from").expect("a line").trouble, "sound went on after it was computed");
    t.hole(HoleWhy::Damaged(Damage::new(0, 0, 640)));
    let o = t.overview();
    assert_eq!(o.state, TrackState::Damaged);
    assert_eq!(o.named("Storage").expect("a line").trouble, "640 bytes of its data do not read.");
    t.holes.clear();
    t.hole(HoleWhy::Damaged(Damage::new(0, 0, 0)));
    let o = t.overview();
    let trouble = &o.named("Storage").expect("a line").trouble;
    assert_eq!(trouble, "Some of its data does not read.", "bytes not known are not called 0");
}

#[test]
fn an_empty_track_shows_dashes() {
    let mut t = bursts();
    *t.run() = RunFigures {
        items: 0,
        first: None,
        end: None,
        chunks: Some(0),
        bytes: TrackBytes::default(),
        ..*t.run()
    };
    let o = t.overview();
    assert_eq!(o.state, TrackState::Empty);
    assert_eq!(numbers(&o).map(|n| n.0), ["0", UNKNOWN, UNKNOWN]);
    assert_eq!(o.named("Time").expect("a line").value, UNKNOWN);
    assert_eq!(Picture::of(t.def(), t.clock(), &t.runs, 400.0), None, "nothing to draw");
}

#[test]
fn the_lines_say_where_it_is_kept_and_what_made_it() {
    let mut t = bursts();
    let o = t.overview();
    let names: Vec<_> = o.lines.iter().map(|l| (l.name, l.section)).collect();
    assert_eq!(
        names,
        [
            ("Type", Section::Type),
            ("Storage", Section::Storage),
            ("Made from", Section::MadeFrom),
            ("Time", Section::Time)
        ],
        "no line of readers where there are none"
    );
    let storage = o.named("Storage").expect("a line");
    assert_eq!((storage.share, storage.note.as_str()), (Some(0.25), "3 chunks"));
    assert!(o.named("Made from").expect("a line").note.ends_with(", no input"));
    assert!(o.named("Time").expect("a line").note.ends_with("1 ns a tick, no gaps"));
    assert_eq!(o.absent, <[String; 0]>::default());

    t.sources = vec!["sound".into()];
    t.readers = vec!["burst rate".into(), "burst energy".into()];
    t.hole(HoleWhy::Gap);
    let o = t.overview();
    assert_eq!(o.named("Made from").expect("a line").value, "sound");
    assert_eq!(o.named("Read by").expect("a line").value, "burst rate, burst energy");
    assert_eq!(o.fact(Section::MadeFrom), "1 input, 2 readers");
    let time = &o.named("Time").expect("a line").note;
    assert!(time.ends_with("gap in 1 place"), "{time}");
    assert_eq!(o.state, TrackState::Closed, "a gap is no damage");
}

#[test]
fn what_the_file_lacks_is_said() {
    let mut t = bursts();
    t.tree = None;
    let o = t.overview();
    let [said] = o.absent.as_slice() else {
        panic!("one sentence: {:?}", o.absent)
    };
    assert!(said.contains("does not hold the definition of") && said.contains("Burst"), "{said}");
    assert_eq!(o.named("Type").expect("a line").value, "Burst", "the name is known");
}

/// The picture's axis holds the whole track and has few times under it, more under a wider one, apart from each other,
/// from milliseconds to weeks.
#[test]
fn a_picture_spans_the_track_with_round_times() {
    let mut t = bursts();
    for (ticks, inner) in [
        (SECOND * 45 + 270_000_000, vec!["10 s", "20 s", "30 s"]),
        (SECOND / 250, vec!["1 ms", "2 ms", "3 ms"]),
    ] {
        t.run().end = Some(Tick(ticks));
        let p = Picture::of(t.def(), t.clock(), &t.runs, 400.0).expect("a picture");
        let texts: Vec<_> = p.ticks.iter().map(|k| k.text.replace("0.000 ", "0 ")).collect();
        assert_eq!(texts.len(), inner.len() + 2, "{texts:?}");
        for (text, want) in texts.iter().skip(1).zip(&inner) {
            let number = |s: &str| s.split_whitespace().next().and_then(|n| n.parse::<f64>().ok());
            assert_eq!(number(text), number(want), "{texts:?}");
        }
    }
    let lengths = [1, 59, 61, 700, 3_600, 90_000, 2_000_000];
    for (secs, px) in lengths.into_iter().flat_map(|secs| [(secs, 400.0), (secs, 940.0)]) {
        t.run().end = Some(Tick(SECOND * secs));
        let p = Picture::of(t.def(), t.clock(), &t.runs, px).expect("a picture");
        let most = (px / PICTURE_TICK_PX) as usize + 2;
        assert!((3..=most).contains(&p.ticks.len()), "{secs} s: {:?}", p.ticks);
        let apart = p.ticks.iter().zip(p.ticks.iter().skip(1)).all(|(a, b)| b.along - a.along >= 40.0);
        assert!(apart, "{secs} s: texts lie over each other: {:?}", p.ticks);
        assert!(p.axis.end().get() >= secs as f64, "{secs} s: the end is in view");
    }
    t.run().end = Some(Tick(0));
    let p = Picture::of(t.def(), t.clock(), &t.runs, 400.0).expect("one instant has a picture");
    assert_eq!(p.ticks.len(), 1);
}

#[test]
fn a_mean_length_is_read_in_steps() {
    let s = SampleStore::with_bursts(2).expect("a store");
    let t = Track::new(&s, "mic0.bursts", 1, 1);
    let run = s.store.read_run(t.facts.run).expect("a run");
    let reads = eventfull_store::JoinedReads::alone(&run, t.facts.id).expect("reads");
    let n = reads.len();
    let mut mean = MeanLength::default();
    // the same items thrice over: more than a step
    let layer = LayerReads::new(&reads, None);
    let layers = [(layer, 0..n), (layer, 0..n), (layer, 0..n)];
    let mut steps = 0;
    while !mean.done() {
        assert!(mean.mean(t.clock()).is_none(), "no mean before every item is read");
        mean.step(&layers).expect("reads");
        steps += 1;
    }
    assert!(steps > 1, "{n} items thrice in one step");
    let ticks: i64 = reads.own().iter_times(0..n).map(|t| t.expect("a time")).map(|t| t.end - t.start).sum();
    let exact = ticks as f64 / n as f64 / 1e9;
    let got = mean.mean(t.clock()).expect("a mean").get();
    assert!((got - exact).abs() < 1e-12, "{got} is not {exact}");

    let mut much = MeanLength::default();
    much.step(&[(layer, 0..MEAN_ITEMS_MAX + 1)]).expect("reads nothing");
    assert!(much.done() && much.mean(t.clock()).is_none(), "too many items are not read");
}

/// A quiet signal at full scale 1 keeps its digits: three decimals would call it silence.
#[test]
fn a_quiet_series_is_not_called_silent() {
    let s = SampleStore::with_offset_channel(2).expect("a store");
    let mut t = Track::new(&s, "mic1.capsules", 5_000, 10);
    let mut largest = |v: f64| {
        t.measured.extents = Some((-v, v / 2.0));
        let o = t.overview();
        assert_eq!(o.numbers[1].caption, "largest magnitude, of 1");
        o.numbers[1].value.clone()
    };
    assert_eq!(largest(0.5), "0.500");
    assert_eq!(largest(0.0), "0.000");
    let quiet = largest(0.000_3);
    assert!(quiet.contains('3'), "{quiet}");
}

/// A mean over a cell that is no number is not known.
#[test]
fn a_mean_that_is_no_number_is_a_dash() {
    let s = SampleStore::with_spectrogram(2).expect("a store");
    let mut t = Track::new(&s, "mic0 spectrogram", 375, 1);
    for value in [f64::NAN, f64::INFINITY] {
        t.measured.mean = Some(GridMean { value, whole: true });
        assert_eq!(t.overview().numbers[2].value, UNKNOWN);
    }
}

/// A track of 1100 inputs and readers names the first ones and says how many more its section lists.
#[test]
fn a_line_names_only_so_many_tracks() {
    let mut t = bursts();
    t.sources = (0..1_100).map(|i| format!("input {i}")).collect();
    t.readers = t.sources.iter().take(NAMES_MAX).cloned().collect();
    let o = t.overview();
    let made = &o.named("Made from").expect("a line").value;
    assert!(made.starts_with("input 0, input 1, "), "{made}");
    assert!(made.ends_with(&format!("input {} and 1\u{2009}088 more", NAMES_MAX - 1)), "{made}");
    let by = &o.named("Read by").expect("a line").value;
    assert!(by.ends_with(&format!("input {}", NAMES_MAX - 1)), "all are named: {by}");
    assert_eq!(o.fact(Section::MadeFrom), "1\u{2009}100 inputs, 12 readers");
}

/// The rail's fact names damage as the line does, not as a gap.
#[test]
fn the_time_fact_tells_damage_from_gaps() {
    let mut t = bursts();
    assert!(t.overview().fact(Section::Time).ends_with(", no gaps"));
    t.hole(HoleWhy::Damaged(Damage::new(0, 0, 640)));
    let o = t.overview();
    assert!(o.fact(Section::Time).ends_with(", damaged in 1 place"), "{}", o.fact(Section::Time));
}

/// Beside runs in files, a run kept in memory is told apart: the size counts the files alone.
#[test]
fn a_run_in_memory_beside_one_on_disk_is_said() {
    let mut t = bursts();
    let kept = RunFigures {
        bytes: TrackBytes { data_ram: 500, ..TrackBytes::default() },
        ..t.run().clone()
    };
    t.runs.push(kept);
    let note = t.overview().named("Storage").expect("a line").note.clone();
    assert!(note.starts_with("1 run in memory only, "), "{note}");
}
