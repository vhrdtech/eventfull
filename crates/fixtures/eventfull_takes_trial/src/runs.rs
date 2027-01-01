//! A made file, and the runs that a store has of it: the same from a page and from a program.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_feed_store::{StoreReader, StoreTrack, StoredRecording};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Pressure, Store};
use eventfull_table_testkit::Recorded;
use exact_units::Micros;
use ww_tape::{ItemNum, ItemsOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{Piece, Take};

/// The [digest] of the runs of the file with [LEVELS] and [made].
///
/// A page and a program are both held to it, so their runs
/// are equal bit for bit. It changes with the takes, or with the types that define a clock or a track.
pub const DIGEST: &str = "0bf2173c011185d6fe8d2930a6aeb82c53f89388e4f3a520f1917e19d0f50312";

/// The levels of the made file.
pub const LEVELS: [u16; 3] = [3, 1, 2];

/// `count` samples of `channels` that differ from each other.
#[must_use]
pub fn samples(count: usize, channels: usize) -> Vec<i16> {
    (0..count * channels).map(|n| i16::try_from(n * 31 % 30_011).unwrap_or_default()).collect()
}

/// Two takes: one of a million numbers, one with a gap at every place.
#[must_use]
pub fn made() -> Vec<Take> {
    let long = Take {
        channels: 2,
        period: Micros::new(21),
        pieces: vec![
            Piece::Samples(samples(400_000, 2)),
            Piece::Note(7, 1),
            Piece::Samples(samples(100_000, 2)),
            Piece::Note(900, 2),
        ],
    };
    let holes = Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![
            Piece::Lost(5),
            Piece::Samples(samples(1000, 1)),
            Piece::Lost(70),
            Piece::Lost(7),
            Piece::Samples(samples(300, 1)),
            Piece::Lost(9),
            Piece::NotesLost(4),
        ],
    };
    vec![long, holes]
}

/// The record of a run of the test `name`.
#[must_use]
pub fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_table_trial".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    }
}

/// A digest of everything that the runs of an import hold: their ids, clocks, tracks and contents.
///
/// # Errors
///
/// A run does not read back.
pub fn digest(store: &Arc<Store>, stored: &[StoredRecording]) -> Result<String, String> {
    let mut hasher = blake3::Hasher::new();
    for recording in stored {
        let described = store.described(recording.run).map_err(|error| format!("{error:?}"))?;
        let held = (&recording.run, &described.clocks, &described.maps, &described.tracks, &described.track_origins);
        // the types of items name the version of this crate, and the hash of a bundle that says it: both change with each
        // release
        let mut text = format!("{held:?}").replace(env!("CARGO_PKG_VERSION"), "");
        for def in described.tracks.values() {
            if let ItemsOwned::ShrinkWrap(of) = &def.items {
                text = text.replace(&format!("bundle: {:?}", of.bundle), "");
            }
        }
        hasher.update(text.as_bytes());
        let wanted = described.tracks.values().filter(|def| recording.tracks.contains(&track_def_id(def)));
        let tracks: Vec<StoreTrack> = wanted
            .map(|def| StoreTrack {
                number: def.number,
                run: recording.run,
                id: track_def_id(def),
                first_item: ItemNum::ZERO,
                known_to: None,
            })
            .collect();
        let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).map_err(|error| format!("{error:?}"))?;
        for (number, track) in Recorded::of(&mut reader)?.tracks {
            let rest = (number, &track.items, &track.gaps, &track.flags, track.until, track.len);
            hasher.update(format!("{rest:?}").as_bytes());
            for stretch in &track.samples {
                hasher.update(format!("{:?}", (stretch.first, stretch.at, stretch.values.len())).as_bytes());
                for value in stretch.values.get::<i16>().ok_or("the samples are of another type")? {
                    hasher.update(&value.to_le_bytes());
                }
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}
