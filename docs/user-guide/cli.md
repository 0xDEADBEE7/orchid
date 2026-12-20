# CLI reference

Every command prints one JSON object on stdout. Errors print
`{"error":"command_failed","message":"…"}` on stderr and exit 1. `--config DIR`
(or `ORCHID_CONFIG`) selects the configuration root, default `~/.config/orchid`.

`orchid COMMAND --help` (or `-h`, or `orchid help COMMAND`) prints that
command's usage and does nothing else; `orchid help` lists all commands. The
flag counts anywhere before a `--`, after which it is ordinary data, so
`orchid send --id ID -- --help` sends the text `--help`. It also counts as a
flag's value: write `--label=-h` for a label of `-h`.

| Command | Does | Prints |
|---|---|---|
| `create [--agent A] [--connection C] [--label L] [--working-dir D] [--parent ID]` | New session from agent `A` (default `default`); `--parent` must be an existing session | `{id, status, agent}` |
| `send --id ID [--no-run] [--] MESSAGE` | Stores the message and starts a worker; queues it if a worker is running | `{id, status: "running", pid}`, `{…, status: "queued", event_id}`, or with `--no-run` `{id, status, no_run}` |
| `await ID… [--timeout S]` | Waits (default 60s) until no session is running | `{sessions: [{id, status, message, reason}]}`; exit 0 all idle, 1 any failed/cancelled/terminated, 2 timeout |
| `get ID [--last-message]` | Reads a session (never waits or changes it) | the session, or `{id, last_message}` |
| `list [--limit N] [--cursor TOKEN]` or `list --all` | [Browse sessions](session-browser.md), most recent first (default 100) | `{sessions: [{id, label, updated_at, status}], cursor}` |
| `labels` | All unarchived sessions for [client-side fuzzy search](session-browser.md#fuzzy-search) | `{sessions: [{id, label}]}` |
| `set ID [--label L] [--working-dir D]` | Edits metadata | `{id, updated}` |
| `session ID --agent A` | Re-copies an agent (and its prompt) into a session | `{id, agent, updated}` |
| `stop ID` (alias `kill`) | Ends the worker and its tool commands; marks the session `cancelled` | `{id, status}` |
| `delete ID` | Moves an inactive session to `archive/` | `{id, archived}` |
| `agent` | Lists agents and whether they resolve | `{agents: [{name, prompt, connection, valid, error?}]}` |
| `auth list\|add\|test\|login …` | Connections and logins, see [Providers](providers.md) | |
| `help [COMMAND]` | Global help, or one command's | `{ok, help}` |
| `--version` | Version and Codex compatibility | text |

Notes:

- `send` rejects unknown flags before `--`. Put messages starting with `-`
  after `--`. For example, `orchid send --id ID -- --no-run` sends the literal
  message `--no-run` and starts a worker.
- Supply each value-taking option on session commands only once, either as
  `--name VALUE` or `--name=VALUE`. Use the second form for values starting
  with `--`. An empty label is valid. Supply `--config` at most once.
- `await` requires at least one session ID. Its timeout is a finite,
  nonnegative number of seconds. Fractions are allowed and zero polls once.
- `delete` refuses an active session. Wait for it to finish or run
  `orchid stop ID` first.
- `--parent ID` must name an existing, unarchived session in the same
  configuration root. Otherwise `create` fails and creates nothing. Without
  this flag, `create` records `$ORCHID_SESSION_ID` if set. Only a parent in
  this root receives [child updates](orchestration.md#inspecting-children).
  Archiving a child removes it from its parent's `metadata.children`.
- `--working-dir` must resolve to an existing directory. It defaults to
  the config root. Use `--working-dir .` for the directory you are in.
  Bash and hooks start there, and file tools resolve relative paths there.
  Orchid adds it to [`metadata.agent.workspace`](configuration/workspace.md).
  `set ID --working-dir D` replaces the automatic grant and preserves any
  directories the agent explicitly included.
- Statuses: `idle`, `running`, `failed` (the provider kept failing, or setup
  was wrong — see `termination_reason`), `terminated` (token cap exceeded or a
  hook blocked), `cancelled` (stopped). Any finished status accepts another `send`.
- Each session directory `sessions/<id>/` holds `metadata.json`, `events.jsonl`,
  `prompt.md`, `logs.jsonl`, `worker.stderr.log` and, while messages wait,
  `queue.jsonl`.

Typical loop:

```bash
ID=$(orchid create --agent worker --working-dir . | jq -r .id)
orchid send --id "$ID" -- "Fix the failing test and report what changed."
orchid await "$ID" --timeout 900 | jq -r '.sessions[0].message'
orchid send --id "$ID" -- "Now add a regression test."
```

## Session history

`orchid get "$ID"` reads the active `events.jsonl`. After
[auto-compaction](configuration/input-limits.md) the file begins with a
`compaction` event containing `summary` and `archive_number`, followed by
the retained events. `--last-message` returns the latest actual assistant
message in that file, or `null` if none remains.

Each rotation preserves the complete previous file in the same directory
as `archive-0.jsonl`, `archive-1.jsonl` and so on. Snapshots overlap.
Use `event_id` to recognise repeats. Follow the active filename with
`tail -F` across rotations. For an audit, inspect the files directly.
See [how to inspect a compaction](../feat/auto-compact/how-to-inspect-a-compaction.md).

## Related

- [Agent settings](configuration.md#agents)
- [Running child sessions](orchestration.md)
- [Orchid guides](../README.md#guides)
