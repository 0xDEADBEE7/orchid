---
tags: [orchid, auto-compact, recovery]
state: note
type: knowledge
---

# When compaction fails

Compaction starts only when the original request already exceeds
`max_tokens`. If the worker cannot make it fit, end the turn as
`terminated` with the limit and reason. A later `send` can resume the session.

| Condition | Worker action |
|---|---|
| No older work, no room for the summary, or no safe split | Terminate before any model call. |
| Summary provider error, interrupted stream, blank text, tool call or oversized summary | Keep the current transcript and terminate. Never execute a requested tool. |
| Rebuilt input is no smaller or exceeds `max_tokens` | Reject it before rotation. Preserve the original events and terminate. |
| A message queued during compaction pushes the new input over the limit | Keep the completed rotation and the new message. Terminate before the reply request. |
| Usage save or rotation fails before the rename | Stop dispatch. Keep the old events and hook position. Clean up any extra link before appending the failure. |
| A later save fails after the rename | Stop dispatch. Record any failure against the new transcript. Keep the archive. |
| User runs `stop` during the call | Cancel the worker. Keep the last successful save. |

Allow one summary attempt per pending reply. Save failures still follow
the ordinary storage error path. A provider can reject an input that
Orchid estimated would fit. Keep the existing reply error handling in
that case.

## Related

- [when-orchid-compacts](when-orchid-compacts.md)
- [recovering-an-interrupted-rotation](recovering-an-interrupted-rotation.md)
- [where-compaction-fits-in-a-turn](where-compaction-fits-in-a-turn.md)
- [choices-for-review](choices-for-review.md)
- [compaction-acceptance-tests](compaction-acceptance-tests.md)
