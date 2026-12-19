---
tags: [orchid, auto-compact, cli]
state: note
type: knowledge
---

# How to inspect a compaction

For a session in the default configuration directory, the first event
after rotation identifies the latest archive.

```bash
session="$HOME/.config/orchid/sessions/$ID"
orchid get "$ID" | jq '.events[0] | select(.type == "compaction")'
orchid get "$ID" --last-message
jq . "$session/archive-0.jsonl"
jq 'select(.message == "compaction") | .fields' "$session/logs.jsonl"
tail -F "$session/events.jsonl" | jq .
```

`tail -F` follows the filename across replacements. A follower may see
retained records again or miss a change during the switch. Use event IDs
to recognise repeats and the files themselves for an audit.

Example log fields for one successful compaction.

```json
{
  "outcome": "saved",
  "archive_number": 0,
  "estimated_input_before": 124000,
  "estimated_input_after": 34000,
  "estimated_summary_input": 92200,
  "summary_usage": {"input": 92160, "cached_input": 0, "output": 310},
  "duration_ms": 3100
}
```

Compare the two local estimates to see how much context the rotation
freed. `summary_usage` appears when the provider reports usage for that
call. Check `duration_ms` for the time spent compacting. Skipped and failed
attempts log a short reason. Logs omit transcript and summary text.

| Reader | What it sees |
|---|---|
| `get` | Current metadata and active events only |
| `get --last-message` | Latest actual assistant message in the active file, or `null` if none remains |
| `await` | Usual reply or failure reason, with extra wait time for summarisation |
| Hooks | The same active session as `get` on the next ordinary invocation |

Rotation triggers no extra `on-event` or `on-turn-end` calls. Existing
scripts that count all historical events from `get` would see fewer
events after rotation.

## Related

- [cli](../../user-guide/cli.md)
- [hooks](../../user-guide/hooks.md)
- [what-each-archive-contains](what-each-archive-contains.md)
- [how-the-next-worker-rebuilds-context](how-the-next-worker-rebuilds-context.md)
- [one-turn-before-and-after-compaction](one-turn-before-and-after-compaction.md)
