//! The lanes' filters in the widget (TL-387): set by the host, read against each list, and the jumps to their matches.

use eventfull_core::ItemRef;
use eventfull_store::LaneTrack;
use eventfull_time::{Moment, Tick};
use eventfull_view::filter::{FilterState, LaneFilter, MatchEnds, NoMatch};
use eventfull_view::{Direction, MomentSpan, ViewState};

use super::Timeline;
use super::layers::Part;
use super::list::Request;
use super::list::filters::FilterAsk;

impl Timeline {
    /// Draws `track`'s lane by `filter` from the next frame on: what matches as it is, the rest dimmed, what is not
    /// judged yet apart from both. None draws all as it is.
    ///
    /// The host gives each newer snapshot of a result here, as it comes from its worker: the frame then reads the
    /// verdicts of what it draws and lays nothing out again. The filter is not part of the layout and is not saved. The
    /// lane of a number in a track's items and the one of a layer drawn over another lane have filters of their own.
    /// [Self::filter_state] says what became of it.
    pub fn set_filter(&mut self, track: impl Into<LaneTrack>, filter: Option<LaneFilter>) {
        match filter {
            Some(f) => self.filters.insert(track.into(), f),
            None => self.filters.remove(&track.into()),
        };
    }

    /// The filter of `track`'s lane, as last set.
    pub fn filter(&self, track: impl Into<LaneTrack>) -> Option<&LaneFilter> {
        self.filters.get(&track.into())
    }

    /// What became of the filter of `track`'s lane as last drawn: its count of matches, or why the lane does not take it.
    /// None without a filter, and for a lane that was not in sight.
    pub fn filter_state(&self, track: impl Into<LaneTrack>) -> Option<&FilterState> {
        self.shown.filters.get(&track.into()).map(|f| &f.state)
    }

    /// The match of `track`'s filter next in `dir`, as [Self::jump_to_match] would go to it: its item, on a lane of
    /// items, and its start on the clock of `view`. For a menu entry or a button that greys out, and for a host's
    /// [step_match](eventfull_view::CommandEnv::step_match).
    ///
    /// A few searches, for a call when it is needed and not for every track in every frame.
    ///
    /// # Errors
    ///
    /// Why there is none, in the words the lane's own disabled button says.
    pub fn find_match(
        &mut self,
        view: &ViewState,
        track: impl Into<LaneTrack>,
        dir: Direction,
    ) -> Result<(Option<ItemRef>, Tick), NoMatch> {
        self.find_match_moment(view, track, dir).map(|(item, at)| (item, at.floor()))
    }

    /// As [Self::find_match], with the exact place of its start: for a host's
    /// [step_match_moment](eventfull_view::CommandEnv::step_match_moment).
    ///
    /// # Errors
    ///
    /// As [Self::find_match].
    pub fn find_match_moment(
        &mut self,
        view: &ViewState,
        track: impl Into<LaneTrack>,
        dir: Direction,
    ) -> Result<(Option<ItemRef>, Moment), NoMatch> {
        let track = track.into();
        let filter = self.filters.get(&track).cloned().ok_or(NoMatch::NoFilter)?;
        let from = view.step_from_moment().map_err(|e| NoMatch::Unread(e.to_string()))?;
        let ask = FilterAsk {
            track,
            filter,
            is_over: self.request.filters.iter().any(|f| f.track == track && f.is_over),
        };
        self.list_layout.follow(&self.store, &mut self.shown);
        let ends = self.list_layout.matches(&self.store, &self.request, (&ask, from), &self.shown)?;
        item_found(&ends, track, dir)
    }

    /// Puts the cursor on the match of `track`'s filter next in `dir` from the cursor, or from the view's middle while the
    /// cursor is out of view, and brings it into view, as the lane's own buttons do. The lane need not be under the
    /// pointer, nor in sight. Answers where the cursor stands now.
    ///
    /// # Errors
    ///
    /// Why it goes nowhere, in the words the lane's own disabled button says; the view stays.
    pub fn jump_to_match(&mut self, view: &mut ViewState, track: impl Into<LaneTrack>, dir: Direction) -> Result<Tick, NoMatch> {
        self.jump_to_match_moment(view, track, dir).map(Moment::floor)
    }

    /// As [Self::jump_to_match], and answers the exact place of the cursor.
    ///
    /// # Errors
    ///
    /// As [Self::jump_to_match].
    pub fn jump_to_match_moment(&mut self, view: &mut ViewState, track: impl Into<LaneTrack>, dir: Direction) -> Result<Moment, NoMatch> {
        let (_, at) = self.find_match_moment(view, track, dir)?;
        view.reveal_moment(MomentSpan::instant(at)).map_err(|e| NoMatch::Unread(e.to_string()))?;
        Ok(at)
    }
}

/// The match of `ends` in `dir` as an item of `track`.
fn item_found(ends: &MatchEnds, track: LaneTrack, dir: Direction) -> Result<(Option<ItemRef>, Moment), NoMatch> {
    let (item, at) = ends.found_moment(dir)?;
    Ok((item.map(|(run, ordinal)| ItemRef { run, track: track.track, ordinal }), at))
}

/// The filter a lane of `track` is drawn by: its own, else that of the track whose run it shows alone.
fn filter_of(filters: &super::Filters, track: LaneTrack) -> Option<&LaneFilter> {
    filters.get(&track).or_else(|| filters.get(&LaneTrack { run: None, ..track }))
}

/// Adds the filters of the parts of a lane, `parts`, to `r`.
pub(super) fn ask_parts(filters: &super::Filters, parts: &[Part], r: &mut Request) {
    let drawn = |p: &&Part| p.drawn;
    for (i, p) in parts.iter().enumerate().filter(|(_, p)| p.drawn) {
        let Some(filter) = filter_of(filters, p.track) else { continue };
        let is_over = parts.iter().take(i).filter(drawn).any(|q| q.across.0 < p.across.1 && p.across.0 < q.across.1);
        r.filters.push(FilterAsk { track: p.track, filter: filter.clone(), is_over });
    }
}
