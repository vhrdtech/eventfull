//! What a module says about itself, wherever it runs.

use eventfull_module_api::{Shape, ShapeOwned};
use eventfull_module_host::GroupModel;
use wire_weaver::shrink_wrap::prelude::*;

/// Checks that an app accepts `shape`, and can read the model of every settings group in it.
///
/// # Panics
///
/// When it can't, with the reason.
pub fn check_shape(shape: &ShapeOwned) {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    Shape::read(&bytes).unwrap_or_else(|e| panic!("a shape no app accepts: {e}"));
    for group in &shape.groups {
        GroupModel::read(group).unwrap_or_else(|e| panic!("the settings group {}: {e}: {e:?}", group.id));
    }
}
