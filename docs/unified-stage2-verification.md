# Unified Stage 2 verification

On 2026-12-30, macOS 26.1 arm64, Rust 1.100.1 and Node 26.0.0,
`feature/next-unified-stage2` combined [Stage 1](unified-stage1-verification.md)
(`ba58a5c6`) with four non-fast-forward merges in order.

| Input | Merge | Scope |
| --- | --- | --- |
| `ba1a0397` | `92c20396` | Resource proportionality policy |
| `fb0da693` | `a91975cd` | #223 scrollback worker, bounded reads and cancellation |
| `187d6dc1` | `374ef822` | E4 output cutover and E6 release profile |
| `0f62d77b` | `15fdc554` | T2/T3 recording, following, native and browser replay |

The libth gitlink is `a165ca0637c1ab2a72bfcd5d3c964e403e2c0a4d`.
Merge `c5dd2cf7` has parents `48717c19` and `27e346f8`. The only follow-up
is the HTML feature guard from `a107ddc6`. The writer emits Format 8
(`PNCH008`). Neither held tip (`261bc6e8` or libth `1d7e0e8d`) occurs in
its respective ancestry. All three direct FluiTTY pins and seven lockfile
sources resolve to `7d4856a19b18cb1891abb07954a652249d1378aa`.

## Reconciliation

- Cold refresh preserves the endpoint. The reconnect test explicitly
  invalidates it. Every output path passes the synchronous writer context.
- The C console attaches and drains after presentation. Both retained and
  borrowed sources commit through one Rust update. A new C ABI regression
  verifies a sparse A-to-Z edit with both bars visible. Restoring explicit
  playable bounds prevents a later source edit from expanding the simulation.
  A fresh opt-in console capture replayed all 546 packets in a separate probe.
- The reviewer authorization helper follows its AI feature. Scroll selection
  now checks 140% and the selected Thunderstorm entry in the current menu
  in place of the retired “Screen effect storm” label. Copy checks remain intact.

## Local results

- libth passed locked tests (260 passed, one ignored), strict all-targets
  Clippy with and without defaults, and a locked wasm32-unknown-unknown
  library build, both standalone and in the workspace.
- Strict locked all-targets Clippy passed for the workspace, app with
  `fx` and app with only `api-core`. Workspace library tests passed 757
  with five ignored. The focused FluiTTY run passed 37. `make -j8 test-fast`
  passed in 49.85 s. `make lint` took 0.50 s. Both Git diff checks passed.
- `make -j16 backmux backmux-test screen-test` passed. The staged release
  install matched the release executable and version, included both licenses,
  and was removed. The installed user binary was left alone.
- Normal and sanitized scroll cache runs passed. With a 300 ms read delay,
  maximum compositor times were 64 and 111 µs. Both ended with unchanged
  descriptor and thread counts. Scroll selection passed with effects off and on.
- The [checkpoint suite](../tests/test_behavior_checkpoint.sh) distinguished
  469 cells at 4,192 ms, verified reverse and continuation, and found zero
  mismatches in six Living Type variants. The 32 edits added 32,906 B.
  Console FluiTTY passed detached and opt-in. Native playback restored the
  first frame exactly after rendering 160 then 227 effect cells.
- Eight sender cases passed, including `test_agy_messages.py`. Interactive
  Todo, web listeners, web panel and A1–A3 access checks passed.
- Web tests passed 24/24, along with the Vite check build and Prettier.
  At 4,192 ms the production browser scaling test used three requests and
  10,528 response bytes for both 6,837,583 B and 58,099,010 B archives.
  Reported reads were 3,417,553 and 3,417,681 B. Chromium restored identical
  pixels for both winds after seeking from 4,192 to 4,256 ms and back.

## Limits

The six existing [Backmux size exceptions](../scripts/lint_lines.allow)
remain above 600 lines. None grew. The largest libth Rust or C header file
has 498 lines. Four unchanged libth web scripts exceed 500 lines
(`pinot_step.js`, `pinot_reader.js`, `pinot_codec.js`, `monitor.js`).
Apple ld warned about 26.2 objects targeting 26.0. Cargo reported a missing
libLLVM runtime for rust-objcopy during release build-script stripping.
Physical Mac LAN pairing (#198), public tunnel and ChatGPT acceptance (#202)
remain external. This run did not repeat the independent Blood or engine gates.
