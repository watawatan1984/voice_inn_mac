#!/bin/bash
# The whole way: hold the key, speak, and find the text in TextEdit.
. "$(dirname "$0")/lib.sh"
TE=com.apple.TextEdit
build_probe; audio_loopback; start_mock
grant_all

echo "== Groq, then Gemini"
start_app gemini; editor; allow_mic
check "the app does not take the focus" '[ "$("$P" front)" = $TE ]'
speak 3
AT=$("$P" wait-text $TE 貼り付けテスト1番 8) && ok "text pasted into TextEdit" || { bad "text pasted into TextEdit"; screencapture -x "$T/first.png" && show "$T/first.png"; applog; }
echo "release to request $(($(spoken | cut -d' ' -f1) - UP)) ms, to text $((AT - UP)) ms (the first time TextEdit is asked for its text is slow)"
read -r _ path secs level _ <<<"$(spoken)"
HELD=$((UP - DOWN))
# Held for 3 s, or longer if the test machine stood still in between
check "the audio is as long as the key was held ($secs s, $HELD ms)" 'python3 -c "import sys; sys.exit(not 3 - 1.3 < $secs < $HELD / 1000 + 0.8)"'
check "the audio is not silent" 'python3 -c "import sys; sys.exit(not $level > 0.005)"'
check "Groq hears it and Gemini gets only its text" '[ "$path" = /openai/v1/audio/transcriptions ] && tail -1 "$T/mock/log" | grep -q "gemini-3.6-flash:generateContent 0.00" && grep -q "えーっと貼り付けテスト" "$T/mock/asked"'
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
set_json 's["audio"]["max_record_seconds"] = 2'
start_app gemini; front $TE; sleep 0.5
speak 3.5; sleep 1.5
read -r _ _ secs _ _ <<<"$(spoken)"
# The limit counts from the key press, and a slow Mac needs up to a second to open the microphone
check "stopped after 2 s ($secs)" 'python3 -c "import sys; sys.exit(not 0.7 < $secs < 2.4)"'
set_json 's["audio"]["max_record_seconds"] = 60'

echo "== Error"
start_app gemini; front $TE; sleep 0.5
echo 401 >"$T/mock/mode"; printf before | pbcopy
speak 1.5; sleep 1.5; echo ok >"$T/mock/mode"
check "the clipboard is left alone" '[ "$(pbpaste)" = before ]'
check "the reason is in the history" 'grep -q "正しくありません" "$T/state/voice-in/history.json"'
screencapture -x "$T/error.png" && show "$T/error.png"

echo "== Who polishes, chosen in the menu"
start_app off; front $TE; sleep 0.5; H="$T/state/voice-in/history.json"
latest() { python3 -c "import json; i=json.load(open('$H'))['items'][0]; print(i['provider'], '|', i['text'] or i['error'])"; }
# polish NAME PATH WHO: dictates with this one and looks at who was asked
polish() {
  "$P" menu "$(app_pid)" "$1" >/dev/null; sleep 1; front $TE; sleep 0.3
  speak 1.5; sleep 1.5; latest
  check "$1 polishes" 'tail -1 "$T/mock/log" | grep -q " '"$2"' 0.00" && latest | grep -q "^'"$3"' | 貼り付けテスト[0-9]*番。"'
}
N=$(requests); speak 1.5; sleep 1.5; latest
check "without polishing, the words as they were heard" '[ $(($(requests) - N)) = 1 ] && latest | grep -q "^groq | えーっと貼り付けテスト$"'
"$P" wait-text $TE えーっと貼り付けテスト 5 >/dev/null && ok "pasted" || bad "pasted"
polish OpenRouter /api/v1/chat/completions "groq + openrouter"
check "only with those who keep nothing" 'python3 -c "import json; b=json.load(open(\"$T/mock/asked\")); assert b[\"provider\"] == {\"data_collection\": \"deny\"}, b; assert b[\"model\"] == \"google/gemini-3.6-flash\""'
polish NVIDIA /nvidia/v1/chat/completions "groq + nvidia"
polish Gemini /v1beta/models/gemini-3.6-flash:generateContent "groq + gemini"
check "the choice is kept" 'python3 -c "import json; s=json.load(open(\"$T/config/voice-in/settings.json\")); assert s[\"polish\"][\"provider\"] == \"gemini\", s[\"polish\"]"'
screencapture -x "$T/menu.png" && show "$T/menu.png"
echo "NVIDIA_MODEL='openai/gpt-oss-20b'" >>"$T/config/voice-in/.env"; stop_app
set_json 's["polish"]["provider"] = "nvidia"'; launch; front $TE; speak 1.5; sleep 1.5
check "with the model of the user's choice" 'python3 -c "import json; b=json.load(open(\"$T/mock/asked\")); assert b[\"model\"] == \"openai/gpt-oss-20b\""'

echo "== The settings window"
cp "$T/config/voice-in/.env" "$T/env-before"; "$P" menu "$(app_pid)" "設定..." >/dev/null; sleep 1.5
"$P" press "$(app_pid)" "保存して試す"; sleep 3; "$P" words "$(app_pid)" >"$T/words"; grep -E "✅|❌" "$T/words"
check "what was chosen is tried out" 'grep -q "✅ 文字起こし（Groq）" "$T/words" && grep -q "✅ 文章の整形（NVIDIA）: 貼り付けテスト" "$T/words"'
screencapture -x "$T/tried.png" && show "$T/tried.png"
check "saving loses no key and no model" 'cmp "$T/config/voice-in/.env" "$T/env-before"'
"$P" press "$(app_pid)" OK; echo 401 >"$T/mock/mode"; sleep 0.5; "$P" press "$(app_pid)" "保存して試す"; sleep 2.5; "$P" words "$(app_pid)" >"$T/words"; grep -E "✅|❌" "$T/words"
check "and a wrong key is told for each of them" 'grep -q "❌ 文字起こし（Groq）: .*正しくありません" "$T/words" && grep -q "❌ 文章の整形（NVIDIA）: .*正しくありません" "$T/words"'
echo ok >"$T/mock/mode"

echo "== Whoever polishes fails"
for mode in polish-500 polish-404 ok; do
  echo $mode >"$T/mock/mode"; start_app nvidia; [ $mode != ok ] || { sed -i '' /NVIDIA_API_KEY/d "$T/config/voice-in/.env"; stop_app; launch; }
  printf before | pbcopy; front $TE; speak 1.5; sleep 3.5
  check "the words are there all the same ($mode)" 'latest | grep -q "| えーっと貼り付けテスト$" && [ "$(pbpaste)" = えーっと貼り付けテスト ]'
  screencapture -x "$T/$mode.png"
done
show "$T/polish-404.png" "$T/ok.png"; echo ok >"$T/mock/mode"

echo "== Coming from the version with one provider for everything"
stop_app; mv "$T/config/voice-in" "$T/kept"; mkdir -p "$T/config/voice-in"; cp "$H" "$T/history-before"
printf "AI_PROVIDER='gemini'\nGEMINI_API_KEY='test-gemini'\nGOOGLE_GEMINI_BASE_URL='http://127.0.0.1:8765'\nGROQ_BASE_URL='http://127.0.0.1:8765'\n" >"$T/config/voice-in/.env"; cp "$T/config/voice-in/.env" "$T/env-before"
echo '{"dictionary": {"a": "b"}, "prompts": {"gemini_transcribe_prompt": "わたしの指示"}}' >"$T/config/voice-in/settings.json"
launch; sleep 1.5; screencapture -x "$T/upgrade.png"; show "$T/upgrade.png"
check "someone with a Gemini key only is shown what is missing" '"$P" titles "$(app_pid)" | grep -q セットアップ'
speak 1.5; sleep 1.5; latest; check "and told so when dictating" 'latest | grep -q "Groq の APIキーがありません"'
check "no key, setting or history is lost" 'cmp "$T/config/voice-in/.env" "$T/env-before" && grep -q わたしの指示 "$T/config/voice-in/settings.json" && python3 -c "import json; a, b = (json.load(open(f))[\"items\"] for f in (\"$T/history-before\", \"$H\")); assert b[1:] == a[:len(b) - 1], len(b)"'
stop_app; echo "GROQ_API_KEY='test-groq'" >>"$T/config/voice-in/.env"; launch; front $TE; speak 1.5; sleep 1.5; latest
check "with both keys it goes on as before, with the user's own prompt" 'latest | grep -q "^groq + gemini | 貼り付け" && ! "$P" titles "$(app_pid)" | grep -q セットアップ'
set_json 's["context_aware_enabled"] = False'; stop_app; launch; front $TE; speak 1.5; sleep 1.5
check "that prompt is used" 'grep -q わたしの指示 "$T/mock/asked"'
stop_app; mv "$T/config/voice-in" "$T/upgraded"; mv "$T/kept" "$T/config/voice-in"

echo "== Safe to paste"
printf 'touch %s/typed\necho done\n' "$T" >"$T/mock/heard"
start_app off; open -a Terminal; sleep 3; front com.apple.Terminal; speak 1.2; sleep 2
check "a line break in dictated words starts nothing in a terminal" '[ ! -e "$T/typed" ] && [ "$(pbpaste)" = "touch $T/typed echo done" ]'
pkill -x Terminal; rm -f "$T/mock/heard"
set_json 's["audio"]["paste_delay_ms"] = 1000'; start_app off; editor; front $TE; sleep 0.5
C=$("$P" clip-count); speak 1.2; "$P" wait-clip "$C" 5 >/dev/null; printf secret | pbcopy; sleep 2.5
check "what was copied in between is not pasted" '[ -z "$("$P" text $TE)" ]'; "$P" text $TE
set_json 's["audio"]["paste_delay_ms"] = 60'

echo "== Closed to other programs"
cat >"$T/inject.c" <<'X'
#include <stdio.h>
#include <stdlib.h>
__attribute__((constructor)) static void run(void) { FILE *f = fopen(getenv("INJECTED"), "a"); if (f) { fputs("in\n", f); fclose(f); } }
X
printf 'int main(void) { return 0; }' >"$T/plain.c"; clang -o "$T/plain" "$T/plain.c"; clang -dynamiclib -o "$T/inject.dylib" "$T/inject.c"
stop_app
INJECTED="$T/injected" DYLD_INSERT_LIBRARIES="$T/inject.dylib" "$T/plain"
check "the trick works on an ordinary program" '[ -e "$T/injected" ]'; rm -f "$T/injected"
{ INJECTED="$T/injected" DYLD_INSERT_LIBRARIES="$T/inject.dylib" "$APP/Contents/MacOS/voice-in" >/dev/null 2>&1 & } ; sleep 3; stop_app
INJECTED="$T/injected" DYLD_INSERT_LIBRARIES="$T/inject.dylib" "$APP/Contents/MacOS/voice-in-whisper" >/dev/null 2>&1
csrutil status; clang -o "$T/hardened" "$T/plain.c"; codesign --force --sign - --options runtime "$T/hardened"
if INJECTED="$T/control" DYLD_INSERT_LIBRARIES="$T/inject.dylib" "$T/hardened"; [ -e "$T/control" ]; then
  # With System Integrity Protection off, macOS does not enforce it for anybody
  echo "this Mac lets it happen to every program; only the signature can be looked at"
else
  check "but not on this one or its helper" '[ ! -e "$T/injected" ]'
fi
for f in "$APP" "$APP/Contents/MacOS/voice-in-whisper"; do codesign -dv --entitlements - "$f" 2>&1 | grep -E "flags|Key"; done
check "both are signed to be closed" 'codesign -dv "$APP" 2>&1 | grep -q "flags=.*runtime" && codesign -dv "$APP/Contents/MacOS/voice-in-whisper" 2>&1 | grep -q "flags=.*runtime"'
start_app gemini
check "keys, settings and history are for the user alone" '[ "$(stat -f %Lp "$T/config/voice-in/.env" "$T/config/voice-in/settings.json" "$H" "$T/state/voice-in/app.log" | sort -u)" = 600 ]'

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
check "all 25 went through, each in two steps ($(($(requests) - N)))" '[ $(($(requests) - N)) = 50 ]'

echo "== Log"; applog | grep -v "pasted\|recording at" | tail -70
check "no key and no spoken text in the log" '! applog | grep -q "貼り付けテスト\|_API_KEY\|test-"'
stop_app; kill $MOCK
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
