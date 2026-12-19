//! Workspace grants apply to file tools. Bash uses the worker's permissions.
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
fn dispatch_limits_only_file_tools_when_the_base_is_removed_from_the_workspace() {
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
        ("bash".into(), json!({"cmd":"echo shell > from-bash"})),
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
    for result in [&results[0]["sub/file"], results[1]] {
        assert!(result["error"].as_str().unwrap().contains("workspace"));
    }
    assert!(!work.join("created").exists());
    assert_eq!(results[2], "");
    assert_eq!(
        fs::read_to_string(work.join("from-bash")).unwrap(),
        "shell\n"
    );
}

#[test]
fn empty_and_retargeted_workspaces_do_not_grant_the_base_or_link_target() {
    let (_dir, mut settings, work, shared) = workspace();
    fs::rename(&shared, shared.with_file_name("moved")).unwrap();
    symlink(work.join("../work-other"), &shared).unwrap();
    assert!(tools::read_from(&settings, &["shared/secret".into()], &work).is_err());
    settings.agent.workspace = Some(vec![]);
    assert!(tools::read_from(&settings, &["sub/file".into()], &work).is_err());
}

#[test]
fn bash_and_its_children_can_read_and_write_outside_the_file_workspace() {
    let (_dir, mut settings, work, _shared) = workspace();
    settings.agent.workspace = Some(vec![]);
    let cmd = r#"
        cat shared/file-link
        /bin/bash -c 'echo child > ../work-other/new'
        echo parent >> ../work-other/new
    "#;
    assert_eq!(
        tools::bash_in(&settings, cmd, &work).unwrap(),
        "private-data"
    );
    assert_eq!(
        fs::read_to_string(work.join("../work-other/new")).unwrap(),
        "child\nparent\n"
    );
    assert!(tools::read_from(&settings, &["../work-other/new".into()], &work).is_err());
}
