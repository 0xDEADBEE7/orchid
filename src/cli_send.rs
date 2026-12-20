//! Provides the cli send functionality.
use crate::cli_args::{checked_value, invalid, options, positional};
use orchid::{
    config::Settings,
    model::{Session, Status},
    store::Store,
};
use std::{
    env,
    fs::OpenOptions,
    io,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

/// Parse flags only before the separator so even a flag can be sent literally.
pub fn send(store: &Store, settings: &Settings, args: &[String]) -> io::Result<String> {
    let flags = options(args);
    if flags.iter().any(|arg| arg == "--await") {
        return Err(invalid("send does not support --await; use await <ID>"));
    }
    let no_run = flags.iter().any(|arg| arg == "--no-run");
    let id = checked_value(flags, "--id")?.ok_or_else(|| invalid("send requires --id"))?;
    let known = |s: &str| matches!(s, "--id" | "--no-run") || s.starts_with("--id=");
    if let Some(flag) = flags.iter().find(|s| s.starts_with('-') && !known(s)) {
        return Err(invalid(&format!("send: unknown flag {flag}")));
    }
    let messages = positional(args, "--id");
    let message = messages
        .first()
        .ok_or_else(|| invalid("send requires a message"))?;
    run_send(store, settings, &id, message, no_run)
}

/// Performs the run send operation.
fn run_send(
    store: &Store,
    settings: &Settings,
    id: &str,
    message: &str,
    no_run: bool,
) -> io::Result<String> {
    // Reconciling first means a dead worker's stale `running` status never blocks.
    let (session, added) = store.reconcile(id)?;
    let settings = &settings.for_session(&session);
    if let Some(from) = added {
        let _ = orchid::hooks::fire_events(settings, &session, from);
    }
    // Hooks for a user message run before it is stored or queued, so a block
    // (exit 2) keeps it out of the transcript.
    let event = Session::message("user", message.to_owned());
    let mut preview = session.clone();
    preview.metadata.refresh_subscription(&settings.root);
    preview.append(event.clone());
    if let Some(reason) = orchid::hooks::fire_events(settings, &preview, session.events.len()) {
        let reason = format!("blocked by hook: {reason}");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
    }
    let event_id = event.event_id.clone();
    // While a worker runs, the message is queued and delivered before its next request.
    let Some(session) = store.deliver(id, event, !no_run)? else {
        return Ok(serde_json::json!({"id":id,"status":"queued","event_id":event_id}).to_string());
    };
    if no_run {
        return Ok(
            serde_json::json!({"id":id,"status":session.metadata.status,"no_run":true}).to_string(),
        );
    }
    start_worker(store, settings, id)
}

/// Performs the start worker operation.
fn start_worker(store: &Store, settings: &Settings, id: &str) -> io::Result<String> {
    settings.log(id, "info", "send accepted", serde_json::json!({}));
    let child = match spawn_worker(settings, id) {
        Ok(child) => child,
        Err(error) => {
            let fields = serde_json::json!({"error": error.to_string()});
            settings.log(id, "error", "worker spawn failed", fields);
            store.update(id, |session| {
                session.metadata.status = Status::Idle;
                session.metadata.pid = None;
            })?;
            return Err(error);
        }
    };
    // A fast worker may already have released the session or another sender
    // may have claimed it while the worker was starting.
    store.update(id, |session| {
        if session.metadata.pid == Some(std::process::id()) {
            session.metadata.pid = Some(child.id());
        }
    })?;
    settings.log(
        id,
        "info",
        "worker spawned",
        serde_json::json!({"pid": child.id()}),
    );
    Ok(serde_json::json!({"id":id,"status":Status::Running,"pid":child.id()}).to_string())
}

/// Performs the spawn worker operation.
fn spawn_worker(settings: &Settings, id: &str) -> io::Result<std::process::Child> {
    let stderr_path = settings
        .root
        .join("sessions")
        .join(id)
        .join("worker.stderr.log");
    let stderr = OpenOptions::new()
        .create(true)
        .append(true)
        .open(stderr_path)?;
    Command::new(env::current_exe()?)
        .arg("--config")
        .arg(&settings.root)
        .arg("__run")
        .arg("--id")
        .arg(id)
        // A worker's turn is a fresh root for hook nesting, and it leads its own
        // process group so `stop` can end its tool commands too.
        .env_remove("ORCHID_HOOK_DEPTH")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
}
