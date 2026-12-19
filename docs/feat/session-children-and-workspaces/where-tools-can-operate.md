---
tags: [orchid, session-children-and-workspaces, tools]
state: note
type: knowledge
---

# Where tools can operate

Suppose `metadata.agent.workspace` contains `/work/app` and `/shared`
and the session starts in `/work/app`. The agent can use only tools
enabled in its `tools` array. A hook can block a call before it runs.

## File tools

| File argument | Outcome |
|---|---|
| `src/main.rs` | Reads or edits `/work/app/src/main.rs`. |
| `/shared/notes/todo.md` | Allowed under the second root. |
| `../app-old/main.rs` | Denied. A partial directory name does not match `app`. |
| `notes/todo.md` where `notes` links to `/shared/notes` | Allowed after resolving the link. |
| `notes/todo.md` where `notes` links to `/private/other` | Denied after resolving the link. |
| A dangling symlink | Denied, including for a new file. |

`fs_read` checks each path in a batch. It can return permitted files
alongside errors for the other paths. `fs_edit` can create a missing file
when its existing parent resolves inside the workspace. It also checks
[trusted CA bundle paths](../../user-guide/providers.md#corporate-networks-ca-bundles-and-proxies)
and their hard links.

A hard link inside a workspace makes the same file accessible by another
name. Changes through either name affect the same data. Keep hard links to
sensitive files out of the workspace.

[File opens](../../../src/workspace/open.rs) use `O_NOFOLLOW_ANY` on
macOS and `openat2` with `RESOLVE_NO_SYMLINKS` on Linux to reject links
introduced after resolution. On Linux the file tools require `openat2`
to be available to the process.

## Bash

The [Bash tool](../../../src/tools/bash.rs) starts `/bin/bash` in the
session's working directory. It uses the worker's permissions. For example,
a shell started in `/work/app` can read `/private/other` or write to
`/work/app-old` if the operating system permits it. This applies to
redirections, subprocesses and nested Orchid commands.

The [global shell setup](../../user-guide/configuration.md#shell-setup)
can supply environment variables such as `PATH`. Programs can also use
their own settings, credentials and caches outside the project.

To restrict an agent to the listed directories, enable just the file
tools it needs. A [hook](../../user-guide/hooks.md) can block a call
before execution. Hooks themselves run with the worker's permissions.

## Related

- [How a session gets its workspace](how-a-session-gets-its-workspace.md)
- [Acceptance tests](acceptance-tests.md)
- [Feature index](README.md)
