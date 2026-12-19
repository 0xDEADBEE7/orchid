# Configuration

A configuration root (default `~/.config/orchid`, or `--config DIR`) holds:

```text
config.json              {"log_level": "info", "hooks": {...}}   hooks here run for every agent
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

The `bash` tool runs each command in a new `/bin/bash -c`, which reads no rc file,
so the agent's commands don't get what your `~/.bashrc` sets up. Put that in
`env.bash` in the root, and orchid sets `BASH_ENV` to it for tool commands and
hooks. bash then runs it before each tool command and each bash hook, and at
the start of any bash script they start. A hook needs `#!/bin/bash` or
`#!/usr/bin/env bash`: bash run as `sh` ignores `BASH_ENV`. orchid looks for
the file each time, so a change applies from the next command, in running
sessions too.

```bash
# env.bash: run before every agent command.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) export PATH="$HOME/.local/bin:$PATH" ;;
esac
export LANG=en_US.UTF-8
```

- Keep it quiet. Whatever it prints lands in the tool result the model sees.
- Keep it quick: it runs before every command.
- Write for the system Bash. macOS's own is 3.2,
  with no associative arrays or `${x,,}`.
- Make it safe to run twice. A script the agent runs runs it again, so add to
  `PATH` only what isn't there, as above.
- Orchid allows the shell to read `env.bash` itself. Any extra files it
  sources and commands added to `PATH` still need to be accessible.
  Put shared settings in `env.bash` and have `~/.bashrc` source it.
- The model can see everything it exports, by running `env`, and that can end
  up in the session's events. Only export secrets the agent needs.

## Upgrading from policies

Older versions used `policies/` plus `agents/<name>.json` = `{"policy", "prompt"}`.
The migration script (`plan/simplify/migrate.py`, kept outside the repository) converts agents and session metadata in place
(additive and reversible with `--reverse`); back up the configuration root first
and stop all running sessions.
