# Shared by the Mac tests. They change permissions and audio devices, so they
# are only for a throwaway machine such as a GitHub runner.
set -uo pipefail
exec 2>&1
[ "${CI:-}" = true ] || { echo "only for CI machines" >&2; exit 1; }
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
ROOT="$PWD"
T="${RUNNER_TEMP:-/tmp}/voicein"; mkdir -p "$T"
P="$T/probe"
APP="$ROOT/dist/Voice In.app"
ID=com.watawatan1984.voice-in
PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); echo "PASS: $1"; }
bad() { FAIL=$((FAIL + 1)); echo "FAIL: $1"; }
check() { if eval "$2"; then ok "$1"; else bad "$1 [$2]"; fi; }

build_probe() { swiftc -O tests/mac/probe.swift -o "$P" 2>&1 | grep -A3 error; "$P" ms >/dev/null || exit 1; }

# The runner's sound device swallows what is played. This installs one whose
# output comes back as its input, so that a spoken sentence reaches the app
# through a real microphone stream.
audio_loopback() {
  local d="$T/loopback.driver"
  mkdir -p "$d/Contents/MacOS"; cp tests/mac/loopback/Info.plist "$d/Contents/"
  clang -O2 -bundle -o "$d/Contents/MacOS/loopback" tests/mac/loopback/loopback.c -framework CoreAudio -framework CoreFoundation || exit 1
  codesign --force --sign - "$d"
  sudo cp -R "$d" /Library/Audio/Plug-Ins/HAL/; sudo killall coreaudiod
  for _ in 1 2 3 4 5 6 7 8 9 10; do sleep 1; "$P" use-device VoiceInTestLoopback 2>/dev/null && break; done
  say -v Kyoko -o "$T/voice.aiff" "えーっと、パイソンでスクリプトを書いて、ギットハブにプッシュしてください。"
  local line="今日の会議は三時からに変わりました。資料は先に送っておいてください。"
  say -v Kyoko -o "$T/long.aiff" "$line$line$line$line"
  afplay "$T/voice.aiff" & "$P" level 3 || exit 1; wait
}

# grant SERVICE / revoke SERVICE for the app under test
tcc() {
  local db
  for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$HOME/Library/Application Support/com.apple.TCC/TCC.db"; do
    sudo sqlite3 "$db" "$1" 2>/dev/null
  done
}
grant() {
  tcc "INSERT OR REPLACE INTO access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier_type,indirect_object_identifier,flags) VALUES ('$1','$ID',0,2,4,1,0,'UNUSED',0);"
}
grant_all() {
  for s in kTCCServiceMicrophone kTCCServiceListenEvent kTCCServiceAccessibility kTCCServicePostEvent; do grant $s; done
  sudo killall tccd; sleep 1
  sudo sqlite3 "$HOME/Library/Application Support/com.apple.TCC/TCC.db" "select service,auth_value from access where client='$ID'"
}
# On macOS 27 the row above does not count for the microphone, so this answers
# the question the way a person would: with a click on "Allow".
allow_mic() {
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 27 ] || return 0
  "$P" down 58 >/dev/null; sleep 2.5; "$P" up 58 >/dev/null
  for _ in 1 2 3 4 5 6 7 8; do
    "$P" drag 571 355 0 0; sleep 2
    applog | grep -q "recording at" && break
  done
  sleep 6
  screencapture -x "$T/allowed.png" && show "$T/allowed.png"
}
revoke() { tcc "DELETE FROM access WHERE service='$1' AND client='$ID';"; }

start_mock() {
  mkdir -p "$T/mock"; echo ok >"$T/mock/mode"; : >"$T/mock/log"
  python3 tests/mac/mock_server.py 8765 "$T/mock" & MOCK=$!
  for _ in $(seq 60); do curl -s -o /dev/null http://127.0.0.1:8765/ && break; sleep 0.5; done
}

app_pid() { pgrep -x voice-in | head -1; }
stop_app() { pkill -x voice-in; for _ in $(seq 20); do pgrep -x voice-in >/dev/null || break; sleep 0.1; done; }

# env_file: keys for everybody, all at the test server
env_file() {
  mkdir -p "$T/config/voice-in"
  cat >"$T/config/voice-in/.env" <<X
GROQ_API_KEY='test-groq'
GEMINI_API_KEY='test-gemini'
OPENROUTER_API_KEY='test-openrouter'
NVIDIA_API_KEY='test-nvidia'
GROQ_BASE_URL='http://127.0.0.1:8765'
GOOGLE_GEMINI_BASE_URL='http://127.0.0.1:8765'
OPENROUTER_BASE_URL='http://127.0.0.1:8765/api/v1'
NVIDIA_BASE_URL='http://127.0.0.1:8765/nvidia/v1'
X
}
# set_json 'PYTHON': changes the settings file, which is called s there
set_json() {
  python3 - "$T/config/voice-in/settings.json" "$1" <<'X'
import json, os, sys
p = sys.argv[1]
s = json.load(open(p)) if os.path.exists(p) and os.path.getsize(p) else {}
exec(sys.argv[2])
json.dump(s, open(p, "w"), ensure_ascii=False)
X
}
# launch: through LaunchServices, so that macOS judges the app by its own
# permissions and not by those of this shell
launch() {
  open -n --env XDG_CONFIG_HOME="$T/config" --env XDG_STATE_HOME="$T/state" --env XDG_DATA_HOME="$T/data" "$APP"
  for _ in $(seq 50); do [ -n "$(app_pid)" ] && break; sleep 0.1; done
  sleep 2
}
# start_app POLISH [SPEECH]: who polishes (gemini openrouter nvidia off), and who
# recognizes speech (groq local)
start_app() {
  stop_app; env_file
  set_json "s['speech'] = {'provider': '${2:-groq}'}; s.setdefault('polish', {})['provider'] = '$1'"
  launch
}
applog() { cat "$T/state/voice-in/app.log"; }

# No AppleScript here: it would wait for a permission nobody can click on
front() { open -b "$1"; sleep 0.5; }
# A new, empty text; writing over the open one makes TextEdit ask what to do
editor() { NOTE=$(mktemp "$T/note.XXXXXX") && mv "$NOTE" "$NOTE.txt"; open -e "$NOTE.txt"; sleep 2; }
# spoken: the last request with a recording
spoken() { grep -E 'transcriptions|generateContent' "$T/mock/log" | awk '$3 > 0' | tail -1; }
requests() { wc -l <"$T/mock/log" | tr -d ' '; }

# speak SECONDS_HELD: holds the key (left Option, or $KEY) while the voice plays; sets DOWN and UP
# to the times of the press and the release. The voice is heard before the key
# goes down, as a busy Mac can take seconds to start a player.
speak() {
  local player=
  if [ "${2:-voice}" = voice ]; then
    afplay "$T/long.aiff" & player=$!
    for _ in $(seq 20); do "$P" level 0.3 >/dev/null 2>&1 && break; done
  fi
  DOWN=$("$P" down "${KEY:-58}")
  sleep "$1"
  UP=$("$P" up "${KEY:-58}")
  [ -z "$player" ] || { kill $player; wait $player; } 2>/dev/null
}
mem() { footprint -p "$1" 2>/dev/null | grep -m1 -o 'Footprint: [0-9.]* [KMG]B'; }

# show FILE...: pictures go into the log, because artifacts cannot be fetched everywhere
show() { (cd "$(dirname "$1")" && tar czf - $(for f in "$@"; do basename "$f"; done) | base64 | sed 's/^/IMG:/'); }
