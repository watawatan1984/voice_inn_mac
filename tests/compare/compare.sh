#!/bin/bash
# Measures the original (Python) and this version on the same machine, against
# the same test server, with the same settings. Writes numbers, judges nothing.
# The original has Gemini do everything in one request; this version asks Groq
# for the words and then Gemini for the polishing.
. "$(dirname "$0")/../mac/lib.sh"
ORIGINAL=0f1f0e5
O="$T/original"; PIPE="$T/keys"; mkdir -p "$O"; git archive $ORIGINAL | tar x -C "$O"
median() { sort -n | awk '{v[NR]=$1} END {print v[int((NR+1)/2)]}'; }

echo "== Packages of the original"
grep -v -e '^evdev' -e '^python-xlib' -e '^pynput' "$O/requirements.txt" >"$T/requirements.txt"
echo "left out: $(grep -h -e '^evdev' -e '^python-xlib' -e '^pynput' "$O/requirements.txt" | tr '\n' ' ')"
python3 -m venv "$T/venv"
"$T/venv/bin/pip" install -q --disable-pip-version-check --no-deps -r "$T/requirements.txt" || exit 1
PY="$T/venv/bin/python"; "$PY" --version

build_probe; audio_loopback; start_mock; mkfifo "$PIPE"
grant_all
sw_vers -productVersion; sysctl -n machdep.cpu.brand_string hw.memsize
export AI_PROVIDER=gemini GEMINI_API_KEY=test GEMINI_MODEL=gemini-3.6-flash GOOGLE_GEMINI_BASE_URL=http://127.0.0.1:8765 GROQ_API_KEY=test GROQ_BASE_URL=http://127.0.0.1:8765 KEY_PIPE="$PIPE"

# settings FOLDER CONTEXT: the same for both
settings() {
  mkdir -p "$1/config/voice-in"
  echo "{\"context_aware_enabled\": $2, \"gemini_model\": \"gemini-3.6-flash\"}" >"$1/config/voice-in/settings.json"
}
launch_old() {
  XDG_CONFIG_HOME="$T/old/config" XDG_STATE_HOME="$T/old/state" XDG_DATA_HOME="$T/old/data" HOME="$T/old" \
    "$PY" "$ROOT/tests/compare/run_original.py" "$O" >"$T/old.log" 2>&1 & PID=$!
}
launch_new() {
  XDG_CONFIG_HOME="$T/config" XDG_STATE_HOME="$T/state" XDG_DATA_HOME="$T/data" "$APP/Contents/MacOS/voice-in" >"$T/new.log" 2>&1 & PID=$!
}
end() { kill "$PID"; wait "$PID"; } 2>/dev/null

echo "== Start: from launching to the button being on screen, ms (first run apart)"
settings "$T/old" false; settings "$T" false
for v in old new; do
  : >"$T/times"
  for i in 1 2 3 4 5 6; do
    A=$("$P" ms); launch_$v; B=$("$P" wait-window "$PID" 40) || { tail -20 "$T/$v.log"; break; }
    if [ $i = 1 ]; then echo "$v first: $((B - A))"; else echo $((B - A)) >>"$T/times"; fi
    sleep 0.5; end
  done
  echo "$v: $(tr '\n' ' ' <"$T/times") median $(median <"$T/times")"
done

state() { echo "$1: $(mem "$PID"), RSS $(($(ps -o rss= -p "$PID") / 1024)) MB"; }
cpu() { ps -o time= -p "$PID" | awk -F'[:.]' '{print ($1*60+$2)*100+$3}'; }
hold() { if [ $V = old ]; then echo down >"$PIPE"; else "$P" down 58 >/dev/null; fi; }
# lets the key go and prints the time from there to the text on the clipboard
let_go() {
  local c a b; c=$("$P" clip-count)
  if [ $V = old ]; then a=$("$P" ms); echo up >"$PIPE"; else a=$("$P" up 58); fi
  b=$("$P" wait-clip "$c" 10) && echo $((b - a)) || { tail -3 "$T/$V.log" >&2; exit 1; }
}
round() { # SECONDS: one recording
  hold; afplay "$T/voice.aiff" & local p=$!; sleep "$1"
  if [ -n "${2:-}" ]; then state "$V recording"; fi
  let_go >>"$T/times"; { kill $p; wait $p; } 2>/dev/null; sleep 1.4
}
for context in false true; do
  for V in old new; do
    echo "== $V, context detection $context"
    if [ $V = old ]; then settings "$T/old" $context; launch_old; else settings "$T" $context; start_app gemini; PID=$(app_pid); fi
    sleep 8; state "$V idle after start"
    C=$(cpu); sleep 10; echo "$V CPU while idle: $((($(cpu) - C) * 10)) ms in 10 s"
    : >"$T/times"; : >"$T/mock/log"
    round 4 show; for i in 1 2 3 4 5 6 7; do round 2; done
    echo "$V key release to clipboard, ms: $(tr '\n' ' ' <"$T/times") median $(median <"$T/times")"
    echo "$V bytes sent: $(awk '{print $NF"/"$3"s"}' "$T/mock/log" | tr '\n' ' ')"
    sleep 5; state "$V idle after 8 recordings"
    footprint -p "$PID" | grep -i peak
    if [ $V = old ]; then end; else stop_app; fi
  done
done
echo "== Size on disk, MB"
echo "old: packages $(du -sm "$T/venv/lib" | cut -f1), its code $(du -sm "$O/src" | cut -f1), and Python itself"
echo "new: $(du -sm "$APP" | cut -f1)"; ls -l "$APP/Contents/MacOS"
"$PY" -c 'import sys; print("python at", sys.base_prefix)' | tee /dev/stderr | awk '{print $NF}' | xargs du -smL | head -1
grep -i -E 'error|warn' "$T/old.log" | sort | uniq -c | head
kill $MOCK
