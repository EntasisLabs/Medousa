#!/bin/sh
# Run the live wire contract with test memory or Apple Keychain storage.
# A fresh bundle ID isolates each run from previously paired apps.
set -eu
cd "$(dirname "$0")"
udid=${1:?Pass a booted arm64 iPhone simulator UDID}
case ${2:-wire} in
    wire) test=authorized_iroh_chat_and_uncertain_relaunch ;;
    keychain) test=authorized_iroh_chat_with_keychain ;;
    *) exit 2 ;;
esac
target=aarch64-apple-ios-sim
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
out=$(mktemp -d "$CARGO_TARGET_DIR/wire-test.XXXXXX")
bundle="org.medousa.wiretest.run$(uuidgen | tr -d '-' | tr '[:upper:]' '[:lower:]')"
cleanup() {
    xcrun simctl uninstall "$udid" "$bundle" >/dev/null 2>&1 || true
    rm -rf "$out"
}
trap cleanup EXIT
./cargo-local.sh test --locked --features wire-tests --test live_iroh --no-run --target "$target" --message-format json >"$out/build.jsonl"
binary=$(python3 - "$out/build.jsonl" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    item=json.loads(line)
    if item.get("executable") and item["target"]["name"] == "live_iroh":
        print(item["executable"])
PY
)
mkdir "$out/Test.app"
cp "$binary" "$out/Test.app/WireTest"
cp ios/Info.plist "$out/Test.app/Info.plist"
/usr/libexec/PlistBuddy -c "Set CFBundleIdentifier $bundle" -c 'Set CFBundleExecutable WireTest' "$out/Test.app/Info.plist"
xcrun simctl install "$udid" "$out/Test.app"
xcrun simctl launch --console "$udid" "$bundle" "$test" --test-threads=1 >"$out/result"
cat "$out/result"
grep -q 'test result: ok. 1 passed' "$out/result"
