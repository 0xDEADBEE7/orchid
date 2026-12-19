//! Check the boundary between trusted shell setup and the Bash tool.
use orchid::{
    agent::Agent,
    config::{Config, Settings, ENV_FILE},
    tools::bash_in,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

fn configured(setup: Value) -> (tempfile::TempDir, Settings, PathBuf) {
    super::bash_tool(json!({"bash_setup":setup}))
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
fn trusted_setup_can_source_other_files_without_granting_the_command_access() {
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
    let command = r#"
        greet
        echo "${PWD##*/}"
        cat "$ORCHID_CONFIG/extra.bash" 2>/dev/null || echo denied
        /bin/bash -c 'echo changed > "$ORCHID_CONFIG/extra.bash"' 2>/dev/null || echo denied
    "#;
    let result = bash_in(&settings, command, &work).unwrap();
    assert_eq!(result, "hello one=two\nthree\nwork\ndenied\ndenied\n");
    assert_eq!(
        fs::read_to_string(extra).unwrap(),
        "export FROM_PROFILE='one=two\nthree'"
    );
    fs::write(file, "export FROM_PROFILE=changed").unwrap();
    assert_eq!(
        bash_in(&settings, "echo $FROM_PROFILE", &work).unwrap(),
        "changed\n"
    );
}

#[test]
fn env_bash_runs_only_after_confinement_and_receives_the_exports() {
    let (_dir, mut settings, work) = configured(json!({"file":"rc"}));
    settings.session = Some("original".into());
    fs::write(
        settings.root.join("rc"),
        "export FROM_PROFILE=first ORCHID_SESSION_ID=wrong ORCHID_CONFIG=/wrong BASH_ENV=/wrong",
    )
    .unwrap();
    fs::write(
        settings.root.join(ENV_FILE),
        r#"
        (echo ran > "$ORCHID_CONFIG/marker") 2>/dev/null || :
        greet() { echo "$FROM_PROFILE:$ORCHID_SESSION_ID:${ORCHID_CONFIG##*/}"; }
        "#,
    )
    .unwrap();
    assert_eq!(
        bash_in(&settings, "greet", &work).unwrap(),
        "first:original:config\n"
    );
    assert!(!settings.root.join("marker").exists());
}

#[test]
fn selecting_env_bash_as_trusted_setup_does_not_source_it_twice() {
    let (_dir, mut settings, work) = configured(json!({"file":"./env.bash"}));
    fs::write(
        settings.root.join(ENV_FILE),
        r#"export ORCHID_TEST_SEQUENCE="${ORCHID_TEST_SEQUENCE}x""#,
    )
    .unwrap();
    let probe = r#"
        echo "$ORCHID_TEST_SEQUENCE"
        /bin/bash -c 'echo "$ORCHID_TEST_SEQUENCE"'
        cat "$ORCHID_CONFIG/env.bash" 2>/dev/null || echo denied
    "#;
    assert_eq!(bash_in(&settings, probe, &work).unwrap(), "x\nx\ndenied\n");
    let alias = settings.root.join("profile");
    fs::hard_link(settings.root.join(ENV_FILE), &alias).unwrap();
    settings.bash_setup.as_mut().unwrap().file = alias;
    assert_eq!(bash_in(&settings, probe, &work).unwrap(), "x\nx\ndenied\n");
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
fn denied_tools_and_invalid_workspaces_never_start_setup() {
    let (_dir, mut settings, work) = configured(json!({"file":"rc"}));
    fs::write(settings.root.join("rc"), "echo ran > marker").unwrap();
    settings.agent.workspace = Some(vec![]);
    assert!(bash_in(&settings, "true", &work).is_err());
    settings.agent.workspace = None;
    settings.agent.tools.clear();
    assert!(bash_in(&settings, "true", &work).is_err());
    assert!(!settings.root.join("marker").exists());
}
