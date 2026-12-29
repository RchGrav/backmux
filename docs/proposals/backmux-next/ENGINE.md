# FluiTTY and Backmux after #187

[Dispatch and decisions](README.md) · [Behavioral time contract](TIMING.md)

The supplied RC2 review targeted FluiTTY `1fd976eb`. The supplied #187 audit compares `8feb7885` with `623b4d8f` in Backmux `ade2ec2d` and `37897ed9` respectively, with libth `6ba54b77`. Use the latest local integration revisions. The old review provides regression scenarios. Credit fixes already demonstrated by #179 and #187. Record disagreements against a named build.

## E1 · Unify glyph fragments, particles and material interactions

**Yes to §3.2 item 5 and §5.2.** Have CoverageToParticles issue ordinary ParticlePool handles with optional spring targets, source identity, lease and material data. Let the same lanes collide with deformable surfaces, rigid bodies and fluid, sleep on supports and reattach to the latest glyph targets. Preserve continuity when live text changes. An impulse or query works on eligible entities regardless of emitter.

Expose reusable transport, deposition, erosion, phase change, flow, field and constraint operations. Specialized storage for a bed, a basin or a rigid body is appropriate. Give each quantity one owner and make transfers explicit at their physical position. Keep meteorological policy, snowman recipes, thresholds and the Living Type detach/orbit/return curve in packages. Let plans specify arbitrary timelines. Use the public API for every demo. A renamed scene-specific solver in a different crate still fails this requirement.

**Demonstrate** a glyph fragment striking a mesh, displacing fluid and returning to updated text. A second data package uses the same primitives for dry non-weather material. Verify reservoir closure, stock provenance, zero leaked leases on cancellation and unchanged authoritative cells.

## E2 · Drive fracture from contacts and retire torn triangles

**Yes to items 6 and 7.** Consume the bound surface and UVs. Feed actual swept contacts from particle and body motion into fracture. Pass hit position, normal, relative velocity, time of impact and impulse. Author projectiles in scene data. Remove internally synthesized hits from the fracture operator. Carry texture coordinates and linear and angular momentum into detached parts, accounting for external impulses.

When an edge breaks, update affected triangles, picking, colliders, support dependencies and damage in the same commit. Retire triangles crossing a tear or rebuild valid local topology. Preserve unrelated sleeping patches. Give integration one time owner. Constraint iterations must spend the supplied step budget exactly once.

**Demonstrate** a no-contact control, glancing impact, penetrating fast shot and a second shot through the new hole. Assert no invisible collision or pick in the opening, correct UVs on moving shards and local wakes only. Check the momentum ledger against the reference solver within its documented numerical tolerance.

## E3 · Declarative PointerField and live picking

**Yes to item 8.** Publish timestamped pointer samples and button transitions into plans, with coordinate space, source/view identity, available precision, world ray, hit validity, target, UVs and local velocity. Support impulse, attraction, repulsion, drag joints, rolling, plowing, throws and releases using shared primitives. Keep gesture policy in the package. Backmux observes the secondary button for the snow interaction and preserves normal terminal forwarding. Respect the user's primary-button mapping.

**Demonstrate** two moving textured surfaces, a miss, drag across an edge, release and a rapid flick. Drive a new scene by loading external data against the existing engine binary. Check identical timing under sparse and flooded pointer delivery with the same accepted events. Use [T1–T3](TIMING.md) for capture and replay. The host supplies input and geometry. Plan authors should need no bespoke Rust interaction loop.

## E4 · One retained scene and direct Rust presentation

**Yes to item 9 and §4.2.** Allow binding an allocated session before first publication. An empty source contributes nothing until published. Support per-surface subpixel masks, clipping, intermediate opacity, transformed bounds, ordered overlap and inverse picking. Give physics a read-only iterator over eligible source layers and geometry at a committed revision. Derive presentation and physical views from one retained source. Floating UI can occlude text without creating a phantom ledge. An intentionally physical surface publishes a collider explicitly.

Continue S4. Move remaining C-painted menus, floats and widgets to direct retained operations. Route standalone chat, Record Manager, legacy layout and `--assumed` attach through HostOutputSession. Preserve inline attachment and terminal restoration. Retire obsolete C flush and intermediate frame scraping once production callers move. Coordinate cold and resized publication with the Rust VT work in #168. Keep FluiTTY independent of the recording protocol.

**Demonstrate** first bind, first paint, reparenting, a half-transparent moving window, mixed-weight line joins, partial masking and correct picks after scaling. Trace each shipping entry point to the presenter. Verify one shared scheduler, one authoritative session source, incremental edit damage, no duplicate glyphs and clean capture.

## E5 · Preserve weather timing and cut idle-tail cost

**Keep physical drift.** Turning off precipitation stops emission. Existing flakes land at their authored speed and accumulated stock persists. A global effects visibility toggle hides presentation immediately. Preserve its distinct meaning. Do not accelerate or sublimate matter to meet an idle benchmark. Report the actual command mapping for Ctrl-Space e o in the tested build.

The reported 82.5 s is a travel-time estimate for the slowest flakes in a tall viewport. Test it with known starting positions and velocities. Avoid waking the entire worker pool for sparse activity. Update active tiles and dependencies, coalesce redundant presentation, and schedule the next meaningful change where the integrator allows it. At rest, with no time-dependent work, verify zero recurring simulation jobs, effect frames and effect bytes until a real wake.

**Measure** the full decay curve from emission cut to the last impact, including CPU time, wakeups, bytes, active count and final stock. Verify old snow survives a weather transition and only the selected material responds to plowing.

## E6 · Production profiles and latency under real load

**Recommend release for shipped builds, dev-fast for iteration.** Keep explicit overrides. Compare equivalent current binaries under matching profiles, then isolate the profile change. Check running client, broker, holder and web process revisions independently. Older live processes may still be executing the previous build. Measure private or proportional memory where available before attributing forked RSS to each pane. Carry the lightweight holder work into #168 where applicable.

Use matched seeds, source traces, worker counts, quality, geometry, clock modes and terminal output conditions. Publish sustained results, sample counts, percentiles, maximum, dropped deadlines, allocations, client and broker CPU, bytes and input latency. Distinguish simulation, raster, PTY write and observed display. A synchronized output marker measures an emitted boundary. Reserve display FPS claims for measured presentation.

| Reported observation | Follow-up |
|---|---|
| Paced blizzard went from 11.0% to 24.6% CPU. The airborne tail went from 11.8% to 25.1%. Auto also moved from two to four workers. | Repeat with equal worker counts and profiles, then evaluate Auto separately. Optimize CPU per useful frame as well as peak throughput. |
| One 600 ms handoff reportedly completed in under 60 ms uncapped. | Establish whether the harness used accelerated simulation. Run T1 against the live path. Uncapping presentation must preserve duration. |
| D4 still reports a 26.52 ms high-latency frame on the large wake. | Profile the support-index update for 50,000 grains. Compare batched affected-tile updates and deterministic merges. |
| 24 measured frames per trial, best runs and within-build digest agreement | Retain these as smoke evidence. Use longer repeated trials for tail estimates. Separate within-build worker agreement from cross-build equality. The external showcase digests changed between revisions. Explain the first divergence against expected changes. |

Repeat V13 and V14 on production scenes with 1, 2, available workers and perturbed completion order. Include an idle terminal, one edit over one million sleepers and sustained scroll with concurrent pointer input. Keep Auto spin-free at idle. Report work actually dispatched in each stage.

## RC2 coverage map

| Earlier findings | Verification owner |
|---|---|
| F01–F04, F20–F22 | E5/E6 for production dispatch, sparse cost, hot-path allocations, indexing and matched-output scaling |
| F05–F08 | E1/E3 for typed material and coverage data, real fields, scheduled transactions, cancellation and dormant impulses |
| F09–F11 | E4 for direct composition, ownership, pose, opacity, clipping and row sharing |
| F12–F14 | E4 with E2 for filled transformed textures, actual sampling, depth, SVG subpaths, curves and inverse picking |
| F15–F19 | E1/E2 for swept supports, spatial queries, fracture, mesh topology and exactly one integration step |

Use available evidence before repeating costly runs. File a specific follow-up when a previously repaired case still fails on the current production path.
