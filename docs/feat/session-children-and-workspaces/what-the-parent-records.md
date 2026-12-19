---
tags: [orchid, session-children-and-workspaces, sessions]
state: note
type: knowledge
---

# What the parent records

`metadata.children` is an object keyed by child ID. A new session starts
with `{}`. Each entry describes the most recent save of one direct child.
The parent can inspect its workers without opening their transcripts.

```json
{
  "children": {
    "e3685c0e-bac7-4dc3-8dc2-5c59b60be64d": {
      "id": "e3685c0e-bac7-4dc3-8dc2-5c59b60be64d",
      "status": "failed",
      "updated_at": "2026-12-19T11:23:00.158024Z",
      "termination_reason": "worker process disappeared",
      "version": 7
    }
  }
}
```

The child keeps `metadata.parent` and the last version it published
as `metadata.parent_version`. Compare versions **for the same child**.
A new registration starts at 1. A later save can advance the counter
without changing `status` or `updated_at`. For example, changing a label
does not append a transcript event. A child may make several saves in
a single turn. Claiming a new turn clears the previous termination reason.

## Inspect a running workflow

```bash
orchid get "$PARENT" | jq '.metadata.children'
orchid get "$PARENT" | jq --arg id "$CHILD" '.metadata.children[$id]'
orchid get "$CHILD" | jq '.metadata | {parent, parent_version, status}'
orchid get "$CHILD" --last-message
```

Two reads can straddle an update. If the versions differ, read the
parent again. The registry keeps only the latest summary. Inspect the
child's events to understand a failure or see the work that led to it.

## Which sessions appear?

- `create --parent ID` requires an existing session in this config root.
  An explicit ID takes precedence over `ORCHID_SESSION_ID`.
- A tool or hook can supply `ORCHID_SESSION_ID` automatically. When the
  child uses a different root and the parent is absent, it keeps the ID
  and skips the registry update. The store never searches another root.
- A grandchild appears in its own parent's registry. There is no recursive
  copy of descendant metadata.
- `delete CHILD` moves an inactive child to the archive and removes its
  entry. Archiving the parent leaves its children usable. Later updates
  do not recreate an archived parent.

## Related

- [How children update the parent](how-children-update-the-parent.md)
- [How to notify an idle parent](how-to-notify-an-idle-parent.md)
- [CLI reference](../../user-guide/cli.md)
- [Feature index](README.md)
