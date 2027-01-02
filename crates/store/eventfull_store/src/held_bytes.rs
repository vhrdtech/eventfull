//! About how many bytes lists take on the heap: what bounds the opened runs a store keeps ([crate::KeptRuns]).
//!
//! A list counts its allocation, a map the nodes its entries fill when two thirds full, a text its bytes. The allocator's own
//! rounding is left out. Each type with private lists counts itself, beside its fields; what other owners share with a
//! run (the project file's index, the chunk cache, the bytes of a run held in memory) no run counts, or each its part
//! ([of_part]).

use std::collections::BTreeMap;
use std::mem::size_of;
use std::sync::Arc;

use eventfull_core::{RunRecordOwned, TrackIdentityOwned};
use ww_tape::{DimensionOwned, ItemsOwned, TrackDefOwned, TypeRefOwned, TypedItemOwned};

/// Entries a full node of a map holds.
const NODE: usize = 11;
/// Entries a map's nodes hold on average, of those with more than one node.
const NODE_MEAN: usize = 7;
/// What the counts of a shared value take beside it.
pub(crate) const COUNTS: usize = 2 * size_of::<usize>();

/// The allocation of `list`.
pub(crate) fn of_list<T>(list: &Vec<T>) -> usize {
    list.capacity() * size_of::<T>()
}

/// The nodes of a map of `len` entries of `entry` bytes each.
pub(crate) fn of_nodes(len: usize, entry: usize) -> usize {
    let nodes = match len {
        0 => 0,
        1..=NODE => 1,
        _ => len.div_ceil(NODE_MEAN),
    };
    nodes * (NODE * entry + COUNTS)
}

/// The nodes of `map`, without what its entries hold.
pub(crate) fn of_map<K, V>(map: &BTreeMap<K, V>) -> usize {
    of_nodes(map.len(), size_of::<(K, V)>())
}

/// The nodes of `map` and what `of` says each value holds.
pub(crate) fn of_map_with<K, V>(map: &BTreeMap<K, V>, of: impl Fn(&V) -> usize) -> usize {
    of_map(map) + map.values().map(of).sum::<usize>()
}

/// A shared value that itself holds `bytes`.
pub(crate) const fn shared<T>(bytes: usize) -> usize {
    size_of::<T>() + COUNTS + bytes
}

/// One owner's part of the list `list`, whose owners share it.
pub(crate) fn of_part<T>(list: &Arc<[T]>) -> usize {
    size_of_val(&**list) / Arc::strong_count(list)
}

/// The names and values of `dimensions`.
fn of_dimensions(dimensions: &[DimensionOwned]) -> usize {
    dimensions.iter().map(|d| size_of::<DimensionOwned>() + d.name.len() + d.value.len()).sum()
}

fn of_type(ty: &TypeRefOwned) -> usize {
    ty.bundle.len() + ty.krate.crate_id.len() + ty.path.len()
}

/// What the typed item `item` holds.
pub(crate) fn of_item(item: &TypedItemOwned) -> usize {
    of_type(&item.ty) + item.value.len()
}

/// What track definition `def` holds.
pub(crate) fn of_track(def: &TrackDefOwned) -> usize {
    let items = match &def.items {
        ItemsOwned::WireWeaver { api, bundle, path, keys, item, .. } => {
            let lists = bundle.len() + size_of_val(path.as_slice()) + size_of_val(keys.as_slice());
            api.crate_id.len() + lists + item.as_ref().map_or(0, of_type)
        }
        _ => 0,
    };
    of_dimensions(&def.dimensions) + def.label.len() + items
}

fn of_identity(identity: &TrackIdentityOwned) -> usize {
    of_dimensions(&identity.dimensions)
}

/// What run record `record` holds.
pub(crate) fn of_record(record: &RunRecordOwned) -> usize {
    let items = record.settings.iter().chain(&record.application).map(of_item).sum::<usize>();
    let inputs = record.inputs.iter().map(|i| {
        let tracks = i.tracks.iter().map(|t| of_identity(&t.identity)).sum::<usize>();
        of_list(&i.tracks) + tracks
    });
    record.producer.id.len()
        + record.producer.version.crate_id.len()
        + record.producer.git_sha.len()
        + items
        + of_list(&record.inputs)
        + inputs.sum::<usize>()
        + of_list(&record.aliases)
        + of_list(&record.covers_parts)
}

/// What the lists in shared segments `segments` hold.
pub(crate) fn of_segments<T>(segments: &Vec<Arc<Vec<T>>>) -> usize {
    of_list(segments) + segments.iter().map(|s| shared::<Vec<T>>(of_list(s))).sum::<usize>()
}
