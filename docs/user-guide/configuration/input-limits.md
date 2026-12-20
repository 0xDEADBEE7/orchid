# Input limits and auto-compaction

Set these fields in `agents/<name>.json`:

```json
{"max_tokens": 120000, "auto_compact": true}
```

| Next input | Result |
|---|---|
| Up to 120,000 tokens | Send the request unchanged |
| 120,001 or more | Try to compact once |
| Over the cap with `auto_compact` omitted or `false` | Terminate the turn |

Omit `max_tokens` or set it below zero to disable the cap. Uncapped agents,
a zero cap and the `echo` connection all disable compaction.

## What counts toward the cap

Orchid checks the next request, not cumulative usage.

- Same system prompt as the last provider count: add new messages and tool results to that count.
- Changed or unknown prompt: estimate the full prompt and history.

Estimates use one token per four bytes. The provider's count may differ.

## What happens over the cap

1. Orchid keeps unanswered user messages and the active turn's latest tool
   exchange intact. It aims to keep a quarter of the cap in recent messages.
2. The same model summarises older work without tools or connection `params`.
   This separate call counts towards cumulative usage.
3. Both the summary request and the next reply's input must fit. If no safe
   split fits or validation fails, the turn ends with the original history intact.
4. On success Orchid archives the transcript and checks queued messages.
   If they push the input over the cap again, the turn ends with those messages
   saved. Resume with `orchid send`.

## Related

- [Agent settings](../configuration.md#agents)
- [Session history](../cli.md#session-history)
- [Auto-compaction design](../../feat/auto-compact/README.md)
