#!/bin/sh
# Report a finished turn to the session that created this one.
set -eu
input=$(cat)
# Failure and termination events also cover stop and dead-worker recovery.
# In passive mode report those events once, skipping the worker's end hook.
parent=$(printf '%s' "$input" | jq -r --arg mode "${1-}" '
  select($mode != "--no-run"
    or (.event.name == "on-event" and (.event.event_type == "failure" or .event.event_type == "termination"))
    or (.event.name == "on-turn-end" and .event.event_type == "message"))
  | .session.metadata | select(.parent_version != null) | .parent // empty')
[ -n "$parent" ] || exit 0
case "$parent" in .|..|*/*|*\\*|-*) exit 1 ;; esac
dir="$ORCHID_CONFIG/sessions/$parent"
[ ! -L "$dir" ] && [ -f "$dir/metadata.json" ] || exit 0
note=$(printf '%s' "$input" | jq -r '.session.metadata as $m
  | "<subagent id=\"\($m.id)\" status=\"\($m.status)\">\(.event.content // .event.message // .event.reason // "")</subagent>"')
"${ORCHID_BIN:-orchid}" send "$@" --id "$parent" -- "$note" >/dev/null
