---
tags: [orchid, session-children-and-workspaces, agents]
state: note
type: knowledge
---

# How a session gets its workspace

A worker needs file access to a project checkout and a shared directory
of notes. Define the extra directory in `agents/worker.json` and choose
the checkout when creating the session.

```json
{
  "prompt": "default",
  "connection": "codex",
  "workspace": ["~/.config/scribble/"],
  "tools": ["fs_read", "fs_edit"],
  "max_tokens": 120000
}
```

```bash
ID=$(orchid create --agent worker --working-dir . | jq -r .id)
orchid get "$ID" | jq '.metadata | {working_dir, workspace: .agent.workspace}'
```

With `HOME=/Users/user` and the checkout at `/Users/user/workspace/client`,
the query shows the resulting snapshot.

```json
{
  "working_dir": "/Users/user/workspace/client",
  "workspace": [
    "/Users/user/.config/scribble",
    "/Users/user/workspace/client"
  ]
}
```

## Path resolution

| Input | Starting point |
|---|---|
| `--working-dir .` | Directory where you ran the CLI |
| Omitted `--working-dir` | Configuration root |
| Relative directory in `agents/worker.json` | Configuration root |
| Relative path in a file tool | Session working directory |
| `~` or `~/…` in an agent directory or file tool | Absolute `HOME` |
| Absolute path | The path itself |

Every configured directory must exist. Orchid resolves symlinks and
keeps one copy of each canonical path. The agent file may omit
`workspace` or supply `[]`. Both leave the working directory as the
only root. Older sessions without a workspace use their original
working directory, including the config root when the directory was
omitted.

Each root includes all its descendants. Adding `~/.config/orchid/`
can expose credentials, hooks and all session files. Use a dedicated
config root when an agent needs to operate Orchid itself.

## Later changes

- `orchid set "$ID" --working-dir ../other` replaces the automatically
  added directory and keeps the configured roots. If the agent explicitly
  included the old working directory, Orchid preserves it too. A broader
  configured directory also continues to cover its descendants.
- Editing the agent file affects future sessions. To refresh a session's
  agent, prompt and workspace together, run
  `orchid session "$ID" --agent worker`. Orchid includes the session's
  current working directory with the replacement agent's roots.
- A running worker keeps its current snapshot. The next worker sees the
  changes. Stop the current worker first if access should end immediately.

The file tools use `metadata.agent.workspace` to check paths. An explicitly
empty **saved** list grants no directories. The working directory alone
does not restore a removed grant. Enabling [Bash](where-tools-can-operate.md#bash)
allows commands to access files anywhere the worker can.

## Related

- [Where tools can operate](where-tools-can-operate.md)
- [Configuration](../../user-guide/configuration.md#workspace)
- [Feature index](README.md)
