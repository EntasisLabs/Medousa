# Tall-message viewport experiment

Build 3 baseline: `c6e3e0d520eeb5897851f3e34e2c8c3a2b233809`.
Both arms use RNDR `8ff42932f428ac251104386b79b85d7ad823049a`.
The A/B test switches only between the build 3 opaque transcript masks and
per-entity clips (with those masks removed). Body rectangles, retained layout,
scroll index, and cache warming are otherwise identical. The fixture mixes
wrapped Markdown source, URLs, accents, RTL, and emoji in one message; this app
uses plain `Label`s, not interactive Markdown links.

## Reproduce

From this directory, with an arm64 iPhone simulator already booted:

```sh
UDID=34B1D589-E5C3-49F8-85DA-983A39C04071
./cargo-local.sh test --offline --locked --target aarch64-apple-ios-sim \
  --bin medousa-fixture-chat --no-run
# Use the executable Cargo prints; make its path absolute.
for run in 1 2 3; do
  xcrun simctl spawn "$UDID" "$BIN" viewport_clip_bounds_tall_transcript_geometry --nocapture
done
CARGO_NET_OFFLINE=true ./test-simulator.sh "$UDID" fixture
CARGO_NET_OFFLINE=true ./build-ios.sh aarch64-apple-ios live
CARGO_NET_OFFLINE=true ./build-ios.sh aarch64-apple-ios fixture
```

The isolated CPU test drives 96 positions in the tall body, 256 positions
across both edges with immediate reversal, and 96 positions over short rows.
`total` includes chat scroll reconciliation and `rndr::frame`. `Text` is part
of `Update`, not a cost to add to it. Quad counts are pre-upload work proxies.
There is no native input queue, surface acquire, Metal, or vsync in this test.
The separate XCTest exercises real touches. The Xcode Animation Hitches probe
against the simulator returned `Hitches is not supported on this platform`.

## Results on the iPhone 18 Pro simulator (iOS 27.0)

Total CPU wall time, milliseconds; each cell is the median of the three run
percentiles. Run 3 overlapped a local fixture compile, so its edge tails were
substantially noisier. Geometry counts matched in all three runs.

| Gesture | Quads, opaque → clip | p50 | p95 | p99 |
|---|---:|---:|---:|---:|
| Inside tall body | 773,376 → 50,312 | 10.58 → 10.16 | 11.60 → 11.20 | 13.20 → 12.47 |
| Enter, exit, reverse | 1,157,412 → 131,680 | 12.10 → 11.60 | 14.04 → 12.95 | 17.21 → 15.50 |
| Short-row control | 65,507 → 50,054 | 1.42 → 1.35 | 2.75 → 2.69 | 8.03 → 7.90 |

In the steady sweep, paint p95 was 0.87–0.95 ms with masks and
0.47–0.53 ms with clips; text p50 remained about 6.5 ms and both arms shaped
zero new layouts. Boundary shape counts varied under load; do not attribute
that variance to clipping. Total p99 did not improve in every comparison.
Raw local logs: `evidence/tall-viewport/proxy-{1,2,3}.log`.

## Pinned renderer findings and next framework change

- `rndr_core/src/app.rs` runs layout then the text stage. In
  `rndr_core/src/font.rs::shape_labels`, a matching layout key bypasses shaping
  but still constructs/hashes the source key and calls `touch_lines`.
  `rndr_render/src/text/mod.rs` stores a `CachedLine.keys` vector populated per
  glyph occurrence. A cache hit touches/pins atlas entries in both atlases;
  `text/atlas.rs` loops over the keys. Clip does not change any of this. Verify
  with counters, then deduplicate keys **once at cache-entry construction** so
  each entry holds one ref per unique glyph key in the coverage/color atlas.
  Keep touch/ref/release symmetric across alternating frames, invalidation and
  atlas rebuild. Check normal/emoji glyphs, repeated glyphs, different scale and
  fonts, atlas pressure, eviction and immediate re-entry. If text still dominates,
  profile source-key construction separately before adding a dirty-layout fast path.
- `rndr_paint/src/lib.rs::push_label` walks the full positioned-glyph list,
  computes snapped bounds, and calls `push`. `rect_hits_clip` rejects nonintersecting
  geometry before `Quad` append. That saves CPU append work and downstream
  instance bytes (`rndr_render/src/gpu.rs`, `QuadUpload`), but does not skip the
  glyph traversal; the shader still handles partial-edge fragments. If paint
  remains material after atlas optimization, index retained glyph ranges by
  vertical ink extent and visit only intersecting ranges, with conservative
  fallback for custom layouts. Preserve shaping, draw order, glyph overhangs,
  selection/hit geometry, and correctness for RTL, emoji, and wrapped lines.
- `rndr_render/src/lib.rs` requests native redraw on touch move. The chat
  collects touches in RNDR input and applies the new scroll in the host callback,
  which requests another redraw when the scene changed. There is no new timer
  or scheduling change here. `FrameStage::{Redraw, InputToRedraw,
  InputToPresent}` (stage variants) can help attribute native CPU delays, but
  CPU present return is not a display refresh. Correlate with a device trace
  before changing scheduling or claiming dropped frames.

## Remaining physical check

In a later authorized device session, sign both fixture builds for the same iPhone 15
(build 3 control is fixture-only commit `dbfd7bdc6e07f3c05972d3f02b265e3d519c4bdb`). Run each with `MEDOUSA_FIXTURE=tall-message` via the launch scheme,
with identical settings and no keyboard. Tap Connect fixture → Workshop chat.
Record three runs per build: steady drag well inside the tall message, cross each
edge in both directions, then reverse without lifting. Repeat with `long-transcript`
for the short-row control. Capture Instruments Animation Hitches plus native redraw,
input-to-present, and Metal/quad-upload timings where available. Compare p95/p99 and
missed refreshes per gesture, not against CPU-only simulator timings. Verify no bleed
into chrome, Back and Earlier messages taps, keyboard bounds, pagination anchoring
and bottom-follow during a stream. Repeat on the original live chat; the fixture
cannot reproduce its exact glyph mix, stream rate, or device scheduling.
