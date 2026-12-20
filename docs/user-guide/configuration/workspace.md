# Session workspaces

Use `--working-dir .` for the current project. The default is the config root,
which may contain credentials, hooks and other sessions. Check access before starting a worker:

```bash
ID=$(orchid create --agent worker --working-dir . | jq -r .id)
orchid get "$ID" | jq '.metadata.agent.workspace'
```

| Path | Resolved from |
|---|---|
| `~` or `~/` | `HOME` |
| Relative directory in an agent's `workspace` | Config root |
| Relative path passed to `fs_read` or `fs_edit` | Session working directory |

Orchid resolves links, removes duplicates and includes the working directory once.
A missing directory, file or empty path makes the agent invalid. Run `orchid agent`
to see why.

File tools check link destinations and can access the listed directories and
all descendants. `set --working-dir` replaces the automatically added path but
keeps explicit directories. `orchid session "$ID" --agent worker` refreshes
configured directories without changing the working directory.

**Bash runs with the worker's permissions.** The working directory only sets
where commands start. Commands and their children can access other files and
credentials available to the worker. Omit `bash` from `tools` to restrict the
model to structured file tools.

## Related

- [Agent settings](../configuration.md#agents)
- [Bash tool environment](bash.md)
- [Where tools can operate](../../feat/session-children-and-workspaces/where-tools-can-operate.md)
