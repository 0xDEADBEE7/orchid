//! Exercise detached workers against a local Chat endpoint.
use super::{http, run, set_executable};
use serde_json::{json, Value};
use std::{fs, net::TcpListener, path::Path, time::Duration};

fn cli(root: &Path, args: &[&str]) -> Value {
    let output = run(env!("CARGO_BIN_EXE_orchid"), root, args);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn create(root: &Path, listener: &TcpListener) -> String {
    orchid::config::init(root).unwrap();
    let connection = json!({
        "interface": "openai", "model": "m", "params": {"tool_choice": "auto"},
        "base_url": format!("http://{}/v1", listener.local_addr().unwrap())
    });
    let agent = json!({
        "prompt": "default", "connection": "local", "tools": ["bash"],
        "auto_compact": true, "max_tokens": 4000,
        "hooks": {"on-event": [{"run": "\"$ORCHID_CONFIG/record.sh\""}]}
    });
    fs::write(root.join("connections/local.json"), connection.to_string()).unwrap();
    fs::write(root.join("agents/default.json"), agent.to_string()).unwrap();
    let script = root.join("record.sh");
    fs::write(&script, "#!/bin/sh\n{ cat; echo; } >> seen.jsonl\n").unwrap();
    set_executable(&script);
    cli(root, &["create"])["id"].as_str().unwrap().to_owned()
}

/// Hold the response until the test releases it. The timeout breaks a deadlock
/// if a worker holds the session lock while waiting for the server.
fn request(listener: &TcpListener) -> (Value, impl FnOnce(Value, u32)) {
    let (stream, _, body) = http::request(listener);
    let (send, receive) = std::sync::mpsc::channel::<String>();
    let server = std::thread::spawn(move || {
        let answer = receive.recv_timeout(Duration::from_secs(10)).unwrap();
        http::respond(stream, "200 OK", &answer);
    });
    let reply = move |delta: Value, tokens: u32| {
        let chunk = json!({"choices":[{"delta":delta}], "usage":{"prompt_tokens":tokens}});
        send.send(format!("data: {chunk}\n\ndata: [DONE]\n\n"))
            .unwrap();
        server.join().unwrap();
    };
    (serde_json::from_str(&body).unwrap(), reply)
}

fn finish(root: &Path, id: &str) -> Value {
    cli(root, &["await", id, "--timeout", "5"])["sessions"][0]["message"].clone()
}

/// A 3,000-token exchange and a 1,125-token new request cross the 4,000-token cap.
fn start_long_turn(root: &Path, server: &TcpListener, current: &str) -> String {
    let id = create(root, server);
    let old = "x".repeat(6000);
    cli(root, &["send", "--id", &id, &old]);
    let (_, answer) = request(server);
    answer(json!({"content":old}), 1500);
    assert_eq!(finish(root, &id), old);
    cli(root, &["send", "--id", &id, current]);
    id
}

fn check_hooks(root: &Path, before: &str, active: &Value) {
    let ids = |source: &str, key: &str| {
        source
            .lines()
            .map(|line| {
                let record: Value = serde_json::from_str(line).unwrap();
                record.pointer(key).unwrap().clone()
            })
            .collect::<Vec<_>>()
    };
    let mut expected = ids(before, "/event_id");
    expected.extend([active[2]["event_id"].clone(), active[3]["event_id"].clone()]);
    let hooks = fs::read_to_string(root.join("seen.jsonl")).unwrap();
    assert_eq!(ids(&hooks, "/event/event_id"), expected);
}

#[test]
fn rotation_preserves_queued_input_and_replays_only_the_active_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let current = "y".repeat(4500);
    let id = start_long_turn(root, &server, &current);
    let archive = root.join("sessions").join(&id).join("archive-0.jsonl");
    let (summary, summarise) = request(&server);
    let before = fs::read_to_string(archive.with_file_name("events.jsonl")).unwrap();
    assert!(summary.get("tools").is_none() && summary.get("tool_choice").is_none());
    assert_eq!(summary["messages"][1]["content"], "x".repeat(6000));
    assert!(!summary.to_string().contains(&current));
    let correction = cli(root, &["send", "--id", &id, "leave fixtures alone"]);
    assert_eq!(correction["status"], "queued");
    summarise(json!({"content":"prior progress"}), 3200);

    let (next, answer) = request(&server);
    assert_eq!(fs::read_to_string(&archive).unwrap(), before);
    check_rotation(root, &id, &next, &current, &correction);
    answer(json!({"content":"done"}), 1200);
    assert_eq!(finish(root, &id), "done");
    let saved = cli(root, &["get", &id]);
    check_hooks(root, &before, &saved["events"]);
    assert_eq!(saved["metadata"]["token_usage"]["cumulative_input"], 5900);
    check_log(&archive.with_file_name("logs.jsonl"));

    fs::rename(archive, root.join("removed")).unwrap();
    cli(root, &["send", "--id", &id, "resume"]);
    let (resumed, answer) = request(&server);
    let messages = resumed["messages"].as_array().unwrap();
    assert_eq!(messages[..4], next["messages"].as_array().unwrap()[..]);
    assert_eq!(messages.len(), 6);
    answer(json!({"content":"resumed"}), 1300);
    assert_eq!(finish(root, &id), "resumed");
}

fn check_log(path: &Path) {
    let logs = fs::read_to_string(path).unwrap();
    let record = logs
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|r| r["message"] == "compaction")
        .unwrap();
    let fields = &record["fields"];
    assert_eq!(fields["outcome"], "saved");
    assert_eq!(fields["summary_usage"]["input"], 3200);
    assert!(fields["duration_ms"].is_number());
    assert!(fields["estimated_input_before"].as_u64().unwrap() > 4000);
    assert!(fields["estimated_input_after"].as_u64().unwrap() < 4000);
    assert!(!logs.contains("prior progress"));
}

#[test]
fn an_over_limit_correction_after_rotation_ends_the_turn_without_another_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let id = start_long_turn(root, &server, &"y".repeat(4500));
    let (_, summarise) = request(&server);
    let correction = cli(root, &["send", "--id", &id, &"z".repeat(15000)]);
    summarise(json!({"content":"prior progress"}), 3200);
    let result = run(
        env!("CARGO_BIN_EXE_orchid"),
        root,
        &["await", &id, "--timeout", "5"],
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let saved = cli(root, &["get", &id]);
    assert_eq!(saved["metadata"]["status"], "terminated");
    assert_eq!(saved["metadata"]["token_usage"]["requests"], 2);
    assert_eq!(saved["events"][0]["type"], "compaction");
    assert_eq!(saved["events"][2]["event_id"], correction["event_id"]);
    assert_eq!(saved["events"][3]["type"], "termination");
    assert!(saved["events"][3]["reason"]
        .as_str()
        .unwrap()
        .contains("queued messages"));
}

fn check_rotation(root: &Path, id: &str, next: &Value, current: &str, correction: &Value) {
    let active = cli(root, &["get", id])["events"].clone();
    assert_eq!(active.as_array().unwrap().len(), 3);
    assert_eq!(active[0]["type"], "compaction");
    assert_eq!(active[0]["archive_number"], 0);
    assert_eq!(active[0]["summary"], "prior progress");
    assert_eq!(active[1]["content"], current);
    assert_eq!(active[2]["event_id"], correction["event_id"]);
    assert_eq!(
        cli(root, &["get", id, "--last-message"])["last_message"],
        Value::Null
    );
    let messages = next["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[1]["role"], "assistant");
    assert!(messages[1]["content"]
        .as_str()
        .unwrap()
        .contains("prior progress"));
    assert_eq!(messages[2]["content"], current);
    assert_eq!(messages[3]["content"], "leave fixtures alone");
    assert_eq!(next["tools"][0]["function"]["name"], "bash");
}

fn bash_call(cmd: &str) -> Value {
    let args = json!({"cmd":cmd});
    let function = json!({"name":"bash", "arguments":args.to_string()});
    json!({"index":0, "id":"x", "function":function})
}

#[test]
fn a_second_compaction_mid_turn_keeps_the_user_and_latest_tool_pair() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let current = "y".repeat(4500);
    let id = start_long_turn(root, &server, &current);
    let (_, summarise) = request(&server);
    summarise(json!({"content":"first handover"}), 3100);
    for (marker, input) in [("older", 1200), ("newer", 2800)] {
        let (_, respond) = request(&server);
        let call = bash_call(&format!("printf '{marker}%06000d' 1"));
        respond(json!({"tool_calls":[call]}), input);
    }
    let (summary, summarise) = request(&server);
    let history = summary["messages"].to_string();
    assert_eq!(history.matches("first handover").count(), 1);
    assert!(history.contains("older000") && !history.contains("newer000"));
    assert!(!history.contains(&current));
    summarise(json!({"content":"second handover"}), 1700);
    let (next, respond) = request(&server);
    let messages = &next["messages"];
    assert!(messages[1]["content"]
        .as_str()
        .unwrap()
        .contains("second handover"));
    assert_eq!(messages[2]["content"], current);
    assert_eq!(
        messages[3]["tool_calls"][0]["id"],
        messages[4]["tool_call_id"]
    );
    assert!(messages[4]["content"]
        .as_str()
        .unwrap()
        .contains("newer000"));
    respond(json!({"content":"done"}), 2800);
    assert_eq!(finish(root, &id), "done");
    assert_eq!(cli(root, &["get", &id])["events"][0]["archive_number"], 1);
}

#[test]
fn a_summary_with_a_tool_call_is_charged_but_never_executed_or_archived() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let id = start_long_turn(root, &server, &"y".repeat(4500));
    let session = root.join("sessions").join(&id);
    let (_, summarise) = request(&server);
    let before = fs::read(session.join("events.jsonl")).unwrap();
    let call = bash_call(": > ran");
    summarise(
        json!({"content":"plausible summary","tool_calls":[call]}),
        3200,
    );

    let result = run(
        env!("CARGO_BIN_EXE_orchid"),
        root,
        &["await", &id, "--timeout", "5"],
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let saved = cli(root, &["get", &id]);
    assert_eq!(saved["metadata"]["status"], "terminated");
    assert_eq!(saved["metadata"]["token_usage"]["requests"], 2);
    assert_eq!(saved["metadata"]["token_usage"]["cumulative_input"], 4700);
    assert_eq!(saved["events"].as_array().unwrap().len(), 4);
    assert_eq!(saved["events"][3]["type"], "termination");
    assert!(fs::read(session.join("events.jsonl"))
        .unwrap()
        .starts_with(&before));
    assert!(!session.join("archive-0.jsonl").exists());
    assert!(!root.join("ran").exists());
}
