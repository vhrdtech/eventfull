//! What a track's numbers say of an orientation (TL-389): its convention, kept with the project or told by the numbers'
//! names, and the icons that draw it.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{PathValueOwned, RunId, TrackId};
use eventfull_orientation::{Axis, FormOwned, NamedPart, OrientationOwned, SourceOwned, TrackOrientationsOwned, path_of, recognise};
use eventfull_store::{ClockGraph, LaneTrack, Store, TrackFacts, TrackShape, Tracks};
use eventfull_time::{ClockKey, ClockMap};
use eventfull_view::decode::Decoders;
use eventfull_view::icons::{FieldReads, IconTrack, OrientationIcon, OrientationPart, orientation_parts};

use super::layout::icon_track;
use super::reads::{LaneError, Readers};

/// The numbers of three angles, the fewest that say an orientation.
const PARTS_MIN: usize = 3;
/// The numbers of tracks beside a track offered with its own.
const BESIDE_MAX: usize = 64;

/// What a track's numbers say of an orientation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LaneOrientation {
    /// The value it was read from, at the track's path in the project.
    value: Option<PathValueOwned>,
    /// The convention kept with the project, or why it does not read; none where none is kept.
    pub stored: Option<Result<TrackOrientationsOwned, String>>,
    /// What the names of its numbers say by themselves.
    recognised: Vec<OrientationOwned>,
    /// The numbers it can be made from: the track's own, and those of the tracks beside it where it has too few.
    pub parts: Vec<OrientationPart>,
    /// Draws the first orientation in force; none where there is none.
    pub icon: Option<Arc<OrientationIcon>>,
}

impl LaneOrientation {
    /// The orientations in force; empty where the track is not drawn as one.
    pub(crate) fn in_force(&self) -> &[OrientationOwned] {
        match &self.stored {
            _ if self.icon.is_none() => &[],
            Some(Ok(stored)) => &stored.orientations,
            _ => &self.recognised,
        }
    }

    /// The orientation a person starts from: what the names say, else the numbers in their order. None for too few of them.
    pub(crate) fn guess(&self) -> Option<OrientationOwned> {
        if let Some(first) = recognise(&self.parts.iter().map(|p| p.part.clone()).collect::<Vec<_>>()).into_iter().next() {
            // the only one kept needs no name to tell it apart
            return Some(OrientationOwned { name: String::new(), ..first });
        }
        let sources: Vec<SourceOwned> = self.parts.iter().map(|p| p.part.source.clone()).collect();
        Some(OrientationOwned::of(form_of(FormKind::fitting(sources.len())?, &sources)?))
    }

    /// The convention in words, for the lane's info: `wxyz, body to world, Z up`, each orientation by its name where there are
    /// several. None where nothing is kept or told.
    pub(crate) fn words(&self) -> Option<String> {
        let one = |o: &OrientationOwned| {
            if o.name.is_empty() {
                o.words()
            } else {
                format!("{}: {}", o.name, o.words())
            }
        };
        let words: Vec<String> = self.in_force().iter().map(one).collect();
        (!words.is_empty()).then(|| words.join("; "))
    }

    /// Why the convention kept with the project does not read.
    pub(crate) fn fault(&self) -> Option<&str> {
        self.stored.as_ref()?.as_ref().err().map(String::as_str)
    }
}

/// The three ways to say an orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormKind {
    Quaternion,
    Angles,
    Matrix,
}

impl FormKind {
    pub(crate) const ALL: [Self; 3] = [Self::Quaternion, Self::Angles, Self::Matrix];

    /// How many numbers it takes.
    pub(crate) fn numbers(self) -> usize {
        match self {
            Self::Quaternion => 4,
            Self::Angles => PARTS_MIN,
            Self::Matrix => 9,
        }
    }

    /// The likeliest of a track of `count` numbers.
    fn fitting(count: usize) -> Option<Self> {
        match count {
            0..PARTS_MIN => None,
            PARTS_MIN => Some(Self::Angles),
            9 => Some(Self::Matrix),
            _ => Some(Self::Quaternion),
        }
    }

    /// What `form` is; none for one of a newer version.
    pub(crate) fn of(form: &FormOwned) -> Option<Self> {
        match form {
            FormOwned::Quaternion { .. } => Some(Self::Quaternion),
            FormOwned::Angles { .. } => Some(Self::Angles),
            FormOwned::Matrix { .. } => Some(Self::Matrix),
            FormOwned::Unknown(_) => None,
        }
    }
}

/// A form of `kind` that reads the first of `sources`: a quaternion with w first, angles about X, Y and Z, a matrix by rows.
pub(crate) fn form_of(kind: FormKind, sources: &[SourceOwned]) -> Option<FormOwned> {
    let values = sources.get(..kind.numbers())?.to_vec();
    Some(match (kind, values.as_slice()) {
        (FormKind::Quaternion, [w, x, y, z]) => FormOwned::Quaternion { w: w.clone(), x: x.clone(), y: y.clone(), z: z.clone() },
        (FormKind::Quaternion, _) => return None,
        (FormKind::Angles, _) => FormOwned::Angles {
            first: Axis::X,
            second: Axis::Y,
            third: Axis::Z,
            about: eventfull_orientation::About::Fixed,
            unit: None,
            values,
        },
        (FormKind::Matrix, _) => FormOwned::Matrix { values },
    })
}

/// What [Readers] keep of orientations while their runs stay open.
#[derive(Default)]
pub(crate) struct Kept {
    of: BTreeMap<LaneTrack, Arc<LaneOrientation>>,
    /// The decoders [Self::of] was read with.
    decoders: Option<Arc<Decoders>>,
    /// The fields an icon's renderer reads of each run's items, with their paths.
    fields: BTreeMap<(RunId, TrackId), (Vec<String>, Arc<FieldReads>)>,
    /// The graph [Self::maps] were found in.
    graph: Option<Arc<ClockGraph>>,
    /// The map from a lane's clock to an input's, for the data of a run; none where there is none.
    maps: BTreeMap<(RunId, ClockKey, ClockKey), Option<Arc<ClockMap>>>,
}

impl Kept {
    /// The map from clock `from` to `to` for the data of `run`; none where the clocks have none.
    pub(crate) fn map(&mut self, graph: &Arc<ClockGraph>, run: RunId, (from, to): (ClockKey, ClockKey)) -> Option<Arc<ClockMap>> {
        if !self.graph.as_ref().is_some_and(|g| Arc::ptr_eq(g, graph)) {
            self.graph = Some(Arc::clone(graph));
            self.maps.clear();
        }
        let find = || graph.route_for(run, from, to).ok().map(|r| Arc::new(r.map));
        self.maps.entry((run, from, to)).or_insert_with(find).clone()
    }
}

impl Readers<'_> {
    /// What the numbers of `facts`' track say of an orientation, read on first use. `known`, what it was before, stands while
    /// the project keeps the same convention.
    pub(crate) fn orientation(
        &mut self,
        store: &Store,
        (tracks, facts): (&Tracks, &TrackFacts),
        decoders: &Arc<Decoders>,
        known: Option<&Arc<LaneOrientation>>,
    ) -> Result<Arc<LaneOrientation>, LaneError> {
        if !self.orientations.decoders.as_ref().is_some_and(|d| Arc::ptr_eq(d, decoders)) {
            self.orientations.of.clear();
            self.orientations.fields.clear();
            self.orientations.decoders = Some(Arc::clone(decoders));
        }
        if let Some(kept) = self.orientations.of.get(&facts.lane()) {
            return Ok(Arc::clone(kept));
        }
        let value = store.path_value(&path_of(facts.id));
        // one with too few numbers takes those of tracks beside it, which may have come since
        let stands =
            |k: &&Arc<LaneOrientation>| k.value == value && k.parts.iter().filter(|p| p.part.source.track.is_none()).count() >= PARTS_MIN;
        let read = match known.filter(stands) {
            Some(known) => Arc::clone(known),
            None => Arc::new(self.read_orientation(store, (tracks, facts), decoders, value)?),
        };
        self.orientations.of.insert(facts.lane(), Arc::clone(&read));
        Ok(read)
    }

    fn read_orientation(
        &mut self,
        store: &Store,
        (tracks, facts): (&Tracks, &TrackFacts),
        decoders: &Arc<Decoders>,
        value: Option<PathValueOwned>,
    ) -> Result<LaneOrientation, LaneError> {
        let (track, own) = self.parts_of(store, facts, decoders)?;
        let recognised = recognise(&own.iter().map(|p| p.part.clone()).collect::<Vec<_>>());
        let mut parts = own;
        if parts.len() < PARTS_MIN {
            parts = self.parts_beside(store, (tracks, facts), decoders, parts);
        }
        let stored = value.as_ref().map(|v| stored_in(v, tracks, facts));
        let draws = match &stored {
            Some(Ok(stored)) => stored.orientations.first(),
            Some(Err(_)) => None,
            // a renderer the host registered for the track is its own answer
            None if decoders.has_icons(&track) => None,
            None => recognised.first(),
        };
        let mut units: Vec<OrientationPart> = parts.clone();
        for id in draws.iter().flat_map(|o| o.form.sources()).filter_map(|s| s.track) {
            let is_there = units.iter().any(|p| p.part.source.track == Some(id));
            if !is_there && let Some(f) = other(tracks, facts, id) {
                units.extend(self.parts_of(store, f, decoders)?.1.into_iter().map(|p| p.of(id)));
            }
        }
        let radians = |s: &SourceOwned| units.iter().find(|p| p.part.source == *s)?.radians;
        let icon = draws.map(|o| Arc::new(OrientationIcon::new(o.clone(), facts.id, radians)));
        Ok(LaneOrientation { value, stored, recognised, parts, icon })
    }

    /// What renderers know of `facts`' track, and its numbers.
    fn parts_of(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        decoders: &Arc<Decoders>,
    ) -> Result<(IconTrack, Vec<OrientationPart>), LaneError> {
        let described = self.described(store, facts.run)?;
        let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
        let track = icon_track(decoders, facts, IconTrack::of_def(def));
        let parts = if IconTrack::drawable(def) {
            orientation_parts(def, &track, (&described.bundles, &|version| decoders.known_types().resolve(version)))
        } else {
            Vec::new()
        };
        Ok((track, parts))
    }

    /// `own`, the numbers of `facts`' track, and those of the series beside it: under the same parent, of as few channels.
    /// Each is named by its track.
    fn parts_beside(
        &mut self,
        store: &Store,
        (tracks, facts): (&Tracks, &TrackFacts),
        decoders: &Arc<Decoders>,
        own: Vec<OrientationPart>,
    ) -> Vec<OrientationPart> {
        let few = |f: &TrackFacts| matches!(f.kind, TrackShape::Series { channels } if usize::from(channels) < PARTS_MIN);
        if !few(facts) {
            return own;
        }
        let parent = |f: &TrackFacts| f.path.split_last().map(|(_, parent)| parent.to_vec());
        let beside = tracks.stored_tracks().filter(|f| {
            f.id != facts.id && f.project == facts.project && few(f) && parent(f) == parent(facts) && f.dimensions == facts.dimensions
        });
        let mut parts: Vec<OrientationPart> = own.into_iter().map(|p| named_by(p, facts)).collect();
        for f in beside {
            // a track whose run does not read has no numbers to offer
            let Ok((_, theirs)) = self.parts_of(store, f, decoders) else {
                continue;
            };
            parts.extend(theirs.into_iter().map(|p| named_by(p.of(f.id), f)));
            if parts.len() >= BESIDE_MAX {
                break;
            }
        }
        parts
    }

    /// The numbers at `paths` of the items of `facts`' track, by its layers.
    pub(super) fn field_reads(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        (paths, decoders): (&[String], &Arc<Decoders>),
    ) -> Result<Vec<Arc<FieldReads>>, LaneError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // the layers are known once they are read
        self.reads(store, facts)?;
        let runs: Vec<RunId> = self.layer_runs(facts).collect();
        let mut out = Vec::with_capacity(runs.len());
        for run in runs {
            let key = (run, facts.id);
            if let Some((_, kept)) = self.orientations.fields.get(&key).filter(|(of, _)| of == paths) {
                out.push(Arc::clone(kept));
                continue;
            }
            let described = self.described(store, run)?;
            let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
            let read = FieldReads::new(def, &described.bundles, paths, &|version| decoders.known_types().resolve(version));
            let read = Arc::new(read);
            self.orientations.fields.insert(key, (paths.to_vec(), Arc::clone(&read)));
            out.push(read);
        }
        Ok(out)
    }
}

/// The convention `value` holds for `facts`' track, checked against the series it reads; else why it cannot be used.
fn stored_in(value: &PathValueOwned, tracks: &Tracks, facts: &TrackFacts) -> Result<TrackOrientationsOwned, String> {
    let stored = TrackOrientationsOwned::read(value).map_err(|e| e.to_string())?;
    let channels = |id: Option<TrackId>| {
        let of = id.map_or(Some(facts), |id| other(tracks, facts, id))?;
        match of.kind {
            TrackShape::Series { channels } => Some(u32::from(channels)),
            _ => None,
        }
    };
    stored.check_channels(channels).map_err(|e| e.to_string())?;
    Ok(stored)
}

/// The track `id` as a lane beside `facts`' reads it: of the same project.
fn other<'t>(tracks: &'t Tracks, facts: &TrackFacts, id: TrackId) -> Option<&'t TrackFacts> {
    tracks.stored_tracks().find(|f| f.id == id && f.project == facts.project)
}

/// `part` named by its track `facts`: `yaw`, or `angles.yaw` for a channel of its own name.
fn named_by(part: OrientationPart, facts: &TrackFacts) -> OrientationPart {
    let track = facts.path.last().map_or("", String::as_str);
    let name = match part.part.name.as_str() {
        "" => track.to_owned(),
        channel => format!("{track}.{channel}"),
    };
    OrientationPart { part: NamedPart { name, ..part.part }, ..part }
}
