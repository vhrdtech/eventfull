//! A spectrogram: a value at each step of time and each frequency.

use eventfull_export_module::api::{
    AxisOwned, ChannelOwned, Clock, DataOwned, GridStepsOwned, Ratio, ScalarOwned, Scale, ShapeOwned, Stored, TrackOwned, ValuesOwned,
};

use crate::clip::channel;
use crate::recorded::Recorded;
use crate::table::fact;

/// `values` of type `stored` at the ticks of a millisecond's clock and `places` frequencies, the first 0 Hz and each 62.5 Hz
/// above the one before. A value is a level in tenths of a decibel.
pub fn grid(stored: Stored, places: u32, ticks: Vec<i64>, values: ValuesOwned) -> Recorded {
    let scale = Scale { factor_num: 1, factor_den: 10, offset_num: 0, offset_den: 1 };
    let track = TrackOwned {
        name: "Spectrogram".to_owned(),
        source: String::new(),
        clock: Clock {
            ticks_per_second: Ratio { num: 1000, den: 1 },
            start: 0,
            wall_zero: None,
        },
        facts: vec![fact("FFT size", ScalarOwned::Int(4), "samples")],
        shape: ShapeOwned::Grid {
            cell: ChannelOwned { scale: Some(scale), ..channel("Level", "dBFS") },
            stored,
            axis: AxisOwned {
                name: "Frequency".to_owned(),
                unit: "Hz".to_owned(),
                description: "The middle of the bin.".to_owned(),
                places,
                first: 0,
                step: 625,
                den: 10,
            },
            steps: Some(ticks.len() as u64),
        },
    };
    Recorded::new(track, vec![DataOwned::Grid(GridStepsOwned { ticks, values })])
}

/// Three steps of three frequencies, the last step after a gap of a second.
pub fn spectrogram() -> Recorded {
    let levels = vec![-1000, -31, i16::MIN, -900, -30, -1, 0, 5, i16::MAX];
    grid(Stored::I16, 3, vec![0, 16, 1032], ValuesOwned::I16(levels))
}
