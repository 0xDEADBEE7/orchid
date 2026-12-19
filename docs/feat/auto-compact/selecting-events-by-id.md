---
tags: [orchid, auto-compact, cost]
state: note
type: knowledge
---

# What selecting events by ID would save

Orchid already copies recent exchanges locally. The model only reads
the older history and writes a short handover. A model could also choose
older exchanges with a response like this.

```json
{"keep":[4,9],"summary":"The parser fix is in place. Rerun the fixture tests."}
```

The numbers would identify complete exchanges in this request. Orchid
would validate the selection, restore source order and check the rebuilt
input against `max_tokens` before rotating.

| Cost | What changes with selection |
|---|---|
| Reading history | The model still reads each candidate to decide what matters. Sending previews saves input at the risk of hiding important details. |
| Generating the handover | Returning an index can be faster than quoting a long passage verbatim. |
| Continuing the session | Keeping a 6,000-token log instead of a 100-token finding adds 5,900 input tokens per subsequent request while it remains active. Cache discounts depend on the provider. |

A short, exact constraint is a better candidate than a long log.
For files that can be read again, keep the path and the finding.
Defer model-selected exchanges until examples show what the current
handover loses. Compare elapsed time and token usage
through the next few replies.

## Other harnesses

- [Codex's remote compaction code](https://github.com/openai/codex/blob/main/codex-rs/core/src/compact_remote_v2.rs#L749-L894)
  preserves explicit pins, allocates a budget to recent items and restores
  their order. [Its local path](https://github.com/openai/codex/blob/main/codex-rs/core/src/compact.rs#L725-L857)
  adds a summary to retained messages.
- [Claude Code](https://code.claude.com/docs/en/context-window#what-survives-compaction)
  uses a structured summary, reloads persistent instructions and keeps
  paths to recent files. [Summarising a long conversation](https://code.claude.com/docs/en/costs)
  still requires a large request.

## Related

- [which-messages-stay-verbatim](which-messages-stay-verbatim.md)
- [what-the-model-summarises](what-the-model-summarises.md)
- [counting-tokens-after-compaction](counting-tokens-after-compaction.md)
- [how-to-inspect-a-compaction](how-to-inspect-a-compaction.md)
- [choices-for-review](choices-for-review.md)
