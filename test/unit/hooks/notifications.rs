//! Run the distributed notification scripts in a temporary configuration.
use super::{command, script};
use orchid::{config::read_json, Session, Status, Store};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn template() -> Option<tempfile::TempDir> {
    // jq is a dependency of the example scripts, not of the Orchid binary.
    if !Command::new("jq")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("Skipping the notification template test because jq is unavailable");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/resources/config");
    for file in [
        "config.json",
        "agents/default.json",
        "agents/sub-agent.json",
        "hooks/notify-parent.sh",
        "hooks/notify-parent-no-run.sh",
    ] {
        let dest = dir.path().join(file);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(source.join(file), &dest).unwrap();
    }
    Some(dir)
}

fn create(root: &Path, args: &[&str]) -> String {
    let created = command(root, &[&["create"][..], args].concat());
    created["id"].as_str().unwrap().to_owned()
}

fn sub_agent(root: &Path, parent: &str, connection: &str) -> String {
    let args = [
        "--parent",
        parent,
        "--agent",
        "sub-agent",
        "--connection",
        connection,
    ];
    create(root, &args)
}

// A worker releases its session before firing on-turn-end. Wait for the
// actual notification hook so that a duplicate report can't race our check.
fn run_turn(root: &Path, child: &str) {
    command(root, &["send", "--id", child, "--", "checked\nall files"]);
    let log = root.join("sessions").join(child).join("logs.jsonl");
    let start = Instant::now();
    loop {
        let lines = fs::read_to_string(&log).unwrap();
        for record in lines
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        {
            assert_ne!(record["message"], "hook failed", "{record}");
            if record["fields"]["event"] == "on-turn-end" {
                return;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "no end hook: {lines}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn sub_agent_pings_the_idle_parent_hook_once_with_the_published_child_status() {
    let Some(dir) = template() else { return };
    let root = dir.path();
    let agent = root.join("agents/default.json");
    let mut settings: Value = read_json(&agent).unwrap();
    settings["hooks"]["on-event"] = json!([{"run": "\"$ORCHID_CONFIG/observe.sh\""}]);
    fs::write(agent, settings.to_string()).unwrap();
    script(root, "observe.sh", "cat >> seen.jsonl; echo >> seen.jsonl");
    let parent = create(root, &["--connection", "echo"]);
    for (count, connection, status) in [(1, "echo", "idle"), (2, "absent", "failed")] {
        let child = sub_agent(root, &parent, connection);
        run_turn(root, &child);
        let saved = command(root, &["get", &parent]);
        let observed = fs::read_to_string(root.join("seen.jsonl")).unwrap();
        assert_eq!(observed.lines().count(), count);
        let hook: Value = serde_json::from_str(observed.lines().last().unwrap()).unwrap();
        let entry = &hook["session"]["metadata"]["children"][&child];
        assert_eq!(entry["status"], status);
        assert_eq!(entry["id"], child);
        let latest = &saved["metadata"]["children"][&child];
        assert!(entry["version"].as_u64().unwrap() <= latest["version"].as_u64().unwrap());
        assert_eq!(saved["metadata"]["status"], "idle");
        assert_eq!(saved["metadata"]["pid"], Value::Null);
        assert_eq!(saved["metadata"]["token_usage"]["requests"], 0);
        assert_eq!(saved["events"].as_array().unwrap().len(), count);
        let text = entry["termination_reason"]
            .as_str()
            .unwrap_or("checked\nall files");
        let expected = format!(r#"<subagent id="{child}" status="{status}">{text}</subagent>"#);
        assert_eq!(hook["event"]["content"], expected);
        assert_eq!(saved["events"][count - 1]["content"], expected);
    }
}

#[test]
fn a_busy_parent_receives_context_without_another_turn() {
    let Some(dir) = template() else { return };
    let root = dir.path();
    let parent = create(root, &["--connection", "echo"]);
    let store = Store::new(root).unwrap();
    let first = Session::message("user", "working".into());
    let mut active = store.deliver(&parent, first, true).unwrap().unwrap();
    let child = sub_agent(root, &parent, "echo");
    run_turn(root, &child);
    assert_eq!(store.load(&parent).unwrap().events.len(), 1);
    assert!(!store.finish(&mut active, Status::Idle).unwrap());
    assert_eq!(active.events.len(), 2);
    assert_eq!(active.metadata.children[&child].status, Status::Idle);
}

#[test]
fn passive_cancellation_and_dead_worker_notices_do_not_need_a_turn_end() {
    let Some(dir) = template() else { return };
    let root = dir.path();
    let parent = create(root, &["--connection", "echo"]);
    let child = sub_agent(root, &parent, "echo");
    let store = Store::new(root).unwrap();
    let mark_running = || {
        store
            .update(&child, |s| s.metadata.status = Status::Running)
            .unwrap()
    };
    mark_running();
    command(root, &["stop", &child]);
    mark_running();
    command(root, &["send", "--no-run", "--id", &child, "reconcile"]);
    let saved = command(root, &["get", &parent]);
    assert_eq!(saved["metadata"]["status"], "idle");
    assert_eq!(saved["events"].as_array().unwrap().len(), 2);
    let reports = &saved["events"];
    assert!(reports[0]["content"]
        .as_str()
        .unwrap()
        .contains("cancelled by user"));
    assert!(reports[1]["content"]
        .as_str()
        .unwrap()
        .contains("worker process disappeared"));
}

#[test]
fn archiving_a_parent_stops_notifications_without_failing_the_child_hook() {
    let Some(dir) = template() else { return };
    let root = dir.path();
    let parent = create(root, &["--connection", "echo"]);
    let child = sub_agent(root, &parent, "echo");
    command(root, &["delete", &parent]);
    run_turn(root, &child);
    assert!(!root.join("sessions").join(&parent).exists());
    assert_eq!(
        command(root, &["get", &child])["metadata"]["status"],
        "idle"
    );
}

#[test]
fn default_agent_still_starts_a_parent_turn() {
    let Some(dir) = template() else { return };
    let root = dir.path();
    let parent = create(root, &["--connection", "echo"]);
    let child = create(root, &["--parent", &parent, "--connection", "echo"]);
    run_turn(root, &child);
    command(root, &["await", &parent, "--timeout", "5"]);
    let saved = command(root, &["get", &parent]);
    assert_eq!(saved["metadata"]["token_usage"]["requests"], 1);
    assert_eq!(saved["events"].as_array().unwrap().len(), 2);
    assert_eq!(saved["events"][0]["content"], saved["events"][1]["content"]);
}
