#!/bin/sh
# Produce the app bundle for the selected target. Device signing belongs to the operator.
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export IPHONEOS_DEPLOYMENT_TARGET=16.1
target=${1:?Pass aarch64-apple-ios or aarch64-apple-ios-sim}
case "$target" in aarch64-apple-ios|aarch64-apple-ios-sim) ;; *) exit 2 ;; esac
case ${2:-fixture} in
    fixture) bundle=org.medousa.fixture-chat; set -- ;;
    live) bundle=org.medousa.rndr-chat; set -- --features live ;;
    *) echo 'Choose fixture or live' >&2; exit 2 ;;
esac
./cargo-local.sh build --locked --target "$target" "$@"
out="$CARGO_TARGET_DIR/$target/debug"
app="$out/$bundle/Medousa.app"
mkdir -p "$app"
cp ios/Info.plist "$app/"
/usr/libexec/PlistBuddy -c "Set CFBundleIdentifier $bundle" "$app/Info.plist"
cp -c "$out/medousa-fixture-chat" "$app/medousa-fixture-chat" 2>/dev/null || cp "$out/medousa-fixture-chat" "$app/"
echo "$app"
