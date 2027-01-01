//! A new [Request]: what a view asks for before a frame fills it in.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::FontId;
use eventfull_time::Clock;
use eventfull_view::{IdleMode, Orientation, Spans, Window};

use super::list::{FoldingRef, Request};
use crate::lane::layout::{DecodersRef, LaneFrame};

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
            own_clocks: Vec::new(),
            folded: Vec::new(),
            inspected: Vec::new(),
            menus: Vec::new(),
            hover: None,
            pointed: None,
            turned: [None; 2],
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
            filters: Vec::new(),
        }
    }

    /// What each of its lanes is laid out with.
    pub(super) fn frame(&self) -> LaneFrame<'_> {
        LaneFrame {
            clock: &self.clock,
            end: self.end,
            pixels_per_point: self.pixels_per_point,
            orientation: self.orientation,
            cursor: self.cursor,
            labels: self.labels,
            line_px: self.font.1,
            pointed: self.pointed,
            pointed_beside: &self.pointed_beside,
            decoders: &self.decoders,
            selected: self.selected,
            moved_px: self.moved_px,
            instead: &self.instead,
            clips: &self.clips,
            framed: &self.framed,
            waveforms: &self.waveforms,
        }
    }
}
