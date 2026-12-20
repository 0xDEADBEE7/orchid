# Hooks

Hooks are trusted Bash commands that run on session events. They can block a
tool call or add context. Orchid applies [workspace rules](configuration/workspace.md)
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

[Auto-compaction](configuration/input-limits.md) replaces the active
history. The next hook sees the leading `compaction` event and retained
events in `.session.events`. Rotation fires no hooks for those records and
adds no extra `on-turn-end`. Use `event_id` when tracking events across turns.

## Hook scripts

- [JSON input and environment variables](hooks/input.md)
- [Exit codes, timeouts and cancellation](hooks/results.md)
- [Policy examples](hooks/guards.md)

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

## Related

- [Agent settings](configuration.md#agents)
- [Running child sessions](orchestration.md)
