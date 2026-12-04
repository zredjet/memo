#!/usr/bin/env bash
# macOS の .app バンドル（Shitagaki.app）を作る（docs/DECISIONS.md D39）。
# Finder の「このアプリケーションで開く」と Dock へのドロップには、バンドルが要る。
#
#   scripts/make-app.sh            リリースビルドから target/release/Shitagaki.app を作る
#   scripts/make-app.sh --debug    デバッグビルドから target/debug/Shitagaki.app を作る
#
# ad-hoc 署名だけをする（Developer ID の署名と公証はしない。docs/DECISIONS.md D41）。配る zip は scripts/package.py が作る。
# 一度起動するか `open -a` で開くと、Finder の「このアプリケーションで開く」に出るようになる。
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ "$(uname)" != "Darwin" ]]; then
    echo "macOS で実行してください" >&2
    exit 1
fi

profile=release
build_flags=(--release)
if [[ "${1:-}" == "--debug" ]]; then
    profile=debug
    build_flags=()
fi

cargo build "${build_flags[@]}" -p memo-app
# 例: path+file:///.../crates/app#memo-app@0.1.0 → 0.1.0
version="$(cargo pkgid -p memo-app | sed 's/.*[#@]//')"

app="target/$profile/Shitagaki.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
sed "s/@VERSION@/$version/g" crates/app/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" > /dev/null
cp "target/$profile/shitagaki" "$app/Contents/MacOS/shitagaki"
cp crates/app/icons/Shitagaki.icns "$app/Contents/Resources/Shitagaki.icns"
codesign --force --sign - "$app" 2> /dev/null
echo "$app"
