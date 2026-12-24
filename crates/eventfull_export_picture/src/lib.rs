//! A view as a PNG or SVG picture (TL-61).

mod png;
mod shapes;
mod svg;

// TODO(TL-61): the format
use ::png as _;
use egui as _;
use eventfull_export_base as _;
