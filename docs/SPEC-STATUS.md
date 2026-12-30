# Backmux + libth + FluiTTY — Ground-Truth Status & Spec Lock

> **Last audited:** 2026-12-30
> **Audited revisions:** Backmux `dev` merging `#225` (`a7b6c117`), `#227`/`#228` (`ac934ecb`), and `#231`–`#233`/Search/Playback (`31ec5bd8`) · `crates/libth` at `8ff4ea6` · FluiTTY at `5084a218`
> **Access audit:** A1–A3 verified in `feature/next-access-a1-a3`; this worktree build has not replaced the installed executable or been pushed.
> **Policy:** Every status claim below is verified against live execution or source code—never prose or assumptions. Update this file whenever a subsystem changes state.

---

## 1. Authoritative Specification Set

Agents MUST treat **only** the following files as active specifications:

1. **[docs/SPEC-STATUS.md](SPEC-STATUS.md)** (this file): Ground-truth implementation status and non-negotiable product invariants.
2. **[docs/general-spec.md](general-spec.md)**: Overall system architecture and target full-Rust stack.
3. **[docs/map-spec.md](map-spec.md)**: `9×9×4` workspace map, Window Panel, separate Layout Panel, and placement rules.
4. **[DESIGN.md](../DESIGN.md)**: Visual hierarchy, motion, and UX invariants.
5. **[docs/pinotcord-spec.md](pinotcord-spec.md)** & **[crates/libth/PINOT5.md](../crates/libth/PINOT5.md)**: Reversible recording and transport contract.
6. **[docs/harness-intelligence-spec.md](harness-intelligence-spec.md)**: 47-harness discovery, native execution, OAuth relay, and `.traj.zst` contract.
7. **[docs/SPEC.md](SPEC.md)**: On-disk store, record, and signal safety invariants.

Documents under [docs/archive/](archive/README.md) are **historical / superseded** and MUST NOT be used to justify design or implementation choices.

---

## 2. Non-Negotiable Product Invariants (Lock List)

No agent may violate, weaken, or silently override these invariants without explicit user approval:

1. **Never steal, replace, or morph a window the user explicitly opened.**
   - **Window Panel** (Layout `0` ground truth) and **Layout Panel** (Custom Layouts `1–9`) are **two separate windows** that can stay open side-by-side.
   - **Help** latches to the exact topic opened and stays on that topic while the user clicks around and works; it only changes when the user explicitly requests another help topic.
   - Floating windows (`Chat`, `Help`, panels) respect user placement and never shove onto active panes or fight the user.
2. **Under no circumstances do panes or windows silently vanish or teleport.**
   - Moving windows, rearranging panes, stepping aside floats, and navigating the grid must ease smoothly so the user always sees where every piece moved and sees actual pane contents come into focus.
3. **Zero unauthorized visual or UX changes.**
   - Never alter user-chosen colors, divider focus highlights, agent header badges, keybindings, or layout semantics as a side effect of another task or bundled "polish" commit. Any visual or UX change requires an explicit before/after proposal and user sign-off *before* editing code or `DESIGN.md`.
4. **Process manager first—zero bypassed daemons.**
   - Every long-lived Backmux component (`backmux web`, remote link services, etc.) must run as a tracked Backmux `Service` record visible in `backmux list`—never an unmanaged PID file or orphan daemon.
5. **Full-Rust stack owned top-to-bottom, including our own VT and one tiny holder/shim everywhere.**
   - Target stack replaces `libvterm` and C `broker.c` with an owned Rust VT and **one tiny standalone Rust holder/shim** used for **both** local and remote panes (never forking the full monolithic `backmux` binary per local pane).
   - Remote SSH-pushed shims are zero-footprint by default (or cleanly promoted to a paired node), support remote `$BROWSER` OAuth callback tunneling, and **automatically shift onto outbound `wss://` cords** when WSS is available.
6. **Bluetooth-simple local LAN pairing.**
   - Backmux instances on the local LAN must auto-discover each other and pair through an explicit Allow/Deny permission prompt—not manual URL/CA/CLI plumbing.
7. **FluiTTY effects and window motion must be composed from general primitives.**
   - Snow, weather, and window transitions must be built from reusable FluiTTY primitives—never hardcoded bespoke engines wired by name inside `fluitty-core`.
8. **Universal control and synchronized help.**
   - `backmux send --mux` must provide full universal control (keys, text, and mouse with automatic visible cyan/amber pointer), and `backmux help` must always match live commands and UI controls.
9. **Honest status reporting.**
   - Never label an alpha as beta or mark half-wired features "done." Every subsystem carries an honest verified state (`Verified Live`, `Partial / Broken`, or `Not Implemented`).

---

## 3. Ground-Truth Subsystem Status Matrix

| Subsystem | Status | Verified Live Reality | Known Broken / Half-Wired / Spec-Only Gaps |
| --- | --- | --- | --- |
| **1. Process Manager & Store** (`src/core/`, `crates/backmux/src/api/`, `crates/backmux/src/web/`) | **Verified Live** (core & managed `backmux-web`) / **Partial** (other CLI services) | Atomic `0600` records, 12-hex IDs, `run`/`ps`/`end`/`stop`/`purge`, 4-point signal safety. `backmux web start/stop/restart` runs as a tracked `backmux-web` `Service` ([service.rs](../crates/backmux/src/web/service.rs)), automatically rolls onto new binaries via `DirWatcher` ([upgrade_watch.rs](../crates/backmux/src/web/upgrade_watch.rs)), migrates legacy detached `backmux web` daemons ([legacy_daemon.rs](../crates/backmux/src/web/legacy_daemon.rs)), and isolates `peer exec` restarts via `setsid` (`#158`). | Direct foreground `backmux web ...` (without `start`) still launches unmanaged (`managed=false`, absent from `backmux list`). `backmux remote serve --link` also runs as an unmanaged daemon outside `backmux list`. |
| **2. Local & Remote PTY Holders** (`src/term/`, `src/shim/`, `crates/backmux/src/holder/`) | **Partial / Split** | Local PTY panes run and survive detach (`broker.c` + `libvterm`). Remote `--host` pushes `<1 MB` C `backmux-shim` (`src/shim/`) with spool and remote `$BROWSER` OAuth callback tunnel. | **Split shortcut:** local panes fork full monolithic `backmux` (**up to ~196 MB RSS** per holder) instead of a tiny shim. C `src/shim/` leaves files under `~/.cache/backmux/remote/` (violating zero-footprint) and has **zero WSS code**. Rust `holder/wss_client.rs` lives only in the full binary and is **unwired** from SSH launch (no SSH→WSS shift-over). |
| **3. Multi-Node Connectivity & LAN Pairing** (`crates/backmux/src/peer_mesh/`, `crates/backmux/src/web/`, `src/runtime/remote*.c`) | **Partial / Fragmented** (mesh convergence and distribution) / **Verified Live** (LAN web pairing) | Existing Ed25519 WSS peer mesh remains separate. LAN web access now has UDP discovery, one-time seven-word SPAKE2+ pairing, scoped desktop trust, a managed loopback relay, remembered reconnect, and revocation including active terminal streams. LAN leaves contain AKI matching the persisted CA SKI; Python strict TLS and a separate Linux Chromium browser with explicit scoped CA trust passed. See [A1–A3 verification](access-a1-a3-verification.md). | Installed Backmux is required for the local helper; signed helper distribution and automatic OS trust installation are not delivered here. Direct-browser CA installation remains an explicit external step. Peer mesh and SSH/holder transports are not unified by web pairing; the general-spec Allow/Deny node enrollment remains separate. |
| **4. Window Panel (Layout `0`)** (`src/console/mux_map_panel.c`, `mux_shape.c`) | **Verified Live** | Base `9×9×4` grid works: shows Layout `0` ground truth with agent names/colors, `[|]`/`[-]` split affinity, drag-to-show-home-quads, Zoom, and move/resize grips. | Stable reference for Layout `0`. Must stay independent from Custom Layouts. |
| **5. Custom Layouts (`1–9`)** | **Removed (reverted `41515629`)** | Reverted back to clean `Ctrl-Space 1–9` jump-to-pane + `Ctrl-Space Alt-1..5` presets; Window Panel (Layout `0`) is untouched and clean. | Target Custom Layouts must be built properly as a **separate** `Layout Panel` floating window alongside `Window Panel`, with consistent new-pane placement, saved/restored split ratios, per-pane detach, and mouse + keyboard reachability. |
| **6. Help Window & Floating Panels** (`src/console/mux_help.c`, `mux_chat.c`, `crates/backmux-app/src/float_mgr.rs`) | **Verified Live** | Non-modal floating Chat, Help, Todo, Record Manager, and manual `−` shelving stay strictly where the user places them—pane focus never auto-dodges, auto-shelves, or shoves floats around. Opening Help latches its topic across focus and click changes (`Tab`/`S-Tab` cycles topics explicitly while Help is open, `#164`). | None verified broken in Layout `0`; future `Layout Panel` float must preserve identical non-hijacking invariants. |
| **7. Visual Styling (`DESIGN.md`, `mux_draw.c`, `mux.h`)** | **Contested / Under Review** | Heavy vs. light gray borders and colored foreground text titles render consistently. | Two unrequested visual overrides were bundled into feature commits: `e636b85c` removed green active dividers (`ST_SEP_FOCUS`) and wrote flat gray into `DESIGN.md`; `a7cd0e9d` stripped solid agent-colored header badges (`mux_agent_style`) in `mux_draw.c:175`. Tracked as sign-off proposal `#165` awaiting explicit user decision. |
| **8. Universal Terminal Control (`--mux`) & CLI Help** (`src/runtime/mux_view.c`, `src/console/mux_control.c`, `src/cli/help/`) | **Verified Live** (`send --mux`) / **Partial** (help topics `#171`) | `backmux send <pane>` and `backmux send --mux` both support full universal control: keyboard chords/keys (`-k`/`--keys`), `--enter`, `--text`, `--paste`, `--stdin`, positional text, and `--mouse` with the animated cyan/amber pointer reticle (`#163`, [send.txt](../src/cli/help/commands/send.txt)). | `backmux help agents` collides between subcommand and panel topic (`#171`); `help assist` and `help custom-layouts` still need pass cleanup when Custom Layouts return. |
| **9. Recording & Playback (`crates/libth`, `src/term/output*.c`)** | **Verified Live** (Pinot v8 + Center-Out Row-Bitmap Frame Search + AI View) / **Partial** (VT) | Pinot v8 (`PNCH008`) recording, lossless bidirectional playback and rewind (preserving same-epoch glyph slot tables across Major Keyframe repacks and `A -> B -> A` held sub-beats), localized `active_thalt` window assembly, live scrub-bar drag preview streaming (`th_play_loader_take_any`), scrollback retention during playback, jog/IdleSkip, HTML/MP4 export, async I/O, relative parent-dir `.pinot.sock` bind (`#166`), direct center-out frame-in-video search (`1`-bit-per-screen-row-per-beat at `16 Hz` on two outward Forward/Backward spatial XOR workers with scroll-shifted row match bits, surviving-candidate refinement, `O(1)` Backspace restore, and zero duplicate text archive) with floating `Prev`/`Next` box, `1/8`-block match-only bar, and play/scrub gap-skipping (`#161`), plus Web `AI View` Agent TUI Debug & Control Inspector (`#162`, `6ba54b77`). | Still coupled to C `src/term/output.c` + `libvterm`; owned Rust VT tracked in `#168`. |
| **10. Harness Intelligence, `.traj.zst`, Todo & MCP** (`crates/backmux/src/`) | **Verified Live** (Multi-Project Todo + Honor Rating + Sync) / **Partial** (`.traj.zst`, remote shim MCP) | Multi-project `backmux todo` registry & live switching across CLI (`-C`/`--project`, `todo projects`), TUI (`P`), and Web (`#project-switcher`) (`#159`); bidirectional cross-host `todo` + `persona.sync` replication (`#158`, `#160`); universal 47-harness + shell-hosted persistent personas, free identity continuity (`^[a-z]{1,7}_[a-z]{1,7}$`), project-scoped notes, and CLI/TUI/Web dossiers (`#133`/`#160`, recognition replaced by `#225` below); canonical `<name>@<peer>` `backmux msg` receipts (`#166`); and Monty scripting. | **Spec-only in `general-spec.md` §3:** `.traj.zst` continuous trajectory capture and `Ctrl-O` (`detail_toggle_key`) interception/filtered viewer are **not implemented**. Todo-only MCP and the supported OpenAI tunnel-client integration (`#201`/`#202`) have local transport and role coverage; real ChatGPT workspace and public HTTPS verification remain pending (see [Todo MCP](todo-mcp.md)). Remote SSH-pushed shim HTTP `/mcp` auto-provisioning (`#167`), `muxshell` 46-harness catalog & Monty `harness.py` (`#169`), mux-scoped shared virtual Git FS (`#170`), and splitting `crates/backmux` into domain crates remain open. |
| **11. FluiTTY engine, retained console and sizing (#174–#187, #191–#195, #218)** | **Verified Live** (S0–S4 presentation) / **Partial** (window management and native zoom policy) | The [retained console](fluitty/retained-cutover.md) shares a scheduler across the retained compositor, engine and output session. [S4](fluitty/s4.md) routes inline attach, chat, Record Manager and layout restoration through the same HostOutputSession. Active effects read staged physical layers and commit with the terminal in one pass. Only accepted writes update the inspection shadow, using the engine’s damage runs. The engine supports glyph particles, textured fracture, deformable meshes, pointer fields and sparse snow updates. SizeAuthority and the browser ViewRegistry track presentation sizes. | C still orchestrates layout and chrome. Owned Rust VT (#168) remains open. Native unset `zoom-keep-resolution` uses settle-only `FitApplication` pending default-policy approval. FluiTTY builds require access to the pinned private revision or a populated Git cache. |
| **11a. Behavioral recording and replay (`#189`, `#190`)** | **Verified Live** (macOS & Linux Gate 1 `4/5`) | Detached effects emit 0 behavioral bytes. Set `BACKMUX_BEHAVIOR_SIDECAR=/path/to/<id>.pinot` to append to the sibling `.fbeh` file and replay it. The value `1` enables a live follower and looks up the pane’s own sidecar during playback. Native playback and the browser restore engine checkpoints and replay contiguous input through the requested cut. | Browser operators opt in with `behavior=1` in the query string. The 64 MiB bound applies per page or replay window. The [regressions](fluitty/integration.md#behavioral-recording-and-playback) verify full weather and source restoration at 192 ms after a 96 ms edit with and without wind, and 32 single-cell edits adding 32,906 B. At 4,192 ms the indexed browser path transferred 10,528 B for both 6.84 MB and 58.10 MB archives. Only live playback waits for appends. The transparent overlay skips rows with non-ASCII text because the web reader does not expose wide-cell continuation positions. |
| **11b. Session-wide Effects (#227, #228)** | **Verified Live** (macOS & Linux Gate 1 `4/5`) | [Effects](effects.md#effects-controls) controls one weather world. Clear ends precipitation, Hidden suppresses presentation, Drain water opens the outlet temporarily and Reset world drops accumulated material. The [Backmux package](../crates/backmux-weather/README.md) supplies named controls, material recipes and seven articulated populations. FluiTTY scene-lab loads the same exported JSON without Backmux. The [flight](../crates/backmux-weather/tests/flight.rs) and [dolphin](../crates/backmux-weather/tests/dolphin.rs) tests cover prey pursuit, perching, ice, vortex recovery and stranding. Default and indexed colors retain ANSI provenance when untinted. The name bar leaves the sky inlet open. | The 48-system target catalog exceeds the verified scenarios. The [host contract](fluitty/integration.md#session-wide-effects-228) describes local scope, capture and replay. |
| **11c. Weather and VT presentation (#231, #232, #233)** | **Verified Live** (wildlife, single-world continuity, [optical scenarios](fluitty/integration.md#optical-composition), and opt-in smooth scrolling) | [Wildlife tests](../crates/backmux-weather/README.md#watch-the-interactions) exercise conserved airborne spray, vortex recovery, a stranded dolphin, pursuit, grip and escape, flocking, sustained wakes and parallax. The [native split test](../tests/test_console_world.sh) checks one advancing world through pane focus and panel changes. Signed OKLab `>= 0.18` contrast, `VTTint`, `VTLayerSaturation`, `6×3` `ContrastFeather`, structured Braille preservation (`#231`), `O(changed)` single-glyph `ParticleTypography` locality, `particles_to_text` supported-page coordinates, and pane-clipped `SmoothScroll` without initial-frame blanking or sparse-edit clock resets (`#232`) are pinned at FluiTTY `5084a218`. | The [host adapter](fluitty/integration.md#display-motion-and-terminal-ownership) passes signed scroll regions. The [console check](../tests/test_console_fluitty.sh) verifies the snow figure’s scarf, nose and white torso under Blizzard. The [live scrolling check](../tests/test_console_smooth.sh) and [motion regression](../tests/scroll_motion_render.h) verify opt-in motion (off by default in `Effects`) and restoration of the latest native pane text. Behavioral replay requires engine semantics v2; older streams leave terminal playback available. |
| **12. Build & CI Pipeline** (#196) | **Verified Live** (local profiles) | The Makefile defaults to `release` for install and release goals and `dev-fast` for ordinary builds. Separate object directories isolate the profiles. The fast gate no longer depends on the deleted `tests/fx_test.c`. | Local builds do not verify hosted branch protection or the release matrix. |
| **13. Standard terminal presentation (#217, #223)** | **Verified Live** (native console) | Primary ED 3 replaces or clears live history. ED 2, damage, repaints, resize and alternate-screen transitions preserve it. The console publishes displaced rows and the viewport together across clear holds, DEC 2026 and short ED 3 redraws. Bare clears and stalled updates have 200 ms deadlines. Same-size invalidation preserves the presenter endpoint. [Screen tests](../tests/screen_hold_test.h) and [scroll and copy tests](../tests/scroll_sync_test.h) exercise fragmented updates and selection across publication. [Delayed reads](../tests/scroll_async_test.h) and [multi-page copy](../tests/scroll_copy_async_test.h) cover retained frames, background prefetch and OSC 52. [In-flight cancellation tests](../tests/scroll_cancel_io_test.h) check pane cache teardown during a blocked callback and a silent linked read, including descriptor and thread cleanup. The [first wheel test](../tests/scroll_prewarm_test.h) exercises attach-time prefetch and synchronous use of ready pages. First gesture through verified blit and in-flight cancellation through free each have a 500 µs test limit (1,000 µs under C sanitizers). [Native playback](../tests/test_console_manager_playback.sh) checks characters and cursor in both managers and in a pane. [Motion and playback measurements](fluitty/performance.md) cover retained image updates. The [3 KiB benchmark](pinotcord-spec.md#native-scrollback-and-retrieval) decodes two chunks with 16 or 32 available. | The scrollbar estimates one row per unvisited logical line until the worker measures wraps. Archive and live rows lack shared IDs. The join verifies the longest matching text across pages, bounded by the live ring (32,768 rows or 32 MiB of payload). Indistinguishable sequences can still have multiple possible offsets. Rollover reads changed payloads and checks prefix file metadata. |
| **14. Server window and listener truth** (`#197`, `#84`, `#198`) | **Verified Live** (native Server controls, managed listeners, scoped web pairing) | Guided/Advanced share saved settings; host/port edits, full endpoints, pending changes, actual bound sockets and usable interface URLs, inline scrollable diagnostics, and transactional rollback to the active launch snapshot. Native mux checks cover compact and ordinary sizes; strict TLS, managed lifecycle and separate-device browser/WebSocket evidence are recorded in [the verification report](access-a1-a3-verification.md). | Closing Server can leave visible Todo unfocused; click Todo before its W shortcut (existing compositor defect, #197 Comment1268). External screen recording is outside Backmux control; phrase reveal is disabled inside recorded managed panes. Signed helper distribution is still a release prerequisite. |

### Messaging regression verification (#219 / #220)

Local real-PTY fixtures verify agy mid-turn delivery with Braille spinners, task/swarm
strips, goal footers, narrow previews, empty composer padding and burst submissions.
A new matching preview triggers Alt+M for the entire queue, including user entries.
Drafts and stale previews keep normal timing. Rust tests enforce the two-second window.
CSI-u and modifyOtherKeys plain Enter release the typing hold immediately. Shift+Enter
retains a draft; key releases and Alt shortcuts neither create nor refresh the hold.
Operator senders bypass process-record lookup, and replacing pending agy delivery state
releases the previous allocation. Evidence: `tests/test_agy_messages.py` (25 scenarios),
`pty_typing` (7 tests), `agy` (4 tests), and `pty_msg` (9 tests).

### Shared managed app-server sender attribution (#221)

Commands executed by a shared managed Codex app-server use verified Unix socket
clients for message attribution, even when the daemon descends from the first
pane that launched it. Ordinary direct-child commands retain nearest-pane
attribution; inherited identity variables, working directories, and session groups
do not override that rule. Missing peer evidence refuses shared-daemon delivery.
Unresolved peer endpoints and denied ownership scans prevent automatic selection,
while explicit `--as` can still name a verified connected pane. A daemon outside
the selected store does not impose pane attribution without selected-store
ancestry, a claim, or verified connected clients.
Linux uses socket diagnostics; macOS uses libproc socket ownership and peer handles.
The detached-sibling regression reproduces the original refusal on the base binary
and passes with the fix, including stale launcher/recipe identity overrides and
rejected direct-child/unrelated sender claims. The sender group passes all eight
tests on macOS with zero skips, including the focused C policy and socket tests.
The follow-up fixture reproduces unresolved-client misattribution and separate-store
operator refusal on `6b96d1e0`; both pass with the follow-up fix. Linux coverage
adds two-client `PR_SET_DUMPABLE=0` ownership denial in the C socket test and real
detached-process fixture. Linux Gate 1 subsequently passed all eight sender tests
under managed Codex and the hidden-client probe on `d10feedd` (supervisor report).

## Agent performance evidence (`#186`, `#203`–`#205`)

**Partial / installation evidence incomplete.** The P1–P3 implementation adds
supervisor ID/name resolution, idempotent award attribution, explicit persona
restoration alongside the weighted lottery, attributed
attempt/model intervals, cumulative usage ingestion, rolling burn reports and
provider-aware routing. See [Todo performance and capacity](todo.md#persona-continuity-usage-and-routing)
for interfaces and collection limits. Code and isolated regression coverage do
not prove that the active installation has completed an assignment → review →
award → later-return chain or has run a mixed-provider workload.

The initial read-only installation audit for Comment 1152, rechecked during this work,
found 8 personas, 445 total coins, 13 accomplishments and 21 persona events,
with no active leases or reincarnations. `todo_runs`, `todo_usage` and
`todo_quota` each had zero rows, while 75 telemetry rows and seven
`square_earth` supervisor bindings existed. These observations preserve the
historical awards; they do not establish runtime token collection, actual
model use or successful resurrection. Continue collecting real assignment and
provider observations before claiming observed end-to-end provider accounting.
A later read-only snapshot had 83 telemetry rows while all three usage/run/quota
tables remained empty; the persona ledger fingerprints remained identical.
Native provider usage still requires a reported source; it is not inferred
from missing data or requested model settings.

Remote native SSH launches still bypass persona reservation on the local
wrapper and remote harness. Local explicit selection is covered by regression
tests; remote persona continuity remains unverified.

## Persistent Todo attempts and local campaigns (`#215`, `#216`)

**Verified Live for isolated local campaigns; remote integration unverified.** Persistent native processes
can participate in `todo.run` through interactive pool entries, using native
agent discovery and message delivery. Attempt binding records distinct recording
intervals, workspace, persona/provider/model evidence, usage, reviews and existing
coin attribution. Recovery and stopping a supervisor preserve borrowed processes.
Workflow scopes intersect ticket IDs, label clauses and parent scope; local Git
worktree provisioning supports companion repositories and retains unpublished work.
See [Local Todo workflows](local-todo-workflow.md) for the interface and limits.

Remote existing-agent dispatch uses the existing peer control path; end-to-end
remote execution remains unverified here. Remote replay returns the owning peer
and an honest unavailable result because archive rendering is local. Native
dispatch leases exclude concurrent attempts across project journals sharing one
originating Backmux store, including peer aliases. Independent originating stores
still need a receiver-side lease protocol. Manual binding overlap validation is
per project journal. Native
usage still needs provider-reported measurements. LOC snapshots cover the primary
worktree; companion repositories need their own reported measurements. No ACP
broker runtime is reintroduced (the prior broker APIs were removed in BM-61).

Local evidence: an isolated managed native-agent fixture completed two scoped
tickets on the same execution with separate recording intervals and input/cache/
output token totals; a legacy ticket remained undispatched and stopping the
supervisor preserved the agent. Regression tests cover local coupled worktrees,
quality/quota routing, lease crash release, recovered baseline imports, review/
coin attribution, and closed-interval replay. Full workspace tests and strict
Clippy passed; CLI help was rendered at 80×24 and 120×40 through Backmux.
Gate 1 exposed routed settings being counted as runtime observations. Regression
coverage now checks tokens-only reports leave provider/model/effort unknown,
retain separate target metrics, and accept later explicit runtime evidence.
Historical rows without observation provenance are not automatically rewritten.

## Unified integration Stage 1

The integration branch merges the gated P1–P5 (`15292569`), A1–A3 (`63a1f903`),
A4/A5 (`249dea2f`), M1/M2 (`c8767b10`), and Blood BT1–BT3 (`a535ffb9`) tracks
in that order on `d10feedd`. Stage 1 pinned libth to `8497179c` and excluded
R1–R4 / Format 9, E4/E6 and T2/T3.

The Server window combines Guided and Advanced listener drafts, the Access
guide, and the MCP tab. Access ports and manual PEM paths use the same Apply
boundary as other listener settings. MCP service selection remains immediate,
without saving unrelated pending listener edits. Async status, inline failure
diagnostics and Windows preview results retain their separate roles.

A4/A5 provides the Internet certificate/desktop sign-in guide and scoped WSL
sharing with preservation of an existing share when replacement is rejected.
Public HTTPS, provider-account and real Windows second-device acceptance remain
platform/environment-specific checks; local fixtures do not substitute for them.
M1/M2 retains its real ChatGPT workspace verification caveat above.

Blood BT1–BT3 is included as a standalone Blood workspace with its CLI, C ABI,
and deterministic transport tests ([package overview](../blood/behavioral_transport/README.md)).
Blood remains independent of the Rust T2/T3 runtime merged in Stage 2. Stage 1's requested Rust/macOS checks
do not constitute a fresh Blood compiler or cross-language differential run.

Stage 1 macOS verification and reconciliation details, including intermittent
existing test failures, are recorded in [the integration report](unified-stage1-verification.md).

## Unified integration Stage 2

Stage 2 retains Stage 1 P1–P5, A1–A5, M1–M2 and BT1–BT3, including the
#217 presentation and #219–#221 messaging fixes. The merge order on `ba58a5c6`
is the resource policy (`ba1a0397`), #223 (`fb0da693`), E4/E6 (`187d6dc1`)
and T2/T3 (`0f62d77b`). libth combines `48717c19` and `27e346f8` with the
HTML feature guard from `a107ddc6`. The writer remains Format 8 (`PNCH008`).
R1–R4 / Format 9 (`261bc6e8`, libth `1d7e0e8d`) remain held.

The unified FluiTTY dependency includes E1 glyph fragments in ParticlePool
with spring tethers, E2 UV-mapped fracture and torn triangle retirement,
E3 PointerField and timed picking, the #218 drum inverse UV fix and E5 snow
settling, sparse scheduling and visibility. E4 owns output and E6 selects
the install profile. These engine capabilities do not imply a console
control for every primitive. T1 (#188) provides monotonic input ordering,
16 Hz beats and rational phase (240 Hz reference). The console simulation
uses 16 ms steps. T2/T3 (#189–#190) record the committed foreground and
restore engine state, including glyph slots and explicit playable bounds.
See the [wire and replay contract](fluitty/integration.md#behavioral-recording-and-playback).

Local tests leave #198 physical Mac LAN pairing and #202 public tunnel
and real ChatGPT workspace acceptance outstanding. The Windows, provider
and remote campaign caveats above still apply.

The [Stage 2 verification report](unified-stage2-verification.md) records
the merge commits, local test results, size exceptions and build warnings.

### Retained protection follow-up (#226)

**Verified Live (macOS & Linux Gate 1 `4/5`).** The [pre-overlay journal](fluitty/integration.md#retained-scene-protection-226)
updates the Rust-owned mask and roles by generation and cell index. Unchanged
preparations on 30×100 and 300×100 grids copied 0 B of mask, roles and views,
down from 6,000 B and 60,000 B of protection data. A new divider copied 2 B
at either size. Native playback verification waits for live effects, a fresh
source marker and the selected progress fill before sampling each seek.

## Honor Rating and verified experience (`#225`)

**Verified Live (macOS & Linux Gate 1 `4/5`).**
[Verification and assertion migration](honor-rating-verification.md). Formal Todo
reviews feed an idempotent ledger through a journal outbox. Canonical ticket IDs,
review revision keys, and accepted completion events keep Total Coins, evaluated
tickets, completed tickets, and Rating separate. Rework and concurrent reviews
cannot create repeated passing credit, including across operator reopen. Evaluated
tickets count distinct canonical ticket IDs; acceptance needs an un-invalidated
passing review for the current delivery. Authenticated causal revocations are
indexed by the referenced review UID independently of failed coin-credit winners;
an earlier noncausal observation cannot hide a later revocation. Bound supervisors
and assigned independent reviewers are checked against historical implementation
identities.

Free returns use Rating-weighted worker selection. Upper tiers return on explicit
assignments; experience requires qualifying work in a returned session. Operator
roles, retirement, consolidation, and Whammy events retain signed provenance.
Sync v2 sends new events only to capable peers; legacy currency/perk events remain
audit history. Old signing keys must remain enrolled to import previously unseen
historical signatures after rotation; otherwise sync fails closed without moving
its cursor. Remote Todo review evidence waits for matching authenticated persona
ledger evidence rather than minting locally from imported journal JSON.

Default help starts with name/experience and Score, Tickets, Rating, Total Coins.
Read-only lookup uses matching case-insensitive indexes, no rank scan, no blocking
ledger flock, and cached project identity rather than walking Git history. At 100
and 10,000 unrelated rows, the measured help path takes 243 SQLite VM steps,
zero full-scan steps, and nine statements in both fixtures (18 versus 22 page
cache misses). Legacy project-scoped notes use retained Todo project identity.

The old perk shop, colors, teams, paid claims, transfers, manual awards, and
priority bounties are retired. Free names, workspaces, and notes remain. Replaced
assertions are enumerated in the honor test-migration documents; historical
installation evidence and remote-continuity caveats above remain unchanged.

Native E2E also identified an existing launch limitation: raw `backmux run -dt
codex` bypasses persona reservation. Profile/API `process.launch` uses the
reservation path and is covered here; raw CLI adoption remains unimplemented.
