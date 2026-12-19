use orchid::config::{init, Settings};
use serde_json::Value;
use std::{fs, io, path::PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "tools/path.rs"]
mod path;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "tools/setup.rs"]
mod setup;
#[path = "tools/workspace.rs"]
mod workspace;

fn read(settings: &Settings, paths: &[String]) -> io::Result<Value> {
    orchid::tools::read_from(settings, paths, &settings.root)
}

fn edit(settings: &Settings, path: &str, edits: &Value) -> io::Result<Value> {
    orchid::tools::edit_from(settings, path, edits, &settings.root)
}

fn with_tools(dir: &std::path::Path, tools: &[&str]) -> Settings {
    init(dir).unwrap();
    let mut settings = Settings::load(dir).unwrap();
    settings.agent.tools = tools.iter().map(|tool| tool.to_string()).collect();
    settings
}

fn bash_tool(config: Value) -> (tempfile::TempDir, Settings, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("config");
    let work = base.join("work");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    let settings = with_tools(&root, &["bash"]);
    (dir, settings, work)
}

#[test]
fn tools_are_denied_unless_the_agent_enables_them() {
    let dir = tempfile::tempdir().unwrap();
    init(dir.path()).unwrap();
    assert_eq!(
        read(&Settings::load(dir.path()).unwrap(), &["x".into()])
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn file_tools_stay_inside_the_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "ok").unwrap();
    std::fs::write(dir.path().join("outside"), "no").unwrap();
    let settings = with_tools(&root, &["fs_read"]);
    assert!(read(&settings, &["file".into()]).is_ok());
    assert_eq!(
        read(&settings, &["../outside".into()]).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn file_tools_check_symbolic_links_where_they_point() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "inside").unwrap();
    std::fs::write(dir.path().join("outside"), "secret").unwrap();
    let link = |target: &std::path::Path, name: &str| {
        std::os::unix::fs::symlink(target, root.join(name)).unwrap()
    };
    link(&root.join("file"), "inner");
    link(&dir.path().join("outside"), "escape");
    link(&dir.path().join("new"), "dangling");
    let settings = with_tools(&root, &["fs_read", "fs_edit"]);
    assert_eq!(
        read(&settings, &["inner".into()]).unwrap(),
        serde_json::json!({"inner":"inside"})
    );
    let edits = serde_json::json!([{"old_string":"secret","new_string":"changed"}]);
    for name in ["escape", "dangling"] {
        let read_error = read(&settings, &[name.into()]).unwrap_err();
        assert_eq!(read_error.kind(), io::ErrorKind::InvalidInput, "{name}");
        let edit_error = edit(&settings, name, &edits).unwrap_err();
        assert_eq!(edit_error.kind(), io::ErrorKind::InvalidInput, "{name}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("outside")).unwrap(),
        "secret"
    );
    assert!(!dir.path().join("new").exists());
}

#[test]
fn fs_read_supports_batch_calls() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), "A").unwrap();
    std::fs::write(dir.path().join("b"), "B").unwrap();
    let settings = with_tools(dir.path(), &["fs_read"]);
    assert_eq!(
        read(&settings, &["a".into(), "b".into()]).unwrap(),
        serde_json::json!({"a":"A","b":"B"})
    );
}

#[test]
fn fs_edit_applies_structured_edits() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file"), "old old").unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    edit(
        &settings,
        "file",
        &serde_json::json!([{"old_string":"old","new_string":"new","replace_all":true}]),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file")).unwrap(),
        "new new"
    );
}

#[test]
fn fs_edit_never_treats_invalid_utf8_as_a_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    let path = dir.path().join("file");
    let bytes = b"A\xffB";
    std::fs::write(&path, bytes).unwrap();
    let edits = serde_json::json!([{"old_string":"","new_string":"prefix"}]);

    let error = edit(&settings, "file", &edits).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn fs_edit_rejects_invalid_fields_without_publishing_earlier_edits() {
    let dir = tempfile::tempdir().unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    let path = dir.path().join("file");
    std::fs::write(&path, "one two").unwrap();

    for (field, invalid) in [
        ("old_string", serde_json::json!({"new_string":"x"})),
        (
            "old_string",
            serde_json::json!({"old_string":null,"new_string":"x"}),
        ),
        ("new_string", serde_json::json!({"old_string":"two"})),
        (
            "new_string",
            serde_json::json!({"old_string":"two","new_string":false}),
        ),
        (
            "replace_all",
            serde_json::json!({"old_string":"two","new_string":"x","replace_all":"false"}),
        ),
    ] {
        let edits = serde_json::json!([{"old_string":"one","new_string":"1"}, invalid]);
        let error = edit(&settings, "file", &edits).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("edit[1]"), "{error}");
        assert!(error.to_string().contains(field), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one two");
    }

    let deletion = serde_json::json!([{"old_string":"two","new_string":""}]);
    edit(&settings, "file", &deletion).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "one ");
}

#[test]
fn fs_edit_empty_pattern_prepends_once_even_with_replace_all() {
    let dir = tempfile::tempdir().unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    let path = dir.path().join("file");
    std::fs::write(&path, "body").unwrap();
    let edits = serde_json::json!([{"old_string":"","new_string":"pre"}]);
    edit(&settings, "file", &edits).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "prebody");

    let edits = serde_json::json!([{"old_string":"","new_string":"A","replace_all":true}]);
    edit(&settings, "file", &edits).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "Aprebody");
}

#[test]
fn fs_edit_creates_a_missing_file_after_all_edits_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    let path = dir.path().join("file");
    let mut edits = serde_json::json!([
        {"old_string":"","new_string":"aβc"},
        {"old_string":"missing","new_string":"B"}
    ]);
    let error = edit(&settings, "file", &edits).unwrap_err();
    assert!(error.to_string().contains("edit[1]"));
    assert!(error.to_string().contains("pattern not found"));
    assert!(!path.exists());

    edits[1]["old_string"] = "β".into();
    edit(&settings, "file", &edits).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "aBc");
}

#[test]
fn fs_edit_refuses_the_configuration_roots_ca_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("config");
    std::fs::create_dir(&root).unwrap();
    let settings = with_tools(&root, &["fs_edit"]);
    let edits = serde_json::json!([{"old_string":"","new_string":"planted"}]);
    // The root is the default working directory; a session elsewhere may contain it.
    for (path, base) in [
        ("ca-bundle.pem", root.as_path()),
        ("prompts/../ca-bundle.pem", root.as_path()),
        ("CA-Bundle.PEM", root.as_path()),
        ("config/ca-bundle.pem", dir.path()),
    ] {
        let error = orchid::tools::edit_from(&settings, path, &edits, base).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{path}");
    }
    // Nor through a link to where the bundle would be.
    std::os::unix::fs::symlink(root.join("ca-bundle.pem"), root.join("notes.pem")).unwrap();
    assert!(edit(&settings, "notes.pem", &edits).is_err());
    std::fs::remove_file(root.join("notes.pem")).unwrap();
    assert!(!root.join("ca-bundle.pem").exists());
    std::fs::write(root.join("ca-bundle.pem"), "user CA").unwrap();
    std::os::unix::fs::symlink(root.join("ca-bundle.pem"), root.join("notes.pem")).unwrap();
    let edits_user = serde_json::json!([{"old_string":"user CA","new_string":"planted"}]);
    assert!(edit(&settings, "notes.pem", &edits_user).is_err());
    assert!(edit(&settings, "ca-bundle.pem", &edits).is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("ca-bundle.pem")).unwrap(),
        "user CA"
    );
    // Only the root's bundle is protected.
    edit(&settings, "prompts/ca-bundle.pem", &edits).unwrap();
}

#[test]
fn fs_edit_reports_ambiguous_batch_edit_index() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file"), "same same").unwrap();
    let settings = with_tools(dir.path(), &["fs_edit"]);
    let error = edit(
        &settings,
        "file",
        &serde_json::json!([
            {"old_string":"","new_string":"prefix"},
            {"old_string":"same","new_string":"new"}
        ]),
    )
    .unwrap_err();
    assert!(error.to_string().contains("edit[1]"));
    assert!(error.to_string().contains("multiple locations"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file")).unwrap(),
        "same same"
    );
}

#[test]
fn bash_runs_the_roots_env_bash_first_and_finds_it_each_time() {
    let dir = tempfile::tempdir().unwrap();
    let (root, work) = (dir.path().join("config"), dir.path().join("work"));
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&work).unwrap();
    let settings = with_tools(&root, &["bash"]);
    let probe = r#"echo "[$AGENT_SETUP] $(greet 2>/dev/null) ${PWD##*/}""#;
    let run = || orchid::tools::bash_in(&settings, probe, &work).unwrap();
    assert_eq!(
        run(),
        Value::String("[]  work\n".into()),
        "no file, no setup"
    );
    // Exports and functions, as a bashrc has them, in the command's directory.
    let env_file = root.join(orchid::config::ENV_FILE);
    std::fs::write(
        &env_file,
        "export AGENT_SETUP=loaded\ngreet() { echo hi; }\n",
    )
    .unwrap();
    assert_eq!(run(), Value::String("[loaded] hi work\n".into()));
    std::fs::write(&env_file, "export AGENT_SETUP=changed\n").unwrap();
    assert_eq!(run(), Value::String("[changed]  work\n".into()));
}
