//! Several tracks in one file, times at the ends of their range, and what is told once the data is written.

use eventfull_export_module::Cell;
use eventfull_export_module::api::{CanFlags, Clock, Kind, LossKind, LossOwned, Place, Ratio, ScalarOwned, ShapeOwned};
use eventfull_export_testkit::{Frame, Recorded, Table, bus, clock, column, every_kind, fact, frames};
use mdf4_rs::MDF;

use crate::{assert_values, export, file, float, read, told as told_before};

/// A track of the times `ticks` on `clock`.
fn times(clock: Clock, ticks: &[i64]) -> Table<'static> {
    let rows = ticks.iter().map(|at| vec![Cell::Time(*at)]).collect();
    let mut table = Table::new(vec![column("At", "", Kind::Time)], rows);
    table.track.clock = clock;
    table
}

/// A clock of one tick a second that starts at `start`.
fn seconds(start: i64) -> Clock {
    Clock {
        ticks_per_second: Ratio { num: 1, den: 1 },
        start,
        wall_zero: Some(0),
    }
}

/// What is told of `source` once it is written.
fn told(source: Recorded) -> Vec<LossOwned> {
    export(vec![source]).1
}

#[test]
fn two_tracks_keep_their_distance() {
    let first = times(clock(), &[1_000_000, 2_000_000]);
    let mut second = times(Clock { start: 11_000_000, ..clock() }, &[12_500_000]);
    second.track.facts = vec![fact("Not recorded from", ScalarOwned::Time(12_500_000), "")];
    let (bytes, _) = export(vec![Recorded::of(first), Recorded::of(second)]);
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/two_tracks.mf4");
    std::fs::write(path, bytes).unwrap();
    let mdf = MDF::from_file(path).unwrap();
    let groups = mdf.channel_groups();
    assert_eq!(groups.len(), 2);
    assert_values(&groups[0].channels()[0], &[float(0.0), float(1_000_000.0 * 1e-6)]);
    assert_values(&groups[1].channels()[0], &[float(10.0 + 1_500_000.0 * 1e-6)]);
    // the same moment as a date, which does not depend on where the file starts
    let comment = groups[1].comment().unwrap().unwrap();
    assert!(
        comment.contains("<e name=\"Not recorded from\" unit=\"UTC\">2025-11-15T09:46:52.5Z</e>"),
        "{comment}"
    );
}

#[test]
fn a_time_before_the_start_is_negative() {
    let mdf = read("before_the_start", Recorded::of(times(clock(), &[500_000, 1_000_000])));
    assert_values(&mdf.channel_groups()[0].channels()[0], &[float(-500_000.0 * 1e-6), float(0.0)]);
}

#[test]
fn a_track_without_rows_is_a_group_without_records() {
    let source = Recorded::of(times(clock(), &[]));
    assert_eq!(told(source.clone()), []);
    let mdf = read("no_rows", source);
    let groups = mdf.channel_groups();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].raw_channel_group().block.cycle_count, 0);
    assert_eq!(groups[0].channels()[0].name().unwrap().unwrap(), "At");
}

#[test]
fn what_only_the_cells_show_is_told_at_the_end() {
    let columns = vec![column("At", "", Kind::Time), column("Note", "", Kind::Text { chars_max: None })];
    let rows = vec![
        vec![Cell::Time(0), Cell::Text("a\0b")],
        vec![Cell::Time(i64::MAX), Cell::Empty],
        vec![Cell::NotRecorded, Cell::Text("")],
    ];
    let mut table = Table::new(columns, rows);
    table.track.clock = seconds(-10);
    let losses = told(Recorded::of(table));
    assert!(
        losses.iter().all(|loss| loss.place == Place::Track(0) && loss.kind == LossKind::NotHeld),
        "{losses:?}"
    );
    let texts: Vec<_> = losses.into_iter().map(|loss| loss.text).collect();
    let want = [
        "Empty cells are written like ones that were not recorded.",
        "Times of more than 2^63 ticks from the start are written like ones that were not recorded.",
        "The character NUL ends a text in this format. It is written as \u{2400}.",
        "The table has no time axis: a row has no time, or one before the row above.",
    ];
    assert_eq!(texts, want);
}

#[test]
fn times_past_the_whole_numbers_of_a_double_are_told() {
    let kinds = |source| told(source).into_iter().map(|loss| (loss.place, loss.kind)).collect::<Vec<_>>();
    let last = 1 << 53;
    assert_eq!(kinds(Recorded::of(times(seconds(0), &[0, last]))), []);
    assert_eq!(kinds(Recorded::of(times(seconds(1), &[1, last + 1]))), [], "counted from the start");
    let rounded = [(Place::Track(0), LossKind::ReadRounded)];
    assert_eq!(kinds(Recorded::of(times(seconds(0), &[0, last + 1]))), rounded);

    let mut track = bus().track;
    track.clock = seconds(0);
    let ShapeOwned::CanFrames { frames: count, .. } = &mut track.shape else {
        panic!("a track of frames")
    };
    *count = Some(1);
    let far = Frame {
        tick: last + 1,
        bus: 0,
        id: 1,
        flags: CanFlags::default(),
        len: 0,
        data: &[],
    };
    assert_eq!(kinds(Recorded::new(track, vec![frames(&[far])])), rounded);
}

#[test]
fn characters_the_comments_cannot_have_are_told_before() {
    let mut table = times(clock(), &[1_000_000]);
    table.track.source = "Bench \u{1b}[1m".to_owned();
    let losses = told_before(Recorded::of(table));
    let text = "Control characters in facts and titles are written as U+FFFD: a comment of the file cannot have them.";
    let of = losses.iter().find(|loss| loss.text == text).map(|loss| (loss.place, loss.kind));
    assert_eq!(of, Some((Place::Track(0), LossKind::NotHeld)), "{losses:?}");
}

#[test]
fn the_history_names_the_module_and_its_own_version() {
    let file = file(Recorded::of(every_kind()));
    let text = String::from_utf8_lossy(&file);
    let want = "<TX>Exported for eventfull_export_testkit</TX><tool_id>eventfull_export_mf4</tool_id>\
                <tool_vendor>vhrd.tech</tool_vendor><tool_version>1.0.0</tool_version>";
    assert!(text.contains(want), "another history");
}

/// The blocks that describe so many channels are more than one step of the end writes.
#[test]
fn many_wide_tracks_are_described_in_several_steps() {
    const TRACKS: usize = 24;
    const COLUMNS: usize = 1000;
    let columns: Vec<_> = (0..COLUMNS).map(|n| column(&format!("C{n}"), "V", Kind::F64)).collect();
    let tracks = (0..TRACKS).map(|n| {
        let mut table = Table::new(columns.clone(), Vec::new());
        table.track.name = format!("Track {n}");
        Recorded::of(table)
    });
    let (bytes, _) = export(tracks.collect());
    assert!(bytes.len() > 4 << 20, "one step would do: {} bytes", bytes.len());
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/wide.mf4");
    std::fs::write(path, bytes).unwrap();
    let mdf = MDF::from_file(path).unwrap();
    let groups = mdf.channel_groups();
    let names: Vec<_> = groups.iter().map(|group| group.name().unwrap().unwrap()).collect();
    assert_eq!(names, (0..TRACKS).map(|n| format!("Track {n}")).collect::<Vec<_>>());
    assert!(groups.iter().all(|group| group.channels().len() == COLUMNS));
}
