#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

#[cfg(not(target_family = "wasm"))]
mod caller;
mod click;
#[cfg(not(target_family = "wasm"))]
mod failed;
mod off;
mod ready;

#[cfg(not(target_family = "wasm"))]
pub use caller::Caller;
pub use click::{fits, selection};
#[cfg(not(target_family = "wasm"))]
pub use failed::{CallFailed, taken};
pub use off::CallOff;
pub use ready::{Agreed, Asks, PersonsYes, Ready};
