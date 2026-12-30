# Deterministic Behavioral Transport (Blood Clean-Room Implementation)

Clean-room Blood (`v0.0.26`) implementation of Backmux's Deterministic Behavioral Transport specification (`TIMING.md` & `timing-vectors.json`).

## Workspace Structure

- **`core/` (`bt`)**: Pure capability-free (`caps: []`), zero-`unsafe`, allocation-free core timing, phase accumulation, ingress sequencing, gesture velocity, and reference vector verifier:
  - `errors.blood`: Closed `bt.Error` failure enum, refined scalar types (`PosU64`, `BeatOffsetNs`), and checked `gcd_u64` / `lcm_u64` helpers with runtime `requires` / `ensures` contracts.
  - `timebase.blood`: `MonotonicTimebase` (exact integer unit scaling for `Nanoseconds`, `Microseconds`, `Milliseconds`; separated declared resolution, sampling delay, arrival jitter, and backward-jump telemetry), `RemoteClockMapper` (relative cross-machine domain interval translation), and 16 Hz `beat_divmod` (`62,500,000` ns/beat; `3,840` beats per 4-minute window).
  - `phase_clock.blood`: Checked wide-integer (`uint.U128` / `uint.U256` + fast single-limb `std.u64.Wide`) `RationalPhaseClock` (`(steps, remainder) = divmod(delta_ns * p + remainder, 1_000_000_000 * q)`), preserving exact dimensionless phase across irregular partitions, zero deltas, pauses, settled rate changes, and `PhaseCheckpoint` save/restore; plus `PlaybackClock` for fractional speed multipliers.
  - `ingress.blood`: `IngressStamper` (authoritative monotonic stamping and sequence assignment prior to worker dispatch, preserving arrival order on equal timestamps) and `InputSequencer` (`(stream_epoch, sequence)` deduplication, out-of-order convergence `[43, 41, 41, 42] -> [41, 42, 43]`, delayed `effective_tick` tracking, and `PreBoundaryInputs` vs `PostBoundaryInputs` phase separation).
  - `gesture.blood`: Exact reduced rational gesture velocity (`RationalVelocity`) from accepted timestamps (never resampled from presentation frames), `LinearTestField` proving the exact `9:1` flick (`2000/1` cells/s) vs drag (`2000/9` cells/s) vs legacy (`256/1` cells/s) ratio, and 600 ms (`144`-tick) multi-cadence (`30`, `60`, `144`, uncapped + pointer flood) timeline invariance.
  - `vectors.blood`: RFC 8259 `@derive(std.Json)` verifier for `timing-vectors.json`.
  - `bench.blood`: Native `blood bench` microbenchmarks.
  - `bt1_unit_tests.blood` & `bt1_verify_tests.blood`: Unit tests, `@budget(max_heap_allocs: 0, max_buffer_copies: 0)` hot-path proofs, `Tasks.Deterministic` concurrent worker tests, `std.Tape` & `verify.property` shrinking PBT tests, `verify.compare` differential wide-vs-fast proofs, and `verify.spec` finite-state model checking with `verify.breaks` fail-first mutation gates.
- **`cabi/` (`bt.cabi`)**: C11 ABI export package (`@export("bt_*")`, `@repr(C) @derive(abi.C)`), verified via `--emit staticlib --emit-header` and `cabi/host_test.c` under `clang -std=c11 -Wall -Wextra -Werror`.
- **`cli/` (`bt_cli`)**: Standalone CLI runner (`--verify-vectors <timing-vectors.json>`, `--bench`), hermetically tested with `provide { std.sys.MemFs, std.sys.Stdio.Capture }`.

## CLI & JSON Schemas

### `--verify-vectors <timing-vectors.json>`
Outputs a single JSON line:
```json
{"ok":true,"boundary_cases_verified":9,"gesture_cases_verified":2,"ordering_events_verified":3,"flick_to_drag_ratio":[9,1],"legacy_display_speed":[256,1],"timeline_600ms_digest":...}
```

### `--bench`
Outputs a single JSON line reporting native throughput and hot-loop heap allocation delta (`0`):
```json
{"ok":true,"phase_steps_iterations":500000,"phase_elapsed_ns":...,"phase_steps_per_sec":...,"phase_heap_allocs_delta":0,"sequencer_events_iterations":50000,"sequencer_elapsed_ns":...,"sequencer_events_per_sec":...}
```
