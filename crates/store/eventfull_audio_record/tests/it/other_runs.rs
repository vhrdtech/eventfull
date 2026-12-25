use eventfull_audio_record::{RecordError, Recording};
use eventfull_core::{ProducerOwned, RunId, RunRecordOwned};
use eventfull_store::{CloseAs, RunOptions};

use super::memory;

#[test]
fn another_producers_run_is_not_a_recording() {
    let store = memory();
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "other".to_owned(),
            version: eventfull_audio_in::CRATE.make_owned(),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut writer = store.begin_run(&record, RunOptions::deterministic()).expect("begins");
    let run: RunId = writer.id();
    writer.close(CloseAs::Closed).expect("closes");
    assert!(matches!(Recording::open(&store, run), Err(RecordError::NotARecording { lacks: "source", .. })));
    assert_eq!(Recording::list(&store).expect("lists"), []);
}
