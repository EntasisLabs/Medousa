#!/bin/sh
set -eu
cd "$(dirname "$0")"
udid=${1:?Pass a booted arm64 iPhone simulator UDID}
case ${2:-fixture} in
    fixture) suite=ChatTests ;;
    live) suite=LiveSetupTests ;;
    *) exit 2 ;;
esac
./run-simulator.sh "$udid" "${2:-fixture}"
xcodegen generate --spec project.yml
out="evidence/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$out"
xcodebuild -project FixtureUI.xcodeproj -scheme FixtureUI \
  -destination "platform=iOS Simulator,id=$udid" -parallel-testing-enabled NO \
  -only-testing:"FixtureUI/$suite" -derivedDataPath target/UITests -resultBundlePath "$out/Chat.xcresult" test
xcrun xcresulttool export attachments --path "$out/Chat.xcresult" --output-path "$out/screens"
