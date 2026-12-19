---
tags: [orchid, auto-compact, sessions]
state: note
type: knowledge
---

# What each archive contains

Each compaction saves the **entire active transcript** byte for byte.
The first snapshot is `archive-0.jsonl`. The new `events.jsonl` starts
with one summary followed by the original events still needed for the task.

```text
sessions/<id>/
├── metadata.json
├── prompt.md
├── logs.jsonl
├── archive-0.jsonl
├── archive-1.jsonl
└── events.jsonl
```

## Two compactions in one session

Each letter stands for an exchange. S0 and S1 are summaries.

```text
                              archive-0       archive-1       events
Before compaction                 —               —           A B C D
After the first                   A B C D         —           S0 C D
After two more exchanges          A B C D         —           S0 C D E F
After the second                  A B C D         S0 C D E F  S1 E F
```

S0 covers A and B. S1 combines S0 with C and D. The model sees only S1,
E and F alongside the system prompt. The next snapshot will be
`archive-2.jsonl`.

Archives overlap. Concatenating the files would repeat C, D, E and F.
For an audit, read files in numeric order, then the active file. Skip
compaction records and take each original `event_id` once.

Normal session reads stay small as history accumulates. Disk use grows
with each snapshot. Keep every archive alongside its session. Moving a
session with `orchid delete` moves the entire directory.

## Related

- [the-compaction-event](the-compaction-event.md)
- [how-the-next-worker-rebuilds-context](how-the-next-worker-rebuilds-context.md)
- [how-orchid-rotates-the-transcript](how-orchid-rotates-the-transcript.md)
- [how-to-inspect-a-compaction](how-to-inspect-a-compaction.md)
- [README](README.md)
