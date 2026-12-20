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
[Corporate networks](configuration/network.md).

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
- [Input limits and auto-compaction](configuration/input-limits.md): `max_tokens`, `auto_compact`.
- [Hooks](hooks.md) run after the defaults in `config.json`.

`orchid create --agent worker` copies the agent into the session (`metadata.json`
field `agent`, prompt text in `prompt.md`); editing an agent later affects new
sessions only. Override the connection per session with
`orchid create --agent worker --connection codex-sol`. Re-copy an agent into an
existing session with `orchid session <id> --agent <name>`. A running worker
keeps its current agent and prompt, including for queued messages. The next
worker picks up the change. To raise one session's limit, edit
`agent.max_tokens` in its `metadata.json`.

### Workspace

- [Choose the working directory and file access](configuration/workspace.md)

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

- [Bash tool environment](configuration/bash.md)
- [Global startup file](configuration/bash.md#global-startup-file)
- [When Bash reads env.bash](configuration/bash.md#envbash)
- [Upgrading from the Bash sandbox](configuration/bash.md#upgrading-from-the-bash-sandbox)

## Upgrading from policies

Older versions used `policies/` plus `agents/<name>.json` = `{"policy", "prompt"}`.
The migration script (`plan/simplify/migrate.py`, kept outside the repository) converts agents and session metadata in place
(additive and reversible with `--reverse`); back up the configuration root first
and stop all running sessions.

## Related

- [Starter configuration](../resources/config/README.md)
- [Provider setup](providers.md)
- [CLI reference](cli.md)
