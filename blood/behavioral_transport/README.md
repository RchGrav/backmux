# Deterministic Behavioral Transport (Blood Clean-Room Implementation)

Clean-room Blood (`v0.0.26`) implementation of Backmux's Deterministic Behavioral Transport specification (`TIMING.md` §T1–§T3 & `timing-vectors.json`).

All package dependencies (`uint`, `abi`, `verify`) are pinned portably to `https://github.com/anomalyco/blood` @ `c62c3ca2f03f6e3f3863a8bc4bb906ecd0abfc32` in `package.lock` (zero host-specific local paths).

## Workspace Structure

- **`core/` (`bt`)**: Pure capability-free (`caps: []`), zero-`unsafe` core implementing `TIMING.md` §T1, §T2, and §T3:
  - **§T1 (Monotonic Timebase, Rational Phase Clock & Ingress Sequencer)**:
    - `errors.blood`: Closed `bt.Error` enum, refined scalars (`PosU64`, `BeatOffsetNs`), and checked `gcd_u64` / `lcm_u64`.
    - `timebase.blood`: `MonotonicTimebase`, `RemoteClockMapper`, and 16 Hz `beat_divmod` (`62,500,000` ns/beat; `3,840` beats = `240,000,000,000` ns per 4-minute window).
    - `phase_clock.blood`: Checked wide-integer (`uint.U128` / `uint.U256` + fast `std.u64.Wide`) `RationalPhaseClock`, `PhaseCheckpoint`, and `PlaybackClock`.
    - `ingress.blood`: `IngressStamper` and `InputSequencer` enforcing `(stream_epoch, sequence)` deduplication, strict `PostBoundaryInputs` closure on both empty and nonempty boundaries, and strict contiguous-prefix commits with explicit `Error.StreamGap` on missing earlier sequences.
    - `gesture.blood` & `vectors.blood`: Exact reduced rational gesture velocity (`9:1` flick vs drag vs `256/1` legacy), 600 ms multi-cadence invariance, and `timing-vectors.json` verifier.
  - **§T2 (Opt-In Sparse Sidecar, Wire Channel, Determinism & Checkpoints)**:
    - `determinism.blood`: Counter-based BLAKE3-keyed `RngBank` (worker-order independent), portable fixed-point `ArithmeticPolicy` & `FixedCordicLutV1` trig, canonical `WorldSpec`, and BLAKE3 `AssetRegistry` (effect packages, canonical font-coverage tables, canonical SVG geometry).
    - `simulation.blood` & `checkpoint.blood`: Deterministic `BehavioralSim` covering 100% of future-affecting state (fluid grid, live particles with irreversible TTL, sleeping stock, mechanical/drag constraints, delayed pending work, pending inputs, pointer gesture trackers, keyed RNG, phase clock, source refs), full `CheckpointSnapshot` capture/restore (`PreBoundaryInputs` vs `PostBoundaryInputs`), independent 32-byte BLAKE3 `simulation_digest()`, and first-divergence field reporter `diff_snapshots()`.
    - `records.blood`, `snapshot_codec.blood`, `codec.blood`: Beat-grouped zstd-compressed compact binary sidecar (`BTSC` + CRC32C + payload dict) and multiplexed wire channel (`BTWF` + CRC32C) using lossless independent signed-zigzag varint deltas for `beat`, `offset_ns`, and `sequence` (preserving inverted `sequence` vs `offset_ns` order across interleaved `ActiveInput` and `Progress` records). Emits exact `0 B` when detached/suppressed and `0 B` for silent/idle beats.
    - `terminal_isolation.blood`: `BehaviorMode` (`Detached` / `Attached` / `Suppressed`), `TerminalArchive`, `DualStreamRecorder`, byte-identical terminal capture / UTF-8 search / copy isolation, and `open_playback_graceful()` with explicit `BehaviorTrackStatus` (`Active`, `Disabled`, `Absent`, `Corrupt`, `IncompatibleVersion`, `MissingPackage`).
  - **§T3 (Live Stream Sync, Reconnect, Seek, Reverse & Trace Replay)**:
    - `sync.blood`: `SyncCoordinator` (independent terminal & behavior advancement, silent-interval `Progress` coverage, lag withholding with live terminal responsiveness, compatible-cut recovery), display-only `DisplayPacingEstimator` (clock offset, uncertainty, jitter buffer), and bounded `PresentationQueue` coalescer.
    - `reconnect.blood`: `ReconnectReceiver` resuming by `(stream_epoch, sequence)`, duplicate discard, missing-range repair cursor, bounded queue `Error.StreamGap`, and idempotent single-application `apply_snapshot_and_suffix_once()`.
    - `seek.blood`: `SeekEngine` with O(log N) binary-search `KeyframeIndex`, terminal state reconstruction, reverse replay across irreversible steps with bounded recent-window cache, `SeekTelemetry`, and `0`-allocation/zero-recurring-work rest polling (`rest_scheduled_work_units`, `wake_elapsed_from_anchor`).
    - `trace.blood`: Canonical JSONL trace replay (`replay_trace_jsonl`) and cut dump serializer (`TraceCutsReport`) for cross-implementation differential testing (`#214`).
  - **Verification**: `bt1_unit_tests.blood`, `bt1_verify_tests.blood`, `bt2_unit_tests.blood`, `bt2_verify_tests.blood`, `bt3_unit_tests.blood`, `bt3_verify_tests.blood`, `bench.blood`.
- **`cabi/` (`bt.cabi`)**: C11 ABI export package (`@export("bt_*")`, `@repr(C) @derive(abi.C)`), verified via `--emit staticlib --emit-header` and `cabi/host_test.c` under `clang -std=c11 -Wall -Wextra -Werror`.
- **`cli/` (`bt_cli`)**: Standalone CLI runner (`--verify-vectors`, `--replay-trace ... --dump-cuts ...`, `--bench`), hermetically tested with `provide { std.sys.MemFs, std.sys.Stdio.Capture }`.

## CLI Commands & JSON/JSONL Schemas

### 1. `--verify-vectors <timing-vectors.json>`
Outputs a single JSON line:
```json
{"ok":true,"boundary_cases_verified":9,"gesture_cases_verified":2,"ordering_events_verified":3,"flick_to_drag_ratio":[9,1],"legacy_display_speed":[256,1],"timeline_600ms_digest":8673779407891635798}
```

### 2. `--replay-trace <input.jsonl> [--dump-cuts <cuts.json>]`
Replays a newline-delimited JSONL trace and emits canonical cut snapshots (`--dump-cuts <path>` writes the full report to `<path>` and prints a compact status line to stdout; omitting `--dump-cuts` or passing `-` writes the full report directly to stdout).

**Input JSONL line schema (`bt.TraceLine`)** — blank lines and `//` or `#` comments are skipped:
```json
{
  "kind": "stream_start | input | progress | checkpoint | terminal_resize | seek | cut",
  "session_id": 1,
  "stream_epoch": 1,
  "sequence": 1,
  "accepted_ns": 0,
  "target_id": 1,
  "source_revision": 1,
  "atomic_group": 1,
  "action": "support_removed | impulse | release | pointer_down | primary_down | secondary_down | pointer_motion | motion | pointer_up | primary_up | secondary_up | weather | layout_support | quality_change | plan_transaction | resolved_pick",
  "vx_milli": 0,
  "vy_milli": 0,
  "col_milli": 0,
  "row_milli": 0,
  "view_id": 0,
  "cols": 80,
  "rows": 24,
  "arg": 0,
  "settle_boundary": false,
  "rng_root_seed": 42,
  "rate_p": 240,
  "rate_q": 1
}
```
- `stream_start`: initializes `(session_id, stream_epoch, rate_p/rate_q, cols x rows, rng_root_seed)`.
- `input`: admits one `ActiveInput` at `(sequence, accepted_ns, action, ...)`.
- `progress`: advances simulation to `accepted_ns` and records silent-interval coverage.
- `checkpoint`: advances to `accepted_ns` (optionally settling boundary inputs when `settle_boundary: true`) and records a full `CheckpointSnapshot`.
- `terminal_resize`: records an immutable terminal geometry revision at `accepted_ns`.
- `cut`: advances to `accepted_ns` and appends a canonical `CutDumpEntry` to `cuts`.
- `seek`: reconstructs state at `accepted_ns` via `SeekEngine` (nearest prior checkpoint + ordered suffix replay, supporting reverse seek across irreversible operations) and appends a `CutDumpEntry` to `cuts`.

**Output JSON schema (`bt.TraceCutsReport`)**:
```json
{
  "schema_version": 1,
  "semantics_version": 1,
  "ok": true,
  "events_processed": 8,
  "checkpoints_captured": 1,
  "cuts": [
    {
      "cut_index": 0,
      "cut_ns": 100000000,
      "beat": 1,
      "offset_ns": 37500000,
      "committed_tick": 24,
      "boundary_phase": "PostBoundaryInputs",
      "last_contiguous_seq": 4,
      "required_terminal_rev": 1,
      "phase_remainder_lo": 0,
      "phase_remainder_hi": 0,
      "particle_count": 2,
      "sleeping_count": 0,
      "constraint_count": 2,
      "pending_work_count": 0,
      "pending_input_count": 0,
      "applied_input_count": 3,
      "derived_impulse_count": 1,
      "wind_milli": 0,
      "plan_accumulator": 0,
      "fluid_sum": 146,
      "primary_pos_x_subcell": 30000,
      "primary_pos_y_subcell": -1200,
      "primary_vel_x_milli": 1350,
      "primary_vel_y_milli": 160,
      "state_digest_hex": "...",
      "state_digest_u64": 123456789,
      "is_at_rest": false
    }
  ]
}
```

### 3. `--bench`
Outputs a single JSON line covering BT1 phase & sequencer throughput, BT2 sidecar zstd roundtrip, BT3 seek/reverse, and hot-loop heap allocation deltas (`0` for both phase accumulation and at-rest polling):
```json
{"ok":true,"phase_steps_iterations":500000,"phase_elapsed_ns":...,"phase_steps_per_sec":...,"phase_heap_allocs_delta":0,"sequencer_events_iterations":50000,"sequencer_elapsed_ns":...,"sequencer_events_per_sec":...,"sidecar_roundtrip_iterations":1000,"sidecar_elapsed_ns":...,"sidecar_encoded_bytes":...,"seek_reverse_iterations":250,"seek_reverse_elapsed_ns":...,"rest_poll_heap_allocs_delta":0}
```
