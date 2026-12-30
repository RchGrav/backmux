# E6 Linux trials

CPU is percent of one logical core from /proc tick deltas. The outer
Backmux terminal is 252×70, the inner PTY 252×68. The producer writes a
number, space and 180 copies of a rotating ASCII letter A–Z per line at
60 lines/s. The ordinary broker stays enabled. Compositor capture is off.
The outer holder and producer are reported separately in [samples](samples.jsonl).
wchar counts process writes, including control traffic. No display FPS is inferred.

## Source comparison

Use python3 scripts/bench_tui_output.py --payload changing --pairs 2 A B
for ABBA, ten seconds per run. A is 37897ed9 with FluiTTY 623b4d8f.
B is the S4 runtime 0a3d9955 with FluiTTY 1600e3f8. The baseline release
was built after profile routing changed, before runtime changes. The first
working-tree comparisons overlapped substantial build activity and gave
40–47% dev CPU. They are retained separately as devabba and relabba.
The following repeat started after the tracked backmux-app compiler exited.
Other work on this shared machine was uncontrolled.

| Profile | Client A B B A | Program broker A B B A |
|---|---|---|
| dev-fast | 28.517 29.523 30.127 29.926 | 1.396 1.396 1.397 1.297 |
| release | 28.56 27.772 27.829 27.33 | 1.198 1.299 1.197 1.197 |

Release means were 27.945% → 27.801%, dev-fast 29.222% → 29.825%.
Two trials per binary do not establish a speedup. Idle five-second dev-fast
and release samples used 0.2% and 0.0% client CPU with zero client bytes.
The broker measured zero ticks in both. The process audit below covers
long-lived binaries separately.

## Matched profile and worker comparisons

ABBA order is dev-fast, release, release, dev-fast. These are pre-commit
working binaries with FluiTTY a30bb780. The final engine change adds tests.
The final application also handles manager playback and inline write failure.
The hashes identify each measured executable. Worker counts are requested,
Auto uses host policy. Each pair used the same geometry, weather preset,
unmodified default simulation seed and quality, and elapsed-time clock.
Scheduling and input timing vary in live trials. No digest comparison is
claimed across live processes. Some runs overlap validation and build load.

Use the same command with --seconds 5 --pointer or --seconds 5 --idle
--effect blizzard. For tail use --seconds 4 --idle --effect blizzard
--end-front. Add --workers 1, 2 or 4, omit for Auto. Storm samples start
two seconds after effects appear. Ctrl-Space e o ends precipitation and
leaves material to settle. It does not clear the scene. Pointer samples
time CLI invocation through receipt by the child PTY. Every trial checked
24 ordered presses with releases sent at 5 Hz. Nearest-rank percentiles
pool both runs per profile, 48 observations. CLI startup is included.

| Trace | Workers | Client CPU ABBA | Broker CPU ABBA | CLI → PTY ms p50/p95/p99/max dev, release |
|---|---|---|---|---|
| ptr | 1 | 29.403 33.73 34.481 31.649 | 1.987 2.183 2.576 2.19 | 11.43/14.25/14.46/14.46, 12.04/16.89/22.46/22.46 |
| ptr | 2 | 29.467 34.063 33.952 33.017 | 1.792 2.575 2.171 2.175 | 13.19/41.16/62.32/62.32, 28.04/54.15/60.16/60.16 |
| ptr | 4 | 30.215 29.028 29.212 28.232 | 1.59 1.591 1.59 1.591 | 8.42/12.07/15.89/15.89, 8.64/10.63/11.41/11.41 |
| ptr | auto | 30.422 28.829 31.567 30.429 | 1.988 1.591 1.985 1.79 | 9.02/12.31/12.50/12.50, 9.34/12.88/13.31/13.31 |
| snow | 1 | 22.8 22.2 18.8 18.6 | 0.0 0.0 0.0 0.0 |  |
| snow | 2 | 28.799 24.4 26.0 23.4 | 0.0 0.0 0.0 0.0 |  |
| snow | 4 | 31.199 32.8 30.799 34.6 | 0.0 0.0 0.0 0.0 |  |
| snow | auto | 28.599 33.999 33.777 31.799 | 0.0 0.0 0.0 0.0 |  |
| tail | 1 | 12.25 16.25 18.999 20.75 | 0.0 0.0 0.0 0.0 |  |
| tail | 2 | 16.75 22.5 17.25 14.5 | 0.0 0.0 0.0 0.0 |  |
| tail | 4 | 23.249 22.25 20.75 21.5 | 0.0 0.0 0.0 0.0 |  |
| tail | auto | 20.999 20.75 21.5 19.5 | 0.0 0.0 0.0 0.0 |  |

## Clock, support index and worker checks

* Historical measurement before #228 retired the non-weather plan and
  the Linux benchmark's `--handoff` option. The current 600 ms timeline
  test uses snow at the same presentation rates. The original probe ran
  with and without `--uncapped`. It waited for a
  Braille-led row, checked that the source marker disappeared, then waited
  for the restored text. An early probe allowed a dot anywhere and could
  match unrelated chrome. Baseline Auto paced/uncapped measured 612.66/40.95 ms.
  Final Auto paced 612.17/613.42 ms, uncapped 614.41/612.84 ms.
  The 600 ms plan was advancing by at least 16 ms **per redraw**.
  The original controlled 1 ms clock regression returned at 608 ms in both modes.
  Live includes CLI overhead. Uncapping no longer advances simulation ahead
  of time. Scene-lab uses fixed 16 ms steps independently of wall time.
* D4 control in fluitty-host-adapter/tests/support_batch.rs uses 50,000
  supported grains and four ordered 2,048-grain impulses. Run cargo test
  --release -p fluitty-host-adapter --test support_batch -- --ignored --nocapture.
  [Raw rows](support.txt) give batch, count, hash, impulse ns and read ns.
  Across 16 ABBA blocks, median support synchronization fell from 5.039 to
  4.367 ms when deferring reads to one barrier. Median total 12.579 to
  11.430 ms. All column counts and state hashes matched. This isolates
  existing per-page lazy index behavior. No core rewrite or full-frame
  savings are claimed. Scene-lab D4 separately uses 131,072 resting
  grains and 524,288 active particles. Its 32-worker worst frame was 55.26 ms.
* Run target/release/scene-lab --benchmark-all --rows 70 --cols 252
  --warmup 8 --frames 80 --trials 2 --seed 194 --sink pipe.
  [Stage report](stages.md) and [JSON](stages.json) use engine 7bf46d95,
  before source-cluster accessors and additional tests. The harness retains
  the selected trial. V14 verified all 88 frames across 1/2/32/32+jitter
  for all six demos. The 24+240 run stopped in D3 at
  bins/scene-lab/src/workloads_v14_demos.rs:215. Tracked separately in #218.
  V13 measured 88 frames including quiescence, p99 39.82 µs, max 52.65 µs.
  The final adapter test repeats the million-sleeper case on 1/2/4/32
  and jittered 32 workers, checking steps, final state and zero visits.
  Stage timings, allocations and 60 Hz overruns are measured in scene-lab
  through kernel pipe acceptance. Live PTY tests measure aggregate output
  and input latency. They do not isolate syscall duration or displayed frames.

## Live process inventory

Run python3 scripts/audit_tui_memory.py. The [snapshot](processes.json)
uses process records for brokers and mapped executable version strings.
43 brokers total 167864 KiB RSS, 159015 PSS and 155796 private clean plus
dirty. Revisions include 0.7.0, 0.7.1 and 0.7.2-f70c690c with eight unresolved.
Two PTY client candidates carried 0.7.1-947add5f (29248/27892/26584 KiB).
Web carried 0.7.2-f70c690c (23852/22789/22264 KiB). No separate holder
subcommand was identified. The ordinary terminal broker owns its PTY.
Unclassified processes are listed separately. Two entries could not be read.
A PTY file descriptor alone cannot confirm which client is in front.
No running services or panes were replaced.
