//! Samples as a table.

use eventfull_export_base::{Block, Csv, HeadError, Kind, Options, SampleHead, SampleValues, Samples, SamplesTable, SourceError, TimeForm};
use exact_units::Ratio64;

use crate::sample::{column, text};

struct Tone {
    head: SampleHead,
    blocks: std::vec::IntoIter<Block>,
}

impl Samples for Tone {
    fn head(&self) -> &SampleHead {
        &self.head
    }
    fn next(&mut self) -> Result<Option<Block>, SourceError> {
        Ok(self.blocks.next())
    }
}

fn tone(channels: usize, blocks: Vec<Block>) -> Tone {
    let int = Kind::Int { min: i128::from(i16::MIN), max: i128::from(i16::MAX) };
    let head = SampleHead {
        title: "Tone".to_owned(),
        channels: (0..channels).map(|n| column(["Left", "Right"][n], "", int)).collect(),
        rate: Ratio64::int(8000).unwrap(),
        wall_zero: None,
        frames: None,
        facts: Vec::new(),
    };
    Tone { head, blocks: blocks.into_iter() }
}

#[test]
fn a_gap_is_one_row_and_the_times_go_on_behind_it() {
    let blocks = vec![
        Block { missing: 0, values: SampleValues::I16(vec![1, -1, 2, -2]) },
        Block {
            missing: 8000,
            values: SampleValues::I16(vec![i16::MAX, i16::MIN]),
        },
    ];
    let mut table = SamplesTable::new(tone(2, blocks)).unwrap();
    let want = "Time (s),Left,Right\n0,1,-1\n0.000125,2,-2\n0.00025,n/a,n/a\n1.00025,32767,-32768\n";
    assert_eq!(text(&mut table, &Csv, Options::default()), want);
}

#[test]
fn a_block_larger_than_a_piece_keeps_every_frame() {
    let blocks = vec![
        Block { missing: 0, values: SampleValues::I16(Vec::new()) },
        Block { missing: 0, values: SampleValues::I16((0..5000).collect()) },
        Block { missing: 0, values: SampleValues::I16((5000..5003).collect()) },
    ];
    let mut table = SamplesTable::new(tone(1, blocks)).unwrap();
    let written = text(&mut table, &Csv, Options { time: TimeForm::Ticks, ..Options::default() });
    let want: String = core::iter::once("Time (ticks),Left\n".to_owned())
        .chain((0..5003).map(|n| format!("{n},{n}\n")))
        .collect();
    assert_eq!(written, want);
}

#[test]
fn samples_without_a_channel_are_refused() {
    assert_eq!(SamplesTable::new(tone(0, Vec::new())).err(), Some(HeadError::NoColumn));
}
