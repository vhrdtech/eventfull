//! The runs a track is shown from: its layers, who owns each stretch, and its holes.

use eventfull_store::{LayerView, Missing, TrackState};
use eventfull_view::holes::{missing_text, why_text};
use eventfull_view::inspect::time::Clocks;
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::names::{RunName, TrackName};
use crate::page::{Rows, page};
use crate::range::Span;
use crate::source::{Makers, Project, View};
use crate::times::Times;

/// The most layers listed, the newest first.
const LAYERS_MAX: usize = 200;
/// The most holes listed.
const HOLES_MAX: usize = 200;

/// Which track's layers, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayersArgs {
    /// The track.
    pub track: String,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// The most rows of the coverage.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// The answer to the question `layers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayersAnswer {
    /// The track.
    pub track: TrackName,
    /// The name of its clock.
    pub clock: String,
    /// Its layers, the newest first: a newer one lies over an older one.
    pub layers: Vec<LayerRow>,
    /// Older layers not listed.
    pub layers_left: u64,
    /// Which run owns each stretch of the range, in order.
    pub coverage: Rows<CoverRow>,
    /// The holes of the range: stretches a run owns and gives no data in.
    pub holes: Vec<HoleRow>,
    /// Holes not listed.
    pub holes_left: u64,
}

/// A layer: a run shown on the track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayerRow {
    /// The run.
    pub run: RunName,
    /// The program that wrote it.
    pub maker: String,
    /// Whether it is being written.
    pub writing: bool,
    /// What it gives: `all its data`, or why not.
    pub state: String,
    /// The part of the run that was put on the track; none for all of it.
    pub part: Option<Span>,
    /// Where it reaches; none where it holds nothing.
    pub reach: Option<Span>,
    /// Whether another layer was put at the same time, neither being the newer one.
    pub concurrent: bool,
}

/// A stretch of a track and the run that owns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoverRow {
    /// The stretch.
    pub span: Span,
    /// The run; none where no layer reaches.
    pub run: Option<RunName>,
    /// What the run gives there; `no run` where none does.
    pub state: String,
}

/// A stretch without data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HoleRow {
    /// The stretch.
    pub span: Span,
    /// The run it is a hole of.
    pub run: RunName,
    /// Why, in a sentence.
    pub why: String,
}

/// What a run in `state` gives, in words.
pub(crate) fn state_text(state: TrackState) -> String {
    let lacks = |m: Missing| missing_text(m).to_owned();
    match state {
        TrackState::Present => "all its data".to_owned(),
        TrackState::Partial { why, .. } => format!("late items may be missing: its backfill run {}", missing_text(why)),
        TrackState::Missing(m) => format!("nothing: the run {}", lacks(m)),
        TrackState::Pruned => "summaries only: its data was pruned".to_owned(),
    }
}

/// `layer` of a track of `project`: its part on the source's clock, else the one it was put on, its reach as `times`
/// tells it.
fn row(view: &View<'_>, project: &Project<'_>, makers: &mut Makers, (times, clocks): (&Times, &Clocks), layer: &LayerView) -> LayerRow {
    LayerRow {
        run: project.runs.of(layer.run),
        maker: makers.of(project, layer.run),
        writing: project.is_live(layer.run),
        state: state_text(layer.state),
        part: layer.range.map(|r| Times::of(view, layer.run, clocks.get(r.clock).cloned()).span(r.span)),
        reach: layer.reach.map(|r| times.span(r)),
        concurrent: layer.concurrent,
    }
}

pub(crate) fn answer(view: &View<'_>, args: &LayersArgs) -> Result<LayersAnswer, QueryError> {
    let project = view.project("layers")?;
    let all: Vec<_> = project.tracks.facts().map(|f| (f.id, f.display.clone())).collect();
    let chosen = project.chosen(crate::names::find_track(&all, &args.track)?, None)?;
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let clocks = project.clocks();
    let track = project.timeline.track(chosen.id)?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;

    let mut makers = Makers::default();
    let layers: Vec<LayerRow> = track
        .layers
        .iter()
        .rev()
        .take(LAYERS_MAX)
        .map(|l| row(view, project, &mut makers, (&times, &clocks), l))
        .collect();
    let mut covered = track.coverage(asked);
    // before the first layer and after the last one there is nothing to tell
    covered.retain(|c| c.owner.is_some() || (c.span.start().0 != i64::MIN && c.span.end().0 != i64::MAX));
    let coverage = page(&covered, (args.limit, args.cursor.as_deref()), |c| {
        Ok(CoverRow {
            span: times.span(c.span),
            run: c.owner.map(|o| project.runs.of(o.run)),
            state: c.owner.map_or_else(|| "no run".to_owned(), |o| state_text(o.state)),
        })
    })?;
    let holes = track.holes(Some(asked));
    Ok(LayersAnswer {
        clock: times.name(),
        layers_left: (track.layers.len() - layers.len()) as u64,
        layers,
        coverage,
        holes_left: holes.len().saturating_sub(HOLES_MAX) as u64,
        holes: holes
            .iter()
            .take(HOLES_MAX)
            .map(|h| HoleRow {
                span: times.span(h.span),
                run: project.runs.of(h.run),
                why: crate::text::line(&why_text(&h.why)),
            })
            .collect(),
        track: chosen.name,
    })
}
