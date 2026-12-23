//! What a track is in a few words, from its definition and its facts: for its lane's head and its overview.

use eventfull_store::TrackFacts;
use eventfull_time::{Clock, Period};
use ww_tape::{ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::amount::sample_rate;
use crate::digits::group_digits;

/// Where a track's items come from in one line, its producer's rows in order (`serial: 0042 · firmware: 0.5.0`); none
/// when it gave none.
pub fn origin_line(facts: &TrackFacts) -> Option<String> {
    let rows: Vec<String> = facts.origin.iter().map(|(name, value)| format!("{name}: {value}")).collect();
    (!rows.is_empty()).then(|| rows.join(" · "))
}

/// What a track carries in a few words, from its definition: `packets`, `keys`, `events`, `series`, `bytes`.
pub fn kind_name(def: &TrackDefOwned) -> &'static str {
    let core = |path: &str| matches!(&def.items, ItemsOwned::ShrinkWrap(t) if is_core(t) && t.path == path);
    match &def.kind {
        TrackKindOwned::Events(_) if core(eventfull_core::PACKET_PATH) => "packets",
        TrackKindOwned::Events(_) if core(eventfull_core::KEY_PATH) => "keys",
        TrackKindOwned::Events(_) => "events",
        // a series with axes beside time: a spectrogram, an image stream
        TrackKindOwned::Series(g) if !g.axes.is_empty() => "grid",
        TrackKindOwned::Series(_) => "series",
        TrackKindOwned::Bytes => "bytes",
        // a kind of a later version of the contract
        TrackKindOwned::Unknown(_) => "track",
    }
}

/// The type of a track's items in a few words: `eventfull_core Packet`, `i16 in samples 1.0.0 at [3]`, `raw bytes`.
pub fn item_type_name(def: &TrackDefOwned) -> String {
    match &def.items {
        ItemsOwned::WireWeaver { api, path, item, .. } => {
            let at: Vec<String> = path.iter().map(|p| p.0.to_string()).collect();
            let v = &api.version;
            let stream = format!("{} {}.{}.{} at [{}]", api.crate_id, v.major.0, v.minor.0, v.patch.0, at.join(", "));
            match item {
                Some(t) => format!("{} in {stream}", type_name(t)),
                None => format!("the stream of {stream}"),
            }
        }
        ItemsOwned::ShrinkWrap(t) => type_name(t),
        ItemsOwned::RawBytes => "raw bytes".to_owned(),
        ItemsOwned::Numbers { element, unit } => match unit {
            Some(u) => format!("{element} as {}", type_name(u)),
            None => element.to_string(),
        },
        ItemsOwned::Foreign(f) => format!("foreign {f:?}"),
        // a kind of a later version of the contract
        ItemsOwned::Unknown(_) => "unknown".to_owned(),
    }
}

/// What a track's data is, for its lane's head.
///
/// A series' rate, channels and element, `48 kS/s · 2 ch · i16`; a grid's rate and cells, `100 S/s · 128 frequency`; the type of an events track's items, `Packet`. The rate is left out
/// without the track's `clock`.
pub fn facts_line(def: &TrackDefOwned, clock: Option<&Clock>) -> String {
    let mut facts = Vec::new();
    if let TrackKindOwned::Series(g) = &def.kind {
        facts.extend(clock.map(|c| sample_rate(c, Period::new(g.period))));
        facts.extend(g.axes.iter().map(|a| format!("{} {}", group_digits(u64::from(a.extent.0)), a.name)));
        if g.axes.is_empty() {
            facts.push(format!("{} ch", g.channels.0));
        }
    }
    let last = |path: &str| path.rsplit("::").next().unwrap_or(path).to_owned();
    match &def.items {
        ItemsOwned::Numbers { element, .. } => facts.push(element.to_string()),
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => facts.push(last(&t.path)),
        ItemsOwned::RawBytes => facts.push("raw bytes".to_owned()),
        _ => {}
    }
    facts.join(" · ")
}

/// Whether `t` is a type of `eventfull_core`, any version.
fn is_core(t: &TypeRefOwned) -> bool {
    t.krate.crate_id == eventfull_core::crate_version().crate_id
}

/// A type as `crate path`.
pub(crate) fn type_name(t: &TypeRefOwned) -> String {
    format!("{} {}", t.krate.crate_id, t.path)
}
