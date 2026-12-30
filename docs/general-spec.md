# Backmux — System Overview & Architecture

**Related specs:** [SPEC-STATUS.md](SPEC-STATUS.md) · [map-spec.md](map-spec.md) · [pinotcord-spec.md](pinotcord-spec.md) · [harness-intelligence-spec.md](harness-intelligence-spec.md) · [glossary.md](glossary.md)

Backmux is a **single-binary terminal operating environment, durable process manager, reversible time-travel recorder (`Pinot` / `libth`), multi-workstation mesh, and native AI coding harness orchestrator**.

It brings together humans, scripts, and coding agents across four surfaces backed by one process and history model:
- **Docker-familiar CLI:** `run`, `ps`, `attach`, `exec`, `logs`, `wait`, `send`, `screenshot`, `top`, `ports`, `stop`, `kill`, `rm`, `purge`, `mcp`, `todo`, and `web`.
- **Event-driven TUI compositor:** Zero-polling `poll` + `inotify`/`kqueue` + `pidfd`/`EVFILT_PROC` Watch-Before-Check event loop with 9 zones, floating panels, zoom/peek, floating chat, Record Manager, Agents panel, and optional live weather and water physics.
- **Embedded HTTPS / WebSocket web console:** Interactive terminals, recording scrubber/player, linked-machine chat, and issues/operations views served directly out of the single binary.
- **Zero-install remote mesh:** Embedded static remote holders pushed automatically over SSH and outbound NAT-friendly `wss://` cords connecting edge and workstation nodes into one workspace.

---

## 1. What Makes Backmux Different

- **Process-first, daemonless-store lifetime:** The workspace arranges processes but does not own them. Each managed program lives inside its own holder with atomic `0600` disk records (`fsync` -> `rename` -> `fsync` directory) and a **4-point signal safety chain** (boot ID, start time, executable path, process group — never signaling a recycled PID). Closing the TUI, dropping SSH, or sleeping a laptop never kills running work.
- **Homes, not fragile split trees:** The workspace map is **9 zones × 9 windows × 4 quads (`18 × 18` subquads)** mirrored by 2-cell Braille mini-maps in the bottom bar. Each pane owns one home quad; free quads expand to neighbors deterministically so every window stays filled across `1×1..6×6` views and tmux-style presets without losing saved layout structure.
- **"Playwright for the terminal":** People, scripts, and AI agents drive full-screen and inline programs identically through `send` (text, keys, clicks, drags, wheel), `wait` (text/regex match, idle quiet, exit code), and `screenshot` (plain text, cursor JSON, or PNG with zero-based rulers, red cursor ticks, and cyan mouse crosshairs).
- **Zero-polling event-driven architecture:** State transitions wake directly on OS events (`pipe`/`socket`, `pidfd`/`EVFILT_PROC`, `inotify`/`EVFILT_VNODE`, Backmux bus messages) with watch-before-check ordering, bounded channels, and actor-owned state. Idle terminals consume zero background CPU and write zero bytes.
- **Native multi-harness control:** Rather than boxing coding agents inside lowest-common-denominator IDE adapters, Backmux drives each harness's full native CLI/TUI, captures structured logs continuously into `.traj.zst`, intercepts verbose dump hotkeys like `Ctrl-O` into a searchable filtered viewer, and scripts every harness uniformly through embedded **Monty** Python.

---

## 2. Reversible Transport & Time-Travel Recording (`Pinot` / `libth`)

Pinot (**P**ty **In** **O**u**t**) treats live terminal transport, recording, and bidirectional playback as a single reversible state machine running on a **`16 Hz` (`62.5 ms`) beat clock** with **`64` sub-beat ticks (`1/1,024 s`)** and widened integer math (`floor(elapsed_ns * 1024 / 1_000_000_000)`).

- **Two-buffer model & strict `50%` promotion:** Every beat operates against one active **Full Frame** and its **Direct Differential**. When the accumulated stream exceeds the direct differential, Pinot emits the differential; it promotes to a new Full Frame strictly when `2 * stream_bytes > full_bytes || 2 * diff_bytes > full_bytes`. Silent hours (`57,600` beats) emit **`0 B`**, zero blocks, and zero disk writes.
- **1-bit adaptive payload encoding (`Cell-XOR | 6-Layer Byte-Plane XOR`):** Each spatial payload packs 1 mode bit into the low bit of its length varint (`varint((payload.len() << 1) | mode)`). `mode = 0` runs single-pass cell XOR (`0x00..0xFF`, skipping unchanged cells with one private damage offset) for sparse coupled typing and scrollback mutations; `mode = 1` runs 6-layer lazy byte-plane RLE (`L_GLYPH, L_FG, L_BG, L_ATTR, L_UL_COLOR, L_LINK`) so TrueColor/FX and color-only sweeps emit `0 B` for untouched planes and keep byte-stride RGB locality. Both modes are 100% self-inverse XOR over the exact same grid state.
- **Independent resting cursor (`2–4 B`):** Every changed beat and differential carries its own recoverable zero-based cursor outside the damage position (`7+9` bits up to `128×512`, `11+13` up to `2,048×8,192`, `16+16` for larger grids), with visibility, domain, shape, and `pending_wrap` packed in an external flags byte.
- **1-byte 256-entry glyph management (`Rank -> Select -> Decay -> Pack`):** Every non-ASCII/custom glyph uses a single scoring byte sampled every `8` beats (`+1` capped at `127`, whether used once or `10,000` times). At each `960`-beat (`1`-min) boundary, glyphs are ranked by earned score, the top `128` are selected, carryover scores decay on their **original** indices (`0..63 >> 1`, `64..127 >> 2`, `128..255 -> 0`), and the selected order packs into `0..127` with per-keyframe generation tracking.
- **Dual-Primary `ED 3` 1D Carry-EOL scrollback:** Two primary scrollback buffers (`Primary[0]`, `Primary[1]`) hold active 6-plane cell rows terminated by `[EOL]` (stripping `\x1b[K` blank padding) and render **1:1 without viewer soft-wrapping** so width-summarized tool lines and tables stay intact. Color-preserving `WRAP_TOGGLE(indent)` keeps 1D indices aligned across resizes so `MOVE_FORWARD(N)` skips false damage directly. On `ED 3`, distinctive left-half row hashes dispatch between same-buffer resize/restart mutation, `1 B` `SWITCH_PRIMARY` + giant skip (returning from `Ctrl-O` or zooming back in ~5 B), populating the alternate primary (keeping `Primary[cur]` intact), or `SCROLL_FLOOR_XOR` for bare `/usr/bin/clear`.
- **Native terminal history.** A pane retains up to 32,768 displaced rows or 32 MiB of row payload. Attaching prepares a recording path. Approaching the older boundary starts a worker that reads the relevant Pinot chunks, aligns a snapshot of the recent rows and publishes immutable pages through a nonblocking wake pipe. The console keeps the last complete frame while waiting. Closing a pane signals pending linked reads and leaves worker cleanup and joins off the compositor. Selection pins the pressed rows through synchronized replacement and multi-page clipboard reads. See [Native scrollback and retrieval](pinotcord-spec.md#native-scrollback-and-retrieval).
- **Event-driven Clear Hold & Mode 2026:** Full clears (`CSI 2 J`, origin `CSI 0 J`, end `CSI 1 J`, `ESC c`) hold blank publication so repaints diff directly against pre-clear state (`A ^ A = 0`), while preserving every drawn picture in continuous clear/redraw loops. DEC Mode `?2026h..l` supersedes Clear Hold and remains latched across `SIGWINCH` bursts so resizes paint atomically without tearing. Framed bottom chatboxes (`>= 5` rows, growing dynamically as input wraps) remain inside the spatial area without leaking into scrollback.
- **Continuous chunk timeline & self-healing repair:** Chunks name themselves `<ordinal>_<elapsed_ns_hex>` across `3,840`-beat (`4`-min) windows (`64 KiB` quiet-window rotation floor; `256 KiB` split before beat `3,360`, `288 KiB` `+32 KiB` grace at `3,360..3,839`), sealed with a frame-ordinal `PNBM` EOF bitmap. Appended relaunches mark lifetimes with `RUN_BOUNDARY` on one continuous recording timeline. Missing files heal with neighbor-named `.ekey` and `.skey` sidecars bridging gaps like silent intervals; interrupted tails trim cleanly under an exclusive directory lock.
- **Bidirectional playback, search & export:** A **37-position jog** (`19` = pause, shifts `-7..=+10` spanning `1/128×..1,024×`) and **10-stop `IdleSkip`** (`1/16, 1/8, 1/4, 1/2, 1, 2, 4, 8, 15 s, Off`) scrub forward and backward instantaneously with fractional-time precision, FNV-32 spinner-deduplicated SQLite FTS5 search, standalone WebGL `.html` pages, and `ffmpeg` `.mp4` exports.

---

## 3. Native 47-Harness Intelligence, `.traj.zst`, `backmux todo` & Monty Python

- **Dynamic registry as discovery & artwork feed:** Backmux ingests the 47-harness registry (`registry.json` + `aider`) for discovery, zero-install ephemeral runners (`npx`/`uvx`/release archives), persistent install commands, and custom SVG-derived console background watermarks — never locking sessions into restricted ACP wrappers.
- **Full-log `.traj.zst` capture & `Ctrl-O` interception:** Every harness carries a `HarnessIntelligenceRecord` describing its native CLI, auth flow, `tui_gestures.detail_toggle_key` (e.g., `Ctrl-O` / `0x0F`), live on-disk transcript globs, structured stdio/daemon modes, and `lineage_and_usage_provenance` (`per_turn_exclusive` vs. `cumulative_with_children` accounting so nested subagent spend is never double-counted). Live sidecar JSONL/SQLite files (tailed via `inotify`/`kqueue`) and structured stdio (`stream-json`, `app-server`) stream into an append-only continuous-window **`.traj.zst`** log. Pressing `Ctrl-O` intercepts the PTY flood and opens Backmux's FNV-32 deduplicated, ANSI/case-stripped, facet-filtered (`prompt`, `thinking`, `tool_call`, `tool_result`, `diff`, `error`, `subagent`, `usage`) viewer cross-linked straight to `.pinot` beats (`Prefix + Ctrl-O` passes the raw byte through when desired).
- **MCP, `backmux todo` & Monty:** `backmux mcp` exposes non-interactive Backmux control over stdio and streamable HTTP. `backmux todo` coordinates multi-worktree issues, delegation, and adversarial review natively. Embedded **Monty** Python scripts every harness uniformly (`turn`, `stream_events`, `set_model`, `set_effort`, `resume`, `fork`, `inject_mcp`, `usage`) without hiding native multi-model roles such as planner/executor pairs.

---

## 4. Modularity & Binary Personalities

One codebase compiles into four right-sized binary personalities enforced by Cargo feature gates, `cargo tree --locked` SBOM checks, a one-way 11-layer C include DAG (`scripts/lint_layers.sh`), single-responsibility domain crates, and a 600-line file ceiling (`500` in `libth`):

| Personality | Target | What It Includes |
| --- | --- | --- |
| **`backmux-shim`** | `< 1 MB` static | Minimal remote PTY holder + `libth` embedded inside `backmux` for `linux-x86_64`, `linux-aarch64`, and `darwin-arm64`. Zero store, CLI, AI, or Tokio. |
| **`pinotcord`** | `~1 MB` standalone | Pure-Rust `libth` recorder, player, `PNSTRM01` cord, zero-Tokio `--web` server, `.html`/`.mp4` exporter, and `wasm32` browser decoder (`libc`, `vte`, `unicode-width`, `zstd-safe` / `ruzstd`). |
| **`VARIANT=slim` / `mux`** | Reduced single binary | Orthogonal features (`ai`, `web`, `monty`, `fx`, `player`). `slim` (`api-core` only) strips `tokio`, `axum`, `rustls`, `instant-acme`, `reqwest`, `rusqlite`, `monty`, and `resvg`; `mux` keeps web, Monty, FX, and playback while dropping AI/SQLite/templating crates. |
| **`VARIANT=full`** | Complete binary | Full control plane uniting all domain crates (`vault`, `web`, `todo`, `mcp`, `fx`, `holder`, `console_search`, `agent_registry`) behind narrow command/event boundaries and Rust-owned `main()` / compositor wait loop across `include/backmux/app.h`. |

---

## 5. Internet Connectivity, NAT Traversal & Live Sharing

Backmux operates cleanly across three explicit network tiers plus zero-inbound-port remote cords:

1. **Loopback (`127.0.0.1`):** Local web console and streamable-HTTP MCP with zero external exposure.
2. **Private LAN / VPN:** Automatic persistent **LAN Root CA** signs Subject-Alternative-Name leaf certificates on the fly so phones, tablets, and LAN workstations connect over verified HTTPS/WSS with zero public DNS setup.
3. **Public Internet (Off-LAN):** A **fail-closed verified-TLS gate** refuses plain HTTP or unverified certificates off-LAN. Automatic **ACME HTTP-01** issuance and renewal (`instant-acme` + `tokio-rustls` SNI resolver) handles public domains, while PROXY protocol v1/v2 and `X-Forwarded-For` are trusted *only* from explicitly configured proxy IPs. Authorized clients can also discover and interact over A2A 1.0 HTTP/SSE bindings.
4. **Bomgar-Style Outbound `wss://` Reverse Cords:** Remote or edge machines behind NAT/firewalls expose **zero inbound ports**. Bootstrapped over SSH with a single-execution 256-bit key (confirming the WSS round-trip before closing SSH), the remote holder dials outbound `wss://` to the hub, buffers offline output in atomic `0600` `SpoolDir` chunks, reconnects with exponential backoff, replays unconfirmed `DN_SPOOL_CHUNK` frames, and prunes disk strictly up to the hub's monotonic contiguous `CTRL_SPOOL_ACK` watermark.
5. **One-Call Ephemeral Terminal Share (`Ctrl-Space H`):** Grants one view-only viewer live access to a single pane using a spoken 4-word (`adjective-noun-adjective-noun`, 32-bit CSPRNG) phrase. Bound atomically to the first authenticated connection and source IP, streaming strictly from the share moment forward (no prior scrollback, input, resize, playback, clipboard, or admin), and auto-revoked on disconnect, expiry, or 5 failed attempts.

---

## 6. Authentication, Remote OAuth Interop & Low-Friction Vault

- **Zero-plaintext-on-the-wire Web Auth:** RFC 9383 **P-256 `SPAKE2+`** (`210,000`-iteration PBKDF2-HMAC-SHA256 + HKDF + ChaCha20-Poly1305 proof) ensures passwords never cross the wire and `auth_config.json` (`0600`) stores only `(w0, L = w1·G)` verifiers. Supports optional **OAuth 2.0 / OIDC** allowlists and **FIDO2 / WebAuthn passkeys** (standalone or `required-2fa`), single-use exchange codes, `HttpOnly` sliding sessions, CSRF checks, step-up operator confirmation, and strict viewer/operator/agent role fencing.
- **Remote Harness OAuth & `$BROWSER` Interop:** Logging into a harness on a remote SSH host intercepts `$BROWSER`, opens the URL in the user's local native browser (WSL `wslview`/`cmd.exe`, macOS `open`, Linux `xdg-open`), validates the loopback `redirect_uri`, and dynamically reverse-tunnels the localhost callback port straight back into the remote harness.
- **Low-Friction Vault & Streaming Redaction:** Machine- and user-bound **`BMV1`** (`ChaCha20-Poly1305`) secret storage pairs with a streaming Aho-Corasick `SecretMasker` that replaces secrets with `[secret:NAME]` across arbitrary read and row splits *before* bytes reach the VT parser, disk recordings, logs, MCP replies, or WebSocket cords.

---

## 7. Multi-Node Mesh, LAN Pairing & Unified Holder/Shim

- **One Tiny Rust Holder/Shim Everywhere (Target Architecture):** Both local panes and SSH-pushed remote panes run inside one tiny standalone Rust holder/shim backed by an owned Rust VT (retiring `libvterm` and C `broker.c` so local panes never fork the full monolithic `backmux` binary).
- **Path 1 — Bluetooth-Simple Local LAN Pairing (WSS):** Backmux instances on the local LAN auto-discover each other and pair via an explicit user **Allow / Deny** permission prompt over verified TLS/Ed25519 WSS (`BMPEER01`)—no manual URL/CA/CLI plumbing.
- **Path 2 — SSH-Pushed Remote Shim with WSS Shift-Over:** `backmux run --host NAME ...` pushes the static holder over SSH with remote `$BROWSER` OAuth callback tunneling. It stays zero-footprint by default (removing its runtime directory on exit) unless explicitly promoted to a paired node, stays connected over SSH while SSH is up, and **shifts automatically onto an outbound `wss://` cord** when the hub's WSS channel is available.
- **Unified Linked Workspaces:** Transparent `name@machine` addressing across panes, Record Manager, `attach`, `screenshot`, `exec`, cross-host `backmux msg` / chat, and origin-stamped `backmux todo` sync.

---

## 8. Live National Weather Service (NWS) Tracking & Screen-Interactive Weather

Backmux owns a [weather package](../crates/backmux-weather/README.md) with material recipes and articulated 3D populations. FluiTTY supplies the simulation and retained presentation. The target weather catalog below includes behaviors beyond [current verification](fluitty/integration.md#weather-requirements-and-scope) and uses **National Weather Service (`api.weather.gov`)** data:

- **Live NWS Observations, Forecast Fallback & Always-On Severe Alerts:** Maps a US city, ZIP, coordinates, or IP-estimated location (or `off` for clock-only lighting) to real NWS station observations and hourly forecast fallbacks — covering drizzle through torrential rain, snow, fog, haze, smoke, dust, ice/sleet, thunder, wind, and tropical/tornado conditions — paired with longitude/season solar and lunar daylight (sun rays, stars, full moon, meteors, night aircraft lights). **Urgent NWS warnings and Severe/Extreme alerts continue checking and flash a bottom-bar button even when visual weather effects are turned off**, requiring explicit per-alert acknowledgment (`A`) until expiry.
- **Physics That Interacts With What Is on Screen:** Each terminal cell holds `2 × 4` Braille sub-dots simulated by a mass-conserving double-precision hydrostatic solver (`emitted = airborne + runoff + stored + absorbed + drained + overflow`). **On-screen text, prompts, buttons, and pane dividers act as real physical terrain:**
  - Drops splash on exposed glyph tops, pool on words and horizontal rules, equalize across U-tubes, launch parabolic waterfalls off line edges, and seep porously through punctuation (`30%`), letters (`10%`), and bars (`5%`) after a dwell period.
  - Rising air bubbles slide left under `B–M` and right under `N–Z` until escaping through vowels, spaces, or punctuation.
  - Typing sends ripples across standing water; resizing a window or dragging a divider sends waves through shared pools; the drain and its whirlpool open above the DRAIN button and follow it; and optional wildlife (banking boid flocks, text-perching sparrows, crickets in wind-bent grass, fish, ducks, and a storm-pool octopus) reacts to rain, light, text ledges, and draining water.
- **Zero Disruption to Text Readability:** Foreground text glyphs are **never** overwritten or shifted by water or wildlife. Rising water tints backgrounds before it tints letters. [Optical composition](fluitty/integration.md#optical-composition) preserves distinct highlights and resolves reverse video before applying light or shade. `Alt-drag` freezes the clean source cells so clipboard copying never picks up Braille water dots, and during retained composition, the compositor restores borders, cursor, Backmux selections, and menus/dialogs cleanly on top.
- **Zero Recording Bloat (`0 B`):** Pinot records per-pane PTY output inside the holder layer *below* the local compositor. Weather and overlays live in the presentation graph — so **hours of torrential rain over an idle terminal add literally `0 bytes` to `.pinot` recordings**, and `backmux screenshot <process>` always returns the clean program screen.
- **Retained scene protection.** Before drawing overlays, the console publishes a generation and changed cell indices. The scene owns its protection data between calls. Late windows and selection protect terminal output without becoming physical supports. See the [host ABI and measurements](fluitty/integration.md#retained-scene-protection-226).
- **Session-wide Effects.** Ctrl-Space e controls a persistent weather world. Hidden keeps the simulation running. Clear stops precipitation. Drain water opens the basin outlet. Reset world removes accumulated snow, ice and water. See the [controls](effects.md#effects-controls) and [current engine limits](fluitty/integration.md#session-wide-effects-228).
- **Optional effects replay.** With `BACKMUX_BEHAVIOR_SIDECAR` unset, effects write 0 behavioral bytes. A recording path enables a separate `.fbeh` containing display glyphs, changes and engine checkpoints. Treat it as terminal data. Native and operator web playback restore a checkpoint and apply contiguous inputs to a private display layer. Browser seeks request an indexed entry and its rendered frame. Only live following waits for appends. [FluiTTY integration](fluitty/integration.md#behavioral-recording-and-playback) specifies the wire format, access rules, bounds and measured costs.

---

> [!IMPORTANT]
> **Implementation Status (`0.7.2-alpha`, audited 2026-12-29):** This document defines the **target architecture**. Several capabilities described above are **alpha, partial, or not yet implemented**—including the owned Rust VT, unifying local/remote panes into one tiny Rust holder/shim, SSH-to-WSS shift-over, Bluetooth-style LAN auto-discovery, `.traj.zst` / `Ctrl-O` trajectory interception, splitting `crates/backmux` into domain crates, and refactoring FluiTTY's hardcoded snow/weather code onto genuine primitives. **Always check [docs/SPEC-STATUS.md](SPEC-STATUS.md) for verified live reality and non-negotiable invariants before building or claiming completion.**
