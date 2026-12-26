//! How the items of the outputs are shown, kept in the run that comes out.

use eventfull_feed_api::RunId;
use eventfull_look::{LookError, RUN_LOOK_PATH, RunLookOwned};
use eventfull_pipeline_api::{GivesOwned, PipelineInfoOwned, PlanOwned};
use shrink_wrap::prelude::*;
use ww_tape::{DescribeOwned, Segment, TypeRefOwned, TypedItemOwned, api_root_id, track_key};

use crate::HostError;

/// The looks of the outputs of `info` that have a track in `plan`, or may get one while the job runs, for the run `run`: the
/// bundle that defines a look, then one typed item for each output. Nothing where no output has a look.
///
/// The writer of `run` takes them before anything else, so that no reader sees a track without its look.
///
/// # Errors
///
/// A look does not encode.
pub(crate) fn looks(run: RunId, info: &PipelineInfoOwned, plan: &PlanOwned) -> Result<Vec<DescribeOwned>, HostError> {
    let mut items = Vec::new();
    for (place, port) in (0..).zip(&info.outputs) {
        let (GivesOwned::Events(ty), Some(look)) = (&port.gives, &port.look) else {
            continue;
        };
        if !plan.more && !plan.tracks.iter().any(|track| track.output == place) {
            continue;
        }
        let kept = RunLookOwned {
            run_record: run.record,
            run_nonce: run.nonce,
            output: port.name.clone(),
            place,
            track_key: track_key(api_root_id(&info.id), &[Segment::Name(&port.name)]).get(),
            bundle: ty.bundle.clone(),
            krate: ty.krate.clone(),
            path: ty.path.clone(),
            look: look.clone(),
        };
        let value = kept.to_ww_bytes_owned().map_err(|e| HostError::Items(Box::new(LookError::from(e))))?;
        items.push(DescribeOwned::Item(TypedItemOwned { ty: type_ref(), value }));
    }
    if !items.is_empty() {
        let bundle = DescribeOwned::Bundle {
            hash: eventfull_look::SNAPSHOT_API_HASH.to_vec(),
            bytes: eventfull_look::SNAPSHOT_BUNDLE.to_vec(),
        };
        items.insert(0, bundle);
    }
    Ok(items)
}

/// The type of a look in a run.
fn type_ref() -> TypeRefOwned {
    TypeRefOwned {
        bundle: eventfull_look::SNAPSHOT_API_HASH.to_vec(),
        krate: eventfull_look::CRATE.make_owned(),
        path: RUN_LOOK_PATH.into(),
        wire: Some(eventfull_look::VERSION),
    }
}

#[cfg(test)]
mod tests {
    use eventfull_look::is_run_look;
    use eventfull_pipeline::{Info, Look, Module, NoSettings, Pipeline, Planning, Port, Tracks};
    use eventfull_pipeline_api::RequestOwned;

    use super::*;

    const RUN: RunId = RunId { record: [7; 16], nonce: 3 };

    /// Three outputs of one type out of nothing: two with looks of their own, the last with none. Where `OPENS`, the tracks
    /// of the first appear while it runs.
    struct Uart<const OPENS: bool>;

    impl<const OPENS: bool> Pipeline for Uart<OPENS> {
        type Settings = NoSettings;

        fn info() -> Info {
            let ty = || TypeRefOwned {
                bundle: vec![1; 8],
                krate: eventfull_look::CRATE.make_owned(),
                path: "Byte".into(),
                wire: Some(eventfull_look::VERSION),
            };
            Info::new("uart", "UART", "Reads bytes.")
                .gives_type("sent", "Sent", ty(), Vec::new(), Some(Look::line("sent {value:x}")))
                .gives_type("received", "Received", ty(), Vec::new(), Some(Look::line("got {value:x}")))
                .gives_type("plain", "Plain", ty(), Vec::new(), None)
        }

        fn plan(_settings: &NoSettings, _tracks: &Tracks, plan: &mut Planning) -> eventfull_pipeline::Result<()> {
            if OPENS {
                plan.opens(Port(0));
            }
            Ok(())
        }

        fn start(_settings: NoSettings, _tracks: &Tracks) -> eventfull_pipeline::Result<Self> {
            Ok(Self)
        }
    }

    /// The outputs and the plan of a job of [Uart].
    fn job<const OPENS: bool>() -> (PipelineInfoOwned, PlanOwned) {
        let request = RequestOwned {
            pipeline: "uart".into(),
            settings: Vec::new(),
            tracks: Vec::new(),
            on: vec![true; 3],
            wait_max: None,
        };
        let module = Module::new("org.example.uart", "UART", "1.0.0", "MIT").pipeline::<Uart<OPENS>>();
        let job = module.start(&request).expect("a job");
        (job.info().clone(), job.plan().clone())
    }

    /// The looks among `described`, each a typed item that a reader knows.
    fn kept(described: &[DescribeOwned]) -> Vec<RunLookOwned> {
        let look = |d: &DescribeOwned| match d {
            DescribeOwned::Item(item) => {
                assert!(is_run_look(&item.ty.krate.crate_id, &item.ty.path, item.ty.wire), "{:?}", item.ty);
                Some(RunLookOwned::read(&item.value).expect("a look"))
            }
            _ => None,
        };
        described.iter().filter_map(look).collect()
    }

    #[test]
    fn each_output_with_a_look_keeps_its_own() {
        let (info, plan) = job::<false>();
        let described = looks(RUN, &info, &plan).expect("looks");
        assert!(
            matches!(described.first(), Some(DescribeOwned::Bundle { hash, .. }) if *hash == eventfull_look::SNAPSHOT_API_HASH),
            "what defines a look comes first"
        );
        let kept = kept(&described);
        assert_eq!(kept.len(), described.len() - 1, "all others are looks");
        let told: Vec<_> = kept.iter().map(|look| (look.output.as_str(), look.look.line.as_str(), look.place)).collect();
        assert_eq!(told, [("sent", "sent {value:x}", 0), ("received", "got {value:x}", 1)]);
        for (look, track) in kept.iter().zip(&plan.tracks) {
            assert!(look.is_of(&RUN.record, RUN.nonce), "of the run that comes out");
            assert_eq!(look.track_key, track.def.key.get(), "{}: the key of its track", look.output);
        }
    }

    #[test]
    fn an_output_without_a_track_keeps_no_look_unless_one_may_come() {
        let (info, mut plan) = job::<true>();
        assert!(plan.tracks.iter().all(|track| track.output != 0), "the first opens its tracks later");
        let named = |plan: &PlanOwned| -> Vec<String> {
            kept(&looks(RUN, &info, plan).expect("looks")).into_iter().map(|look| look.output).collect()
        };
        assert_eq!(named(&plan), ["sent", "received"]);
        plan.more = false;
        assert_eq!(named(&plan), ["received"], "none can come for the first");
        plan.tracks.retain(|track| track.output == 2);
        assert_eq!(looks(RUN, &info, &plan).expect("none"), [], "no bundle without a look");
    }
}
