//! Provides the lifecycle functionality.
use super::{dispatch, Provider, StreamEvent};
use crate::{
    client::ClientError,
    config::Settings,
    model::{Event, Session, Usage},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io;

/// Runs the requested operation.
pub fn run(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
) -> io::Result<String> {
    run_with_progress(provider, settings, session, |_| None, |_| Ok(()))
}

/// Runs one turn: request, run tools, repeat until a reply has no tool calls.
/// `progress` persists each step and may block (hook exit 2); `inbox` adds
/// queued messages before each request, never between a call and its result.
pub fn run_with_progress<F, I>(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
    mut progress: F,
    inbox: I,
) -> io::Result<String>
where
    F: FnMut(&Session) -> Option<String>,
    I: FnMut(&mut Session) -> io::Result<()>,
{
    try_run_with_progress(provider, settings, session, |s| Ok(progress(s)), inbox)
}

/// Like `run_with_progress`, but a failed save stops the turn immediately.
/// Only a successful save may return a hook decision.
pub(super) fn try_run_with_progress(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
    mut progress: impl FnMut(&Session) -> io::Result<Option<String>>,
    mut inbox: impl FnMut(&mut Session) -> io::Result<()>,
) -> io::Result<String> {
    // A worker keeps its own prompt even if the session changes on disk.
    let prompt = match provider.system_prompt() {
        Some(text) => text,
        None => &settings.prompt()?,
    };
    let prompt_hash = format!("{:x}", Sha256::digest(prompt));
    loop {
        inbox(session)?;
        enforce_token_limit(session, settings.agent.max_tokens, prompt, &prompt_hash)?;
        check(progress(session))?;
        let (answer, usage, calls) = collect(stream_with_retries(provider, settings, session)?);
        record_usage(session, usage, prompt, &prompt_hash);
        check(progress(session))?;
        // A reply may carry text and tool calls together (e.g. a preamble before a
        // tool call). Keep the text, then run the calls; only a reply without calls
        // ends the turn.
        if !answer.is_empty() {
            session.append(Session::message("assistant", answer.clone()));
            check(progress(session))?;
        }
        if !calls.is_empty() {
            dispatch::try_execute(settings, session, calls, &mut progress)?;
            continue;
        }
        if answer.is_empty() {
            return Err(io::Error::other("provider returned no text"));
        }
        return Ok(answer);
    }
}

/// Propagates persistence errors and turns a hook block into a termination.
pub(super) fn check(progress: io::Result<Option<String>>) -> io::Result<()> {
    match progress? {
        Some(reason) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("blocked by hook: {reason}"),
        )),
        None => Ok(()),
    }
}

/// Requests a reply, retrying transient client failures (network errors,
/// overload, 5xx) after 2, 4 and 8 seconds. Nothing is persisted until a reply
/// is complete, so a retry repeats no side effects.
fn stream_with_retries(
    provider: &dyn Provider,
    settings: &Settings,
    session: &Session,
) -> io::Result<Vec<StreamEvent>> {
    let mut delay = 2;
    loop {
        match provider.stream(session) {
            Err(error) if delay <= 8 && retryable(&error) => {
                let fields =
                    serde_json::json!({"error": error.to_string(), "retry_in_seconds": delay});
                settings.log(
                    &session.metadata.id,
                    "warning",
                    "transient provider error",
                    fields,
                );
                std::thread::sleep(std::time::Duration::from_secs(delay));
                delay *= 2;
            }
            result => return result,
        }
    }
}

/// Whether an error came from a client failure that may succeed on retry.
fn retryable(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ClientError>())
        .is_some_and(ClientError::retryable)
}

/// Approximate one token per four bytes of prompt and serialized messages.
fn estimate_request_tokens(events: &[Event], system_prompt: &str) -> u32 {
    let messages: usize = super::messages(events)
        .iter()
        .map(|message| serde_json::to_string(message).map_or(0, |line| line.len() + 1))
        .sum();
    (system_prompt.len() + messages)
        .div_ceil(4)
        .min(u32::MAX as usize) as u32
}

/// A provider count includes the old prompt. If that prompt changed or is
/// unknown (older sessions), estimate the whole request once.
fn pending_input(session: &Session, prompt: &str, prompt_hash: &str, limit: u64) -> u64 {
    let usage = &session.metadata.token_usage;
    let same_prompt = session.metadata.token_prompt_hash.as_deref() == Some(prompt_hash);
    let previous = u64::from(session.metadata.token_estimate);
    if previous > limit && (same_prompt || usage.requests == 0) {
        return previous;
    }
    if same_prompt && usage.method == "provider_reported" && usage.requests > 0 {
        // Events appended since the provider measurement carry its request count.
        let start = session
            .events
            .partition_point(|e| e.token_usage.requests < usage.requests);
        let added = estimate_request_tokens(&session.events[start..], "");
        return u64::from(usage.marginal_input) + u64::from(added);
    }
    u64::from(estimate_request_tokens(&session.events, prompt))
}

/// Guard the next request without changing the usage of the last completed one.
fn enforce_token_limit(
    session: &mut Session,
    max_tokens: Option<i64>,
    prompt: &str,
    prompt_hash: &str,
) -> io::Result<()> {
    let Some(limit) = max_tokens.and_then(|n| u64::try_from(n).ok()) else {
        return Ok(());
    };
    let input = pending_input(session, prompt, prompt_hash, limit);
    if input <= limit {
        return Ok(());
    }
    let reason = format!("token threshold exceeded: {input} > {limit}");
    session.metadata.termination_reason = Some(reason.clone());
    Err(io::Error::other(reason))
}

/// Keep the measured input and its prompt together, including for uncapped agents.
fn record_usage(session: &mut Session, usage: Option<Usage>, prompt: &str, prompt_hash: &str) {
    let (input, output, cached_input, method) = match usage {
        Some(tokens) => (
            tokens.input,
            tokens.output,
            tokens.cached_input,
            "provider_reported",
        ),
        None => (
            estimate_request_tokens(&session.events, prompt),
            0,
            0,
            "local_tokenizer",
        ),
    };
    session.metadata.token_estimate = input;
    session.metadata.token_prompt_hash = Some(prompt_hash.to_owned());
    let totals = &mut session.metadata.token_usage;
    totals.marginal_input = input;
    totals.cumulative_input = totals.cumulative_input.saturating_add(input.into());
    totals.cumulative_output = totals.cumulative_output.saturating_add(output.into());
    totals.cumulative_cached_input = totals
        .cumulative_cached_input
        .saturating_add(cached_input.into());
    totals.requests = totals.requests.saturating_add(1);
    totals.method = method.into();
}
/// Performs the collect operation.
fn collect(events: Vec<StreamEvent>) -> (String, Option<Usage>, Vec<(String, Value)>) {
    events
        .into_iter()
        .fold((String::new(), None, Vec::new()), |mut out, event| {
            match event {
                StreamEvent::Text(text) => out.0.push_str(&text),
                StreamEvent::Usage(tokens) => out.1 = Some(tokens),
                StreamEvent::ToolCall { name, input } => out.2.push((name, input)),
                StreamEvent::Done => {}
            }
            out
        })
}
