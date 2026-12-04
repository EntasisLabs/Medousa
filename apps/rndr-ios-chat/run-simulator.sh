#!/bin/sh
set -eu
cd "$(dirname "$0")"
udid=${1:?Pass a booted arm64 iPhone simulator UDID}
app=$(./build-ios.sh aarch64-apple-ios-sim "${2:-fixture}")
bundle=$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$app/Info.plist")
xcrun simctl install "$udid" "$app"
xcrun simctl launch --terminate-running-process "$udid" "$bundle"
