//! Asking questions as JSON, as an agent does.

use eventfull_query::{Answer, Question, Source};
use eventfull_samples::status::{Shown, StatusSample};
use serde_json::Value;

/// The question written as JSON.
pub fn question(text: &str) -> Question {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// The answer of `source` to the question `text`, as JSON.
pub fn ask(source: &Source, text: &str) -> Value {
    let answer: Answer = source.ask(&question(text)).unwrap_or_else(|e| panic!("{text}: {e}"));
    serde_json::to_value(&answer).expect("an answer serialises")
}

/// Why `source` refuses the question `text`.
pub fn refused(source: &Source, text: &str) -> String {
    match source.ask(&question(text)) {
        Ok(a) => panic!("{text} was answered: {a:?}"),
        Err(e) => e.to_string(),
    }
}

/// The project file of `sample`, opened to read.
pub fn opened(sample: &StatusSample) -> Source {
    let path = sample.store.path().expect("the sample is a file");
    Source::open(path, "eventfull_query tests").expect("the sample opens")
}

/// The rows of list `name` of `answer`.
pub fn rows<'a>(answer: &'a Value, name: &str) -> &'a Vec<Value> {
    answer[name]["rows"].as_array().unwrap_or_else(|| panic!("no rows in {answer}"))
}

/// A project whose result is as `shown` says.
pub fn sample(shown: Shown) -> StatusSample {
    StatusSample::new(shown).expect("the sample is written")
}
