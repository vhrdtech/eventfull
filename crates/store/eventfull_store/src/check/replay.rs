//! Every entry of a project applied in file order to a model of its own: the state its calls make.
//!
//! A call names an entry of its own track by that entry's ordinal, as its writer counted. A writer whose model lacked
//! calls counted fewer: what its later calls name is found again from the calls it lacked, known by what the indexes
//! listed when it opened the file, and held against what its slots counted.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{CallOwned, EntryRef, EntryTrack, FactRef, ItemEditOwned, OnOwned, ProjectId, ProjectModel, UserItemOwned};
use ww_tape::SessionTag;

use crate::check::scan::{Counts, Found, Scan};
use crate::project::{Failed, Resolve, offer_noted, offer_slots};

/// Bits of an item id its entry's ordinal takes ([EntryRef::item_id]).
const ITEM_SHIFT: u32 = 40;
const ITEM_LOW: u64 = (1 << ITEM_SHIFT) - 1;

/// What a writer's model lacked of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Lacked {
    /// The entries of the track with these ordinals in the file
    Known(BTreeSet<u64>),
    /// This many entries, not known which
    Some(u64),
}

impl Lacked {
    fn len(&self) -> u64 {
        match self {
            Self::Known(gone) => gone.len() as u64,
            Self::Some(n) => *n,
        }
    }
}

/// A call the replay could not apply as its writer meant it.
#[derive(Debug, Clone)]
pub(crate) struct Unsettled {
    /// Its number among the entries found
    pub entry: usize,
    pub why: String,
}

/// The state the entries make.
pub(crate) struct Replay {
    pub model: ProjectModel,
    pub unsettled: Vec<Unsettled>,
    /// The entries of each track in the file, by their number among the entries found
    pub of_track: BTreeMap<EntryTrack, Vec<usize>>,
    /// For each track, what the model lacked that wrote its newest entry
    newest: BTreeMap<EntryTrack, Lacked>,
    /// The entries an open by the indexes lacks now, by their number among the entries found
    passed_over: BTreeSet<usize>,
    /// The entries any open lacked that wrote after them, by their number among the entries found
    lacked_once: BTreeSet<usize>,
    /// Whether an entry states a place an entry before it took: its writer's model lacked the newest calls
    pub places_again: bool,
    /// Places that no entry found has, though one after them has its own
    pub places_gone: u64,
    /// Whether two entries make an item of one id
    ids_again: bool,
    /// Projects the entries name that were not found
    pub not_found: Vec<ProjectId>,
}

/// Apply every entry `scan` found to `start`: an empty model, or the one of the slots before the first entry held.
///
/// An item keeps the id its call states, as an open has it, unless two items took one id: a writer whose model lacked
/// an item gave its id again. Then every item is told by the entry that makes it.
pub(crate) fn replay(scan: &Scan, start: ProjectModel, resolver: Option<&dyn Resolve>, undos: Undos) -> Replay {
    let as_stated = pass(scan, start.clone(), resolver, (ItemIds::Stated, undos));
    if as_stated.ids_again {
        pass(scan, start, resolver, (ItemIds::ByEntry, undos))
    } else {
        as_stated
    }
}

/// How the replay applies an undo, a redo and a revert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undos {
    /// As an open of this build does
    AsOpened,
    /// As older builds did, the state they left ([ProjectModel::apply_as_older_builds])
    AsOlderBuilds,
}

/// How the replay knows an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemIds {
    /// By the id its call states
    Stated,
    /// By the entry that makes it
    ByEntry,
}

fn pass(scan: &Scan, start: ProjectModel, resolver: Option<&dyn Resolve>, (ids, undos): (ItemIds, Undos)) -> Replay {
    let mut failed = Failed::new();
    let mut model = start;
    offer_slots(&mut model, resolver, &mut failed);
    let mut w = Writers {
        scan,
        starts: BTreeMap::new(),
        of_track: BTreeMap::new(),
        lacked: BTreeMap::new(),
        newest: BTreeMap::new(),
        passed_over: BTreeSet::new(),
        open: None,
        ordinals: Vec::with_capacity(scan.entries.len()),
    };
    let mut piece = PieceStart { piece: usize::MAX, entry: 0, model: None };
    let mut unsettled = Vec::new();
    let mut lacked_once = BTreeSet::new();
    let (mut places_again, mut places_gone) = (false, 0);
    let (mut items, mut ids_again) = (BTreeSet::new(), false);
    let mut place_next = model.next_place();
    for (i, found) in scan.entries.iter().enumerate() {
        let entry = &found.entry;
        let track = entry.call.track();
        let ordinal = ordinal_of(model.next_ref(track));
        w.starts.entry(track).or_insert(ordinal);
        if matches!(entry.call, CallOwned::Opened(_)) || w.open != Some(found.session) {
            // a deterministic project's opens all have one session tag
            let first = scan.sessions.get(&found.session).copied().filter(|_| w.open != Some(found.session));
            w.open = Some(found.session);
            w.lacked.clear();
            w.passed_over = piece.passed_over(scan.entries.get(..i).unwrap_or_default(), first.unwrap_or(found.block), entry.place);
            if let Some(counts) = scan.passed_places.get(&i) {
                w.passed_over.extend(w.newest_uncounted(&model, counts, found.piece));
            }
            lacked_once.extend(&w.passed_over);
        }
        if found.piece != piece.piece {
            piece = PieceStart { piece: found.piece, entry: i, model: Some(model.clone()) };
        }
        let counted = found.counted.map(|c| (ordinal + 1).saturating_sub(c));
        let lacked = w.lacked(track, counted);
        w.newest.insert(track, lacked.clone());
        w.lacked.insert(track, lacked);
        w.ordinals.push(ordinal);
        w.of_track.entry(track).or_default().push(i);
        if let Some(p) = entry.place {
            places_again |= p < place_next;
            // a writer whose model took again the calls an earlier one lacked counts them too
            let full = model.next_place();
            let gone = p.saturating_sub(if p >= full { full.max(place_next) } else { place_next });
            // an open passes over more places than the bytes it couldn't read held: what they held is found, or told as damage
            places_gone += if scan.passed_places.contains_key(&i) { 0 } else { gone };
            model.pass_to(p);
            place_next = p + 1;
        }
        let mut entry = entry.clone();
        let names = Names {
            writers: &w,
            project: scan.project,
            at: (track, ordinal),
            found,
            ids,
        };
        for id in items_put(&entry.call) {
            ids_again |= !items.insert(id) && names.makes(id);
        }
        let applied = names.settle(&mut entry.call).and_then(|()| {
            offer_noted(&mut model, &entry.call, resolver, &mut failed);
            let applied = match undos {
                Undos::AsOpened => model.apply_written(entry.wall, &entry),
                Undos::AsOlderBuilds => model.apply_as_older_builds(entry.wall, &entry),
            };
            applied.map_err(|why| format!("the project refuses it: {}", variant(&why)))
        });
        if let Err(why) = applied {
            unsettled.push(Unsettled { entry: i, why });
            model.pass_over(track);
        }
    }
    let mut not_found: BTreeSet<ProjectId> = failed.into_keys().collect();
    not_found.extend(model.unresolved());
    Replay {
        unsettled,
        of_track: w.of_track,
        newest: w.newest,
        passed_over: piece.passed_over(&scan.entries, u64::MAX, None),
        lacked_once,
        places_again,
        places_gone,
        ids_again,
        not_found: not_found.into_iter().collect(),
        model,
    }
}

impl Replay {
    /// The entries of `track` a state lacks that lacks `calls` of them, by their number among those found: as many
    /// as `calls` when they are known, else all they may be.
    pub fn lacking(&self, track: EntryTrack, calls: u64) -> Vec<usize> {
        let entries = self.of_track.get(&track).map_or(&[][..], Vec::as_slice);
        let first = ordinal_of(self.model.next_ref(track)).saturating_sub(entries.len() as u64);
        let numbered = |gone: &BTreeSet<u64>| -> Vec<usize> {
            let nth = |o: &u64| entries.get(usize::try_from(o.checked_sub(first)?).ok()?).copied();
            gone.iter().filter_map(nth).collect()
        };
        let on_track = |gone: &BTreeSet<usize>| entries.iter().copied().filter(|i| gone.contains(i)).collect::<Vec<_>>();
        let mut may = vec![on_track(&self.passed_over)];
        if let Some(Lacked::Known(gone)) = self.newest.get(&track) {
            may.push(numbered(gone));
        }
        // a track no open wrote to after it lacked calls of it
        may.push(on_track(&self.lacked_once));
        may.into_iter().find(|m| m.len() as u64 == calls).unwrap_or_else(|| entries.to_vec())
    }
}

/// The name of `value`'s variant alone.
pub(super) fn variant(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_owned()
}

fn ordinal_of(at: EntryRef) -> u64 {
    match at {
        EntryRef::Fact(f) => f.ordinal,
        EntryRef::Project(p) => p.ordinal,
    }
}

/// The newest piece holding an entry: an open starts from the slots at its start.
struct PieceStart {
    piece: usize,
    /// Its first entry, by its number among the entries found
    entry: usize,
    /// The state before it; none before the first entry
    model: Option<ProjectModel>,
}

impl PieceStart {
    /// The entries of the piece an open lacked, when the file ended with `entries` and before block `at`: those the
    /// indexes hid, those at place `place` or after, which its first entry took again, and those it refused for want
    /// of them.
    fn passed_over(&self, entries: &[Found], at: u64, place: Option<u64>) -> BTreeSet<usize> {
        let mut gone = BTreeSet::new();
        let unseen = |e: &Found| e.hidden_at(at) || place.is_some_and(|p| e.entry.place.is_some_and(|e| e >= p));
        if !entries.iter().skip(self.entry).any(unseen) {
            return gone;
        }
        let Some(mut model) = self.model.clone() else { return gone };
        for (i, found) in entries.iter().enumerate().skip(self.entry) {
            let e = &found.entry;
            if unseen(found) || model.apply_written(e.wall, e).is_err() {
                gone.insert(i);
            }
        }
        gone
    }
}

/// What the models of the project's writers lacked.
struct Writers<'a> {
    scan: &'a Scan,
    /// The ordinal of each track's first entry in the file
    starts: BTreeMap<EntryTrack, u64>,
    of_track: BTreeMap<EntryTrack, Vec<usize>>,
    /// The ordinal of each entry found on its track
    ordinals: Vec<u64>,
    /// Of the open whose entry is being replayed, as its first entry of the track shows it
    lacked: BTreeMap<EntryTrack, Lacked>,
    /// As of each track's newest entry: what the slots lack of it
    newest: BTreeMap<EntryTrack, Lacked>,
    /// The session of that open
    open: Option<SessionTag>,
    /// The entries that open passed over in the newest piece
    passed_over: BTreeSet<usize>,
}

impl Writers<'_> {
    /// The entry of `track` with ordinal `ordinal` in the file, by its number among the entries found.
    fn entry(&self, track: EntryTrack, ordinal: u64) -> Option<usize> {
        let i = ordinal.checked_sub(*self.starts.get(&track)?)?;
        self.of_track.get(&track)?.get(usize::try_from(i).ok()?).copied()
    }

    /// The entries an open lacked that passed over the places of all behind the last one it read, piece `piece` the newest:
    /// as many of each track as `counts`, what its slots counted with its own first entry, are short of `model`, which took
    /// every entry before. None when these are not the newest of the piece: it lacked others too.
    fn newest_uncounted(&self, model: &ProjectModel, counts: &Counts, piece: usize) -> BTreeSet<usize> {
        let mut gone = BTreeSet::new();
        for (track, entries) in &self.of_track {
            let own = u64::from(*track == EntryTrack::Project);
            let counted = counts.get(track).map_or(0, |n| n.saturating_sub(own));
            let short = ordinal_of(model.next_ref(*track)).saturating_sub(counted);
            let short = usize::try_from(short).unwrap_or(usize::MAX);
            gone.extend(entries.iter().rev().take(short));
        }
        let newest = self.ordinals.len() - gone.len();
        let in_piece = self.scan.entries.get(newest).is_some_and(|e| e.piece == piece);
        if in_piece && gone.first() == Some(&newest) {
            gone
        } else {
            BTreeSet::new()
        }
    }

    /// What the model lacked of `track` that wrote `found`; `counted` entries of it, where its slots say.
    fn lacked(&self, track: EntryTrack, counted: Option<u64>) -> Lacked {
        let fits = |l: &Lacked| counted.is_none_or(|n| l.len() == n);
        if let Some(l) = self.lacked.get(&track).filter(|l| fits(l)) {
            return l.clone();
        }
        // what the slots lacked, what the open passed over, or both: whichever has as many entries as the slots after
        // `found` show missing
        let on_track = |i: &&usize| self.scan.entries.get(**i).is_some_and(|e| e.entry.call.track() == track);
        let hidden: BTreeSet<u64> = self.passed_over.iter().filter(on_track).filter_map(|i| self.ordinals.get(*i).copied()).collect();
        let before = self.newest.get(&track).cloned().unwrap_or(Lacked::Known(BTreeSet::new()));
        let mut may = vec![Lacked::Known(BTreeSet::new()), Lacked::Known(hidden.clone()), before.clone()];
        if let Lacked::Known(b) = &before {
            may.push(Lacked::Known(b | &hidden));
        }
        let most = may.iter().map(Lacked::len).max().unwrap_or(0);
        may.retain(fits);
        may.dedup();
        match may.as_slice() {
            [one] => one.clone(),
            [first, rest @ ..] if rest.iter().all(|l| l == first) => first.clone(),
            _ => Lacked::Some(counted.unwrap_or(most)),
        }
    }
}

/// What the names in a call may name.
#[derive(Clone, Copy)]
enum Kind {
    Put,
    Cut,
    KeptStretch,
    Item,
    /// An entry its actor can undo
    Edit,
    Undo,
    Any,
}

impl Kind {
    fn takes(self, call: &CallOwned, same_actor: bool) -> bool {
        match self {
            Self::Put => matches!(call, CallOwned::Put(_)),
            Self::Cut => matches!(call, CallOwned::Cut(_)),
            Self::KeptStretch => matches!(call, CallOwned::KeptStretch(_)),
            Self::Item => matches!(call, CallOwned::PutItem(_) | CallOwned::PutItems(_)) || !call.item_edits().is_empty(),
            Self::Edit => same_actor && !matches!(call, CallOwned::Undo(_) | CallOwned::Redo(_)),
            Self::Undo => same_actor && matches!(call, CallOwned::Undo(_)),
            Self::Any => true,
        }
    }
}

/// The entries call `found`, at ordinal `at` of its track in the file, names: as its writer counted them.
struct Names<'a> {
    writers: &'a Writers<'a>,
    project: Option<ProjectId>,
    at: (EntryTrack, u64),
    found: &'a Found,
    ids: ItemIds,
}

/// The ids of the items `call` puts, new or replaced.
fn items_put(call: &CallOwned) -> Vec<EntryRef> {
    match call {
        CallOwned::PutItem(i) => vec![i.id],
        CallOwned::PutItems(p) => p.items.iter().map(|i| i.item.id).collect(),
        _ => {
            let put = |e: &ItemEditOwned| match e {
                ItemEditOwned::Put(i) => Some(i.id),
                _ => None,
            };
            call.item_edits().iter().filter_map(put).collect()
        }
    }
}

impl Names<'_> {
    /// Whether the call is the one that makes item `id`, by a writer whose model lacked calls: the id counts its own
    /// entry as that writer did.
    fn makes(&self, id: EntryRef) -> bool {
        let lacked = self.writers.lacked(self.at.0, None).len();
        let of_track = match id {
            EntryRef::Fact(f) => self.at.0 == EntryTrack::Facts(f.run),
            EntryRef::Project(p) => self.at.0 == EntryTrack::Project && Some(p.project) == self.project,
        };
        lacked > 0 && of_track && (ordinal_of(id) & ITEM_LOW) + lacked == self.at.1
    }

    /// Change every ordinal `call` names to the one the entry meant has in the file. The error says which can't be
    /// told.
    fn settle(&self, call: &mut CallOwned) -> Result<(), String> {
        match call {
            CallOwned::Put(p) => p.over.iter_mut().try_for_each(|f| self.fact(f, Kind::Put)),
            CallOwned::Withdraw(w) => self.fact(&mut w.put, Kind::Put),
            CallOwned::Keep(k) => self.fact(&mut k.of, Kind::Cut),
            CallOwned::HoldKept(h) => self.fact(&mut h.of, Kind::KeptStretch),
            // the rule was set, or an undo or a redo set it
            CallOwned::Dropped(d) => self.fact(&mut d.rule, Kind::Any),
            CallOwned::PutItem(i) => self.item(i),
            CallOwned::PutItems(p) => p.items.iter_mut().try_for_each(|i| self.item(&mut i.item)),
            CallOwned::EditItems(e) => self.item_edits(&mut e.edits),
            CallOwned::ShowPuts(s) => {
                s.show.iter_mut().chain(&mut s.hide).try_for_each(|f| self.fact(f, Kind::Put))?;
                self.item_edits(&mut s.items)
            }
            CallOwned::DeleteItem(d) => self.entry(&mut d.id, Kind::Item),
            CallOwned::Undo(u) => self.entry(&mut u.of, Kind::Edit),
            CallOwned::Redo(r) => self.entry(&mut r.of, Kind::Undo),
            CallOwned::Revert(r) => self.entry(&mut r.of, Kind::Any),
            _ => Ok(()),
        }
    }

    fn item_edits(&self, edits: &mut [ItemEditOwned]) -> Result<(), String> {
        edits.iter_mut().try_for_each(|e| match e {
            ItemEditOwned::Put(i) => self.item(i),
            ItemEditOwned::Delete(d) => self.entry(&mut d.id, Kind::Item),
            ItemEditOwned::Unknown(_) => Ok(()),
        })
    }

    fn item(&self, item: &mut UserItemOwned) -> Result<(), String> {
        self.entry(&mut item.id, Kind::Item)?;
        if let Some(parent) = &mut item.parent {
            self.entry(parent, Kind::Item)?;
        }
        item.anchors.iter_mut().try_for_each(|a| match &mut a.on {
            OnOwned::User(id) => self.entry(id, Kind::Item),
            _ => Ok(()),
        })
    }

    fn fact(&self, f: &mut FactRef, kind: Kind) -> Result<(), String> {
        f.ordinal = self.ordinal(EntryTrack::Facts(f.run), f.ordinal, kind)?;
        Ok(())
    }

    fn entry(&self, at: &mut EntryRef, kind: Kind) -> Result<(), String> {
        if matches!(kind, Kind::Item) && self.ids == ItemIds::Stated {
            return Ok(());
        }
        match at {
            EntryRef::Fact(f) => self.fact(f, kind),
            // another project's entries are counted in its own file
            EntryRef::Project(p) if Some(p.project) != self.project => Ok(()),
            EntryRef::Project(p) => {
                let ordinal = self.ordinal(EntryTrack::Project, p.ordinal & ITEM_LOW, kind)?;
                p.ordinal = (p.ordinal & !ITEM_LOW) | ordinal;
                Ok(())
            }
        }
    }

    /// The ordinal in the file of the entry the writer counted as `ordinal` of `track`.
    fn ordinal(&self, track: EntryTrack, ordinal: u64, kind: Kind) -> Result<u64, String> {
        let lacked = self.writers.lacked(track, None);
        if self.at.0 == track && ordinal.checked_add(lacked.len()) == Some(self.at.1) {
            // the call's own entry: the id of an item it makes
            return Ok(self.at.1);
        }
        match lacked {
            Lacked::Known(gone) => Ok(gone.iter().fold(ordinal, |o, gone| if *gone <= o { o + 1 } else { o })),
            Lacked::Some(n) => {
                let may: Vec<u64> = (ordinal..=ordinal.saturating_add(n))
                    .filter(|o| {
                        let named = self.writers.entry(track, *o).and_then(|i| self.writers.scan.entries.get(i)).map(|f| &f.entry);
                        named.is_none_or(|e| kind.takes(&e.call, e.actor.id == self.found.entry.actor.id))
                    })
                    .collect();
                match may.as_slice() {
                    [one] => Ok(*one),
                    _ => Err(format!("it names one of {} calls, and which one can't be told", may.len())),
                }
            }
        }
    }
}
