//! The steps on made curves with known answers, against scipy and pybaselines, and by properties.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
#![expect(clippy::unwrap_used, reason = "tests unwrap what they set up; a refusal is a failed test")]

mod baseline;
mod combine;
mod curve;
mod find;
mod fit;
mod known;
mod made;
mod reference;
mod ripple;
mod scale;
mod smooth;
mod spikes;
mod turns;
