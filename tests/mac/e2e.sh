#!/bin/bash
# The whole way: hold the key, speak, and find the text in TextEdit.
. "$(dirname "$0")/lib.sh"
TE=com.apple.TextEdit
build_probe; audio_loopback; start_mock
grant_all

echo "== Gemini"
start_app gemini; editor; allow_mic
check "the app does not take the focus" '[ "$("$P" front)" = $TE ]'
speak 3
AT=$("$P" wait-text $TE 貼り付けテスト1番 8) && ok "text pasted into TextEdit" || { bad "text pasted into TextEdit"; screencapture -x "$T/first.png" && show "$T/first.png"; applog; }
echo "release to request $(($(tail -1 "$T/mock/log" | cut -d' ' -f1) - UP)) ms, to text $((AT - UP)) ms (the first time TextEdit is asked for its text is slow)"
read -r _ path secs level _ <<<"$(tail -1 "$T/mock/log")"
HELD=$((UP - DOWN))
# Held for 3 s, or longer if the test machine stood still in between
check "the audio is as long as the key was held ($secs s, $HELD ms)" 'python3 -c "import sys; sys.exit(not 3 - 1.3 < $secs < $HELD / 1000 + 0.8)"'
check "the audio is not silent" 'python3 -c "import sys; sys.exit(not $level > 0.005)"'
check "TextEdit is recorded as a detected app" 'grep -q TextEdit "$T/config/voice-in/settings.json"'
sleep 1.3

echo "== Short press and silence"
N=$(requests); speak 0.08 quiet; sleep 1; speak 1.2 quiet; sleep 1.2
check "neither is sent" '[ $(requests) = $N ]'

echo "== Focus moves away while waiting"
echo slow >"$T/mock/mode"
speak 2; front com.apple.finder
check "Finder is in front" '[ "$("$P" front)" = com.apple.finder ]'
"$P" wait-text $TE 貼り付けテスト2番 8 >/dev/null && ok "pasted into the app it was meant for" || bad "pasted into the app it was meant for"
echo ok >"$T/mock/mode"; sleep 1.3
speak 2; AT=$("$P" wait-text $TE 貼り付けテスト3番 8); echo "release to text once more: $((AT - UP)) ms"; sleep 1.3

echo "== Longest recording"
python3 - "$T/config/voice-in/settings.json" <<'X'
import json, sys
p = sys.argv[1]; s = json.load(open(p)); s["audio"]["max_record_seconds"] = 2; json.dump(s, open(p, "w"))
X
start_app gemini; front $TE; sleep 0.5
speak 3.5; sleep 1.5
read -r _ _ secs _ _ <<<"$(tail -1 "$T/mock/log")"
# The limit counts from the key press, and a slow Mac needs up to a second to open the microphone
check "stopped after 2 s ($secs)" 'python3 -c "import sys; sys.exit(not 0.7 < $secs < 2.4)"'
python3 - "$T/config/voice-in/settings.json" <<'X'
import json, sys
p = sys.argv[1]; s = json.load(open(p)); s["audio"]["max_record_seconds"] = 60; json.dump(s, open(p, "w"))
X

echo "== Error"
start_app gemini; front $TE; sleep 0.5
echo 401 >"$T/mock/mode"; printf before | pbcopy
speak 1.5; sleep 1.5; echo ok >"$T/mock/mode"
check "the clipboard is left alone" '[ "$(pbpaste)" = before ]'
check "the reason is in the history" 'grep -q "正しくありません" "$T/state/voice-in/history.json"'
screencapture -x "$T/error.png" && show "$T/error.png"

echo "== Groq"
start_app groq; front $TE; sleep 0.5
speak 2; sleep 1.5; tail -2 "$T/mock/log"
check "recognized, then refined" 'tail -1 "$T/mock/log" | grep -q chat/completions'
check "pasted" '"$P" text $TE | grep -q "番。貼り付けテスト[0-9]*番。貼"'

echo "== Moving the button"
read -r X Y <<<"$("$P" button "$(app_pid)")"; "$P" drag $((X + 30)) $((Y + 30)) -200 -100; sleep 0.8
check "the new place is saved" 'python3 -c "import json; p=json.load(open(\"$T/config/voice-in/settings.json\"))[\"ui\"][\"overlay_pos\"]; print(p); assert abs(p[0]-($X-200))<3 and abs(p[1]-($Y-100))<3"'

echo "== Without the permission to paste"
revoke kTCCServiceAccessibility; revoke kTCCServicePostEvent; sudo killall tccd; sleep 1
start_app gemini; front $TE; sleep 0.5
printf before | pbcopy; speak 2; sleep 1.5
check "the text waits on the clipboard" 'pbpaste | grep -q 貼り付けテスト'
applog | tail -3

echo "== Without the permission for the key, then with it"
revoke kTCCServiceListenEvent; sudo killall tccd; sleep 1
start_app gemini; N=$(requests); speak 1.5; sleep 1
check "nothing happens" '[ $(requests) = $N ]'
for s in kTCCServiceListenEvent kTCCServiceAccessibility kTCCServicePostEvent; do grant $s; done; sudo killall tccd; sleep 6
front $TE; sleep 0.5; speak 1.5; sleep 1.5
[ $(requests) -gt $N ] && echo "works without a restart" || echo "needs a restart after changing the list by hand"
start_app gemini; front $TE; speak 1.5; sleep 1.5
check "works once allowed" '[ $(requests) -gt $N ]'

echo "== Many recordings in a row"
start_app gemini; front $TE; sleep 0.5
N=$(requests); echo "before: $(mem "$(app_pid)")"
# One steady tone throughout, as starting a player anew can take longer than the recording
python3 - "$T/tone.wav" <<'X'
import array, math, sys, wave
w = wave.open(sys.argv[1], "wb"); w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
w.writeframes(array.array("h", (int(8000 * math.sin(i / 6)) for i in range(16000 * 90))).tobytes())
X
afplay "$T/tone.wav" & TONE=$!; sleep 2
for i in $(seq 25); do speak 0.6 quiet; sleep 0.6; done; sleep 1
kill $TONE
echo "after 25: $(mem "$(app_pid)")"
check "all 25 went through ($(($(requests) - N)))" '[ $(($(requests) - N)) = 25 ]'

echo "== Log"; applog | grep -v "pasted\|recording at" | tail -70
check "no key and no spoken text in the log" '! applog | grep -q "貼り付けテスト\|GEMINI_API_KEY"'
stop_app; kill $MOCK
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
