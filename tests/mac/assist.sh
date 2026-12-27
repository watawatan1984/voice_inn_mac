#!/bin/bash
# Assist mode, from its key to the app, the script or the text.
. "$(dirname "$0")/lib.sh"
TE=com.apple.TextEdit
S="$T/config/voice-in/settings.json"; H="$T/state/voice-in/history.json"
B=$(mktemp -d "$T/scripts.XXXXXX")
build_probe; [ -f "$T/long.aiff" ] || audio_loopback; start_mock
grant_all
mkdir -p "$(dirname "$S")"
script() { printf '#!/bin/bash\n%s\n' "$2" >"$B/$1"; chmod +x "$B/$1"; }
script nippo.sh 'echo "$# arguments" >"$(dirname "$0")/nippo.out"; echo できました'
script fail.sh 'echo ディスクがいっぱいです >&2; exit 3'
script careful.sh 'touch "$(dirname "$0")/careful.out"'
echo よみもの >"$B/read.txt"
script server.sh 'echo $$ >"$(dirname "$0")/server.pid"; sleep 300 & wait'
echo 'return "りんご"' >"$B/apple.applescript"
echo 'echo no' >"$B/plain.sh"
# assist on|off: the other settings stay as they are
assist() {
  python3 - "$S" "$B" "$1" <<'P'
import json, os, sys
p, b, on = sys.argv[1:]
s = json.load(open(p)) if os.path.exists(p) else {}
run = lambda words, f: {"words": words, "kind": "script", "path": f"{b}/{f}"}
s["assist"] = {"enabled": on == "on", "key": "cmd_r", "free_ai": True, "modes": [
    {"words": ["電卓", "Calculator"], "kind": "app", "path": "/System/Applications/Calculator.app"},
    {"words": ["消えたアプリ"], "kind": "app", "path": "/Applications/Gone.app"},
    run(["日報"], "nippo.sh"), run(["失敗"], "fail.sh"), run(["サーバー"], "server.sh"),
    run(["りんご"], "apple.applescript"), run(["ただの文"], "plain.sh"),
    {"words": ["英訳"], "kind": "ai", "prompt": "英語に訳す"},
    {"words": ["テスト検索"], "kind": "link", "link": "http://127.0.0.1:8765/find?q={argument name=\"言葉\"}"},
    {"words": ["作業場所"], "kind": "link", "link": b + "/"},
    {"words": ["読み物"], "kind": "link", "link": b + "/read.txt", "open_with": "TextEdit"},
    {"words": ["コピーの履歴"], "kind": "raycast", "link": "raycast://extensions/raycast/clipboard-history/clipboard-history"},
    {"words": ["使えないリンク"], "kind": "link", "link": "https://a.example/{clipboard}"},
    {"words": ["大事な作業"], "kind": "script", "path": f"{b}/careful.sh", "confirm": True}]}
json.dump(s, open(p, "w"), ensure_ascii=False)
P
}
hears() { printf %s "$1" >"$T/mock/heard"; }
as_usual() { : >"$T/mock/heard"; }
answers() { printf %s "$1" >"$T/mock/answer"; }
# tools JSON: what the AI chooses, e.g. '{"name":"answer","args":{"text":"x"}}', several with commas
tools() { printf '[%s]' "$1" >"$T/mock/tools"; }
# ask WORDS: makes the request with the right Command key
ask() { hears "$1"; KEY=54 speak 1.2; sleep 1.8; }
last() { python3 -c "import json; i=json.load(open('$H'))['items'][0]; print(i['error'] or i['text'])"; }
says() {
  for _ in 1 2 3 4 5 6; do last | grep -qF "$1" && { ok "it says: $1"; return; }; sleep 1; done
  bad "it says: $1, but: $(last)"
}

echo "== Off, as delivered"
: >"$H"; echo '{}' >"$S"
start_app gemini; editor; allow_mic; front $TE
assist off; start_app gemini; front $TE; sleep 0.5
N=$(requests); ask "日報"
check "the key does nothing" '[ $(requests) = $N ] && [ ! -e "$B/nippo.out" ]'
as_usual; speak 1.5
"$P" wait-text $TE 貼り付けテスト 8 >/dev/null && ok "dictation works" || bad "dictation works"
sleep 1.3

echo "== A script"
assist on; start_app gemini; front $TE; sleep 0.5
printf before | pbcopy; N=$(requests)
ask "日報を実行して。"
check "it ran, with nothing passed to it" 'grep -qx "0 arguments" "$B/nippo.out"'
says "「日報」が終わりました"; says "できました"
check "one request was enough" '[ $(($(requests) - N)) = 1 ]'
check "the clipboard is left alone" '[ "$(pbpaste)" = before ]'
mv "$B/nippo.out" "$B/first.out"
tools '{"name":"cannot","args":{"reason":"シェルのコマンドは動かせません"}}'
ask "日報; touch $B/hacked"; ask "\$(touch $B/hacked)を実行して"
check "spoken commands are not commands" '[ ! -e "$B/hacked" ]'; says "できませんでした: シェルのコマンドは動かせません"
tools '{"name":"run_shell","args":{"command":"touch '"$B"'/hacked"}},{"name":"run_registered","args":{"name":"rm"}}'
ask "なにかして"; check "nor are tools the AI makes up" '[ ! -e "$B/hacked" ]'; says "実行できませんでした"
tools '{"name":"run_registered","args":{"name":"日報","words":"; touch '"$B"'/hacked"}}'; ask "今日の日報を出しておいて"
says "「日報」を動かしますか"; check "a script the AI chose waits for a yes" '[ ! -e "$B/nippo.out" ]'
"$P" pick "$(app_pid)" "やめる"; sleep 1; check "and does not run on a no" '[ ! -e "$B/nippo.out" ]'
ask "今日の日報を出しておいて"; "$P" pick "$(app_pid)" "を動かす"; sleep 1.5
check "but runs on a yes" 'grep -qx "0 arguments" "$B/nippo.out"'; says "「日報」が終わりました"
mv "$B/nippo.out" "$B/second.out"
ask "今日の日報を出しておいて"; hears "裏で動くあれを頼む"; tools '{"name":"run_registered","args":{"name":"サーバー"}}'
KEY=54 speak 1.2; sleep 2; "$P" pick "$(app_pid)" "「日報」を動かす"; sleep 2
check "an earlier menu cannot answer a later question" '[ ! -e "$B/nippo.out" ] && [ ! -e "$B/server.pid" ]'
"$P" pick "$(app_pid)" "やめる"; sleep 1; check "and the later one can be turned down" '[ ! -e "$B/server.pid" ] && [ ! -e "$B/hacked" ]'
ask "大事な作業を実行して"; says "「大事な作業」を動かしますか"; check "a row can ask first" '[ ! -e "$B/careful.out" ]'
"$P" pick "$(app_pid)" "を動かす"; sleep 1.5; check "and goes on with a yes" '[ -e "$B/careful.out" ]'
ask "失敗して"; says "終了コード 3"; says "ディスクがいっぱいです"
ask "りんご"; says "りんご"
ask "ただの文"; says "実行できるファイルではありません"

echo "== A script that goes on"
ask "サーバーを起動して"; says "「サーバー」を始めました"
check "it is running" 'kill -0 "$(cat "$B/server.pid")"'
ask "サーバー"; says "まだ動いています"
front $TE; as_usual; N=$(requests); speak 1.5; sleep 1.5
check "dictation goes on meanwhile" '[ $(requests) -gt $N ]'
"$P" menu "$(app_pid)" "サーバー"; sleep 1.5
check "stopped from the menu, with what it started" '! kill -0 "$(cat "$B/server.pid")" && ! pgrep -f "sleep 300"'

echo "== An app"
front $TE; ask "電卓を開いてください。"; sleep 1.5
check "it opened and is in front" '[ "$("$P" front)" = com.apple.calculator ]'; says "「電卓」を開きました"
pkill -x Calculator
ask "消えたアプリ"; says "見つかりません"

echo "== Links and Raycast"
visited() { for _ in $(seq 40); do grep -qF "$1" "$T/mock/visited" 2>/dev/null && return; sleep 1; done; return 1; }
N=$(requests); ask "テスト検索で猫&犬。"
check "a link opens with the words in it, without asking the AI" 'visited "/find?q=%E7%8C%AB%26%E7%8A%AC" && [ $(($(requests) - N)) = 1 ]'; says "「テスト検索」を開きました"
ask "テスト検索"; says "入れる言葉も続けて"
ask "作業場所を開いて"; says "を開きました"; for _ in $(seq 10); do [ "$("$P" front)" = com.apple.finder ] && break; sleep 0.5; done
check "a folder" '[ "$("$P" front)" = com.apple.finder ]'; "$P" front
ask "読み物"; sleep 1.5; check "a file, with the app it is set to" '"$P" text $TE | grep -q よみもの'
ask "使えないリンク"; says "リンクを使えません"
ask "コピーの履歴"; says "Raycastが見つからないので"
# Stands in for Raycast: an app that is told about raycast:// and writes it down
R="$HOME/Applications/Stand-in.app"; mkdir -p "$HOME/Applications"
osacompile -o "$R" -e "on open location u" -e "do shell script \"echo \" & quoted form of u & \" >>$B/raycast.out\"" -e "end open location"
plutil -insert CFBundleURLTypes -json '[{"CFBundleURLName":"r","CFBundleURLSchemes":["raycast"]}]' "$R/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string com.example.stand-in "$R/Contents/Info.plist"; codesign --force --sign - "$R"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$R"; sleep 2
N=$(requests); ask "コピーの履歴を開いて"; says "Raycastに頼みました"; sleep 2; cat "$B/raycast.out"
check "Raycast is asked for exactly this command" 'grep -qx "raycast://extensions/raycast/clipboard-history/clipboard-history" "$B/raycast.out" && [ $(($(requests) - N)) = 1 ]'
mv "$B/raycast.out" "$B/raycast.first"
tools '{"name":"run_registered","args":{"name":"コピーの履歴"}}'; ask "前にコピーしたやつを見たい"; says "「コピーの履歴」を動かしますか"
check "the AI may not start a Raycast command alone" '[ ! -e "$B/raycast.out" ]'; "$P" pick "$(app_pid)" "やめる"; sleep 1
tools '{"name":"run_registered","args":{"name":"テスト検索","words":"鳥"}}'; ask "鳥について調べたい"
check "but a page it may open" 'visited "/find?q=%E9%B3%A5"'

echo "== Tools"
N=$(requests); ask "Chessを開いて"; sleep 1
check "an installed app opens by its name, without asking the AI" '[ "$("$P" front)" = com.apple.Chess ] && [ $(($(requests) - N)) = 1 ]'; pkill -x Chess
tools '{"name":"open_apps","args":{"names":["calculater","Figma"]}}'; N=$(requests); ask "計算するやつを出して"; sleep 1.5
check "an app chosen by the AI" '[ "$("$P" front)" = com.apple.calculator ] && [ $(($(requests) - N)) = 2 ]'
says "「Figma」というアプリが見つかりません"; pkill -x Calculator
check "it is told the tools, the scripts and the time" 'python3 -c "import json; b=json.load(open(\"$T/mock/asked-tools\")); t=json.dumps(b, ensure_ascii=False); assert \"run_registered\" in t and \"日報\" in t and \"テスト検索\" in t and \"今の日時: 20\" in t"'
tools '{"name":"open_website","args":{"url":"http://127.0.0.1:8765/hello?q=猫"}},{"name":"answer","args":{"text":"開きました。"}}'; ask "テストのページを見せて"
visited /hello; sleep 1
check "the browser went there" 'grep -qF "/hello?q=%E7%8C%AB" "$T/mock/visited"'; says "開きました。"
tools '{"name":"open_website","args":{"url":"file:///etc/passwd"}}'; ask "変なページ"; says "実行できませんでした"
tools '{"name":"search_web","args":{"query":"東京 天気"}}'; ask "東京の天気は"; says "「東京 天気」を検索しました"
tools '{"name":"open_folder","args":{"folder":"downloads"}}'; ask "ダウンロードを見せて"; sleep 1
check "a folder in Finder" '[ "$("$P" front)" = com.apple.finder ]'
tools '{"name":"set_volume","args":{"level":30}}'; ask "音量を30にして"; says "音量を変えました"

echo "== Files"
D="$HOME/Documents/voicein"; mkdir -p "$D"
echo "けんさく""テスト" >"$D/見積書A社.txt"; echo x >"$D/見積書B社.txt"; echo x >"$D/単独の資料.txt"
printf '#!/bin/bash\ntouch %s/ran\n' "$B" >"$D/危ない資料.command"; chmod +x "$D/危ない資料.command"
sudo mdutil -i on / >/dev/null; mdutil -s /; mdimport "$D"
for _ in $(seq 30); do [ "$(mdfind -onlyin "$HOME" 'kMDItemFSName == "*見積書*"cd' | wc -l)" -ge 2 ] && break; sleep 1; done
mdfind -onlyin "$HOME" 'kMDItemFSName == "*見積書*"cd'
tools '{"name":"find_files","args":{"words":["単独"],"then":"open"}}'; ask "単独の資料を開いて見せて"; sleep 1.5
says "を開きました"; check "a document opens" '"$P" text $TE | grep -q x'
tools '{"name":"find_files","args":{"words":["危ない"],"then":"open"}}'; ask "危ない資料を頼む"; sleep 2
says "Finderに表示しました"; check "a program is not started" '[ ! -e "$B/ran" ]'
tools '{"name":"find_files","args":{"words":["見積書"],"then":"open"}}'; ask "見積書を探して"; says "2件見つかりました"
screencapture -x "$T/files.png"; "$P" pick "$(app_pid)" "A社"; sleep 2; says "見積書A社"
check "the chosen one opens" '"$P" text $TE | grep -q "けんさく""テスト"'
# Put together here, as this script itself is a file that Spotlight finds
inside=けんさく; inside+=テスト; missing=存在しない; missing+=もの
# Spotlight reads the contents some time after the names
for i in $(seq 180); do
  mdfind -onlyin "$D" "kMDItemTextContent == \"*$inside*\"cd" | grep -q A社 && break
  # On a busy Mac it can miss the first call
  [ $((i % 20)) != 0 ] || { touch "$D/見積書A社.txt"; mdimport "$D/見積書A社.txt"; }
  sleep 1
done
echo "contents known after $i s; other ways to ask find: $(mdfind -onlyin "$D" "$inside" | wc -l), $(mdfind -onlyin "$D" "kMDItemTextContent == \"$inside\"cdw" | wc -l), $(mdfind -onlyin "$D" "kMDItemTextContent == \"$inside*\"cdw" | wc -l)"
tools '{"name":"find_files","args":{"words":["'$inside'"],"then":"show"}}'; ask "中身で探して"; sleep 1; says "Finderに表示しました"
tools '{"name":"find_files","args":{"words":["'$missing'"],"then":"show"}}'; ask "ないものを探して"; says "合うファイルが見つかりません"

cp "$D/単独の資料.txt" "$D/変な資料.txt"; chmod +x "$D/変な資料.txt"; mdimport "$D"
# As a downloaded archive can bring it along: open this text with Terminal
cat >"$T/mark.py" <<'X'
import plistlib
print(plistlib.dumps({"version": 0, "bundleidentifier": "com.apple.Terminal", "path": "/System/Applications/Utilities/Terminal.app"}, fmt=plistlib.FMT_BINARY).hex())
X
MARK=$(python3 "$T/mark.py"); xattr -wx com.apple.LaunchServices.OpenWith "$MARK" "$D/変な資料.txt"; xattr "$D/変な資料.txt"
for _ in $(seq 30); do mdfind -onlyin "$HOME" 'kMDItemFSName == "*変な*"cd' | grep -q 変な && break; sleep 1; done
tools '{"name":"find_files","args":{"words":["変な"],"then":"open"}}'; ask "変な資料を開いて見せて"; sleep 2
says "Finderに表示しました"; check "a text that wants to be run is not opened" '! pgrep -x Terminal'

echo "== Text"
front $TE; editor; sleep 0.5
tools '{"name":"write_text","args":{"text":"明日の会議のお礼です。"}}'; N=$(requests); ask "お礼の文を書いて"
"$P" wait-text $TE "明日の会議のお礼です。" 5 >/dev/null && ok "pasted into TextEdit" || bad "pasted into TextEdit"
check "heard, then written" '[ $(($(requests) - N)) = 2 ]'
"$P" command 0; sleep 0.3
tools '{"name":"use_text","args":{"source":"selection","instruction":"英語に訳す","result":"replace"}}'; answers "Thanks for the meeting."; ask "これを英語にして"; sleep 1
check "selected text is replaced" '[ "$("$P" text $TE)" = "Thanks for the meeting." ]'; "$P" text $TE
check "it went to the AI apart from the tools" 'python3 -c "import json; b=json.load(open(\"$T/mock/asked\")); assert \"明日の会議のお礼です。\" in b[\"contents\"][0][\"parts\"][0][\"text\"]; assert \"tools\" not in b; assert \"英語に訳す\" in b[\"system_instruction\"][\"parts\"][0][\"text\"]"'
printf 長い話 | pbcopy
tools '{"name":"use_text","args":{"source":"clipboard","instruction":"要約","result":"show"}}'; answers "短い話"; ask "コピーした文を要約して"; sleep 2; says "短い話"
check "a summary is shown, not typed" '[ "$("$P" text $TE)" = "Thanks for the meeting." ] && [ "$(pbpaste)" = 長い話 ]'
answers "See you."; ask "英訳、ではまた。"
"$P" wait-text $TE "See you." 5 >/dev/null && ok "a registered instruction" || bad "a registered instruction"
check "with its own prompt" 'python3 -c "import json; b=json.load(open(\"$T/mock/asked\")); assert \"英語に訳す\" in b[\"system_instruction\"][\"parts\"][0][\"text\"]; assert b[\"contents\"][0][\"parts\"][0][\"text\"] == \"ではまた\""'
open -a Terminal; sleep 3; front com.apple.Terminal
tools '{"name":"write_text","args":{"text":"touch '"$B"'/typed\necho done"}}'; ask "コマンドを書いて"; sleep 1
check "text with line breaks stays out of a terminal" '[ ! -e "$B/typed" ] && pbpaste | grep -q "echo done"'
pkill -x Terminal

echo "== The two keys"
front $TE; as_usual; sleep 0.5; N=$(requests)
afplay "$T/long.aiff" & PLAYER=$!; sleep 1
"$P" down 54 >/dev/null; sleep 0.8; "$P" command 8; sleep 0.4; "$P" up 54 >/dev/null; sleep 1.5
check "a shortcut with the assist key is not a request" '[ $(requests) = $N ]'
"$P" down 58 >/dev/null; sleep 0.8; "$P" down 54 >/dev/null; sleep 0.3; "$P" up 54 >/dev/null; sleep 1.4; "$P" up 58 >/dev/null; sleep 1.5
{ kill $PLAYER; wait $PLAYER; } 2>/dev/null
read -r _ _ secs _ _ <<<"$(spoken)"
check "the assist key does not cut a dictation short ($secs s)" '[ $(requests) = $((N + 2)) ] && python3 -c "import sys; sys.exit(not $secs > 1.3)"'

"$P" down 54 >/dev/null; sleep 0.8; "$P" click; sleep 0.4; "$P" up 54 >/dev/null; sleep 1.5
check "nor is a click with it" '[ $(requests) = $((N + 2)) ]'

echo "== NVIDIA"
start_app nvidia; front $TE; sleep 0.5; N=$(requests); ask "日報"
check "ran after listening only" '[ -e "$B/nippo.out" ] && [ $(($(requests) - N)) = 1 ]'
tools '{"name":"open_apps","args":{"names":["Calculator"]}},{"name":"write_text","args":{"text":"この文です。"}}'; N=$(requests); ask "電卓を出して、何か書いて"; sleep 1
check "one tool after the other" 'pgrep -x Calculator && [ $(($(requests) - N)) = 3 ] && tail -1 "$T/mock/log" | grep -q /nvidia/v1/chat'
check "the text is copied, as another app is in front now" '[ "$(pbpaste)" = "この文です。" ]'
tools '{"name":"write_text","args":{"text":"この文です。"}}'; front $TE; ask "何か書いて"
"$P" wait-text $TE "この文です。" 5 >/dev/null && ok "written by it" || bad "written by it"

echo "== An AI that knows no tools, and none at all"
echo no-tools >"$T/mock/mode"; start_app openrouter; front $TE; sleep 0.5
ask "何かして"; says "ツールコール"; mv "$B/nippo.out" "$B/third.out"; ask "日報"; says "「日報」が終わりました"
echo ok >"$T/mock/mode"; start_app off; front $TE; sleep 0.5
N=$(requests); ask "何かして"; says "整形のAIが「しない」"; check "nobody is asked" '[ $(($(requests) - N)) = 1 ]'
mv "$B/nippo.out" "$B/fourth.out"; ask "日報"; says "「日報」が終わりました"

echo "== Log"; applog | tail -60
check "nothing that was said is in the log" '! applog | grep -q "日報\|履歴\|検索\|電卓\|見積\|お礼\|りんご\|天気"'
echo "memory afterwards: $(mem "$(app_pid)")"
hears "日報"; "$P" down 54 >/dev/null; sleep 1; screencapture -x "$T/assist.png"; "$P" up 54 >/dev/null; sleep 1.2
screencapture -x "$T/assist-done.png"; show "$T/assist.png" "$T/assist-done.png" "$T/files.png"
stop_app; kill $MOCK
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
