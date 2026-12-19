---
tags: [orchid, auto-compact, storage]
state: note
type: knowledge
---

# How Orchid rotates the transcript

Ordinary saves keep appending. The current [store](../../../src/store/persist.rs)
counts lines to find new events and rejects a shorter list. Only [rotation](../../../src/store/rotation.rs)
can replace the file.

## Before taking the lock

Finish the summary request, validate the candidate and prepare the
replacement events. All tools must have results. Save the completed
request's usage against the current session even if the summary is rejected.
Stop if that save fails.

## Under the exclusive session lock

1. Verify the worker still owns the running session and the active events
   still match the input used for selection. Abort on a mismatch. Leave
   `prompt.md`, queued messages and concurrent agent or label edits alone.
2. Derive N from the leading event. Check the original file is writable.
   Stage the complete new transcript beside it with the original permissions.
3. Create `archive-N.jsonl` as a hard link to `events.jsonl`. Both names
   now identify the same file. Creating the link cannot overwrite an
   existing archive. If the filesystem cannot create the link, stop safely.
4. Rename the staged file over `events.jsonl`. **This rename commits
   the rotation.** The archive keeps the original bytes. The active name
   always resolves to a complete transcript.

```text
                     Before rename          After rename
archive-N.jsonl ──┐                        archive-N.jsonl ── original
events.jsonl ─────┴── original             events.jsonl ───── replacement
staged file ───────── replacement
```

After commit, switch the worker to the replacement and mark its events
as already delivered to hooks. Continue with ordinary appends. The first
event carries the archive number, so the rename needs no matching
metadata update to take effect.

## Related

- [recovering-an-interrupted-rotation](recovering-an-interrupted-rotation.md)
- [the-compaction-event](the-compaction-event.md)
- [where-compaction-fits-in-a-turn](where-compaction-fits-in-a-turn.md)
- [rotation-acceptance-tests](rotation-acceptance-tests.md)
