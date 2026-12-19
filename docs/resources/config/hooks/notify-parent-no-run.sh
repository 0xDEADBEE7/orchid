#!/bin/sh
# Add context and let the parent's on-event hook react without starting a turn.
exec "$(dirname "$0")/notify-parent.sh" --no-run
