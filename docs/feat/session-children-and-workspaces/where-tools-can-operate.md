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

Orchid checks that the shell's starting directory is inside the saved
workspace and that the saved roots still resolve to themselves. The
[launcher](../../../src/workspace/shell.rs) applies filesystem rules to
`/bin/bash` and its subprocesses. Reads and writes through redirection
and programs started by the shell also encounter these rules.

| Platform | Requirements and limits |
|---|---|
| macOS | Uses [`/usr/bin/sandbox-exec`](https://keith.github.io/xcode-man-pages/sandbox-exec.1.html). A process already inside a sandbox may be unable to install a second profile. |
| Linux | Uses [Landlock](https://docs.kernel.org/userspace-api/landlock.html) with ABI 3 or later to cover file truncation. The kernel and process environment must allow Landlock. |
| Other platforms | Bash returns an unsupported-operation error. |

Orchid never retries a failed sandbox launch with an unrestricted shell.
Ordinary subprocesses inherit the shell's restrictions. A worker launched
by a Bash tool also inherits those restrictions. On macOS its own Bash
tool can fail with `sandbox_apply: Operation not permitted`. For a child
that needs a separate workspace or sandbox, launch the worker from the
outer CLI with `--parent` on `create`.

### Limits to consider

- The shell needs system programs, libraries and device files. Orchid
  permits runtime access to selected system paths, the Orchid executable
  and the optional `env.bash` file. An entry on `PATH` alone does not
  grant access to a custom toolchain. Running Orchid commands in the
  shell also requires access to the relevant config and session files.
- Filesystem rules leave networking and inherited environment variables
  available. Some operations can succeed outside the workspace even if
  reading or writing file content fails. For example, [Landlock's limits](https://man7.org/linux/man-pages/man7/landlock.7.html#CAVEATS)
  include `chdir`, `stat` and `chmod`. Omit `bash` from agents that only
  need structured file access.
- Orchid launches [hooks](../../user-guide/hooks.md) as trusted scripts.
  They start in the session's working directory and can have wider access
  than the model's tools. Keep hook scripts and sensitive settings out of
  writable workspaces.

## Related

- [How a session gets its workspace](how-a-session-gets-its-workspace.md)
- [Acceptance tests](acceptance-tests.md)
- [Feature index](README.md)
