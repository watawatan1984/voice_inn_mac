#!/bin/bash
. "$(dirname "$0")/lib.sh"
build_probe; audio_loopback
system_profiler SPAudioDataType | head -60
log show --last 1m --predicate 'process == "coreaudiod" OR process CONTAINS "Driver"' --style compact 2>/dev/null | grep -i -E 'loopback|voice' | cut -c1-300 | tail -20
