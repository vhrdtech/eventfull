//! The transport page (IX-15, IX-21, API-3): the timeline over the sample store with its playhead. Space, J, K and L
//! play, pause and run the speed ladder; follow turns pages or keeps the playhead in the middle, and a drag leaves it
//! until play starts again. The playhead moves on the view's own clock, or a stand-in for an app's audio player owns
//! time and drives it, seeking where a click puts the cursor.

use std::sync::Arc;

use egui::{RichText, Sense, Ui};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineResponse};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{CursorBy, Follow, LayoutOwned, PlaySource, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry};

inventory::submit! { PageEntry { name: "Transport", group: "Assembly", make: || Box::new(TransportPage::new()) } }

/// The seed of the sample store.
const SEED: u64 = 7;
/// The run's length: play stops at its ends.
const RUN_NS: i64 = 2_000_000_000;
/// The window shown first, in seconds: a tenth of the run, so follow has pages to turn.
const WINDOW_S: f64 = 0.2;

/// A stand-in for an app's audio player: it owns time while the transport plays from the host.
#[derive(Debug, Default)]
struct Player {
    /// Where it plays, in ticks of the reference clock (ns).
    at_ns: f64,
    /// egui's time at the last frame it played.
    last_s: Option<f64>,
}

struct TransportPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Result<Timeline, String>>,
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
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, WINDOW_S).ok()?;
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

    fn controls(ui: &mut Ui, theme: &Theme, view: &mut ViewState, heard: Option<&str>) {
        ui.label(
            RichText::new("Space: play or pause · L: forward, faster · J: back, faster · K: pause · click: seek · drag: leaves follow")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        ui.horizontal(|ui| {
            let t = view.transport_mut();
            if ui.button("J ◀").on_hover_text("Play back, one rung faster when playing back").clicked() {
                t.reverse();
            }
            if ui.button("K ⏸").on_hover_text("Pause").clicked() {
                t.pause();
            }
            if ui.button("L ▶").on_hover_text("Play forward, one rung faster when playing forward").clicked() {
                t.forward();
            }
            ui.separator();
            let mut following = t.is_following();
            if ui.checkbox(&mut following, "follow").changed() {
                t.set_following(following);
            }
            let mut follow = t.follow();
            ui.radio_value(&mut follow, Follow::Page, "pages");
            ui.radio_value(&mut follow, Follow::Centre, "centre");
            t.set_follow(follow);
            let detached = t.is_detached();
            let back = ui.add_enabled(detached, egui::Button::new("take the view back"));
            let back = if detached {
                back.on_hover_text("A drag left follow; this, or play, makes it steer the window again")
            } else {
                back.on_disabled_hover_text("Follow has the view: a drag while playing leaves it")
            };
            if back.clicked() {
                t.set_following(true);
            }
            ui.separator();
            let mut source = t.source();
            ui.radio_value(&mut source, PlaySource::Own, "own clock");
            ui.radio_value(&mut source, PlaySource::Host, "host player");
            if source != t.source() {
                t.set_source(source);
            }
        });
        let t = view.transport();
        let state = t.playing().map_or_else(|| "paused".to_owned(), |s| format!("playing {}×", s.times()));
        let cursor = view.cursor().map_or_else(|| "none".to_owned(), |c| format!("{:.6} s", tick_s(c)));
        ui.label(
            RichText::new(format!("{state} · cursor {cursor} · host heard: {}", heard.unwrap_or("nothing yet")))
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
    }

    /// The stand-in player: plays at the transport's speed by egui's time and drives the playhead.
    fn play_host(&mut self, now_s: f64) {
        let Some(view) = self.view.as_mut() else { return };
        if view.transport().source() != PlaySource::Host {
            self.player.last_s = None;
            return;
        }
        let Some(speed) = view.transport().playing() else {
            self.player.last_s = None;
            return;
        };
        if self.player.last_s.is_none()
            && let Some(c) = view.cursor()
        {
            // play starts where the cursor is
            #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
            let ns = c.0 as f64;
            self.player.at_ns = ns;
        }
        let dt = self.player.last_s.map_or(0.0, |l| now_s - l);
        self.player.last_s = Some(now_s);
        #[expect(clippy::cast_precision_loss, reason = "a gallery stand-in in f64 nanoseconds")]
        let end = RUN_NS as f64;
        self.player.at_ns = (self.player.at_ns + dt * 1e9 * f64::from(speed.times())).clamp(0.0, end);
        #[expect(clippy::cast_possible_truncation, reason = "clamped to the run")]
        let at = Tick(self.player.at_ns as i64);
        if let Err(e) = view.drive(at) {
            self.error = Some(e.to_string());
        }
        if self.player.at_ns <= 0.0 || self.player.at_ns >= end {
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
                self.player.at_ns = ns;
            }
            if m.by != CursorBy::Playhead {
                self.heard = Some(format!("cursor moved by {:?}", m.by));
            }
        }
        if let Some(c) = r.click {
            self.heard = Some(format!("click at {:.6} s on {:?}", tick_s(c.tick), c.track));
        }
        if r.transport_changed {
            self.heard = Some("transport changed".to_owned());
        }
    }
}

#[expect(clippy::cast_precision_loss, reason = "shown to six places")]
fn tick_s(t: Tick) -> f64 {
    t.0 as f64 / 1e9
}

impl Page for TransportPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.play_host(ui.input(|i| i.time));
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        Self::controls(ui, &g.theme, view, self.heard.as_deref());
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let timeline = self
            .timeline
            .get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string()));
        let Ok(timeline) = timeline else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "transport",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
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
