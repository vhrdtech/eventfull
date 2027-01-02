//! The transport page (IX-15, IX-21, IX-22, API-3): the timeline over the sample store with its playhead. Space, J, K
//! and L play, pause and step the speed; follow turns pages or keeps the playhead in the middle, and a drag leaves it
//! until play starts again. The playhead moves on the view's own clock, or a stand-in for an app's audio player owns
//! time and drives it, seeking where a click puts the cursor. The Loop play page loops a selected range (TL-212): Ctrl+L,
//! the button, or "Loop it" in the selection's menu; the stand-in player loops by the view's `loop_seek`.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineResponse};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{CursorBy, Follow, LayoutOwned, PlaySource, Selection, SlowPlay, ViewState, Window};
use exact_units::units::Second;
use exact_units::{Fixed, MaybeNan, prefix::Nano};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Transport",
        group: "Assembly",
        element: "Transport",
        order: 800,
        story: Story {
            problem: "Reviewing a recording means playing it back: at real speed, faster, backwards, and stopping on \
                      the frame where it went wrong. A playhead that jumps or leaves the screen while playing makes \
                      that frustrating.",
            setup: "The timeline over the sample store with its playhead and the transport's buttons. The playhead \
                    moves on the view's own clock, or a stand-in for an app's audio player owns time and drives it.",
            try_it: "Press Space to play to the end of what is recorded and to pause, Shift+Space to play on through \
                     the gaps, L one times faster, J one times slower and on into backward, K to pause. Turn follow on with pages or at the handle (the ruler's triangle; drag it along), then drag \
                     the lanes while playing: follow lets go until play starts again or the button after the ruler styles takes it \
                     back.",
            solution: "Play is part of the view model: speed steps, a source of time and a follow mode. With the host \
                       player as source, the player owns time and a click on the timeline seeks it.",
        },
        make: || Box::new(TransportPage::new()),
    }
}

inventory::submit! {
    PageEntry {
        name: "Loop play",
        group: "Assembly",
        element: "Transport",
        order: 801,
        story: Story {
            problem: "Checking a stretch, whether a swear's span covers the whole word, means hearing it many times. \
                      Seeking back by hand after each play loses the rhythm and the place.",
            setup: "The transport page with a range selected and looping on the host player, a stand-in for an app's \
                    audio player that loops by the view's loop_seek.",
            try_it: "Watch the playhead go round the selection. Drag a new range on a lane: the loop moves there. \
                     Press Ctrl+L, the button or right-click the selection and pick Stop the loop; Ctrl+L or Loop it \
                     again loops. Switch to the own clock: it loops the same.",
            solution: "The loop is the transport's state, its range the selection's each frame. The ruler marks it on \
                       the selection and the playhead's flag; a host reads loop_span and loop_seek and does not keep a \
                       loop of its own.",
        },
        make: || Box::new(TransportPage::looping()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 7;
/// The run's length: play stops at its ends.
const RUN: Ticks = Ticks(2_000_000_000);
/// The window shown first, in seconds: a tenth of the run, so follow has pages to turn.
const WINDOW: FloatSecs = FloatSecs::of(0.2);

/// Nanoseconds in an `f64`: the stand-in player's place, a tick of the 1 ns reference clock with a fraction.
type FloatNanos = Fixed<Second, Nano, f64, MaybeNan>;

/// A stand-in for an app's audio player: it owns time while the transport plays from the host.
#[derive(Debug, Default)]
struct Player {
    /// Where it plays on the reference clock.
    head: FloatNanos,
    /// egui's time at the last frame it played.
    last: Option<FloatSecs>,
}

struct TransportPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    player: Player,
    /// What the host heard last: the cursor's last move and the last click.
    heard: Option<String>,
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl TransportPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), WINDOW).ok()?;
            let mut v = ViewState::new(clock, w).ok()?;
            v.set_cursor(Some(Tick(0)));
            Some(v)
        });
        Self {
            sample: SampleStore::new(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("transport"),
            player: Player::default(),
            heard: None,
            global: None,
            error: None,
        }
    }

    /// The page with a range selected and looping on the host player (TL-212).
    fn looping() -> Self {
        let mut page = Self::new();
        if let Some(v) = page.view.as_mut() {
            v.transport_mut().set_source(PlaySource::Host);
            if let Some(range) = TickSpan::new(Tick(RUN.0 / 20), Tick(RUN.0 / 20 * 2)) {
                v.select(Selection::range_only(range));
            }
            v.play_loop();
        }
        page
    }

    /// The stand-in player: plays at the transport's speed by egui's time and drives the playhead.
    fn play_host(&mut self, now: FloatSecs) {
        let Some(view) = self.view.as_mut() else { return };
        view.transport_mut().set_slow_play(SlowPlay::Plays);
        if view.transport().source() != PlaySource::Host {
            self.player.last = None;
            return;
        }
        let Some(speed) = view.transport().playing() else {
            self.player.last = None;
            return;
        };
        if self.player.last.is_none()
            && let Some(c) = view.cursor()
        {
            // play starts where the cursor is
            #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
            let ns = c.0 as f64;
            self.player.head = FloatNanos::of(ns);
        }
        let dt = self.player.last.map_or(0.0, |l| now.get() - l.get());
        self.player.last = Some(now);
        #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
        let end = RUN.0 as f64;
        self.player.head = FloatNanos::of((self.player.head.get() + dt * 1e9 * speed.lossy()).clamp(0.0, end));
        #[expect(clippy::cast_possible_truncation, reason = "clamped to the run")]
        let mut at = Tick(self.player.head.get() as i64);
        // a loop's end goes back to its start: the view says where (TL-212)
        if let Some(back) = view.loop_seek(at) {
            at = back;
            #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
            let ns = back.0 as f64;
            self.player.head = FloatNanos::of(ns);
        }
        if let Err(e) = view.drive(at) {
            self.error = Some(e.to_string());
        }
        if self.player.head.get() <= 0.0 || self.player.head.get() >= end {
            view.transport_mut().pause();
        }
    }

    /// What the host hears from a frame: a seek moves the stand-in player.
    fn hear(&mut self, r: &TimelineResponse) {
        if let Some(m) = r.cursor_moved {
            if m.by == CursorBy::Pointer
                && let Some(t) = m.to
            {
                #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
                let ns = t.0 as f64;
                self.player.head = FloatNanos::of(ns);
            }
            if m.by != CursorBy::Playhead {
                self.heard = Some(format!("cursor moved by {:?}", m.by));
            }
        }
        if let Some(c) = r.click {
            self.heard = Some(format!("click at {:.6} s on {:?}", time_of(c.tick).get(), c.track));
        }
        if r.transport_changed {
            self.heard = Some("transport changed".to_owned());
        }
    }
}

/// The transport's keys and what each does, in the order a hint line names them.
const KEY_HINTS: [(&str, &str); 7] = [
    ("transport.play_stretch", "play to the end of a recording, or pause"),
    ("transport.play_pause", "play on through the gaps"),
    ("transport.forward", "one times faster"),
    ("transport.reverse", "one times slower, then backward"),
    ("transport.slower", "slower the same way, below real time too"),
    ("transport.pause", "pause"),
    ("transport.loop", "loop the selection"),
];

/// A line of the transport's keys as `ctx`'s keymap binds them, the loop's key only where `loops`, then `rest`.
pub(super) fn keys_hint(ctx: &egui::Context, loops: bool, rest: &str) -> String {
    let hints = KEY_HINTS.iter().filter(|(id, _)| loops || *id != "transport.loop");
    let keys = hints.filter_map(|(id, what)| eventfull_timeline::input::key_label(ctx, id).map(|k| format!("{k}: {what}")));
    keys.chain(std::iter::once(rest.to_owned())).collect::<Vec<_>>().join(" · ")
}

/// The transport's buttons, follow and the source of time, and a line of what plays and where the cursor is.
pub(super) fn controls(ui: &mut Ui, theme: &Theme, view: &mut ViewState, heard: Option<&str>) {
    ui.label(
        RichText::new(keys_hint(ui.ctx(), true, "click: seek · Ctrl+drag: scrub, leaves follow"))
            .font(theme.ui_font())
            .color(theme.colors.ink2),
    );
    ui.horizontal(|ui| {
        let t = view.transport_mut();
        if ui
            .button("J ◀")
            .on_hover_text("One times slower; from forward in real time, backward, then faster backward")
            .clicked()
        {
            t.reverse();
        }
        if ui.button("K ⏸").on_hover_text("Pause").clicked() {
            t.pause();
        }
        if ui.button("L ▶").on_hover_text("One times faster; from backward in real time, forward").clicked() {
            t.forward();
        }
        let looping = view.transport().is_looping();
        let ranged = view.selection().range().is_some_and(|r| r.start() < r.end());
        let label = if looping { "Stop the loop" } else { "Loop ⟳" };
        let b = ui.add_enabled(looping || ranged, egui::Button::new(label));
        let b = if looping || ranged {
            b.on_hover_text("Ctrl+L: plays the selected range again and again, or stops the loop")
        } else {
            b.on_disabled_hover_text("No range selected: drag over a lane to select one")
        };
        if b.clicked() {
            view.toggle_loop();
        }
        ui.separator();
        // on while follow holds the view: a let-go view shows it off, and a click takes the view back
        let mut following = view.transport().holds();
        if ui.checkbox(&mut following, "follow").changed()
            && let Err(e) = view.set_following(following)
        {
            ui.label(format!("follow: {e}"));
        }
        let t = view.transport_mut();
        let mut follow = t.follow();
        ui.radio_value(&mut follow, Follow::Page, "pages");
        ui.radio_value(&mut follow, Follow::Place, "at the handle");
        t.set_follow(follow);
        let detached = t.is_detached();
        let back = ui.add_enabled(detached, egui::Button::new("take the view back"));
        let back = if detached {
            back.on_hover_text("A pan, zoom or drag let go of follow; this, or play, makes it steer the window again")
        } else {
            back.on_disabled_hover_text("Follow has the view: a pan, zoom or drag lets go of it")
        };
        if back.clicked()
            && let Err(e) = view.set_following(true)
        {
            ui.label(format!("follow: {e}"));
        }
        ui.separator();
        let t = view.transport_mut();
        let mut source = t.source();
        ui.radio_value(&mut source, PlaySource::Own, "own clock");
        ui.radio_value(&mut source, PlaySource::Host, "host player");
        if source != t.source() {
            t.set_source(source);
        }
    });
    let t = view.transport();
    let state = t.playing().map_or_else(|| "paused".to_owned(), |s| format!("playing {s}"));
    let state = if t.is_looping() {
        format!("{state}, looping the selection")
    } else {
        state
    };
    let cursor = view.cursor().map_or_else(|| "none".to_owned(), |c| format!("{:.6} s", time_of(c).get()));
    ui.label(
        RichText::new(format!("{state} · cursor {cursor} · host heard: {}", heard.unwrap_or("nothing yet")))
            .font(theme.ui_font())
            .color(theme.colors.ink2),
    );
}

#[expect(clippy::cast_precision_loss, reason = "shown to six places")]
fn time_of(t: Tick) -> FloatSecs {
    FloatSecs::of(t.0 as f64 / 1e9)
}

impl Page for TransportPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.play_host(FloatSecs::of(ui.input(|i| i.time)));
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        controls(ui, &g.theme, view, self.heard.as_deref());
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "transport",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        match timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, None) {
            Ok(r) => {
                self.error = None;
                self.hear(&r);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_view::InputMap;
    use eventfull_view::edit::KeyChord;

    use super::keys_hint;

    #[test]
    fn the_key_hint_names_the_keys_of_the_hosts_keymap() {
        let ctx = egui::Context::default();
        let rest = "click: seek";
        assert_eq!(
            keys_hint(&ctx, false, rest),
            "Space: play to the end of a recording, or pause · Shift+Space: play on through the gaps · L: one times faster · J: one \
             times slower, then backward · Shift+J: slower the same way, below real time too · K: pause · click: seek"
        );
        let mut map = InputMap::default();
        map.keys
            .bind("transport.pause", vec![KeyChord::parse("P").expect("a chord")])
            .expect("a free chord");
        map.keys.bind("transport.reverse", Vec::new()).expect("unbinds");
        eventfull_timeline::input::set_input_map(&ctx, map);
        assert_eq!(
            keys_hint(&ctx, true, rest),
            "Space: play to the end of a recording, or pause · Shift+Space: play on through the gaps · L: one times faster · Shift+J: \
             slower the same way, below real time too · P: pause · Ctrl+L: loop the selection · click: seek",
            "the host's key, an unbound one left out"
        );
    }
}
