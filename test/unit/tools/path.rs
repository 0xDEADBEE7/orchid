//! A command on PATH should be usable without adding its installation to the workspace.
use super::bash_tool;
use orchid::{
    agent::Agent,
    tools::{bash_in, read_from},
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};

fn executable(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn setup_path_respects_order_and_only_exposes_executables() {
    let (_dir, settings, work) = bash_tool(json!({"bash_setup":{"file":"setup"}}));
    let bin = settings.root.join("bin [1] (+) \"test\"");
    fs::create_dir_all(bin.join("nested")).unwrap();
    let second = settings.root.join("second");
    fs::create_dir(&second).unwrap();
    let setup = r#"
        export FIRST="$ORCHID_CONFIG/"'bin [1] (+) "test"'
        export PATH="$FIRST:$ORCHID_CONFIG/missing:$ORCHID_CONFIG/second:$FIRST:/bin:/usr/bin"
    "#;
    fs::write(settings.root.join("setup"), setup).unwrap();
    fs::write(bin.join("private"), "not executable").unwrap();
    executable(&bin.join("nested/other"), "echo nested");
    executable(&second.join("orchid-arbitrary"), "echo second");
    let probe = r#"
        orchid-arbitrary
        /bin/bash -c 'orchid-arbitrary'
        cat "$FIRST/private" 2>/dev/null || echo denied
        "$FIRST/nested/other" 2>/dev/null || echo denied
        (echo replaced > "$FIRST/orchid-arbitrary") 2>/dev/null || echo denied
    "#;
    let run = || bash_in(&settings, probe, &work).unwrap();
    assert_eq!(run(), "second\nsecond\ndenied\ndenied\ndenied\n");
    executable(&bin.join("orchid-arbitrary"), "echo first");
    assert_eq!(run(), "first\nfirst\ndenied\ndenied\ndenied\n");
}

#[test]
fn linked_commands_run_without_granting_their_package_or_sibling_data() {
    let (_dir, settings, work) = bash_tool(json!({"bash_setup":{"file":"setup"}}));
    let bin = settings.root.join("bin");
    let package = settings.root.join("package");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&package).unwrap();
    symlink(&bin, settings.root.join("linked-bin")).unwrap();
    executable(&package.join("real"), "echo linked");
    fs::write(package.join("private"), "secret").unwrap();
    symlink("../package/real", bin.join("linked-tool")).unwrap();
    symlink("../package/private", bin.join("private-link")).unwrap();
    fs::write(
        settings.root.join("setup"),
        r#"export PATH="$ORCHID_CONFIG/linked-bin:/bin:/usr/bin""#,
    )
    .unwrap();
    let probe = r#"
        linked-tool
        cat "$ORCHID_CONFIG/linked-bin/private-link" 2>/dev/null || echo denied
        (echo replaced > "$ORCHID_CONFIG/package/real") 2>/dev/null || echo denied
    "#;
    assert_eq!(
        bash_in(&settings, probe, &work).unwrap(),
        "linked\ndenied\ndenied\n"
    );
}

#[test]
fn path_edits_inside_the_sandbox_cannot_expand_access() {
    let (_dir, settings, work) = bash_tool(json!({"bash_setup":{"file":"setup"}}));
    let hidden = settings.root.join("hidden");
    fs::create_dir(&hidden).unwrap();
    executable(&hidden.join("private-tool"), "echo outside");
    symlink(hidden.join("private-tool"), work.join("planted")).unwrap();
    symlink(&hidden, work.join("redirect")).unwrap();
    executable(&work.join("local-tool"), "echo local");
    let setup = r#"
        export PATH="$ORCHID_CONFIG/../work:$ORCHID_CONFIG/../work/redirect::../config/hidden:/bin:/usr/bin"
    "#;
    fs::write(settings.root.join("setup"), setup).unwrap();
    let probe = r#"
        local-tool
        planted 2>/dev/null || echo denied
        private-tool 2>/dev/null || echo denied
        export PATH="$ORCHID_CONFIG/hidden:$PATH"
        private-tool 2>/dev/null || echo denied
    "#;
    assert_eq!(
        bash_in(&settings, probe, &work).unwrap(),
        "local\ndenied\ndenied\ndenied\n"
    );
    fs::write(
        settings.root.join("env.bash"),
        r#"export PATH="$ORCHID_CONFIG/hidden:$PATH""#,
    )
    .unwrap();
    let via_env = "private-tool 2>/dev/null || echo denied";
    assert_eq!(bash_in(&settings, via_env, &work).unwrap(), "denied\n");
}

#[test]
fn extra_files_and_directories_are_read_only_and_bash_only() {
    let config = json!({"bash_read_only":["share","file-link"]});
    let (_dir, mut settings, work) = bash_tool(config.clone());
    let root = &settings.root;
    fs::create_dir_all(root.join("share/sub")).unwrap();
    fs::write(root.join("share/sub/data"), "allowed\n").unwrap();
    fs::write(root.join("data"), "allowed\n").unwrap();
    fs::write(root.join("secret"), "secret\n").unwrap();
    symlink("data", root.join("file-link")).unwrap();
    symlink("../secret", root.join("share/link")).unwrap();
    let probe = r#"
        cat "$ORCHID_CONFIG/share/sub/data" "$ORCHID_CONFIG/file-link"
        cat "$ORCHID_CONFIG/share/link" 2>/dev/null || echo denied
        (echo changed > "$ORCHID_CONFIG/file-link") 2>/dev/null || echo denied
        (echo changed > "$ORCHID_CONFIG/share/new") 2>/dev/null || echo denied
        echo ok > local
    "#;
    assert_eq!(
        bash_in(&settings, probe, &work).unwrap(),
        "allowed\nallowed\ndenied\ndenied\ndenied\n"
    );
    assert_eq!(fs::read_to_string(work.join("local")).unwrap(), "ok\n");
    assert_eq!(fs::read_to_string(root.join("data")).unwrap(), "allowed\n");
    assert!(!root.join("share/new").exists());
    settings.agent.tools.push("fs_read".into());
    assert!(read_from(&settings, &["../config/data".into()], &work).is_err());
    let agent = json!({"prompt":"default", "bash_read_only":config["bash_read_only"]});
    assert!(serde_json::from_value::<Agent>(agent).is_err());
}

#[test]
fn invalid_read_only_paths_stop_setup_and_the_command() {
    for bad in ["", "missing"] {
        let config = json!({"bash_setup":{"file":"setup"}, "bash_read_only":[bad]});
        let (_dir, settings, work) = bash_tool(config);
        fs::write(settings.root.join("setup"), "echo setup > ran").unwrap();
        let error = bash_in(&settings, "echo command > ran", &work).unwrap_err();
        assert!(error.to_string().contains("bash_read_only"), "{error}");
        assert!(!settings.root.join("ran").exists());
        assert!(!work.join("ran").exists());
    }
}

#[test]
fn git_uses_a_read_only_identity_for_a_local_commit_and_push() {
    if !std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let config = json!({"bash_setup":{"file":"setup"}, "bash_read_only":[".gitconfig"]});
    let (_dir, settings, work) = bash_tool(config);
    let identity = "[user]\n name = Orchid Test\n email = test@example.invalid\n";
    fs::write(settings.root.join(".gitconfig"), identity).unwrap();
    let setup = r#"
        export HOME="$ORCHID_CONFIG" GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
        unset GIT_DIR GIT_WORK_TREE GIT_CONFIG_GLOBAL GIT_INDEX_FILE
        unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL
    "#;
    fs::write(settings.root.join("setup"), setup).unwrap();
    let script = r#"
        set -e
        git init --template= -q -b main repo
        git init --template= -q -b main --bare origin.git
        cd repo
        git remote add origin ../origin.git
        echo test > file
        git add file
        git commit -qm initial
        git status -sb -uall
        git remote
        git diff HEAD --stat
        git log -1 --format=%an
        git push -q origin main
        test "$(git rev-parse HEAD)" = "$(git --git-dir=../origin.git rev-parse main)"
        echo verified
    "#;
    let result = bash_in(&settings, script, &work).unwrap();
    assert_eq!(result, "## main\norigin\nOrchid Test\nverified\n");
}
