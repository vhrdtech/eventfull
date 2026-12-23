//! The tools as an agent's client uses them, over an in-memory pipe.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::{Path, PathBuf};

use eventfull_query_mcp::{Allowed, Face, REPLY_BYTES_MAX};
use eventfull_samples::status::{Shown, StatusSample};
use rmcp::ServiceExt as _;
use rmcp::model::{CallToolRequestParams, ClientConfig};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};

const PIPE_BYTES: usize = 1 << 16;

/// An agent connected to a server over `paths`.
async fn agent(paths: &[PathBuf]) -> RunningService<RoleClient, ClientConfig> {
    let face = Face::new(Allowed::new(paths, "tests").expect("the paths exist"));
    let (server, client) = tokio::io::duplex(PIPE_BYTES);
    let (read, write) = tokio::io::split(server);
    tokio::spawn(face.serve(read, write));
    ClientConfig::default().serve(client).await.expect("the session opens")
}

/// A project whose result is as `shown` says.
fn sample(shown: Shown) -> StatusSample {
    StatusSample::new(shown).expect("the sample is written")
}

/// The text of the tool's reply, and whether it is an error.
async fn call(agent: &RunningService<RoleClient, ClientConfig>, tool: &'static str, args: Value) -> (String, bool) {
    let Value::Object(args) = args else {
        panic!("arguments are an object")
    };
    let reply = agent
        .peer()
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await
        .expect("the tool answers");
    let reply = serde_json::to_value(&reply).expect("a reply serialises");
    let text = reply["content"][0]["text"].as_str().expect("the reply is a text").to_owned();
    (text, reply["isError"] == true)
}

/// The data between the marks of `reply`.
fn data(reply: &str) -> Value {
    let (_, after) = reply.split_once("<<<data ").expect("the data is marked");
    let (nonce, after) = after.split_once(">>>\n").expect("the mark ends");
    let (data, _) = after.split_once(&format!("\n<<<end {nonce}>>>")).expect("the same mark ends the data");
    serde_json::from_str(data).expect("the data is JSON")
}

fn path(sample: &StatusSample) -> PathBuf {
    sample.store.path().expect("the sample is a file").to_owned()
}

#[tokio::test]
async fn an_agent_learns_why_a_result_is_stale() {
    let sample = sample(Shown::Stale);
    let agent = agent(&[path(&sample)]).await;
    let tools = agent.peer().list_all_tools().await.expect("the tools are listed");
    assert_eq!(tools.iter().map(|t| &*t.name).collect::<Vec<_>>(), ["questions", "describe", "ask"]);
    assert!(tools.iter().all(|t| t.annotations.as_ref().is_some_and(|a| a.read_only_hint == Some(true))));

    let (listed, _) = call(&agent, "questions", json!({})).await;
    assert_eq!(data(&listed)["projects"], json!([path(&sample).canonicalize().expect("it exists")]));
    let (short, _) = call(&agent, "describe", json!({})).await;
    assert!(short.contains("rx.derived"), "{short}");
    let (stale, failed) = call(&agent, "ask", json!({ "question": "made-from", "track": "rx.derived" })).await;
    assert!(!failed, "{stale}");
    assert_eq!(data(&stale)["inputs"]["rows"][0]["stale"]["kind"], "replaced");
}

#[tokio::test]
async fn a_file_outside_the_named_paths_is_not_asked() {
    let (inside, outside) = (sample(Shown::Done), sample(Shown::Done));
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::copy(path(&inside), folder.path().join("in.wwt")).expect("the project is copied");
    let secret = path(&outside);
    let agent = agent(&[folder.path().to_owned()]).await;
    let ask = async |project: &Path| call(&agent, "ask", json!({ "question": "summary", "project": project })).await;

    let (_, failed) = ask(Path::new("in.wwt")).await;
    assert!(!failed);
    let (why, failed) = ask(&secret).await;
    assert!(failed, "{why}");
    let up = Path::new("..").join(secret.strip_prefix(folder.path().parent().expect("a parent")).unwrap_or(&secret));
    assert!(ask(&up).await.1);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, folder.path().join("link.wwt")).expect("the link is made");
        assert!(ask(Path::new("link.wwt")).await.1);
        let (listed, _) = call(&agent, "questions", json!({})).await;
        assert!(!listed.contains("link.wwt"), "{listed}");
    }
}

#[tokio::test]
async fn a_long_list_fits_a_reply_and_goes_on_with_its_cursor() {
    let sample = sample(Shown::Done);
    let agent = agent(&[path(&sample)]).await;
    let mut ask = json!({ "question": "items", "track": "rx.level", "limit": 1000 });
    let (first, _) = call(&agent, "ask", ask.clone()).await;
    assert!(first.len() < REPLY_BYTES_MAX + 1000);
    let first = data(&first);
    let rows = first["items"]["rows"].as_array().expect("there are rows").len();
    assert!(rows > 10 && rows < 1000, "{rows}");
    ask["cursor"] = first["items"]["next"].clone();
    let (second, _) = call(&agent, "ask", ask).await;
    let (last, next) = (&first["items"]["rows"][rows - 1]["at"], &data(&second)["items"]["rows"][0]["at"]);
    assert!(next["start"].as_i64() > last["start"].as_i64(), "{last} {next}");
}

#[tokio::test]
async fn a_range_is_looked_into_by_numbers() {
    let sample = sample(Shown::Done);
    let agent = agent(&[path(&sample)]).await;
    let ask = json!({ "question": "search", "track": "rx.level", "above": 0.5, "limit": 2 });
    let (found, failed) = call(&agent, "ask", ask).await;
    assert!(!failed, "{found}");
    assert_eq!(data(&found)["found"]["rows"][0]["count"], 49);
    let tools = agent.peer().list_all_tools().await.expect("the tools are listed");
    let ask = serde_json::to_value(tools.iter().find(|t| t.name == "ask")).expect("a tool serialises");
    let args = &ask["inputSchema"]["properties"];
    assert_eq!((&args["above"]["type"], &args["clock"]["type"]), (&json!("number"), &json!("string")));
}

#[tokio::test]
async fn a_wrong_question_is_answered_in_words() {
    let sample = sample(Shown::Done);
    let agent = agent(&[path(&sample)]).await;
    let (why, failed) = call(&agent, "ask", json!({ "question": "tracks", "title": "x" })).await;
    assert!(failed && why.contains("title"), "{why}");
    let (why, failed) = call(&agent, "ask", json!({ "question": "track", "track": "nothing" })).await;
    assert!(failed && why.contains("nothing"), "{why}");
}
