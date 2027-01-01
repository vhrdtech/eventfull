//! Editing on the timeline (API-5, MRK-1, TL-25): the store's user items drawn over the lanes, dragged to move and
//! resize with snapping to item edges and the playhead, drawn on rows with a tool, named in place, and the conflicts an
//! [Editor] keeps shown as cards to pick from. A clip's edge drags to trim it, Alt held trimming one half of a linked
//! pair (TL-166); an Alt-drag of an item moves a copy, and copy, cut and paste reach the editor's clipboard (TL-167).
//!
//! Every edit is a project call under the editor's actor ([Editor::run]); the project's hook may veto or adjust it. A
//! clip's edit goes to the host's [ClipWriter] where one is set, which may send it to the process that writes the
//! project (TL-192).
//! Items on a clock other than the view's reference clock are not drawn (TL-112).

use std::collections::BTreeMap;

use egui::{Align2, Color32, Key, Modifiers, Pos2, Rect, Sense, Shape, Stroke, Ui, vec2};
use eventfull_core::{ActorId, ClipOwned, DrawingOwned, EntryRef, ItemRef, MarkerKind, Place, ShapeOwned, TrackId};
use eventfull_orientation::TrackOrientationsOwned;
use eventfull_store::LaneTrack;
use eventfull_store::Store;
use eventfull_time::{Rounding, Tick, TickSpan};
use eventfull_view::clips::Edge;
use eventfull_view::comments::Written;
use eventfull_view::edit::{
    ClipWrite, ClipWriter, Conflict, EditCommand, EditError, EditKeys, Editor, Gesture, Handle, KeyChord, PathWriter, Pick, SNAP_PX,
    ShownItem, Snap, Target, UserPayload,
};
use eventfull_view::{Orientation, TimeAxis, ViewState};

use super::lane_menu::ConventionAsked;
use crate::frame::{Frame, PixelGrid};
use crate::lane::layout::LaneBody;
use crate::theme::Theme;

/// Points either side of a tick item that take a press, and the width of a span's end handles.
const HANDLE_PX: f32 = 5.0;
/// Width of a conflict card.
const CARD_PX: f32 = 280.0;
/// Opacity of a clip's colour over its pictures or waveform.
const CLIP_TINT: f32 = 0.12;

/// What an edit on the timeline did this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditEvent {
    /// An edit was made: its entry.
    Made(EntryRef),
    /// The store refused it or the hook vetoed it, and why.
    Refused(String),
    /// It met another actor's change: the editor keeps a new [Conflict].
    Conflict,
    /// A key bound to a host's own command was pressed: the host makes its edit ([Timeline::edit](super::Timeline::edit)).
    Host(&'static str),
    /// A change went to the host's own writer: the timeline shows it once the project holds it.
    Sent,
}

impl EditEvent {
    fn of(r: Result<Option<EntryRef>, EditError>) -> Option<Self> {
        match r {
            Ok(made) => made.map(Self::Made),
            Err(EditError::Conflict) => Some(Self::Conflict),
            Err(e) => Some(Self::Refused(e.to_string())),
        }
    }

    /// Puts what `asked` says of the numbers of `track` into the project of `store`, in one entry an undo takes back, or
    /// gives it to `writer`, the host's (TL-389).
    pub(super) fn of_convention(
        store: &Store,
        writer: Option<&mut (dyn PathWriter + 'static)>,
        (track, asked): (TrackId, ConventionAsked),
    ) -> Self {
        let now = store.path_value(&eventfull_orientation::path_of(track));
        let edit = match asked {
            ConventionAsked::Keep(convention) => convention.put(track, now.as_ref()).map(Some),
            ConventionAsked::Drop => TrackOrientationsOwned::remove(track, now.as_ref()),
        };
        let edit = match edit {
            Ok(Some(edit)) => edit,
            Ok(None) => return Self::Refused("the track has no convention to take away".to_owned()),
            Err(e) => return Self::Refused(e.to_string()),
        };
        let written = match writer {
            Some(w) => w.write(store, edit),
            None => store.edit_paths(vec![edit]).map(Written::Made).map_err(EditError::from),
        };
        match written {
            Ok(Written::Made(at)) => Self::Made(at),
            Ok(Written::Sent) => Self::Sent,
            Err(EditError::Conflict) => Self::Conflict,
            Err(e) => Self::Refused(e.to_string()),
        }
    }
}

/// The widget's editing state: the editor, its keys, actors' names and what last frame drew.
pub(super) struct Editing {
    pub(super) editor: Editor,
    pub(super) keys: EditKeys,
    pub(super) names: BTreeMap<ActorId, String>,
    snap: Snap,
    /// Each item drawn last frame, where it was.
    pub(super) rects: Vec<(EntryRef, Rect)>,
    /// The row a drag runs on: its body and track.
    row: Option<(Rect, Option<TrackId>)>,
    /// The text edit is to take the focus this frame.
    focus: bool,
    /// The comment key was pressed this frame: the timeline opens the composer (MRK-5).
    pub(super) compose_asked: bool,
    /// Where the clips' edits go when another process writes the project (TL-192); none makes them through the editor.
    pub(super) writer: Option<Box<dyn ClipWriter>>,
}

/// What one frame of editing reads from the timeline.
pub(super) struct Scene<'a> {
    pub(super) store: &'a Store,
    pub(super) theme: &'a Theme,
    pub(super) view: &'a ViewState,
    pub(super) axis: &'a TimeAxis,
    pub(super) o: Orientation,
    /// The body of each lane on screen.
    pub(super) bodies: &'a [(LaneTrack, Rect)],
    /// The lanes' area on screen: a clip on a lane scrolled part way out is cut to it.
    pub(super) area: Rect,
    pub(super) lanes: &'a BTreeMap<LaneTrack, LaneBody>,
    /// The colour of each lane.
    pub(super) colours: &'a super::layers::Colours,
    /// The root of the focused comment thread, whose drawings are drawn (MRK-5).
    pub(super) focused: Option<EntryRef>,
}

impl Editing {
    pub(super) fn new(editor: Editor) -> Self {
        Self {
            editor,
            keys: EditKeys::default(),
            names: BTreeMap::new(),
            snap: Snap::default(),
            rects: Vec::new(),
            row: None,
            focus: false,
            compose_asked: false,
            writer: None,
        }
    }

    /// The name shown for `actor`.
    fn name(&self, actor: Option<ActorId>) -> String {
        match actor {
            Some(a) => self.names.get(&a).cloned().unwrap_or_else(|| format!("actor {:x}", a.0)),
            None => "someone".to_owned(),
        }
    }

    /// Runs the edit command of a key pressed this frame, the chords with more modifiers first. None while a text edit
    /// has the keys.
    pub(super) fn keys(&mut self, ui: &Ui, store: &Store, target: &Target) -> Option<EditEvent> {
        if self.editor.renaming().is_some() || ui.ctx().memory(|m| m.focused().is_some()) {
            return None;
        }
        // with nothing to cancel, Escape is left to the selection (TL-207)
        let cancels = self.editor.gesture().is_some() || self.editor.tool().is_some() || self.editor.blading();
        let mut bound: Vec<(Modifiers, Key, EditCommand)> = self
            .keys
            .bindings()
            .iter()
            .filter(|(_, cmd)| cancels || *cmd != EditCommand::Cancel)
            .filter_map(|(c, cmd)| {
                let (m, k) = crate::input::chord_keys(c)?;
                Some((m, k, *cmd))
            })
            .collect();
        bound.sort_by_key(|(m, ..)| core::cmp::Reverse(u8::from(m.command) + u8::from(m.shift) + u8::from(m.alt)));
        let command = match self.clipboard_event(ui) {
            Some(c) => c,
            None => bound.into_iter().find(|(m, k, _)| ui.ctx().input_mut(|i| i.consume_key(*m, *k)))?.2,
        };
        if let EditCommand::Host(id) = command {
            return Some(EditEvent::Host(id));
        }
        if command == EditCommand::Comment {
            self.compose_asked = true;
            return None;
        }
        self.command(ui.ctx(), store, command, target)
    }

    /// Runs `command` at `target`: a clip's edit through the clip writer, any other through the editor. A copy or a cut
    /// puts the copied items' names on the system clipboard, so the next Ctrl+V reaches the widget as a paste.
    pub(super) fn command(&mut self, ctx: &egui::Context, store: &Store, command: EditCommand, target: &Target) -> Option<EditEvent> {
        let event = match self.editor.clip_write(command, target) {
            Ok(Some(write)) => self.write(store, write),
            Ok(None) => {
                let r = self.editor.command(store, command, target);
                self.focus = self.editor.renaming().is_some();
                EditEvent::of(r)
            }
            Err(e) => Some(EditEvent::Refused(e.to_string())),
        };
        let copied = !matches!(event, Some(EditEvent::Refused(_) | EditEvent::Conflict));
        if matches!(command, EditCommand::Copy | EditCommand::Cut) && copied {
            let text: Vec<String> = self
                .editor
                .clipboard()
                .items()
                .iter()
                .map(|i| payload_label(&UserPayload::of(&i.payload)))
                .collect();
            if !text.is_empty() {
                ctx.copy_text(text.join("\n"));
            }
        }
        event
    }

    /// Makes or sends clip edit `write` through the host's clip writer, else through the editor (TL-192).
    pub(super) fn write(&mut self, store: &Store, write: ClipWrite) -> Option<EditEvent> {
        let r = match &mut self.writer {
            Some(w) => w.write(store, write),
            None => ClipWriter::write(&mut self.editor, store, write),
        };
        match r {
            Ok(Some(Written::Made(at))) => Some(EditEvent::Made(at)),
            Ok(Some(Written::Sent)) => Some(EditEvent::Sent),
            Ok(None) => None,
            Err(EditError::Conflict) => Some(EditEvent::Conflict),
            Err(e) => Some(EditEvent::Refused(e.to_string())),
        }
    }

    /// The command bound to Ctrl+C, Ctrl+X or Ctrl+V for the copy, cut or paste event of this frame, consumed: a
    /// window's integration sends those in place of the keys (TL-167).
    fn clipboard_event(&self, ui: &Ui) -> Option<EditCommand> {
        ui.ctx().input_mut(|i| {
            let (n, key) = i.events.iter().enumerate().find_map(|(n, e)| match e {
                egui::Event::Copy => Some((n, "C")),
                egui::Event::Cut => Some((n, "X")),
                egui::Event::Paste(_) => Some((n, "V")),
                _ => None,
            })?;
            let chord = KeyChord { command: true, shift: false, alt: false, key: key.to_owned() };
            let command = self.keys.command(&chord)?;
            i.events.remove(n);
            Some(command)
        })
    }

    /// Draws the items, takes this frame's drags and clicks on them, the text edit and the conflict cards.
    pub(super) fn frame(&mut self, ui: &mut Ui, s: &Scene<'_>) -> Option<EditEvent> {
        self.editor.refresh(s.store);
        self.fill_snap(s);
        self.rects.clear();
        let painter = ui.painter().clone();
        let mut event = None;
        let items: Vec<ShownItem> = self.editor.items().to_vec();
        let conflicted: Vec<EntryRef> = self.editor.conflicts().iter().map(Conflict::item).collect();
        for shown in items.iter().filter(|i| drawn(i, s.focused)) {
            // a clip is drawn on every track it lies on (TL-163), another item on its first anchor's
            let clip = matches!(shown.payload, UserPayload::Clip(_));
            let shown_on = if clip { shown.item.anchors.len() } else { 1 };
            let painter = if clip {
                painter.with_clip_rect(s.area.intersect(painter.clip_rect()))
            } else {
                painter.clone()
            };
            for (k, anchor) in shown.item.anchors.iter().enumerate().take(shown_on) {
                // the clock of a run that no longer says what it counts is no clock of the view
                if anchor.run.is_some() {
                    continue;
                }
                let Some((row, a, b)) = place_on(s, &anchor.place, anchor.on.track(), anchor.clock) else {
                    continue;
                };
                let frame = Frame { rect: row, o: s.o, k: 1.0, pixels: PixelGrid::POINTS };
                let selected = self.editor.selected() == Some(shown.item.id);
                let warn = conflicted.contains(&shown.item.id);
                let room = drawing_room(s, shown, anchor).unwrap_or(DrawingRoom { along: (a, b), across: None });
                let colour = if warn {
                    s.theme.colors.error
                } else {
                    colour_on(s, &shown.payload, anchor.on.track())
                };
                paint_item(&painter, s.theme, &frame, (a, b), shown, (selected, colour, room));
                let hit = if b - a < f64::from(2.0 * HANDLE_PX) {
                    frame.rect(a - f64::from(HANDLE_PX), b + f64::from(HANDLE_PX), 0.0, frame.thick())
                } else {
                    frame.rect(a, b, 0.0, frame.thick())
                };
                self.rects.push((shown.item.id, hit));
                if let Some(e) = self.interact(ui, s, (shown, k), (hit, &frame, a, b)) {
                    event = Some(e);
                }
            }
        }
        if let Some(e) = self.tools(ui, s) {
            event = Some(e);
        }
        if let Some(e) = self.drag(ui, s) {
            event = Some(e);
        }
        self.preview(&painter, s);
        if let Some(e) = self.rename(ui, s) {
            event = Some(e);
        }
        if let Some(e) = self.cards(ui, s) {
            event = Some(e);
        }
        event
    }

    /// The edges a drag snaps to: the event lanes' marks and the user items, the dragged item's own left out.
    fn fill_snap(&mut self, s: &Scene<'_>) {
        self.snap.clear();
        for (track, _) in s.bodies {
            if let Some(LaneBody::Events(lane)) = s.lanes.get(track) {
                for m in &lane.marks {
                    self.snap.add(m.along0, m.start);
                    self.snap.add(m.along1, m.end);
                }
            }
        }
        let dragged = match self.editor.gesture() {
            Some(Gesture::Move { item, .. } | Gesture::Resize { item, .. } | Gesture::Trim { item, .. }) => Some(item.id),
            _ => None,
        };
        if let Some(at) = s.view.cursor().and_then(|t| along_of(s, t).map(|a| (a, t))) {
            self.snap.add(at.0, at.1);
        }
        let view_clock = s.view.clock().key();
        // every anchor of a clip, the first of another item
        let anchors = |i: &ShownItem| {
            let n = if matches!(i.payload, UserPayload::Clip(_)) {
                i.item.anchors.len()
            } else {
                1
            };
            i.item
                .anchors
                .iter()
                .take(n)
                .filter(|a| a.clock_ref() == view_clock.into())
                .cloned()
                .collect::<Vec<_>>()
        };
        for anchor in self
            .editor
            .items()
            .iter()
            .filter(|i| Some(i.item.id) != dragged && drawn(i, s.focused))
            .flat_map(anchors)
        {
            let (t0, t1) = match anchor.place {
                Place::At(t) => (t, t),
                Place::Span(sp) => (sp.start(), sp.end()),
                Place::Unknown(_) => continue,
            };
            for t in [t0, t1] {
                if let Some(a) = along_of(s, t) {
                    self.snap.add(a, t);
                }
            }
        }
    }

    /// Presses, drags and clicks on one item: a click selects, a double click renames, a drag moves or resizes; with
    /// the blade picked, a click on a clip cuts it there (TL-164).
    fn interact(
        &mut self,
        ui: &Ui,
        s: &Scene<'_>,
        (shown, anchor): (&ShownItem, usize),
        (hit, frame, a, b): (Rect, &Frame, f64, f64),
    ) -> Option<EditEvent> {
        let id = ui.scope_id().with(("eventfull-user-item", shown.item.id, anchor));
        let resp = ui.interact(hit, id, Sense::click_and_drag());
        let label = item_label(shown);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.editor.selected() == Some(shown.item.id), &label));
        let mut handle = Handle::Body;
        // a clip's edges are trimmed by TL-166, not stretched here
        let clip = matches!(shown.payload, UserPayload::Clip(_));
        if clip {
            if self.editor.blading() {
                return self.cut(ui, s, &resp, shown.item.id, frame.rect);
            }
            self.trim_handles(ui, s, (shown, anchor), (frame, id, a, b));
        }
        if !clip && shown.item.anchor().is_some_and(|a| matches!(a.place, Place::Span(_))) && b - a >= f64::from(3.0 * HANDLE_PX) {
            for (h, at) in [(Handle::Start, a), (Handle::End, b)] {
                let r = frame.rect(at - f64::from(HANDLE_PX), at + f64::from(HANDLE_PX), 0.0, frame.thick());
                let edge = ui.interact(r, id.with(h == Handle::Start), Sense::drag());
                if edge.hovered() || edge.dragged() {
                    ui.ctx().set_cursor_icon(match s.o {
                        Orientation::Horizontal => egui::CursorIcon::ResizeHorizontal,
                        Orientation::Vertical => egui::CursorIcon::ResizeVertical,
                    });
                }
                if edge.drag_started() {
                    handle = h;
                    self.grab(ui, s, shown, handle, frame.rect);
                }
            }
        }
        if resp.drag_started() && handle == Handle::Body {
            self.grab(ui, s, shown, Handle::Body, frame.rect);
        }
        if resp.clicked() {
            self.editor.select(Some(shown.item.id));
        }
        if resp.double_clicked() && self.editor.rename(shown.item.id) {
            self.focus = true;
        }
        None
    }

    /// The edges of anchor `anchor` of a clip drawn from `a` to `b` on `frame`: a drag trims its edge, the linked
    /// anchors following unless Alt is held (TL-166). An edge cut off at the axis' end takes no drag, nor does a clip
    /// too short on screen to hold both.
    fn trim_handles(
        &mut self,
        ui: &Ui,
        s: &Scene<'_>,
        (shown, anchor): (&ShownItem, usize),
        (frame, id, a, b): (&Frame, egui::Id, f64, f64),
    ) {
        let Some(eventfull_core::AnchorOwned { place: Place::Span(span), clock, .. }) = shown.item.anchors.get(anchor) else {
            return;
        };
        let on_screen = |t: Tick| {
            s.axis
                .offset_of(s.view.clock(), t)
                .is_some_and(|sec| sec.get() >= s.axis.start().get() && sec.get() <= s.axis.end().get())
        };
        if *clock != s.view.clock().key() || b - a < f64::from(3.0 * HANDLE_PX) {
            return;
        }
        for (edge, at, tick) in [(Edge::Start, a, span.start()), (Edge::End, b, span.end())] {
            if !on_screen(tick) {
                continue;
            }
            let r = frame.rect(at - f64::from(HANDLE_PX), at + f64::from(HANDLE_PX), 0.0, frame.thick());
            let handle = ui.interact(r, id.with(("trim", edge == Edge::Start)), Sense::drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(match s.o {
                    Orientation::Horizontal => egui::CursorIcon::ResizeHorizontal,
                    Orientation::Vertical => egui::CursorIcon::ResizeVertical,
                });
            }
            if handle.drag_started() {
                let linked = !ui.input(|i| i.modifiers.alt);
                self.editor.select(Some(shown.item.id));
                if self.editor.begin_trim(s.store, shown.item.id, (anchor, edge), linked) {
                    self.row = Some((frame.rect, shown.item.anchors.get(anchor).and_then(|a| a.on.track())));
                }
            }
        }
    }

    /// With the blade picked, a click on clip `id` on `row` cuts it and every track it lies on at the click (TL-164).
    fn cut(&mut self, ui: &Ui, s: &Scene<'_>, resp: &egui::Response, id: EntryRef, row: Rect) -> Option<EditEvent> {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if !resp.clicked() {
            return None;
        }
        let t = resp.interact_pointer_pos().and_then(|p| tick_at(s, row, p))?;
        let clip = self.editor.item(id)?.clone();
        self.write(s.store, ClipWrite::Blade { clip, at: t })
    }

    /// A drag of `shown` by `handle` begins where the pointer was pressed.
    fn grab(&mut self, ui: &Ui, s: &Scene<'_>, shown: &ShownItem, handle: Handle, row: Rect) {
        let Some(t) = ui.input(|i| i.pointer.press_origin()).and_then(|p| tick_at(s, row, p)) else {
            return;
        };
        self.editor.select(Some(shown.item.id));
        let Some(gesture) = Gesture::grab(shown.item.clone(), shown.version, handle, t) else {
            return;
        };
        // Alt held moves a copy and leaves the item (TL-167)
        let copy = handle == Handle::Body && ui.input(|i| i.modifiers.alt);
        self.editor.begin(if copy { gesture.copying() } else { gesture });
        self.row = Some((row, shown.item.anchor().and_then(|a| a.on.track())));
    }

    /// With a drawing tool, or Alt held, a drag on a lane body draws or drags out a span there.
    fn tools(&mut self, ui: &Ui, s: &Scene<'_>) -> Option<EditEvent> {
        let tool = self.editor.tool();
        let alt = ui.input(|i| i.modifiers.alt);
        if tool.is_none() && !alt {
            return None;
        }
        // Alt over an item copies or trims it: only a drag from an empty place drags out a span
        let over_item = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| self.rects.iter().any(|(_, r)| r.contains(p)));
        if tool.is_none() && over_item {
            return None;
        }
        for &(track, body) in s.bodies {
            let resp = ui.interact(body, ui.scope_id().with(("eventfull-edit-row", track)), Sense::drag());
            if !resp.drag_started() {
                continue;
            }
            let Some(p) = ui.input(|i| i.pointer.press_origin()) else {
                continue;
            };
            let Some(t) = tick_at(s, body, p) else {
                continue;
            };
            let anchor = eventfull_core::AnchorOwned {
                clock: s.view.clock().key(),
                place: Place::At(t),
                on: eventfull_core::OnOwned::Track(track.track),
                run: None,
            };
            self.editor.begin(match tool {
                Some(tool) => Gesture::draw(anchor, tool, t, across_fraction(s.o, body, p)),
                None => Gesture::span(eventfull_core::AnchorOwned { on: eventfull_core::OnOwned::Time, ..anchor }, t),
            });
            self.row = Some((body, Some(track.track)));
        }
        None
    }

    /// The drag in progress follows the pointer, snapped to an edge near it; let go, its edit is made.
    fn drag(&mut self, ui: &Ui, s: &Scene<'_>) -> Option<EditEvent> {
        let (row, _) = self.row?;
        self.editor.gesture()?;
        let (pos, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        if let Some(p) = pos {
            let along = along_in(s.o, row, p);
            let snapped = match self.editor.gesture() {
                Some(Gesture::Draw { .. }) => None,
                _ => self.snap.nearest(along, SNAP_PX),
            };
            let t = snapped.map(|(_, t)| t).or_else(|| tick_at(s, row, p));
            if let (Some(t), Some(g)) = (t, self.editor.gesture_mut()) {
                g.drag(t, across_fraction(s.o, row, p));
            }
        }
        if down {
            return None;
        }
        self.row = None;
        if self.editor.dragging_clip() {
            return match self.editor.finish_clip() {
                Ok(Some(write)) => self.write(s.store, write),
                Ok(None) => None,
                Err(e) => Some(EditEvent::Refused(e.to_string())),
            };
        }
        let made = self.editor.finish(s.store);
        let named = made.as_ref().ok().and_then(|m| *m).is_some_and(|at| {
            let fresh = self.editor.item(at).is_some_and(|i| i.payload.text() == Some(""));
            fresh && self.editor.rename(at)
        });
        self.focus |= named;
        EditEvent::of(made)
    }

    /// The drag in progress drawn where it would put the item.
    fn preview(&self, painter: &egui::Painter, s: &Scene<'_>) {
        let (Some(g), Some((row, _))) = (self.editor.gesture(), self.row) else {
            return;
        };
        let Some((a, b)) = g.place().and_then(|p| along_range(s, &p)) else {
            return;
        };
        let frame = Frame { rect: row, o: s.o, k: 1.0, pixels: PixelGrid::POINTS };
        let c = s.theme.colors.accent;
        painter.rect_stroke(
            frame.rect(a, b.max(a + 1.0), 0.0, frame.thick()),
            0.0,
            Stroke::new(1.0, c),
            egui::StrokeKind::Inside,
        );
        if let Gesture::Draw { points, .. } = g {
            let line: Vec<Pos2> = points
                .iter()
                .filter_map(|(t, y)| Some(frame.pt(along_of(s, *t)?, (*y as f32) * frame.thick())))
                .collect();
            painter.add(Shape::line(line, Stroke::new(2.0, c)));
        }
    }

    /// The text edit in place over its item: Enter puts the text, Escape drops it.
    fn rename(&mut self, ui: &Ui, s: &Scene<'_>) -> Option<EditEvent> {
        let (id, _) = self.editor.renaming()?;
        let at = self
            .rects
            .iter()
            .find(|(i, _)| *i == id)
            .map_or_else(|| ui.max_rect().left_top(), |(_, r)| r.left_top());
        let mut done = None;
        let focus = core::mem::take(&mut self.focus);
        egui::Area::new(ui.scope_id().with("eventfull-rename"))
            .fixed_pos(at + vec2(4.0, 4.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                crate::theme::compact(ui);
                let Some(text) = self.editor.renaming_text() else {
                    return;
                };
                let chars = text.chars().count();
                let edit_id = ui.scope_id().with("eventfull-rename-text");
                let edit = egui::TextEdit::singleline(text).id(edit_id).desired_width(160.0).hint_text("name");
                let out = crate::theme::field(ui, |ui| edit.show(ui));
                let resp = out.response;
                if focus {
                    // the whole text selected: typing replaces it
                    resp.request_focus();
                    let mut state = out.state;
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(chars));
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), edit_id);
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    done = Some(false);
                } else if resp.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    done = Some(true);
                }
            });
        if done? {
            EditEvent::of(self.editor.commit_rename(s.store))
        } else {
            EditEvent::of(self.editor.command(s.store, EditCommand::Cancel, &Target::default()))
        }
    }

    /// A card per conflict, at the top right of the lanes: both versions to pick from, or who deleted the item with a
    /// revert.
    fn cards(&mut self, ui: &Ui, s: &Scene<'_>) -> Option<EditEvent> {
        let lanes = s.bodies.iter().map(|(_, r)| *r).reduce(Rect::union)?;
        let mut picked = None;
        for (n, c) in self.editor.conflicts().iter().enumerate() {
            let by = self.name(c.by());
            let pos = lanes.right_top() + vec2(-CARD_PX - 8.0, 8.0 + 76.0 * n as f32);
            egui::Area::new(ui.scope_id().with(("eventfull-conflict", n)))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        crate::theme::compact(ui);
                        ui.set_width(CARD_PX);
                        match c {
                            Conflict::Edited { mine, theirs, .. } => {
                                ui.label(format!("changed by {by} since you read it"));
                                ui.horizontal(|ui| {
                                    let mine_text = mine.as_ref().map_or_else(|| "delete".to_owned(), version_text);
                                    if ui.button(format!("Keep mine: {mine_text}")).clicked() {
                                        picked = Some((n, Pick::Mine));
                                    }
                                    if ui.button(format!("Keep theirs: {}", version_text(theirs))).clicked() {
                                        picked = Some((n, Pick::Theirs));
                                    }
                                });
                            }
                            Conflict::Deleted { .. } => {
                                ui.label(format!("deleted by {by}"));
                                ui.horizontal(|ui| {
                                    if ui.button("Revert").clicked() {
                                        picked = Some((n, Pick::Mine));
                                    }
                                    if ui.button("Dismiss").clicked() {
                                        picked = Some((n, Pick::Theirs));
                                    }
                                });
                            }
                        }
                    });
                });
        }
        let (n, pick) = picked?;
        Some(match self.editor.pick(s.store, n, pick) {
            Ok(Some(at)) => EditEvent::Made(at),
            Ok(None) => return None,
            Err(e) => EditEvent::Refused(e.to_string()),
        })
    }
}

/// Where a key's edit lands this frame: the selection's range, the hovered `item` with its span on the view's clock, the
/// cursor.
pub(super) fn target(view: &ViewState, item: Option<(ItemRef, TickSpan)>) -> Target {
    Target { cursor: view.cursor(), range: view.selection().range(), item }
}

/// Whether the items layer draws `shown`: not a comment, which the commentary lane draws, and nothing of a comment
/// thread's but the focused one's (MRK-5); a clip always, whatever group it belongs to (TL-163).
fn drawn(shown: &ShownItem, focused: Option<EntryRef>) -> bool {
    match shown.payload {
        UserPayload::Comment(_) => false,
        UserPayload::Clip(_) => true,
        _ => shown.item.parent.is_none_or(|p| Some(p) == focused),
    }
}

/// The row an item is drawn on and where it is along it; none when it is not on screen or not on the view's clock.
fn place_on(s: &Scene<'_>, place: &Place, track: Option<TrackId>, clock: eventfull_core::ClockKey) -> Option<(Rect, f64, f64)> {
    if clock != s.view.clock().key() {
        return None;
    }
    let row = match track {
        Some(t) => s.bodies.iter().find(|(b, _)| b.track == t).map(|(_, r)| *r)?,
        None => s.bodies.iter().map(|(_, r)| *r).reduce(Rect::union)?,
    };
    let (a, b) = along_range(s, place)?;
    Some((row, a, b))
}

/// Where a drawing is drawn on its row: along by its span, past the axis' ends too, so a drawing the window cuts keeps
/// its proportions; across from y 0 to 1, on a series lane by the values it names (TL-207), else down the row.
#[derive(Debug, Clone, Copy)]
struct DrawingRoom {
    along: (f64, f64),
    across: Option<(f32, f32)>,
}

/// The room of `shown` on `anchor`'s row when it is a drawing on the view's clock.
fn drawing_room(s: &Scene<'_>, shown: &ShownItem, anchor: &eventfull_core::AnchorOwned) -> Option<DrawingRoom> {
    let UserPayload::Drawing(d) = &shown.payload else { return None };
    let Place::Span(span) = anchor.place else { return None };
    let clock = s.view.clock();
    let a = super::shape::along_free(s.axis, s.axis.offset_of(clock, span.start())?);
    let b = super::shape::along_free(s.axis, s.axis.offset_of(clock, span.end())?);
    let across = match (
        d.values,
        anchor
            .on
            .track()
            .and_then(|t| s.lanes.range(LaneTrack::of(t)..).next().filter(|(l, _)| l.track == t).map(|(_, b)| b)),
    ) {
        #[expect(clippy::cast_possible_truncation, reason = "points on the screen")]
        (Some(v), Some(LaneBody::Series(lane))) => lane.across_of((v.top, v.bottom)).map(|(c0, c1)| (c0 as f32, c1 as f32)),
        _ => None,
    };
    Some(DrawingRoom { along: (a, b), across })
}

/// Where `place` lies along the axis, held to it; none when it lies wholly off one end.
fn along_range(s: &Scene<'_>, place: &Place) -> Option<(f64, f64)> {
    let (t0, t1) = match place {
        Place::At(t) => (*t, *t),
        Place::Span(sp) => (sp.start(), sp.end()),
        Place::Unknown(_) => return None,
    };
    span_along(s.axis, s.view.clock(), t0, t1)
}

/// Where ticks `t0` to `t1` of `clock` lie along `axis`, held to it; none when they lie wholly off one end.
pub(super) fn span_along(axis: &TimeAxis, clock: &eventfull_time::Clock, t0: Tick, t1: Tick) -> Option<(f64, f64)> {
    let s0 = axis.offset_of(clock, t0)?;
    let s1 = axis.offset_of(clock, t1)?;
    if s1.get() < axis.start().get() || s0.get() > axis.end().get() {
        return None;
    }
    Some((axis.along_clamped(s0), axis.along_clamped(s1)))
}

/// Points along the axis at tick `t` of the view's clock, held to it.
fn along_of(s: &Scene<'_>, t: Tick) -> Option<f64> {
    s.axis.offset_of(s.view.clock(), t).map(|sec| s.axis.along_clamped(sec))
}

/// Points along the axis of screen point `p` in a lane body or another strip along time `row`.
pub(super) fn along_in(o: Orientation, row: Rect, p: Pos2) -> f64 {
    f64::from(match o {
        Orientation::Horizontal => p.x - row.left(),
        Orientation::Vertical => p.y - row.top(),
    })
}

/// The fraction of the row's thickness at screen point `p`, held to 0..=1.
fn across_fraction(o: Orientation, row: Rect, p: Pos2) -> f64 {
    let (at, len) = match o {
        Orientation::Horizontal => (p.y - row.top(), row.height()),
        Orientation::Vertical => (p.x - row.left(), row.width()),
    };
    if len <= 0.0 { 0.0 } else { f64::from((at / len).clamp(0.0, 1.0)) }
}

/// The tick of the view's clock at screen point `p` in a lane body `row`.
fn tick_at(s: &Scene<'_>, row: Rect, p: Pos2) -> Option<Tick> {
    let sec = s.axis.offset_at(along_in(s.o, row, p));
    s.view.window().tick_at(s.view.clock(), sec, Rounding::NearestEven).ok()
}

/// What a screen reader and a test call an item.
fn item_label(shown: &ShownItem) -> String {
    payload_label(&shown.payload)
}

/// What a screen reader and a test call an item of `payload`.
fn payload_label(payload: &UserPayload) -> String {
    match payload {
        UserPayload::Marker(m) if m.kind == MarkerKind::Flag => format!("flag {}", m.name),
        UserPayload::Marker(m) => format!("marker {}", m.name),
        UserPayload::Label(l) => format!("label {}", l.text),
        UserPayload::Grade(g) => format!("grade {:+}", g.score),
        UserPayload::Drawing(_) => "drawing".to_owned(),
        UserPayload::Comment(_) => "comment".to_owned(),
        UserPayload::Clip(c) => format!("clip {}", c.name),
        UserPayload::Other => "user item".to_owned(),
    }
}

/// A version of an item in a conflict card: its text, else where it is.
fn version_text(item: &eventfull_core::UserItemOwned) -> String {
    let payload = UserPayload::of(&item.payload);
    match (payload.text(), item.anchor().map(|a| a.place)) {
        (Some(t), _) if !t.is_empty() => format!("\u{201c}{t}\u{201d}"),
        (_, Some(Place::At(t))) => format!("at {}", t.0),
        (_, Some(Place::Span(sp))) => format!("{}..{}", sp.start().0, sp.end().0),
        (_, Some(Place::Unknown(_)) | None) => "this version".to_owned(),
    }
}

/// The colour of an item drawn on the lane of `track`: its own, else a clip has its lane's, so that none looks selected
/// before it is, and any other item its kind's.
fn colour_on(s: &Scene<'_>, payload: &UserPayload, track: Option<TrackId>) -> Color32 {
    if let (UserPayload::Clip(ClipOwned { colour: None, .. }), Some(track)) = (payload, track)
        && let Some((_, hue)) = s.colours.range(LaneTrack::of(track)..).next().filter(|(lane, _)| lane.track == track)
    {
        return s.theme.colors.lane(hue.colour);
    }
    colour_of(s.theme, payload)
}

/// The colour of an item: its own, else its kind's.
fn colour_of(theme: &Theme, payload: &UserPayload) -> Color32 {
    let own = |c: Option<eventfull_core::Colour>| c.map(|c| Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a));
    let c = &theme.colors;
    match payload {
        UserPayload::Marker(m) => own(m.colour).unwrap_or(match m.kind {
            MarkerKind::Bookmark => c.accent,
            MarkerKind::Issue => c.error,
            MarkerKind::Flag => c.warn,
            MarkerKind::Note | MarkerKind::Unknown(_) => c.ink2,
        }),
        UserPayload::Label(l) => own(l.colour).unwrap_or(c.ink2),
        UserPayload::Grade(g) if g.score > 0 => c.accent,
        UserPayload::Grade(g) if g.score < 0 => c.error,
        UserPayload::Drawing(d) => own(d.colour).unwrap_or(c.accent),
        UserPayload::Comment(_) => c.accent,
        UserPayload::Clip(clip) => own(clip.colour).unwrap_or(c.ink2),
        UserPayload::Grade(_) | UserPayload::Other => c.ink3,
    }
}

/// Paints one item on `frame` from `a` to `b` along: a line or a band, its text, a pennant for a flag, a badge for a
/// grade, a drawing's shape, all in `colour`; outlined when selected.
fn paint_item(
    painter: &egui::Painter,
    theme: &Theme,
    frame: &Frame,
    (a, b): (f64, f64),
    shown: &ShownItem,
    (selected, colour, room): (bool, Color32, DrawingRoom),
) {
    let thick = frame.thick();
    let font = theme.caption_font();
    if let UserPayload::Drawing(d) = &shown.payload {
        let (a0, b0) = room.along;
        let width = (b0 - a0).max(1.0);
        let (c0, c1) = room.across.unwrap_or((0.0, thick));
        let painter = painter.with_clip_rect(painter.clip_rect().intersect(frame.rect));
        paint_drawing(&painter, d, colour, &|x, y| frame.pt(a0 + x * width, c0 + (y as f32) * (c1 - c0)));
    } else if b - a < 1.0 {
        painter.line_segment([frame.sharp(a, 0.0), frame.sharp(a, thick)], Stroke::new(1.5, colour));
        if shown.payload.is_flag() {
            let tip = frame.pt(a, 0.0);
            let pennant = vec![tip, tip + vec2(9.0, 4.0), tip + vec2(0.0, 8.0)];
            painter.add(Shape::convex_polygon(pennant, colour, Stroke::NONE));
        }
    } else if let UserPayload::Clip(_) = &shown.payload {
        // the clip lane draws its pictures or waveform under the frame
        let band = frame.rect(a, b, 0.0, thick);
        painter.rect_filled(band, 2.0, colour.gamma_multiply(CLIP_TINT));
        painter.rect_stroke(band, 2.0, Stroke::new(1.0, colour), egui::StrokeKind::Inside);
    } else {
        let band = frame.rect(a, b, 0.0, thick);
        painter.rect_filled(band, 0.0, colour.gamma_multiply(0.18));
        for at in [a, b] {
            painter.line_segment([frame.sharp(at, 0.0), frame.sharp(at, thick)], Stroke::new(1.0, colour));
        }
    }
    let text = match &shown.payload {
        UserPayload::Grade(g) => format!("{:+}", g.score),
        UserPayload::Clip(c) => c.name.clone(),
        p => p.text().unwrap_or_default().to_owned(),
    };
    if !text.is_empty() {
        let at = painter.text(frame.pt(a, 0.0) + vec2(3.0, 10.0), Align2::LEFT_TOP, text, font, theme.colors.ink);
        // a linked clip's name is underlined, as editors mark linked picture and sound
        if matches!(shown.payload, UserPayload::Clip(_)) && shown.item.anchors.len() > 1 {
            painter.line_segment([at.left_bottom(), at.right_bottom()], Stroke::new(1.0, theme.colors.ink));
        }
    }
    if selected {
        let r = frame.rect(a - 2.0, b + 2.0, 0.0, thick);
        painter.rect_stroke(r, 2.0, Stroke::new(1.5, theme.colors.accent), egui::StrokeKind::Outside);
    }
}

/// Paints `drawing` in `colour`, its points placed by `to_screen` from fractions of its surface.
pub fn paint_drawing(painter: &egui::Painter, drawing: &DrawingOwned, colour: Color32, to_screen: &dyn Fn(f64, f64) -> Pos2) {
    let pt = |p: &eventfull_core::Point| {
        let (x, y) = p.fractions();
        to_screen(x, y)
    };
    let width = f32::from(drawing.width);
    let stroke = Stroke::new(width.max(1.0), colour);
    match &drawing.shape {
        ShapeOwned::Stroke(points) => {
            painter.add(Shape::line(points.iter().map(pt).collect(), stroke));
        }
        ShapeOwned::Rect { a, b } => {
            let r = Rect::from_two_pos(pt(a), pt(b));
            if drawing.width == 0 {
                painter.rect_filled(r, 0.0, colour);
            } else {
                painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
            }
        }
        ShapeOwned::Ellipse { a, b } => {
            let r = Rect::from_two_pos(pt(a), pt(b));
            if drawing.width == 0 {
                painter.add(Shape::ellipse_filled(r.center(), r.size() / 2.0, colour));
            } else {
                painter.add(Shape::ellipse_stroke(r.center(), r.size() / 2.0, stroke));
            }
        }
        ShapeOwned::Arrow { from, to } => painter.arrow(pt(from), pt(to) - pt(from), stroke),
        // egui fills convex paths only: a lasso, filled or not, is drawn as its outline
        ShapeOwned::Lasso(points) => {
            painter.add(Shape::closed_line(points.iter().map(pt).collect(), stroke));
        }
        ShapeOwned::Unknown(_) => {}
    }
}

/// Paints `drawing`, made on a picture track, over the frame shown in `frame_rect`: a host's frame view draws the
/// blur boxes and marks of a picture this way.
pub fn paint_on_picture(painter: &egui::Painter, theme: &Theme, frame_rect: Rect, drawing: &DrawingOwned) {
    let colour = colour_of(theme, &UserPayload::Drawing(drawing.clone()));
    let to = |x: f64, y: f64| frame_rect.min + vec2(x as f32 * frame_rect.width(), y as f32 * frame_rect.height());
    paint_drawing(painter, drawing, colour, &to);
}
