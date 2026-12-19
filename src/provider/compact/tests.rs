//! Verify request boundaries before any network call or transcript rotation.
use super::*;
use crate::model::ToolCall;

fn user(text: &str) -> Event {
    Session::message("user", text.into())
}

fn assistant(text: &str) -> Event {
    Session::message("assistant", text.into())
}

fn calls(ids: &[&str]) -> Event {
    Event::new(EventKind::ToolCall {
        calls: ids
            .iter()
            .map(|id| ToolCall {
                call_id: (*id).into(),
                name: "fs_read".into(),
                input: serde_json::json!({}),
            })
            .collect(),
    })
}

fn result(id: &str, size: usize) -> Event {
    Event::new(EventKind::ToolResult {
        call_id: id.into(),
        content: "x".repeat(size).into(),
    })
}

fn session(events: Vec<Event>) -> Session {
    let mut session = Session::new(None, None, None);
    session.events = events;
    session
}

#[test]
fn preamble_and_tools_leave_both_user_requests_pending() {
    let mut s = session(vec![
        user("fix it"),
        assistant("checking"),
        calls(&["a"]),
        result("a", 3100),
        user("leave fixtures alone"),
        calls(&["b", "c"]),
        result("c", 400),
        result("b", 400),
    ]);
    let plan = plan(&s, "", 1100).unwrap();
    assert_eq!(plan.messages, messages(&s.events[1..4]));
    s.metadata.token_usage.requests = 7;
    s.metadata.agent.connection = "test".into();
    let events = replacement(plan, "checked logs".into(), &s, "", 1100)
        .unwrap()
        .unwrap();
    assert_eq!(events[0].connection.as_deref(), Some("test"));
    assert_eq!(events[0].token_usage.requests, 7);
    assert_eq!(events[1], s.events[0]);
    assert_eq!(events[2..], s.events[4..]);
}

#[test]
fn repeated_compaction_folds_the_previous_summary_and_answered_request_once() {
    let previous = Event::new(EventKind::Compaction {
        archive_number: 0,
        summary: "older work".into(),
    });
    let s = session(vec![
        previous,
        user("first"),
        assistant(&"x".repeat(2800)),
        user("next"),
    ]);
    let plan = plan(&s, "", 1000).unwrap();
    assert_eq!(plan.messages, messages(&s.events[..3]));
    let events = replacement(plan, "updated".into(), &s, "", 1000)
        .unwrap()
        .unwrap();
    assert!(
        matches!(&events[0].kind, EventKind::Compaction { archive_number: 1, summary } if summary == "updated")
    );
    assert_eq!(events[1..], s.events[3..]);
}

#[test]
fn a_high_provider_count_leaves_new_material_for_the_next_summary() {
    let previous = Event::new(EventKind::Compaction {
        archive_number: 0,
        summary: "older work".into(),
    });
    let mut s = session(vec![previous, user("next")]);
    assert!(plan(&s, "", 4000).is_none());
    s.events
        .splice(1..1, [user(&"x".repeat(900)), assistant("done")]);
    let plan = plan(&s, "", 4000).unwrap();
    assert_eq!(plan.messages, messages(&s.events[..2]));
    assert_eq!(plan.retained, s.events[2..]);
}

#[test]
fn retain_more_than_a_quarter_if_the_summary_instruction_needs_space() {
    let s = session(vec![
        user(&"x".repeat(2800)),
        assistant(&"a".repeat(1100)),
        user("new"),
    ]);
    let plan = plan(&s, "", 1000).unwrap();
    assert_eq!(plan.messages, messages(&s.events[..1]));
    assert_eq!(
        plan.input,
        estimate_request_tokens(&s.events[..1], INSTRUCTION)
    );
    assert_eq!(plan.retained, s.events[1..]);
}

#[test]
fn no_call_for_an_impossible_split_or_incomplete_exchange() {
    let large = user(&"x".repeat(4096));
    assert!(plan(&session(vec![large.clone()]), "", 1000).is_none());
    let s = session(vec![large, assistant("ok"), user("next")]);
    assert!(plan(&s, "", 1000).is_none());
    let mut s = session(vec![
        user("please"),
        calls(&["a", "b"]),
        result("a", 2400),
        calls(&["c"]),
        result("c", 800),
    ]);
    assert!(plan(&s, "", 1000).is_none());
    s.events.insert(3, result("a", 300));
    assert!(plan(&s, "", 1000).is_none());
    s.events[3] = result("b", 300);
    assert!(plan(&s, "", 1000).is_some());
}

#[test]
fn enforce_summary_size_and_rebuilt_request_including_the_label() {
    let s = session(vec![
        user(&"x".repeat(2800)),
        assistant("done"),
        user("next"),
    ]);
    let candidate = |text: &str, limit| {
        let plan = plan(&s, "prompt", 1000).unwrap();
        replacement(plan, text.into(), &s, "prompt", limit).unwrap()
    };
    let events = candidate("note", 1000).unwrap();
    let exact = u64::from(estimate_request_tokens(&events, "prompt"));
    assert!(candidate("note", exact).is_some());
    assert!(candidate("note", exact - 1).is_none());
    assert!(candidate("  ", 1000).is_none());
    assert!(candidate(&"x".repeat(3000), 1000).is_none());
}

#[test]
fn reject_summary_over_2048_tokens_even_if_the_request_would_fit() {
    let s = session(vec![
        user(&"x".repeat(10_000)),
        assistant("done"),
        user("next"),
    ]);
    let candidate = |bytes| {
        let plan = plan(&s, "", 3000).unwrap();
        replacement(plan, "x".repeat(bytes), &s, "", 3000).unwrap()
    };
    assert!(candidate(MAX_SUMMARY_BYTES).is_some());
    assert!(candidate(MAX_SUMMARY_BYTES + 1).is_none());
}
