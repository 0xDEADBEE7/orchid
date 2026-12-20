//! Orchid CLI entry point, command dispatch and help.
mod cli_args;
mod cli_control;
mod cli_send;
mod cli_session;

use cli_args::{checked_value, invalid, options};
use orchid::{
    config::{init, Settings},
    store::{default_root, Store},
};
use std::{env, io, path::PathBuf, process::ExitCode};

/// Print one command result or a structured error.
fn main() -> ExitCode {
    match run(env::args().skip(1).collect()) {
        Ok(output) => {
            if !output.is_empty() {
                println!("{output}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({"error": "command_failed", "message": error.to_string()})
            );
            ExitCode::from(1)
        }
    }
}

/// Resolve global options and dispatch the requested command.
fn run(mut args: Vec<String>) -> io::Result<String> {
    let root = root_arg(&mut args)?;
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V") {
        return Ok(format!(
            "orchid {} (codex compatibility {})",
            env!("CARGO_PKG_VERSION"),
            orchid::client::openai_codex::compatibility::VERSION
        ));
    }
    let Some((name, args)) = args.split_first() else {
        return help(None);
    };
    // Help is answered before the root is touched, so it never has side effects.
    if let Some(topic) = help_topic(name, args) {
        return help(topic);
    }
    let command = find_command(name)?;
    // Absolute, so hooks and tools (which run elsewhere) reach the same store.
    let root = std::path::absolute(root)?;
    init(&root)?;
    let settings = Settings::load(&root)?;
    let store = Store::new(&root)?;
    (command.run)(args, &store, &settings)
}

type Handler = fn(&[String], &Store, &Settings) -> io::Result<String>;

/// A command and its help; the single source of `help` output.
struct Command {
    name: &'static str,
    usage: &'static str,
    /// One line, also shown in the global help.
    about: &'static str,
    details: &'static [&'static str],
    run: Handler,
}

const COMMANDS: &[Command] = &[
    Command {
        name: "create",
        usage: "create [--agent A] [--connection C] [--label L] [--working-dir D] [--parent ID]",
        about: "Creates a session from an agent",
        details: &[
            "  --agent A        agent to copy into the session (default \"default\")",
            "  --connection C   use connection C instead of the agent's",
            "  --label L        label shown by list",
            "  --working-dir D  start tools and hooks here (default config root)",
            "                   adds D to the agent's recursive workspace",
            "  --parent ID      register with this session (default $ORCHID_SESSION_ID)",
            "Prints {id, status, agent}.",
        ],
        run: |a, s, c| cli_session::create(s, c, a),
    },
    Command {
        name: "send",
        usage: "send --id ID [--no-run] [--] MESSAGE",
        about: "Stores a message and starts a worker; queues it while one runs",
        details: &[
            "  --no-run  store the message without starting a worker",
            "A message starting with '-' (even --help) must follow --.",
            "Prints {id, status: \"running\", pid}, {id, status: \"queued\", event_id},",
            "or {id, status, no_run}.",
        ],
        run: |a, s, c| cli_send::send(s, c, a),
    },
    Command {
        name: "await",
        usage: "await ID... [--timeout S]",
        about: "Waits (default 60s) until no listed session is running",
        details: &[
            "Prints {sessions: [{id, status, message, reason}]}; exits 0 if all are idle,",
            "1 if any failed, was cancelled or terminated, 2 on timeout.",
        ],
        run: |a, s, c| cli_control::await_sessions(s, c, a),
    },
    Command {
        name: "get",
        usage: "get ID [--last-message]",
        about: "Reads a session (never waits or changes it)",
        details: &[
            "metadata.children maps child IDs to their latest status and version.",
            "metadata.agent.workspace lists allowed tool directories.",
            "Prints the session, or {id, last_message}.",
        ],
        run: |a, s, _| cli_session::get(s, a),
    },
    Command {
        name: "list",
        usage: "list [--limit N] [--cursor TOKEN] | list --all",
        about: "Lists sessions by recent activity, newest first (default 100)",
        details: &[
            "Prints {sessions: [{id, label, updated_at, status}], cursor}.",
            "Pass the cursor back until null.",
        ],
        run: |a, s, _| cli_session::list(s, a),
    },
    Command {
        name: "labels",
        usage: "labels",
        about: "Lists all unarchived session IDs and labels for client-side search",
        details: &["Prints {sessions: [{id, label}]} in unspecified order."],
        run: |_, s, _| Ok(serde_json::json!({"sessions": s.labels()?}).to_string()),
    },
    Command {
        name: "set",
        usage: "set ID [--label L] [--working-dir D]",
        about: "Edits a session's label or working directory",
        details: &[
            "Changing the working directory replaces its automatic workspace entry.",
            "Prints {id, updated}.",
        ],
        run: |a, s, _| cli_session::set(s, a),
    },
    Command {
        name: "session",
        usage: "session ID --agent A",
        about: "Re-copies an agent (and its prompt) into a session",
        details: &["Prints {id, agent, updated}."],
        run: |a, s, c| cli_session::session(s, c, a),
    },
    Command {
        name: "stop",
        usage: "stop ID",
        about: "Ends a session's worker and its tool commands (alias kill)",
        details: &["Marks a running session cancelled. Prints {id, status}."],
        run: |a, s, c| cli_control::stop(s, c, a),
    },
    Command {
        name: "delete",
        usage: "delete ID",
        about: "Moves a session to archive/",
        details: &[
            "Wait for the session to finish or run 'orchid stop ID' before deleting it.",
            "Prints {id, archived}.",
        ],
        run: |a, s, _| cli_session::delete(s, a),
    },
    Command {
        name: "agent",
        usage: "agent",
        about: "Lists agents and whether they resolve",
        details: &["Prints {agents: [{name, prompt, connection, valid, error?}]}."],
        run: |_, _, c| cli_session::agent(c),
    },
    Command {
        name: "auth",
        usage: "auth list|add|test|login ...",
        about: "Manages connections and Codex logins",
        details: &[
            "  auth list        connections and Codex logins",
            "  auth add [NAME | --name NAME] [--provider P] [--base-url URL] [--model MODEL]",
            "           [--key-env VAR]",
            "           [--header KEY=VALUE]... [--default]",
            "                   guided setup; every prompt has a flag",
            "  auth test NAME   sends one test request through a connection",
            "  auth login NAME  signs in again with a ChatGPT subscription",
        ],
        run: |a, _, c| orchid::config::auth(c, a),
    },
    Command {
        name: "help",
        usage: "help [COMMAND]",
        about: "Prints this help, or a command's",
        details: &[
            "'COMMAND -h' and 'COMMAND --help' do the same without running COMMAND;",
            "after a -- separator, --help is ordinary data.",
        ],
        run: |a, _, _| help(help_topic("help", a).flatten()),
    },
    Command {
        name: "__run",
        usage: "__run --id ID",
        about: "Internal: runs a session's worker turn (started by send)",
        details: &[],
        run: |a, s, c| orchid::provider::command(s, c, a),
    },
];

/// Finds a command by name or alias.
fn find_command(name: &str) -> io::Result<&'static Command> {
    let name = if name == "kill" { "stop" } else { name };
    COMMANDS
        .iter()
        .find(|command| command.name == name)
        .ok_or_else(|| invalid(&format!("unknown command: {name}")))
}

/// Returns the help a command line asks for, if any (`Some(None)` is global
/// help): `help [COMMAND]`, `-h`/`--help` as the command, or either flag
/// anywhere before a `--` separator.
fn help_topic<'a>(name: &'a str, args: &'a [String]) -> Option<Option<&'a str>> {
    let args = options(args);
    if matches!(name, "help" | "-h" | "--help") {
        let topic = args.iter().find(|arg| !arg.starts_with('-'));
        return Some(topic.map(String::as_str));
    }
    args.iter()
        .any(|arg| arg == "-h" || arg == "--help")
        .then_some(Some(name))
}

/// Prints global help, or one command's.
fn help(topic: Option<&str>) -> io::Result<String> {
    let mut lines = Vec::new();
    if let Some(name) = topic {
        let command = find_command(name)?;
        lines.push(format!("orchid {}", command.usage));
        lines.push(command.about.to_owned());
        lines.extend(command.details.iter().map(|line| line.to_string()));
    } else {
        lines.push("orchid [--config DIR] COMMAND [ARGS]".to_owned());
        let public = COMMANDS.iter().filter(|c| !c.name.starts_with("__"));
        lines.extend(public.map(|c| format!("  {:<8} {}", c.name, c.about)));
        lines.push("Run 'orchid COMMAND --help' or 'orchid help COMMAND' for details.".into());
        lines.push("  --config DIR  configuration/session root (or $ORCHID_CONFIG)".into());
        lines.push("  --version     prints the version".into());
    }
    Ok(serde_json::json!({"ok":true,"help":lines.join("\n")}).to_string())
}

/// Extract the global configuration option. A help flag always remains
/// available to command dispatch, even immediately after `--config`.
fn root_arg(args: &mut Vec<String>) -> io::Result<PathBuf> {
    let flags = options(args);
    let Some(index) = flags
        .iter()
        .position(|a| a == "--config" || a.starts_with("--config="))
    else {
        return Ok(default_root());
    };
    let root = if flags.iter().any(|a| a == "-h" || a == "--help") {
        default_root()
    } else {
        checked_value(flags, "--config")?
            .map(PathBuf::from)
            .unwrap_or_else(default_root)
    };
    let separate = flags[index] == "--config"
        && flags
            .get(index + 1)
            .is_some_and(|v| !v.starts_with("--") && v != "-h");
    args.drain(index..=index + usize::from(separate));
    Ok(root)
}
