# Backmux #177 Linux review

Merge baseline 973d5eb5 combines f0156b68 with dev f70c690c. Implementation
89063f22 uses FluiTTY 7f0be18 and libth b9812896. The Linux dev installation
and the original render worktree were left alone.

## Ownership and limits

* The existing C VT adapter owns a reusable published view per screen.
  backmux_screen_view borrows the DEC 2026 latch during synchronized output.
  Live view storage lasts until resize or destruction. A changed publication
  still requires reading live libvterm cells. Recording callers keep owned
  snapshots. The new C adapter code passes borrowed geometry and roles in
  paint order and leaves process lifecycle, PTY size and clean capture alone.
* Rust surfaces.rs caches clipped ownership until layout changes. Screen IDs
  survive moves. Adjacent writes split at owner boundaries. Layout changes
  cancel old leases. Playback, travel without live surfaces and copy views
  use a conservative refresh. The host checks the ownership mask each frame.
  SourceRevision uses host publication generation and layout epoch. It cannot
  distinguish every intervening VT reset or provide a broker byte sequence.
* The pinned sync_snapshot_with_font replaces all seeds. One display-wide
  projection (reserved ID zero) is still required when content changes.
  Per-pane world seeds, independent leases across moves and removal of the
  full viewport scan require an upstream batch API. The C frame, blit,
  chrome, previous-output shadow and Rust final damage scan remain.
  This does not certify V13 or the entire S1 panel and stroke migration.
* #176 must preserve the environment report, stock, lease and Living Type
  contracts or supply their replacements. No new package API was assumed.
  #178 owns resize policy. Reconcile mux_draw.c and the pane rectangle
  before combining changes. The web capability line in term_ws.rs comes
  from the render branch. No browser resize logic changed here.

## Checks on Linux

Run from this checkout with the libth pin initialized.

```sh
make lint
make -j32 backmux backmux-test screen-test
cargo test --locked --workspace -- --test-threads=4
cargo test --locked -p backmux-app --lib --no-default-features --features api-core fluitty
rustfmt --edition 2021 --check crates/backmux-app/src/fluitty/mod.rs crates/backmux-app/src/watermark/layer.rs
for t in fluitty motion zones_motion weather capture; do
    BACKMUX_TEST_BIN="$PWD/backmux-test" bash "tests/test_console_$t.sh" || exit 1
done
make -j32 th6_text stream_probe
BACKMUX_TEST_ONLY=test_layout_slots BACKMUX_TEST_BIN=./backmux-test bash tests/test_backmux.sh
BACKMUX_TEST_ONLY=test_compositor_multipane_without_fx_vs_with_fx BACKMUX_TEST_BIN=./backmux-test TH6_TEXT="$PWD/target/dev-fast/examples/th6_text" bash tests/test_backmux.sh
```

Lint, formatting, screen-test, all five console scripts and both selected
integration cases passed. Workspace 742 passed, 4 ignored. All 17 FluiTTY
tests passed, plus 6 with effects disabled. An earlier default-parallel
workspace run hit WouldBlock in terminal_messages at line 206. Static
glibc linking emitted name and account lookup warnings. No macOS check.
The unchanged dev Makefile still names legacy fx-test and shell tests.
Run the commands above directly until those targets are reconciled.

V12 evidence includes the emitted ANSI regression in scene_tests.rs.
A Q edited to Z during Living Type returns once after 40×12 to 32×15
resize with indexed foreground 42 and truecolor background 12,34,56.
A repeated submission emitted no duplicate Z. The 100×30 nested console
showed a scarf on row 24, nose on 23 and 12/12 white torso cells. It
accepted typing, changed weather, cleared, ran Living Type and resized
to 80×24. A separate 140×26 Pinot decode counted 0 workspace Braille
cells in clean capture and 495 in explicit visual capture. Both retained
the native zone map. These are final beat samples from different sessions.
Dedicated ripple coverage and a byte-for-byte recording comparison remain open.

The test migration uses public environment stock and transition time,
including a 100×30 5× density fixture and enough simulated time to thaw
a 2500-unit base. The detach test waits for a shell prompt after an earlier
fixed delay proved flaky. The final shell now has to exit without a second
detach. The removed fx-kill setting is supplied as saved legacy input.

## Performance

Both binaries used make -j32 backmux, dev-fast Rust opt-level 1, C -O2,
rustc 1.99.1 and GCC 13.3.0. Run with the baseline built at /tmp/177-base.

```sh
python3 scripts/bench_tui_output.py --pairs 2 /tmp/177-base/backmux ./backmux
```

Harness SHA256 957ca649cc8e5e012472f5b20fcf8617dd5a869b4f1ceb73ddd31cf399e34699.
Each run delivered 600 numbered 180-character ASCII lines in 10 seconds
at 60 lines/s, 252×70 outer Backmux, 252×68 pane, effects and compositor
recording off. Normal holder history remained available. The JSONL records
binary digests, tick counts, process roles, write statistics and timing.

| Revision | Client CPU % of one core | Broker CPU % |
| --- | --- | --- |
| 973d5eb5 | 15.369 | 1.098 |
| 89063f22 | 17.256 | 1.197 |
| 89063f22 | 13.866 | 1.097 |
| 973d5eb5 | 15.362 | 1.197 |

The two pairs disagree. No demonstrated speedup. Continuous output changes
the only visible pane. This workload cannot quantify idle-pane reuse.
