//! Check that all tool paths use the same session grants.
use super::with_tools;
use orchid::{config::Settings, provider::dispatch, tools, EventKind, Session};
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::PathBuf};

fn workspace() -> (tempfile::TempDir, Settings, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let work = base.join("work");
    let shared = base.join("shared (\"notes\")");
    for path in [&work, &shared] {
        fs::create_dir_all(path.join("sub")).unwrap();
        fs::write(path.join("sub/file"), "allowed").unwrap();
    }
    let outside = base.join("work-other");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "private-data").unwrap();
    symlink(&shared, work.join("shared")).unwrap();
    symlink(&outside, shared.join("escape")).unwrap();
    symlink(outside.join("secret"), shared.join("file-link")).unwrap();
    let mut settings = with_tools(&base.join("config"), &["bash", "fs_read", "fs_edit"]);
    settings.agent.workspace = Some(vec![shared.clone(), work.clone()]);
    (dir, settings, work, shared)
}

#[test]
fn reads_check_each_resolved_target_in_a_batch() {
    let (_dir, settings, work, shared) = workspace();
    let absolute = shared.join("sub/file").to_str().unwrap().to_owned();
    let files = tools::read_from(
        &settings,
        &[
            "sub/file".into(),
            absolute.clone(),
            "shared/sub/file".into(),
            "../work-other/secret".into(),
            "shared/escape/secret".into(),
            "shared/file-link".into(),
        ],
        &work,
    )
    .unwrap();
    for file in ["sub/file", &absolute, "shared/sub/file"] {
        assert_eq!(files[file], "allowed");
    }
    for file in [
        "../work-other/secret",
        "shared/escape/secret",
        "shared/file-link",
    ] {
        assert!(files[file]["error"].as_str().unwrap().contains("workspace"));
    }
}

#[test]
fn edits_allow_new_files_across_roots_and_reject_link_escapes() {
    let (_dir, settings, work, shared) = workspace();
    let absolute = shared.join("sub/file").to_str().unwrap().to_owned();
    let edits = json!([{"old_string":"","new_string":"new"}]);
    let edit = |name| tools::edit_from(&settings, name, &edits, &work);
    edit("shared/sub/created").unwrap();
    edit(&absolute).unwrap();
    assert_eq!(fs::read_to_string(&absolute).unwrap(), "newallowed");
    assert_eq!(
        fs::read_to_string(shared.join("sub/created")).unwrap(),
        "new"
    );
    for file in ["shared/escape/new", "../work-other/new", "shared/file-link"] {
        assert!(edit(file).is_err());
    }
    assert!(!work.join("../work-other/new").exists());
    assert_eq!(
        fs::read_to_string(work.join("../work-other/secret")).unwrap(),
        "private-data"
    );
}

#[test]
fn edits_refuse_a_workspace_hard_link_to_the_config_ca_bundle() {
    let (_dir, settings, work, shared) = workspace();
    let bundle = settings.root.join("ca-bundle.pem");
    fs::write(&bundle, "trusted").unwrap();
    fs::hard_link(&bundle, shared.join("notes")).unwrap();
    let edits = json!([{"old_string":"trusted","new_string":"changed"}]);
    let error = tools::edit_from(&settings, "shared/notes", &edits, &work).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read_to_string(bundle).unwrap(), "trusted");
}

#[test]
fn dispatch_treats_session_roots_as_authoritative_even_if_the_base_is_removed() {
    let (_dir, settings, work, shared) = workspace();
    let mut session = Session::new(
        None,
        Some(work.to_str().unwrap().into()),
        Some(settings.agent.clone()),
    );
    session.metadata.agent.workspace = Some(vec![shared]);
    let calls = vec![
        (
            "fs_read".into(),
            json!({"paths":["sub/file","shared/sub/file"]}),
        ),
        (
            "fs_edit".into(),
            json!({"path":"created","edits":[{"old_string":"","new_string":"new"}]}),
        ),
        ("bash".into(), json!({"cmd":"echo outside > created"})),
    ];
    dispatch::execute(&settings, &mut session, calls, &mut |_| None).unwrap();
    let results = session
        .events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ToolResult { content, .. } => Some(content),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results[0]["shared/sub/file"], "allowed");
    for result in [&results[0]["sub/file"], results[1], results[2]] {
        assert!(result["error"].as_str().unwrap().contains("workspace"));
    }
    assert!(!work.join("created").exists());
}

#[test]
fn empty_and_retargeted_workspaces_do_not_grant_the_base_or_link_target() {
    let (_dir, mut settings, work, shared) = workspace();
    fs::rename(&shared, shared.with_file_name("moved")).unwrap();
    symlink(work.join("../work-other"), &shared).unwrap();
    assert!(tools::read_from(&settings, &["shared/secret".into()], &work).is_err());
    assert!(tools::bash_in(&settings, "cat shared/secret", &work).is_err());
    settings.agent.workspace = Some(vec![]);
    assert!(tools::read_from(&settings, &["sub/file".into()], &work).is_err());
    assert!(tools::bash_in(&settings, "echo ran", &work).is_err());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn bash_children_and_redirections_are_confined_to_the_same_roots() {
    let (_dir, settings, work, shared) = workspace();
    let command = r#"
        cat sub/file
        /bin/bash -c 'cat shared/sub/file; echo child > shared/sub/new'
        cat ../work-other/secret 2>/dev/null || echo denied
        /bin/bash -c 'cat shared/file-link' 2>/dev/null || echo denied
        (printf leaked > shared/escape/new) 2>/dev/null || echo denied
        (printf leaked > ../work-other/secret) 2>/dev/null || echo denied
        (cd .. && cat work-other/secret) 2>/dev/null || echo denied
        cat "$ORCHID_CONFIG/config.json" 2>/dev/null || echo denied
    "#;
    let result = tools::bash_in(&settings, command, &work).unwrap();
    let output = result.as_str().unwrap();
    assert!(!output.contains("private-data"), "{output}");
    assert!(output.starts_with("allowedallowed"), "{output}");
    assert_eq!(output.matches("denied").count(), 6, "{output}");
    assert_eq!(
        fs::read_to_string(shared.join("sub/new")).unwrap(),
        "child\n"
    );
    assert!(!work.join("../work-other/new").exists());
    assert_eq!(
        fs::read_to_string(work.join("../work-other/secret")).unwrap(),
        "private-data"
    );
}
