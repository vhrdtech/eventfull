//! Marks named from their run's callsites (TL-90): [Callsites] makes a decoder per run from the run's
//! `trace.callsites` track, as `eventfull_samples::callsites` writes it.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_samples::callsites::{CALLSITES, callsite};
use eventfull_view::Texts;
use eventfull_view::decode::{Decoder, DecoderFactory, ItemType, RunAt, Tooltip};

/// The item type of a mark of `eventfull_samples::callsites`.
pub fn mark_type() -> ItemType {
    ItemType::from(&eventfull_samples::callsites::mark_type())
}

/// Makes the decoder of a run's marks from the run's callsites, read once.
pub struct Callsites;

impl DecoderFactory for Callsites {
    fn for_run(&self, run: RunAt<'_>) -> Option<Arc<dyn Decoder>> {
        let track = run.track(CALLSITES)?;
        let reads = run.reader().chain_of(track).event_reads(track).ok()?;
        let mut names = BTreeMap::new();
        for o in reads.first_ordinal().unwrap_or(0)..reads.end_ordinal() {
            let site = reads.with_payload(o, |p| callsite(p).map(|(id, name)| (id, name.to_owned()))).ok()?;
            if let Some((id, name)) = site.flatten() {
                names.insert(id, name);
            }
        }
        Some(Arc::new(Marks { names }))
    }
}

/// A run's marks, each named by its callsite.
struct Marks {
    /// The run's callsite names by id.
    names: BTreeMap<u8, String>,
}

impl Marks {
    /// The name of the callsite a mark's `payload` names; None for an id the run does not name.
    fn name(&self, payload: &[u8]) -> Option<&str> {
        payload.first().and_then(|id| self.names.get(id)).map(String::as_str)
    }
}

impl Decoder for Marks {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        match self.name(payload) {
            Some(name) => out.list_str(name),
            None => out.list_fmt(format_args!("callsite {}", payload.first().copied().unwrap_or_default())),
        }
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Tooltip) {
        match self.name(payload) {
            Some(name) => out.line("callsite", format_args!("{name}")),
            None => out.line("callsite id", format_args!("{}", payload.first().copied().unwrap_or_default())),
        }
    }

    fn item_kind(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        let name = self.name(payload);
        out.push_str(name.unwrap_or_default());
        name.is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use eventfull_core::ItemsOwned;
    use eventfull_core::{RunId, TrackId};
    use eventfull_samples::callsites::{MARKS, NAMES, SECOND_FROM};
    use eventfull_samples::store::SampleStore;
    use eventfull_store::HeldRun;
    use eventfull_store::describe::Described;
    use eventfull_view::Texts;
    use eventfull_view::decode::{DecoderKind, Decoders, LaneDecoder, LayerDecoders, RunAt, Tooltip, TrackDecoder};
    use eventfull_view::events::{EventLayer, EventLayers};

    use super::{Marks, mark_type};

    /// The marks track of `run`, and its decoder from `decoders`, made for the run.
    fn marks(run: &HeldRun, id: RunId, decoders: &Decoders) -> (TrackId, TrackDecoder) {
        let (track, def) = run.events.tracks().find(|(_, d)| d.is_some_and(|d| d.label == MARKS)).expect("the marks");
        let items = &def.expect("defined").items;
        assert!(decoders.per_run(items, run.events.described()), "a mark's decoder is made per run");
        (track, decoders.for_run_track(items, RunAt::new(id, run)))
    }

    /// The first label of each item `ordinals` of `lane`.
    fn labels(lane: &LaneDecoder<'_, '_>, ordinals: std::ops::Range<u64>) -> Vec<String> {
        let mut texts = Texts::default();
        ordinals
            .map(|o| {
                texts.clear();
                lane.look(o, 0, &mut texts);
                texts.list(texts.list_since(0)).next().unwrap_or_default().to_owned()
            })
            .collect()
    }

    /// TL-90: two runs use ids 1 and 2 for other callsites; each run's marks are named from its own callsites, read
    /// alone or as two layers of one lane.
    #[test]
    fn each_run_names_its_marks_from_its_own_callsites() {
        let s = SampleStore::with_callsites(1).expect("two runs");
        let decoders = crate::decoders();
        let [a, b] = s.callsites.expect("the callsites' runs");
        let (run_a, run_b) = (s.store.read_run(a).expect("run a"), s.store.read_run(b).expect("run b"));
        let (track, in_a) = marks(&run_a, a, &decoders);
        let (track_b, in_b) = marks(&run_b, b, &decoders);
        assert_eq!(track, track_b, "one track in both runs");
        assert_eq!((in_a.kind(), in_b.kind()), (DecoderKind::Registered, DecoderKind::Registered));

        let reads_a = eventfull_store::JoinedReads::alone(&run_a, track).expect("a's marks");
        let reads_b = eventfull_store::JoinedReads::alone(&run_b, track).expect("b's marks");
        let [[a1, a2], [b1, b2]] = NAMES;
        assert_eq!(labels(&LaneDecoder::new(&in_a, &reads_a), 0..3), [a1, a2, a1]);
        assert_eq!(labels(&LaneDecoder::new(&in_b, &reads_b), 0..3), [b1, b2, b1]);

        // both runs as two layers of one lane, each layer decoded by its run's decoder
        let layers = vec![
            EventLayer::new(reads_a, i64::MIN, Some(SECOND_FROM)).expect("a's layer"),
            EventLayer::new(reads_b, SECOND_FROM, None).expect("b's layer"),
        ];
        let each = vec![in_a, in_b];
        let lane = LaneDecoder::new(&each, EventLayers::Many(&layers));
        assert_eq!(labels(&lane, 0..6), [a1, a2, a1, b1, b2, b1]);
        let mut tip = Tooltip::default();
        lane.tooltip(2..4, 2, &mut tip).expect("a tooltip");
        let lines: Vec<&str> = tip.items().flat_map(|i| i.lines().map(|(_, v)| v).collect::<Vec<_>>()).collect();
        assert_eq!(lines, [a1, b1], "a group's tooltip names each item from its run");
        lane.tooltip(5..6, 5, &mut tip).expect("a tooltip");
        let last = tip.items().next().and_then(|i| i.quick().last).map(|l| l.kind);
        assert_eq!(last, Some(b1), "the last mark of the same callsite, over the first run's");
        lane.tooltip(3..4, 3, &mut tip).expect("a tooltip");
        assert_eq!(tip.items().next().and_then(|i| i.last()), None, "the other run's callsites have other names");
        assert!(LayerDecoders::Each(&each).registered());
    }

    /// Without its run a mark's type has no decoder and falls back to bytes; a payload decoder needs no run.
    #[test]
    fn without_its_run_a_per_run_type_falls_back() {
        let decoders = crate::decoders();
        let items = ItemsOwned::ShrinkWrap(eventfull_samples::callsites::mark_type());
        assert_eq!(decoders.for_track(&items).kind(), DecoderKind::Bytes, "no run, no callsites: hex");
        assert_eq!(decoders.for_type(Some(&mark_type())).kind(), DecoderKind::Bytes);
        let mut plain = Decoders::default();
        plain.register(mark_type(), Arc::new(Marks { names: BTreeMap::new() }));
        assert!(!plain.per_run(&items, &Described::default()), "a payload decoder needs no run");
        assert_eq!(plain.for_track(&items).kind(), DecoderKind::Registered);
    }
}
