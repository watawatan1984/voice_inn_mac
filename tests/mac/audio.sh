#!/bin/bash
. "$(dirname "$0")/lib.sh"
swiftc tests/mac/taps.swift -o "$T/taps" 2>&1 | grep error
osascript -e 'set volume output volume 100'
say -v Kyoko -o "$T/voice.aiff" "えーっと、パイソンでスクリプトを書いて、ギットハブにプッシュしてください。"
for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$HOME/Library/Application Support/com.apple.TCC/TCC.db"; do echo "$db"; sudo sqlite3 "$db" "select service,client,client_type,auth_value from access"; done
show_() { for w in with without; do echo "-- $1 $w"; afplay "$T/voice.aiff" & "$T/taps" $w; wait; done; }
show_ before
tcc "INSERT OR REPLACE INTO access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier_type,indirect_object_identifier,flags) SELECT 'kTCCServiceAudioCapture',client,client_type,2,4,1,0,'UNUSED',0 FROM access WHERE client_type=1 GROUP BY client;"
sudo killall tccd; sleep 1
show_ granted
log show --last 1m --predicate 'subsystem == "com.apple.TCC" AND eventMessage CONTAINS "AudioCapture"' --style compact | cut -c1-300 | tail -15
