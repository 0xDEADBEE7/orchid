---
tags: [orchid, session-children-and-workspaces, testing]
state: note
type: knowledge
---

# Acceptance tests for children and workspaces

Run `make check` from the repository root. Use temporary config roots and
the built-in `echo` connection to check the CLI without contacting a provider.

## Sessions and notifications

| Case | Expected observation |
|---|---|
| Create a child explicitly or from a session's environment | Its ID is a key in the local parent's `children` object. The entry has version 1 and matches the child metadata. |
| Save the same child twice with unchanged status | The two saves advance its version twice. Reading the session leaves the version unchanged. |
| Hold the parent lock while saving a child | The child waits, then publishes once the lock is available. |
| Finish several children while a parent saves an old copy | Each ID retains its own latest status and counter. The parent keeps its own transcript. |
| Create a grandchild | Only the direct parent receives its entry. |
| Fail staging or publishing an update | No successful version advance. Check the original transcript and metadata, then retry. |
| Read an older parent without `children` | The store reconstructs direct children without opening transcripts or changing files on a read. |
| Archive a child, then save an older parent snapshot | The entry stays absent. Archiving the parent first still allows its children to save. |
| Run [the passive hook example](how-to-notify-an-idle-parent.md#try-it-locally) | The idle parent receives one result. Its status stays idle. |
| Cancel or recover a failed `sub-agent` worker | The parent sees the matching status and reason. The hook reports the termination or failure once. |

## Directory access

| Case | Expected observation |
|---|---|
| Combine `~/`, a relative directory and a duplicate symlink | The saved list has one entry per canonical path plus the working directory if missing. |
| Supply a file or missing root | Agent validation fails. The rejected definition cannot replace a session's agent. |
| Move the working directory | The automatic grant moves. Explicit roots stay. |
| Edit the source agent, then reapply it | Existing sessions keep their snapshot until reapplication. Reapplying includes the session's working directory. |
| Read a mixed batch or create a file through a link | Each target is checked. Links into another allowed root work. Links outside and broken links fail. |
| Remove the working directory from the saved roots | File tools can still use another allowed absolute path. Bash starts in the session's working directory. |
| Read or redirect through a Bash subprocess | Commands can read and write temporary files outside the workspace with the worker's permissions. |
| Configure a global startup file | Bash sees the exported environment and can run a program that uses its own config and cache. |

## Related

- [Registry tests](../../../test/unit/store/registry.rs)
- [Workspace tests](../../../test/unit/tools/workspace.rs)
- [Shell setup tests](../../../test/unit/tools/setup.rs)
- [CLI workspace tests](../../../test/cli/workspace.rs)
- [Feature index](README.md)
