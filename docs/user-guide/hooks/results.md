# Hook exit codes and timeouts

Exit `0` to continue or `2` to block. Write the reason to stderr.

| Hook exiting 2 | Result |
|---|---|
| `on-tool-call` or `on-event` for a tool call | Skip the tool. The model receives `{"error":"blocked by hook: <reason>"}`. |
| `on-event` for an incoming user message | Reject the message without storing it. `send` returns the reason. |
| Other `on-event` during a turn | Terminate the session with the reason. |
| `on-turn-end` | No effect. The turn already ended. |

**Other failures and timeouts allow the action.** Orchid logs them in
`sessions/<id>/logs.jsonl`. Map guard errors to exit 2, e.g. `trap 'exit 2' ERR` in Bash.

## Cancellation

Each hook runs synchronously in its own process group. On timeout or
`orchid stop`, Orchid stops the hook, descendants in that group and nested
hooks started through the CLI. A nested hook can time out sooner.
A normal exit can leave background work running: `long-task >/dev/null 2>&1 &`.

## Calling Orchid from a hook

```bash
orchid send --no-run --id "$ORCHID_SESSION_ID" "context"
```

During a turn, Orchid queues messages until the next model request.
`--no-run` adds context without starting another turn. Nested hooks stop at depth 8.

## Related

- [Hook events](../hooks.md#events)
- [Policy examples](guards.md)
