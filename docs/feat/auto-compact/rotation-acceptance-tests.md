---
tags: [orchid, auto-compact, storage, testing]
state: note
type: knowledge
---

# Acceptance tests for transcript rotation

Use a disposable session. Capture the exact bytes of `events.jsonl`
before each rotation. Compare with the numbered snapshot after it.

| Case | Expected observation |
|---|---|
| First and second rotations | Archives 0 and 1 match their respective inputs byte for byte. Archive 0 never changes. No third archive exists. |
| Inspect active events | One new compaction event leads the file. Each retained event keeps its original identity, contents and order. `prompt.md` is unchanged. |
| Load without access to archives | `get`, the next worker and hook snapshots use only the active events. A missing archive never causes numbering to restart. |
| New file has the same line count as the old file | A stale worker cannot append to the replacement. |
| Archive path already contains an unrelated file | Rotation fails. Neither file is overwritten. |
| Failure staging, linking or renaming | No normal request or tool follows. An appended failure event cannot mutate an archive. |
| User sends during the summary request | The new message stays out of the snapshot. Its ID appears once in the next active input. |
| First post-rotation event is a failure | Its hook runs once. No hook is replayed for copied events or the summary. |
| Old measured input exceeded the cap | A restart after the rename estimates the new input. The next regular reply restores incremental estimates. |

## Kill the writer, then reopen the session

| Stop point | Expected recovery |
|---|---|
| After saving usage, before linking | Original active history and its prior input measurement remain valid. Summary usage is counted once. |
| After linking, before rename | A reader sees the original. The next writer removes the extra name before any append. A retry can use the same N. |
| After rename, before in-memory update | A reader sees the new summary. The next writer appends to the replacement. The archive stays unchanged. |

Repeat the interrupted-link case through `send`, `stop` and dead-worker
reconciliation. Verify cleanup runs even when the first writer is a
different process.

## Related

- [what-each-archive-contains](what-each-archive-contains.md)
- [how-orchid-rotates-the-transcript](how-orchid-rotates-the-transcript.md)
- [recovering-an-interrupted-rotation](recovering-an-interrupted-rotation.md)
- [compaction-acceptance-tests](compaction-acceptance-tests.md)
