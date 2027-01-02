//! The transport's part of the readout bar, at its left (TL-237).
//!
//! Play to the end of a recorded stretch or pause, play on to the end of the run, stop, the jumps between their starts and ends (TL-359), loop
//! play of the selection, the play speed and the playhead's place in the run.
//!
//! [TransportBar] is the part's state of one frame, taken from the view; [BarParts](super::bar::BarParts) carries it
//! to the window's bar or a host's. A control that cannot act now is drawn disabled, its tooltip saying why and what
//! would enable it. What a click asks comes back as a [TransportAsk] in the [BarAsk](super::bar::BarAsk).

use egui::{Painter, Rect, Role, Sense, Ui, WidgetInfo, pos2};
use eventfull_store::Missed;
use eventfull_time::{AxisAnchor, Ratio64, TickSpan};
use eventfull_view::arrange::{RunPlace, run_place};
use eventfull_view::shape::SelectTool;
use eventfull_view::{EdgesOf, PlaySource, SlowPlay, Speed, ViewState};
use ve_theme::transport::{
    JumpKey, KeyText, Playhead, SpeedEntry, SpeedList, Transport, TransportAsk as Asked, TransportState, TransportWords, player_clock,
};

use crate::theme::Theme;

/// What the first play button is named for assistive technology while paused: it plays to the end of a recorded stretch
/// (TL-359).
pub const PLAY_LABEL: &str = "Play";
/// What the first play button is named for assistive technology while anything plays.
pub const PAUSE_LABEL: &str = "Pause";
/// What the stop button is named for assistive technology.
pub const STOP_LABEL: &str = "Stop";
/// What the second play button, which plays on to the end of the run, is named for assistive technology (TL-359).
pub const THROUGH_LABEL: &str = "Play to the end of the run";
/// What the button that jumps back to a start or end is named for assistive technology (TL-359).
pub const BACK_LABEL: &str = "Back to a recording's start or end";
/// What the button that jumps on to a start or end is named for assistive technology (TL-359).
pub const NEXT_LABEL: &str = "Forward to a recording's start or end";
/// What the loop button is named for assistive technology.
pub const LOOP_LABEL: &str = "Loop the selection";
/// What the speed button is named for assistive technology, before its speed.
pub const SPEED_LABEL: &str = "play speed";
/// What the playhead's place is named for assistive technology, before its text.
pub const POSITION_LABEL: &str = "playhead";

/// What the first play button does while paused.
const STRETCH_TEXT: &str = "Plays the recording under the playhead, or the next one, and pauses at the end of the recording. It goes by the lanes selected, else by all shown.";
/// What the second play button does while it does not play all the way.
const THROUGH_TEXT: &str = "Plays on through the gaps to the end of the run.";
/// What a click on the jump back does.
const BACK_TEXT: &str = "back to where recording starts or ends on all lanes.";
/// What a click on the jump on does.
const NEXT_TEXT: &str = "on to where recording starts or ends on all lanes.";
/// What a click with Shift on either jump does.
const LANE_TEXT: &str = "to the nearest start or end on any one lane.";
/// Why a click with Shift goes nowhere, where another click does.
const NO_LANE_TEXT: &str = "no lane starts or ends there.";

/// The room before and after the words of what the player waits for.
const WAITING_GAP_PX: f32 = 8.0;

/// The forward speeds the speed menu offers up to the top speed, in times real time; the top speed joins them.
const SPEED_STEPS: [u8; 7] = [1, 2, 4, 8, 16, 32, 64];
/// The speeds below real time the speed menu offers, as how many times slower each is (TL-397): the key's ladder has two more
/// in each decade.
const SLOW_STEPS: [u64; 11] = [
    2,
    5,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
];
/// The speed menu's entry that goes one step slower (TL-397).
pub const SLOWER_LABEL: &str = "Slower";
/// Why there is no slower speed.
const SLOWEST_TEXT: &str = "1 ns of data per second is the slowest.";
/// Why a player has no speed below real time.
const REFUSED_TEXT: &str = "what plays here plays no slower than real time.";
/// What a player without sound below real time does.
const SILENT_TEXT: &str = " Below real time the picture plays without sound.";

/// The transport's part of the readout bar of one frame (TL-237).
#[derive(Debug, Clone, PartialEq)]
pub struct TransportBar {
    /// The speed while playing.
    playing: Option<Speed>,
    /// What the source of time does below real time.
    slow: SlowPlay,
    /// The speed one step slower; none at the slowest and where a slower one is refused.
    slower: Option<Speed>,
    /// Whether play loops the selection.
    looping: bool,
    /// The fastest the speed menu offers.
    top: u8,
    /// Why nothing can play now: the host's reason, or the timeline's own.
    blocked: Option<String>,
    /// Why Stop does nothing now.
    stop_why: Option<&'static str>,
    /// Where Stop puts the playhead back, written as the bar writes the playhead's place, "0:03.300"; none before any
    /// play or without a run.
    stop_to: Option<String>,
    /// Whether it plays on to the end of the run.
    through: bool,
    /// Why play to the end of a stretch does nothing now.
    stretch_why: Option<&'static str>,
    /// Why the jump back does nothing now.
    back_why: Option<&'static str>,
    /// Why the jump on does nothing now.
    next_why: Option<&'static str>,
    /// Whether the jump back finds a start or end of any one lane.
    back_lane: bool,
    /// Whether the jump on finds one.
    next_lane: bool,
    /// Whether the run's start is another place than the playhead's.
    rewinds: bool,
    /// Whether the selection has a range to loop.
    has_range: bool,
    /// The playhead's place in the run.
    place: Option<RunPlace>,
    /// What the host's player waits for (TL-379).
    waiting: Option<Missed>,
}

/// What a click on the transport's part asks of the timeline (TL-237).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportAsk {
    /// Play to the end of the recorded stretch under the playhead, or of the next one (TL-359).
    Stretch,
    /// Play on over the gaps to the end of the run, also from a play to a stretch's end (TL-359).
    Through,
    /// Pause.
    Pause,
    /// Pause and put the playhead back where play began.
    Stop,
    /// Put the playhead at the start or end of a recorded stretch before it (TL-359).
    Back,
    /// Put the playhead at the start or end of a recorded stretch after it (TL-359).
    Next,
    /// Put the playhead at the start or end of any one lane's recording before it (TL-359).
    BackLane,
    /// Put the playhead at the start or end of any one lane's recording after it (TL-359).
    NextLane,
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
            None => Some("nothing has played from here yet. Play first: Stop goes back to where play began."),
            Some(_) if view.cursor_moment() == view.stop_to_moment() => Some("the playhead is where the last play began."),
            Some(_) => None,
        };
        let none = view
            .stretches()
            .is_empty()
            .then_some("nothing is recorded on the lanes selected, or on those shown while none is.");
        let edge = |later, why| {
            if view.stretch_edge(later, EdgesOf::Together, run).is_some() {
                None
            } else {
                none.or(Some(why))
            }
        };
        let lane = |later| view.stretch_edge(later, EdgesOf::AnyLane, run).is_some();
        let from_start = |run: TickSpan, t| AxisAnchor::new(view.clock().key(), run.start()).offset_of(view.clock(), t);
        let stop_to = run.zip(view.stop_to()).and_then(|(r, t)| from_start(r, t)).map(|s| player_clock(s.get()));
        Self {
            playing: t.playing(),
            slow: t.slow_play(),
            slower: t.next_slower(),
            looping: t.is_looping(),
            top: t.top_speed(),
            blocked,
            stop_why,
            stop_to,
            through: t.plays_through(),
            stretch_why: none,
            back_why: edge(false, "nothing starts or ends before the playhead."),
            next_why: edge(true, "nothing starts or ends after the playhead."),
            back_lane: lane(false),
            next_lane: lane(true),
            rewinds: run.is_some_and(|r| view.stands_off(r.start())),
            has_range: view.selection().range().is_some_and(|s| s.start() < s.end()),
            place: run.and_then(|r| run_place(view, r)),
            waiting: t.waiting(),
        }
    }

    /// Why nothing can play now, if nothing can.
    pub fn blocked(&self) -> Option<&str> {
        self.blocked.as_deref()
    }

    /// The width the part takes.
    pub(super) fn width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let (state, speeds) = (self.state(painter.ctx()), self.speed_list(painter.ctx()).0);
        widget((&state, &speeds), theme, 0.0).width(painter) + self.waiting_width(painter, theme)
    }

    /// What the host's player waits for, in words; none while it has what it needs (TL-379).
    pub fn waiting(&self) -> Option<&'static str> {
        self.waiting.map(eventfull_view::away::player_words)
    }

    /// The width the words of [Self::waiting] take after the keys, 0 for none.
    fn waiting_width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let Some(words) = self.waiting() else { return 0.0 };
        let text = painter.layout_no_wrap(words.to_owned(), theme.ui_font(), theme.colors.ink2);
        text.size().x + 2.0 * WAITING_GAP_PX
    }

    /// Paints the words of [Self::waiting] from `left` on in `bar`; where they end.
    fn show_waiting(&self, ui: &Ui, painter: &Painter, theme: &Theme, (bar, left): (Rect, f32)) -> f32 {
        let Some(words) = self.waiting() else { return left };
        let text = painter.layout_no_wrap(words.to_owned(), theme.ui_font(), theme.colors.ink2);
        let size = text.size();
        let at = pos2(left + WAITING_GAP_PX, bar.center().y - size.y / 2.0);
        painter.galley(at, text, theme.colors.ink2);
        let label = ui.interact(Rect::from_min_size(at, size), ui.scope_id().with("eventfull-transport-waiting"), Sense::hover());
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
        at.x + size.x + WAITING_GAP_PX
    }

    /// Paints the part from the left of `bar`, as high as it and within its width, and takes its clicks; returns its right end and what
    /// they asked.
    pub(super) fn show(&self, ui: &Ui, painter: &Painter, theme: &Theme, bar: Rect) -> (f32, Option<TransportAsk>) {
        let (state, (speeds, picks)) = (self.state(ui.ctx()), self.speed_list(ui.ctx()));
        let room = (bar.width() - self.waiting_width(painter, theme)).max(0.0);
        let out = widget((&state, &speeds), theme, bar.height()).room(room).show_at(ui, painter, bar.min);
        let speed = out.speed_entry.and_then(|i| picks.get(i).copied().flatten()).map(TransportAsk::Speed);
        let asked = out.ask.and_then(|ask| match ask {
            Asked::Stop => Some(TransportAsk::Stop),
            Asked::Stretch => Some(TransportAsk::Stretch),
            Asked::Through => Some(TransportAsk::Through),
            Asked::Pause => Some(TransportAsk::Pause),
            Asked::Back => Some(TransportAsk::Back),
            Asked::Next => Some(TransportAsk::Next),
            Asked::BackFine => Some(TransportAsk::BackLane),
            Asked::NextFine => Some(TransportAsk::NextLane),
            Asked::Rewind => Some(TransportAsk::Rewind),
            Asked::Loop => Some(TransportAsk::Loop),
            // the speeds are given as a list of their own
            Asked::Speed(_) | Asked::Record => None,
        });
        let ask = speed.or(asked);
        let right = self.show_waiting(ui, painter, theme, (bar, out.response.rect.right()));
        (right, ask)
    }

    /// The part in the widget's terms: what a click on each key does now with the keyboard's keys, or why it is off.
    fn state(&self, ctx: &egui::Context) -> TransportState {
        let keys = |ids: &[&str]| crate::input::keys_label(ctx, ids).unwrap_or_default();
        // a key of another action than the click's: a sentence of its own, none while it is unbound
        let also = |does: &str, id: &str| {
            let key = crate::input::key_label(ctx, id);
            key.map(|k| format!(" {does}: {k}.")).unwrap_or_default()
        };
        let blocked = self.blocked.as_ref().map(|why| format!("nothing can play: {why}"));
        let playing = self.playing.is_some();
        let change = format!("{}{}", also("Faster", "transport.forward"), also("Slower, then backward", "transport.reverse"));
        let play = if playing {
            KeyText::new(format!("Pauses at the playhead.{change}")).key(keys(&["transport.play_stretch", "transport.pause"]))
        } else {
            KeyText::new(STRETCH_TEXT)
                .key(keys(&["transport.play_stretch"]))
                .off_because(blocked.clone().or_else(|| self.stretch_why.map(str::to_owned)))
        };
        let through = if self.through {
            KeyText::new("Pauses at the playhead.").key(keys(&["transport.play_pause", "transport.pause"]))
        } else if playing {
            KeyText::new(THROUGH_TEXT).key(keys(&["transport.play_pause"]))
        } else {
            let backward = also("Backward", "transport.reverse");
            KeyText::new(format!("{THROUGH_TEXT}{backward}"))
                .key(keys(&["transport.play_pause", "transport.forward"]))
                .off_because(blocked.clone())
        };
        let (looped, loop_why) = if self.looping {
            ("Stops the loop and pauses.", None)
        } else {
            let key = crate::input::key_label(ctx, SelectTool::Range.key_id())
                .map(|k| format!(" ({k})"))
                .unwrap_or_default();
            let no_range = format!("no stretch of time is selected. Drag over the lanes with the time range tool{key}.");
            let why = blocked.clone().or_else(|| (!self.has_range).then_some(no_range));
            ("Plays the selected range again and again.", why)
        };
        let slower = also("One step slower, below real time too", "transport.slower");
        let silent = if self.slow == SlowPlay::Silent { SILENT_TEXT } else { "" };
        let speed = format!("Plays at the speed picked, in times real time; minus is backward.{change}{slower}{silent}");
        let by_lane = |goes: bool, id: &str| KeyText::new(LANE_TEXT).key(keys(&[id])).off_because((!goes).then_some(NO_LANE_TEXT));
        let rewind = KeyText::new("to the run's start.").off_because((!self.rewinds).then_some("the playhead is at the run's start."));
        let display_tip = if self.place.is_some() {
            "The playhead's time from the run's start, and the run's length; the cursor field gives its time on the clock"
        } else {
            "No run is shown: the cursor field gives the playhead's time on the clock"
        };
        TransportState {
            record: None,
            playing,
            play,
            stop: KeyText::new(self.stop_text()).key(keys(&["transport.stop"])).off_because(self.stop_why),
            through: self.through,
            through_key: through,
            back: JumpKey::new(
                KeyText::new(BACK_TEXT).key(keys(&["transport.previous_edge"])).off_because(self.back_why),
                by_lane(self.back_lane, "transport.previous_lane_edge"),
            )
            .command(rewind),
            next: JumpKey::new(
                KeyText::new(NEXT_TEXT).key(keys(&["transport.next_edge"])).off_because(self.next_why),
                by_lane(self.next_lane, "transport.next_lane_edge"),
            ),
            looping: self.looping,
            loop_key: KeyText::new(looped).key(keys(&["transport.loop"])).off_because(loop_why),
            // shown by [Self::speed_list]
            speed: 1,
            speeds: Vec::new(),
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

    /// What Stop does now, and the place it goes back to.
    fn stop_text(&self) -> String {
        let does = if self.playing.is_some() {
            "Pauses and goes back"
        } else {
            "Goes back"
        };
        match &self.stop_to {
            Some(at) => format!("{does} to {at}, where the last play began."),
            None => format!("{does} to where the last play began."),
        }
    }

    /// The speed key and its menu: the whole speeds, those below real time, and one step slower; what each plays at.
    fn speed_list(&self, ctx: &egui::Context) -> (SpeedList, Vec<Option<Speed>>) {
        let now = self.playing.unwrap_or(Speed::FORWARD);
        let refused = (self.slow == SlowPlay::Refused).then_some(REFUSED_TEXT);
        let entry = |speed: Speed, group, off: Option<&str>| {
            let words = KeyText::default().off_because(off);
            (SpeedEntry { text: speed.to_string(), picked: speed == now, group, words }, Some(speed))
        };
        let whole = self.speeds();
        let (backward, forward): (Vec<Speed>, Vec<Speed>) = whole.into_iter().partition(|s| s.is_reverse());
        let slow = || SLOW_STEPS.iter().filter_map(|&times| Speed::of(Ratio64::new(1, times)?, false).ok());
        // as wide at every slow speed, and no wider than before at a whole one
        let slow_room = slow().filter(|_| now.whole().is_none());
        let room_for = forward.iter().chain(&backward).copied().chain(slow_room).map(|s| s.to_string()).collect();
        let why = if now.slower().is_none() { SLOWEST_TEXT } else { REFUSED_TEXT };
        let words =
            KeyText::new("One step slower the same way: below real time at 1/2, 1/5, 1/10 and on, down to 1 ns of data per second.")
                .key(crate::input::keys_label(ctx, &["transport.slower"]).unwrap_or_default())
                .off_because(self.slower.is_none().then_some(why));
        let step = SpeedEntry { text: SLOWER_LABEL.to_owned(), picked: false, group: 2, words };
        let (entries, picks) = forward
            .into_iter()
            .map(|s| entry(s, 0, None))
            .chain(backward.into_iter().map(|s| entry(s, 1, None)))
            .chain([(step, self.slower)])
            .chain(slow().map(|s| entry(s, 2, refused)))
            .unzip();
        let list = SpeedList {
            now: now.to_string(),
            lit: now != Speed::FORWARD,
            room_for,
            entries,
        };
        (list, picks)
    }

    /// The whole speeds the menu offers: forward up to the top speed, then backward.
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

/// The widget showing `state` and `speeds` in a bar `height` high.
fn widget<'a>((state, speeds): (&'a TransportState, &'a SpeedList), theme: &Theme, height: f32) -> Transport<'a> {
    let words = TransportWords {
        play: PLAY_LABEL.to_owned(),
        pause: PAUSE_LABEL.to_owned(),
        stop: STOP_LABEL.to_owned(),
        through: THROUGH_LABEL.to_owned(),
        back: BACK_LABEL.to_owned(),
        next: NEXT_LABEL.to_owned(),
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
        .speeds(speeds)
}
