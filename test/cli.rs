use std::{fs, process::Command};

#[path = "cli/compaction.rs"]
mod compaction;
mod http;
#[path = "cli/workspace.rs"]
mod workspace;

fn run(binary: &str, root: &std::path::Path, args: &[&str]) -> std::process::Output {
    cli_command(binary, root).args(args).output().unwrap()
}

fn cli_command(binary: &str, root: &std::path::Path) -> Command {
    // Keep the developer's CA bundle and any enclosing orchid session out of the test.
    // Proxy variables would also take requests meant for local test servers.
    let mut command = Command::new(binary);
    command
        .env_remove("ORCHID_CA_BUNDLE")
        .env_remove("ORCHID_SESSION_ID")
        .env("HOME", root)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .arg("--config")
        .arg(root);
    command
}

#[test]
fn a_hook_exiting_2_keeps_a_user_message_out_of_the_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    fs::write(
        root.join("deny.sh"),
        "#!/bin/sh\necho 'not today' >&2\nexit 2\n",
    )
    .unwrap();
    set_executable(&root.join("deny.sh"));
    fs::write(
        root.join("config.json"),
        r#"{"hooks":{"on-event":[{"run":"./deny.sh"}]}}"#,
    )
    .unwrap();
    let created: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["create"]).stdout).unwrap();
    let id = created["id"].as_str().unwrap();
    let sent = run(binary, root, &["send", "--no-run", "--id", id, "hello"]);
    assert!(!sent.status.success());
    assert!(String::from_utf8_lossy(&sent.stderr).contains("blocked by hook: not today"));
    let session: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["get", id]).stdout).unwrap();
    assert!(session["events"].as_array().unwrap().is_empty());
}

#[test]
fn session_metadata_keeps_an_independent_agent_policy_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");

    fs::write(
        root.join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":120000,"tools":["bash"]}"#,
    )
    .unwrap();
    let created = run(binary, root, &["create"]);
    assert!(created.status.success());
    let created: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let id = created["id"].as_str().unwrap();

    fs::write(
        root.join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":4096,"tools":[]}"#,
    )
    .unwrap();
    let loaded = run(binary, root, &["get", id]);
    assert!(loaded.status.success());
    let loaded: serde_json::Value = serde_json::from_slice(&loaded.stdout).unwrap();
    assert_eq!(loaded["metadata"]["agent"]["max_tokens"], 120000);
    assert_eq!(loaded["metadata"]["agent"]["tools"][0], "bash");
    assert_eq!(loaded["metadata"]["agent_name"], "default");
    fs::write(root.join("prompts/default.md"), "A changed source prompt.").unwrap();
    assert_eq!(
        fs::read_to_string(root.join("sessions").join(id).join("prompt.md")).unwrap(),
        "You are a helpful assistant."
    );
}

#[test]
fn list_returns_session_browser_fields() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");

    let first = run(binary, root, &["create", "--label", "first"]);
    assert!(first.status.success());
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    let first_id = first["id"].as_str().unwrap();

    let second = run(binary, root, &["create"]);
    assert!(second.status.success());
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    let second_id = second["id"].as_str().unwrap();

    let listed = run(binary, root, &["list"]);
    assert!(listed.status.success());
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let sessions = listed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let store = orchid::Store::new(root).unwrap();
    for (row, id) in sessions.iter().zip([second_id, first_id]) {
        let metadata = store.metadata(id).unwrap();
        assert_eq!(row["id"], id);
        assert_eq!(row["label"], serde_json::json!(metadata.label));
        assert_eq!(row["updated_at"], serde_json::json!(metadata.updated_at));
        assert_eq!(row["status"], "idle");
    }
}

#[test]
fn default_page_crosses_blocks_without_repeating_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let store = orchid::Store::new(root).unwrap();
    let mut last = String::new();
    for _ in 0..101 {
        let session = orchid::Session::new(None, None, None);
        store.create(&session).unwrap();
        last = session.metadata.id;
    }
    use std::io::Write;
    let mut log = fs::OpenOptions::new()
        .append(true)
        .open(root.join("sessions/.index"))
        .unwrap();
    log.write_all(format!("{last}\n").repeat(1000).as_bytes())
        .unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let first: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["list"]).stdout).unwrap();
    assert_eq!(first["sessions"].as_array().unwrap().len(), 100);
    assert_eq!(first["sessions"][0]["id"], last);
    let second = store.recent(100, first["cursor"].as_str()).unwrap();
    assert_eq!(second.sessions.len(), 1);
    assert!(second.cursor.is_none());
}

#[test]
fn session_browser_pages_and_label_search() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let query = |args: &[&str]| -> serde_json::Value {
        let result = run(binary, root, args);
        assert!(result.status.success(), "{args:?}");
        serde_json::from_slice(&result.stdout).unwrap()
    };
    let create = |label: &str| {
        query(&["create", "--label", label])["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = create("a");
    let b = create("b");
    let c = create("c");
    let store = orchid::Store::new(root).unwrap();
    let mut session = store.load(&b).unwrap();
    store.finish(&mut session, orchid::Status::Idle).unwrap();
    let first = query(&["list", "--limit", "1"]);
    assert_eq!(first["sessions"][0]["id"], b);
    let cursor = first["cursor"].as_str().unwrap();
    let d = create("d");
    query(&["set", &a, "--label", "renamed"]);
    query(&["delete", &c]);
    let next = query(&["list", "--cursor", cursor]);
    assert_eq!(
        next,
        serde_json::json!({"sessions":[{"id":a,"label":"renamed","status":"idle",
            "updated_at":store.metadata(&a).unwrap().updated_at}],"cursor":null})
    );
    assert_eq!(query(&["list", "--all"])["sessions"][0]["id"], d);
    let labels = query(&["labels"]);
    let rows = labels["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.as_object().unwrap().len() == 2));
    assert!(rows
        .iter()
        .any(|row| row["id"] == a && row["label"] == "renamed"));
    assert!(rows.iter().all(|row| row["id"] != c));
    fs::rename(root.join("sessions/.index"), root.join("previous-index")).unwrap();
    assert!(!run(binary, root, &["list", "--cursor", cursor])
        .status
        .success());
    assert_eq!(query(&["list"])["sessions"].as_array().unwrap().len(), 3);
    assert!(!run(binary, root, &["list", "--limit", "0"])
        .status
        .success());
}

#[cfg(unix)]
/// Create a session with a controllable worker that never contacts a provider.
fn running_session(binary: &str, root: &std::path::Path) -> (String, std::process::Child) {
    let created = run(binary, root, &["create"]);
    assert!(created.status.success());
    let created: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let id = created["id"].as_str().unwrap();

    let worker = Command::new("sleep").arg("30").spawn().unwrap();
    let metadata_path = root.join("sessions").join(id).join("metadata.json");
    let mut metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(&metadata_path).unwrap()).unwrap();
    metadata["status"] = serde_json::json!("running");
    metadata["pid"] = serde_json::json!(worker.id());
    fs::write(
        &metadata_path,
        serde_json::to_vec_pretty(&metadata).unwrap(),
    )
    .unwrap();

    (id.to_owned(), worker)
}

#[cfg(unix)]
#[test]
fn stop_kills_worker_marks_session_cancelled_and_allows_follow_up() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let (id, mut worker) = running_session(binary, root);
    let id = id.as_str();
    let waiting = run(binary, root, &["await", id, "--timeout", "0"]);
    assert_eq!(waiting.status.code(), Some(2), "{waiting:?}");
    let waiting: serde_json::Value = serde_json::from_slice(&waiting.stdout).unwrap();
    assert_eq!(waiting["sessions"][0]["status"], "running");

    let stopped = run(binary, root, &["kill", id]);
    assert!(stopped.status.success(), "{stopped:?}");
    let stopped: serde_json::Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(stopped["status"], "cancelled");
    assert!(worker.try_wait().unwrap().is_some());

    let loaded = run(binary, root, &["get", id]);
    assert!(loaded.status.success());
    let loaded: serde_json::Value = serde_json::from_slice(&loaded.stdout).unwrap();
    assert_eq!(loaded["metadata"]["status"], "cancelled");
    assert_eq!(loaded["metadata"]["pid"], serde_json::Value::Null);
    assert_eq!(
        loaded["metadata"]["termination_reason"],
        "cancelled by user"
    );
    let events = fs::read_to_string(root.join("sessions").join(id).join("events.jsonl")).unwrap();
    assert!(events.lines().any(|line| {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap()
            .get("type")
            == Some(&serde_json::json!("termination"))
    }));

    let follow_up = run(binary, root, &["send", "--no-run", "--id", id, "follow-up"]);
    assert!(follow_up.status.success(), "{follow_up:?}");
}

#[cfg(unix)]
fn set_executable(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[cfg(not(unix))]
fn set_executable(_: &std::path::Path) {}

#[test]
fn worker_setup_error_fails_the_session_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    fs::write(
        root.join("agents/default.json"),
        r#"{"prompt":"default","connection":"missing"}"#,
    )
    .unwrap();
    let created: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["create"]).stdout).unwrap();
    let id = created["id"].as_str().unwrap();
    assert!(run(binary, root, &["send", "--id", id, "hi"])
        .status
        .success());
    // await exits 1 for a failed session and reports the reason.
    let awaited = run(binary, root, &["await", id, "--timeout", "10"]);
    assert_eq!(awaited.status.code(), Some(1));
    let awaited: serde_json::Value = serde_json::from_slice(&awaited.stdout).unwrap();
    assert_eq!(awaited["sessions"][0]["status"], "failed");
    let session: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["get", id]).stdout).unwrap();
    assert_eq!(session["metadata"]["status"], "failed");
    let reason = session["metadata"]["termination_reason"].as_str().unwrap();
    assert!(reason.contains("connection missing"), "{reason}");
}

#[test]
fn stop_on_idle_session_is_a_no_op_and_working_dirs_are_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    assert!(
        !run(binary, root, &["create", "--working-dir", "/no/such/dir"])
            .status
            .success()
    );
    let created = Command::new(binary)
        .current_dir(root)
        .args([
            "--config",
            root.to_str().unwrap(),
            "create",
            "--working-dir",
            "prompts",
        ])
        .output()
        .unwrap();
    let id = serde_json::from_slice::<serde_json::Value>(&created.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let get = |id: &str| -> serde_json::Value {
        serde_json::from_slice(&run(binary, root, &["get", id]).stdout).unwrap()
    };
    let working_dir = get(&id)["metadata"]["working_dir"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(std::path::Path::new(&working_dir).is_absolute() && working_dir.ends_with("prompts"));
    let stopped = run(binary, root, &["stop", &id]);
    assert!(stopped.status.success());
    assert_eq!(get(&id)["events"].as_array().unwrap().len(), 0);
}

#[test]
fn auth_test_requires_a_nonblank_reply() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let (base, server) = http::serve_once(
        "200 OK",
        "data: {\"choices\":[{\"delta\":{\"content\":\"  \"}}]}\n\ndata: [DONE]\n\n",
    );
    let config = serde_json::json!({"interface":"openai", "base_url":base, "model":"m"});
    fs::write(root.join("connections/local.json"), config.to_string()).unwrap();
    let output = run(
        env!("CARGO_BIN_EXE_orchid"),
        root,
        &["auth", "test", "local"],
    );
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("connection local: provider returned no text"),
        "{error}"
    );
    server.join().unwrap();
}

#[test]
fn auth_add_writes_a_connection_wires_the_default_agent_and_tests_it() {
    let (base, server) = http::serve_once(
        "200 OK",
        "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let add = ["auth", "add", "local", "--base-url", &base, "--model", "m"];
    let with_header = [add.as_slice(), &["--header", "x-team=core"]].concat();
    let added = run(binary, root, &with_header);
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let added: serde_json::Value = serde_json::from_slice(&added.stdout).unwrap();
    assert_eq!(
        (added["default"].as_bool(), added["test"]["reply"].as_str()),
        (Some(true), Some("OK"))
    );
    let (request, _) = server.join().unwrap();
    assert!(request.starts_with("POST /v1/chat/completions") && request.contains("x-team: core"));
    let agent: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("agents/default.json")).unwrap())
            .unwrap();
    assert_eq!(agent["connection"], "local");
    let duplicate = run(binary, root, &add);
    assert_eq!(duplicate.status.code(), Some(1), "{duplicate:?}");
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("'local' is taken"));
}

/// Entries of `sessions/`, which only exists once a command has opened the store.
fn session_entries(root: &std::path::Path) -> Vec<String> {
    fs::read_dir(root.join("sessions"))
        .map(|dir| {
            dir.filter(|entry| entry.as_ref().unwrap().file_type().unwrap().is_dir())
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default()
}

/// Runs a help request and returns its text, checking it succeeded as `{ok, help}`.
fn help_text(binary: &str, root: &std::path::Path, args: &[&str]) -> String {
    let output = run(binary, root, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["ok"], true, "{args:?}");
    output["help"].as_str().unwrap().to_owned()
}

#[test]
fn help_flags_print_command_help_without_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let help = |args: &[&str]| help_text(binary, root, args);

    let create = help(&["create", "--help"]);
    assert!(create.starts_with("orchid create"), "{create}");
    assert!(
        create.contains("--agent") && create.contains("--parent"),
        "{create}"
    );
    assert_eq!(help(&["help", "create"]), create);
    assert_eq!(help(&["create", "--label", "x", "-h"]), create);
    assert!(help(&["set", "BOGUS", "--help"]).starts_with("orchid set"));
    assert!(help(&["await", "BOGUS", "--help"]).starts_with("orchid await"));
    assert!(help(&["send", "--id", "BOGUS", "--help", "--", "x"]).starts_with("orchid send"));
    assert_eq!(help(&["kill", "BOGUS", "--help"]), help(&["help", "stop"]));
    // Neither starts the guided setup (which would prompt or fail without flags).
    for args in [&["auth", "--help"][..], &["auth", "add", "--help"]] {
        assert!(
            help(args).contains("auth add [NAME | --name NAME]"),
            "{args:?}"
        );
    }
    assert!(fs::read_dir(root.join("connections"))
        .unwrap()
        .next()
        .is_none());

    // No session, lock or stray directory was created...
    assert!(session_entries(root).is_empty());
    let listed: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["list"]).stdout).unwrap();
    assert_eq!(listed, serde_json::json!({"sessions": [], "cursor":null}));
    // ...and help does not even initialize a missing root.
    let fresh = root.join("fresh");
    assert_eq!(help_text(binary, &fresh, &["create", "--help"]), create);
    assert!(!fresh.exists());
}

#[test]
fn global_help_lists_commands_and_unknown_topics_fail_like_unknown_commands() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let global = help_text(binary, root, &["help"]);
    for command in ["create", "send", "await", "list", "auth"] {
        assert!(global.contains(&format!("  {command} ")), "{global}");
    }
    assert!(global.contains("orchid help COMMAND"), "{global}");
    for args in [&["--help"][..], &["-h"], &[]] {
        assert_eq!(help_text(binary, root, args), global, "{args:?}");
    }
    let unknown = run(binary, root, &["help", "bogus"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown command: bogus"));
    assert_eq!(unknown.stderr, run(binary, root, &["bogus"]).stderr);
    assert_eq!(
        unknown.stderr,
        run(binary, root, &["bogus", "--help"]).stderr
    );
}

#[test]
fn help_after_a_double_dash_is_message_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let created: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["create"]).stdout).unwrap();
    let id = created["id"].as_str().unwrap();
    let sent = run(
        binary,
        root,
        &["send", "--no-run", "--id", id, "--", "--help"],
    );
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );
    let sent: serde_json::Value = serde_json::from_slice(&sent.stdout).unwrap();
    assert_eq!(sent["no_run"], true);
    let session: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["get", id]).stdout).unwrap();
    assert_eq!(session["events"][0]["content"], "--help");
}

#[test]
fn an_explicit_parent_must_be_an_existing_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let create = |args: &[&str]| run(binary, root, &[&["create"], args].concat());
    let parent: serde_json::Value = serde_json::from_slice(&create(&[]).stdout).unwrap();
    let parent = parent["id"].as_str().unwrap().to_owned();
    // A valid session outside sessions/, which only a path could reach.
    fs::create_dir(root.join("outside")).unwrap();
    fs::copy(
        root.join("sessions").join(&parent).join("metadata.json"),
        root.join("outside/metadata.json"),
    )
    .unwrap();
    // Case-insensitive file systems would find the parent under this spelling.
    let upper = parent.to_uppercase();

    for args in [
        &["--parent", "does-not-exist"][..],
        &["--parent", upper.as_str()],
        &["--parent", "--label", "x"],
        &["--parent", "../outside"],
        &["--parent=.."],
        &["--parent="],
        &["--label", "x", "--parent"],
    ] {
        let failed = create(args);
        assert_eq!(failed.status.code(), Some(1), "{args:?}");
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains("--parent"), "{args:?}: {stderr}");
    }
    assert_eq!(session_entries(root), [parent.as_str()]);

    let child: serde_json::Value =
        serde_json::from_slice(&create(&["--parent", &parent]).stdout).unwrap();
    let child = child["id"].as_str().unwrap();
    let session: serde_json::Value =
        serde_json::from_slice(&run(binary, root, &["get", child]).stdout).unwrap();
    assert_eq!(session["metadata"]["parent"], parent.as_str());

    // Archived sessions are no longer valid parents.
    assert!(run(binary, root, &["delete", &parent]).status.success());
    assert!(!create(&["--parent", &parent]).status.success());
}

#[test]
fn create_rejects_a_flag_whose_value_is_another_flag() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let swallowed = run(binary, root, &["create", "--label", "--agent", "default"]);
    assert_eq!(swallowed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&swallowed.stderr).contains("--label requires a value"));
    assert!(session_entries(root).is_empty());
    // The = form still takes any value.
    assert!(run(binary, root, &["create", "--label=--x"])
        .status
        .success());
}

#[test]
fn a_broken_ca_bundle_is_reported_by_name_before_any_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    orchid::config::init(root).unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    fs::write(
        root.join("connections/plain.json"),
        r#"{"interface":"openai","base_url":"http://127.0.0.1:9","model":"m"}"#,
    )
    .unwrap();
    // PEM that decodes but is not a certificate.
    let bundle = root.join("ca-bundle.pem");
    fs::write(
        &bundle,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let failed = run(binary, root, &["auth", "test", "plain"]);
    assert_eq!(failed.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains(&*bundle.to_string_lossy()), "{stderr}");
}

#[test]
fn auth_add_reports_a_missing_ca_bundle_during_model_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bundle = root.join("missing.pem");
    let output = Command::new(env!("CARGO_BIN_EXE_orchid"))
        .env("HOME", root)
        .env("ORCHID_CA_BUNDLE", &bundle)
        .arg("--config")
        .arg(root)
        .args(["auth", "add", "local", "--provider", "lmstudio"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let message = error["message"].as_str().unwrap();
    assert!(message.contains(bundle.to_str().unwrap()), "{message}");
    assert!(!root.join("connections/local.json").exists());
}

#[test]
fn send_treats_control_flags_after_the_separator_as_messages() {
    let dir = tempfile::tempdir().unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let command = |args: &[&str]| run(binary, dir.path(), args);
    for message in [
        "--no-run",
        "--await",
        "--config",
        "--config=literal",
        "--id",
        "--timeout",
    ] {
        let created = command(&["create", "--connection", "echo"]);
        let created: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
        let id = created["id"].as_str().unwrap();
        let sent = command(&["send", "--id", id, "--", message]);
        assert!(sent.status.success(), "{sent:?}");
        let done = command(&["await", id, "--timeout", "5"]);
        assert!(done.status.success(), "{done:?}");
        let done: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
        assert_eq!(done["sessions"][0]["message"], message);
    }
}

#[test]
fn await_requires_an_id_even_when_given_a_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(
        env!("CARGO_BIN_EXE_orchid"),
        dir.path(),
        &["await", "--timeout", "1"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("id"));
}

#[test]
fn await_rejects_out_of_range_timeouts_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let created = run(binary, dir.path(), &["create"]);
    let created: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let id = created["id"].as_str().unwrap();
    for value in ["inf", "NaN", "-1", "1e99", "1e19", "invalid", ""] {
        let output = run(binary, dir.path(), &["await", id, "--timeout", value]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"], "command_failed");
        assert!(error["message"].as_str().unwrap().contains("--timeout"));
    }
    for options in [&["--timeout"][..], &["--timeout", "1", "--timeout=2"]] {
        let output = run(binary, dir.path(), &[&["await", id], options].concat());
        assert_eq!(output.status.code(), Some(1), "{output:?}");
    }
    for timeout in ["--timeout=0", "--timeout=0.25"] {
        assert!(run(binary, dir.path(), &["await", timeout, id])
            .status
            .success());
    }
}

#[test]
fn create_validates_every_occurrence_of_a_flag() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["create", "--label", "a", "--label"][..],
        &["create", "--label=a", "--label", "b"],
        &["create", "--label=a", "--label=b"],
    ] {
        let output = run(env!("CARGO_BIN_EXE_orchid"), dir.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--label"));
    }
    assert!(session_entries(dir.path()).is_empty());
}

#[test]
fn invalid_options_do_not_change_session_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let binary = env!("CARGO_BIN_EXE_orchid");
    let created = run(binary, root, &["create", "--label=original"]);
    let created: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let id = created["id"].as_str().unwrap();
    let before = run(binary, root, &["get", id]).stdout;
    let file = root.join("config.json");
    assert!(file.is_file());
    let file = file.to_str().unwrap();
    for args in [
        &["create", "--working-dir", file][..],
        &["set", id, "--label"],
        &["set", id, "--label=one", "--label=two"],
        &["set", id, "--label", "new", "--working-dir"],
        &["set", id, "--label", "new", "--working-dir", file],
        &["send", "--id", id, "--id", id, "--no-run", "hi"],
        &["send", "--id", id, "--no-run", "--timeout", "5", "hello"],
    ] {
        let output = run(binary, root, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
    }
    assert_eq!(session_entries(root), [id]);
    assert_eq!(run(binary, root, &["get", id]).stdout, before);
    assert!(run(binary, root, &["set", id, "--label="]).status.success());
}

#[test]
fn missing_config_path_cannot_turn_a_help_request_into_create() {
    let dir = tempfile::tempdir().unwrap();
    // The usual run helper supplies --config itself, hiding the missing value.
    let output = Command::new(env!("CARGO_BIN_EXE_orchid"))
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("ORCHID_CONFIG", dir.path().join("default"))
        .env_remove("ORCHID_SESSION_ID")
        .args(["create", "--config", "--help"])
        .output()
        .unwrap();
    assert!(
        fs::read_dir(dir.path()).unwrap().next().is_none(),
        "{output:?}"
    );
    assert!(output.status.success());
    let message: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(message["help"]
        .as_str()
        .unwrap()
        .starts_with("orchid create"));
}

#[test]
fn invalid_config_options_fail_before_initialization() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["create", "--config"][..],
        &["create", "--config", "--label", "name"],
        &["--config=", "create"],
        &["--config", "a", "create", "--config=b"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_orchid"))
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("ORCHID_CONFIG", dir.path().join("default"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--config"));
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
