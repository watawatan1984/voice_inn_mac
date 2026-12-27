#!/bin/bash
# Builds "dist/Voice In.app".
#   --install     also copies it to /Applications and starts it
#   --universal   Apple Silicon and Intel in one app
#   --no-local    leaves out the local speech recognition (needs no cmake)
set -euo pipefail
cd "$(dirname "$0")/.."

install=0 universal=0 local=1
for a in "$@"; do
  case "$a" in
    --install) install=1 ;;
    --universal) universal=1 ;;
    --no-local) local=0 ;;
    *) sed -n '2,5p' "$0"; exit 2 ;;
  esac
done

if [ "$(uname)" != Darwin ]; then echo "This needs a Mac." >&2; exit 1; fi
if ! command -v cargo >/dev/null; then
  echo "Rust が必要です: https://rustup.rs" >&2; exit 1
fi
if [ $local = 1 ] && ! command -v cmake >/dev/null; then
  echo "cmake が無いため、ローカル認識を外して作ります（必要なら brew install cmake のあとに再実行）。" >&2
  local=0
fi

export MACOSX_DEPLOYMENT_TARGET=12.0
packages=(-p voice-in)
if [ $local = 1 ]; then packages+=(-p voice-in-whisper); fi
targets=("$(rustc -vV | sed -n 's/^host: //p')")
if [ $universal = 1 ]; then
  targets=(aarch64-apple-darwin x86_64-apple-darwin)
  rustup target add "${targets[@]}"
fi
for t in "${targets[@]}"; do
  cargo build --release --locked --target "$t" "${packages[@]}"
done

app="dist/Voice In.app"
rm -rf "dist/Voice In.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
sed "s/@VERSION@/$version/g" assets/Info.plist > "$app/Contents/Info.plist"
cp assets/AppIcon.icns "$app/Contents/Resources/"
bins=(voice-in)
if [ $local = 1 ]; then bins+=(voice-in-whisper); fi
for b in "${bins[@]}"; do
  files=()
  for t in "${targets[@]}"; do files+=("target/$t/release/$b"); done
  lipo -create "${files[@]}" -output "$app/Contents/MacOS/$b"
done

# macOS ties permissions to the signature. With your own signing certificate
# (VOICEIN_SIGN_ID) they survive an update; with an ad-hoc signature they have
# to be given again after each build.
id="${VOICEIN_SIGN_ID:--}"
if [ $local = 1 ]; then
  codesign --force --sign "$id" --options runtime --identifier com.watawatan1984.voice-in.whisper "$app/Contents/MacOS/voice-in-whisper"
fi
# The hardened runtime keeps other programs from putting code of theirs into
# this one, which may use the microphone and press keys.
codesign --force --sign "$id" --options runtime --entitlements assets/entitlements.plist "$app"
codesign --verify --strict "$app"
echo "できました: $app"

if [ $install = 1 ]; then
  # The old one goes only once the new one is there in full.
  new="/Applications/.Voice In.new"
  rm -rf "/Applications/.Voice In.new"
  cp -R "$app" "$new"
  pkill -x voice-in || true
  rm -rf "/Applications/Voice In.app"
  mv "$new" "/Applications/Voice In.app"
  open "/Applications/Voice In.app"
fi
