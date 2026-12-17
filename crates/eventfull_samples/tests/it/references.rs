//! The sample project with references (TL-204): each track's layers with their sources, the missing one marked.

use eventfull_core::{ProjectId, RunId};
use eventfull_samples::references::AttachedPair;
use eventfull_samples::store::SampleStore;
use eventfull_store::Catalogue;

/// [AttachedPair::a]'s id sorts before [AttachedPair::b]'s every time, though both are random (TRK-21): a view
/// keeping them apart by id, as `eventfull_store::Apart` does, then lists a's lane first on every run.
#[test]
fn attached_pairs_a_always_sorts_before_b() {
    for _ in 0..20 {
        let pair = AttachedPair::new().expect("sample");
        assert!(pair.a < pair.b, "a {:?} should sort before b {:?}", pair.a, pair.b);
    }
}

/// Each layer of the sample's tracks: its run, the project holding its data, hidden, missing.
#[test]
fn the_sample_with_references_shows_each_source() {
    let (sample, p) = SampleStore::with_references(3).expect("sample");
    let s = &sample.store;
    let [frames, errors, phase] = sample.tracks;
    let layers = |t| -> Vec<(ProjectId, bool, bool)> {
        s.stack(t).iter().map(|l| (l.source.data_in, l.hidden_by.is_some(), l.source.missing)).collect()
    };
    assert_eq!(layers(frames), [(p.bench, true, false), (p.top, false, false)], "the own rerun hides the bench's");
    assert_eq!(layers(errors), [(p.bench, false, false), (p.lost, false, true)], "the lost project's layer missing");
    assert_eq!(layers(phase), [(p.bench, false, false), (p.rig, false, false)], "the rig's over a span");
    let runs: Vec<RunId> = s.stack(frames).iter().map(|l| l.run).collect();
    assert_eq!(runs, [sample.run, p.own_frames]);
    let mut refs: Vec<(ProjectId, bool)> = s.references().iter().map(|r| (r.project, r.found.is_some())).collect();
    refs.sort();
    let mut want = vec![(p.bench, true), (p.rig, true), (p.lost, false)];
    want.sort();
    assert_eq!(refs, want, "by id, which the rigs draw at random");
    assert!(s.referenced(p.rig).is_some(), "the rig opens alone");
    assert!(s.referenced(p.lost).is_none(), "the lost project does not");
    let mut c = Catalogue::new();
    c.refresh(s, &[]).expect("catalogue");
    let mut tracks: Vec<_> = c.tracks().facts().map(|f| f.id).collect();
    tracks.sort();
    let mut want = vec![frames, errors, phase];
    want.sort();
    assert_eq!(tracks, want, "every track in the catalogue");
}
