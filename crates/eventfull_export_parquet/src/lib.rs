//! Parquet as a format of [eventfull_export_module] (CORE-228).

mod columns;
mod schema;

// TODO(CORE-228): the format, over the crate `parquet` once its dependency on the unmaintained chrono is decided
use eventfull_export_module as _;
