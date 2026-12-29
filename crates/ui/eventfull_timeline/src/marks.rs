//! The marks of a window's pass (TL-381): its input and why it is drawn, for a trace of the app's own work.
//!
//! The timeline marks its own frames, layouts and painters, and [input] before each frame; a host that draws more than
//! timelines calls [input] first in its pass, and [repaint_causes] once a pass. All cost a load and a comparison each
//! while `logweaver_marks`' filter does not select them.

use egui::{Context, Event, Id};
use logweaver_marks::{ArgKind, Callsite, Field, Level, Privacy};

static INPUT: Callsite = Callsite::instant("timeline.input")
    .with_level(Level::Info)
    .with_fields(&[Field::new("kind", ArgKind::Str).with_privacy(Privacy::Plain)])
    .at(module_path!(), file!(), line!());

static REPAINT: Callsite = Callsite::instant("timeline.repaint")
    .with_level(Level::Info)
    .with_fields(&[
        Field::new("file", ArgKind::Str),
        Field::new("line", ArgKind::U64),
        Field::new("reason", ArgKind::Str),
    ])
    .at(module_path!(), file!(), line!());

/// Marks each input event of the pass `ctx` draws as an instant `timeline.input`, once a pass however often it is called.
///
/// An event's mark says its kind alone: what was typed, pasted or pressed is never recorded.
pub fn input(ctx: &Context) {
    if !INPUT.is_on() {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    let key = Id::unique("eventfull-input-marked").with(ctx.viewport_id());
    let last = ctx.data_mut(|d| d.get_temp_mut_or_default::<Option<u64>>(key).replace(pass));
    if last == Some(pass) {
        return;
    }
    ctx.input(|i| {
        for event in &i.events {
            logweaver_marks::instant(&INPUT).str(0, kind(event));
        }
    });
}

/// Marks why egui draws this pass of `ctx`, each cause it kept as an instant `timeline.repaint` with the place that
/// asked and its reason. For the host of a window to call once a pass.
///
/// egui hands its causes out as a new list: while these marks are on, a pass with a cause allocates that list.
pub fn repaint_causes(ctx: &Context) {
    if !REPAINT.is_on() {
        return;
    }
    for cause in ctx.repaint_causes() {
        logweaver_marks::instant(&REPAINT)
            .str(0, cause.file)
            .u64(1, u64::from(cause.line))
            .str(2, &cause.reason);
    }
}

/// What `event` is, without what it carries.
const fn kind(event: &Event) -> &'static str {
    match event {
        Event::Copy => "copy",
        Event::Cut => "cut",
        Event::Paste(_) => "paste",
        Event::PasteImage(_) => "paste.image",
        Event::MiddleClickPaste { .. } => "paste.middle",
        Event::Text(_) => "text",
        Event::Key { .. } => "key",
        Event::ModifiersChanged(_) => "modifiers",
        Event::PointerMoved(_) => "pointer.move",
        Event::MouseMoved(_) => "mouse.move",
        Event::PointerButton { .. } => "pointer.button",
        Event::PointerGone => "pointer.gone",
        Event::Zoom(_) => "zoom",
        Event::Rotate(_) => "rotate",
        Event::Ime(_) => "ime",
        Event::Touch { .. } => "touch",
        Event::MouseWheel { .. } => "wheel",
        Event::WindowFocused(_) => "focus",
        Event::AccessKitActionRequest(_) => "accesskit",
    }
}
