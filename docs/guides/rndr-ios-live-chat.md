# Try RNDR iPhone chat over Iroh

The live RNDR build pairs with one Medousa workshop. Use an authorized test workshop with an existing text chat, working inference and an Iroh gateway. The phone uses the signed ticket for every workshop request. The workshop's advertised HTTP origin is never dialed.

## Build and pair

From the `native-mobile` checkout, point the build at a local RNDR checkout containing commit `8ff42932f428ac251104386b79b85d7ad823049a`. The build wrapper resolves the Git dependency for this command.

```sh
cd ~/medousa/native-mobile
export RNDR_REPO="$HOME/rndr"
./build-ios.sh aarch64-apple-ios live
```

The command prints the path to `Medousa.app` for bundle ID `org.medousa.rndr-chat`. Install it through your authorized development-device workflow with access to the app's own Keychain group. For an arm64 simulator, use `./run-simulator.sh "$UDID" live`. The fixture build has its own bundle ID and remains the default. [Fixture instructions](rndr-ios-fixture-chat.md)

1. In the test workshop, generate a fresh **full** pairing invite. Keep the link private. The compact invite lacks the signed Iroh ticket required for this flow.
2. On the phone, tap **Pair workshop**, paste the link into the secure field and tap **Pair**. Authenticated health pins the workshop authority. The app stores the signing seed and workshop grant in device-only, unlocked Keychain items. Keychain failure surfaces a storage error.
3. Open an existing chat. Scroll the list or transcript to reach **More chats** or **Earlier messages**. Enter a test prompt and tap **Send** once.
4. If delivery becomes unknown, review the workshop history. Select **Reviewed - allow new message** only when ready to make a new submission. Equal text from another device cannot identify the lost receipt.

The app journals each intent before admission. It saves an accepted turn ID, stream sequence and projected text so a reconnect can replay from a known position. Resume verifies authority, reads active tickets on either side of the history read, and follows the known turn or displays settled history. A path change interrupts the current phone request and triggers the same read-only recovery.

## Controlled verification

From the app directory, run the following commands against a booted arm64 iPhone simulator.

```sh
./cargo-local.sh test --locked --features wire-tests
./test-live-simulator.sh "$UDID" wire
./test-live-simulator.sh "$UDID" keychain
./test-simulator.sh "$UDID" live
```

The wire test starts a disposable, loopback-bound QUIC peer, issues a signed profile-bound invite and verifies phone proofs. It rejects a tampered invite, forces bearer rotation, replays a boundary event after suspension, and drops a response after admitting a second deliberate send. The peer checks the admission count on controller recreation. All workshop traffic uses the live SDK transport. Only the test executable can select its in-memory credentials. The Keychain variant exercises the same operations through Apple's storage API in an isolated simulator bundle. A raw simulator executable may return `errSecMissingEntitlement` (OSStatus `-34018`). Use the Keychain result separately when qualifying an app built for a device.

## Physical iPhone cellular handoff

1. Use a fresh app container and Keychain group or a dedicated test device. Enable `MEDOUSA_CHAT_DIAGNOSTICS=1` in the app's launch environment to log operation names, selected path and diagnostic sequence numbers. Keep invites, prompts, seeds and tokens out of evidence.
2. Turn off Wi-Fi and any VPN that can reach the workshop LAN. Confirm cellular data is active. Pair with the full invite, list chats, open a known session and compare the authority on the workshop. Record the Iroh attempts for pairing, health, list and history.
3. Send one identifiable test prompt. Verify exactly one admission on the workshop and incremental text on the phone. Press Home during streaming. Resume once while the turn is still active. Repeat with a new intentional send that completes while away, then cold-launch the app. Verify the same session and one completed reply per admitted turn. The key and grant should survive relaunch.
4. On the test workshop, expire the bearer while keeping the grant active. Confirm a challenge, one signed refresh and a successful read. Revoke the test grant separately and verify that the app requests pairing.
5. Interrupt the Iroh path after a deliberate send but before its receipt reaches the phone. Restore connectivity. Check that **Delivery unknown** survives relaunch and that reviewing history produces zero extra admissions. Disable the test Iroh gateway completely as a negative control and request a read. Expect **Offline** and zero alternative route attempts.
6. Collect operation counts, workshop admission counts and the Iroh path for the run. A cellular direct or relay path can pass the off-LAN check. Claim relay coverage only when diagnostics show a selected relay path.
