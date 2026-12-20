# What a hook receives

Orchid runs `bash -c` in the session working directory (default: config root).
Each hook receives one JSON object on stdin. For example, at the end of a child turn:

```json
{
  "version": 1,
  "event": {
    "name": "on-turn-end",
    "event_type": "message",
    "role": "assistant",
    "content": "Checked the build."
  },
  "session": {
    "metadata": {
      "id": "child-id",
      "status": "idle",
      "parent": "parent-id",
      "parent_version": 7,
      "children": {},
      "agent": {"workspace": ["/work/app"]}
    }
  }
}
```

| Field | Meaning |
|---|---|
| `version` | Hook format version |
| `event.name` | Hook name, e.g. `on-turn-end` |
| `event.event_type` | Event kind, e.g. `message` |
| `session.events` | Full active history (omitted above), including a preview of an incoming user message |
| `session.metadata.parent_version` | Child's update counter in the parent registry |

## Environment variables

Hooks receive `ORCHID_CONFIG`, `ORCHID_SESSION_ID`, `ORCHID_HOOK_EVENT` and
`ORCHID_HOOK_DEPTH`. If `env.bash` exists in the config root, `BASH_ENV`
points to it and Bash reads it first. `bash_setup` only affects tool commands.

Orchid stores `run` verbatim. Bash expands variables at execution time.
Quote paths and arguments:

```json
{"run":"python3 \"$ORCHID_CONFIG/hooks/report.py\" \"$ORCHID_SESSION_ID\" \"$ORCHID_HOOK_EVENT\""}
```

`run` appears in session metadata and every hook's input. Keep secrets out of
it. Read them inside the script, e.g. `os.environ["REPORT_TOKEN"]` in Python.

## Related

- [Hook events](../hooks.md#events)
- [Bash tool environment](../configuration/bash.md)
