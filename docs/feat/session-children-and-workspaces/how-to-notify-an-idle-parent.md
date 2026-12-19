---
tags: [orchid, session-children-and-workspaces, hooks]
state: note
type: knowledge
---

# How to notify an idle parent

The registry updates even with all hooks disabled. To give the parent a
message it can act on, configure the **child's** agent. The
[resource template](../../resources/config/README.md) offers two choices.
Both use the existing `send` command and require `jq`.

| Child agent | Idle parent | Busy parent |
|---|---|---|
| [default](../../resources/config/agents/default.json) | Starts a turn with the report. | Queues a message requesting a turn. |
| [sub-agent](../../resources/config/agents/sub-agent.json) | Records the report and stays idle. | Queues the report as context. It does not request another turn. |

For `sub-agent`, the [notification script](../../resources/config/hooks/notify-parent-no-run.sh)
calls the shared script with `--no-run`. It reports a successful reply on
`on-turn-end` and a failure or termination on `on-event`. This covers
cancellation and dead-worker recovery and avoids reporting the same worker
error again at turn end. Ordinary tool progress updates the registry
without sending messages.

The parent's `on-event` hooks see the incoming user message before
storage and can inspect `.session.metadata.children`. The parent can
block that message using the usual exit code 2. A blocked or failed
notification leaves the registry intact.

## Try it locally

From the repository root, run this in a shell with `orchid` and `jq`
on `PATH`. The temporary config uses the built-in `echo` connection.
The subshell keeps your existing Orchid settings unchanged.

```bash
(
  set -eu
  export ORCHID_CONFIG="$(mktemp -d)"
  unset ORCHID_SESSION_ID
  cp -R docs/resources/config/. "$ORCHID_CONFIG/"
  echo "Trial files in $ORCHID_CONFIG"
  parent=$(orchid create --working-dir . --connection echo | jq -r .id)
  child=$(orchid create --parent "$parent" --working-dir . \
    --agent sub-agent --connection echo | jq -r .id)
  orchid send --id "$child" -- "Checked the build."
  orchid await "$child" --timeout 10
  for attempt in {1..50}; do
    orchid get "$parent" | jq -e '.events | length > 0' >/dev/null && break
    sleep 0.1
  done
  orchid get "$parent" | jq '{status: .metadata.status,
    children: .metadata.children, report: .events[-1].content}'
)
```

The parent should be `idle` with the child listed and one report saying
“Checked the build.” The loop waits for the report because `await` can see
an idle child before the end hook finishes. If the report is missing, check
the child's `logs.jsonl` for hook errors.

## Upgrading the template

Remove the old global `hooks/notify-parent.sh` entry from `config.json`
when moving it to `agents/default.json`. Keep any unrelated global hooks.
Copy both executable scripts and the `sub-agent` agent definition. A
global notification hook would still run first and could wake the parent.
Reapply an agent with `orchid session "$CHILD" --agent sub-agent` to
refresh an existing child's agent, including its connection and workspace.

## Related

- [Hooks](../../user-guide/hooks.md)
- [What the parent records](what-the-parent-records.md)
- [Feature index](README.md)
