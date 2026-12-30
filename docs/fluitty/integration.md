# Backmux full-screen FluiTTY integration · BM-94

This branch has a real console path and a limited set of effect controls. It does **not** meet the full weather or RC acceptance criteria. The [contract](contract.md) and [UI matrix](surfaces.md) retain the broader requirements. The [RC references](README.md) govern engine behavior. The dated experiments remain evidence for earlier revisions only.

## Build and try

Use a checkout with libth initialized and Git read access to the private RchGrav/FluiTTY repository. Cargo.lock pins FluiTTY revision `6ac017f88a7c4612c7f542f4e38cc4286d6bbe3b`. No sibling checkout or experimental linker flags are needed. Private dependency access is an outstanding distribution issue for public source builds. Run in this worktree with a fresh test home or nested console.

```sh
CARGO_NET_GIT_FETCH_WITH_CLI=true make -j16 backmux backmux-test
make screen-test
tests/test_behavior_checkpoint.sh
bash tests/test_console_fluitty.sh
bash tests/test_console_effects.sh
bash tests/test_console_world.sh
bash tests/test_console_optics.sh
bash tests/test_console_smooth.sh
SCROLL_CACHE_CASE=motion bash tests/test_scroll_cache.sh
tests/test_console_behavior.sh
cargo test --locked -p backmux-app -p backmux
./backmux shell
```

## Session-wide Effects (#228)

Press **Ctrl-Space e** for the [two-column Effects dialog](../effects.md#effects-controls). It controls one weather world for the console. The 58×16 dialog compacts to 46×13 without its hint. At 12 available rows the list scrolls to reveal Reset world. Smooth scrolling is an off-by-default console preference. It animates pane-local row movement while the terminal and history retain native text. Move with Up/Down or j/k, cycle with Left/Right or h/l, and press Enter to apply weather or toggle a setting. Click the arrows or the value, or drag the speed knob. Esc, q or a click outside closes it. Quick keys f, s, b, r, t and o select flurries, snow, blizzard, rain, thaw and Clear. Use the Weather row for Heavy snow, Thunderstorm or local conditions. Press w for the local report, v for visibility, d to drain or x to reset. Secondary drag rolls and lifts snowballs. Only the test binary has the m fixture for SnowRef artwork.

The [C ABI](../../include/backmux/app_fluitty.h) uses the previously reserved byte in `bm_scene_input` for `smooth_scroll` and appends a by-value `bm_scroll_motion`. Rebuild both sides together and zero-initialize absent events. Backmux imports its own weather package. The optional historical conformance suite uses lab fixtures only in test builds. The console starts with `water_flow` 0 (Across panes), `drainage` 0 (Auto-level), `inhabitants` true and `drain_open` false. Other flow values are 1 Per pane and 2 Porous. Drainage values 1, 2 and 3 select Soil, Manual and Open. Open keeps the outlet open. Drain water sends a one-shot `drain_open` request independently of that preference. The pinned engine has a level-triggered outlet, so a one-shot holds it open for one simulation second. The host retains a request across superseding prepares. Reset drops the world and detaches its current sidecar. Clear stops new precipitation with a 1.6 s fade and retains the world.

The [weather package](../../crates/backmux-weather/README.md) owns precipitation and lighting recipes, material colors, drainage settings, SVG artwork and animal steering rules. FluiTTY evaluates the material graph and the jointed populations. The console installs one package when a world first activates. A report updates coupled material inputs together. The separate `inhabitants` binding suspends or resumes the populations. The recorder stores all three choices and the effective outlet state under `EnvironmentValue.report`. Settings changes use the existing active input record without forcing a checkpoint. An unchanged report produces no new input. Checkpoints include the installed package, poses, individual traits and the host's protected blank barriers.

The shared speed slider saves `fx-speed` and applies across the console until Ctrl-Space p changes a zone override. It controls UI motion. The simulation follows monotonic time. Default colors use the screenshot theme RGB channels (#16181d and #d8dadf) for compositing and retain their default ANSI provenance. Both the watermark and FluiTTY resolve indexed terminal colors with the shared palette in `cell.rs`, retaining indexed provenance for ANSI output. Palette indices 236 and 237 resolve to RGB grays 48 and 58.

The [engine tests](../../crates/backmux-app/src/fluitty/scene_tests/effects_menu.rs) exercise physical drainage under rain and forward/reverse playback across preference changes. The [console test](../../tests/test_console_effects.sh) captures every row in text and PNG at 80×24 and 100×30. Set `BACKMUX_EFFECTS_EVIDENCE` to retain the captures. The [Blizzard test](../../tests/test_console_fluitty.sh) uses the same directory for `snowman.png` and `snowman.txt`. On the 100×30 macOS fixture, dense coverage at `7619a8ff` erased both colored accents. At `5a3346ce`, the nose appeared on row 23, the scarf on row 24 and all 12 sampled torso cells remained white. The companion weather test checks the figure from tick 20 through tick 410.

### Optical composition

The host resolves default, indexed and explicit colors, reverse video and
protected cells from the current terminal snapshot. The retained engine
reads optical tags from individual material samples. Water uses transmission
with background first, then foreground. The canopy attenuates both channels
and a discharge illuminates both. No host rectangle approximates the water
line or cloud boundary. When a sample disappears, the latest source wins.

The default solver lifts eligible ink first, then dims the material when
necessary. The [signed test](../../crates/backmux-weather/tests/snow_optics.rs)
checks 8-bit endpoint colors using an independent OKLab calculation.
The pre-optics gray-on-white case returned a signed difference of −0.765,
which passed the old absolute-value test. Affected text now requires
foreground L minus background L of at least 0.18. Intentional pure-black
ink may stay dark if already legible. Dark gray and red do not qualify.
Black pigment over explicitly black paper needs no correction on its own.
Cloud attenuation and brightness changes precede contrast balancing.

A lone flake cannot recolor a letter background. Dense material can reach
behind letters and through gaps. As coverage increases the renderer moves
from Braille through blocks to continuous color. It feathers contrast
corrections across six columns and three rows within the material. The
[retained comparison](../../crates/backmux-weather/tests/support/optical_layers.rs)
moves and erases a letter and compares each frame with fresh composition.
It also exercises five channel orders and all 16 saturation levels.
See the [weather demonstrations](../../crates/backmux-weather/README.md#weather-over-terminal-colors)
for the rising water, cloud, flash and nested console checks.

### Display motion and terminal ownership

A published VT translation carries the preceding generation and a signed
row offset. The adapter negates the VT source delta, so negative moves the
visible text up. The region uses display coordinates with exclusive bottom
and right edges. Surface ID zero means no event. History uses base zero and
the difference between two successfully displayed positions. A return to
live by wheel uses the distance from the last displayed page.

The console offers at most one unambiguous translation per frame. Opposing
moves in a publication, simultaneous moves in two panes, changes of layout,
a stale generation and jumps without surviving rows use native updates.
The host owns the motion value until the retained commit. It never borrows
a pane buffer between frames. The [movement tests](../../tests/scroll_motion_test.h)
cover signed subregions, synchronized output, coalesced wheel events, a
delayed viewport and an immediate reversal.

On a valid move Backmux installs FluiTTY's `smooth_scroll_plan()` before
publishing the new snapshot. The engine captures the previous glyphs using
the host's 8×16 font. Both nodes receive the same half-open bounds. The
signed offset and 400 ms duration belong to `scroll_motion`. Another move
in the same region increments `scroll_capture.trigger_seq` before the new
text arrives. Reversing direction preserves fractional coverage. A different
region starts a fresh capture. Disabling the setting cancels the plan and
restores the latest native cells. Reset world retains the preference.
Neither the displayed dots nor the glyph leases enter copy or Pinot data.

The [ANSI regression](../../tests/scroll_motion_render.h) parses the emitted
bytes with a second terminal. It checks quarter, half and three-quarter
positions in both directions, the fixed rows and neighboring pane, reversal,
concurrent edits, cancellation and idle handoff. With `6ac017f8`, an early
lease blanked the translating region before the first tick. A source edit
at 200 ms restarted elapsed time, leaving the label center at 19.44 dots
after 300 ms instead of 18.93. With a local FluiTTY candidate leasing only during
projection, the centers were 20.93, 19.93 and 18.93 dots on the way up and
the reverse on the way down, with or without the edit. The adjacent pane
and fixed rows remained native. The replay test compares all 480 cells and
the engine digest at seven cuts in both directions across a mid-scroll
checkpoint, another source edit and cancellation.

Set `BACKMUX_MOTION_DIR` to
an existing directory for the motion case above, then run
`python3 tests/weather_motion.py --frames "$BACKMUX_MOTION_DIR/smooth-scroll.json"`.
The [live console test](../../tests/test_console_smooth.sh) opens Effects in
an 80×24 session and compares both aligned frames with the source program.
Set `BACKMUX_OPTICS_EVIDENCE` to save its screenshots.

The [one-world regression](../../tests/test_console_world.sh) checks motion
on both sides of a split as focus and the Window Panel change. It verifies
the session, source epoch, contiguous sequences, CRCs and simulation cuts.
The [wildlife sequences](../../crates/backmux-weather/README.md#watch-the-interactions)
also compare retained presentation at one worker with fresh four-worker
checkpoint replay through an octopus grip and release.

## Implemented path and boundaries

* `b9ee6214` removes the old graphics path. Weather monitoring, requests, report expiry, alerts and location remain in the weather service. The app depends on weather even without fx. Static registry artwork still uses the optional resvg feature through fx. Historical C tests and old menu assertions are preserved as inactive fixtures in `tests/fixtures/legacy-effects`. Current tests exercise the surviving behaviors and new controls. Retired preferences never restart the old engine.
* `4f232d24` introduced full-screen clean presentation. The process manager and terminal stack still supervise, parse, store and record programs. `src/console/mux_draw.c` composes cropped visible programs, dividers and labels. Before copy highlights, popups, bar, artwork or feedback, `mux_scene.c` borrows the clean plane and ownership mask. It passes observations and commands via `include/backmux/app_fluitty.h` included from app.h. C additions adapt existing console controls and buffers. The application and simulation remain Rust-owned.
* One UI thread owns a Sink through `bm_present_frame` to `bm_present_drop`. No cross-call host borrows. A world is allocated on demand. `crates/backmux-app/src/fluitty/surfaces.rs` compares the clean projection to its owned shadow, synchronizes TerminalSnapshotView, and submits each contiguous run of changed glyphs or combining marks as a half-open WriteRun in one ordered batch per projection. Overlay and attribute changes do not release supports. The source is a **single synthetic display revision**. Ordered per-program commits, scroll lineage and historical payloads in the proposed contract remain outstanding. Output coalesced between samples can be missed. The host also tags interior divider cells in the simulation input while keeping the visible lines in protected chrome.
* The Rust wait loop uses the earlier of its existing events and the scene deadline. The host only schedules interpolation while parameters are changing and otherwise follows next_deadline_ns. The engine runs 16 ms steps, with a shared scheduler and no focus check. Each render consumes measured elapsed time with suspended-client debt bounded to 250 ms. This is a maximum catch-up interval, never a sleep. Dropping the client drops the world. A clean session has no scene timer. No changes to broker lifetime or PTY bytes.
* `fluitty/mod.rs` maps changed spans, marks, widths, colors, modes and protected chrome including opaque spaces. The active engine borrows the same output session during retained presentation and restores it before WriteAccepted. The host advances with `step_retained_ns` and commits the effects and terminal layers together. No parallel ANSI writer. Successful synchronous writes commit the shadow. No physical PresentationAck is fabricated. Resize resets the endpoint, resynchronizes geometry and cancels stale text leases. A plan error invalidates the baseline and drops the scene. Output failures propagate. S4 now uses the same HostOutputSession for inline attach, chat, Record Manager and layout restoration. See [the cutover report](s4.md).
* Process capture remains upstream. GUI capture runs before decoration. Explicit whole-display capture reads the committed graph and preserves protected UI. A separately restored follower uses its standalone canvas. The clean shadow and future slide sources stay separate. The enclosing terminal in a nested test sees all emitted bytes as ordinary child output.

### Retained scene protection (#226)

Full-screen Record Manager playback and travel frames register an explicit
snapshot. In-pane history registers its own private image alongside sibling
PTY views. Same-size images retain their surface, publish changed row spans
and keep their cursor in the presentation request. An empty live workspace
still uses sparse painted regions. See [retained composition](retained-cutover.md)
and [200 × 60 measurements](performance.md#native-presentation-at-200--60).

Before drawing selection, windows, the bottom bar and other overlays, the console
publishes `bm_scene_input.protection`. The compositor tracks ownership changes
as it clears and repaints cells. Restoring a cell's previous mask and role cancels
the pending change. One 32-bit slot per display cell records the previous flags
and the position in a reusable list of changed indices. The list grows with peak
pending changes. These buffers are allocated on demand and released on resize,
scene clear or compositor destruction.

`bm_protection_delta` identifies the previous publication (`base`), the current
nonzero `generation` and `count` flattened cell `indices`. The first base is zero.
An unchanged generation carries no indices. Rust owns its mask, roles and view
descriptors. A matching base updates only indexed bytes that changed. Initial
attachment, a changed grid or role-plane size, or a missed generation requires a
complete snapshot. A null delta uses the previous and current sparse pre-overlay
paint journals. Callers using this path must index protected cells when painting.
All pointers expire on return from `bm_scene_prepare`. Later UI writes affect
terminal protection without creating physical ledges in the source.

`bm_scene_copy_stats` returns counts for the last retained preparation, including
view descriptor bytes and protection cells visited. These counts exclude terminal
rendering and the compositor's own draw operations. The Linux review of
`02755fcb` measured 6,000 B and 60,000 B copied on unchanged 30×100 and
300×100 frames. On macOS the [C ABI test](../../tests/behavior_protection.h)
measured 0 B for both planes and views at both sizes. A new divider copied
one mask byte and one role byte. The indexed path visited zero then one cell.
The fallback with a 100-cell name row visited 200 then 201 journal entries at
both sizes. The test also checks removal, role-only changes, a superseding
prepare, generation gaps, invalid offsets and the source under a late window.

## Behavioral recording and playback

The default detached scene emits zero behavioral bytes. A console started with `BACKMUX_BEHAVIOR_SIDECAR=/private/path/demo.pinot` appends to `demo.fbeh` and uses that file for native replay. New files request mode 0600. The track contains glyphs from the displayed console, potentially spanning multiple programs. Protect it as terminal output. The value `1` selects in-memory following and native lookup of the selected pane's own recording. The terminal transport and its search, copy and selection data stay independent.

With a retained display and nonempty views, `bm_scene_prepare` queues owned metadata. `bm_present_frame` stages the graph. `Scene::commit_source` reads the staged physical layers and advances the scene before `commit_and_present_retained` commits the terminal and world together. Cursor masking follows the current terminal modes. The inspection shadow borrows the resulting damage runs after a successful write. Borrowed frames reach the same source update directly. The console attaches and drains after successful presentation so the initial checkpoint includes the committed glyphs. On restore, the adapter reapplies the checkpoint’s playable bounds explicitly. A later glyph edit therefore keeps the name row and bottom bar outside the simulation.

### FBEH v1 wire contract

The outer packet version is independent of the engine semantics version.
Backmux writes FluiTTY's `ENGINE_SEMANTICS_VERSION` (2 for the glyph-transform runtime) into `StreamStart`. The FBEH framing version remains 1.
The native player validates it before restoring a world. The browser also
checks compatibility before accepting streamed checkpoints. Incompatible
behavior prevents effects replay and leaves native Pinot playback available.
A historical FBEH packet can still be decoded for inspection.

The file concatenates self-contained packets. Each starts with ASCII `FBEH`, little-endian u16 version 1, then unsigned varint session ID and stream epoch. Each beat frame has a varint length, frame bytes and a little-endian IEEE CRC32 over those bytes. Frame bytes begin with a signed beat delta and unsigned record count. Each record has signed sequence and nanosecond offset deltas, one-byte tag, one-byte dictionary mode and varint payload ID. Signed deltas use zigzag varints. Beat and sequence start at zero per packet, offset at zero per beat. Mode 0 defines a varint-length UTF-8 JSON object, mode 1 references a prior definition in the same packet. One beat spans 62,500,000 ns. Apply in sequence order.

| Tag and JSON `kind` | Fields and meaning |
|---|---|
| 0 `StreamStart` | `session_id`, `timeline_id`, `stream_epoch`, `engine_semantics_version`, `package_digests`, `asset_digests`, `world_dims`, `arithmetic_policy`, `time_domains`, `rng_algorithm`, `rng_seed`, `rng_streams`. The console supplies the Unix nanosecond attachment time as both session ID and timeline origin. The C attach hook uses its caller's session ID for both. Simulation cuts retain the engine's elapsed time, including on a mid-session attach. |
| 1 `ActiveInput` | `sequence`, `beat`, `offset_ns`, `precision`, `target`, `effective_step`, decimal-string `phase_remainder`, `payload`, `source_revision`, `atomic_group`. The host distinguishes the acquisition timestamp from `applied_ns`, the pre-integration instant. Payload variants include `EnvironmentValue`, `PointerPath` and `LayoutOrSupportChange`. |
| 2 `Progress` | `committed_ns`, `last_contiguous_seq`, `required_sources` and the optional Backmux extension `simulation_digest` as an array of 32 bytes. At an exact progress cut, replay verifies this digest when present. |
| 3 `Checkpoint` | `cut_ns`, `cut_tick`, `cut_sequence` (preceding sequence), `boundary_phase`, `source_refs`, `clock_phase`, `rng_state`, 32-byte `simulation_digest` and engine JSON bytes in `snapshot_payload`. The host adds `backmux_source` as `[[rows,cols],seeds]` plus optional `backmux_barriers` ranges and `backmux_pending` pointer samples. A checkpoint covers its own cut without a later progress marker. |

The pinned FluiTTY `ProgressRecord` has no digest member. Its decoder accepts Backmux's extra field and drops it when serializing again. Backmux accepts that original three-field form without a digest comparison at progress. The checkpoint digest remains mandatory. The regression `host_progress_extension_is_optional_for_the_pinned_engine` exercises both decoders. The sparse source fields also belong to the Backmux host and must survive transport for faithful foreground replay.

A source revision contains `pane_id`, `buffer_epoch`, `alt_screen`, `commit_seq` and `output_seq`. Within an epoch, a foreground edit advances the commit by one. `LayoutOrSupportChange` carries `cols`, `rows`, `playable_bounds`, `support_revision` (the new commit), `applied_ns`, changed `edits` and ordered semantic `ops`. Each edit uses the seed tuple `[row_major_index,base_scalar,width,semantic_flags,[r,g,b]]`. A NUL scalar clears the glyph. Replay feeds the operations and rebinds damaged cells with the host font. A scroll impulse instead carries `updraft` at the existing revision. A `scroll_motion` input at the existing revision precedes the post-scroll glyph edits. Its tuple is `[prior_instance_or_null,trigger_seq,band_or_null]`. The band is `[top,left,bottom,right,offset_rows]`. A null band cancels the instance. The initial seed list omits blanks and protected chrome. Each entry in `backmux_barriers` is a sorted, nonoverlapping half-open range `[start,end]` of row-major indices occupied by solid chrome, including blank cells. Replay restores this geometry without recording UI labels.

Attach, explicit requests and structural changes such as layout, ground bounds and first weather activation capture full engine checkpoints. Progress can trigger another after 480 beats (30 seconds of simulation) since the previous checkpoint. Ordinary edits do not checkpoint. The live queue holds 64 packets. A full queue reports backpressure before committing another packet. The C drain hook returns the required size without popping on a short or null destination.

The C attach path and packet buffers are borrowed for the call. A null path selects memory only. The producer owns the independent sink returned by `bm_scene_behavior_follower` until detach, reattach or drop. Pass complete packet bytes to `bm_scene_behavior_ingest_live` and use `UINT64_MAX` for the receiver's committed horizon. `bm_scene_behavior_matches` compares the digest and composition over the same source. The caller owns a successful `bm_behavior_player_open` handle until `bm_behavior_player_drop`. After a successful seek, `bm_behavior_player_render` borrows a writable rows × columns display copy and a 32-byte digest destination.

Native open validates the first stream header and retains its file and origin. `bm_behavior_player_origin_ns` returns `timeline_id`. At absolute Pinot time `at_ns`, native playback outside scrollback requests `at_ns - max(first_ns, origin_ns)` when nonnegative. The browser subtracts the positive difference between the origin and the known Pinot run start from elapsed time. If the run start is unavailable, it uses elapsed time directly. Live mode requests the contiguous horizon. A seek selects the nearest indexed checkpoint and contiguous suffix. Forward playback extends a committed world, while reverse seeks restore and replay. The independent live follower uses the same source and engine logic. FluiTTY saves the package, agent state and particle pool, including the separate `driven` list for material emission. It caches the immutable package digest across progress cuts. Backmux binds the recorded source and restores the checkpoint directly, even when an edit preceded attachment. Replay checks clock, RNG, canonical digest, input sequence and required source revisions. An incompatible snapshot or digest mismatch suppresses the effect. Replay never rebuilds a plan from the latest glyphs. Native drawing uses a private frame and only overlays occupied cells matching the recorded foreground. See [the C interface](../../include/backmux/app_fluitty.h).

### Operator HTTP access

The browser opts in with `behavior=1`. `GET /api/terminal/{target}/behavior` requires an operator session and a registered renderer. Responses are uncached. Send the returned file identity `ETag` in `If-Match` on subsequent requests.

* With no query, the response starts at byte zero. `after_bytes=N` seeks directly to N. Binary pages target 8 MiB with whole FBEH chunks, allowing a single larger chunk. `X-Backmux-Behavior-Length` gives the observed end. The initial page also carries `X-Backmux-Pinot-Start-Ns` when the run start is available. At EOF the response is 204, or `wait=1` with an offset waits for a filesystem event. A changed identity or out-of-range offset returns 409.
* Historical browser playback first requests `directory=start`. It receives only the first binary StreamStart packet (at most 65,536 B), the observed length and the Pinot start when available. The browser verifies the header, maps elapsed time to simulation time, then requests `directory=cut&cut_ns=N&through_bytes=B&session=S&epoch=E`. The server selects one checkpoint and the contiguous suffix covering N within that prefix. The next seek requests its own entry on demand. No raw checkpoint payloads cross this path.
* `directory=live` selects the latest session and committed horizon. Only live followers subscribe with `directory=live&after_bytes=B&wait=1`. An append extends the framing index and the selected engine interval. A stream awaiting its first checkpoint or missing a sequence returns `{"lagging":true}`. Scrubbing or closing the pane cancels the wait. A live 409 clears the old identity and restarts discovery.
* Both directory lookups return one JSON entry. Decimal strings encode `session`, `epoch`, `origin_ns`, `target_ns`, `horizon_ns`, `checkpoint_ns`, `checkpoint_seq`, last applied `sequence`, checkpoint `steps`, `rate_num`, `rate_den` and `remainder`. Other fields are boolean `paused`, numeric `suffix_count`, hexadecimal checkpoint `digest` and `expected` (the recorded digest for the exact selected checkpoint or progress record, otherwise null). The server retains the prepared engine for projection. The horizon describes the selected window.
* `target_ns=N` requests the projected frame. Optional `through_bytes=B` limits replay to the observed prefix. The browser supplies the same prefix, `session` and `epoch` as the selected entry. JSON includes decimal strings `session`, `epoch`, `sequence`, `target_ns`, `checkpoint_ns` and `tick`, numeric `suffix_count`, `cols`, `rows`, hexadecimal `digest` and `cells` tuples of index, code point and packed RGB. The browser checks identity, sequence, cut, suffix count, BigInt rational clock and any expected digest before drawing. The overlay skips occupied positions and non-ASCII rows to protect terminal text.
* Successful body responses include `X-Backmux-Behavior-Read-Bytes`, the number of bytes read from the sidecar for that request including index read-ahead. This excludes Pinot metadata and HTTP headers. Directory and binary responses include `X-Backmux-Behavior-Length` for the selected prefix.
* The 64 MiB limit applies to one page or selected replay window. The server retains up to 16 offset indexes (4,096 checkpoint positions and 8,192 recent progress boundaries each) and four idle replay engines. It extends framing through the covering cut, checking for co-timed records. Replacement and truncation invalidate retained state. Up to two readers run on the blocking pool. The browser treats 404 as absent, 401/403 as disabled, 409/413/429 as lagging and malformed data as corrupt. Terminal playback continues.

### Regression measurements

* The earlier Linux 100×30 blizzard probe reached 95,430,907 B after 32 single-cell edits. On macOS, `tests/test_behavior_checkpoint.sh` measured 14,598,103 B initially (previously 3,413,196 B before embedded artwork and populations) plus 32,903 B for those edits and progress. It checks one checkpoint, 32 one-cell changes and exact forward, reverse and continuation frames. All six blizzard runs (attach at 0 or 192 ms, with original text, with a 96 ms edit, or with that edit plus wind) reproduced all 3,000 cells at 192 ms, after an appended glyph change at 208 ms and again after reversing to 192 ms.
* At 4,192 ms the earlier Linux probe reported 5,783,201 to 49,165,064 B read and 280–306 to 2,068–2,098 ms as future history grew. The local framing test holds the cut fixed with 32 and 256 future chunks. Both cold reads total 12,936 B including 640 B of indexing and four selected chunks in a 12,296 B input buffer. A separate real-engine test with 1,194,247 and 12,548,233 B archives decodes 597,776 B in two chunks in both cases. Repeated requests, including after a future append, decode zero additional bytes. A 561 B tail from 75,498,822 B reads exactly 561 B. These are byte and chunk measurements on independent fixtures, without a new Linux latency measurement.
* The earlier Linux browser probe downloaded 5,783,125 B then 49,164,988 B for the same 4,192 ms cut. On macOS the production Node client against two cold HTTP tracks (29,197,139 B and 248,199,187 B) requested three responses totaling 10,783 body bytes each. Measured sidecar reads were 14,602,954 B and 14,603,082 B. The extra 128 B checks the next header for a co-timed input. The frames match at tick 262. To reproduce, set `BACKMUX_BEHAVIOR_FIXTURES` to an existing private directory when running `tests/test_behavior_checkpoint.sh`, then run `node tests/behavior-scaling.js /path/to/left.fbeh` from `web/` with a built `backmux-test`.

## Weather integration checks on macOS

The thunderstorm export with 89 cropped textures fell from 4,216,857 B to 3,611,813 B after omitting empty emission planes. Standalone `scene-lab --load-package` ran 24 ticks with a closed material ledger. The [migration index](../../crates/backmux-weather/MIGRATION.md) covers 14 integration suites and seven reference suites. Only the historical palette oracle uses its old trajectory fixture. The production wire round trip, three-distance rendering and interaction tests exercise the articulated populations. In the thaw test, 36 caps melted into a visible pool with volume 384.557. Opening the drain reduced it to 0.00242 after 600 steps, with the restored and uninterrupted worlds at the same digest.

On the 100×30 nested console, the name bar previously reduced sky occupancy to 53 Braille cells. A five-second Blizzard capture with the inlet below that row showed 367 cells in rows 2–20. The 80×24 capture showed 267. Across both sizes, 15 frames each preserved all 6,570 sampled nonspace glyph positions and all 2,010 indexed banner backgrounds remained nonblack. In the top eight content rows of the flash and rain captures, the number of originally slate samples with an RGB sum under 40 fell from 991 to zero. These measurements describe the sampled frames.

## Weather requirements and scope

The additional host references are `~/brain/weathersim.md` §7, `Environmental-State-and-Backmux-Snow.md` parts I–III and `Backmux-Snow-Physics-and-Interactions.md` §§2–13. Their 48 system descriptors and 24 transition examples define interacting phenomena. The RC supersedes historical per-pane timing and rendering examples. No historical particle solver is linked.

| Requirement | Implementation or dependency | Evidence and gaps |
|---|---|---|
| Independent weather inputs | `crates/backmux/src/weather/{nws,local}.rs` and matching C sky carry snow presence, severity, signed wind, temperature in °C and report validity | Structured snow intensity takes precedence over mixed phrases. Blizzard overrides intensity. Unknown temperature is NaN. Probability never sets snowfall rate. Local unavailable or expired reports stop new emission. Live network test remains opt-in. |
| Weather ownership | `environment.rs` translates controls and observations to EnvironmentReport. Scene applies changed reports to one HostEngineSession. Manual weather uses the report alone. The console offers weather controls only. | One material drive supplies the snow terrain, hydrology and rate scaling. The host retains no independent particle positions. |
| Reversals | Retarget a 1.6 second smoothstep from the last applied values. Normalize snow by the stronger class bias and interpolate the rain share, flux, temperature, wind, cloud, thunder, fog and haze. Clear fades precipitation. Reset world drops the scene. | The scale 0.2–5 applies to snow and rain, including local precipitation. FluiTTY limits target flakes to 8,000. Pixel overlap and settling affect visible density. A mixed report with no measured ratio gets an assumed 50% blend. |
| Observations | Pass solar arc, daylight, cloud, latitude and sidereal radians, lunar phase, temperature, signed wind and precipitation. The host maps air codes for fog, haze, smoke and ice to binary strengths. | Other drivers retain engine defaults. Manual blizzard uses +0.85 wind. Manual rain uses flux 0.55 at 3 °C, thunderstorm 0.8 at 16 °C with full cloud and thunder, thaw 8 °C. Missing temperature falls back to −1.5 °C. These are visual choices. |
| Ground and air | PlayableBounds excludes the name row and bottom bar when present. Forward timed secondary down, drag and up plus non-consuming hover. In weather modes `mux_scroll_live.c` aggregates nonblank primary pushlines into one ScrollUpdraft per visible live pane feed after parsing. | The rectangle covers the union of displaced text columns, including intervening spaces. Partial scroll regions, alternate screens, history, playback and feeds without pushline callbacks lack that signal. The engine currently uses columns and line count, ignoring vertical bounds. This cannot replace per-source scroll lineage. |
| Foreground | Weather leaves glyph ownership with the terminal. The host no longer installs demo plans. | Resize tests verify both cells of a wide pair and exact ANSI output for an edited glyph with indexed text and truecolor background. |
| Remaining catalog | BM-122 through BM-124 are engine deliveries. The Backmux path exposes only the controls listed above. | The package tests cover selected interactions and ledger closure. Full 48-system and 24-transition coverage, automatic world persistence across client exits and parity across backends remain unverified. |

## BM-128 verification on Linux with FluiTTY 7f0be18

[PR 7](blizzard.png) and [PR 8](snowman.png) use the same 100×30 procedure below. The new test in `tests/check_snowman.py` uses the existing PNG reader to sample the centers of all eight possible dots in each cell across columns 69–71. On PR 7, the scarf appeared on both rows 24 and 25, sharing row 24 with the carrot. That capture fails the new check. On PR 8 the nose occupied row 23, the scarf row 24, and all 12 central cells in rows 25–28 were snow white. The hanging tail is outside those columns. The source text grid contained zero Braille dots. These fixed coordinates cover this geometry only.

[Raw paired runs](snowman-runs.jsonl) use the same 252×70 procedure below with PR 7 executable fe73489 and PR 8 executable 30c0f88. The client, program broker and enclosing terminal each use one core as 100%. Two trials per build cannot establish small speed differences.

| Build | Client % | Broker % | Outer % | Client writes |
|---|---:|---:|---:|---:|
| PR 7 blizzard | 21.260 | 1.098 | 23.855 | 629 |
| PR 8 blizzard | 21.657 | 1.098 | 24.153 | 634 |
| PR 8 blizzard | 21.557 | 1.098 | 24.650 | 635 |
| PR 7 blizzard | 21.357 | 1.098 | 23.752 | 628 |

FluiTTY workspace tests passed 84/84 and the minimal host adapter passed 3/3. The effects-enabled Backmux Rust test migration described below remains open.

## BM-127 verification on Linux with FluiTTY 78dbc7f

[Previous blizzard](blizzard-before.png) and [updated blizzard](blizzard.png) show separate nested Backmux 100×30 shells at 100% strength. Add the snowman, start a blizzard, wait for the program to emit WEATHER-READY after five seconds. Compare the host screenshot to a separate text capture from the source. The host text grid on rows 2 through 20 went from 71 to 424 occupied Braille cells (78 to 647 lit dots). These include text ledges and wind streaks. Each text capture is a separate frame from the PNG. Neither source contained Braille. The updated figure spans rows 23–28 with eye gaps, arms and a red scarf. Red still covers much of the torso. The bottom bar is clear at column 70.

The added check in tests/test_console_fluitty.sh requires at least 250 occupied cells, checks the upper figure by dot density, and verifies the program and bar remain clear. The previous capture fails the density check. FluiTTY's own 100×30 test also checks colors. These snapshots do not establish temporal smoothness.

[Paired raw measurements](blizzard-runs.jsonl) repeat the PR 5 method below with the same Backmux sources and two engine pins. The revised test executable starts with SHA-256 fe73489. Percentages use one core.

| Build and workload | Client % | Broker % | Outer % | Client writes |
|---|---:|---:|---:|---:|
| PR 5 blizzard | 17.964 | 1.098 | 14.770 | 631 |
| PR 7 blizzard | 21.357 | 0.998 | 24.252 | 638 |
| PR 7 blizzard | 21.359 | 1.098 | 23.755 | 634 |
| PR 5 blizzard | 17.466 | 1.098 | 15.071 | 637 |
| PR 7 snow without input, focus out | 10.400 | 0 | 7.000 | 625 |
| PR 7 output with effects off | 5.391 | 1.098 | 7.488 | 602 |

The stronger storm cost 3.64 additional client percentage points on average. Client /proc write counts in bytes rose from 6.46 million to 16.76 million per ten seconds. These counters cover all client file descriptors. The outer holder pays to parse and record the display stream separately from the source broker. The benchmark cannot attribute the increase to a particular engine function or measure monitor refresh.


The Linux FluiTTY checkout passed 84 workspace and three minimal host-adapter tests. The effects-enabled Backmux Rust unit migration described below remains open. The console checks use the production adapter through the test executable.

## Linux verification of the shared terrain build at PR 5

[Raw results](terrain-runs.jsonl) use the [same generator and toolchain](performance.md) with 252×70 display, one 252×68 program, 60 numbered 180-character lines/s for 10 seconds, optional GUI capture off and normal program recording on. The test builds use GNU C -O2 and Rust release z. Client, program broker and enclosing Backmux holder percentages each use one core as 100%. Test executable b907d1a is the saved PR 3 build of 08bf6b9e. Executable 41f4cf0 is the working tree on 08bf6b9e with the PR 5 dependency and adapter. The first four trials reverse order. Commands use scripts/bench_tui_output.py with --effect blizzard --pairs 2, then --idle --effect snow --focus-out, then defaults.

| Build and workload | Client % | Broker % | Outer % | Client writes |
|---|---:|---:|---:|---:|
| PR 3 blizzard | 35.011 | 0.997 | 14.862 | 632 |
| PR 5 blizzard | 17.368 | 1.098 | 14.374 | 632 |
| PR 5 blizzard | 17.267 | 1.098 | 15.071 | 632 |
| PR 3 blizzard | 35.508 | 0.997 | 15.061 | 637 |
| PR 5 snow without input, focus out | 8.900 | 0 | 5.600 | 625 |
| PR 5 output with effects off | 5.192 | 0.998 | 7.688 | 602 |

The displayed blizzard differs in density, terrain, air motion and simulation. The lower client CPU measures the complete change. It cannot isolate batching, establish equal visual work, or measure physical display FPS. All output runs completed 600 lines. The focus trial leaves the producer blocked with no mouse traffic.

The isolated 100×30 console ran a real shell. After adding a snowman, selecting [blizzard](terrain-snow.png) and waiting five seconds, the precipitation stayed above the bottom bar and landed on letters. The figure at column 70 lost its distinct face and scarf and the airborne snow looks sparse. Four seconds into [thunderstorm](terrain-storm.png), the rain and curved lightning are visible. The figure shows red again. Reported the defect with reproduction steps to square_earth via Backmux message 567207. A still cannot verify flick speed or transition smoothness.


### Verification status for PR 5

* `make -j16 backmux backmux-test` produced 0.7.0-08bf6b9e-dirty. Static GNU links still warn about version-matched glibc shared libraries for dynamic loading, name resolution and user lookup. This is a Linux prototype. No release packaging or macOS host verification.
* `make lint`, rustfmt on the adapter, app clippy with --no-deps, locked offline api-core and web,monty,fx,player checks, screen-test and fluitty-test passed. The latter includes a real nested console at 100×30 and resize to 80×24, menu controls, typed output during effects, source cleanliness, motion and recording checks.
* Backmux library tests passed 318 with three live checks ignored. Five presenter tests passed on the api-core configuration. In a separate FluiTTY checkout at 5e9abc3, cargo test --workspace --offline --locked passed 83 including the three shared-terrain regressions. Engine tests do not exercise the Backmux adapter.
* The parallel shell suite passed 510/511. The exit notification arrived at 1.72 s with a 1.70 s cutoff. A focused repeat using BACKMUX_TEST_ONLY=test_pipe_console_learns_of_the_exit passed at 1.30 s. A full rerun with four jobs passed 511 of 511, including the same check at 1.30 s. Cause unresolved.
* At PR 5 the effects-enabled app unit suite failed to compile. The tests at that revision inspected Weather::target, rate and rain on its private struct, the plan ID, ParticlePool and its ledger. PR 5 reports severity, phase fraction, flux and scale and owns terrain in EnvironmentSim. The old pool should remain empty. Approval to migrate those assertions is pending. Do not use the PR 4 unit results as evidence for PR 5.


## Linux verification of PR 3 at Backmux 08bf6b9e

The rest of this page records historical tests. The single-stock path above supersedes the plan and per-row implementation below.

[Raw benchmark runs](weather-runs.jsonl) include binary hashes, sizes, generated line counts, wall time, PIDs, write calls, user and system ticks. This is the full-feature test executable built with the same application archive as `make backmux`. The dirty version identifies the working tree at 4f232d24 plus this change, before its commit. Use the binary hash to distinguish the run before batching from the final version. See [method and profiling](performance.md) for machine, flags, the cursor fix and the historical -O2/-Oz experiment. Release flags were left alone.

The process manager still records the program. The benchmark disables optional whole-console recording. Its outer holder parses and records the display stream, so it has a separate cost. This is a real nested TUI. Results do not measure screen scanout, GPU rendering or interactive latency.

```sh
python3 scripts/bench_tui_output.py --pairs 2 /tmp/bm94/{before,after} ./backmux-test
python3 scripts/bench_tui_output.py --payload unicode /tmp/bm94/after ./backmux-test
python3 scripts/bench_tui_output.py --effect blizzard ./backmux-test
python3 scripts/bench_tui_output.py --idle ./backmux-test
python3 scripts/bench_tui_output.py --idle --effect snow ./backmux-test
python3 scripts/bench_tui_output.py --idle --effect snow --focus-out ./backmux-test
```

The first six runs reverse build order for the second pass. All percentages denote one core. Continuous runs emit 600 numbered lines in 10 seconds at 60 Hz with 180 ASCII characters each, or 60 repeats of a colored wide glyph and a combining cluster. Display size is 252×70, program size 252×68. Idle runs leave the producer blocked on input, exclude two seconds of startup, and supply no mouse movement. Focus-out injects ESC [ O before the measurement window.

| Case | Client % | Program broker % | Outer holder % | Client write calls |
|---|---:|---:|---:|---:|
| Original 11e5352d | 6.789, 6.789 | 1.198, 1.198 | 7.288, 7.288 | 602, 602 |
| Cursor change 62561241 alone | 4.793, 4.792 | 1.198, 1.198 | 7.289, 7.287 | 602, 603 |
| Integrated, effects off | 5.392, 5.392 | 1.198, 1.098 | 7.588, 7.588 | 602, 602 |
| Cursor only, Unicode | 5.391 | 1.398 | 8.187 | 602 |
| Integrated, Unicode | 6.089 | 1.398 | 8.885 | 602 |
| Integrated, blizzard and output, before batching | 94.161 | 0.978 | 5.280 | 216 |
| Integrated, idle off | 0.200 | 0 | 0 | 0 |
| Integrated, idle snow | 19.0 | 0 | 12.1 | 625 |
| Integrated, idle snow after focus-out | 18.7 | 0 | 12.2 | 625 |

### Investigation of the blizzard slowdown

The first integrated binary (SHA prefix b54d8b2) reduced client CPU relative to the original by 1.397 percentage points on the ASCII workload, while costing about 0.60 points above the cursor-only intermediate. The blizzard run was unacceptable. An independent perf recording at 997 Hz, cpu-clock:u, showed 94.133% client CPU and 215 writes. Of 9,015 samples with zero reported losses, 1,319 were in DamageSet::insert_interval, 967 in refresh_canvas_and_leases, and 4,153 in tuple ordering routines (swap_if_less, quicksort, partition, insertion sort and ipnsort combined). Self samples cannot prove every sort caller.

At de9d8db, feed_semantic_ops ends with refresh_canvas_and_leases. The original adapter called it once for **each changed row**, followed by the snapshot refresh and simulation step. The render backend records each damaged cell with a push, sort and fresh merged vector. The host now reuses a bounded list of at most one WriteRun per row, submitting it once per changed projection before snapshot sync. The scene still sees all affected rows in order. This does not throttle time, output or input. Engine-side damage handling and redundant canvas refreshes were reported in message 5671fe.

### After batching

The same machine ran the integrated build b907d1a (33,274,840 bytes) and the preserved pre-batch binary b54d8b2 (33,274,216 bytes). The isolated change is in scene.rs at changes.push and feed_semantic_ops. To reproduce the older path on this pin, use the same checkout with the earlier single-row call in the changed-row branch and omit the final batch submission. Do not ship the diagnostic variant.

| Case | Client % | Program broker % | Outer holder % | Client write calls |
|---|---:|---:|---:|---:|
| Batched blizzard | 36.101 | 1.097 | 14.859 | 631 |
| Before batching, repeated blizzard | 94.251 | 0.986 | 5.324 | 214 |
| Batched blizzard | 36.005 | 1.097 | 14.861 | 634 |
| Batched effects off | 5.391 | 1.198 | 7.488 | 602 |
| Batched idle snow after focus-out | 18.4 | 0 | 12.0 | 625 |
| Batched blizzard | 36.107 | 1.097 | 14.662 | 629 |

All continuous runs completed 600 lines. Batching reduced client CPU by about 62% relative during this specific blizzard workload. The outer terminal has more work because it receives considerably more output. Effects are still expensive. No claim of long-term stability at particle capacity, network throughput, or 60 visible frames per second follows from write calls. The 40×12 fixed-time test produced 96 and 481 particles in 3.2 seconds at 100% and 500%. This measures actual emissions, not distinguishable dots.

After the 36.005% result was printed, deletion of the benchmark's temporary state directory raced the outer holder creating a .pinot.gap file. The numbers include this run for transparency. The driver now opens Linux pidfds before stopping the children and waits on both holder exits before temporary directory cleanup. The final three runs completed cleanly. Driver-only waits delimit measurement intervals, never animation cadence.

### Checks and limitations

- The release build used make -j16 backmux backmux-test. An earlier overlapping build invocation failed while updating the same archive stamp. A single build in the normal target directory completed. GNU static linking still warns about glibc dlopen, getaddrinfo and account lookups.
- Locked offline Rust tests passed 318 backmux and 92 backmux-app tests. The live NWS check and two network catalog checks were ignored. The combined weather test drives mixed precipitation and reversal, rolls a ball from parked stock, spawns a snowman, triggers thaw, verifies ledger closure, and ends with no particles or deadline. A separate fixture verifies ordered one-wake-per-row batching and no wake on color changes.
- Rustfmt checked the changed Rust modules. App Clippy without dependencies and checks for api-core alone and web,monty,fx,player with defaults disabled passed. These are compile checks, not installed variants. No macOS, musl, cross-host or release qualification was performed.
- Test controls use an isolated shell, a 100×30 display, real send/wait and screenshot commands, a resize to 80×24, local weather lookup disabled, and a separately inspected source program. A nested test checks effects, typed text and menu interactions. It cannot judge the quality of motion, and it does not prove every RC capture or visual parity criterion.
- [Native nested console screenshot](weather-console.png) after five seconds of manual blizzard on a 100×30 console with the snowman added. The shell completed its command while the display was active. A visible corridor below text reflects first-support behavior. The bottom bar clips the base of the snowman and Braille color averaging obscures face and scarf details. These are quality defects. This capture is evidence of integration, not approval of the effect.
- Final Linux run passed all 511 cases in tests/test_backmux.sh with eight jobs, plus make fluitty-test and screen-test. An earlier run against a custom target directory linked a stale archive in the build-coexistence fixture (510/511). Building in the normal target directory fixed that failure without changing the assertion. No full scripts/ci.sh run.
