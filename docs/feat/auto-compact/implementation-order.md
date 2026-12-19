---
tags: [orchid, auto-compact, rust]
state: note
type: knowledge
---

# Auto-compaction implementation order

| Step | Change | First check |
|---|---|---|
| 1 | Define the [compaction event](../../../src/model.rs) and render it in [the provider](../../../src/provider/mod.rs). | Load old and rotated files. Verify real replies remain distinguishable. |
| 2 | Add explicit rotation and interrupted-write recovery to the [store](../../../src/store.rs). Keep ordinary appends in [persist.rs](../../../src/store/persist.rs). | Interrupt rotation at each file operation. Compare original and archived bytes. |
| 3 | Add `auto_compact` to the [agent](../../../src/agent.rs), select history and build the tool-free request. | Capture both clients' requests. Check each against `max_tokens`, including the summary instructions. |
| 4 | Integrate token accounting and rotation into [the turn loop](../../../src/provider/lifecycle.rs). Reset the [worker's hook position](../../../src/provider/command.rs) before draining the queue. | Send a correction during compaction, then restart the worker. |
| 5 | Update the [CLI](../../user-guide/cli.md), [hooks](../../user-guide/hooks.md), [configuration](../../user-guide/configuration.md), [quickstart](../../README.md) and [architecture](../../architecture.md) together. | Verify live following, archive inspection and active-only reads over two rotations. |

Keep selection and validation independent of network calls. Leave wire
formats in the clients. Reuse same-directory staging and the session
lock. The numbered archives are the only new permanent files.

Review the caller and any new helpers together. Keep the order of
saves, queue delivery and requests visible in the turn loop.

```bash
make check
make metrics
topo score --detail src/provider src/store src/store.rs src/model.rs
```

## Related

- [where-compaction-fits-in-a-turn](where-compaction-fits-in-a-turn.md)
- [how-orchid-rotates-the-transcript](how-orchid-rotates-the-transcript.md)
- [rotation-acceptance-tests](rotation-acceptance-tests.md)
- [compaction-acceptance-tests](compaction-acceptance-tests.md)
- [choices-for-review](choices-for-review.md)
- [README](README.md)
