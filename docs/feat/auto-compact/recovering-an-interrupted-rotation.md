---
tags: [orchid, auto-compact, recovery]
state: note
type: knowledge
---

# Recovering an interrupted rotation

The active `events.jsonl` tells Orchid whether the replacement took
effect. A shared reader can use it immediately. Recovery runs under
the exclusive session lock before any writer can append to the file.

| Interruption | What remains | Next writer |
|---|---|---|
| While staging | Original events, possibly a partial temporary file | Discard the temporary file. |
| After linking, before rename | Active name and the next archive name identify the same file | Remove only the extra archive name. Discard the staged replacement. Reuse N. |
| After rename | New leading event names archive N. The archive holds the old bytes. | Keep both files. Resume with the new events. The next number is N + 1. |

An extra name for the old file matters because appending through either
name would change both. Check the device and inode of both regular files
before unlinking. A different file at the next archive name is a collision.
Preserve it and refuse that rotation. Never pick a later number to hide
the conflict.

Apply the same rule after a failed rename, before recording any failure
event. If cleanup fails, stop writes until it succeeds. Reject ordinary
saves from an older transcript by comparing the leading compaction ID
with the one on disk, including the case where one side has none.

This covers writer exit and filesystem errors during rotation. Power
loss and disk corruption need separate durability guarantees.

## Related

- [how-orchid-rotates-the-transcript](how-orchid-rotates-the-transcript.md)
- [when-compaction-fails](when-compaction-fails.md)
- [rotation-acceptance-tests](rotation-acceptance-tests.md)
