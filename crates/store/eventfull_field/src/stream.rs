//! The type of the items of a stream or a property told by its path in its API's bundle, for a track that names no
//! item type.

use eventfull_core::reads_wire;
use shrink_wrap::UNib32;
use ww_self::{ApiBundleOwned, ApiItemKindOwned, TypeOwned, keys};
use ww_tape::{FullVersionOwned, WireVersion};

use crate::StoredAt;

/// A stream or a property of an API as its bundle defines it.
#[derive(Debug, Clone, Copy)]
pub struct StreamItem<'b> {
    /// Its name.
    pub name: &'b str,
    /// The type of its items: a property's are its values.
    pub ty: &'b TypeOwned,
}

/// The stream or property at `path` (item ids and array indices, as a track's) in `bundle`, the bundle its track names.
///
/// None where the bundle holds neither there: a path through a mount slot leaves the API.
pub fn stream_item<'b>(bundle: &'b ApiBundleOwned, path: &[UNib32]) -> Option<StreamItem<'b>> {
    let mut level = &bundle.root;
    let mut rest = path;
    loop {
        let (id, after) = rest.split_first()?;
        let item = level.items.iter().find(|item| item.id == *id)?;
        rest = if item.is_array() { after.split_first()?.1 } else { after };
        let (name, ty) = match (&item.kind, rest) {
            (
                ApiItemKindOwned::Stream { ty, .. }
                | ApiItemKindOwned::StreamFn { ty, .. }
                | ApiItemKindOwned::FlowSink { ty, .. }
                | ApiItemKindOwned::Property { ty, .. },
                [],
            ) => (&item.ident, ty),
            (ApiItemKindOwned::Keys { event_ty, .. }, [UNib32(keys::KEYS)]) => (&item.ident, event_ty),
            _ => {
                level = item.get_as_level(bundle).ok()?;
                continue;
            }
        };
        return Some(StreamItem { name, ty });
    }
}

/// [stream_item] in `known`, a bundle of the crate of `api` that its track does not name, and the [StoredAt] that
/// tells which fields of an item the file holds.
///
/// None too where the wire version of `known` does not read `wire`, the file's ([reads_wire]): a stream's id and type
/// hold only within a wire line.
pub fn known_stream<'b>(
    known: &'b ApiBundleOwned,
    (api, wire): (&FullVersionOwned, Option<WireVersion>),
    path: &[UNib32],
) -> Option<(StreamItem<'b>, StoredAt)> {
    known.crate_version(0).ok().filter(|k| known.root.crate_idx.0 == 0 && k.crate_id == api.crate_id)?;
    let reads = known.crate_wire(0).filter(|&w| reads_wire(w, wire))?;
    Some((stream_item(known, path)?, StoredAt::new(wire?, reads)))
}
