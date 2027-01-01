//! The egui painters of eventfull's timeline: the ruler, the event, series and packet lanes' texts, the debug overlay, text
//! cuts and the [theme], the [window]'s chrome over an arrangement with time across or down, and the [widget] over a
//! store. Lane bodies are drawn on the GPU by a [surface] provider (`eventfull_gpu`). The [xy] view draws a path in the
//! plane beside the timeline, linked to it (TL-150). [icons] draws an icon lane's renderers with egui's painter (TL-162), [pictures] a picture lane's marks (TL-38). A host picks the wheel's mapping for all of them in [input]
//! (IX-23). A [trace_panel] shows the app's own trace beside its data (TL-382).

pub mod active;
mod away;
pub mod card;
pub mod comment_panel;
pub mod cut;
pub mod events;
pub mod filter;
pub mod frame;
mod group_card;
pub mod head;
pub mod heatmap;
pub mod histogram;
pub mod holes;
pub mod icons;
pub mod input;
mod inspector;
pub mod kept;
pub mod lane;
pub mod lane_view;
pub mod logic;
pub mod marks;
pub mod models;
pub mod overlay;
pub mod packets;
mod pair_card;
pub mod phosphor;
pub mod pictures;
pub mod ruler;
mod scale_texts;
pub mod series;
pub mod signals;
pub mod small;
pub mod surface;
mod tape;
pub mod theme;
pub mod trace_panel;
pub mod unrecorded;
mod wake;
pub mod widget;
pub mod window;
pub mod xy;
mod zero;

/// What a host draws goes to a window on another thread (TL-362).
const _: () = {
    const fn sendable<T: Send>() {}
    sendable::<widget::Timeline>();
    sendable::<trace_panel::TracePanel>();
    sendable::<xy::XyView>();
    sendable::<histogram::HistogramView>();
};
