---
tags: [orchid, session-children-and-workspaces, storage]
state: note
type: knowledge
---

# How children update the parent

The [store](../../../src/store/registry.rs) publishes a summary on each
successful child metadata save. This includes creation, worker claims,
progress, agent changes, turn completion, cancellation and dead-worker
recovery. Reading a session, writing a log or adding a message to the
queue alone leaves the version unchanged. Delivering the queued message
is a save.

## A child save

1. Hold the child's exclusive `.flock` and wait for the direct parent's
   exclusive lock. Other children and the parent use that same parent lock.
2. Read the latest parent metadata. Choose one more than the larger of the
   child's `parent_version` and the parent's version for this child.
   An exhausted counter fails the save.
3. Replace only this child's entry in the registry. Stage the parent
   metadata alongside the existing file. Stage the child metadata and
   any prompt change in the child's directory.
4. Append new child events, publish any new prompt, then rename the child
   metadata and finally the parent metadata. Release the locks before any
   hook or provider call.

A parent worker may have loaded its own session before these updates.
It preserves the current registry from disk on its next save. Publishing
a registry entry leaves the parent's status, prompt and transcript alone.
The store does not forward the registry change to the grandparent.

## Two children finish together

Suppose A and B both have version 4. A saves first and replaces its
entry with version 5. B acquires the lock next, reads the registry that
already contains A's update and replaces its own entry with version 5.
A parent worker saving a copy that still says 4 for both retains the two
new entries. The order in which A and B finish has no effect on their
respective counters.

## Interrupted writes and upgrades

Each metadata rename publishes one complete file. The two renames
are separate filesystem operations. If publication fails, the
[persistence code](../../../src/store/persist.rs) rolls back earlier
replacements and truncates only the newly appended bytes. An initial
save failure also releases the new session directory.

If a writer dies between the renames, a staged parent metadata file
can remain. The store rebuilds the registry from the surviving direct
children's metadata. It can do the same for older sessions missing
`children`. A child with no recorded version yet appears at version 0.
Read-only commands leave the files untouched. A subsequent save persists
the rebuilt registry. Use `orchid get` to see this view during recovery.

## Related

- [What the parent records](what-the-parent-records.md)
- [Acceptance tests](acceptance-tests.md)
- [Architecture](../../architecture.md)
- [Feature index](README.md)
