---
tags: [orchid, auto-compact, worker]
state: note
type: knowledge
---

# Where compaction fits in a turn

The worker already drains the queue before requesting a reply. Check for
compaction at that point, including after a complete batch of tools.

```text
Deliver queued messages and estimate the next input
  ├─ No cap or input ≤ max_tokens → request the normal reply
  └─ Input > max_tokens
       ├─ auto_compact off → terminate the turn
       └─ auto_compact on
            ├─ No safe split → terminate the turn
            └─ Request one summary and save its usage
                 ├─ Invalid or still over budget → terminate the turn
                 └─ Fits → rotate transcript and reset hook position
                           deliver newly queued messages
                           recheck the cap
                             ├─ Over → terminate the turn
                             └─ Fits → request the normal reply
```

Save progress before the normal reply request. If the reply calls tools,
run the whole batch and return to the top. A final answer ends the turn.

If a user sends “stop editing fixtures” while the summary is in flight,
store it once and include it in the next request if it fits. The summary
covers only events selected before the call. Delivering the new message
cannot start a second compaction for that pending reply.

The [worker](../../../src/provider/command.rs) tracks how many events have
already fired hooks. Immediately after rotation, replace the in-memory
events and set that position to the new length before any save, queue
drain or failure handling. A summary and copied events fire no hooks.
The next new event must still fire its hook once.

Only a successful rotation changes that position. A storage error stops
dispatch. Neither model request holds the session lock.

## Related

- [when-orchid-compacts](when-orchid-compacts.md)
- [how-orchid-rotates-the-transcript](how-orchid-rotates-the-transcript.md)
- [when-compaction-fails](when-compaction-fails.md)
- [counting-tokens-after-compaction](counting-tokens-after-compaction.md)
- [implementation-order](implementation-order.md)
