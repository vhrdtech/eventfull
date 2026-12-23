//! The sample project with references (TL-204): each track's layers with their sources, the missing one marked.

use eventfull_core::{ProjectId, RunId};
use eventfull_samples::references::{CHUNK_RUNS, ChunkedLane};
use eventfull_samples::store::SampleStore;
use eventfull_store::Catalogue;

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

/// The lane written in pieces: a layer per run of the model, the person's two on top, all shown (TL-327).
#[test]
fn the_chunked_lane_has_a_layer_per_run() {
    let lane = ChunkedLane::new().expect("sample");
    let stack = lane.store.stack(lane.words);
    assert!(
        stack.iter().all(|l| l.range.is_some() && l.hidden_by.is_none()),
        "each over its own span, none hidden"
    );
    let of: Vec<ProjectId> = stack.iter().map(|l| l.source.data_in).collect();
    let mut want = vec![lane.model; CHUNK_RUNS];
    want.extend([lane.person; 2]);
    assert_eq!(of, want);
}
