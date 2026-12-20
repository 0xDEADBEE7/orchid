# Hooks

Hooks are trusted Bash commands that run on session events. They can block a
tool call or add context. Orchid applies [workspace rules](configuration.md#workspace)
to `fs_read` and `fs_edit`. Hooks and Bash commands run with the worker's
permissions.

```json
{"hooks": {"on-tool-call": [{"run": "bash \"$ORCHID_CONFIG/hooks/guard.sh\"", "timeout": 10}]}}
```

`timeout` limits each run to a number of seconds (default 30). It does not
limit how often the hook runs.

`create` copies hooks into `metadata.agent.hooks`, with `config.json` defaults
first, then `agents/<name>.json` hooks for each event. Only the session copy
runs. Inspect it with `orchid get "$ID" | jq '.metadata.agent.hooks // {}'`.

Changing either source does not update existing sessions. Reapplying an agent
with `orchid session "$ID" --agent NAME` replaces the entire agent and prompt,
including any session-specific hook edits. Older sessions without copied
defaults no longer run those defaults automatically.

## Environment variables

Orchid stores `run` verbatim. Bash expands variables each time the hook runs.
Quote each expansion to keep it a single argument, even in paths with spaces.

```json
{"run":"python3 \"$ORCHID_CONFIG/hooks/report.py\" \"$ORCHID_SESSION_ID\" \"$ORCHID_HOOK_EVENT\""}
```

Hook commands appear in session metadata and every hook's input. Keep secrets
out of `run`: export them in the environment and read them inside the script
(e.g. `os.environ["REPORT_TOKEN"]` in Python).

## Conditions

Operators compare dot paths relative to `session.metadata`. All comparisons
must match. Missing paths never match, even with `neq`. No conditions means
always run. Use zero-based array indexes, e.g. `subscription.windows.0.remaining_percent`.

- `eq`, `neq`: JSON equality and inequality, without string coercion.
- `gt`, `gte`, `lt`, `lte`: numeric comparisons only.

```json
{"run":"python3 \"$ORCHID_CONFIG/hooks/codex-usage.py\" || exit 1","timeout":6,"eq":{"subscription.auth":"openai-codex"}}
```

`|| exit 1` keeps failures visible in the logs without letting Python's
exit 2 block a message (for example, if the script is missing).

Orchid skips the script unless the connection names that auth profile and
`auth/tokens/<auth>.json` exists. No usage cache is required.

At turn start and after turn-end hooks, `metadata.subscription` records `auth`
plus `provider`, `checked_at` and `windows` from `usage/<auth>.json` when
available. The script owns fetching and throttling; Orchid only reads local files.

## Events

| Event | When |
|---|---|
| `on-event` | Before a user message is stored. After storing an assistant message, tool call, tool result, failure or termination. |
| `on-tool-call` | After a tool call is stored, before the tool runs. |
| `on-turn-end` | After a worker finishes a turn, whether it succeeded or failed. |

Filter `on-event` by `.event.event_type` (`message`, `tool_call`, `tool_result`,
`failure`, `termination`), e.g. `jq -e '.event.event_type == "failure"'`.

[Auto-compaction](configuration.md#auto-compaction) replaces the active
history. The next hook sees the leading `compaction` event and retained
events in `.session.events`. Rotation fires no hooks for those records and
adds no extra `on-turn-end`. Use `event_id` when tracking events across turns.

## Input

Each hook gets one JSON object on stdin. This abbreviated example shows
what a child hook can inspect at the end of a turn.

```json
{
  "version": 1,
  "event": {
    "name": "on-turn-end",
    "event_type": "message",
    "role": "assistant",
    "content": "Checked the build."
  },
  "session": {
    "metadata": {
      "id": "child-id",
      "status": "idle",
      "parent": "parent-id",
      "parent_version": 7,
      "children": {},
      "agent": {"workspace": ["/work/app"]}
    }
  }
}
```

`event` includes `name` and `event_type`. The full `session` includes its
events. For incoming user messages it previews the pending message.
The envelope's `version` describes the hook format. The child's
`parent_version` counts updates to its parent's registry.

Hooks receive `ORCHID_CONFIG`, `ORCHID_SESSION_ID`,
`ORCHID_HOOK_EVENT`, `ORCHID_HOOK_DEPTH`, and `BASH_ENV` when the root has an
`env.bash`, which a Bash hook runs first. The global
[`bash_setup`](configuration.md#global-startup-file) setting only
affects the Bash tool. Orchid executes `run` with `bash -c` in the session's
working directory (the config root if none). Relative paths start there.
Use `"$ORCHID_CONFIG/hooks/..."` for scripts under the config root.

## Results

- Exit 0: continue.
- Exit 2: **block**, with stderr as the reason.
  - `on-tool-call` (or `on-event` for a tool call): the tool does not run; the
    model receives `{"error": "blocked by hook: <reason>"}` and can adjust.
  - `on-event` for a new user message: the message is not stored and `send`
    fails with the reason.
  - `on-event` for anything else during a turn: the turn stops and the session
    is terminated with the reason.
  - `on-turn-end`: no effect (the turn is over).
- Orchid logs other failures and timeouts in
  `sessions/<id>/logs.jsonl` and continues. A crashing
  guard therefore allows the action, so make guards map their own errors to
  exit 2 (`trap 'exit 2' ERR` in bash).

Each hook runs synchronously in its own process group. If a hook times out or
`orchid stop` cancels the worker, Orchid stops the active hook, its descendants
in that group and any nested hooks it started through the CLI. A nested hook
with a shorter timeout can still time out on its own. A hook that exits
normally can leave background work running with `long-task >/dev/null 2>&1 &`.

A hook may call the CLI, e.g. `orchid send --no-run --id "$ORCHID_SESSION_ID" "context"`.
While a turn is running, sends are queued and delivered before the next model
request; a `--no-run` message is delivered as context and never starts another
turn by itself. Nested hooks stop at depth 8.

## Reporting to a parent

The store updates the parent's `metadata.children` automatically. Use a
hook when the parent should also receive a message. The
[resource template](../resources/config/README.md) includes two choices.
Both scripts require `jq`.

| Child agent | Hook | Effect on an idle parent |
|---|---|---|
| `default` | `hooks/notify-parent.sh` on `on-turn-end` | Sends the result and starts a turn. |
| `sub-agent` | `hooks/notify-parent-no-run.sh` on `on-event` and `on-turn-end` | Sends the result with `--no-run`. The parent's `on-event` hooks can react while it stays idle. |

The second script reports successes at turn end and errors on the
`failure` or `termination` event. This also covers `stop` and dead-worker
recovery. Intermediate tool results stay in the child session. A parent
hook can inspect `.session.metadata.children` in its input.

When upgrading from a template with a global `notify-parent.sh`, remove
that global entry before enabling the per-agent scripts. Global hooks
would otherwise still start the parent and could send a duplicate report.
See [how to notify an idle parent](../feat/session-children-and-workspaces/how-to-notify-an-idle-parent.md).

## Policy examples

This example filters argument strings beginning with `src/`. Use the
[workspace](configuration.md#workspace) for checks on resolved paths.

```bash
#!/bin/bash
trap 'echo "guard failed" >&2; exit 2' ERR
input=$(cat)
paths=$(jq -r '.event.calls[] | select(.name | startswith("fs_")) | .input.path // .input.paths[]?' <<<"$input")
for path in $paths; do
  case "$path" in src/*) ;; *) echo "file access outside src/: $path" >&2; exit 2 ;; esac
done
```

This example blocks two literal command patterns. A string check cannot
restrict what a shell or its subprocesses can do in general.

```bash
#!/bin/bash
trap 'exit 2' ERR
cmd=$(jq -r '.event.calls[] | select(.name == "bash") | .input.cmd' </dev/stdin)
if grep -Eq 'rm -rf|git push --force' <<<"$cmd"; then
  echo "command not allowed: $cmd" >&2; exit 2
fi
```

Stop a session once it has made 200 requests (on `on-event`):

```bash
#!/bin/bash
requests=$(jq '.session.metadata.token_usage.requests' </dev/stdin)
[ "$requests" -lt 200 ] || { echo "request budget exhausted" >&2; exit 2; }
```

Tools a model may *use* are still listed in the agent's `tools`: hooks decide
whether a particular call may run, not which tools the model is offered.
