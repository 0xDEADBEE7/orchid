---
tags: [orchid, auto-compact, sessions]
state: note
type: knowledge
---

# How the next worker rebuilds context

The normal session load is enough. Read the agent, prompt and active
events under the existing shared lock. Release it before contacting the
model. All conversation history needed for the request is in `events.jsonl`.

| Source | Next request |
|---|---|
| `prompt.md` | Worker's system prompt |
| Leading `compaction` event, if present | One assistant message labelled “Summary of earlier work” |
| User and assistant messages | Original roles and text in file order |
| Tool calls and results | Original pairings and call IDs |
| Failure and termination records | Omitted as today |

Use the existing [message builder](../../../src/provider/mod.rs) for
both clients and token estimation. The summary is already in the stream.
There is no cutoff to look up or second copy of the text in metadata.

Turning off future compaction leaves the current transcript usable.
Missing historical snapshots affect audits only. A missing or corrupt
active transcript must surface an error. Silently loading an older
snapshot would lose everything written since that rotation.

## Related

- [the-compaction-event](the-compaction-event.md)
- [what-each-archive-contains](what-each-archive-contains.md)
- [which-messages-stay-verbatim](which-messages-stay-verbatim.md)
- [how-to-inspect-a-compaction](how-to-inspect-a-compaction.md)
- [where-compaction-fits-in-a-turn](where-compaction-fits-in-a-turn.md)
- [architecture](../../architecture.md)
