#!/bin/bash
# Draws every window into a picture, to look at them without a screen.
. "$(dirname "$0")/lib.sh"
D=$(mktemp -d "$T/windows.XXXXXX"); W=$(mktemp -d "$T/draw.XXXXXX")
export XDG_CONFIG_HOME="$W" XDG_STATE_HOME="$W" XDG_DATA_HOME="$W" VOICEIN_SNAPSHOT_DIR="$D"
cargo build -p voice-in --features snapshot || exit 1
target/debug/voice-in & APP_PID=$!
for _ in $(seq 60); do kill -0 $APP_PID 2>/dev/null || break; sleep 0.5; done
kill $APP_PID 2>/dev/null
ls "$D"
check "all 15 are there" '[ $(ls "$D" | wc -l) = 15 ]'
for f in "$D"/*.png; do show "$f"; done
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
