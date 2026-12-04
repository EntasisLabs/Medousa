#!/bin/sh
set -eu
cd "$(dirname "$0")"
udid=${1:?Pass a booted arm64 iPhone simulator UDID}
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export IPHONEOS_DEPLOYMENT_TARGET=16.1
target=aarch64-apple-ios-sim
./cargo-local.sh build --locked --target "$target"
out="$CARGO_TARGET_DIR/$target/debug"
mkdir -p "$out/Medousa.app"
cp ios/Info.plist "$out/Medousa.app/"
cp "$out/medousa-fixture-chat" "$out/Medousa.app/"
xcrun simctl install "$udid" "$out/Medousa.app"
xcrun simctl launch --terminate-running-process "$udid" org.medousa.fixture-chat
