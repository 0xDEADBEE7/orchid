use orchid::{
    config::Settings,
    model::{Event, EventKind, Session},
    provider::{run, run_with_progress, try_run_with_progress, Provider, StreamEvent},
    Store,
};
use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Chunks;
impl Provider for Chunks {
    fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
        Ok(vec![
            StreamEvent::Text("a".into()),
            StreamEvent::Text("b".into()),
            StreamEvent::Done,
        ])
    }
}

struct Summarising(Cell<usize>);

impl Provider for Summarising {
    fn summarize(&self, _: Vec<orchid::client::Message>) -> io::Result<Vec<StreamEvent>> {
        self.0.set(self.0.get() + 1);
        Ok(vec![
            StreamEvent::Text("older work".into()),
            StreamEvent::Done,
        ])
    }

    fn stream(&self, session: &Session) -> io::Result<Vec<StreamEvent>> {
        Chunks.stream(session)
    }
}

fn over_limit_worker(root: &std::path::Path) -> (Settings, Store, Session) {
    orchid::config::init(root).unwrap();
    let store = Store::new(root).unwrap();
    let mut settings = Settings::load(root).unwrap();
    settings.agent.connection = "local".into();
    settings.agent.max_tokens = Some(4000);
    settings.agent.auto_compact = true;
    let mut session = Session::new(None, None, Some(settings.agent.clone()));
    session.append(Session::message("user", "x".repeat(6000)));
    session.append(Session::message("assistant", "y".repeat(6000)));
    store.create(&session).unwrap();
    let user = Session::message("user", "z".repeat(4500));
    let worker = store
        .deliver(&session.metadata.id, user, true)
        .unwrap()
        .unwrap();
    (settings, store, worker)
}

#[test]
fn public_progress_persists_rotation_before_saving_the_reply() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, store, mut session) = over_limit_worker(dir.path());
    let id = session.metadata.id.clone();
    let path = dir.path().join("sessions").join(&id);
    let original = std::fs::read(path.join("events.jsonl")).unwrap();
    try_run_with_progress(
        &Summarising(Cell::new(0)),
        &settings,
        &mut session,
        |s| store.save(s).map(|_| None),
        |s| store.drain(s),
        |s, events| store.rotate(s, events),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(path.join("archive-0.jsonl")).unwrap(),
        original
    );
    assert_eq!(store.load(&id).unwrap(), session);
    assert!(matches!(
        session.events[0].kind,
        EventKind::Compaction { .. }
    ));
    assert_eq!(session.last_message(), Some("ab"));
}

#[test]
fn append_only_progress_stops_before_a_summary_and_in_memory_run_can_compact() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, store, mut session) = over_limit_worker(dir.path());
    let provider = Summarising(Cell::new(0));
    let error = run_with_progress(
        &provider,
        &settings,
        &mut session,
        |s| {
            store.save(s).unwrap();
            None
        },
        |s| store.drain(s),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(provider.0.get(), 0);
    assert_eq!(store.load(&session.metadata.id).unwrap(), session);
    assert_eq!(run(&provider, &settings, &mut session).unwrap(), "ab");
    assert_eq!(provider.0.get(), 1);
    assert!(matches!(
        session.events[0].kind,
        EventKind::Compaction { .. }
    ));
}

#[test]
fn run_records_reassembled_stream() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    assert_eq!(run(&Chunks, &settings, &mut session).unwrap(), "ab");
    assert!(
        matches!(session.events.last(), Some(Event { kind: EventKind::Message { content, .. }, .. }) if content == "ab")
    );
}

struct ToolThenText(Cell<bool>);
impl Provider for ToolThenText {
    fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
        if self.0.replace(true) {
            Ok(vec![StreamEvent::Text("done".into())])
        } else {
            Ok(vec![StreamEvent::ToolCall {
                name: "fs_read".into(),
                input: serde_json::json!({"paths":["config.json"]}),
            }])
        }
    }
}

#[test]
fn tool_results_are_fed_back_until_text_arrives() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","tools":["fs_read"]}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    let answer = run(&ToolThenText(Cell::new(false)), &settings, &mut session).unwrap();
    assert_eq!(answer, "done");
    assert!(session
        .events
        .iter()
        .any(|e| matches!(e.kind, EventKind::ToolResult { .. })));
    assert_eq!(session.metadata.token_usage.requests, 2);
    assert!(
        session.metadata.token_usage.cumulative_input
            > u64::from(session.metadata.token_usage.marginal_input)
    );
}

struct Counted(AtomicUsize);
impl Provider for Counted {
    fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(vec![StreamEvent::Text("should not arrive".into())])
    }
}

#[test]
fn token_threshold_stops_before_provider_request() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":1}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let provider = Counted(AtomicUsize::new(0));
    let mut session = Session::new(None, None, None);
    session.metadata.token_estimate = 2;
    let error = run(&provider, &settings, &mut session).unwrap_err();
    assert_eq!(error.to_string(), "token threshold exceeded: 2 > 1");
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);
    assert_eq!(session.metadata.token_estimate, 2);
    assert!(session.metadata.termination_reason.is_some());
}

#[test]
fn unreadable_prompt_records_a_failure_and_releases_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let store = orchid::Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.agent.connection = "echo".into();
    let id = &session.metadata.id;
    store.create(&session).unwrap();
    store
        .deliver(id, Session::message("user", "hi".into()), true)
        .unwrap();
    std::fs::remove_file(dir.path().join("sessions").join(id).join("prompt.md")).unwrap();
    let args = ["--id".into(), id.clone()];
    let error = orchid::provider::command(&store, &settings, &args).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    let failed = store.load(id).unwrap();
    assert_eq!(failed.metadata.status, orchid::Status::Failed);
    assert_eq!(failed.metadata.pid, None);
    assert!(matches!(
        failed.events.last().unwrap().kind,
        EventKind::Failure { .. }
    ));
}

#[test]
fn token_estimates_use_the_same_prompt_as_the_running_client() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let store = orchid::Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.agent.max_tokens = Some(100);
    session.append(Session::message("user", "hello".into()));
    store.create_with_prompt(&session, "original").unwrap();
    let settings = Settings::load(dir.path()).unwrap().for_session(&session);
    let provider = orchid::provider::ClientProvider {
        client: Box::new(orchid::client::EchoClient),
        system_prompt: settings.prompt().unwrap(),
        model: String::new(),
        tools: vec![],
        params: Default::default(),
    };
    store
        .update_with_prompt(&session.metadata.id, &"x".repeat(800), |s| {
            s.metadata.agent_name = Some("other".into());
        })
        .unwrap();
    assert_eq!(run(&provider, &settings, &mut session).unwrap(), "hello");
    assert!(session.metadata.token_estimate < 100);
}

#[test]
fn auto_compact_obeys_the_same_strict_limit_and_skips_echo() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    assert!(!settings.agent.auto_compact);
    settings.agent.auto_compact = true;
    settings.agent.connection = "local".into();
    let mut s = Session::new(None, None, None);
    s.append(Session::message("user", "x".repeat(3000)));
    s.append(Session::message("assistant", "y".repeat(2500)));
    s.append(Session::message("user", "continue".into()));
    let mut measured = s.clone();
    run(&Chunks, &settings, &mut measured).unwrap();
    let exact = i64::from(measured.metadata.token_estimate);
    for cap in [None, Some(-1), Some(exact), Some(exact + 1)] {
        settings.agent.max_tokens = cap;
        assert_eq!(run(&Chunks, &settings, &mut s.clone()).unwrap(), "ab");
    }
    settings.agent.max_tokens = Some(exact - 1);
    let error = run(&Chunks, &settings, &mut s.clone()).unwrap_err();
    assert!(error.to_string().contains("summary request failed"));
    settings.agent.connection = "echo".into();
    for cap in [0, exact - 1] {
        settings.agent.max_tokens = Some(cap);
        let error = run(&Chunks, &settings, &mut s.clone()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("token threshold exceeded: {exact} > {cap}")
        );
    }
}

#[test]
fn token_limit_checks_the_pending_message_before_the_first_request() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    settings.agent.max_tokens = Some(40);
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "a".repeat(200)));
    let provider = Counted(AtomicUsize::new(0));
    let error = run(&provider, &settings, &mut session).unwrap_err();
    assert!(error.to_string().contains("token threshold exceeded"));
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);
    assert_eq!(session.metadata.token_usage.requests, 0);
}

#[test]
fn token_limit_counts_the_tool_result_before_the_follow_up_request() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    settings.agent.tools = vec!["fs_read".into()];
    settings.agent.max_tokens = Some(300);
    std::fs::write(dir.path().join("config.json"), " ".repeat(4000)).unwrap();
    let mut session = Session::new(None, None, None);
    let error = run(&ToolThenText(Cell::new(false)), &settings, &mut session).unwrap_err();
    assert!(error.to_string().contains("token threshold exceeded"));
    assert_eq!(session.metadata.token_usage.requests, 1);
    assert!(matches!(
        session.events.last().unwrap().kind,
        EventKind::ToolResult { .. }
    ));
}

struct Measured<'a>(&'a str, u32);
impl Provider for Measured<'_> {
    fn system_prompt(&self) -> Option<&str> {
        Some(self.0)
    }

    fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
        Ok(vec![
            StreamEvent::Usage(orchid::model::Usage {
                input: self.1,
                ..Default::default()
            }),
            StreamEvent::Text("ok".into()),
        ])
    }
}

#[test]
fn token_limit_adds_only_new_messages_to_the_reported_input() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    let provider = Counted(AtomicUsize::new(0));
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "old ".repeat(2000)));
    let measured = Measured(&settings.prompt().unwrap(), 900);
    run(&measured, &settings, &mut session).unwrap();
    settings.agent.max_tokens = Some(1000);
    assert!(run(&provider, &settings, &mut session.clone()).is_ok());
    session.append(Session::message("user", "new ".repeat(200)));
    let error = run(&provider, &settings, &mut session).unwrap_err();
    assert!(error.to_string().contains("token threshold exceeded"));
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    assert_eq!(session.metadata.token_estimate, 900);
}

#[test]
fn token_limit_rechecks_the_prompt_after_an_old_worker_saves() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let store = orchid::Store::new(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.agent.max_tokens = Some(100);
    let settings = Settings::load(dir.path()).unwrap().for_session(&session);
    let id = session.metadata.id.clone();
    store.create_with_prompt(&session, "short").unwrap();
    store
        .update_with_prompt(&id, &"x".repeat(8000), |_| {})
        .unwrap();
    run(&Measured("short", 20), &settings, &mut session).unwrap();
    store.save(&session).unwrap();

    let mut next = store.load(&id).unwrap();
    let provider = Counted(AtomicUsize::new(0));
    let error = run(&provider, &settings, &mut next).unwrap_err();
    assert!(error.to_string().contains("token threshold exceeded"));
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);
    assert_eq!(next.metadata.token_usage, session.metadata.token_usage);
}

#[test]
fn a_shorter_prompt_can_fit_even_if_the_previous_input_exceeded_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    run(&Measured(&"x".repeat(8000), 2000), &settings, &mut session).unwrap();
    settings.agent.max_tokens = Some(100);
    run(&Measured("short", 20), &settings, &mut session).unwrap();
    assert_eq!(session.metadata.token_usage.cumulative_input, 2020);
    assert_eq!(session.metadata.token_estimate, 20);
}

#[test]
fn legacy_usage_without_a_known_prompt_requires_a_fresh_estimate() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    settings.agent.max_tokens = Some(100);
    let mut session = Session::new(None, None, None);
    session.metadata.token_usage.method = "provider_reported".into();
    session.metadata.token_usage.requests = 1;
    session.metadata.token_usage.marginal_input = 20;
    let error = run(&Measured(&"x".repeat(8000), 20), &settings, &mut session).unwrap_err();
    assert!(error.to_string().contains("token threshold exceeded"));
    assert_eq!(session.metadata.token_usage.requests, 1);
}

#[test]
fn cumulative_usage_does_not_count_toward_the_token_limit() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":120000}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.token_estimate = 58_441;
    session.metadata.token_usage.marginal_input = 58_441;
    session.metadata.token_usage.cumulative_input = 1_134_441;
    struct Reported;
    impl Provider for Reported {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            Ok(vec![
                StreamEvent::Usage(orchid::model::Usage {
                    input: 58_441,
                    output: 1,
                    cached_input: 0,
                }),
                StreamEvent::Text("allowed".into()),
            ])
        }
    }
    let answer = run(&Reported, &settings, &mut session).unwrap();
    assert_eq!(answer, "allowed");
    assert_eq!(session.metadata.token_estimate, 58_441);
}

#[test]
fn negative_one_disables_token_threshold() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":-1}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    let mut session = Session::new(None, None, None);
    session.metadata.token_estimate = u32::MAX;
    assert_eq!(
        run(&Counted(AtomicUsize::new(0)), &settings, &mut session).unwrap(),
        "should not arrive"
    );
    assert!(session.metadata.token_estimate > 0);
}

#[test]
fn absent_token_limit_does_not_add_a_fallback_limit() {
    assert_eq!(orchid::agent::Agent::default().max_tokens, None);
}

#[test]
fn token_estimate_falls_back_to_a_byte_count() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    struct NoUsage;
    impl Provider for NoUsage {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            Ok(vec![StreamEvent::Text("done".into())])
        }
    }
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "123456789".into()));
    run(&NoUsage, &settings, &mut session).unwrap();
    assert!(session.metadata.token_estimate > 0);
    assert_eq!(
        session.metadata.token_usage.marginal_input,
        session.metadata.token_estimate
    );
    assert_eq!(
        session.metadata.token_usage.cumulative_input,
        u64::from(session.metadata.token_estimate)
    );
    assert_eq!(session.metadata.token_usage.requests, 1);
    assert_eq!(session.metadata.token_usage.method, "local_tokenizer");
}

#[test]
fn provider_reported_usage_beats_local_estimate_and_tracks_cached_input() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    struct Reported;
    impl Provider for Reported {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            Ok(vec![
                StreamEvent::Usage(orchid::model::Usage {
                    input: 120,
                    output: 30,
                    cached_input: 80,
                }),
                StreamEvent::Text("done".into()),
            ])
        }
    }
    let mut session = Session::new(None, None, None);
    assert_eq!(run(&Reported, &settings, &mut session).unwrap(), "done");
    assert_eq!(session.metadata.token_usage.marginal_input, 120);
    assert_eq!(session.metadata.token_estimate, 120);
    assert_eq!(session.metadata.token_usage.cumulative_input, 120);
    assert_eq!(session.metadata.token_usage.cumulative_output, 30);
    assert_eq!(session.metadata.token_usage.cumulative_cached_input, 80);
    assert_eq!(session.metadata.token_usage.method, "provider_reported");
    assert_eq!(session.events.len(), 1);

    let totals = &mut session.metadata.token_usage;
    totals.cumulative_input = u64::MAX - 1;
    totals.cumulative_output = u64::MAX - 1;
    totals.cumulative_cached_input = u64::MAX - 1;
    totals.requests = u64::MAX;
    run(&Reported, &settings, &mut session).unwrap();
    let totals = session.metadata.token_usage;
    assert_eq!(totals.cumulative_input, u64::MAX);
    assert_eq!(totals.cumulative_output, u64::MAX);
    assert_eq!(totals.cumulative_cached_input, u64::MAX);
    assert_eq!(totals.requests, u64::MAX);
}

#[test]
fn tool_failure_persists_correlated_error_result() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    // The fake model calls a failing tool forever; the token cap ends the loop.
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","max_tokens":300}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    struct FailingTool;
    impl Provider for FailingTool {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            Ok(vec![StreamEvent::ToolCall {
                name: "bash".into(),
                input: serde_json::json!({"cmd":"false"}),
            }])
        }
    }
    let mut session = Session::new(None, None, None);
    assert!(run(&FailingTool, &settings, &mut session).is_err());
    let call_id = session
        .events
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::ToolCall { calls } => calls.first().map(|call| call.call_id.clone()),
            _ => None,
        })
        .unwrap();
    assert!(session.events.iter().any(|event| matches!(&event.kind, EventKind::ToolResult { call_id: id, content } if id == &call_id && content.get("error").is_some())));
}

#[test]
fn text_with_tool_calls_runs_the_calls_and_bad_arguments_become_tool_errors() {
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("agents/default.json"),
        r#"{"prompt":"default","tools":["fs_read"]}"#,
    )
    .unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    struct Preamble(Cell<bool>);
    impl Provider for Preamble {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            if self.0.replace(true) {
                return Ok(vec![StreamEvent::Text("done".into())]);
            }
            Ok(vec![
                StreamEvent::Text("Let me check.".into()),
                StreamEvent::ToolCall {
                    name: "fs_read".into(),
                    input: "{bad".into(),
                },
            ])
        }
    }
    let mut session = Session::new(None, None, None);
    let answer = run(&Preamble(Cell::new(false)), &settings, &mut session).unwrap();
    assert_eq!(answer, "done");
    assert!(session.events.iter().any(
        |e| matches!(&e.kind, EventKind::Message { content, .. } if content == "Let me check.")
    ));
    assert!(session
        .events
        .iter()
        .any(|e| matches!(&e.kind, EventKind::ToolResult { content, .. }
        if content["error"].as_str().unwrap().contains("JSON object"))));
}

#[test]
fn oversized_tool_output_keeps_head_and_tail() {
    let big = format!("{}{}", "β".repeat(60_000), "z".repeat(10));
    let clipped = orchid::tools::clip(serde_json::Value::String(big));
    let text = clipped.as_str().unwrap();
    assert_eq!(text.chars().count(), 50_000);
    assert!(text.starts_with('β') && text.ends_with("zzzzzzzzzz"));
    let [head, marker, tail] = text.lines().collect::<Vec<_>>()[..] else {
        panic!("expected one truncation marker")
    };
    let omitted = 60_010 - head.chars().count() - tail.chars().count();
    assert_eq!(marker, format!("[... {omitted} characters truncated ...]"));
    assert_eq!(orchid::tools::clip(clipped.clone()), clipped);
    let small = serde_json::json!({"ok": true});
    assert_eq!(orchid::tools::clip(small.clone()), small);
}

#[test]
fn transient_client_errors_are_retried_and_others_are_not() {
    use orchid::client::{ClientError, ClientErrorKind};
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let settings = Settings::load(dir.path()).unwrap();
    struct Flaky(AtomicUsize, ClientErrorKind);
    impl Provider for Flaky {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(io::Error::other(ClientError::new(
                    self.1,
                    "HTTP status 503",
                )));
            }
            Ok(vec![StreamEvent::Text("recovered".into())])
        }
    }
    let mut session = Session::new(None, None, None);
    let flaky = Flaky(AtomicUsize::new(0), ClientErrorKind::Unavailable);
    assert_eq!(run(&flaky, &settings, &mut session).unwrap(), "recovered");
    assert_eq!(flaky.0.load(Ordering::SeqCst), 2);
    let denied = Flaky(AtomicUsize::new(0), ClientErrorKind::Authentication);
    assert!(run(&denied, &settings, &mut Session::new(None, None, None)).is_err());
    assert_eq!(denied.0.load(Ordering::SeqCst), 1);
}

#[test]
fn on_tool_call_hook_exiting_2_blocks_the_tool_and_other_failures_do_not() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    orchid::config::init(dir.path()).unwrap();
    let mut settings = Settings::load(dir.path()).unwrap();
    settings.agent.tools = vec!["bash".into()];
    struct TouchThenDone(Cell<bool>);
    impl Provider for TouchThenDone {
        fn stream(&self, _: &Session) -> io::Result<Vec<StreamEvent>> {
            if self.0.replace(true) {
                return Ok(vec![StreamEvent::Text("done".into())]);
            }
            let input = serde_json::json!({"cmd": "touch ran"});
            Ok(vec![StreamEvent::ToolCall {
                name: "bash".into(),
                input,
            }])
        }
    }
    for (code, blocked) in [(2, true), (1, false)] {
        let script = dir.path().join("gate.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho nope >&2\nexit {code}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hook = orchid::config::HookDefinition {
            conditions: Default::default(),
            run: "./gate.sh".into(),
            timeout: None,
        };
        let _ = std::fs::remove_file(dir.path().join("ran"));
        let mut session = Session::new(None, None, None);
        let hooks = &mut session.metadata.agent.hooks;
        hooks.insert("on-tool-call".into(), vec![hook]);
        run(&TouchThenDone(Cell::new(false)), &settings, &mut session).unwrap();
        assert_eq!(!dir.path().join("ran").exists(), blocked, "exit {code}");
        let reported = session.events.iter().any(|e| {
            matches!(&e.kind, EventKind::ToolResult { content, .. }
            if content["error"] == "blocked by hook: nope")
        });
        assert_eq!(reported, blocked, "exit {code}");
    }
}
