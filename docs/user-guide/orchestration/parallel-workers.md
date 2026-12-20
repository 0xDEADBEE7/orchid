# Run child sessions in parallel from Python

```bash
orchid await ID... [--timeout SECONDS]   # default 60
```

`await` returns a `sessions` array with `id`, `status`, `message` (last idle
reply) and `reason` (failure details).

| Exit | Result |
|---|---|
| 0 | All idle |
| 1 | At least one failed, was cancelled or terminated |
| 2 | Timeout |

The example assumes a `worker` agent. Give workers separate working directories
(e.g. Git worktrees) if they can edit files.

```python
import json, subprocess
from concurrent.futures import ThreadPoolExecutor

def orchid(*args):
    out = subprocess.run(["orchid", *args], capture_output=True, text=True)
    return json.loads(out.stdout or out.stderr)

def agent(prompt, agent="worker", schema=None, working_dir=None):
    extra = ["--working-dir", working_dir] if working_dir else []
    sid = orchid("create", "--agent", agent, *extra)["id"]
    if schema:
        prompt += "\nReply with only JSON matching this schema:\n" + json.dumps(schema)
    for attempt in range(2):
        orchid("send", "--id", sid, "--", prompt)
        result = orchid("await", sid, "--timeout", "3600")["sessions"][0]
        if result["status"] != "idle":
            return None
        if not schema:
            return result["message"]
        try:
            return json.loads(result["message"])
        except (TypeError, ValueError):
            prompt = "That was not valid JSON. Reply with only the JSON."
    return None

def parallel(*thunks):
    with ThreadPoolExecutor() as pool:
        return list(pool.map(lambda thunk: thunk(), thunks))

reviews = parallel(*(lambda f=f: agent(f"Review {f} for bugs.") for f in ["a.rs", "b.rs"]))
summary = agent("Summarise these reviews:\n" + "\n".join(filter(None, reviews)))
```

To keep an orchestrator responsive, start `python flow.py > flow.log 2>&1 &`
and have the script finish with `"$ORCHID_BIN" send --id "$ORCHID_SESSION_ID" -- "<result>"`.

## Related

- [Inspecting children](../orchestration.md#inspecting-children)
- [Session workspaces](../configuration/workspace.md)
