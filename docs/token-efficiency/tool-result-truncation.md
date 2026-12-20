# Limiting tool output in history

Proposal: compression. Expected impact: high. Risk: low.

## Problem

Large `bash` outputs — compiler errors, test results, grep output — enter the full conversation history and are re-sent to the model on every subsequent loop step. A single large tool result can add thousands of tokens that persist for the lifetime of the conversation.

## Approach

Cap tool result content at a configurable byte limit before it is appended to history. Append a structured suffix so the model knows truncation occurred and can request more if needed:

```
[truncated: 3,847 lines omitted — full output available via bash if needed]
```

The limit should be configurable per policy or per session so it can be tuned for different workloads.

## Signal to look for

Compare `marginal_input` before and after a large tool result. Check the transcript before attributing a jump to that result.

## Notes

- The truncation suffix is important — it tells the model what happened and gives it agency to retrieve the rest
- Exit codes and the last N lines are usually more signal-dense than the first N lines; truncation should prefer keeping the tail
- Truncation can hide the first error. Keep a way to retrieve omitted lines.

## Related

- [Measuring token costs per session](measurement.md)
- [Reducing token usage](index.md)
