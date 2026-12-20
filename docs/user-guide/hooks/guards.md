# Blocking actions with hooks

The agent's `tools` list determines which tools the model sees. An `on-tool-call`
hook can block an individual call by exiting 2.

## Check file arguments

This checks literal prefixes only. Use the [workspace](../configuration/workspace.md)
to restrict resolved paths.

```bash
#!/bin/bash
trap 'echo "guard failed" >&2; exit 2' ERR
jq -e 'all(.event.calls[] | select(.name | startswith("fs_")) |
  (.input.path // .input.paths[]?); startswith("src/"))' >/dev/null || {
  echo 'Expected paths under src/' >&2
  exit 2
}
```

## Reject two Bash command patterns

String checks cannot restrict what a shell or its subprocesses can do in general.

```bash
#!/bin/bash
trap 'exit 2' ERR
cmd=$(jq -r '.event.calls[] | select(.name == "bash") | .input.cmd' </dev/stdin)
if grep -Eq 'rm -rf|git push --force' <<<"$cmd"; then
  echo "command not allowed: $cmd" >&2; exit 2
fi
```

## Stop after 200 requests

Use `on-event` for this check:

```bash
#!/bin/bash
requests=$(jq '.session.metadata.token_usage.requests' </dev/stdin)
[ "$requests" -lt 200 ] || { echo "request budget exhausted" >&2; exit 2; }
```

## Related

- [Hook input](input.md)
- [Hook exit codes and timeouts](results.md)
