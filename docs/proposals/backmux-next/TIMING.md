# Deterministic behavioral transport

[Dispatch and decisions](README.md) · [Machine-readable reference cases](timing-vectors.json)

**Behavior has its own stream outside VT.** The terminal remains usable, searchable and replayable with that stream absent or switched off. The two streams share a session time origin and reference each other by immutable source positions. The engine itself has no Pinot dependency. Backmux connects the engine clock and event API to recording and transport.

| Owner | Owns | When the viewer changes |
|---|---|---|
| Terminal and its recorder | Application output, grids, logical history, true resizes, cursor, operation order | Same original evidence |
| Behavior stream | Scene identity, external causes, precise time, committed order, checkpoints and source references | Same simulated state at the same source time |
| Viewer | Presentation cadence, font, viewport, raster quality, interpolation and encoding | Local projection can differ |

Ordinary local effects add zero behavioral bytes unless recording or transmitting behavior is explicitly selected. Opting in opens an independently versioned sidecar or transport channel. Keep control messages, generated effects and simulation snapshots out of the PTY, VT opcodes and recorded application cells. A legacy player can ignore the entire channel.

## T1 · One session timebase with independent execution

Use elapsed monotonic time from the session origin. Keep the native integer precision of each source. Express the interface in nanoseconds. A microsecond source converts exactly by multiplying by 1,000 and retains its declared precision. Clock units describe representation. Measure actual resolution, sampling delay and jitter separately.

- Index by the existing 16 Hz beat. For elapsed time `t`, use `(beat, offset_ns) = divmod(t, 62_500_000)`. An event on the boundary belongs to the new beat. Keep exact offsets inside active beats without a second dense index. One four-minute window is 3,840 beats. Physical file splits and compression have no effect on time.
- Stamp an input at authoritative ingress, before queueing or worker dispatch. Assign the committed event order at that same boundary. Preserve source order for equal stamps and record the actual effective tick when scheduling differs from the first eligible boundary. Keep accepted time for velocity and gesture duration. Never resample a gesture from rendered frames.
- Worker threads can prepare data, solve disjoint jobs, encode and decode concurrently. A logical sequencer commits ordered results. It can live in the existing event loop or on its own thread. Job finish order, locks, worker count and receive time cannot select the next physics step. Put formatting, compression and network waits outside the input path.
- For remote producers, preserve the source clock domain and order. The authoritative owner commits once on the shared session timeline. If client gesture timing is used, carry measured relative intervals and record the accepted mapping. Keep mapped acquisition, arrival and scheduled application distinct. Raw monotonic clocks on different machines have unrelated origins.

### Reference arithmetic

For a fixed-rate domain with positive rational rate `p/q` steps per second at 1×, define `D = 1_000_000_000 × q`. From elapsed simulation nanoseconds `t`, compute `(steps, remainder) = divmod(t × p, D)`. Use wide checked integer intermediates. Incremental updates add `delta_ns × p` to the saved remainder before division. Retain the remainder through pauses, speed changes and checkpoints. Settle each previous rate before changing it. Browser implementations must retain integer precision over long sessions.

For this reference, tick k starts at k × D / p ns. Process newly due inputs for boundary k in committed order before integrating interval k. The first eligible boundary for an input at t is `ceil(t × p / D)`. If the boundary already committed, record the actual later boundary. Distinguish the state just before boundary inputs from the state after them in a checkpoint. Replaying the recorded assignment must apply each event once. Multiple inputs at one boundary retain their original times and sequence. Adaptive solvers must reproduce or record their accepted substep decisions.

At 240 Hz there are exactly 15 integration steps per beat. Repeating a truncated 4,166,666 ns step loses 13.824 ms per day. Integer phase accumulation avoids that drift. Other rates remain available. A 600 ms timeline lasts 600 ms of simulation time at any output rate, including uncapped. Offline faster-than-real-time execution is a separately identified mode.

**Prove it.** Run the [boundary vectors](timing-vectors.json) with single jumps, irregular partitions, repeated zero deltas and 1× playback interrupted by pause and rate changes. Test actual 600 ms event completion under 30, 60, 144 and uncapped presentation and a pointer flood. Log source time, committed tick, wall time and first visible presentation separately. The first displayed final image can be late. It cannot make the state transition early.

## T2 · Record causes and dependencies in a sparse sidecar

The exact binary layout is a design choice. A compact implementation can group by beat, delta-code integer offsets and sequence gaps, and reference already recorded payloads by stable ID. Preserve the following semantics.

| Record | Required information |
|---|---|
| Stream start or new epoch | Session and timeline identity, engine semantics version, effect package and asset digests, canonical world dimensions and units, arithmetic policy, time domains, RNG algorithm and seed or stream state |
| Active input | Sequence, exact offset, target, effective step or phase, payload, applicable source revision and atomic group |
| Progress | Last contiguous sequence, committed time through which inputs are complete and required source positions |
| Checkpoint | Exact cut in time and sequence, source references, tick phase, RNG and operator state, live particles, sleeping stock, constraints, pending work and input state sufficient to reproduce the next step |

Record actual drivers such as normalized pointer paths and button edges, accepted weather values, layout and support changes, impulses, explicit quality changes that alter simulation, and plan transactions. Refer to terminal revisions when the exact input is recoverable there. Where the terminal stream coalesces a transient change, record the missing semantic input on this channel. An anchored terminal may have multiple views. Preserve the original view mapping for input and use the viewer's projection only for drawing. Record a resolved pick if the source geometry cannot be reconstructed. Avoid recording the same impulse both as input and as a derived result.

A sidecar file and a live multiplexed channel must decode to the same ordered records. Key them by session, stream epoch and sequence. A split, reconnect or retransmit must preserve that identity.

Use deterministic RNG streams keyed by stable identities, with reproducible arithmetic and merge order across workers. Specify rounding, overflow and transcendental behavior for portable replay. Version or supply canonical data for font-dependent coverage, SVG geometry and other machine-dependent inputs. A seed alone cannot determine any of these. Validate the simulation digest independently from cell, ANSI and graphical output.

Reuse chunk identity and the existing compressed storage policy where convenient. Idle intervals can be implicit. A running deterministic scene can evolve between inputs without per-frame records. Carry progress on existing synchronization messages when possible. Account for checkpoints and control traffic separately. Ordinary terminal capture remains unchanged.

**Prove it.** With identical terminal input and timestamps, compare terminal records with behavior detached, attached and suppressed. Verify text search and copy. Disable the behavior track, remove it, and try an unavailable package. Terminal playback continues. Report missing or incompatible behavioral state explicitly.

## T3 · Sync, reconnect, seek and reverse

Both streams advance independently. For exact presentation, choose the latest source time covered by contiguous behavior input and all referenced terminal revisions. A known silent interval is valid coverage. Missing packets are unresolved. Keep live terminal input and display responsive when the behavior stream is late. Indicate the lag, temporarily withhold dependent visuals or recover from a compatible cut. A late event must retain its recorded timing.

On reconnect, resume by stream epoch and sequence, discard duplicate delivery and recover missing ranges. Apply a snapshot and its suffix once. Use bounded queues. Coalesce superseded presentation work. Retain committed input ordering under pressure or report a gap explicitly. Use a jitter buffer and clock-offset estimates for display pacing only. Track source-to-view lag and clock uncertainty separately from deterministic state equality.

For a seek, locate a compatible checkpoint at or before the requested cut, reconstruct its required terminal state, then replay the ordered suffix. Reverse across irreversible operations by restoring and replaying forward, optionally caching a bounded recent window. Record checkpoint size, reconstruction time, repair traffic and replay work before choosing spacing. A keyframe index can locate a checkpoint quickly while a dense simulation still takes time to restore.

**Prove it.** Compare canonical state at matched cuts for uninterrupted playback, late join, repeated seek, reverse, reconnect, duplicates, packet reordering, worker jitter and a four-minute boundary. Include native and browser clients, equal-time events, old and new terminal geometry and a gap in one stream. Report first divergent field, event and tick. At rest the simulation schedules no recurring work. On the next event it computes elapsed time from its anchor.

## Why gesture timing needs its own record

The inspected [libth constants](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/mod.rs#L110-L121) define 16 beats per second. [Capture](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/holder.rs#L110-L130) receives elapsed nanoseconds. [Sub-beat presentation](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/subbeat.rs#L103-L113) spreads pictures across a beat. The [native](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/mouse_spline.rs#L168-L176) and [web](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/pinot_pointer.js#L122-L139) pointer paths use report midpoints. The [player guide](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/PLAYER.md#L140-L147) describes a different offset convention. Reconcile that documentation with the actual installed readers while retaining compatibility with existing archives.

For an isolated test of that web function, four same-beat reports produced 7.8125, 23.4375, 39.0625 and 54.6875 ms. Those are display times. The following test makes the physics consequence visible.

| Input across columns 0, 4, 8, 12 | Captured times in ms | First eligible ticks at 240 Hz | Endpoint speed in cells/s |
|---|---|---|---|
| Fast flick | 1, 3, 5, 7 | 1, 1, 2, 2 | 2,000 |
| Slow drag | 1, 19, 37, 55 | 1, 5, 9, 14 | 222.222… |
| Legacy display spacing for either | 7.8125, 23.4375, 39.0625, 54.6875 | Presentation only | 256 |

The flick is nine times faster. Use an unclamped linear test field and assert that ratio before any physical limits. A production effect can have its own force curve. Both clients must reproduce the same result for each gesture. Legacy recordings retain estimated visual timing. Exact acquisition times cannot be recovered retroactively.
