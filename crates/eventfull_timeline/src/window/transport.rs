//! The transport's part of the readout bar (TL-237): play or pause, stop, rewind, loop play of the selection, the play speed
//! and the playhead's place in the run, at the bar's left.
//!
//! [TransportBar] is the part's state of one frame, taken from the view; [BarParts](super::bar::BarParts) carries it
//! to the window's bar or a host's. A control that cannot act now is drawn disabled, its tooltip saying why and what
//! would enable it. What a click asks comes back as a [TransportAsk] in the [BarAsk](super::bar::BarAsk).

use egui::{Painter, Rect, Ui};
use eventfull_time::TickSpan;
use eventfull_view::arrange::{RunPlace, run_place};
use eventfull_view::shape::SelectTool;
use eventfull_view::{PlaySource, Speed, ViewState};
use ve_theme::transport::{KeyText, Playhead, Transport, TransportAsk as Asked, TransportState, TransportWords};

use crate::theme::Theme;

/// What the play button is named for assistive technology while paused.
pub const PLAY_LABEL: &str = "Play";
/// What the play button is named for assistive technology while playing.
pub const PAUSE_LABEL: &str = "Pause";
/// What the stop button is named for assistive technology.
pub const STOP_LABEL: &str = "Stop";
/// What the rewind button is named for assistive technology.
pub const REWIND_LABEL: &str = "Rewind to start";
/// What the loop button is named for assistive technology.
pub const LOOP_LABEL: &str = "Loop the selection";
/// What the speed button is named for assistive technology, before its speed.
pub const SPEED_LABEL: &str = "play speed";
/// What the playhead's place is named for assistive technology, before its text.
pub const POSITION_LABEL: &str = "playhead";

/// The forward speeds the speed menu offers up to the top speed, in times real time; the top speed joins them.
const SPEED_STEPS: [u8; 7] = [1, 2, 4, 8, 16, 32, 64];

/// The transport's part of the readout bar of one frame (TL-237).
#[derive(Debug, Clone, PartialEq)]
pub struct TransportBar {
    /// The speed while playing.
    playing: Option<Speed>,
    /// Whether play loops the selection.
    looping: bool,
    /// The fastest the speed menu offers.
    top: u8,
    /// Why nothing can play now: the host's reason, or the timeline's own.
    blocked: Option<String>,
    /// Why Stop does nothing now.
    stop_why: Option<&'static str>,
    /// Why Rewind does nothing now.
    rewind_why: Option<&'static str>,
    /// Whether the selection has a range to loop.
    has_range: bool,
    /// The playhead's place in the run.
    place: Option<RunPlace>,
}

/// What a click on the transport's part asks of the timeline (TL-237).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportAsk {
    /// Play from the playhead at real time, or pause.
    PlayPause,
    /// Pause and put the playhead back where play began.
    Stop,
    /// Put the playhead at the run's start; play goes on from there.
    Rewind,
    /// Loop the selection's range, or stop the loop.
    Loop,
    /// Play at this speed.
    Speed(Speed),
}

impl TransportBar {
    /// The part of `view` with `run` the run shown; `blocked` is why nothing can play, as the host says
    /// ([Timeline::set_play_blocked](crate::widget::Timeline::set_play_blocked)). Without a host's reason, a view on its
    /// own clock has nothing to play without a run.
    pub fn of(view: &ViewState, run: Option<TickSpan>, blocked: Option<&str>) -> Self {
        let t = view.transport();
        let blocked = blocked_why(view, run, blocked);
        let stop_why = match view.stop_to() {
            _ if t.playing().is_some() => None,
            None => Some("Nothing has played from the playhead yet: Stop puts it back where play began"),
            Some(s) if view.cursor() == Some(s) => Some("The playhead is where play began"),
            Some(_) => None,
        };
        let rewind_why = match run {
            None => Some("No run is shown"),
            Some(r) if view.cursor() == Some(r.start()) => Some("The playhead is at the run's start"),
            Some(_) => None,
        };
        Self {
            playing: t.playing(),
            looping: t.is_looping(),
            top: t.top_speed(),
            blocked,
            stop_why,
            rewind_why,
            has_range: view.selection().range().is_some_and(|s| s.start() < s.end()),
            place: run.and_then(|r| run_place(view, r)),
        }
    }

    /// Why nothing can play now, if nothing can.
    pub fn blocked(&self) -> Option<&str> {
        self.blocked.as_deref()
    }

    /// The width the part takes.
    pub(super) fn width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let state = self.state(painter.ctx());
        widget(&state, theme, 0.0).width(painter)
    }

    /// Paints the part from the left of `bar`, as high as it and within its width, and takes its clicks; returns its right end and what
    /// they asked.
    pub(super) fn show(&self, ui: &Ui, painter: &Painter, theme: &Theme, bar: Rect) -> (f32, Option<TransportAsk>) {
        let state = self.state(ui.ctx());
        let out = widget(&state, theme, bar.height()).room(bar.width()).show_at(ui, painter, bar.min);
        let ask = out.ask.and_then(|ask| match ask {
            Asked::PlayPause => Some(TransportAsk::PlayPause),
            Asked::Stop => Some(TransportAsk::Stop),
            Asked::Rewind => Some(TransportAsk::Rewind),
            Asked::Loop => Some(TransportAsk::Loop),
            Asked::Speed(times) => Speed::new(times).map(TransportAsk::Speed),
            Asked::Record => None,
        });
        (out.response.rect.right(), ask)
    }

    /// The part in the widget's terms, its keys' tooltips with the keyboard's.
    fn state(&self, ctx: &egui::Context) -> TransportState {
        let key = |ids: &[&str]| crate::input::keys_label(ctx, ids).map(|k| format!(" ({k})")).unwrap_or_default();
        let blocked = self.blocked.as_ref().map(|why| format!("Nothing can play: {why}"));
        let playing = self.playing.is_some();
        let play = if playing {
            format!(
                "Pause at the playhead{}; play faster{}, slower and on into backward{}",
                key(&["transport.play_pause", "transport.pause"]),
                key(&["transport.forward"]),
                key(&["transport.reverse"])
            )
        } else {
            format!(
                "Play from the playhead at real time{}, backward{}",
                key(&["transport.play_pause", "transport.forward"]),
                key(&["transport.reverse"])
            )
        };
        let stop = format!("Pause and put the playhead back where play began{}", key(&["transport.stop"]));
        let (looped, loop_why) = if self.looping {
            (format!("Stop the loop and pause{}", key(&["transport.loop"])), None)
        } else {
            let range = crate::input::key_label(ctx, SelectTool::Range.key_id())
                .map(|k| format!(", {k}"))
                .unwrap_or_default();
            let no_range = format!("Nothing to loop: select a time range first, a drag with the range tool{range}");
            let why = blocked.clone().or_else(|| (!self.has_range).then_some(no_range));
            (format!("Play the selected range again and again{}", key(&["transport.loop"])), why)
        };
        let speed = format!(
            "Play speed in times real time, minus backward: pick one to play at it. Play faster{}, slower and on into backward{}",
            key(&["transport.forward"]),
            key(&["transport.reverse"])
        );
        let display_tip = if self.place.is_some() {
            "The playhead's time from the run's start, and the run's length; the cursor field gives its time on the clock"
        } else {
            "No run is shown: the cursor field gives the playhead's time on the clock"
        };
        TransportState {
            record: None,
            playing,
            play: KeyText::new(play).off_because(blocked.clone().filter(|_| !playing)),
            stop: KeyText::new(stop).off_because(self.stop_why),
            rewind: KeyText::new("Put the playhead at the run's start; play goes on from there").off_because(self.rewind_why),
            looping: self.looping,
            loop_key: KeyText::new(looped).off_because(loop_why),
            speed: self.playing.unwrap_or(Speed::FORWARD).times(),
            speeds: self.speeds().into_iter().map(Speed::times).collect(),
            speed_key: KeyText::new(speed).off_because(blocked),
            playhead: self.place.map(|p| Playhead {
                at_s: p.at.get(),
                length_s: p.length.get(),
                live: false,
                loop_range_s: p.looped.map(|(a, b)| (a.get(), b.get())),
            }),
            display_tip: display_tip.to_owned(),
        }
    }

    /// The speeds the menu offers: forward up to the top speed, then backward.
    fn speeds(&self) -> Vec<Speed> {
        let mut steps: Vec<u8> = SPEED_STEPS.iter().copied().filter(|&s| s < self.top).collect();
        steps.push(self.top);
        let forward = steps.iter().filter_map(|&s| i8::try_from(s).ok().and_then(Speed::new));
        let backward = steps.iter().filter_map(|&s| i8::try_from(s).ok().and_then(|s| Speed::new(-s)));
        forward.chain(backward).collect()
    }
}

/// Why nothing can play in `view` with `run` the run shown: `host`'s reason, or without one, on the view's own clock,
/// that no run is shown.
pub(crate) fn blocked_why(view: &ViewState, run: Option<TickSpan>, host: Option<&str>) -> Option<String> {
    let own = view.transport().source() == PlaySource::Own && run.is_none();
    host.map(str::to_owned).or_else(|| own.then(|| "no run is shown".to_owned()))
}

/// The widget showing `state` in a bar `height` high.
fn widget<'a>(state: &'a TransportState, theme: &Theme, height: f32) -> Transport<'a> {
    let words = TransportWords {
        play: PLAY_LABEL.to_owned(),
        pause: PAUSE_LABEL.to_owned(),
        stop: STOP_LABEL.to_owned(),
        rewind: REWIND_LABEL.to_owned(),
        looping: LOOP_LABEL.to_owned(),
        speed: SPEED_LABEL.to_owned(),
        playhead: POSITION_LABEL.to_owned(),
        empty: "no run".to_owned(),
        ..TransportWords::default()
    };
    Transport::new("eventfull-transport", state)
        .height(height)
        .look(theme.segment_look(), theme.transport_colors())
        .words(words)
}
