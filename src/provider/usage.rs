//! Measure the next reply independently of cumulative summary and reply costs.
use crate::{
    client::Message,
    model::{Event, EventKind, Session, TokenUsage, Usage},
};

pub(super) fn message_bytes(message: &Message) -> usize {
    serde_json::to_string(message).map_or(0, |line| line.len() + 1)
}

/// Approximate one token per four bytes of prompt and serialized messages.
pub(super) fn estimate_request_tokens(events: &[Event], system_prompt: &str) -> u32 {
    let messages: usize = super::messages(events).iter().map(message_bytes).sum();
    (system_prompt.len() + messages)
        .div_ceil(4)
        .min(u32::MAX as usize) as u32
}

/// A provider count includes the old prompt. If that prompt changed or is
/// unknown (older sessions), estimate the whole request once.
pub(super) fn pending_input(session: &Session, prompt: &str, prompt_hash: &str, limit: u64) -> u64 {
    let usage = &session.metadata.token_usage;
    let last = session
        .metadata
        .last_reply_request
        .unwrap_or(usage.requests);
    let events = match session.events.split_first() {
        Some((header, tail)) if matches!(header.kind, EventKind::Compaction { .. }) => {
            // The header was written after the events behind it. The old
            // count cannot describe this transcript until a reply measures it.
            if header.token_usage.requests > last {
                return u64::from(estimate_request_tokens(&session.events, prompt));
            }
            tail
        }
        _ => &session.events[..],
    };
    let same_prompt = session.metadata.token_prompt_hash.as_deref() == Some(prompt_hash);
    let previous = u64::from(session.metadata.token_estimate);
    if previous > limit && (same_prompt || last == 0) {
        return previous;
    }
    if same_prompt && usage.method == "provider_reported" && last > 0 {
        // Events appended since the provider measurement carry its request count.
        let start = events.partition_point(|e| e.token_usage.requests < last);
        let added = estimate_request_tokens(&events[start..], "");
        return u64::from(usage.marginal_input) + u64::from(added);
    }
    u64::from(estimate_request_tokens(&session.events, prompt))
}

/// Keep the measured input and its prompt together, including for uncapped agents.
pub(super) fn record_usage(
    session: &mut Session,
    usage: Option<Usage>,
    prompt: &str,
    prompt_hash: &str,
) {
    let method = if usage.is_some() {
        "provider_reported"
    } else {
        "local_tokenizer"
    };
    let tokens = usage.unwrap_or_else(|| Usage {
        input: estimate_request_tokens(&session.events, prompt),
        ..Usage::default()
    });
    session.metadata.last_reply_request = None;
    session.metadata.token_estimate = tokens.input;
    session.metadata.token_prompt_hash = Some(prompt_hash.to_owned());
    let totals = &mut session.metadata.token_usage;
    totals.marginal_input = tokens.input;
    totals.method = method.into();
    accumulate(totals, tokens);
}

/// A summary uses a different prompt and history. It only changes totals.
pub(super) fn record_summary(session: &mut Session, usage: Option<Usage>, input: u32) {
    let totals = &mut session.metadata.token_usage;
    session
        .metadata
        .last_reply_request
        .get_or_insert(totals.requests);
    accumulate(
        totals,
        usage.unwrap_or(Usage {
            input,
            ..Usage::default()
        }),
    );
}

fn accumulate(totals: &mut TokenUsage, tokens: Usage) {
    totals.cumulative_input = totals.cumulative_input.saturating_add(tokens.input.into());
    totals.cumulative_output = totals
        .cumulative_output
        .saturating_add(tokens.output.into());
    totals.cumulative_cached_input = totals
        .cumulative_cached_input
        .saturating_add(tokens.cached_input.into());
    totals.requests = totals.requests.saturating_add(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(input: u32) -> Option<Usage> {
        Some(Usage {
            input,
            output: 8,
            cached_input: 4,
        })
    }

    #[test]
    fn a_rejected_summary_changes_totals_but_preserves_the_last_reply_and_pending_delta() {
        let mut s = Session::new(None, None, None);
        record_usage(&mut s, reported(125_000), "prompt", "hash");
        s.append(Session::message("assistant", "done".into()));
        record_summary(&mut s, reported(80_000), 0);
        s.append(Session::message("user", "next".into()));
        record_summary(&mut s, None, 79_000);
        assert_eq!(s.metadata.last_reply_request, Some(1));
        assert_eq!(s.metadata.token_usage.cumulative_input, 284_000);
        assert_eq!(s.metadata.token_usage.cumulative_output, 16);
        assert_eq!(s.metadata.token_usage.cumulative_cached_input, 8);
        assert!(pending_input(&s, "prompt", "hash", 120_000) > 120_000);
        let new = estimate_request_tokens(&s.events, "");
        assert_eq!(
            pending_input(&s, "prompt", "hash", 130_000),
            125_000 + u64::from(new)
        );
    }

    #[test]
    fn after_rotation_remeasure_until_an_ordinary_reply_supplies_a_new_baseline() {
        let mut s = Session::new(None, None, None);
        record_usage(&mut s, reported(125_000), "prompt", "hash");
        let copied = Session::message("user", "next".into());
        record_summary(&mut s, reported(80_000), 0);
        s.append(Event::new(EventKind::Compaction {
            archive_number: 0,
            summary: "prior progress".into(),
        }));
        s.events.push(copied);
        let local = estimate_request_tokens(&s.events, "prompt");
        assert_eq!(
            pending_input(&s, "prompt", "hash", 120_000),
            u64::from(local)
        );
        record_usage(&mut s, reported(1000), "prompt", "hash");
        s.append(Session::message("assistant", "done".into()));
        let added = estimate_request_tokens(&s.events[2..], "");
        assert_eq!(s.metadata.last_reply_request, None);
        assert_eq!(
            pending_input(&s, "prompt", "hash", 120_000),
            1000 + u64::from(added)
        );
    }
}
