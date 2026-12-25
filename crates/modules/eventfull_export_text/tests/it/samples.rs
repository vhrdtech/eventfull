//! Samples as a table.

use eventfull_export_host::{GridTable, SamplesError, SamplesTable, Source as _};
use eventfull_export_module::api::{ChannelOwned, Kind, LossKind, Place, Ratio, Scale, ShapeOwned, Stored, TrackOwned, ValuesOwned};
use eventfull_export_module::losses;
use eventfull_export_module::settings::{TimeForm, ValueSettings};
use eventfull_export_testkit::{Recorded, channel, check, samples, spectrogram, text};

use crate::{csv, csv_with, module};

fn tone(channels: usize, blocks: Vec<(u64, Vec<i16>)>) -> Recorded {
    let channels = (0..channels).map(|n| channel(["Left", "Right"][n], "")).collect();
    let blocks = blocks.into_iter().map(|(missing, values)| (missing, ValuesOwned::I16(values))).collect();
    samples(channels, Stored::I16, 8000, blocks)
}

#[test]
fn a_gap_is_one_row_and_the_times_go_on_behind_it() {
    let blocks = vec![(0, vec![1, -1, 2, -2]), (8000, vec![i16::MAX, i16::MIN])];
    let table = SamplesTable::new(tone(2, blocks)).unwrap();
    let want = "Time (s),Left,Right\n0,1,-1\n0.000125,2,-2\n0.00025,n/a,n/a\n1.00025,32767,-32768\n";
    assert_eq!(text(&module(), &csv(), table), want);
}

#[test]
fn a_block_larger_than_a_piece_keeps_every_frame() {
    let blocks = vec![(0, Vec::new()), (0, (0..5000).collect()), (0, (5000..5003).collect())];
    let table = SamplesTable::new(tone(1, blocks)).unwrap();
    let ticks = csv_with(&ValueSettings { time: TimeForm::Ticks, ..ValueSettings::default() });
    let want: String = core::iter::once("Time (ticks),Left\n".to_owned())
        .chain((0..5003).map(|n| format!("{n},{n}\n")))
        .collect();
    assert_eq!(text(&module(), &ticks, table), want);
}

#[test]
fn samples_without_a_channel_are_refused() {
    assert_eq!(SamplesTable::new(tone(0, Vec::new())).err(), Some(SamplesError::NoChannel));
}

fn scaled(scale: Scale) -> SamplesTable<Recorded> {
    let channel = ChannelOwned { scale: Some(scale), ..channel("Level", "V") };
    let values = ValuesOwned::I16(vec![i16::MIN, 0, 3]);
    SamplesTable::new(samples(vec![channel], Stored::I16, 8000, vec![(0, values)])).unwrap()
}

fn kind(track: &TrackOwned) -> Kind {
    let ShapeOwned::Table { columns, .. } = &track.shape else {
        panic!("no table")
    };
    columns[1].kind
}

#[test]
fn a_scale_is_exact_where_it_fits_and_named_where_not() {
    let whole = scaled(Scale { factor_num: -2, factor_den: 1, offset_num: 1, offset_den: 1 });
    assert_eq!(kind(whole.track()), Kind::Int { min: -65_533, max: 65_537 });
    assert_eq!(text(&module(), &csv(), whole), "Time (s),Level (V)\n0,65537\n0.000125,1\n0.00025,-5\n");
    let fraction = scaled(Scale { factor_num: 1, factor_den: 4, offset_num: 1, offset_den: 6 });
    assert_eq!(kind(fraction.track()), Kind::Ratio { den: 12 });
    let written = text(&module(), &csv(), fraction);
    assert!(written.contains("\n0.00025,0.91666666666666667\n"), "3/4 + 1/6: {written}");
    let odd = Scale {
        factor_num: 1,
        factor_den: u64::MAX,
        offset_num: 1,
        offset_den: u64::MAX - 1,
    };
    let rounded = scaled(odd);
    assert_eq!(kind(rounded.track()), Kind::F64);
    let verdict = check(&module(), &csv(), rounded).unwrap();
    assert_eq!(verdict.losses, [losses::scaled_to_double(Place::Part { track: 0, part: 1 })]);
}

#[test]
fn a_clock_and_a_rate_that_do_not_meet_get_a_finer_clock() {
    let mut clip = tone(1, vec![(0, vec![1, 2, 3])]);
    clip.track.clock.ticks_per_second = Ratio { num: 1_000_000, den: 1 };
    clip.track.clock.start = 10;
    if let ShapeOwned::Samples { rate, first, .. } = &mut clip.track.shape {
        (*rate, *first) = (Ratio { num: 3, den: 1 }, 10);
    }
    let table = SamplesTable::new(clip).unwrap();
    assert_eq!(table.track().clock.ticks_per_second, Ratio { num: 3_000_000, den: 1 });
    assert_eq!(table.track().clock.start, 30);
    let written = text(&module(), &csv(), table);
    assert_eq!(written, "Time (s),Left\n0,1\n0.33333333333333333,2\n0.66666666666666667,3\n");
}

#[test]
fn a_clock_too_fine_for_the_rate_rounds_the_times_and_says_so() {
    let mut clip = tone(1, vec![(0, vec![1, 2])]);
    clip.track.clock.ticks_per_second = Ratio { num: u64::MAX, den: 1 };
    if let ShapeOwned::Samples { rate, .. } = &mut clip.track.shape {
        *rate = Ratio { num: 1 << 62, den: 1 };
    }
    let table = SamplesTable::new(clip).unwrap();
    assert_eq!(table.track().clock.ticks_per_second, Ratio { num: u64::MAX, den: 1 });
    let losses = table.losses();
    assert_eq!((losses.len(), losses[0].kind), (1, LossKind::Rounded));
    let ticks = csv_with(&ValueSettings { time: TimeForm::Ticks, ..ValueSettings::default() });
    assert_eq!(text(&module(), &ticks, table), "Time (ticks),Left\n0,1\n4,2\n");
}

#[test]
fn a_grid_is_a_row_for_each_step_and_place() {
    let table = GridTable::new(spectrogram()).unwrap();
    let rows = [
        "0,0,-100",
        "0,62.5,-3.1",
        "0,125,-3276.8",
        "0.016,0,-90",
        "0.016,62.5,-3",
        "0.016,125,-0.1",
    ];
    let after = ["1.032,0,0", "1.032,62.5,0.5", "1.032,125,3276.7"];
    let want = format!(
        "# FFT size: 4 samples\nTime (s),Frequency (Hz),Level (dBFS)\n{}\n{}\n",
        rows.join("\n"),
        after.join("\n")
    );
    assert_eq!(text(&module(), &csv(), table), want);
}
