# Configuration

A configuration root (default `~/.config/orchid`, or `--config DIR`) holds:

```text
config.json              global log_level, hooks and optional bash_setup
agents/<name>.json       one file per agent
prompts/<name>.md        system prompts (.txt also accepted)
connections/<name>.json  LLM endpoints
auth/tokens/<name>.json  Codex OAuth tokens (written by `orchid auth login <name>`)
ca-bundle.pem            optional extra CA certificates for HTTPS
env.bash                 optional startup file for Bash hooks and commands
sessions/<id>/           runtime state, one directory per session
```

For `ca-bundle.pem`, `ORCHID_CA_BUNDLE`, and proxy settings, see
[Corporate networks](providers.md#corporate-networks-ca-bundles-and-proxies).

## Agents

```json
{
  "prompt": "worker",
  "connection": "codex",
  "workspace": ["~/.config/scribble/"],
  "tools": ["bash", "fs_read", "fs_edit"],
  "max_tokens": 120000,
  "auto_compact": true,
  "hooks": {"on-tool-call": [{"run": "bash \"$ORCHID_CONFIG/hooks/guard.sh\"", "timeout": 10}]}
}
```

- `prompt` (required): name in `prompts/`.
- `connection`: name in `connections/`, or the built-in `echo`.
- `workspace` gives `fs_read` and `fs_edit` access to extra directories.
  Omit it or use `[]` for just the working directory.
- `tools` lists the tools the model is offered and allowed to run
  (`bash`, `fs_read`, `fs_edit`).
- `max_tokens` sets the input-token cap checked before each request. Omit it
  or set it to a negative number to disable the cap. If the system prompt
  matches the one used for the provider's last input count, Orchid adds an
  estimate for new messages and tool results to that count. Otherwise it
  estimates the current prompt and full message history. This includes older
  sessions where the previous prompt is unknown. Orchid estimates one token
  per four bytes, so the provider's actual count may differ. Cumulative usage
  never counts toward the cap.
- `auto_compact` defaults to `false`. If the next input exceeds `max_tokens`,
  the worker terminates the turn unless compaction is enabled. An input at
  the limit still fits. An uncapped agent never compacts. A zero cap and
  the `echo` connection leave compaction disabled.
- `hooks`: run for this agent's sessions after the global hooks in `config.json`.
  See [Hooks](hooks.md).

`orchid create --agent worker` copies the agent into the session (`metadata.json`
field `agent`, prompt text in `prompt.md`); editing an agent later affects new
sessions only. Override the connection per session with
`orchid create --agent worker --connection codex-sol`. Re-copy an agent into an
existing session with `orchid session <id> --agent <name>`. A running worker
keeps its current agent and prompt, including for queued messages. The next
worker picks up the change. To raise one session's limit, edit
`agent.max_tokens` in its `metadata.json`.

### Workspace

Pass `--working-dir .` to work in the current project. Without
`--working-dir`, the session works in the config root, which may contain
credentials, hooks and other sessions. Check the resulting paths before
starting a worker.

```bash
ID=$(orchid create --agent worker --working-dir . | jq -r .id)
orchid get "$ID" | jq '.metadata.agent.workspace'
```

Orchid expands `~` and `~/` using `HOME`. Relative paths in an agent file
start at the config root. Orchid resolves links, removes duplicate paths
and includes the working directory once. A missing directory, a file or an
empty path in the array makes the agent invalid. Run `orchid agent` to see
the reason.

The paths in `metadata.agent.workspace` give file tools access to each
directory and its descendants. File tools resolve relative paths from
the working directory and check where links point. `set --working-dir`
replaces the automatically added path. Directories explicitly configured
by the agent remain in the snapshot. `orchid session "$ID" --agent worker`
refreshes the configured directories and keeps the current working directory.

**Bash runs with the worker's permissions.** Its working directory sets
where commands start. Shell commands and their children can read and write
elsewhere and use credentials available to the worker. Omit `bash` from
the agent's `tools` to limit file access to the [structured file tools](../feat/session-children-and-workspaces/where-tools-can-operate.md).

### Auto-compaction

With the example above, a pending input of 120,001 tokens triggers one
compaction attempt. Orchid keeps unanswered user messages and the latest
tool exchange of the active turn intact. It aims to keep about a quarter
of the limit in recent messages. The same model gets a separate request
to summarise the older work, without tools or connection `params`.
That call takes time and counts towards cumulative usage.

Both the summary request and the next reply must fit the input cap.
If no safe split fits or the summary fails validation, the turn terminates
with the original history intact. On success Orchid [archives the old
transcript](cli.md#session-history), then checks newly queued messages
before requesting a reply. If they put it over the cap again, the turn
terminates with those messages saved. A later `send` can resume the session.

## Connections

```json
{"interface": "openai", "base_url": "http://localhost:1234", "model": "qwen3", "api_key": "env.LMSTUDIO_KEY"}
```

- `interface`: `openai` (alias `local`) for OpenAI-compatible chat completions,
  or `codex` (alias `openai-codex`) for the Codex Responses API.
- `api_key`: `env.NAME` or `file.PATH` (never a literal key); `auth`: an OAuth
  token name for Codex.
- `headers` (values may be `env.NAME`) and `params` (merged into each request body).

## Shell setup

The Bash tool starts a fresh `/bin/bash -c` in the session's working
directory for each command. Both the setup shell and the command start
from an allowlist, not the worker's full environment.

- Host: `HOME`, `USER`, `LOGNAME`, `PATH`, `TZ` if set, and `LANG` (defaults
  to `en_US.UTF-8`). `SHELL` is `/bin/bash`; Bash sets `PWD`.
- Session: `ORCHID_BIN`, `ORCHID_CONFIG`, `ORCHID_SESSION_ID`,
  `ORCHID_PARENT_SESSION_ID` for children, and `ORCHID_MODEL`.
- `TMPDIR` points to `/tmp/orchid-<uid>/<session-id>/`. Each Bash-enabled worker
  creates or reuses it. Both directories below `/tmp` must be owned by the
  worker user with mode `0700`. Cleanup depends on the OS; keep durable
  work elsewhere.
- `WORKSPACE` lists file-tool roots separated by spaces, including the
  canonical session temp path. Paths may contain spaces; don't parse it for access
  checks. Bash itself runs with the worker's filesystem permissions.

### Global startup file

To load a file for every agent with Bash enabled, add `bash_setup` to
`~/.config/orchid/config.json` or the root selected with `--config`.

```json
{"bash_setup": {"file": "~/.bashrc"}}
```

The default interpreter for the startup file is `/bin/bash`. For a file
written in Zsh, select `/bin/zsh` with the `shell` setting.

```json
{"bash_setup": {"file": "~/.zshrc", "shell": "zsh"}}
```

Orchid expands `~/` using `HOME` and resolves relative paths from the
config root. Each worker reads the setting at startup, including for
existing sessions. Before each Bash call, a non-interactive shell sources
the file from its own directory. The tool command runs in Bash with the
resulting exports and unsets. Bash functions need `export -f name`.
Aliases, local variables, Zsh functions and directory changes stay in
the setup shell.

Orchid discards setup output. A missing file, a nonzero return or an early
`exit` stops the tool call. If your usual rc file skips non-interactive
shells or launches a terminal UI, point `file` at a small script with the
exports you need. For example, put this in a Bash startup file to search
your own tools first.

```bash
export PATH="$HOME/.local/bin:$PATH"
```

Use a trusted file. The model can read exported values and include them
in session history.

### env.bash

Without `bash_setup`, Orchid sets `BASH_ENV` to `env.bash` in the config
root when that file exists. Bash reads it in the command shell, so it can
define functions directly. Keep it quiet and safe to run multiple times.
Nested Bash scripts also read it.

An explicit `bash_setup` takes precedence for tool commands. Orchid skips
`env.bash` for those commands and their children to avoid loading the
startup file twice. Bash hooks continue to use `env.bash` independently.

### Upgrading from the Bash sandbox

Remove `bash_read_only` from `config.json` before starting the new version.
Orchid rejects unknown settings. Review agents with `bash` enabled, including
existing session snapshots, since their commands now have the worker's
normal read and write access.

## Upgrading from policies

Older versions used `policies/` plus `agents/<name>.json` = `{"policy", "prompt"}`.
The migration script (`plan/simplify/migrate.py`, kept outside the repository) converts agents and session metadata in place
(additive and reversible with `--reverse`); back up the configuration root first
and stop all running sessions.
