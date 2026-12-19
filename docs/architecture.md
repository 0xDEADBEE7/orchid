# Architecture

Orchid is a CLI over a directory of sessions. There is no daemon.

## Sessions and storage

`sessions/<id>/metadata.json` holds status, worker pid, token usage, the
session's agent and workspace, its parent if any, and a `children` object
keyed by direct child ID. Ordinary saves append
messages, tool calls and results, failures and terminations to the active
transcript in `events.jsonl`. Writers
take an exclusive lock on `.flock`. Readers of a full session take a shared
lock. Writers stage the new prompt and metadata, append events, then publish
metadata last. If a write fails, the store restores the previous prompt and
truncates only the new bytes from the transcript. Session lists can still read
metadata alone. Deleting a session takes the same exclusive lock and rejects busy
sessions. Only session creation makes a new session directory. If the first
save fails, the store cleans up the new files so the caller can retry.

Each child metadata save also updates its local parent's
[registry](feat/session-children-and-workspaces/how-children-update-the-parent.md).
The writer holds the child's lock, waits for the parent's lock, and stages
both metadata files. It publishes the child first and the parent last.
The child's `parent_version` matches the version of its entry in the parent.
A parent worker merges the latest registry into its own saves. Updating a
registry alone leaves the parent transcript and worker status unchanged.
[Hooks](user-guide/hooks.md#reporting-to-a-parent) can send a separate message
after the locks are released.

Workers read the agent and prompt under one shared lock. They release it
before contacting the provider and use the same prompt for requests and
token estimates throughout the worker's lifetime. Tool dispatch uses the
worker's snapshot of [`agent.workspace`](user-guide/configuration.md#workspace).
Orchid checks resolved file paths and applies filesystem rules to Bash and
its descendants. The optional global [`bash_setup`](user-guide/configuration.md#trusted-setup-before-the-sandbox)
runs separately with the worker's permissions. It supplies the environment
for the confined shell and never receives the model's command. Before each
call the launcher grants read and execute access to [programs on the resulting
`PATH` and global `bash_read_only` entries](user-guide/configuration.md#programs-on-path-and-read-only-files).
Hooks run separately as trusted scripts.

## Auto-compaction

If the pending input exceeds `max_tokens` and the agent has `auto_compact`
enabled, the worker [selects whole exchanges](feat/auto-compact/which-messages-stay-verbatim.md)
and asks the same model for one short handover of older work. The summary
request has its own input check and no tools or retries. Completed calls
count towards cumulative usage. The worker keeps the last ordinary reply's
input measurement until it knows whether the transcript changed.

Under the exclusive lock, the store verifies the worker and transcript,
stages the replacement, links the original to `archive-N.jsonl` and renames
the staged file over `events.jsonl`. N starts at zero. If interrupted before
the rename, the next writer removes the unfinished link before appending.
The leading `compaction` event records N, the summary and its usage snapshot.
Readers need only the active file. The worker resets the hook cursor, drains
the queue and estimates the new input in full before continuing.

Library callers persisting a turn can use `provider::try_run_with_progress`
with `Store::save`, `Store::drain` and `Store::rotate` as the three callbacks.
The append-only `run_with_progress` returns `Unsupported` before requesting
a summary if rotation is needed. `provider::run` compacts in memory.

## A turn

`send` stores the user message (after running its hooks) and claims the session
in one locked step, then spawns a detached worker (`orchid __run --id ID`) in
its own process group. The worker loops:

1. deliver queued messages (`queue.jsonl`), check the token cap;
2. request a reply from the connection's client, retrying transient failures
   (network errors, HTTP 408/429/5xx except 501/505, Codex `server_error` /
   `server_is_overloaded`) after 2, 4 and 8 seconds;
3. store any text, then run each tool call: store it, fire `on-event` and the
   `on-tool-call` gate, run the tool (or return the block reason), store the
   result (capped at 50K characters);
4. repeat until a reply has no tool calls.

If a progress save fails, the worker stops before running another tool or
requesting another reply. If it can save the failure, it closes any pending
tool call with an error and fires `on-event` for the newly persisted events.

At the end of a turn the worker atomically either picks up queued messages and
runs another turn, or marks the session idle; then `on-turn-end` fires. Errors
become a `failure` (or `termination`) event with the reason in
`termination_reason`. `await` and `send` reconcile sessions whose worker died.

## Code map

| Path | Role |
|---|---|
| `src/main.rs`, `src/cli_*.rs` | command dispatch and help, session commands, `send`, `await`/`stop`, argument helpers |
| `src/config.rs`, `src/agent.rs`, `src/config/` | settings, agents, connection resolution and discovery in `connection.rs`, `auth` and setup |
| `src/model.rs` | sessions, events, metadata |
| `src/store.rs`, `src/store/` | locking, staged writes, child registry, transcript rotation and recovery, message queue |
| `src/provider/` | turn loop, retries, tool dispatch, worker, history selection in `compact.rs`, token accounting in `usage.rs` |
| `src/client/` | OpenAI-compatible chat and Codex Responses clients, shared error classification, HTTP/TLS setup (`http.rs`: CA bundle) |
| `src/hooks.rs` | hook execution and the exit-2 rule |
| `src/tools.rs` | `bash`, `fs_read`, `fs_edit`, output cap |
| `src/workspace.rs`, `src/workspace/` | workspace roots, file opens and shell filesystem rules |
