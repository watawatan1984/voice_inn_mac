#!/bin/bash
# Draws every window into a picture, to look at them without a screen.
. "$(dirname "$0")/lib.sh"
D=$(mktemp -d "$T/windows.XXXXXX"); W=$(mktemp -d "$T/draw.XXXXXX")
# What Raycast's "Export Quicklinks" writes, to be taken over into the table
cat >"$W/Quicklinks.json" <<'X'
[{"name": "Google検索", "link": "https://www.google.com/search?q={argument}", "iconName": "x"},
 {"name": "日報", "link": "https://example.com"}, {"name": "翻訳", "link": "https://a.example/?t={clipboard}"}]
X
export VOICEIN_SNAPSHOT_IMPORT="$W/Quicklinks.json"
export XDG_CONFIG_HOME="$W" XDG_STATE_HOME="$W" XDG_DATA_HOME="$W" VOICEIN_SNAPSHOT_DIR="$D"
cargo build -p voice-in --features snapshot || exit 1
target/debug/voice-in & APP_PID=$!
for _ in $(seq 60); do kill -0 $APP_PID 2>/dev/null || break; sleep 0.5; done
kill $APP_PID 2>/dev/null
ls "$D"; mv "$D"/*.txt "$W" 2>/dev/null
check "all 17 are there" '[ $(ls "$D" | wc -l) = 17 ]'
cat "$W/import.txt"
check "quicklinks are taken over, except what is there already or only Raycast can fill" 'grep -q "^1件を表に" "$W/import.txt" && grep -q "ある1件は" "$W/import.txt" && grep -q "入れていないもの: 翻訳" "$W/import.txt" && grep -q "search?q={argument}" "$W/import.txt"'
for f in "$D"/*.png; do show "$f"; done
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
