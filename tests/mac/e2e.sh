#!/bin/bash
# The whole way: hold the key, speak, and find the text in TextEdit.
. "$(dirname "$0")/lib.sh"
TE=com.apple.TextEdit
build_probe; audio_loopback; start_mock
for s in kTCCServiceMicrophone kTCCServiceListenEvent kTCCServiceAccessibility kTCCServicePostEvent; do grant $s; done
sudo sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "select service,auth_value from access where client='$ID'"

echo "== Gemini"
start_app gemini; editor
check "the app does not take the focus" '[ "$("$P" front)" = $TE ]'
speak 3
AT=$("$P" wait-text $TE 貼り付けテスト1番 8) && ok "text pasted into TextEdit" || bad "text pasted into TextEdit"
echo "release to text: $((AT - UP)) ms"; cat "$T/mock/log"
read -r _ path secs level _ <<<"$(tail -1 "$T/mock/log")"
check "about 3 s of audio arrived" 'python3 -c "import sys; sys.exit(not 2.4 < $secs < 3.4)"'
check "the audio is not silent" 'python3 -c "import sys; sys.exit(not $level > 0.005)"'
check "TextEdit is recorded as a detected app" 'grep -q TextEdit "$T/config/voice-in/settings.json"'
sleep 1.3

echo "== Short press and silence"
N=$(requests); speak 0.08 quiet; sleep 1; speak 1.2 quiet; sleep 1.2
check "neither is sent" '[ $(requests) = $N ]'

echo "== Focus moves away while waiting"
echo slow >"$T/mock/mode"
speak 2; osascript -e 'tell application "Finder" to activate'; sleep 0.3
check "Finder is in front" '[ "$("$P" front)" = com.apple.finder ]'
"$P" wait-text $TE 貼り付けテスト2番 8 >/dev/null && ok "pasted into the app it was meant for" || bad "pasted into the app it was meant for"
echo ok >"$T/mock/mode"; sleep 1.3

echo "== Longest recording"
python3 - "$T/config/voice-in/settings.json" <<'X'
import json, sys
p = sys.argv[1]; s = json.load(open(p)); s["audio"]["max_record_seconds"] = 2; json.dump(s, open(p, "w"))
X
start_app gemini; osascript -e 'tell application "TextEdit" to activate'; sleep 0.5
speak 3.5; sleep 1.5
read -r _ _ secs _ _ <<<"$(tail -1 "$T/mock/log")"
check "stopped after 2 s ($secs)" 'python3 -c "import sys; sys.exit(not 1.5 < $secs < 2.4)"'
python3 - "$T/config/voice-in/settings.json" <<'X'
import json, sys
p = sys.argv[1]; s = json.load(open(p)); s["audio"]["max_record_seconds"] = 60; json.dump(s, open(p, "w"))
X

echo "== Error"
start_app gemini; osascript -e 'tell application "TextEdit" to activate'; sleep 0.5
echo 401 >"$T/mock/mode"; printf before | pbcopy
speak 1.5; sleep 1.5; echo ok >"$T/mock/mode"
check "the clipboard is left alone" '[ "$(pbpaste)" = before ]'
check "the reason is in the history" 'grep -q "正しくありません" "$T/state/voice-in/history.json"'
screencapture -x "$T/error.png" && show "$T/error.png"

echo "== Groq"
start_app groq; osascript -e 'tell application "TextEdit" to activate'; sleep 0.5
speak 2; sleep 1.5; tail -2 "$T/mock/log"
check "recognized, then refined" 'tail -1 "$T/mock/log" | grep -q chat/completions'
check "pasted" '"$P" text $TE | grep -q "番。貼り付けテスト[0-9]*番。貼"'

echo "== Moving the button"
"$P" windows "$(app_pid)"
B=$("$P" windows "$(app_pid)" | tr -d '\n' | python3 -c "import re,sys; s=sys.stdin.read(); print(*[re.search(k+r' = (-?[0-9]+)', s)[1] for k in 'XY'])")
read -r X Y <<<"$B"; "$P" drag $((X + 30)) $((Y + 30)) -200 -100; sleep 0.8
check "the new place is saved" 'python3 -c "import json; p=json.load(open(\"$T/config/voice-in/settings.json\"))[\"ui\"][\"overlay_pos\"]; print(p); assert abs(p[0]-($X-200))<3 and abs(p[1]-($Y-100))<3"'

echo "== Without the permission to paste"
revoke kTCCServiceAccessibility; revoke kTCCServicePostEvent; sudo killall tccd; sleep 1
start_app gemini; osascript -e 'tell application "TextEdit" to activate'; sleep 0.5
printf before | pbcopy; speak 2; sleep 1.5
check "the text waits on the clipboard" 'pbpaste | grep -q 貼り付けテスト'
applog | tail -3

echo "== Without the permission for the key, then with it"
revoke kTCCServiceListenEvent; sudo killall tccd; sleep 1
start_app gemini; N=$(requests); speak 1.5; sleep 1
check "nothing happens" '[ $(requests) = $N ]'
for s in kTCCServiceListenEvent kTCCServiceAccessibility kTCCServicePostEvent; do grant $s; done; sudo killall tccd; sleep 6
osascript -e 'tell application "TextEdit" to activate'; sleep 0.5; speak 1.5; sleep 1.5
check "works once allowed, without a restart" '[ $(requests) -gt $N ]'

echo "== Many recordings in a row"
start_app gemini; osascript -e 'tell application "TextEdit" to activate'; sleep 0.5
N=$(requests); echo "before: $(mem "$(app_pid)")"
for i in $(seq 25); do speak 0.6; sleep 0.35; done; sleep 1
echo "after 25: $(mem "$(app_pid)")"
check "all 25 went through ($(($(requests) - N)))" '[ $(($(requests) - N)) = 25 ]'

echo "== Log"; applog | tail -40
check "no key and no spoken text in the log" '! applog | grep -q "貼り付けテスト\|GEMINI_API_KEY"'
stop_app; kill $MOCK
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
