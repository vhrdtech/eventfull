//! The contract for calls: what crosses the wire, the list in a shape, a call within its limits, an answer nobody vouches for.

mod answer;
mod called;
mod calls;

use eventfull_call_api::VERSION;
use eventfull_module_api::{ItemTypeOwned, NAME_MAX};

/// The type of items named `path`.
fn item(path: &str) -> ItemTypeOwned {
    ItemTypeOwned { crate_id: "bus_items".into(), path: path.into(), wire: VERSION }
}

/// A name as long as one may be.
fn longest() -> String {
    "n".repeat(NAME_MAX)
}
