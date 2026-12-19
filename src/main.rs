//! Provides the main functionality.
mod cli_args;
mod cli_control;
mod cli_send;

use cli_args::{checked_value, invalid, options};
use orchid::{
    config::{init, Settings},
    model::Session,
    store::{default_root, Store},
};
use std::{env, io, path::PathBuf, process::ExitCode};

/// Performs the main operation.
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

/// Runs the requested operation.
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
            "  --working-dir D  existing directory; file tools are confined to it, hooks run in it",
            "  --parent ID      existing session to report to (default $ORCHID_SESSION_ID)",
            "Prints {id, status, agent}.",
        ],
        run: |a, s, c| create(s, c, a),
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
        details: &["Prints the session, or {id, last_message}."],
        run: |a, s, _| get(s, a),
    },
    Command {
        name: "list",
        usage: "list",
        about: "Lists sessions, oldest first",
        details: &["Prints {sessions: [{id, label}]}."],
        run: |_, s, _| list(s),
    },
    Command {
        name: "set",
        usage: "set ID [--label L] [--working-dir D]",
        about: "Edits a session's label or working directory",
        details: &["Prints {id, updated}."],
        run: |a, s, _| set(s, a),
    },
    Command {
        name: "session",
        usage: "session ID --agent A",
        about: "Re-copies an agent (and its prompt) into a session",
        details: &["Prints {id, agent, updated}."],
        run: |a, s, c| session(s, c, a),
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
        run: |a, s, _| delete(s, a),
    },
    Command {
        name: "agent",
        usage: "agent",
        about: "Lists agents and whether they resolve",
        details: &["Prints {agents: [{name, prompt, connection, valid, error?}]}."],
        run: |_, _, c| agent(c),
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

/// Performs the create operation.
fn create(store: &Store, settings: &Settings, args: &[String]) -> io::Result<String> {
    // Sessions created from another session's tools or hooks record it as
    // their parent, which the notify-parent hook reports back to.
    let parent = match checked_value(args, "--parent")? {
        Some(id) => Some(existing_session(store, id)?),
        // Unchecked: workers run `--config OTHER create`, a root their own id isn't in.
        None => env::var("ORCHID_SESSION_ID").ok(),
    };
    let label = checked_value(args, "--label")?;
    let working_dir = checked_value(args, "--working-dir")?
        .map(canonical_dir)
        .transpose()?;
    let name = checked_value(args, "--agent")?.unwrap_or_else(|| "default".into());
    let mut agent = settings.agent_named(&name)?;
    if let Some(connection) = checked_value(args, "--connection")? {
        agent.connection = connection;
    }
    let prompt = settings.prompt_text(&agent.prompt)?;
    let mut session = Session::new(label, working_dir, Some(agent));
    session.metadata.agent_name = Some(name.clone());
    session.metadata.parent = parent;
    let id = session.metadata.id.clone();
    store.create_with_prompt(&session, &prompt)?;
    Ok(serde_json::json!({"id":id,"status":"idle","agent":name}).to_string())
}

/// Returns `id` if it names an existing (not archived) session in this root,
/// without creating anything.
fn existing_session(store: &Store, id: String) -> io::Result<String> {
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\', '\0']) {
        return Err(invalid(&format!("--parent {id:?} is not a session id")));
    }
    match store.metadata(&id) {
        // Case-insensitive file systems and links can resolve other spellings.
        Ok(metadata) if metadata.id == id => Ok(id),
        Ok(_) => Err(invalid(&format!("--parent {id}: no such session"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(invalid(&format!("--parent {id}: no such session")))
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("--parent {id}: {error}"),
        )),
    }
}

/// Performs the agent operation.
fn agent(settings: &Settings) -> io::Result<String> {
    serde_json::to_string(&serde_json::json!({"agents": settings.agent_summaries()?}))
        .map_err(io::Error::other)
}

/// Performs the session operation.
fn session(store: &Store, settings: &Settings, args: &[String]) -> io::Result<String> {
    let id = args
        .first()
        .ok_or_else(|| invalid("session requires an id"))?;
    let name =
        checked_value(&args[1..], "--agent")?.ok_or_else(|| invalid("session requires --agent"))?;
    let agent = settings.agent_named(&name)?;
    let prompt = settings.prompt_text(&agent.prompt)?;
    store.update_with_prompt(id, &prompt, |session| {
        session.metadata.agent = agent;
        session.metadata.agent_name = Some(name.clone());
    })?;
    Ok(serde_json::json!({"id":id,"agent":name,"updated":true}).to_string())
}

/// Lists sessions' ids and labels, oldest first, reading only their metadata.
fn list(store: &Store) -> io::Result<String> {
    let mut sessions = store.list_metadata()?;
    sessions.sort_by_key(|metadata| metadata.created_at);
    let sessions: Vec<_> = sessions
        .into_iter()
        .map(|metadata| serde_json::json!({"id": metadata.id, "label": metadata.label}))
        .collect();
    serde_json::to_string(&serde_json::json!({"sessions":sessions})).map_err(io::Error::other)
}

/// Performs the get operation.
fn get(store: &Store, args: &[String]) -> io::Result<String> {
    let id = args.first().ok_or_else(|| invalid("get requires an id"))?;
    let session = store.load(id)?;
    if options(args).iter().any(|x| x == "--last-message") {
        return Ok(serde_json::json!({"id":id,"last_message":session.last_message()}).to_string());
    }
    serde_json::to_string(&session).map_err(io::Error::other)
}

/// Performs the set operation.
fn set(store: &Store, args: &[String]) -> io::Result<String> {
    let id = args
        .first()
        .ok_or_else(|| invalid("set requires an id"))?
        .clone();
    if let Some(flag) = args[1..]
        .iter()
        .filter(|arg| arg.starts_with("--"))
        .find(|arg| !matches!(arg.split('=').next(), Some("--label" | "--working-dir")))
    {
        return Err(invalid(&format!("set: unknown flag {flag}")));
    }
    let label = checked_value(&args[1..], "--label")?;
    let dir = checked_value(&args[1..], "--working-dir")?
        .map(canonical_dir)
        .transpose()?;
    store.update(&id, |s| {
        if label.is_some() {
            s.metadata.label = label;
        }
        if dir.is_some() {
            s.metadata.working_dir = dir;
        }
    })?;
    Ok(serde_json::json!({"id":id,"updated":true}).to_string())
}

/// Performs the delete operation.
fn delete(store: &Store, args: &[String]) -> io::Result<String> {
    let id = args
        .first()
        .ok_or_else(|| invalid("delete requires an id"))?;
    store.archive(id)?;
    Ok(serde_json::json!({"id":id,"archived":true}).to_string())
}

/// Resolves a working directory to an existing absolute path, so tools and hooks
/// agree on it regardless of where a command was run.
fn canonical_dir(dir: String) -> io::Result<String> {
    let path = std::fs::canonicalize(&dir).map_err(|error| {
        io::Error::new(error.kind(), format!("working directory {dir}: {error}"))
    })?;
    if !path.is_dir() {
        return Err(invalid(&format!(
            "working directory {dir} is not a directory"
        )));
    }
    Ok(path.to_string_lossy().into_owned())
}
