# Backmux Blood-Core Migration Handoff

## 1. Branch, Milestones & Build/Test Commands

- **Worktree:** `/Users/rich/backmux-wt-blood-core` (leaves `/Users/rich/backmux` `dev` and `~/.local/bin/backmux` untouched)
- **Branch:** `feature/blood-core-migration`
- **Protected paths (untouched):** `AGENTS.md`, `DESIGN.md`, `Makefile`, `scripts/ci.sh`, `crates/libth` submodule

### Milestone Commits
| Milestone | Commit | Summary |
| --- | --- | --- |
| **Milestone 1** | `4cc948f1` | `bm_blood_main` executable entry point, `backmux-app` pure layout/compositor/UI state machines (`zones_cabi`, `float_host`, `zoom_peek`, `viewport`, `zoom_motion`, `compositor_wait`, `agy_delivery`), pure-Blood 47-harness SVG Braille watermarks (`blood/watermark`, `resvg` removed), unified 16-package `blood/` workspace + `bt --selftest`. |
| **Milestone 2** | `56722fde` | Live VT parser & screen grid cutover (`blood/vt` with all 6 hooks + `blood/screen` `HostVtScreen` via `src/screen/screen_blood.c`, `s->vt == NULL` in `backmux`), `blood/vault` `BMV1` crypto + streaming Aho-Corasick `MaskStream` (`aho-corasick` removed from `crates/backmux`), `blood/pinot` v8 `1-bit/row/beat` center-out search + clean VT log extraction, `@indirect` `BmHostFns` (zero unresolved host symbols in `libbackmux_blood_cabi.a`). |
| **Milestone 3** | `95947a05` | Canonical Pinot v8 (`rle_v8`, `logical_v8`, `canonical_v8`) alignment, Gate 1 4-workload head-to-head benchmark (`crates/backmux/tests/gate1_pinot_benchmark.rs`), single-parser `BrokerTap` cutover (`BloodTapCore` + `BloodChunkWriter` in `crates/backmux/src/pinot_blood_writer.rs`, retiring `libth::HolderCore` and `th::pinot::chunks::ChunkWriter` from `BrokerTap`), 4 paste/clipboard fixes, and `RIS` (`\033c`) `hooks_enabled` preservation fix. |
| **Wave 4** | *(working tree)* | Retired legacy FluiTTY V1+V2 scene effects, `crates/backmux-weather`, and `comp_capture.rs` `libth::HolderCore` capture (keeping lean zero-dep ANSI presenter + inert CLI/config stubs); shipped Blood receiving-side Display Modes 1/2/3 (`blood/receiver/src/{cell_wrap,cell_projection}.blood` + `src/console/mux_display_mode.c`) with auto Mode 3 @ `160×48` on detected LLM harnesses (direct & dynamic in-shell), hanging-gutter copy-seam stripping, bidirectional spatial fill collapse/expansion + left-priority ellipsis, live prompt wrapping, and `O(1)` mouse hit-test inversion; retired last production `th::pinot::chunks::ChunkWriter` caller in `crates/backmux/src/holder/wss_client.rs` onto `BloodChunkWriter` + `BloodTapCore`. |

### Toolchain, Build & Test Commands
```bash
export PATH="$HOME/.rustup/toolchains/1.100.1-aarch64-apple-darwin/bin:$HOME/.blood/bin:/opt/homebrew/bin:$PATH"

# Blood check / lint (~45 ms) + full Blood workspace test suite (566/566)
cd /Users/rich/backmux-wt-blood-core/blood && blood check && blood lint && blood test

# IMPORTANT: Makefile watches crates/**/*.rs, not blood/**/*.blood.
# After any .blood-only edit, touch build.rs before invoking make:
touch /Users/rich/backmux-wt-blood-core/crates/backmux/build.rs

# Repo lint + fast test gate (always scrub enclosing BACKMUX_* env vars)
cd /Users/rich/backmux-wt-blood-core
make lint
env -u BACKMUX_ID -u BACKMUX_STORE -u BACKMUX_DETACHED_RESTART -u BACKMUX_HOME -u XDG_STATE_HOME \
  make CARGO_PROFILE=dev-fast test-fast

# Release build + atomic user install & verification
make backmux CARGO_PROFILE=release
make install PREFIX="$HOME/.local"
cmp ./backmux "$HOME/.local/bin/backmux" && backmux --version && backmux bt --selftest
```

---

## 2. Architecture Matrix (Single-Path Blood vs. Remaining Rust/C)

### Single-Path Blood (`blood/` — 89,696 LOC across 16 packages, 566/566 tests, 0 lint findings)
| Subsystem | Active Blood Path | Replaced Legacy Path |
| --- | --- | --- |
| Entry point & CLI bootstrap | `blood/cabi` (`bm_blood_main`) + `blood/app` | Rust `main` entry |
| Layout, floats, zoom, viewport, Agy delivery | `blood/map`, `blood/console`, `blood/receiver` | 9 Rust modules in `crates/backmux-app` |
| Harness SVG Braille watermarks | `blood/watermark` (47 offline icons) | `resvg` + `usvg` + `tiny-skia` (7 crates) |
| Secret vault & streaming PTY masker | `blood/vault` (`BMV1` linear `Secret<[u8; 32]>` + Aho-Corasick `MaskStream` via `bm_blood_vault_*` / `bm_blood_mask_*`) | Rust `hkdf`/`chacha20poly1305` + `aho-corasick` |
| Live VT emulator & screen grid | `blood/vt` (all 6 hooks) + `blood/screen` (`HostVtScreen` via `src/screen/screen_blood.c`) | Vendored C `third_party/libvterm` (`s->vt == NULL` in `backmux`) |
| Live Pinot v8 recording & `PNSTRM02` stream | `blood/pinot` (`rle_v8`, `logical_v8`, `canonical_v8`, `row_bitmap`, `clean_log`) -> `BloodTapCore` + `BloodChunkWriter` in `BrokerTap` & `wss_client.rs` | `libth::HolderCore` + `th::pinot::chunks::ChunkWriter` (zero production `ChunkWriter` callers remain) |
| Receiving-side Display Modes (1/2/3) | `blood/receiver` (`cell_wrap`, `cell_projection`) + `blood/cabi` (`display_modes_abi`) -> `src/console/mux_display_mode.c` | Legacy FluiTTY V1+V2 scene effects, `crates/backmux-weather`, and `comp_capture.rs` |
| Behavioral transport | `blood/behavioral_transport` (`backmux bt --selftest`) | Native Blood subsystem |

### Remaining Rust Platform (`crates/backmux`, `crates/backmux-app`)
- **Platform orchestration (intentionally intact):** MCP & A2A servers, `backmux todo` / SQLite + FTS5 / personas / supervisor / LAN peer mesh, lean zero-dep ANSI presenter (`crates/backmux-app/src/fluitty/`), Button Manager, and `web/` Axum server.
- **Remaining Rust `crates/libth` (`th::pinot`) callers:**
  - Remote WSS shim cord & web cord: `crates/backmux/src/holder/wss_client.rs` (`HolderCore`/`SpoolDir` only; `out_path` chunk writing now uses `BloodChunkWriter` + `BloodTapCore`), `crates/backmux/src/web/{cord_registry.rs,cord_ws.rs,cord_history.rs}`
  - Web export / live player section: `crates/backmux/src/web/{term_export.rs,term_ui.rs}`
  - Archive/recording readers: `crates/backmux/src/api/recording/source.rs`, `crates/backmux/src/console_search/extract.rs` (archive fallback; `PNCH008`, `strip_ansi`, and `extract_log_file` already run in Blood)
  - Shared `PNSTRM02` wire/input helpers (`WireFrame`, `encode_key`/`encode_paste`/`route_mouse_stateful`) imported by `crates/backmux/src/pinot_blood_writer.rs`

### Remaining C Surfaces (`src/` + `include/` — 89,951 LOC) & Exact C `crates/libth` Callers
- **Process/broker/PTY/store/TUI shell:** `src/core/`, `src/platform/`, `src/store/`, `src/term/`, `src/console/`, `src/runtime/`. (`third_party/libvterm` is linked only into standalone `backmux-shim` and C unit tests `screen-test`/`marks-test`.)
- **Exact C callers still linking `crates/libth` (`#include "th_rec.h"`):**
  - **Run index writer (`.runs`):** `src/console/record.c`, `src/console/record_archive.c` (`th_writer_*`, `th_begin_run`)
  - **Pinot `.pinot` playback & VCR reader (`th_play_*`, `th_reader_*`, `th_state_*`):** `src/viewer/archive_moves.c`, `src/viewer/archive.c`, `src/viewer/archive_replay.c`, `src/viewer/archive_html.c`, `src/viewer/archive_tty.c`, `src/console/recording_player.c`, `src/console/mux_play.c`, `src/console/mux_play_async.c`, `src/console/mux_th.c`, `src/console/play_agent.c`, `src/runtime/manager_recording.c`, `src/runtime/screen_output.c`, `src/runtime/linked_files.c`, `src/screen/history_frame.c`
  - **Async cold scrollback worker (`th_scroll_*`):** `src/console/mux_scroll.c`, `src/console/mux_scroll_cache.c`, `src/console/mux_scroll_live.c`
  - **Playback search (`th_search_*`):** `src/console/play_search.c`, `src/console/play_search_ui.c`
  - **Remote shim (`backmux-shim`):** `src/shim/holder.c`, `src/runtime/shim_apply.c`

---

## 3. Paste/Clipboard + `RIS` Fixes, Gate 1 Benchmark & Restart Notes

### Paste/Clipboard & `RIS` Fixes Included in This Binary
1. **`src/console/mux_input.c`:** Looped `offset` over `buf[0..n]` so reads `> 4096 B` never drop trailing bytes.
2. **`src/console/mux.c` + `mux_input.c` + `mux.h`:** Added `ioctl(STDIN_FILENO, FIONREAD, &avail)` when a read ends on `0x1b`, passing `at_end = (offset >= n) && !more_ready` to `esc_len(...)` so `\x1b[200~` / `\x1b[201~` / SGR mouse sequences split across macOS `1,022 B` PTY writes never emit stray `ESC`; added `m->pane_pasting` to suppress prefix bytes inside bracketed paste.
3. **`src/console/broker.c`:** Coalesced shared PTY master `b->ep.in_fd == b->ep.out_fd` into a single `pfds[0]` entry (`POLLIN | POLLOUT`) when `b->inq_len > 0`.
4. **`blood/vt/page/pool.blood` & `parser.blood`:** Raised `MAX_OSC_BYTES` from `16,384 B` to `1,400,000 B` (1 MiB OSC 52 parity with `SCREEN_CLIP_LIMIT`) with shrink-on-reset.
5. **`blood/vt/ops.blood`:** Preserved `hooks_enabled` across `term_hard_reset` (`\033c` `RIS`) and marked cells dirty so `PinotRecorder` captures post-`RIS` output cleanly.

### Gate 1 Head-to-Head Benchmark (`--release`, `crates/libth` vs. `blood/pinot`)
All 4 workloads verified lossless `PinotPlayer` replay, `libth::read_chunks` cross-decode, `0 B` silence on all 175 idle beats, and `1-bit/row/beat` center-out search:

| Workload | Engine | Raw PTY (B) | Uncomp (B) | Comp Disk (B) | Ratio | KF | XOR | Rot | LogLines | Glyphs | MiB/s |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1. Pouring build log (1.44 MiB) | Rust `libth` | 1,444,870 | 1,382,027 | 47,531 | 30.4x | 1 | 0 | 0 | 16,000 | 0 | 9.8 |
| 1. Pouring build log (1.44 MiB) | **Blood `pinot`** | 1,444,870 | 1,414,122 | **47,480** | **30.4x** | 1 | 64 | 0 | 15,977 | 0 | **21.3** |
| 2. `\r` spinner / progress storm | Rust `libth` | 9,348 | 4,551 | 2,080 | 4.5x | 3 | 117 | 0 | 4 | 0 | 1.0 |
| 2. `\r` spinner / progress storm | **Blood `pinot`** | 9,348 | **4,544** | **1,620** | **5.8x** | 1 | 121 | 0 | 0 | 0 | **3.2** |
| 3. Full-screen TUI / alt-screen | Rust `libth` | 2,335 | 3,368 | 1,344 | 1.7x | 4 | 32 | 3 | 2 | 4 | 0.3 |
| 3. Full-screen TUI / alt-screen | **Blood `pinot`** | 2,335 | 6,253 | **1,345** | **1.7x** | 4 | 35 | 4 | 0 | 4 | **1.9** |
| 4. Idle / sparse typing (175 silent) | Rust `libth` | 25 | 450 | 278 | 0.1x | 1 | 0 | 0 | 24 | 0 | 0.0 |
| 4. Idle / sparse typing (175 silent) | **Blood `pinot`** | 25 | 664 | **364** | **0.1x** | 1 | 23 | 0 | 0 | 0 | 0.0 |

### `~/.local/state/backmux` On-Disk Restart Compatibility Notes
- **Vault (`vault.bmv1`), process records (`*.json`), layouts, settings, SQLite (`todo.db`, FTS5 search), logs (`*.log`), and run indexes (`*.runs`):** 100% wire- and schema-compatible; zero wipe or migration required.
- **Pinot recordings (`<id>.pinot/<origin:016x>/<index>_<ns:x>`):** `BloodChunkWriter` emits canonical Pinot v8 `PNCH008` + Zstd + `PNBM` chunks cross-decoded cleanly by `libth::read_chunks` and `th6_text`, so both existing v8 `.pinot` archives and new Blood-recorded sessions open seamlessly in `recording_player`, scrollback (`Shift+PgUp`/wheel), and `console search`.
- **Running detached sessions across swap:** Pre-existing detached brokers keep running their original executable image until restarted/redialed (process-manager-first lifecycle); restarting the host mux and spawning/redialing panes immediately activates the new Blood-core binary (`36.0 MB` release).

---

## 4. Ready-to-Paste Resume Prompt (Next Session)

```text
We are now running inside the newly installed Blood-core `backmux` binary built from `/Users/rich/backmux-wt-blood-core` on branch `feature/blood-core-migration`.

Read `/Users/rich/backmux-wt-blood-core/AGENTS.md` and `/Users/rich/backmux-wt-blood-core/BLOOD-HANDOFF.md` first, confirm `backmux --version` and `backmux bt --selftest` match the swapped Milestone 3 binary, and keep `/Users/rich/backmux`, `crates/libth`, `AGENTS.md`, `DESIGN.md`, `Makefile`, and `scripts/ci.sh` untouched.

Prepend `export PATH="$HOME/.rustup/toolchains/1.100.1-aarch64-apple-darwin/bin:$HOME/.blood/bin:/opt/homebrew/bin:$PATH"` in shell commands and remember to `touch crates/backmux/build.rs` after `.blood`-only edits before `make`.

Next Wave 4 goal: dogfood the live Blood-core mux, verify zero regressions in paste/recording/scrollback/vault masking, and begin retiring the remaining `crates/libth` C/Rust callers listed in `BLOOD-HANDOFF.md` (`th_play_*` / `th_scroll_*` / `th_search_*` readers -> `blood/receiver` + `blood/pinot`, `comp_capture.rs` & `wss_client.rs`, and `backmux-shim` -> `blood/shim`) while keeping `blood check && blood lint && blood test`, `make lint`, and `make test-fast` 100% green.
```
