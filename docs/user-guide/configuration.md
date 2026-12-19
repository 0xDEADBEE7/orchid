# Configuration

A configuration root (default `~/.config/orchid`, or `--config DIR`) holds:

```text
config.json              global log_level, hooks, bash_setup and bash_read_only
agents/<name>.json       one file per agent
prompts/<name>.md        system prompts (.txt also accepted)
connections/<name>.json  LLM endpoints
auth/tokens/<name>.json  Codex OAuth tokens (written by `orchid auth login <name>`)
ca-bundle.pem            optional extra CA certificates for HTTPS
env.bash                 optional shell setup for tool commands and bash hooks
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
  "hooks": {"on-tool-call": [{"script": "hooks/guard.sh", "timeout": 10}]}
}
```

- `prompt` (required): name in `prompts/`.
- `connection`: name in `connections/`, or the built-in `echo`.
- `workspace` lists existing directories to include alongside the session's
  working directory. Omit it or use `[]` for just the working directory.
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

The resulting absolute paths in `metadata.agent.workspace` grant access to
each directory and its descendants. File tools resolve relative paths from
the working directory and check where links point. `set --working-dir`
replaces the automatically added path. Directories explicitly configured
by the agent remain in the snapshot. `orchid session "$ID" --agent worker`
refreshes the configured directories and keeps the current working directory.

The `bash` tool applies filesystem rules to the shell and its subprocesses.
It needs `sandbox-exec` on macOS or Landlock ABI 3 or later on Linux. If
Orchid cannot apply the rules, the command fails. See
[what the tools can access](../feat/session-children-and-workspaces/where-tools-can-operate.md)
for runtime files, nested workers and platform limits.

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

The `bash` tool starts a fresh `/bin/bash -c` for each command. It skips
interactive startup files by default.

### Trusted setup before the sandbox

To source a file for every agent with the Bash tool, add `bash_setup` to the
global `config.json` (default `~/.config/orchid/config.json`).

```json
{"bash_setup": {"file": "~/.bashrc"}}
```

The setup shell defaults to `bash` (`/bin/bash`). To source Zsh syntax with
`/bin/zsh`, use the following setting.

```json
{"bash_setup": {"file": "~/.zshrc", "shell": "zsh"}}
```

Orchid expands `~/` using `HOME` and resolves relative paths from the config
root. Each worker reads the setting at startup, including for existing
sessions. Before each allowed Bash call, a separate non-interactive shell
sources the file from its directory **outside the tool sandbox**. It can
source other files and run setup programs with the worker's permissions.
Hooks and file tools skip this step.

The command still runs in Bash in the session's working directory with the
usual [workspace rules](#workspace). It inherits exports and respects
`unset`. Orchid sets its own session variables and controls `BASH_ENV`.
To make a Bash function available, use `export -f name`. Aliases, local
variables and Zsh functions stay in the setup shell.

If your rc file returns early in non-interactive shells or starts a terminal
UI, point `file` at a small script containing just the exports you need.
Orchid discards setup output. A missing file, a nonzero return or an early
`exit` stops the tool call before the command runs.

**Use trusted files only.** Keep `config.json`, the startup file and anything
it loads outside directories the agent can edit. Use `--working-dir` to keep
the config root out of the workspace. The model can read exported values
and include them in session history.

### Programs on PATH and read-only files

Before each Bash command, Orchid uses the worker's `PATH` with any changes
from `bash_setup`. Bash searches it in order. For example, to prefer Homebrew
Git over Apple's Git on an Apple Silicon Mac, put this in the trusted file.

```bash
export PATH="/opt/homebrew/bin:$PATH"
```

Orchid lets Bash and its children read and run executable files directly
in those directories, including symlink targets. A newly installed program
is available on the next call. This does not expose adjacent data files or
subdirectories. Empty and relative entries and paths inside a writable
workspace use existing access. Changing `PATH` in `env.bash` or in the
command changes lookup order without expanding access.

Some programs also need libraries, configuration or data outside the
[standard runtime paths](../feat/session-children-and-workspaces/where-tools-can-operate.md#bash).
For example, to let Git read your identity, add `bash_read_only` to the
global `config.json`.

```json
{
  "bash_setup": {"file": "~/.bashrc"},
  "bash_read_only": ["~/.gitconfig"]
}
```

Each entry must be an existing file or directory. Orchid resolves links,
expands `~/` using `HOME` and resolves relative paths from the config root.
An invalid entry stops the call before setup. **Every Bash-enabled agent
can read the entire file or directory tree**, including any secrets in it.
Prefer individual files when possible. These settings grant no extra
writes, leave existing workspace access in place and do not affect
`fs_read` or `fs_edit`.

### Bash setup inside the workspace

For setup in the command shell itself, put `env.bash` in the config root.
Orchid sets `BASH_ENV` to this file for tool commands and hooks. The Bash
tool reads it **inside the sandbox**, after any `bash_setup` exports.
Bash hooks and nested Bash scripts also read it when they start. Use
`#!/bin/bash` or `#!/usr/bin/env bash` for a hook that needs this setup.
Bash invoked as `sh` ignores `BASH_ENV`. Orchid checks for the file on each
call, so a change applies from the next command, even in running sessions.

If you select `env.bash` itself as `bash_setup.file`, Orchid sources it
once before the sandbox and skips `BASH_ENV` for the tool and its children.
Bash hooks keep their usual `env.bash` behavior.

```bash
# env.bash runs in the command shell.
export LANG=en_US.UTF-8
project_root() { git rev-parse --show-toplevel; }
```

- Keep it quiet. Whatever it prints lands in the tool result the model sees.
- Keep it quick. It runs before every command.
- Write for the system Bash. macOS's own is 3.2,
  with no associative arrays or `${x,,}`.
- Make it safe to run twice. Nested Bash scripts can read it again.
- Orchid allows the shell to read `env.bash` itself. Any extra files it
  sources must be accessible in the workspace or through a read-only grant.
- The model can see everything it exports, by running `env`, and that can end
  up in the session's events. Only export secrets the agent needs.

## Upgrading from policies

Older versions used `policies/` plus `agents/<name>.json` = `{"policy", "prompt"}`.
The migration script (`plan/simplify/migrate.py`, kept outside the repository) converts agents and session metadata in place
(additive and reversible with `--reverse`); back up the configuration root first
and stop all running sessions.
