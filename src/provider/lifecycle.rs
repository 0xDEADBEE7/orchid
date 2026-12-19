//! Keep queue delivery, input checks and saves in order throughout a turn.
use super::{compact, dispatch, usage, Provider, StreamEvent};
use crate::{
    client::ClientError,
    config::Settings,
    model::{Event, Session, Usage},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io, time::Instant};

/// Run a turn in memory, including any transcript replacement.
pub fn run(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
) -> io::Result<String> {
    try_run_with_progress(
        provider,
        settings,
        session,
        |_| Ok(None),
        |_| Ok(()),
        |_, _| Ok(()),
    )
}

/// Run a turn with append-only progress. If compaction is needed, return
/// `Unsupported` before requesting a summary. For rotation use [`try_run_with_progress`].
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
    let save = |s: &mut Session| Ok(progress(s));
    run_turn(provider, settings, session, save, inbox, None)
}

/// Run a turn with the same persistence callbacks as the CLI worker.
/// `progress` saves each step and may return a hook block reason. `inbox`
/// delivers queued messages before each request. `rotate` must commit the
/// replacement (e.g. [`crate::Store::rotate`]) before returning success.
/// Any callback error stops the turn immediately.
pub fn try_run_with_progress(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
    mut progress: impl FnMut(&Session) -> io::Result<Option<String>>,
    inbox: impl FnMut(&mut Session) -> io::Result<()>,
    mut rotate: impl FnMut(&Session, &[Event]) -> io::Result<()>,
) -> io::Result<String> {
    run_turn(
        provider,
        settings,
        session,
        |s| progress(s),
        inbox,
        Some(&mut rotate),
    )
}

type Rotate<'a> = dyn FnMut(&Session, &[Event]) -> io::Result<()> + 'a;

struct Turn<'a> {
    provider: &'a dyn Provider,
    settings: &'a Settings,
    prompt: &'a str,
    prompt_hash: String,
}

pub(super) fn run_turn(
    provider: &dyn Provider,
    settings: &Settings,
    session: &mut Session,
    mut progress: impl FnMut(&mut Session) -> io::Result<Option<String>>,
    mut inbox: impl FnMut(&mut Session) -> io::Result<()>,
    mut rotate: Option<&mut Rotate<'_>>,
) -> io::Result<String> {
    // A worker keeps its own prompt even if the session changes on disk.
    let prompt = match provider.system_prompt() {
        Some(text) => text,
        None => &settings.prompt()?,
    };
    let turn = Turn {
        provider,
        settings,
        prompt,
        prompt_hash: format!("{:x}", Sha256::digest(prompt)),
    };
    loop {
        inbox(session)?;
        turn.enforce_token_limit(session, &mut progress, &mut inbox, rotate.as_deref_mut())?;
        check(progress(session))?;
        let (answer, usage, calls) = collect(stream_with_retries(provider, settings, session)?);
        usage::record_usage(session, usage, prompt, &turn.prompt_hash);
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

impl Turn<'_> {
    /// Make at most one attempt for this reply. Messages sent while the model
    /// is summarising must fit too, even if that means ending the turn.
    fn enforce_token_limit(
        &self,
        session: &mut Session,
        progress: &mut impl FnMut(&mut Session) -> io::Result<Option<String>>,
        inbox: &mut impl FnMut(&mut Session) -> io::Result<()>,
        rotate: Option<&mut Rotate<'_>>,
    ) -> io::Result<()> {
        let agent = &self.settings.agent;
        let Some(limit) = agent.max_tokens.and_then(|n| u64::try_from(n).ok()) else {
            return Ok(());
        };
        let input = usage::pending_input(session, self.prompt, &self.prompt_hash, limit);
        if input <= limit {
            return Ok(());
        }
        if !agent.auto_compact || agent.connection == "echo" || limit == 0 {
            return Err(exceeded(session, input, limit, ""));
        }
        let hint = "auto-compaction requires try_run_with_progress";
        let rotate = rotate.ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, hint))?;
        let started = Instant::now();
        let mut fields = json!({});
        let result = self.compact(session, limit, progress, rotate, &mut fields);
        self.log_compaction(session, fields, started, &result);
        if let Some(reason) = result? {
            return Err(exceeded(session, input, limit, reason));
        }
        inbox(session)?;
        let after = u64::from(usage::estimate_request_tokens(&session.events, self.prompt));
        if after > limit {
            let reason = "queued messages exceed the cap";
            return Err(exceeded(session, after, limit, reason));
        }
        Ok(())
    }

    /// Return a short reason for a rejected summary. Storage failures propagate
    /// separately so they always stop dispatch, including on the recovery path.
    fn compact(
        &self,
        session: &mut Session,
        limit: u64,
        progress: &mut impl FnMut(&mut Session) -> io::Result<Option<String>>,
        rotate: &mut Rotate<'_>,
        fields: &mut Value,
    ) -> io::Result<Option<&'static str>> {
        let Some(mut plan) = compact::plan(session, self.prompt, limit) else {
            return Ok(Some("no safe split fits the cap"));
        };
        fields["estimated_input_before"] = json!(plan.before);
        fields["estimated_summary_input"] = json!(plan.input);
        let Ok(events) = self.provider.summarize(std::mem::take(&mut plan.messages)) else {
            return Ok(Some("summary request failed"));
        };
        if !matches!(events.last(), Some(StreamEvent::Done)) {
            return Ok(Some("incomplete summary"));
        }
        let (summary, tokens, calls) = collect(events);
        if let Some(usage) = &tokens {
            fields["summary_usage"] = json!(usage);
        }
        usage::record_summary(session, tokens, plan.input);
        check(progress(session))?;
        if !calls.is_empty() {
            return Ok(Some("summary requested tools"));
        }
        let Some(events) = compact::replacement(plan, summary, session, self.prompt, limit)? else {
            return Ok(Some("empty or oversized summary"));
        };
        rotate(session, &events)?;
        session.events = events;
        Ok(None)
    }

    fn log_compaction(
        &self,
        session: &Session,
        mut fields: Value,
        started: Instant,
        result: &io::Result<Option<&str>>,
    ) {
        fields["duration_ms"] = json!(started.elapsed().as_millis());
        match result {
            Ok(None) => {
                fields["outcome"] = json!("saved");
                fields["estimated_input_after"] =
                    json!(usage::estimate_request_tokens(&session.events, self.prompt));
                if let crate::EventKind::Compaction { archive_number, .. } = session.events[0].kind
                {
                    fields["archive_number"] = json!(archive_number);
                }
            }
            Ok(Some(reason)) => {
                fields["outcome"] = json!("skipped");
                fields["reason"] = json!(reason);
            }
            Err(_) => {
                fields["outcome"] = json!("failed");
                fields["reason"] = json!("could not save compaction");
            }
        }
        self.settings
            .log(&session.metadata.id, "info", "compaction", fields);
    }
}

fn exceeded(session: &mut Session, input: u64, limit: u64, detail: &str) -> io::Error {
    let mut reason = format!("token threshold exceeded: {input} > {limit}");
    if !detail.is_empty() {
        reason.push_str(&format!(" ({detail})"));
    }
    session.metadata.termination_reason = Some(reason.clone());
    io::Error::other(reason)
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
