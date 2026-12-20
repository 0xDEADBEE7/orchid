use orchid::{
    config::{init, HookDefinition, Settings},
    hooks::{executable, fire, fire_events},
    model::Session,
    store::Store,
};
use std::{fs, os::unix::fs::PermissionsExt};

#[path = "hooks/notifications.rs"]
mod notifications;

fn settings(dir: &std::path::Path) -> Settings {
    init(dir).unwrap();
    Settings::load(dir).unwrap()
}

fn script(dir: &std::path::Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn command(root: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_orchid"))
        .env_remove("ORCHID_HOOK_DEPTH")
        .env_remove("ORCHID_SESSION_ID")
        .env_remove("ORCHID_CA_BUNDLE")
        .arg("--config")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn subscription_hooks_follow_the_login_even_before_usage_exists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init(root).unwrap();
    fs::create_dir(root.join("auth/tokens")).unwrap();
    fs::create_dir(root.join("usage")).unwrap();
    fs::write(root.join("auth/tokens/shared.json"), "{}").unwrap();
    fs::write(
        root.join("connections/alias.json"),
        r#"{"interface":"codex","auth":"shared"}"#,
    )
    .unwrap();
    fs::write(
        root.join("config.json"),
        r#"{"hooks":{
            "on-event":[{"script":"record","eq":{"subscription.auth":"shared"}}],
            "on-turn-end":[{"script":"refresh","eq":{"subscription.auth":"shared"}}]
        }}"#,
    )
    .unwrap();
    script(root, "record", "cat > received");
    script(
        root,
        "refresh",
        r#"echo '{"windows":[]}' > usage/shared.json"#,
    );
    for name in ["echo", "alias"] {
        let created = command(root, &["create", "--connection", name]);
        let id = created["id"].as_str().unwrap();
        command(root, &["send", "--no-run", "--id", id, "hello"]);
        assert_eq!(root.join("received").exists(), name == "alias");
    }
    let input: serde_json::Value = orchid::config::read_json(&root.join("received")).unwrap();
    let metadata = &input["session"]["metadata"];
    let auth = serde_json::json!({"auth":"shared"});
    assert_eq!(metadata["subscription"], auth);
    let id = metadata["id"].as_str().unwrap();
    let store = Store::new(root).unwrap();
    let message = Session::message("user", "go".into());
    let start = store.deliver(id, message, true).unwrap().unwrap();
    assert_eq!(serde_json::json!(start.metadata.subscription), auth);
    let settings = Settings::load(root).unwrap();
    let args = ["--id".into(), id.into()];
    assert!(orchid::provider::command(&store, &settings, &args).is_err());
    let snapshot = store.metadata(id).unwrap().subscription.unwrap();
    assert_eq!(snapshot.usage["windows"], serde_json::json!([]));
}

#[test]
fn sync_hook_receives_versioned_session_envelope_after_persist() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path());
    script(dir.path(), "hook.sh", "cat > received.json");
    settings.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "hook.sh".into(),
            timeout: Some(2),
        }],
    );
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    store.create(&session).unwrap();
    session = store
        .append_event(
            &session.metadata.id,
            Session::message("user", "hello".into()),
        )
        .unwrap();
    assert!(fire_events(&settings, &session, 0).is_none());
    let received: serde_json::Value =
        orchid::config::read_json(&dir.path().join("received.json")).unwrap();
    assert_eq!(received["version"], 1);
    assert_eq!(received["event"]["name"], "on-event");
    assert_eq!(received["session"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(store.load(&session.metadata.id).unwrap().events.len(), 1);
}

#[test]
fn global_hooks_run_before_agent_hooks_in_declared_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path());
    script(dir.path(), "one.sh", "echo one >> order");
    script(dir.path(), "two.sh", "echo two >> order");
    settings.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "one.sh".into(),
            timeout: None,
        }],
    );
    // Agent hooks run after the global ones.
    settings.agent.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "two.sh".into(),
            timeout: None,
        }],
    );
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    store.create(&session).unwrap();
    session = store
        .append_event(
            &session.metadata.id,
            Session::message("user", "hello".into()),
        )
        .unwrap();
    assert!(fire_events(&settings, &session, 0).is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("order")).unwrap(),
        "one\ntwo\n"
    );
}

#[test]
fn hook_timeout_fails_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path());
    script(dir.path(), "slow.sh", "sleep 1");
    settings.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "slow.sh".into(),
            timeout: Some(0),
        }],
    );
    let mut session = Session::new(None, None, None);
    let event = Session::message("user", "hello".into());
    session.append(event.clone());
    // A timeout is logged and does not block.
    let started = std::time::Instant::now();
    assert!(fire(&settings, "on-event", &event, &session).is_none());
    assert!(started.elapsed() < std::time::Duration::from_millis(900));
}

#[test]
fn executable_resolution_distinguishes_path_like_and_bare_names() {
    let dir = tempfile::tempdir().unwrap();
    let settings = settings(dir.path());
    assert_eq!(
        executable(&settings, "hooks/test.sh"),
        dir.path().join("hooks/test.sh")
    );
    assert_eq!(
        executable(&settings, "/bin/ls"),
        std::path::Path::new("/bin/ls").canonicalize().unwrap()
    );
    assert_eq!(executable(&settings, "ls"), std::path::PathBuf::from("ls"));
    std::fs::write(dir.path().join("ls"), "not executable").unwrap();
    assert_eq!(executable(&settings, "ls"), std::path::PathBuf::from("ls"));
}

#[test]
fn hooks_run_from_session_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path());
    std::fs::create_dir(dir.path().join("work")).unwrap();
    script(dir.path(), "pwd.sh", "pwd > cwd");
    settings.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "pwd.sh".into(),
            timeout: None,
        }],
    );
    let work = dir.path().join("work").to_string_lossy().into_owned();
    let mut session = Session::new(None, Some(work), None);
    let event = Session::message("user", "hello".into());
    session.append(event.clone());
    assert!(fire(&settings, "on-event", &event, &session).is_none());
    let actual = std::fs::read_to_string(dir.path().join("work/cwd")).unwrap();
    assert_eq!(
        std::path::Path::new(actual.trim()).canonicalize().unwrap(),
        dir.path().join("work").canonicalize().unwrap()
    );
}

#[test]
fn a_bash_hook_runs_the_roots_env_bash_first_and_a_sh_hook_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path());
    fs::write(
        dir.path().join(orchid::config::ENV_FILE),
        "export AGENT_SETUP=loaded\n",
    )
    .unwrap();
    for (name, shell) in [
        ("bash.sh", "/bin/bash"),
        ("env.sh", "/usr/bin/env bash"),
        ("sh.sh", "/bin/sh"),
    ] {
        let body = format!("#!{shell}\necho \"[$AGENT_SETUP]\" > {name}.out\n");
        fs::write(dir.path().join(name), body).unwrap();
        fs::set_permissions(dir.path().join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let hook = |script: &str| HookDefinition {
        conditions: Default::default(),
        script: script.into(),
        timeout: Some(5),
    };
    let hooks = vec![hook("bash.sh"), hook("env.sh"), hook("sh.sh")];
    settings.hooks.insert("on-event".into(), hooks);
    let mut session = Session::new(None, None, None);
    let event = Session::message("user", "hello".into());
    session.append(event.clone());
    assert!(fire(&settings, "on-event", &event, &session).is_none());
    let out = |name: &str| fs::read_to_string(dir.path().join(format!("{name}.out"))).unwrap();
    assert_eq!(out("bash.sh"), "[loaded]\n");
    assert_eq!(out("env.sh"), "[loaded]\n");
    // bash as `sh` ignores BASH_ENV.
    assert_eq!(out("sh.sh"), "[]\n");
}

#[test]
fn hook_timeout_stops_descendants_too() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut settings = settings(root);
    script(
        root,
        "guard.sh",
        "(: > started; sleep 2; : > late) >/dev/null 2>&1 &\nwait",
    );
    settings.hooks.insert(
        "on-event".into(),
        vec![HookDefinition {
            conditions: Default::default(),
            script: "guard.sh".into(),
            timeout: Some(1),
        }],
    );
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "test".into()));

    assert!(fire_events(&settings, &session, 0).is_none());
    assert!(root.join("started").exists());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!root.join("late").exists());
}

#[test]
fn a_nested_hook_timeout_lets_the_outer_hook_continue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init(root).unwrap();
    fs::write(
        root.join("config.json"),
        r#"{"hooks":{"on-event":[{"script":"outer","timeout":5},{"script":"inner","timeout":1}]}}"#,
    )
    .unwrap();
    script(
        root,
        "outer",
        r#"[ "$ORCHID_HOOK_DEPTH" = 1 ] || exit 0
           "$ORCHID_BIN" send --no-run --id "$ORCHID_SESSION_ID" nested && : > resumed"#,
    );
    script(
        root,
        "inner",
        r#"[ "$ORCHID_HOOK_DEPTH" = 2 ] || exit 0
           : > started; sleep 2; : > late"#,
    );
    let created = command(root, &["create", "--connection", "echo"]);
    let id = created["id"].as_str().unwrap();
    command(root, &["send", "--no-run", "--id", id, "hello"]);
    assert!(root.join("started").exists());
    assert!(root.join("resumed").exists());
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert!(!root.join("late").exists());
}

#[test]
fn stop_cancels_the_active_worker_hook_and_its_descendants() {
    check_hook_cancellation(
        r#"grep -q '"role":"assistant"' || exit 0
           [ ! -f started ] || exit 0
           (: > started; sleep 1; : > late) >/dev/null 2>&1 &
           wait"#,
    );
}

#[test]
fn stop_reaches_nested_hooks_even_when_the_script_ignores_term() {
    check_hook_cancellation(
        r#"case "$ORCHID_HOOK_DEPTH" in
             1) [ ! -f started ] && grep -q '"role":"assistant"' || exit 0 ;;
             3) trap '' TERM; : > started; sleep 1; : > late; exit 0 ;;
           esac
           "$ORCHID_BIN" send --no-run --id "$ORCHID_SESSION_ID" nested"#,
    );
}

fn check_hook_cancellation(body: &str) {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init(root).unwrap();
    fs::write(
        root.join("config.json"),
        r#"{"hooks":{"on-event":[{"script":"guard.sh","timeout":10}]}}"#,
    )
    .unwrap();
    script(root, "guard.sh", body);
    let created = command(root, &["create", "--connection", "echo"]);
    let id = created["id"].as_str().unwrap();
    command(root, &["send", "--id", id, "hello"]);
    let start = Instant::now();
    while !root.join("started").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "hook never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(command(root, &["stop", id])["status"], "cancelled");
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!root.join("late").exists());
}
