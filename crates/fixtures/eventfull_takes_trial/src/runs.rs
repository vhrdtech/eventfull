//! A made file, and the runs that a store has of it: the same from a page and from a program.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_feed_store::{StoreReader, StoreTrack, StoredRecording};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Pressure, Store};
use eventfull_table_testkit::{Recorded, RecordedBank};
use exact_units::Micros;
use ww_tape::{ItemNum, ItemsOwned, TrackNum};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{BITS, NOTES, Piece, SOUND, Take};

/// The [digest] of the runs of the file with [LEVELS] and [made].
///
/// A page and a program are both held to it, so their runs
/// are equal bit for bit. It changes with the takes, or with the types that define a clock or a track.
pub const DIGEST: &str = "0bf2173c011185d6fe8d2930a6aeb82c53f89388e4f3a520f1917e19d0f50312";

/// The [signals_digest] of a take of [made_signals] with 12000 steps.
///
/// It was not taken from a run: a script made it from the rule of that function and of the digest, so it holds the whole way
/// from the file to the store to what the file says.
pub const SIGNALS_DIGEST: &str = "7f60b178bdd01086393f9a277eab966b9b0e5a55d5a6928dbcfe272a865fde52";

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

/// A take of a few samples and of digital signals that do something in each of `steps` steps of ten ticks.
///
/// A signal is lost at each thousandth step. All of them are lost behind each five thousandth one, for 500 ticks.
#[must_use]
pub fn made_signals(steps: u32) -> Take {
    let mut pieces = vec![Piece::Samples(samples(100, 1))];
    for n in 0..steps {
        let at = i64::from(n) * 10 + i64::from(n / 5000) * 500;
        let n = u64::from(n);
        let mut change = |signal, at, value, other| pieces.push(Piece::Change { signal, at, value, other });
        change(0, at, n % 2, 0);
        if n.is_multiple_of(7) {
            change(2, at + 1, n.wrapping_mul(0x9e37_79b9_7f4a_7c15), 0);
        }
        if n.is_multiple_of(11) {
            change(3, at + 2, n % 16, n / 16 % 16);
        }
        if n.is_multiple_of(3) {
            change(1, at + 3, n * 31 % 256, 0);
        }
        if n % 1000 == 999 {
            pieces.push(Piece::SignalLost { signal: 1, at: at + 5 });
        }
        if n % 8 == 7 {
            pieces.push(Piece::Reached(at + 10));
        }
        if n % 5000 == 4999 {
            pieces.push(Piece::ChangesLost(3));
        }
    }
    pieces.push(Piece::Reached(i64::from(steps) * 10 + 80_000));
    Take { channels: 1, period: Micros::new(10), pieces }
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

/// What the run of `recording`, a take of which every track was wanted, holds as it leaves the store.
///
/// Its tracks have the numbers of the file: [SOUND], [NOTES] and [BITS]. The run has numbers of its own.
///
/// # Errors
///
/// The run does not read back.
pub fn recorded(store: &Arc<Store>, recording: &StoredRecording) -> Result<Recorded, String> {
    read_back(store, recording, [SOUND, NOTES, BITS].into_iter().zip(recording.tracks.iter().copied()))
}

/// What the run of `recording` holds of `tracks`, each under the number given with it.
fn read_back(
    store: &Arc<Store>,
    recording: &StoredRecording,
    tracks: impl Iterator<Item = (TrackNum, TrackId)>,
) -> Result<Recorded, String> {
    let tracks: Vec<StoreTrack> = tracks
        .map(|(number, id)| StoreTrack {
            number,
            run: recording.run,
            id,
            first_item: ItemNum::ZERO,
            known_to: None,
        })
        .collect();
    let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).map_err(|error| format!("{error:?}"))?;
    Recorded::of(&mut reader)
}

/// A digest of what the digital signals of `recorded` did.
///
/// It is taken over a line for each stretch of time that is known, for each signal and for each of its levels, in hexadecimal.
/// Why a signal is not known is not in it, as a store keeps fewer reasons than a feed.
///
/// # Errors
///
/// The recording has no digital signals.
pub fn signals_digest(recorded: &Recorded) -> Result<String, String> {
    let track = recorded.tracks.get(&BITS).ok_or("the recording has no digital signals")?;
    let mut hasher = blake3::Hasher::new();
    hash_bank(&mut hasher, &track.bank);
    Ok(hasher.finalize().to_hex().to_string())
}

fn hash_bank(hasher: &mut blake3::Hasher, bank: &RecordedBank) {
    for (from, to) in &bank.known {
        hasher.update(format!("known {} {}\n", from.0, to.0).as_bytes());
    }
    for (signal, steps) in &bank.signals {
        hasher.update(format!("signal {signal}\n").as_bytes());
        for (at, level) in steps {
            let text = level.as_ref().map_or_else(
                |_| "lost".to_owned(),
                |level| {
                    let level = level.levels();
                    format!("{:x?} {:x?}", level.value, level.other.unwrap_or_default())
                },
            );
            hasher.update(format!("{} {text}\n", at.0).as_bytes());
        }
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
        // under the numbers of the run, which are a part of the digest
        let tracks = described.tracks.values().map(|def| (def.number, track_def_id(def)));
        let wanted = tracks.filter(|(_, id)| recording.tracks.contains(id));
        for (number, track) in read_back(store, recording, wanted)?.tracks {
            let rest = (number, &track.items, &track.gaps, &track.flags, track.until, track.len);
            hasher.update(format!("{rest:?}").as_bytes());
            hash_bank(&mut hasher, &track.bank);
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
