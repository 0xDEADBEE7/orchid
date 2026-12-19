# Contributing to Orchid

Orchid is a headless Rust CLI over a directory of sessions. Keep it easy to
script and small enough to follow a turn from `send` to `await`.

## Keep the change small

- Start with one observable behaviour. Try the existing
  [commands](docs/user-guide/cli.md) and [hooks](docs/user-guide/hooks.md)
  before adding a flag or setting. Preserve the JSON output, error messages
  and exit codes that scripts depend on.
- Prefer the standard library and existing crates. For a new dependency,
  explain what it replaces and check its effect on the release binary.
- Prefer private functions and concrete types. Add a trait when callers
  need interchangeable implementations. Share code when it enforces the
  same rule in multiple places.

## Put each decision in one place

Follow the [architecture](docs/architecture.md). Keep argument handling in
the CLI, turn logic in `src/provider/`, wire formats in `src/client/` and
locking and persistence in the store. Keep network calls outside session locks.

For example, if a turn needs a shorter context, choose the history once in
the provider. Estimate tokens and build the request from the same messages.
Keep ordinary session saves append-only. If the active transcript needs
to change, preserve the original file before replacing it.

## When to split a function

First try removing a branch, returning early or propagating an error with
`?`. Extract a helper when you can name a decision or operation that a
reader can understand and test independently. Split a module when a group
of functions has a distinct responsibility and a small interface.

For example, [`pending_input`](src/provider/usage.rs) estimates the next
request and [`enforce_token_limit`](src/provider/lifecycle.rs) decides
whether it can proceed.
Keep the order of queue delivery, limit checks, saves and dispatch visible
in the caller. Use short comments to explain constraints the types can't express.

Use Topo to find the branches worth reading. Aim for green in source and tests.

| Measure | Green | Yellow | Red |
|---|---:|---:|---:|
| Code lines per function | ≤ 40 | 41–75 | > 75 |
| Cognitive complexity | ≤ 10 | 11–15 | > 15 |

Either measure can trigger a warning. Separately, [Orchid's metrics script](.scripts/metrics.sh)
flags source files at 300 physical lines for review and 400 for refactoring
before adding more code.

```sh
topo score --guide src
topo score src/provider/lifecycle.rs::try_run_with_progress
topo src/provider/lifecycle.rs::try_run_with_progress
topo score --detail src/provider/lifecycle.rs
```

Read the full function. A failed save must stop the next tool call even
though `?` adds no points. Compare total lines and complexity across the
caller and its helpers before and after the split. Avoid pass-through
helpers that only lower a score.

## Verify the change

Add a focused test for the behaviour and the failure most likely to slip
through. Use temporary sessions and the built-in `echo` connection or a
mock client. See [CLI tests](test/cli.rs) and [provider tests](test/unit/provider.rs).

- `make check` checks formatting, denies Clippy warnings and runs tests.
  Run `cargo fetch --locked` once if dependencies aren't cached. Some tests
  start local HTTP servers.
- `make metrics` reports file sizes, line counts (`cloc`) and complexity
  (`topo`). Run `make build` first for a fresh release binary size.

Update the relevant [guide](docs/README.md) when behaviour changes. In the
pull request, show what changed, how you checked it and any trade-offs.
