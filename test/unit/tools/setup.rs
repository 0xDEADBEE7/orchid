//! Check the global startup file used by the Bash tool.
use orchid::{
    agent::Agent,
    config::{Config, Settings, ENV_FILE},
    tools::bash_in,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

fn configured(setup: Value) -> (tempfile::TempDir, Settings, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("config");
    let work = base.join("work");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&work).unwrap();
    let config = json!({"bash_setup":setup});
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    let settings = super::with_tools(&root, &["bash"]);
    (dir, settings, work)
}

#[test]
fn only_global_config_can_select_a_startup_file_and_shell() {
    let agent = json!({"prompt":"default", "bash_setup":{"file":"rc"}});
    assert!(serde_json::from_value::<Agent>(agent).is_err());
    for setup in [
        json!({}),
        json!({"file":"rc","shell":"./script"}),
        json!({"file":"rc","cmd":"true"}),
    ] {
        assert!(serde_json::from_value::<Config>(json!({"bash_setup":setup})).is_err());
    }
}

#[test]
fn setup_exports_variables_and_functions_and_keeps_the_session_working_directory() {
    let name = "tool's \"profile\" $HOME.bash";
    let (_dir, settings, work) = configured(json!({"file":name}));
    let file = settings.root.join(name);
    fs::write(
        &file,
        r#"
        echo banner
        echo warning >&2
        source ./extra.bash
        greet() { printf 'hello %s\n' "$FROM_PROFILE"; }
        export -f greet
        cd /
        "#,
    )
    .unwrap();
    let extra = settings.root.join("extra.bash");
    fs::write(&extra, "export FROM_PROFILE='one=two\nthree'").unwrap();
    let command = r#"greet; echo "${PWD##*/}""#;
    let result = bash_in(&settings, command, &work).unwrap();
    assert_eq!(result, "hello one=two\nthree\nwork\n");
    fs::write(file, "export FROM_PROFILE=changed").unwrap();
    assert_eq!(
        bash_in(&settings, "echo $FROM_PROFILE", &work).unwrap(),
        "changed\n"
    );
}

#[test]
fn explicit_setup_replaces_env_bash_and_preserves_orchid_variables() {
    let (_dir, mut settings, work) = configured(json!({"file":"rc"}));
    settings.session = Some("original".into());
    fs::write(
        settings.root.join("rc"),
        "export FROM_PROFILE=first ORCHID_SESSION_ID=wrong ORCHID_CONFIG=/wrong BASH_ENV=/wrong",
    )
    .unwrap();
    fs::write(
        settings.root.join(ENV_FILE),
        "echo ran > \"$ORCHID_CONFIG/marker\"",
    )
    .unwrap();
    let probe = r#"echo "$FROM_PROFILE:$ORCHID_SESSION_ID:${ORCHID_CONFIG##*/}:${BASH_ENV-unset}""#;
    assert_eq!(
        bash_in(&settings, probe, &work).unwrap(),
        "first:original:config:unset\n"
    );
    assert!(!settings.root.join("marker").exists());
}

#[test]
fn setup_path_can_launch_a_tool_that_reads_config_and_writes_a_cache() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, settings, work) = configured(json!({"file":"rc"}));
    let bin = settings.root.join("my tools");
    fs::create_dir(&bin).unwrap();
    let tool = bin.join("custom-cli");
    fs::write(
        &tool,
        r#"#!/bin/sh
        cat "$HOME/.custom-cli"
        echo updated > "$HOME/cache"
    "#,
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(settings.root.join(".custom-cli"), "signed in\n").unwrap();
    fs::write(
        settings.root.join("rc"),
        r#"
        export HOME="$ORCHID_CONFIG"
        export PATH="$HOME/my tools:$PATH"
    "#,
    )
    .unwrap();
    assert_eq!(
        bash_in(&settings, "custom-cli", &work).unwrap(),
        "signed in\n"
    );
    assert_eq!(
        fs::read_to_string(settings.root.join("cache")).unwrap(),
        "updated\n"
    );
}

#[test]
fn zsh_can_prepare_the_environment_for_bash() {
    if !std::path::Path::new("/bin/zsh").is_file() {
        return;
    }
    let (_dir, settings, work) = configured(json!({"file":".zshrc", "shell":"zsh"}));
    fs::write(
        settings.root.join(".zshrc"),
        "word=zsh\nexport FROM_ZSH=${(U)word}",
    )
    .unwrap();
    let command = r#"[[ -n "$BASH_VERSION" ]] && echo "$FROM_ZSH""#;
    assert_eq!(bash_in(&settings, command, &work).unwrap(), "ZSH\n");
}

#[test]
fn missing_or_failed_setup_stops_the_command_without_disclosing_output() {
    let (_dir, settings, work) = configured(json!({"file":"rc"}));
    let file = settings.root.join("rc");
    let run = || bash_in(&settings, "echo ran > marker", &work).unwrap_err();
    assert_eq!(run().kind(), std::io::ErrorKind::NotFound);
    for script in [
        "echo secret >&2; return 7",
        "echo secret; exit 0",
        "set -e\nfalse\necho secret",
    ] {
        fs::write(&file, script).unwrap();
        let error = run().to_string();
        assert!(error.contains("bash_setup rc"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }
    assert!(!work.join("marker").exists());
}

#[test]
fn disabled_bash_and_missing_working_directories_never_start_setup() {
    let (_dir, mut settings, work) = configured(json!({"file":"rc"}));
    fs::write(settings.root.join("rc"), "echo ran > marker").unwrap();
    assert!(bash_in(&settings, "true", &work.join("missing")).is_err());
    settings.agent.tools.clear();
    assert!(bash_in(&settings, "true", &work).is_err());
    assert!(!settings.root.join("marker").exists());
}

#[test]
fn git_finds_the_configured_home_for_a_local_commit_and_push() {
    if !std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let (_dir, settings, work) = configured(json!({"file":"setup"}));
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
