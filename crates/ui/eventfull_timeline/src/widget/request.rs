//! A new [Request]: what a view asks for before a frame fills it in.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::FontId;
use eventfull_time::Clock;
use eventfull_view::{IdleMode, Orientation, Spans, Window};

use super::list::{FoldingRef, Request};
use crate::lane::layout::DecodersRef;

impl Request {
    /// No lanes yet, `window` on `clock` with the idle stretches `folding` folded as `idle` says, time across.
    pub(super) fn new(clock: Clock, window: Window, (folding, idle): (Arc<Spans>, IdleMode)) -> Self {
        Self {
            clock,
            window,
            idle: (FoldingRef(folding), idle),
            origin: None,
            end: None,
            to_now: false,
            edges: Vec::new(),
            along_px: 0.0,
            pixels_per_point: 1.0,
            orientation: Orientation::Horizontal,
            cursor: None,
            labels: true,
            font: (FontId::default(), 0.0),
            lanes: Vec::new(),
            folded: Vec::new(),
            inspected: Vec::new(),
            hover: None,
            pointed: None,
            pointed_beside: Vec::new(),
            decoders: DecodersRef::default(),
            answered: 0,
            selected: None,
            jump: None,
            empty: None,
            convert: None,
            spans: Vec::new(),
            snap: None,
            clips: Vec::new(),
            framed: Vec::new(),
            waveforms: BTreeMap::new(),
            moved_px: 0.0,
            instead: Vec::new(),
            computed: Vec::new(),
        }
    }
}
