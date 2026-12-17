//! View lanes (TL-202): a lane the host draws from one or more tracks, or from none, in place of one track through its
//! decoder.
//!
//! A host implements [LaneView] and registers it with [Timeline::set_view](crate::widget::Timeline::set_view) under an
//! id it keeps across versions. The layout saves what a person did to the lane under that id
//! ([ViewDef](eventfull_view::ViewDef)): its size, hidden, pinned, its rows. The widget gives a view lane what a track lane
//! has: a head with the lane's menu, a place among the lanes or in the pinned area above them (TRK-20), a size dragged on
//! its edge, both orientations, the wheel and the input map, the cursor and its snap as on a track lane, selection from
//! what [LaneView::hit] names, the card under the pointer, the overview, and rows. eventfull's own comment lane is the view [COMMENTS_VIEW].

use egui::{Align2, Painter, Rect, Ui, vec2};
use eventfull_core::{ClockKey, ItemRef, TrackId};
use eventfull_store::LaneTrack;
use eventfull_store::{Store, Tracks};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::events::{EventLane, Focus};
use eventfull_view::{Orientation, TimeAxis, ViewState};

use crate::theme::Theme;

/// The id of eventfull's comment lane among the view lanes (MRK-5): a layout names it to size, hide or unpin it.
pub const COMMENTS_VIEW: &str = "eventfull.comments";

/// Where a view lane goes while the layout says nothing of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewPlace {
    /// In the pinned area above the scrolling lanes (TRK-20); the layout's [pinned](eventfull_view::ViewDef) overrides
    /// it.
    pub pinned: bool,
    /// After this track's lane and the lanes under it, at its depth; none, or a track without a lane: first among its
    /// group's lanes.
    pub after: Option<TrackId>,
    /// The lane group of this clock; none: the view's own clock.
    pub clock: Option<ClockKey>,
}

/// A point on a view lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewAt {
    /// Points along time from the lane's start.
    pub along: f32,
    /// Points across from the lane's near edge.
    pub across: f32,
    /// The time there on the view's clock; none off the axis.
    pub tick: Option<Tick>,
}

/// What lies under the pointer on a view lane: what a click selects and snaps to, and the card it shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewHit {
    /// Its time on the view's clock: a click selects it over the view's sources.
    pub span: Option<TickSpan>,
    /// The items it shows: a click selects them in place of the span.
    pub items: Vec<ItemRef>,
    /// The card's title; empty: no card.
    pub title: String,
    /// The card's lines under its title.
    pub lines: Vec<String>,
}

/// What one frame gives a view lane.
pub struct ViewCx<'a> {
    /// The open project.
    pub store: &'a Store,
    /// The project's tracks.
    pub tracks: &'a Tracks,
    /// Colours, sizes and fonts.
    pub theme: &'a Theme,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's body on screen; its head for [LaneView::head].
    pub rect: Rect,
    /// What of it is on screen: the pinned area or the lanes' area cut by the window.
    pub clip: Rect,
    /// The time axis along the lane.
    pub axis: &'a TimeAxis,
    /// The body of each track lane on screen: a view may light what it shows on them.
    pub lanes: &'a [(LaneTrack, Rect)],
    /// The lanes' area on screen, the pinned area's included: where a view may light what it shows on the track lanes,
    /// with a painter of its own.
    pub lanes_area: Rect,
    /// The pointer on the lane, while it is over it.
    pub pointer: Option<ViewAt>,
    /// The rows the lane shows (TL-199): all it asked for, or as many as the layout lets it show; zero for a lane
    /// without rows.
    pub rows: u16,
}

/// A lane the host draws: one or more tracks projected into a view of its own (TL-202).
pub trait LaneView {
    /// What its head names it.
    fn name(&self) -> &str;

    /// The tracks it shows: a span a click on it selects covers them.
    fn sources(&self) -> &[LaneTrack] {
        &[]
    }

    /// Where it goes while the layout says nothing of it.
    fn place(&self) -> ViewPlace {
        ViewPlace::default()
    }

    /// Its size across the time axis by default, in points, before a person sizes it.
    fn across_px(&self, theme: &Theme, o: Orientation) -> f32;

    /// How many rows it lays out (TL-199); zero for a lane without rows. The layout caps the rows shown, and the widget
    /// sizes the lane to at least [Self::row_px] times them.
    fn rows(&self) -> u16 {
        0
    }

    /// One row's size across the time axis, in points.
    fn row_px(&self, theme: &Theme, o: Orientation) -> f32 {
        let _ = o;
        theme.sizes.comment_row_px
    }

    /// Whether it takes clicks and drags itself, with egui's widgets in its body: the window maps the pointer as in a
    /// plain window then, so a sweep shows unrolled (TL-197).
    fn takes_pointer(&self) -> bool {
        false
    }

    /// Whether it is one of time's strips, a lane of pictures say: while it stands in the pinned area, the plain wheel
    /// over it zooms time about the pointer, as over the ruler (IX-26). False by default: the wheel over it scrolls the
    /// lanes as over a track's lane, also when it is pinned.
    fn strip(&self) -> bool {
        false
    }

    /// Paints its body into `ui` at [ViewCx::rect], cut to [ViewCx::clip], and takes the pointer it wants; `view`
    /// moves the cursor, the window or the selection.
    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, view: &mut ViewState);

    /// Paints its head at [ViewCx::rect]: its name by default.
    fn head(&mut self, ui: &mut Ui, cx: &ViewCx<'_>) {
        paint_name(ui.painter(), cx.theme, cx.rect, self.name());
    }

    /// The event lane it laid out in [Self::paint] from its own items, as [eventfull_view::events::HostEvents] lays
    /// them out (TL-213), with the items it lights: the widget draws it in the body as a track's event lane is drawn,
    /// through the surface provider, its labels over it and over what [Self::paint] drew. None by default: the view
    /// paints all of its body itself.
    fn events(&self) -> Option<(&EventLane, Option<Focus>)> {
        None
    }

    /// Adds to the card the pointer on its head shows, under its name (TL-214): what its colours and marks say, for
    /// example; nothing by default.
    fn head_tip(&self, ui: &mut Ui, theme: &Theme) {
        let _ = (ui, theme);
    }

    /// What lies at `at` on the lane, for the card, the selection and snapping; nothing by default.
    fn hit(&self, cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let _ = (cx, at);
        None
    }

    /// Paints into the overview strip at `rect`, which spans `run` on the view's clock along its length, running `o`
    /// (TL-51); nothing by default.
    fn overview(&mut self, painter: &Painter, theme: &Theme, (rect, o): (Rect, Orientation), run: TickSpan) {
        let _ = (painter, theme, rect, o, run);
    }
}

/// A view lane's name in its head `rect`, as a track lane's head names its track.
pub fn paint_name(painter: &Painter, theme: &Theme, rect: Rect, name: &str) {
    let at = rect.left_top() + vec2(8.0, 6.0);
    let room = (rect.right() - 4.0 - at.x).max(0.0);
    let (text, _) = crate::cut::fit(painter, &format!("\u{25eb} {name}"), &theme.label_font(), room);
    painter.text(at, Align2::LEFT_TOP, text, theme.label_font(), theme.colors.ink);
}
