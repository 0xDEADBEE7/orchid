---
tags: [orchid, auto-compact, events]
state: note
type: knowledge
---

# The first event after compaction

Example first line of `events.jsonl`, formatted here for readability.
The worker supplies the ID, time, connection, archive number and usage.
The model supplies only the summary text.

```json
{
  "type": "compaction",
  "archive_number": 0,
  "summary": "The CLI test failed on an empty label. The parser still needs a regression test.",
  "event_id": "066765c2-1853-46cd-bac7-8e3b2f3e7a5b",
  "timestamp": "2026-12-19T08:00:00Z",
  "connection": "codex",
  "token_usage": {
    "marginal_input": 118000,
    "cumulative_input": 210200,
    "cumulative_output": 2400,
    "cumulative_cached_input": 0,
    "requests": 2,
    "method": "provider_reported"
  }
}
```

- `archive_number: 0` identifies `archive-0.jsonl`, the snapshot taken
  for this rotation. The next number is one greater. An uncompacted session starts
  at zero. No directory scan or counter in metadata is needed.
- Only the first event can be a compaction. A later compaction replaces
  it. Reject a duplicate, misplaced or malformed record before dispatch.
- The distinct event type keeps the summary out of `last_message()`.
  Only the provider renders it as a labelled assistant message.
- Copy retained records in order with their IDs, timestamps, connections,
  usage and tool call IDs intact. The ordinary `Session::append` path
  would stamp them with the current usage and connection.

## Related

- [what-each-archive-contains](what-each-archive-contains.md)
- [how-the-next-worker-rebuilds-context](how-the-next-worker-rebuilds-context.md)
- [counting-tokens-after-compaction](counting-tokens-after-compaction.md)
- [how-to-inspect-a-compaction](how-to-inspect-a-compaction.md)
