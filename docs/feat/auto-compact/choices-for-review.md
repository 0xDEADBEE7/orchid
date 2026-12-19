---
tags: [orchid, auto-compact, design]
state: note
type: knowledge
---

# Choices for the first release of auto-compaction

The design uses one input limit, `max_tokens`. When the next request
exceeds it, `auto_compact` selects compaction or termination. Successful
compaction snapshots the complete active file as `archive-N.jsonl`, starting
with zero, and continues from a self-contained `events.jsonl`.

| Question | Choice | Trade-off |
|---|---|---|
| How should Orchid store the summary? | Use one leading `compaction` event. | Readers can distinguish it from a real reply. Scripts that assume a fixed set of event types may need updating. |
| What should `orchid get` return? | Read only the active transcript. | Older events remain available in the numbered snapshots. Hooks that need a full audit trail must also consult them. |
| Which model writes the summary? | Use the session's connection and model. | A cheaper or local model could save money. A second connection would add configuration and send history to another endpoint. |
| Can a user force compaction? | Start with automatic compaction only. | A manual `orchid compact ID` would help before a large task but would need rules for busy sessions. |
| What if no single summary request fits? | Terminate the turn and preserve the transcript. | Multiple passes could recover more cases at extra cost and delay. |

Two internal choices need testing on long sessions. Aim to keep roughly a
quarter of `max_tokens` in recent messages and allow up to 2,048 estimated
tokens for summary text within the available space. Neither value triggers
compaction.

## What informed these choices

- [Codex configuration](https://learn.chatgpt.com/docs/config-file/config-reference)
  exposes a token threshold. [Codex commands](https://learn.chatgpt.com/docs/developer-commands?surface=cli)
  also let users request compaction manually.
- [Claude Code](https://code.claude.com/docs/en/how-claude-code-works#when-context-fills-up)
  summarises as context fills and stops repeated attempts when the window
  keeps filling immediately.

## Related

- [what-each-archive-contains](what-each-archive-contains.md)
- [the-compaction-event](the-compaction-event.md)
- [when-orchid-compacts](when-orchid-compacts.md)
- [what-the-model-summarises](what-the-model-summarises.md)
- [selecting-events-by-id](selecting-events-by-id.md)
- [when-compaction-fails](when-compaction-fails.md)
- [implementation-order](implementation-order.md)
- [README](README.md)
