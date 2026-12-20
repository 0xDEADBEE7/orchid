//! Provides the command functionality.
use super::{lifecycle::run_turn, Provider};
use crate::config::Settings;
use crate::model::{Event, EventKind, Session, Status};
use serde_json::json;
use std::io;

/// Capture the agent and prompt together, then release the lock before
/// resolving credentials or calling a provider.
pub fn run_command(
    store: &crate::store::Store,
    settings: &Settings,
    args: &[String],
) -> io::Result<String> {
    let id = command_id(args)?;
    let (mut session, prompt) = load_session(store, settings, &id)?;
    session.metadata.pid = Some(std::process::id());
    let mut settings = settings.for_session(&session);
    // Record setup failures so the session does not stay marked running.
    let provider = match prompt.and_then(|text| {
        let provider = configured_provider(&mut settings, text)?;
        if settings.agent.tools.iter().any(|tool| tool == "bash") {
            crate::tools::bash::prepare(&mut settings, &session, &provider.model)?;
        }
        Ok(provider)
    }) {
        Ok(provider) => provider,
        Err(error) => {
            return finish_failure(store, &settings, &id, session.events.len(), session, error)
        }
    };
    run_provider(store, &settings, &id, session, &provider)
}

/// Log failures that prevent loading the worker's session.
fn load_session(
    store: &crate::store::Store,
    settings: &Settings,
    id: &str,
) -> io::Result<(Session, io::Result<String>)> {
    settings.log(
        id,
        "info",
        "worker started",
        json!({"pid": std::process::id()}),
    );
    store.load_for_worker(id).inspect_err(|error| {
        let fields = json!({"error": error.to_string()});
        settings.log(id, "error", "worker failed to load session", fields);
    })
}

/// Run another turn if a message arrived while the worker was finishing.
fn run_provider(
    store: &crate::store::Store,
    settings: &Settings,
    id: &str,
    mut session: Session,
    provider: &dyn Provider,
) -> io::Result<String> {
    // Only new events fire hooks. Queue delivery and rotation move the cursor.
    loop {
        let fired = std::cell::Cell::new(session.events.len());
        let reply = match run_turn(
            provider,
            settings,
            &mut session,
            |session| {
                store.save_progress(session)?;
                let blocked = crate::hooks::fire_events(settings, session, fired.get());
                fired.set(session.events.len());
                Ok(blocked)
            },
            |session| {
                let drained = store.drain(session);
                // Even on a failed drain, send already ran their hooks.
                fired.set(session.events.len());
                drained
            },
            Some(&mut |session, events| {
                store.rotate(session, events)?;
                fired.set(events.len());
                Ok(())
            }),
        ) {
            Ok(reply) => reply,
            Err(error) => return finish_failure(store, settings, id, fired.get(), session, error),
        };
        let last = session.events.len() - 1;
        if !store.finish(&mut session, Status::Idle)? {
            return finish_success(store, settings, id, session, reply, last);
        }
    }
}

/// Returns the session id passed to the worker.
fn command_id(args: &[String]) -> io::Result<String> {
    args.windows(2)
        .find(|pair| pair[0] == "--id")
        .map(|pair| pair[1].clone())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "__run requires --id"))
}

/// Resolve the worker's connection, including named aliases for echo.
fn configured_provider(
    settings: &mut Settings,
    system_prompt: String,
) -> io::Result<super::ClientProvider> {
    let name = settings.agent.connection.as_str();
    if name.is_empty() {
        let hint = "no connection configured: set the agent's \"connection\"";
        return Err(io::Error::other(hint));
    }
    let resolved = settings
        .resolve_connection(name)
        .map_err(|error| io::Error::new(error.kind(), format!("connection {name}: {error}")))?;
    let client = crate::client::client_for(resolved.clone())
        .map_err(|error| io::Error::other(format!("connection {name}: {error}")))?;
    // Echo repeats its last input, which would discard earlier work.
    settings.agent.auto_compact &= resolved.connection.interface != "echo";
    Ok(super::ClientProvider {
        client,
        model: resolved.connection.model,
        system_prompt,
        tools: settings.agent.tools.clone(),
        params: resolved.params.into_iter().collect(),
    })
}

/// Performs the finish success operation.
fn finish_success(
    store: &crate::Store,
    settings: &Settings,
    id: &str,
    session: Session,
    reply: String,
    last: usize,
) -> io::Result<String> {
    settings.log(id, "info", "worker finished successfully", json!({}));
    turn_end(store, settings, &session, last);
    Ok(serde_json::json!({"id":id,"status":"idle","message":reply}).to_string())
}

/// Performs the finish failure operation.
fn finish_failure(
    store: &crate::store::Store,
    settings: &Settings,
    id: &str,
    first_unfired: usize,
    mut session: Session,
    error: io::Error,
) -> io::Result<String> {
    let message = error.to_string();
    let terminated = message.contains("token threshold") || message.starts_with("blocked by hook");
    session.metadata.termination_reason = Some(message.clone());
    let (kind, status) = if terminated {
        let reason = message.clone();
        (EventKind::Termination { reason }, Status::Terminated)
    } else {
        let message = message.clone();
        (EventKind::Failure { message }, Status::Failed)
    };
    // A failed call save stops dispatch before the tool gets a result. If
    // storage recovers, leave a valid transcript for the next turn.
    session.close_pending(&message);
    session.append(Event::new(kind));
    let failure = session.events.len() - 1;
    // Messages queued during the failed turn are kept in the transcript (their
    // hooks already ran in `send`); the session is released in the same step.
    store.finish(&mut session, status)?;
    // Include events first saved by finish, excluding any queued messages
    // appended after the failure.
    for event in &session.events[first_unfired..=failure] {
        let _ = crate::hooks::fire(settings, "on-event", event, &session);
    }
    turn_end(store, settings, &session, failure);
    settings.log(id, "error", "worker failed", json!({"error": message}));
    Err(error)
}

/// Fires on-turn-end with the event that ended the turn (the reply or the
/// failure), after success or failure.
fn turn_end(store: &crate::Store, settings: &Settings, session: &Session, index: usize) {
    let _ = crate::hooks::fire(settings, "on-turn-end", &session.events[index], session);
    if session.metadata.subscription.is_some() {
        let _ = store.refresh_subscription(&session.metadata.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{provider::StreamEvent, Store};
    use std::{fs, os::unix::fs::PermissionsExt};

    fn worker() -> (tempfile::TempDir, Store, Settings, Session) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::config::init(root).unwrap();
        let mut settings = Settings::load(root).unwrap();
        settings.agent.tools = vec!["fs_edit".into()];
        let script = root.join("record.sh");
        fs::write(&script, "#!/bin/sh\ncat >> seen\necho >> seen\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        settings.agent.hooks.insert(
            "on-event".into(),
            vec![crate::config::HookDefinition {
                conditions: Default::default(),
                run: "./record.sh".into(),
                timeout: None,
            }],
        );
        let store = Store::new(root).unwrap();
        let mut session = Session::new(None, None, Some(settings.agent.clone()));
        session.append(Session::message("user", "initial".into()));
        store.create(&session).unwrap();
        (dir, store, settings.for_session(&session), session)
    }

    fn marker() -> serde_json::Value {
        json!({"path":"marker", "edits":[{"old_string":"","new_string":"ran"}]})
    }

    #[test]
    fn failed_progress_save_stops_before_the_tool_runs() {
        // Simulate an I/O failure after receiving the first reply. If the worker
        // asks for a second one, let storage recover so a late save can succeed.
        struct Replies(std::path::PathBuf);
        impl Provider for Replies {
            fn stream(&self, session: &Session) -> io::Result<Vec<StreamEvent>> {
                if session.metadata.token_usage.requests == 0 {
                    fs::create_dir(&self.0)?;
                    return Ok(vec![StreamEvent::ToolCall {
                        name: "fs_edit".into(),
                        input: marker(),
                    }]);
                }
                fs::remove_dir(&self.0)?;
                Ok(vec![StreamEvent::Text("done".into())])
            }
        }

        let (dir, store, settings, session) = worker();
        let root = dir.path();
        let id = session.metadata.id.clone();
        let temporary = root.join("sessions").join(&id).join("metadata.json.tmp");
        let result = run_provider(&store, &settings, &id, session, &Replies(temporary));
        assert!(
            !root.join("marker").exists(),
            "tool ran after the save failed"
        );
        assert!(!root.join("seen").exists(), "hook ran before persistence");
        assert!(result.is_err());
    }

    #[test]
    fn failed_result_save_stops_the_next_tool_in_the_batch() {
        let (dir, _, settings, mut session) = worker();
        let calls = vec![("fs_edit".into(), marker()); 2];
        let mut save = |s: &mut Session| match &s.events.last().unwrap().kind {
            EventKind::ToolResult { .. } => Err(io::Error::other("result save failed")),
            _ => Ok(None),
        };
        let err = crate::provider::dispatch::try_execute(&settings, &mut session, calls, &mut save)
            .unwrap_err();
        assert_eq!(err.to_string(), "result save failed");
        assert_eq!(
            fs::read_to_string(dir.path().join("marker")).unwrap(),
            "ran"
        );
    }

    #[test]
    fn recovered_storage_records_the_interrupted_call_and_only_its_missing_hooks() {
        let (dir, store, settings, mut session) = worker();
        let root = dir.path();
        let id = session.metadata.id.clone();
        let fired = session.events.len();

        // Fail only at the call boundary. The failure record can be persisted.
        let error = crate::provider::dispatch::try_execute(
            &settings,
            &mut session,
            vec![("fs_edit".into(), marker())],
            &mut |_| Err(io::Error::other("save failed")),
        )
        .unwrap_err();
        assert!(!root.join("marker").exists());
        assert!(!root.join("seen").exists());
        let error = finish_failure(&store, &settings, &id, fired, session, error).unwrap_err();
        assert_eq!(error.to_string(), "save failed");

        let saved = store.load(&id).unwrap();
        assert_eq!(saved.metadata.status, Status::Failed);
        assert!(saved.pending_tool_call_ids().is_empty());
        let seen = fs::read_to_string(root.join("seen")).unwrap();
        let events: Vec<_> = seen
            .lines()
            .map(|line| {
                let hook: serde_json::Value = serde_json::from_str(line).unwrap();
                hook["event"]["event_type"].clone()
            })
            .collect();
        assert_eq!(events, ["tool_call", "tool_result", "failure"]);
    }
}
