---
tags: [orchid, auto-compact, context]
state: note
type: knowledge
---

# One turn before and after compaction

Suppose the agent has `max_tokens: 120000` and `auto_compact: true`.
A test result pushes the next request from 118,000 to 124,000 tokens.
The worker holds that request back.

```text
                           Before the test   After the test   After compaction
System prompt                        2,000            2,000              2,000
Older work                          92,000           92,000                  —
Summary of older work                    —                —              2,000
Recent messages                     24,000           24,000             24,000
Test call and result                     —            6,000              6,000
                                    ──────           ──────             ──────
Estimated next input               118,000          124,000             34,000
```

## The two requests Orchid sends

| Request | Estimated input | Total |
|---|---|---:|
| Summarise | 92,000 older tokens + 200 for the summary instruction | 92,200 |
| Continue | 2,000 system prompt + 2,000 labelled summary + 30,000 retained messages | 34,000 |

Both requests fit independently. All figures are illustrative estimates.
With `auto_compact` off, the turn would terminate before either call.

| After the first compaction | Contents |
|---|---|
| `archive-0.jsonl` | Every original event, including the test run |
| `events.jsonl` | Summary, recent messages and the exact test failure |
| `prompt.md` | Same system prompt |

The worker can use the exact failing assertion to continue the fix.
The user waits on the same session ID. A later `send` reads the active
transcript without opening the archive.

## Related

- [when-orchid-compacts](when-orchid-compacts.md)
- [what-each-archive-contains](what-each-archive-contains.md)
- [choices-for-review](choices-for-review.md)
- [which-messages-stay-verbatim](which-messages-stay-verbatim.md)
- [counting-tokens-after-compaction](counting-tokens-after-compaction.md)
- [how-to-inspect-a-compaction](how-to-inspect-a-compaction.md)
