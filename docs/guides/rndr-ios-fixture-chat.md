# Try the RNDR iPhone chat fixture

This developer demo runs as a separate Medousa app on an arm64 iPhone simulator. A local fixture supplies the workshop, conversations and replies. Use synthetic messages. The simulator retains fixture history and your draft between launches.

## Run the demo

Use Xcode with a booted iPhone simulator, the Rust `aarch64-apple-ios-sim` target, and a local RNDR repository containing lane A's commit. The screen tests also use XcodeGen. From the Medousa repository root, run the following commands with your booted device's UDID.

```sh
cd apps/rndr-ios-chat
export RNDR_REPO="$HOME/rndr"
xcrun simctl list devices booted
UDID=your-booted-iphone-udid
./run-simulator.sh "$UDID"
```

Tap **Connect fixture**, open **Workshop chat**, and drag the transcript down to read older messages. Tap **Earlier messages** at the top to fetch the preceding page. Tap **Message**, enter some text, and tap **Send**. The demo replies with “hello” in two pieces. Press Home and reopen Medousa to return to the selected chat.

## Try a recovery case

The default fixture is `normal`. Select another script at launch. Use a fresh run ID to start a new fixture, then reuse that ID to test recovery of the same conversation.

```sh
export SIMCTL_CHILD_MEDOUSA_FIXTURE=lost-ack
export SIMCTL_CHILD_MEDOUSA_FIXTURE_RUN="$(uuidgen)"
xcrun simctl launch --terminate-running-process "$UDID" org.medousa.fixture-chat
```

| Script | What to try |
|---|---|
| `pages` | Connect, refresh the empty chat list, load the second list page, then open the chat and fetch overlapping history. |
| `replay` | Send, wait for “hel” and **Offline**, then tap **Reconnect**. The fixture redelivers the last sequence. The transcript finishes with one “hello”. |
| `away` | Send and press Home while “hel” is visible. The fixture commits the reply during suspension. Reopen the app to read the completed history. |
| `lost-ack` | Send and look for **Delivery unknown**. Tap **Review workshop history**, or relaunch with the same run ID. A second device contributed identical text. The intent stays uncertain. **Reviewed - allow new message** unlocks the composer. A new message requires a new submission. |
| `expired`, `revoked`, `wrong-authority` | Exercise a synthetic grant refresh, a revoked grant, or a changed workshop identity. The last two require explicit fixture pairing. |
| `invalid`, `dial`, `denied`, `missing-ticket` | Observe an invalid fixture invite, a retryable connection failure, denial for one chat, or a missing stream. **Check history** reads the active ticket and history. |

## Reproduce the checks

```sh
./cargo-local.sh test --locked
./cargo-local.sh clippy --locked --target aarch64-apple-ios-sim --all-targets -- -D warnings
./test-simulator.sh "$UDID"
```

XCTest locates RNDR text in screenshots, taps its screen coordinates, drags history, types in the UIKit field, and checks the field and Send button against the visible keyboard frame. Each run writes an XCTest result bundle and screenshot attachments beneath `apps/rndr-ios-chat/evidence/`.

## Source and integration notes

Medousa's starting revision is `a95820d1254555a1bd3d5829a23098adfce2d93b`. The fixture contract was copied byte-for-byte from the uncommitted document in lane B's RNDR iOS chat checkout at that revision. Its SHA-256 is `88a06140c48a6f80bf61d36f87b55e36be79bf9e1db731e3fa13f834223235b9`. [Fixture contract](../../architecture/rndr-ios-remote-chat.md)

The app manifest and lockfile pin RNDR to `8ff42932f428ac251104386b79b85d7ad823049a` from `worktree/rndr-ios-platform-smoke`. The app uses A's single-scene manifest pattern, UIKit window handle and logical-point input. The build wrapper resolves the public Git URL against `RNDR_REPO` for that command only. A local commit is sufficient. [App files](../../apps/rndr-ios-chat/)

The Rust controller consumes the shared session, history, ticket and v3 event types through a synchronous, stepped fixture port. The phone journal saves the scoped selection, draft, intent ID, receipt and projected segments with their cursor. The synthetic workshop has its own state. Only an explicit submit calls admission. Recovery reads the active tickets and authoritative history. [Client boundary](../../apps/rndr-ios-chat/src/client.rs) · [Chat controller](../../apps/rndr-ios-chat/src/chat.rs)

B's live adapter still needs asynchronous pairing, authenticated health and stream recovery on a worker, credential storage, refresh and Iroh-only transport. Marshal results back to the UI with their pairing, selection and subscription identities. Qualify real recovery, including tickets that take time to become stream-ready and terminal failure outcomes, on an authorized off-LAN phone.

The UIKit composer is a single-line field anchored to the keyboard layout guide. RNDR owns navigation, touch scrolling and the transcript. The simulator checks cover basic text entry and portrait keyboard geometry. Marked-text IME composition, selection, dictation, full Dynamic Type layout and VoiceOver traversal need separate qualification. RNDR transcript rows and controls currently have no iOS accessibility elements.
