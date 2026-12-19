//! Commands for creating, inspecting and updating sessions.
use crate::cli_args::{checked_value, invalid, options};
use orchid::{config::Settings, Session, Store};
use std::{env, io};

/// Create a session with its own copy of the selected agent and prompt.
pub(super) fn create(store: &Store, settings: &Settings, args: &[String]) -> io::Result<String> {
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

/// List agents and whether their connections resolve.
pub(super) fn agent(settings: &Settings) -> io::Result<String> {
    serde_json::to_string(&serde_json::json!({"agents": settings.agent_summaries()?}))
        .map_err(io::Error::other)
}

/// Replace a session's agent and its prompt together.
pub(super) fn session(store: &Store, settings: &Settings, args: &[String]) -> io::Result<String> {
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
pub(super) fn list(store: &Store) -> io::Result<String> {
    let mut sessions = store.list_metadata()?;
    sessions.sort_by_key(|metadata| metadata.created_at);
    let sessions: Vec<_> = sessions
        .into_iter()
        .map(|metadata| serde_json::json!({"id": metadata.id, "label": metadata.label}))
        .collect();
    serde_json::to_string(&serde_json::json!({"sessions":sessions})).map_err(io::Error::other)
}

/// Read a session or just its latest assistant message.
pub(super) fn get(store: &Store, args: &[String]) -> io::Result<String> {
    let id = args.first().ok_or_else(|| invalid("get requires an id"))?;
    let session = store.load(id)?;
    if options(args).iter().any(|x| x == "--last-message") {
        return Ok(serde_json::json!({"id":id,"last_message":session.last_message()}).to_string());
    }
    serde_json::to_string(&session).map_err(io::Error::other)
}

/// Validate changes to the label and working directory before updating either.
pub(super) fn set(store: &Store, args: &[String]) -> io::Result<String> {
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

/// Move an inactive session to the archive.
pub(super) fn delete(store: &Store, args: &[String]) -> io::Result<String> {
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
