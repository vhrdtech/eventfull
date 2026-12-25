//! A project with three paths, a file put in three parts among them, one change of them undone, closed and opened again.

use std::path::Path;

use eventfull_core::{
    BlobRef, EntryRef, PathBlobOwned, PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned, RemovePathOwned, TypedItemOwned,
};
use eventfull_store::{Store, StoreOptions};

use crate::common::project_path;

pub const FILE: &str = "files/bench/sweep.csv";
pub const TABLE: &str = "data/bench/gain";
pub const SETTING: &str = "settings/plot";

/// The parts of the file at [FILE].
pub const PARTS: [&[u8]; 3] = [b"frequency,gain\n", b"10,0.5\n", b"20,0.25\n"];

/// The project of the module docs.
pub struct WithPaths {
    pub store: Store,
    pub blob: BlobRef,
    /// The entry that put the three paths
    pub put: EntryRef,
    /// The undo of the entry after it, which changed [SETTING] and removed [TABLE]
    pub undo: EntryRef,
}

pub fn open(path: &Path) -> Store {
    Store::open(path, StoreOptions::deterministic()).expect("open")
}

/// A typed value told apart by `n`.
pub fn value(n: u8) -> PathValueOwned {
    let typed = TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![n] };
    PathValueOwned {
        content: PathContentOwned::Typed(typed),
        runs: Vec::new(),
        blobs: Vec::new(),
    }
}

pub fn file(blob: BlobRef) -> PathValueOwned {
    let content = PathContentOwned::Blob(PathBlobOwned { blob, media_type: Some("text/csv".into()) });
    PathValueOwned { content, runs: Vec::new(), blobs: Vec::new() }
}

pub fn put(path: &str, value: PathValueOwned) -> PathEditOwned {
    PathEditOwned::Put(PutPathOwned { path: path.into(), value, moved_from: None })
}

pub fn remove(path: &str) -> PathEditOwned {
    PathEditOwned::Remove(RemovePathOwned { path: path.into() })
}

/// `value` moved from `from` to `to`: the two edits of it.
pub fn moved(from: &str, to: &str, value: PathValueOwned) -> [PathEditOwned; 2] {
    let put = PutPathOwned { path: to.into(), value, moved_from: Some(from.into()) };
    [PathEditOwned::Put(put), remove(from)]
}

/// `bytes` stored in one part.
pub fn stored(store: &Store, bytes: &[u8]) -> BlobRef {
    let mut writer = store.blob_writer();
    writer.write(bytes).expect("a part");
    writer.finish().expect("stored")
}

/// The bytes of `blob`, read in parts.
pub fn read(store: &Store, blob: &BlobRef) -> Vec<u8> {
    let mut reader = store.blob_reader(blob).expect("the bytes");
    let mut bytes = Vec::new();
    while let Some(part) = reader.next_part().expect("a part") {
        bytes.extend_from_slice(part);
    }
    bytes
}

/// The project of the module docs, in folder `root`.
pub fn with_paths(root: &Path) -> WithPaths {
    let path = project_path(root);
    let store = open(&path);
    let mut writer = store.blob_writer();
    for part in PARTS {
        writer.write(part).expect("a part");
    }
    let blob = writer.finish().expect("stored");
    let put_all = vec![put(FILE, file(blob)), put(TABLE, value(1)), put(SETTING, value(2))];
    let entry = store.edit_paths(put_all).expect("put");
    store.edit_paths(vec![put(SETTING, value(3)), remove(TABLE)]).expect("changed");
    let undo = store.undo().expect("undone");
    drop(store);
    WithPaths { store: open(&path), blob, put: entry, undo }
}
