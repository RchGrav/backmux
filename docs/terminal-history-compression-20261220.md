# Format 6 (`THK6`) Compression Benchmark — `BM-9`

Date: 2026-12-20
Host: Mac Studio (Apple M3 arm64, macOS 26.1)
Command:

```sh
cargo run --release --locked -p backmux --example bench_f6_compression
```

## Methodology

The benchmark in [bench_f6_compression.rs](../crates/backmux/examples/bench_f6_compression.rs) feeds five deterministic terminal workloads through `th::rec::recorder::Recorder`, collects sealed `STORED` (`codec = 0`) Format 6 chunks via `take_chunks()`, and produces a paired `ZSTD` level-3 set via `th::rec::chunk::pack(&chunk, 3)` (matching `comp_capture.rs`). Both variants are wrapped into identical `THREC006` + `THIX` disk archives and streamed through `StreamHost` (`hello` + `bootstrap` + `record_sealed_chunk` + `poll_subscriber` + `End`) with `encode_packet(..., None)` for stored vs `encode_packet(..., Some(3))` for compressed transport.

Each workload checks:
- **Cell-for-cell replay parity** across forward and reverse seek samples (`Recording::seek`).
- **Stored HTML export parity** (`Recording::export_html` on `STORED` chunks).
- **Peak RSS** via `getrusage(RUSAGE_SELF)`.

Note: `FileRecorder::create(..., level)` passes `level` directly to `seed::pack`, so uncompressed benchmarking captures chunks directly from `Recorder::take_chunks()` before optional Zstd packing.

## Results

| Workload | PTY est (B) | Raw chunks (B) | Zstd L3 (B) | Ratio | Stored `.th6` (B) | Zstd `.th6` (B) | Stored wire (B) | Zstd wire (B) | Record (ms) | Zstd pack (ms) | Stored seek (µs) | Zstd seek (µs) | Parity | HTML stored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| `idle_168_beats` | 7 | 93 | 74 | 1.26× | 147 | 128 | 274 | 255 | 0.13 | 0.09 | 6.1 | 13.6 | PASS | PASS |
| `scrolling_5000_lines` | 283,645 | 332,794 | 45,509 | 7.31× | 332,866 | 45,581 | 332,987 | 45,702 | 28.58 | 0.80 | 5,786.3 | 5,679.8 | PASS | PASS |
| `agent_transcript` | 22,440 | 16,499 | 1,174 | 14.05× | 16,553 | 1,228 | 16,680 | 1,327 | 1.79 | 0.02 | 438.2 | 432.7 | PASS | PASS |
| `fullscreen_redraw_120x40` | 590,400 | 111,230 | 21,584 | 5.15× | 111,284 | 21,638 | 111,411 | 21,765 | 45.83 | 0.30 | 17,389.8 | 17,440.0 | PASS | PASS |
| `weather_fx_storm` | 134,400 | 8,931 | 1,572 | 5.68× | 8,985 | 1,626 | 9,112 | 1,753 | 1.20 | 0.03 | 121.1 | 122.3 | PASS | PASS |

Peak RSS: **15,168 KiB** across 118 verified chunks/samples.

## Browser Compatibility Check

The embedded browser chunk decoder (`crates/libth/web/chunk.js:304`) natively handles `codec === 0` (`STORED`) payloads without invoking Zstd decompression, and all five stored HTML exports passed.

## Findings & Recommendation for Phase 5 (`BM-30`)

1. **Zstd level 3 yields 5.15×–14.05× savings on active workloads** (agent transcripts compress **14.05×**, 5,000-line scrollback **7.31×**, weather/Braille storms **5.68×**, dense 120×40 redraws **5.15×**).
2. **CPU cost of Zstd level 3 is negligible** relative to recording itself: **0.02–0.80 ms** per workload (~1.8%–2.8% of `Recorder` time on the two heaviest workloads, and sub-millisecond even for 5,000 scrolled lines).
3. **Seek latency is effectively identical** between `STORED` and `ZSTD` level 3 on all active workloads (e.g. `5,786 µs` vs `5,680 µs` on scrollback; `17,390 µs` vs `17,440 µs` on 120×40 redraws), because frame reconstruction dominates decompression.
4. **Idle recordings stay tiny either way** (147 B stored vs 128 B Zstd L3 across 168 idle beats).

**Recommendation for `BM-30`:**
- **Keep Zstd level 3 as the default for sealed `.th6` disk archives and WAN / remote two-way streams.** The 5×–14× size reduction saves substantial disk and bandwidth for negligible (<1 ms) CPU cost and zero seek-latency regression.
- **Keep `STORED` (`codec = 0`) for:**
  - live open `.tail` sidecars (crash-safe append with zero compression latency),
  - small wire packets below the 256-byte threshold in `encode_packet`, and
  - optional zero-CPU local-loopback or fast-export paths where disk/network footprint is irrelevant.
