---
tags: [orchid, auto-compact, testing]
state: note
type: knowledge
---

# Acceptance tests for auto-compaction

Use a temporary session and a local client that records each request.
Give it a fixed summary and a distinct final reply. Check the following cases.

| Case | Expected observation |
|---|---|
| Existing agent or session without `auto_compact` | Defaults to false. An over-limit request terminates the turn as today. |
| `max_tokens` absent or negative | No cap check triggers compaction, even when enabled. |
| Zero cap or `echo` with over-limit input | No summary request. The existing cap stops the turn. |
| Cap 120,000, pending input 119,999 or 120,000 | Proceed without compaction for either flag value. |
| Pending input 120,001 with the same cap | False terminates. True attempts one summary if a safe split exists. |
| Summary instruction pushes the selected history over the cap | Move whole exchanges to the retained side. Neither request exceeds the cap. |
| Rebuilt input exactly at the cap, then one token over in a separate run | Accept equality. Reject the oversized replacement before rotation. |
| One large first message above the cap | No model call. Session terminates with the token limit reason. |
| User correction arrives during a summary | Its hook runs once. Include the correction once if it fits, otherwise retain it and terminate without another model call. |
| Assistant preamble, several tool calls and results | Original user request survives. Every retained call has all its results in both client formats. |
| Blank, incomplete, tool-calling or unhelpful summary | No tool execution, archive or replacement. No repeated attempt in the same turn. |
| Rejected summary, 125,000 measured input, 100,000 local estimate, 120,000 cap | Totals include the call once. The worker terminates without sending the over-cap reply request. |
| Worker stops during summarisation | Cancellation completes without waiting for a session lock held across the model call. |
| New worker with a changed prompt | The estimate includes the new prompt and the active transcript used in the reply request. |
| Second compaction | Previous summary enters the summariser once. Only the new one reaches the next reply request. |
| Read before the next assistant text | `get --last-message` returns the latest retained assistant message or `null`. |
| Read after the turn | `await` and `get --last-message` show the actual answer. No extra `on-turn-end` fires. |

## Related

- [rotation-acceptance-tests](rotation-acceptance-tests.md)
- [which-messages-stay-verbatim](which-messages-stay-verbatim.md)
- [when-compaction-fails](when-compaction-fails.md)
- [counting-tokens-after-compaction](counting-tokens-after-compaction.md)
- [implementation-order](implementation-order.md)
