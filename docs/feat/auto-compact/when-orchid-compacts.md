---
tags: [orchid, auto-compact, agents]
state: note
type: knowledge
---

# What happens when a request exceeds `max_tokens`

`max_tokens` is the only input limit. The `auto_compact`
boolean chooses what the worker does when the next request exceeds it.

## Agent configuration

```json
{
  "prompt": "default",
  "connection": "codex",
  "tools": ["bash", "fs_read", "fs_edit"],
  "max_tokens": 120000,
  "auto_compact": true
}
```

| Pending input | `auto_compact` false or omitted | `auto_compact` true |
|---|---|---|
| 119,999 | Continue | Continue |
| 120,000 | Continue | Continue |
| 120,001 | Terminate the turn | Try once to compact. Continue only if the new input fits. |

The same limit applies independently to the summary request and the next
reply. Check before every model call, including after tools. The original
over-limit request never goes to the model.

## Session settings

Orchid copies the flag into `metadata.agent.auto_compact` beside
`metadata.agent.max_tokens`. Default to false for existing agents and
sessions. Turning it off keeps previous summaries readable.

An absent or negative `max_tokens` leaves input uncapped, so neither
action fires. Zero leaves no room for a summary. The built-in `echo`
connection keeps its existing limit behaviour.

To refresh an existing session, reapply the agent and its prompt for
the next worker.

```bash
orchid session "$ID" --agent default
```

## Related

- [configuration](../../user-guide/configuration.md)
- [where-compaction-fits-in-a-turn](where-compaction-fits-in-a-turn.md)
- [when-compaction-fails](when-compaction-fails.md)
- [choices-for-review](choices-for-review.md)
