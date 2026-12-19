use orchid::{model::Session, Store};

#[test]
fn worker_save_does_not_restore_an_externally_edited_agent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();

    store
        .update(&id, |session| {
            session.metadata.agent.max_tokens = Some(120_000)
        })
        .unwrap();

    let mut stale = store.load(&id).unwrap();
    stale.metadata.agent.max_tokens = Some(1);
    stale.metadata.token_estimate = 60_000;
    store.save(&stale).unwrap();

    assert_eq!(
        store.load(&id).unwrap().metadata.agent.max_tokens,
        Some(120_000)
    );
}

#[test]
fn round_trips_and_archives_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(Some("test".into()), None, None);
    session.append(Session::message("user", "hello".into()));
    store.create(&session).unwrap();
    let session_dir = dir.path().join("sessions").join(&session.metadata.id);
    assert!(session_dir.join("metadata.json").exists());
    assert!(!session_dir.join("state.json").exists());
    assert_eq!(store.load(&session.metadata.id).unwrap(), session);
    store.archive(&session.metadata.id).unwrap();
    assert!(store.load(&session.metadata.id).is_err());
}

#[test]
fn reconciles_dead_running_processes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.status = orchid::model::Status::Running;
    session.metadata.pid = Some(999_999);
    store.create(&session).unwrap();
    let (recovered, _) = store.reconcile(&session.metadata.id).unwrap();
    assert_eq!(recovered.metadata.status, orchid::model::Status::Failed);
}

#[test]
fn event_stream_only_grows_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    store.create(&session).unwrap();
    let path = dir
        .path()
        .join("sessions")
        .join(&session.metadata.id)
        .join("events.jsonl");
    session.append(Session::message("user", "one".into()));
    store.save(&session).unwrap();
    let first = std::fs::read_to_string(&path).unwrap();
    session.metadata.label = Some("changed metadata only".into());
    store.save(&session).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
    session.append(Session::message("assistant", "two".into()));
    store.save(&session).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
}

#[test]
fn events_capture_the_active_connection() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.agent.connection = "premium".into();
    session.append(Session::message("user", "hello".into()));
    store.create(&session).unwrap();

    let line = std::fs::read_to_string(
        dir.path()
            .join("sessions")
            .join(&session.metadata.id)
            .join("events.jsonl"),
    )
    .unwrap();
    let event: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(event["connection"], "premium");
}

#[test]
fn legacy_events_without_a_connection_still_deserialize() {
    let event: orchid::model::Event = serde_json::from_value(serde_json::json!({
        "type": "message",
        "event_id": "legacy",
        "timestamp": "2026-01-01T00:00:00Z",
        "role": "user",
        "content": "hello",
        "token_usage": {
            "marginal_input": 0,
            "cumulative_input": 0,
            "cumulative_output": 0,
            "cumulative_cached_input": 0,
            "requests": 0,
            "method": ""
        }
    }))
    .unwrap();
    assert!(event.connection.is_none());
    assert!(matches!(event.kind, orchid::EventKind::Message { .. }));
}

#[test]
fn debug_logs_are_filtered_by_configured_level() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let record = orchid::model::LogRecord {
        event_id: uuid::Uuid::new_v4().to_string(),
        timestamp: chrono::Utc::now(),
        level: "debug".into(),
        message: "transport".into(),
        fields: serde_json::json!({}),
    };
    store.log_both(&id, &record, "info").unwrap();
    assert!(
        std::fs::read_to_string(dir.path().join("sessions").join(id).join("logs.jsonl"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn concurrent_appends_are_serialized_across_store_clones() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let mut workers = Vec::new();
    for index in 0..8 {
        let store = store.clone();
        let id = id.clone();
        workers.push(std::thread::spawn(move || {
            store
                .append_event(&id, Session::message("user", index.to_string()))
                .unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(store.load(&id).unwrap().events.len(), 8);
}

#[test]
fn messages_queue_while_a_worker_owns_the_session_and_drain_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    // A marker file left by the old lock implementation must not wedge writes.
    std::fs::write(dir.path().join("sessions").join(&id).join(".lock"), "").unwrap();
    // The first delivery claims the session for this (live) process.
    let mut owned = store
        .deliver(&id, Session::message("user", "one".into()), true)
        .unwrap()
        .unwrap();
    assert_eq!(owned.metadata.pid, Some(std::process::id()));
    for text in ["two", "three"] {
        assert!(store
            .deliver(&id, Session::message("user", text.into()), false)
            .unwrap()
            .is_none());
    }
    assert_eq!(store.load(&id).unwrap().events.len(), 1);
    store.drain(&mut owned).unwrap();
    let texts: Vec<_> = owned
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            orchid::EventKind::Message { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["one", "two", "three"]);
    // Messages queued with --no-run never start another turn by themselves.
    assert!(!store.finish(&mut owned, orchid::Status::Idle).unwrap());
    let done = store.load(&id).unwrap();
    assert_eq!(
        (done.metadata.status, done.metadata.pid, done.events.len()),
        (orchid::Status::Idle, None, 3)
    );
}

#[test]
fn stale_saves_keep_label_and_working_dir_set_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let stale = store.load(&id).unwrap();
    store
        .update(&id, |s| {
            s.metadata.label = Some("renamed".into());
            s.metadata.working_dir = Some("/tmp".into());
        })
        .unwrap();
    store.save(&stale).unwrap();
    let saved = store.load(&id).unwrap().metadata;
    assert_eq!(
        (saved.label.as_deref(), saved.working_dir.as_deref()),
        (Some("renamed"), Some("/tmp"))
    );
}

#[test]
fn reconcile_answers_open_tool_calls_of_a_dead_worker() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    let calls = vec![orchid::model::ToolCall {
        call_id: "c1".into(),
        name: "bash".into(),
        input: serde_json::json!({}),
    }];
    session.append(orchid::Event::new(orchid::EventKind::ToolCall { calls }));
    session.metadata.status = orchid::Status::Running;
    session.metadata.pid = Some(u32::MAX - 1);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let (reconciled, added) = store.reconcile(&id).unwrap();
    assert_eq!(added, Some(1));
    assert_eq!(reconciled.metadata.status, orchid::Status::Failed);
    assert!(reconciled.pending_tool_call_ids().is_empty());
}

#[test]
fn stored_event_lines_round_trip_including_retired_types() {
    // One real line of each type (content redacted), as written by earlier versions.
    let usage = r#"{"marginal_input":927,"cumulative_input":927,"cumulative_output":47,"cumulative_cached_input":0,"requests":1,"method":"provider_reported"}"#;
    let lines = [
        format!(
            r#"{{"type":"message","event_id":"a","timestamp":"2026-08-09T06:15:51.590698Z","role":"user","content":"x","token_usage":{usage}}}"#
        ),
        format!(
            r#"{{"type":"tool_call","event_id":"b","timestamp":"2026-08-09T06:15:54.922837Z","calls":[{{"call_id":"c","name":"bash","input":{{"cmd":"x"}}}}],"token_usage":{usage}}}"#
        ),
        format!(
            r#"{{"type":"tool_result","event_id":"d","timestamp":"2026-08-09T06:15:54.928810Z","call_id":"c","content":"x","connection":"codex","token_usage":{usage}}}"#
        ),
        format!(
            r#"{{"type":"failure","event_id":"e","timestamp":"2026-07-29T08:12:34.672475Z","message":"x","token_usage":{usage}}}"#
        ),
        format!(
            r#"{{"type":"termination","event_id":"f","timestamp":"2026-08-09T08:35:20.680714Z","reason":"x","token_usage":{usage}}}"#
        ),
    ];
    for line in &lines {
        let original: serde_json::Value = serde_json::from_str(line).unwrap();
        let event: orchid::Event = serde_json::from_str(line).unwrap();
        let mut expected = original.clone();
        expected
            .as_object_mut()
            .unwrap()
            .entry("connection")
            .or_insert(serde_json::Value::Null);
        assert_eq!(serde_json::to_value(&event).unwrap(), expected, "{line}");
    }
    let retired = format!(
        r#"{{"type":"usage","event_id":"g","timestamp":"2026-08-05T18:06:13.945391Z","input":927,"output":47,"token_usage":{usage}}}"#
    );
    let event: orchid::Event = serde_json::from_str(&retired).unwrap();
    assert_eq!(event.kind, orchid::EventKind::Other);
}

#[test]
fn finishing_after_a_failed_drain_keeps_each_queued_event_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let message = |text: &str| Session::message("user", text.into());
    let mut worker = store.deliver(&id, message("first"), true).unwrap().unwrap();
    let queue = || {
        let event = message("same text");
        let event_id = event.event_id.clone();
        assert!(store.deliver(&id, event, true).unwrap().is_none());
        event_id
    };
    let first = queue();
    let tmp = dir
        .path()
        .join("sessions")
        .join(&id)
        .join("metadata.json.tmp");
    std::fs::create_dir(&tmp).unwrap();
    assert!(store.drain(&mut worker).is_err());
    std::fs::remove_dir(&tmp).unwrap();

    worker.append(orchid::Event::new(orchid::EventKind::Failure {
        message: "save failed".into(),
    }));
    let second = queue();
    assert!(!store.finish(&mut worker, orchid::Status::Failed).unwrap());
    let saved = store.load(&id).unwrap();
    assert_eq!(saved.events.len(), 4);
    assert_eq!(saved.events[1].event_id, first);
    assert_eq!(saved.events[3].event_id, second);
}

#[test]
fn a_queued_run_request_continues_a_turn_but_never_a_failed_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let message = |text: &str| Session::message("user", text.into());
    let mut owned = store.deliver(&id, message("one"), true).unwrap().unwrap();
    store.deliver(&id, message("two"), true).unwrap();
    assert!(store.finish(&mut owned, orchid::Status::Idle).unwrap());
    assert_eq!(
        store.load(&id).unwrap().metadata.status,
        orchid::Status::Running
    );
    // A failed turn keeps queued messages in the transcript and releases the session.
    store.deliver(&id, message("three"), true).unwrap();
    assert!(!store.finish(&mut owned, orchid::Status::Failed).unwrap());
    let done = store.load(&id).unwrap();
    assert_eq!(
        (done.metadata.status, done.metadata.pid, done.events.len()),
        (orchid::Status::Failed, None, 3)
    );
}

#[test]
fn list_metadata_skips_entries_without_valid_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(Some("kept".into()), None, None);
    store.create(&session).unwrap();
    let sessions = dir.path().join("sessions");
    // A stray directory (e.g. left by a lock on an unknown id), a corrupt
    // metadata file and a plain file.
    std::fs::create_dir(sessions.join("stray")).unwrap();
    std::fs::write(sessions.join("stray").join(".flock"), "").unwrap();
    std::fs::create_dir(sessions.join("corrupt")).unwrap();
    std::fs::write(sessions.join("corrupt").join("metadata.json"), "{").unwrap();
    std::fs::write(sessions.join("notes.txt"), "").unwrap();
    assert_eq!(store.list_metadata().unwrap(), [session.metadata]);
}

#[test]
fn list_metadata_never_reads_event_streams() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "hello".into()));
    let id = session.metadata.id.clone();
    store.create(&session).unwrap();
    let events = dir.path().join("sessions").join(&id).join("events.jsonl");
    let mut text = std::fs::read_to_string(&events).unwrap();
    text.push_str("not json\n");
    std::fs::write(&events, text).unwrap();
    assert!(store.load(&id).is_err());
    let ids: Vec<_> = store
        .list_metadata()
        .unwrap()
        .into_iter()
        .map(|metadata| metadata.id)
        .collect();
    assert_eq!(ids, [id]);
}

#[test]
fn failed_prompt_write_leaves_the_previous_agent_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = &session.metadata.id;
    store.create_with_prompt(&session, "original").unwrap();
    let prompt = dir.path().join("sessions").join(id).join("prompt.md");
    // A directory forces the write to fail even when tests run as root.
    std::fs::rename(&prompt, prompt.with_extension("original")).unwrap();
    std::fs::create_dir(&prompt).unwrap();
    let result = store.update_with_prompt(id, "replacement", |s| {
        s.metadata.agent_name = Some("other".into());
        s.metadata.agent.connection = "echo".into();
    });
    assert!(result.is_err());
    assert_eq!(store.load(id).unwrap().metadata, session.metadata);
}

#[test]
fn finishing_a_worker_cannot_recreate_an_archived_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = &session.metadata.id;
    store.create_with_prompt(&session, "original").unwrap();
    let mut active = store
        .deliver(id, Session::message("user", "hi".into()), true)
        .unwrap()
        .unwrap();

    let error = store.archive(id).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ResourceBusy);
    assert_eq!(store.load(id).unwrap(), active);
    store.finish(&mut active, orchid::Status::Idle).unwrap();
    store.archive(id).unwrap();
    assert!(store.finish(&mut active, orchid::Status::Idle).is_err());
    assert!(store.save(&active).is_err());
    assert!(store.reconcile(id).is_err());
    assert!(!dir.path().join("sessions").join(id).exists());
    let prompt = dir.path().join("archive").join(id).join("prompt.md");
    assert_eq!(std::fs::read_to_string(prompt).unwrap(), "original");
}

#[test]
fn failed_message_append_cannot_claim_a_session() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let session = Session::new(None, None, None);
    let id = &session.metadata.id;
    store.create(&session).unwrap();
    let events = dir.path().join("sessions").join(id).join("events.jsonl");
    let original = fs::metadata(&events).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&events, readonly).unwrap();
    let send = || store.deliver(id, Session::message("user", "one".into()), true);
    let failed = send();
    fs::set_permissions(&events, original).unwrap();
    assert!(failed.is_err());
    assert_eq!(store.load(id).unwrap(), session);
    let retry = send().unwrap().unwrap();
    assert_eq!(retry.events.len(), 1);
    assert_eq!(retry.metadata.status, orchid::Status::Running);
}

#[test]
fn failed_metadata_publish_restores_prompt_and_event_bytes() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "existing".into()));
    store.create_with_prompt(&session, "original").unwrap();
    let id = &session.metadata.id;
    let path = dir.path().join("sessions").join(id);
    let metadata = path.join("metadata.json");
    let backup = path.join("saved.json");
    let events = path.join("events.jsonl");
    let original = fs::read(&events).unwrap();
    let result = store.update_with_prompt(id, "replacement", |s| {
        // Block the last rename after reading the original session.
        fs::rename(&metadata, &backup).unwrap();
        fs::create_dir(&metadata).unwrap();
        s.append(Session::message("assistant", "extra".into()));
    });
    assert!(result.is_err());
    fs::remove_dir(&metadata).unwrap();
    fs::rename(backup, metadata).unwrap();
    assert_eq!(fs::read(&events).unwrap(), original);
    assert_eq!(
        fs::read_to_string(path.join("prompt.md")).unwrap(),
        "original"
    );
    assert_eq!(store.load(id).unwrap(), session);
    assert!(!path.join("metadata.json.tmp").exists());
    assert!(!path.join("prompt.md.tmp").exists());
}
