//! Exercise session snapshots and orchestration through the CLI.
use super::run;
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_orchid");

fn cli(root: &Path, args: &[&str]) -> Value {
    let output = run(BIN, root, args);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn agent(root: &Path, dirs: Value) {
    let definition = json!({"prompt":"default","tools":["fs_read","fs_edit"],"workspace":dirs});
    fs::write(root.join("agents/default.json"), definition.to_string()).unwrap();
}

fn metadata(root: &Path, id: &str) -> Value {
    orchid::config::read_json(&root.join("sessions").join(id).join("metadata.json")).unwrap()
}

#[test]
fn config_roots_and_the_working_directory_are_snapshotted_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    orchid::config::init(root).unwrap();
    for name in ["shared", "work", "next"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    symlink(root.join("shared"), root.join("alias")).unwrap();
    agent(
        root,
        json!(["~/shared/", "alias", "prompts", root.join("shared")]),
    );
    let work = root.join("work");
    let created = cli(root, &["create", "--working-dir", work.to_str().unwrap()]);
    let id = created["id"].as_str().unwrap();
    let workspace = || metadata(root, id)["agent"]["workspace"].clone();
    assert_eq!(
        workspace(),
        json!([root.join("shared"), root.join("prompts"), work])
    );
    agent(root, json!(["connections"]));
    let next = root.join("next");
    cli(root, &["set", id, "--working-dir", next.to_str().unwrap()]);
    assert_eq!(
        workspace(),
        json!([root.join("shared"), root.join("prompts"), next])
    );
    cli(root, &["session", id, "--agent", "default"]);
    assert_eq!(workspace(), json!([root.join("connections"), next]));
    assert_eq!(
        cli(root, &["get", id])["metadata"]["agent"]["workspace"],
        workspace()
    );
}

#[test]
fn moving_preserves_explicit_roots_even_when_they_match_the_old_base() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    orchid::config::init(root).unwrap();
    agent(root, json!(["~", "prompts"]));
    let created = cli(root, &["create"]);
    let id = created["id"].as_str().unwrap();
    let dirs = || metadata(root, id)["agent"]["workspace"].clone();
    assert_eq!(dirs(), json!([root, root.join("prompts")]));
    for name in ["prompts", "connections", "agents"] {
        cli(
            root,
            &[
                "set",
                id,
                "--working-dir",
                root.join(name).to_str().unwrap(),
            ],
        );
    }
    assert_eq!(
        dirs(),
        json!([root, root.join("prompts"), root.join("agents")])
    );
}

#[test]
fn legacy_sessions_keep_the_old_base_without_importing_live_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let created = cli(root, &["create"]);
    let id = created["id"].as_str().unwrap();
    let mut initial = metadata(root, id);
    assert_eq!(initial["children"], json!({}));
    assert_eq!(initial["agent"]["workspace"], json!([root]));
    initial["agent"]
        .as_object_mut()
        .unwrap()
        .remove("workspace");
    initial.as_object_mut().unwrap().remove("children");
    let path = root.join("sessions").join(id).join("metadata.json");
    fs::write(&path, initial.to_string()).unwrap();
    agent(root, json!(["prompts"]));
    let view = cli(root, &["get", id]);
    assert_eq!(view["metadata"]["agent"]["workspace"], json!([root]));
    assert_eq!(metadata(root, id), initial);
    cli(
        root,
        &[
            "set",
            id,
            "--working-dir",
            root.join("auth").to_str().unwrap(),
        ],
    );
    assert_eq!(
        metadata(root, id)["agent"]["workspace"],
        json!([root.join("auth")])
    );
}

#[test]
fn invalid_roots_reject_creation_and_replacement_before_any_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let created = cli(root, &["create"]);
    let id = created["id"].as_str().unwrap();
    let before = metadata(root, id);
    for dirs in [
        json!([""]),
        json!(["missing"]),
        json!(["config.json"]),
        json!(null),
        json!(42),
    ] {
        agent(root, dirs);
        assert_eq!(cli(root, &["agent"])["agents"][0]["valid"], false);
        assert!(!run(BIN, root, &["create", "--parent", id]).status.success());
        assert!(!run(BIN, root, &["session", id, "--agent", "default"])
            .status
            .success());
        assert_eq!(metadata(root, id), before);
    }
    assert_eq!(super::session_entries(root), [id]);
}

fn create_inheriting(config: &Path, inherited: &str, args: &[&str]) -> String {
    let out = Command::new(BIN)
        .env("ORCHID_SESSION_ID", inherited)
        .arg("--config")
        .arg(config)
        .arg("create")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn inherited_parents_register_only_in_their_own_store_and_explicit_ids_win() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let parent = cli(root, &["create"]);
    let parent = parent["id"].as_str().unwrap();
    let child = create_inheriting(root, parent, &[]);
    let entry = &metadata(root, parent)["children"][&child];
    assert_eq!(
        entry,
        &json!({"id":child, "status":"idle", "version":1,
        "updated_at":metadata(root,&child)["updated_at"],"termination_reason":null})
    );
    let grandchild = create_inheriting(root, parent, &["--parent", &child]);
    assert_eq!(
        metadata(root, &child)["children"][&grandchild]["version"],
        1
    );
    let other = root.join("other");
    let remote = create_inheriting(&other, parent, &[]);
    assert_eq!(metadata(&other, &remote)["parent"], parent);
    assert_eq!(
        metadata(root, parent)["children"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(super::session_entries(&other), [remote]);
}

fn configure_connection(root: &Path, listener: &std::net::TcpListener) {
    orchid::config::init(root).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let connection = json!({"interface":"openai", "base_url":endpoint, "model":"local"});
    fs::write(root.join("connections/test.json"), connection.to_string()).unwrap();
}

fn bash_session(root: &Path, listener: &std::net::TcpListener) -> String {
    configure_connection(root, listener);
    let agent = json!({"prompt":"default", "connection":"test", "tools":["bash", "fs_read"]});
    fs::write(root.join("agents/default.json"), agent.to_string()).unwrap();
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    let created = cli(root, &["create", "--working-dir", work.to_str().unwrap()]);
    created["id"].as_str().unwrap().to_owned()
}

fn bash_result(root: &Path, id: &str, listener: &std::net::TcpListener, cmd: &str) -> Value {
    tool_result(root, id, listener, "bash", json!({"cmd":cmd}))
}

fn tool_result(
    root: &Path,
    id: &str,
    listener: &std::net::TcpListener,
    name: &str,
    args: Value,
) -> Value {
    let function = json!({"name":name, "arguments":args.to_string()});
    let call = json!({"index":0, "id":"probe", "function":function});
    answer(listener, json!({"tool_calls":[call]}));
    let request = answer(listener, json!({"content":"finished"}));
    cli(root, &["await", id, "--timeout", "5"]);
    let result = request["messages"].as_array().unwrap().last().unwrap();
    result["content"].clone()
}

#[test]
fn inherited_path_works_without_any_shell_setup() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let id = bash_session(root, &listener);
    let bin = root.join("my tools");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("some-command"),
        "#!/bin/sh\ncat \"$HOME/.some-config\"\n",
    )
    .unwrap();
    super::set_executable(&bin.join("some-command"));
    fs::write(root.join(".some-config"), "inherited\n").unwrap();
    let output = super::cli_command(BIN, root)
        .env("PATH", format!("{}:/bin:/usr/bin", bin.display()))
        .args(["send", "--id", &id, "start"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        bash_result(root, &id, &listener, "some-command"),
        "inherited\n"
    );
}

#[test]
fn bash_gets_session_context_without_host_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let id = bash_session(root, &listener);
    let session = root.join("sessions").join(&id);
    let output = super::cli_command(BIN, root)
        .env("HOST_ONLY", "unexpected")
        .env("ORCHID_PARENT_SESSION_ID", "wrong")
        .env("LANG", "")
        .args(["send", "--id", &id, "start"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let cmd = r#"
        test -d "$TMPDIR" && test -z "${SCRATCH_DIR+x}" || exit 1
        echo "$SHELL:$ORCHID_MODEL:$LANG:${HOST_ONLY-unset}:${ORCHID_PARENT_SESSION_ID-unset}"
        echo "$WORKSPACE"
        echo "$TMPDIR"
    "#;
    let uid = unsafe { libc::geteuid() };
    let tmp = std::path::PathBuf::from(format!("/tmp/orchid-{uid}/{id}"));
    let result = bash_result(root, &id, &listener, cmd);
    assert!(!session.join("tmp").exists());
    assert!(!session.join("scratch").exists());
    assert_eq!(
        result,
        format!(
            "/bin/bash:local:en_US.UTF-8:unset:unset\n{}/work {}\n{}\n",
            root.display(),
            tmp.canonicalize().unwrap().display(),
            tmp.display()
        )
    );
}

#[test]
fn file_tools_only_get_their_own_session_temp_grant() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let first = bash_session(root, &listener);
    let second = cli(root, &["create", "--working-dir", root.to_str().unwrap()]);
    let second = second["id"].as_str().unwrap();
    let write = |id: &str| {
        cli(root, &["send", "--id", id, "write"]);
        let cmd =
            r#"printf %s "$ORCHID_SESSION_ID" > "$TMPDIR/probe" && printf %s "$TMPDIR/probe""#;
        bash_result(root, id, &listener, cmd)
            .as_str()
            .unwrap()
            .to_owned()
    };
    let own = write(&first);
    let other = write(second);
    cli(root, &["send", "--id", &first, "read"]);
    let paths = json!({"paths":[own, other]});
    let result = tool_result(root, &first, &listener, "fs_read", paths);
    let files: Value = serde_json::from_str(result.as_str().unwrap()).unwrap();
    assert_eq!(files[&own], first);
    assert_eq!(
        files[&other]["error"],
        "path is outside the session workspace"
    );
}

#[test]
fn an_existing_session_picks_up_global_bash_setup() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let id = bash_session(root, &listener);
    // The CLI helper sets HOME to this temporary root. A previously
    // configured env.bash must not load the same profile a second time.
    let config = json!({"bash_setup":{"file":"~/.bashrc"}});
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    fs::write(root.join("env.bash"), ". ~/.bashrc\n").unwrap();
    let setup = r#"
        echo called >> "$HOME/seen"
        test -z "${NO_PROXY+x}" || return 1
        export RC_VALUE=ready
    "#;
    fs::write(root.join(".bashrc"), setup).unwrap();
    cli(root, &["send", "--id", &id, "start"]);
    let cmd = r#"echo "$RC_VALUE:${NO_PROXY-unset}"; /bin/bash -c 'echo "$RC_VALUE"'"#;
    assert_eq!(
        bash_result(root, &id, &listener, cmd),
        "ready:unset\nready\n"
    );
    assert_eq!(fs::read_to_string(root.join("seen")).unwrap(), "called\n");
    assert_eq!(
        metadata(root, &id)["agent"]["workspace"],
        json!([root.join("work")])
    );
}

fn configure_family(root: &Path, listener: &std::net::TcpListener) {
    configure_connection(root, listener);
    let parent = json!({"prompt":"default", "connection":"test", "tools":["bash"]});
    let child =
        json!({"prompt":"default", "hooks":{"on-event":[{"run":"\"$ORCHID_CONFIG/reply.sh\""}]}});
    fs::write(root.join("agents/default.json"), parent.to_string()).unwrap();
    fs::write(root.join("agents/child.json"), child.to_string()).unwrap();
    fs::write(
        root.join("reply.sh"),
        "#!/bin/sh\n\"$ORCHID_BIN\" send --id \"$REPORT_TO\" --no-run -- child-ready\n",
    )
    .unwrap();
    super::set_executable(&root.join("reply.sh"));
}

#[test]
fn bash_parent_can_create_a_child_and_receive_a_hook_message() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    configure_family(root, &listener);
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    let created = cli(root, &["create", "--working-dir", work.to_str().unwrap()]);
    let id = created["id"].as_str().unwrap();
    cli(root, &["send", "--id", id, "start"]);
    let cmd = r#"
        set -e
        export REPORT_TO="$ORCHID_SESSION_ID"
        child=$("$ORCHID_BIN" create --agent child | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
        "$ORCHID_BIN" send --no-run --id "$child" hello
    "#;
    let call = json!({"index":0, "id":"create", "function":{"name":"bash", "arguments":json!({"cmd":cmd}).to_string()}});
    let _ = answer(&listener, json!({"tool_calls":[call]}));
    let request = answer(&listener, json!({"content":"finished"}));
    cli(root, &["await", id, "--timeout", "5"]);
    let saved = cli(root, &["get", id]);
    let children = saved["metadata"]["children"].as_object().unwrap();
    assert_eq!(children.len(), 1, "{saved}");
    let child = children.values().next().unwrap();
    assert_eq!(child["version"], 2, "{saved}");
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "child-ready"),
        "{saved}"
    );
}

fn answer(server: &std::net::TcpListener, delta: Value) -> Value {
    let (stream, _, body) = super::http::request(server);
    let chunk = json!({"choices":[{"delta":delta}]});
    super::http::respond(
        stream,
        "200 OK",
        &format!("data: {chunk}\n\ndata: [DONE]\n\n"),
    );
    serde_json::from_str(&body).unwrap()
}
