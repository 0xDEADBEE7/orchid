# Bash tool environment

Each command starts a fresh `/bin/bash -c` in the session working directory.
The setup shell and command inherit only these values:

| Source | Variables |
|---|---|
| Host | `HOME`, `USER`, `LOGNAME`, `PATH`, `TZ` if set, `LANG` (default `en_US.UTF-8`) |
| Shell | `SHELL=/bin/bash`; Bash sets `PWD` |
| Session | `ORCHID_BIN`, `ORCHID_CONFIG`, `ORCHID_SESSION_ID`, `ORCHID_MODEL`, `ORCHID_PARENT_SESSION_ID` for children |
| Temporary files | `TMPDIR=/tmp/orchid-<uid>/<session-id>/` |
| File tools | `WORKSPACE` lists roots separated by spaces, including the canonical session temp path |

Each Bash-enabled worker creates or reuses `TMPDIR`. Both directories below
`/tmp` must belong to the worker user with mode `0700`. The OS may clean them up.

**Do not use `WORKSPACE` for access checks.** Paths may contain spaces.
Bash runs with the worker's filesystem permissions.

## Global startup file

Set `bash_setup` in `config.json` under `~/.config/orchid` or `--config DIR`:

```json
{"bash_setup": {"file": "~/.bashrc"}}
```

The default interpreter is `/bin/bash`. For a Zsh startup file:

```json
{"bash_setup": {"file": "~/.zshrc", "shell": "zsh"}}
```

1. Each worker reads the setting at startup, even for existing sessions.
   `~/` expands from `HOME`; relative paths start at the config root.
2. Before each call, a non-interactive shell sources the file from its own directory.
3. Bash runs the tool command with the resulting exports and unsets.
   Bash functions need `export -f name`. Aliases, local variables, Zsh functions
   and directory changes stay in the setup shell.

Orchid discards setup output. A missing file, nonzero return or early `exit`
stops the call. If your rc file skips non-interactive shells or launches a UI,
use a small script instead:

```bash
export PATH="$HOME/.local/bin:$PATH"
```

Use a trusted file. The model can read exported values and include them in session history.

## env.bash

Without `bash_setup`, Orchid sets `BASH_ENV` to the config root's `env.bash`
if present. Bash reads it directly, so it can define functions. Nested Bash scripts
also read it. Keep it quiet and safe to run repeatedly.

With `bash_setup`, tool commands and their children skip `env.bash`.
Bash hooks still use it.

## Upgrading from the Bash sandbox

Remove `bash_read_only` from `config.json` before upgrading. Orchid rejects
unknown settings. Review Bash-enabled agents, including existing session
snapshots: their commands now have the worker's normal read and write access.

## Related

- [Session workspaces](workspace.md)
- [Session hooks](../hooks.md)
