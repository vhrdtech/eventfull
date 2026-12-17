//! The cursor and the replay transport in the widget (API-3, IX-15): the keys, and what a frame tells the host.

use egui::Ui;
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_view::{CursorBy, ViewState};

/// A click on a lane: where the cursor went and on which track's lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Click {
    /// The tick under the pointer: the cursor is there, or where the layout's snap puts it (TL-156).
    pub tick: Tick,
    /// The lane's track, the overlay layer the pointer reads where the lane draws several.
    pub track: Option<LaneTrack>,
}

/// The cursor moved this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorMove {
    /// Where it is now.
    pub to: Option<Tick>,
    /// Who moved it; a click wins over the playhead in the same frame.
    pub by: CursorBy,
}

/// The transport keys of the command table (IX-12), as the host's input map binds them (IX-11): by default Space plays
/// or pauses, K pauses, L steps one times faster and J one times slower, past 0 into reverse (IX-22), Ctrl+L loops the
/// selection or stops the loop (TL-212). True when one changed the transport. A text field taking the keyboard keeps
/// them.
pub(super) fn keys(ui: &Ui, view: &mut ViewState) -> bool {
    if ui.ctx().egui_wants_keyboard_input() {
        return false;
    }
    let mut any = false;
    if crate::input::pressed(ui, "transport.loop") {
        any |= view.toggle_loop();
    }
    let t = view.transport_mut();
    for (id, f) in [
        ("transport.play_pause", eventfull_view::Transport::play_pause as fn(&mut eventfull_view::Transport)),
        ("transport.pause", eventfull_view::Transport::pause),
        ("transport.forward", eventfull_view::Transport::forward),
        ("transport.reverse", eventfull_view::Transport::reverse),
    ] {
        if crate::input::pressed(ui, id) {
            f(t);
            any = true;
        }
    }
    any
}
