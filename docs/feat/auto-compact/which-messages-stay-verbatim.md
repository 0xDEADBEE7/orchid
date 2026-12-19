---
tags: [orchid, auto-compact, context]
state: note
type: knowledge
---

# Which messages stay verbatim during compaction

Consider one long turn. The user adds a constraint while tools run.
The event IDs below are shortened for readability.

| ID | Stored event | Next request |
|---|---|---|
| U1 | User asks to fix a failing test | Keep verbatim |
| A1 | Assistant says it will inspect the failure | Summarise |
| C1 | Tool reads a large log | Summarise together with R1 |
| R1 | Log contents | Summarise together with C1 |
| U2 | Queued message says to leave fixtures untouched | Keep verbatim |
| C2 | Tool reruns the failing test | Keep together with R2 |
| R2 | Exact assertion failure | Keep together with C2 |

```text
archive-0.jsonl    U1 → A1 → C1 → R1 → U2 → C2 → R2
events.jsonl       S0 → U1 → U2 → C2 → R2
Next input         system prompt → summary → U1 → U2 → C2 → R2
```

1. Keep the worker's system prompt separately. Protect the latest user
   request, every unanswered user message and the newest complete tool
   exchange in the active turn. A1 introduces a tool call. It does not
   finish the turn or release U1.
2. Aim for `floor(max_tokens / 4)` tokens of original messages.
   Exclude the system prompt and summary from this target. Protected
   messages take priority even when they exceed it.
3. Walk backwards, keeping whole exchanges until the next one would
   exceed the target. A tool call and every matching result form one
   exchange. Never split them. Wait for outstanding tools to finish.
4. If the older history plus the previous summary and instruction still
   exceeds `max_tokens`, move whole exchanges from the recent end of that
   history into the retained messages until the summary request fits.
   Leave room for a labelled summary alongside the prompt and retained
   messages. If no split works, terminate without dropping any events.
5. Write the new summary once, then the retained events in original order.
   Once the worker gives a final answer, the protected user messages
   become eligible for the next summary.

The running worker knows whether a reply included tools. On restart,
an assistant message followed by a tool call is a preamble. If a worker
died before saving the call, the text alone cannot prove that it answered
the user. Keep the affected user messages when the boundary is uncertain.

## Related

- [one-turn-before-and-after-compaction](one-turn-before-and-after-compaction.md)
- [what-each-archive-contains](what-each-archive-contains.md)
- [how-the-next-worker-rebuilds-context](how-the-next-worker-rebuilds-context.md)
- [what-the-model-summarises](what-the-model-summarises.md)
- [when-compaction-fails](when-compaction-fails.md)
