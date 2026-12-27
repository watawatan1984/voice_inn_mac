#!/bin/bash
# Local recognition with real models: download, accuracy, time and memory.
. "$(dirname "$0")/lib.sh"
W="$APP/Contents/MacOS/voice-in-whisper"
M="$T/data/voice-in/models"; mkdir -p "$M"
URL=https://huggingface.co/ggerganov/whisper.cpp/resolve/main
TE=com.apple.TextEdit
HINT="あなたは一流のプロの文字起こし専門家です。音声入力による日本語の文字起こしです。"
build_probe; audio_loopback; start_mock
for s in kTCCServiceMicrophone kTCCServiceListenEvent kTCCServiceAccessibility kTCCServicePostEvent; do grant $s; done
afconvert -f WAVE -d LEI16@16000 -c 1 "$T/voice.aiff" "$T/voice.wav"
python3 -c "import wave,sys; w=wave.open('$T/voice.wav'); open('$T/voice.pcm','wb').write(w.readframes(w.getnframes()))"

for m in small-q5_1 large-v3-turbo-q5_0; do
  echo "== $m"
  "$W" download $URL/ggml-$m.bin "$M/ggml-$m.bin" | tail -1
  check "downloaded" '[ -s "$M/ggml-$m.bin" ]'
  for gpu in 1 0; do
    for _ in 1 2; do
      /usr/bin/time -l "$W" transcribe --model "$M/ggml-$m.bin" --gpu $gpu --language ja --prompt "$HINT" <"$T/voice.pcm" >"$T/out" 2>"$T/time"
      echo "gpu $gpu: $(cat "$T/out") | $(awk '/real/{print $1" s"} /peak memory/{printf "%d MB peak ", $1/1048576}' "$T/time" | tr '\n' ' ')"
    done
    check "it understood ($m, gpu $gpu)" 'grep -q "スクリプト" "$T/out"'
  done
done

echo "== What the app itself recorded"
start_app gemini; editor; "$P" down 58 >/dev/null; sleep 0.3; afplay "$T/voice.aiff" & sleep 5.8; "$P" up 58 >/dev/null; sleep 2
python3 -c "open('$T/app.pcm','wb').write(open('$T/mock/last.wav','rb').read()[44:])"
for m in small-q5_1 large-v3-turbo-q5_0; do
  "$W" transcribe --model "$M/ggml-$m.bin" --gpu 0 --language ja --prompt "$HINT" <"$T/app.pcm" | tee "$T/out"
done
check "understood" 'grep -q "Python.*GitHub" "$T/out"'

echo "== In the app"
mkdir -p "$T/config/voice-in"; echo '{"local": {"model_size": "large-v3-turbo", "device": "cpu", "compute_type": "int8"}}' >"$T/config/voice-in/settings.json"
start_app local; editor
"$P" down 58 >/dev/null; afplay "$T/voice.aiff" & sleep 4; ps -axo rss,comm | grep voice-in; sleep 1.5; UP=$("$P" up 58)
AT=$("$P" wait-text $TE スクリプト 40) && ok "text pasted into TextEdit" || bad "text pasted into TextEdit"
echo "release to text: $((AT - UP)) ms: $("$P" text $TE)"
sleep 1; check "nothing is left running" '! pgrep -x voice-in-whisper'
echo "app afterwards: $(mem "$(app_pid)")"
speak 0.1 quiet; sleep 1; check "a dropped recording ends its helper too" '! pgrep -x voice-in-whisper'
applog | tail -8; stop_app; kill $MOCK
echo "$PASS passed, $FAIL failed"; [ $FAIL = 0 ]
