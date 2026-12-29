//! Honest readers that say another wire line of their contract when the link opens.

use std::process::ExitCode;

use wire_weaver::ww_version::WireVersion;

/// No app speaks it.
const OTHER_WIRE: WireVersion = WireVersion::new(eventfull_reader_api::READER_MODULE_API_WIRE_VERSION.line.0 + 1, 0);

eventfull_module::serve! {
    contract: eventfull_reader_api :: ReaderModuleApi,
    terms: eventfull_reader_api::CONTRACT,
    local: "eventfull_reader_api::ReaderModule",
    id: eventfull_reader_api::READER_MODULE_API_FULL_GID,
    wire: crate::OTHER_WIRE,
    module: eventfull_reader_module::Module,
}

fn main() -> ExitCode {
    let module = eventfull_table_trial::readers();
    match module.shape() {
        Ok(shape) => served::run(module, &shape),
        Err(_) => ExitCode::FAILURE,
    }
}
