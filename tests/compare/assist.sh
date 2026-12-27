#!/bin/bash
# What assist mode costs: the last version without it (before), this one with it
# switched off as delivered (off), and switched on (on). Same machine, same test
# server. Writes numbers, judges nothing.
. "$(dirname "$0")/../mac/lib.sh"
BEFORE=ea44611
median() { sort -n | awk '{v[NR]=$1} END {print v[int((NR+1)/2)]}'; }
build_probe; audio_loopback; start_mock
grant_all
sw_vers -productVersion; sysctl -n machdep.cpu.brand_string hw.memsize
NEW="$APP"; OLD=$(mktemp -d "$T/before.XXXXXX")
git archive $BEFORE | tar x -C "$OLD"
(cd "$OLD" && CARGO_TARGET_DIR="$OLD/target" cargo build --release --locked -p voice-in 2>&1 | tail -1) || exit 1
# The same bundle around the older program
mkdir -p "$OLD/dist"; cp -R "$NEW" "$OLD/dist/Voice In.app"
cp "$OLD/target/release/voice-in" "$OLD/dist/Voice In.app/Contents/MacOS/voice-in"
codesign --force --sign - "$OLD/dist/Voice In.app"
echo "size: before $(stat -f %z "$OLD/dist/Voice In.app/Contents/MacOS/voice-in"), now $(stat -f %z "$NEW/Contents/MacOS/voice-in") bytes"

variant() {
  if [ "$1" = before ]; then APP="$OLD/dist/Voice In.app"; else APP="$NEW"; fi
  local on=false; [ "$1" = on ] && on=true
  mkdir -p "$T/config/voice-in"
  # Context detection off, as in the first table of docs/MEASUREMENTS.md
  echo "{\"context_aware_enabled\": false, \"assist\": {\"enabled\": $on, \"modes\": [
    {\"words\": [\"電卓\"], \"kind\": \"app\", \"path\": \"/System/Applications/Calculator.app\"},
    {\"words\": [\"計測\"], \"kind\": \"script\", \"path\": \"$T/tick.sh\"},
    {\"words\": [\"英訳\"], \"kind\": \"ai\", \"prompt\": \"英語に訳す\"}]}}" >"$T/config/voice-in/settings.json"
}
printf '#!/bin/sh\necho "x" >>"%s/tick"\n' "$T" >"$T/tick.sh"; chmod +x "$T/tick.sh"
launch() {
  AI_PROVIDER=gemini GEMINI_API_KEY=test GOOGLE_GEMINI_BASE_URL=http://127.0.0.1:8765 \
    XDG_CONFIG_HOME="$T/config" XDG_STATE_HOME="$T/state" XDG_DATA_HOME="$T/data" "$APP/Contents/MacOS/voice-in" >/dev/null 2>&1 & PID=$!
}
cpu() { ps -o time= -p "$1" | awk -F'[:.]' '{print ($1*60+$2)*100+$3}'; }
round() { # SECONDS: one recording; adds the time from letting go to the text on the clipboard
  local c a b p; c=$("$P" clip-count)
  "$P" down "${KEY:-58}" >/dev/null; afplay "$T/voice.aiff" & p=$!; sleep "$1"
  [ -z "${2:-}" ] || echo "$V recording: $(mem "$(app_pid)")"
  a=$("$P" up "${KEY:-58}"); b=$("$P" wait-clip "$c" 10) && echo $((b - a)) >>"$T/times" || { echo "no text"; applog | tail -20; exit 1; }
  { kill $p; wait $p; } 2>/dev/null; sleep 1.3
}
result() { echo "$V $1 ms: $(tr '\n' ' ' <"$T/times") median $(median <"$T/times")"; : >"$T/times"; }
: >"$T/times"
for turn in 1 2 3; do
  echo "== Turn $turn"
  for V in before off on; do
    # Two programs under one name: the system takes back what the other was allowed
    variant $V; stop_app; grant_all >/dev/null; : >"$T/config/voice-in/.env"; : >"$T/mock/heard"
    for _ in 1 2 3 4 5; do
      A=$("$P" ms); launch; B=$("$P" wait-window "$PID" 20) && echo $((B - A)) >>"$T/times"
      sleep 0.3; { stop_app; wait "$PID"; } 2>/dev/null
    done
    result start
    start_app gemini; sleep 5; echo "$V idle: $(mem "$(app_pid)")"
    C=$(cpu "$(app_pid)"); sleep 5; echo "$V CPU while idle: $((($(cpu "$(app_pid)") - C) * 10)) ms in 5 s"
    round 3 show; for _ in 1 2 3 4 5 6 7; do round 1.2; done; result "key release to clipboard"
    sleep 2; echo "$V after 8 recordings: $(mem "$(app_pid)")"
    [ $V = on ] || continue
    printf "お礼を書いて" >"$T/mock/heard"; echo '[{"name":"write_text","args":{"text":"ありがとうございます。"}}]' >"$T/mock/tools"
    for _ in 1 2 3 4 5; do KEY=54 round 1.2; done; result "assist key release to the AI's text, two requests,"
    printf "計測" >"$T/mock/heard"
    for _ in 1 2 3 4 5; do
      afplay "$T/voice.aiff" & p=$!
      "$P" down 54 >/dev/null; sleep 1.2; UP=$("$P" up 54); sleep 1.2
      python3 -c "import os; print(int(os.stat('$T/tick').st_mtime_ns / 1e6) - $UP)" >>"$T/times"
      { kill $p; wait $p; } 2>/dev/null; sleep 1
    done
    result "assist key release to the script at work"
    echo "$V after 10 requests: $(mem "$(app_pid)")"
  done
done
stop_app; kill $MOCK
