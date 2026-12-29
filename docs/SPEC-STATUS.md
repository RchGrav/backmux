# Backmux + libth + FluiTTY — Ground-Truth Status & Spec Lock

> **Last audited:** 2026-12-29  
> **Audited revisions:** Backmux `dev` @ `20a3847f`+ (`0.7.2-alpha`) · `crates/libth` @ `6ba54b77` · FluiTTY `main` @ `7f0be18`  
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
| **3. Multi-Node Connectivity & LAN Pairing** (`crates/backmux/src/peer_mesh/`, `src/runtime/remote*.c`) | **Partial / Fragmented** | Once manually paired, `backmux peer` Ed25519 WSS mesh works at **1 ms RTT** (`ping`, `exec`, `msg`, `todo_sync`), and `backmux screenshot <pane>@<host>` works live across machines. | **Three disconnected transport islands** (`backmux remote`, `backmux peer`, `holder/wss_client`). **Zero LAN auto-discovery** (no mDNS/Bonjour/UDP beacon or Allow/Deny pairing prompt). Requires heavy manual setup; SSH remotes neither stay zero-footprint nor promote cleanly to nodes. |
| **4. Window Panel (Layout `0`)** (`src/console/mux_map_panel.c`, `mux_shape.c`) | **Verified Live** | Base `9×9×4` grid works: shows Layout `0` ground truth with agent names/colors, `[|]`/`[-]` split affinity, drag-to-show-home-quads, Zoom, and move/resize grips. | Stable reference for Layout `0`. Must stay independent from Custom Layouts. |
| **5. Custom Layouts (`1–9`)** | **Removed (reverted `41515629`)** | Reverted back to clean `Ctrl-Space 1–9` jump-to-pane + `Ctrl-Space Alt-1..5` presets; Window Panel (Layout `0`) is untouched and clean. | Target Custom Layouts must be built properly as a **separate** `Layout Panel` floating window alongside `Window Panel`, with consistent new-pane placement, saved/restored split ratios, per-pane detach, and mouse + keyboard reachability. |
| **6. Help Window & Floating Panels** (`src/console/mux_help.c`, `mux_chat.c`, `crates/backmux-app/src/float_mgr.rs`) | **Verified Live** | Non-modal floating Chat, Help, Todo, Record Manager, and manual `−` shelving stay strictly where the user places them—pane focus never auto-dodges, auto-shelves, or shoves floats around. Opening Help latches its topic across focus and click changes (`Tab`/`S-Tab` cycles topics explicitly while Help is open, `#164`). | None verified broken in Layout `0`; future `Layout Panel` float must preserve identical non-hijacking invariants. |
| **7. Visual Styling (`DESIGN.md`, `mux_draw.c`, `mux.h`)** | **Contested / Under Review** | Heavy vs. light gray borders and colored foreground text titles render consistently. | Two unrequested visual overrides were bundled into feature commits: `e636b85c` removed green active dividers (`ST_SEP_FOCUS`) and wrote flat gray into `DESIGN.md`; `a7cd0e9d` stripped solid agent-colored header badges (`mux_agent_style`) in `mux_draw.c:175`. Tracked as sign-off proposal `#165` awaiting explicit user decision. |
| **8. Universal Terminal Control (`--mux`) & CLI Help** (`src/runtime/mux_view.c`, `src/console/mux_control.c`, `src/cli/help/`) | **Verified Live** (`send --mux`) / **Partial** (help topics `#171`) | `backmux send <pane>` and `backmux send --mux` both support full universal control: keyboard chords/keys (`-k`/`--keys`), `--enter`, `--text`, `--paste`, `--stdin`, positional text, and `--mouse` with the animated cyan/amber pointer reticle (`#163`, [send.txt](../src/cli/help/commands/send.txt)). | `backmux help agents` collides between subcommand and panel topic (`#171`); `help assist` and `help custom-layouts` still need pass cleanup when Custom Layouts return. |
| **9. Recording & Playback (`crates/libth`, `src/term/output*.c`)** | **Verified Live** (Pinot v8 + Frame Search + AI View) / **Partial** (VT) | Pinot v8 (`PNCH006`) recording, bidirectional playback, jog/IdleSkip, HTML/MP4 export, async I/O, relative parent-dir `.pinot.sock` bind (`#166`), direct frame-in-video search over the full-color Play screen with floating `Prev`/`Next` box, `1/8`-block match-only bar, and play/scrub gap-skipping (`#161`), plus Web `AI View` Agent TUI Debug & Control Inspector (`#162`, `6ba54b77`). | Still coupled to C `src/term/output.c` + `libvterm`; owned Rust VT tracked in `#168`. |
| **10. Harness Intelligence, `.traj.zst`, Todo & MCP** (`crates/backmux/src/`) | **Verified Live** (Multi-Project Todo + Persona Coins + Sync) / **Partial** (`.traj.zst`, remote shim MCP) | Multi-project `backmux todo` registry & live switching across CLI (`-C`/`--project`, `todo projects`), TUI (`P`), and Web (`#project-switcher`) (`#159`); bidirectional cross-host `todo` + `persona.sync` replication (`#158`, `#160`); universal 47-harness + shell-hosted persistent Agent Persona & Coin Economy (reincarnation at `t = 0`, Welcome-Back briefing with global accomplishments & project-scoped diaries, 7 autonomy perks, Supervisor coin minting, CLI/TUI/Web Leaderboards & Dossiers, `#133`/`#160`); canonical `<name>@<peer>` `backmux msg` receipts (`#166`); and Monty scripting. | **Spec-only in `general-spec.md` §3:** `.traj.zst` continuous trajectory capture and `Ctrl-O` (`detail_toggle_key`) interception/filtered viewer are **not implemented**. Remote SSH-pushed shim HTTP `/mcp` auto-provisioning (`#167`), `muxshell` 46-harness catalog & Monty `harness.py` (`#169`), mux-scoped shared virtual Git FS (`#170`), and splitting `crates/backmux` into domain crates remain open. |
| **11. FluiTTY Engine (`/Users/rich/fluitty` @ `7f0be18`)** | **Partial / Architecture Debt** | ~7k lines of real generic Rust core (`ParticlePool` 1M sleepers @ 0 visits, deterministic `WorkerPool`, rational clocks, `MaterialLedger`, bitset `DamageSet`/`TileCanvas`, OKLab readability, `Camera3D` picking, O(dirty) `CleanFramePresenter` + Braille/Kitty + C11 FFI; `84+3` tests pass). | **Violates primitive-composition spec:** 7,452 of 10,775 lines (**69%**) of `fluitty-core` are hardcoded snow/snowman/weather engines (`snow_ref/`, `env_sim/`, `snowman.rs`, `weather_sim.rs`) wired by name in `world.rs`/`plan_exec.rs`. **0/95** canonical 1.0 RC rows fully verified (`32` partial, `63` incomplete; Scenes C/E/F/G, fluid/fracture, 2D `SuppressionField`, Sixel, real GPU offload, and all Backmux `H01–H12`/`B0–B4` checks incomplete). No VT or window-manager compositor layer yet. |
| **12. Build & CI Pipeline** (`Makefile`, `.github/workflows/`, `scripts/`) | **Verified Live** | `make lint` `0.55s`, `make -j28 backmux-test` `~45s`, warm `make -j28 test-fast` `18s`, 2-tier path-filtered CI + nightly + cached multi-arch release (`arm64 → x86_64` cross-compile). | `RchGrav/backmux` `main` GitHub branch protection ruleset still empty (`BM-108`). |
