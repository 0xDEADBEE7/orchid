---
tags: [orchid, auto-compact, tokens]
state: note
type: knowledge
---

# Counting tokens after compaction

The example reduces the pending input from 124,000 to 34,000 tokens.
The summary request reads another 92,200. The total input for both
calls is 126,200 tokens. Each call fits the 120,000-token cap.

| Question | Count to use |
|---|---|
| Is compaction due? | Pending input exceeds `max_tokens` and `auto_compact` is true. Include newly delivered messages and tool results. |
| Can the summary request run? | Its own instructions, prior summary and selected history |
| Can Orchid rotate? | Compare before and after with the same local estimator. Require a smaller input at or below `max_tokens`. |
| Can the reply request run? | Rebuilt input including anything queued during summarisation |
| How much did the session use? | Cumulative usage across completed calls, including rejected summaries |

Orchid estimates one token per four bytes of prompt and serialised
messages. Use the same messages for estimates and both client formats.
The estimate can miss provider-specific overhead.

## Which measurement survives a summary call?

Save each completed summary call in the totals before rotation.
Preserve the last ordinary input measurement. The optional
`metadata.last_reply_request` holds the request number of that ordinary
reply when a summary call advances `token_usage.requests`. With no
separate number, use `token_usage.requests` as today.

- **Accepted summary.** The first event's request count is newer than
  the last ordinary reply. Ignore the old input measurement, even if it
  exceeded the cap. Estimate the active transcript in full until a new
  normal reply establishes a baseline.
- **Rejected summary.** The history stayed the same. Preserve the previous
  input measurement and add any newly queued messages. If the provider
  measured 125,000 tokens, a local estimate of 100,000 cannot authorise a
  request under a 120,000-token cap.
- **Changed prompt.** Recalculate the full pending input with the new
  worker's prompt.

After the next ordinary reply, include the summary in that reply's
measured input. Skip the leading compaction event when locating messages
added since then. Its usage count can be higher than those of the copied
events immediately after it.

For a cost comparison, replay identical turns with compaction enabled
and disabled. Record input, cached input, output and elapsed time for
the complete run, including the extra requests.

## Related

- [one-turn-before-and-after-compaction](one-turn-before-and-after-compaction.md)
- [the-compaction-event](the-compaction-event.md)
- [rotation-acceptance-tests](rotation-acceptance-tests.md)
- [when-orchid-compacts](when-orchid-compacts.md)
- [how-the-next-worker-rebuilds-context](how-the-next-worker-rebuilds-context.md)
- [compaction-acceptance-tests](compaction-acceptance-tests.md)
