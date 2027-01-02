//! The cursor and the replay transport in the widget (API-3, IX-15): the keys, the transport's part of the readout bar
//! (TL-237), and what a frame tells the host.

use egui::Ui;
use eventfull_store::LaneTrack;
use eventfull_time::{Moment, Tick, TickSpan};
use eventfull_view::{CursorBy, EdgesOf, ViewState, WindowError};

use super::Timeline;
use crate::window::transport::{TransportAsk, TransportBar, blocked_why};

/// A click on a lane: where the cursor went and on which track's lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Click {
    /// The tick under the pointer: the cursor is there, or where the layout's snap puts it (TL-156).
    pub tick: Tick,
    /// The exact place (TL-396); [Self::tick] is the tick at or below it.
    pub moment: Moment,
    /// The lane's track, the overlay layer the pointer reads where the lane draws several.
    pub track: Option<LaneTrack>,
}

/// The cursor moved this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorMove {
    /// Where it is now.
    pub to: Option<Tick>,
    /// The exact place of [Self::to] (TL-396).
    pub moment: Option<Moment>,
    /// Who moved it; a click wins over the playhead in the same frame.
    pub by: CursorBy,
}

/// The transport's part of the readout bar in the widget (TL-237): whether the bar shows it, and why the host says
/// nothing can play.
#[derive(Debug)]
pub(super) struct TransportPart {
    /// The bar shows the part.
    shown: bool,
    /// Why nothing can play, as the host says.
    blocked: Option<String>,
}

impl Default for TransportPart {
    fn default() -> Self {
        Self { shown: true, blocked: None }
    }
}

impl TransportPart {
    /// The part of `view` with `run` the run shown, where the bar shows it.
    pub(super) fn bar(&self, view: &ViewState, run: Option<TickSpan>) -> Option<TransportBar> {
        self.shown.then(|| TransportBar::of(view, run, self.blocked.as_deref()))
    }

    /// Why nothing can play in `view` with `run` the run shown, if nothing can.
    pub(super) fn blocked(&self, view: &ViewState, run: Option<TickSpan>) -> Option<String> {
        blocked_why(view, run, self.blocked.as_deref())
    }
}

impl Timeline {
    /// Shows the transport's part at the readout bar's left, or leaves it out (TL-237); shown by default. The part
    /// plays or pauses, stops, loops the selection, sets the speed and shows the playhead's place in the run; a host
    /// that shows the bar's parts in its own bar draws it with [BarParts::transport_ui](crate::window::bar::BarParts::transport_ui).
    pub fn set_transport_bar(&mut self, shown: bool) {
        self.transport.shown = shown;
    }

    /// Whether the readout bar shows the transport's part (TL-237).
    pub fn transport_bar(&self) -> bool {
        self.transport.shown
    }

    /// Says why nothing can play, such as "no sound device: pick one in Settings", or that play can (TL-237). While
    /// nothing can play, the transport's play, loop and speed controls are disabled with the reason in their tooltips,
    /// the keys that start play do nothing, and play pauses.
    pub fn set_play_blocked(&mut self, why: Option<String>) {
        self.transport.blocked = why;
    }

    /// Why the host says nothing can play, if it does (TL-237).
    pub fn play_blocked(&self) -> Option<&str> {
        self.transport.blocked.as_deref()
    }
}

/// What the transport's keys or buttons did in a frame.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Done {
    /// The transport changed.
    pub(super) changed: bool,
    /// Stop put the playhead back.
    pub(super) stopped: bool,
}

impl Done {
    /// What `self` and `other` did.
    pub(super) fn and(self, other: Self) -> Self {
        Self {
            changed: self.changed || other.changed,
            stopped: self.stopped || other.stopped,
        }
    }
}

/// The transport keys of the command table (IX-12), as the host's input map binds them (IX-11), where `keys` the widget
/// takes them: by default Space plays to the end of a recorded stretch or pauses, Shift+Space plays on to the end of the run
/// (TL-359), K pauses, L steps one times faster and J one times slower, past 0 into reverse (IX-22), Shift+J goes one step slower the same way,
/// below real time too (TL-397), Ctrl+L loops the
/// selection or stops the loop (TL-212), Shift+[ and Shift+] jump to the previous and next start or end of a recorded
/// stretch within `run`, with Ctrl too of any one lane's (TL-359); Stop is unbound (TL-237). A text field taking the keyboard keeps them; `keys` none, the widget takes none. While `blocked` says why nothing can play,
/// nothing starts play, and play pauses.
///
/// # Errors
///
/// Stop or a jump could not bring the playhead into view.
pub(super) fn keys(
    ui: &Ui,
    view: &mut ViewState,
    keys: bool,
    (blocked, run): (Option<&str>, Option<TickSpan>),
) -> Result<Done, WindowError> {
    let blocked = blocked.is_some();
    let mut done = Done::default();
    if blocked && view.transport().playing().is_some() {
        view.transport_mut().pause();
        done.changed = true;
    }
    if !keys || ui.ctx().egui_wants_keyboard_input() {
        return Ok(done);
    }
    let pressed = |id| crate::input::pressed(ui, id);
    if pressed("transport.stop") {
        done = done.and(ask(view, Some(TransportAsk::Stop), None)?);
    }
    // before the keys without Shift, which egui takes with it held too
    for (id, does) in [
        ("transport.previous_lane_edge", TransportAsk::BackLane),
        ("transport.next_lane_edge", TransportAsk::NextLane),
        ("transport.previous_edge", TransportAsk::Back),
        ("transport.next_edge", TransportAsk::Next),
    ] {
        if pressed(id) {
            done = done.and(ask(view, Some(does), run)?);
        }
    }
    // what plays is paused already while blocked: both would start
    if pressed("transport.play_pause") && !blocked {
        view.toggle_through();
        done.changed = true;
    }
    if pressed("transport.play_stretch") && !blocked {
        done.changed |= view.toggle_play()?;
    }
    if pressed("transport.loop") && (!blocked || view.transport().is_looping()) {
        done.changed |= view.toggle_loop();
    }
    let t = view.transport_mut();
    // before J, which egui takes with Shift held too
    if pressed("transport.slower") && !blocked {
        done.changed |= t.slower();
    }
    for (id, f, starts) in [
        ("transport.pause", eventfull_view::Transport::pause as fn(&mut eventfull_view::Transport), false),
        ("transport.forward", eventfull_view::Transport::forward, true),
        ("transport.reverse", eventfull_view::Transport::reverse, true),
    ] {
        if pressed(id) && !(blocked && starts) {
            f(t);
            done.changed = true;
        }
    }
    Ok(done)
}

/// Does what the transport's part of the readout bar asked with `run` the run shown (TL-237).
///
/// # Errors
///
/// Stop could not bring the play start into view, or Rewind and the jumps the place they go to.
pub(super) fn ask(view: &mut ViewState, ask: Option<TransportAsk>, run: Option<TickSpan>) -> Result<Done, WindowError> {
    let Some(ask) = ask else { return Ok(Done::default()) };
    Ok(match ask {
        TransportAsk::Pause => {
            view.transport_mut().pause();
            Done { changed: true, stopped: false }
        }
        TransportAsk::Through => {
            view.transport_mut().play_through();
            Done { changed: true, stopped: false }
        }
        TransportAsk::Stop => {
            let before = view.cursor_moment();
            let changed = view.stop()?;
            Done { changed, stopped: view.cursor_moment() != before }
        }
        TransportAsk::Rewind => {
            let Some(run) = run else { return Ok(Done::default()) };
            view.rewind(run.start())?;
            Done { changed: true, stopped: true }
        }
        TransportAsk::Stretch => Done { changed: view.play_stretch()?, stopped: false },
        TransportAsk::Back => jump(view, false, EdgesOf::Together, run)?,
        TransportAsk::Next => jump(view, true, EdgesOf::Together, run)?,
        TransportAsk::BackLane => jump(view, false, EdgesOf::AnyLane, run)?,
        TransportAsk::NextLane => jump(view, true, EdgesOf::AnyLane, run)?,
        TransportAsk::Loop => Done { changed: view.toggle_loop(), stopped: false },
        TransportAsk::Speed(s) => {
            view.transport_mut().play(s);
            Done { changed: true, stopped: false }
        }
    })
}

/// Jumps to the nearest start or end of a recorded stretch, the `later` one or the earlier, of those `of` says (TL-359).
fn jump(view: &mut ViewState, later: bool, of: EdgesOf, run: Option<TickSpan>) -> Result<Done, WindowError> {
    let moved = view.jump_stretch(later, of, run)?;
    Ok(Done { changed: moved, stopped: moved })
}
