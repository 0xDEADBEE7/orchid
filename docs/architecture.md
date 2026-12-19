# Architecture

Orchid is a CLI over a directory of sessions. There is no daemon.

## Sessions and storage

`sessions/<id>/metadata.json` holds status, worker pid, token usage, the
session's own copy of its agent (`agent`: connection, tools, max_tokens, hooks)
and its parent, if any. `events.jsonl` is the append-only transcript: user and
assistant messages, tool calls and results, failures and terminations. Writers
take an exclusive lock on `.flock`. Readers of a full session take a shared
lock. Writers stage the new prompt and metadata, append events, then publish
metadata last. If a write fails, the store restores the previous prompt and
truncates only the new bytes from the transcript. Session lists can still read
metadata alone. Archiving takes the same exclusive lock and rejects busy
sessions. Only session creation makes a new session directory. If the first
save fails, the store cleans up the new files so the caller can retry.

Workers read the agent and prompt under one shared lock. They release it
before contacting the provider and use the same prompt for requests and
token estimates throughout the worker's lifetime.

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
| `src/store.rs`, `src/store/` | session locking, staged writes in `persist.rs` and the message queue |
| `src/provider/` | the turn loop, retries, tool dispatch, the worker |
| `src/client/` | OpenAI-compatible chat and Codex Responses clients, shared error classification, HTTP/TLS setup (`http.rs`: CA bundle) |
| `src/hooks.rs` | hook execution and the exit-2 rule |
| `src/tools.rs` | `bash`, `fs_read`, `fs_edit`, output cap |
